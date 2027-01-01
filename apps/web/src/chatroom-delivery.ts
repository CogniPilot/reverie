import { isChatRaster } from './chat-image-paths.js';
/**
 * @fileoverview Chatroom delivery: puts chat messages into member panes.
 *
 * A member session "sees" the room through its own prompt: each message for it is
 * queued, and when the session is not mid-turn the queue is flushed as ONE
 * single-line prompt (multi-line input breaks Ink, see CLAUDE.md "Single-line
 * prompts only"). Waiting for the turn to end keeps a chat line from landing in
 * the middle of a CLI's work, where some CLIs would treat it as an interrupt.
 *
 * Flushing is driven by a short poll rather than per-session listeners, so a
 * session created, restored or deleted after it joined needs no extra wiring.
 * After registry restoration, missing sessions are forgotten; registered ones
 * without a pane keep a bounded queue until they return or leave the room.
 *
 * The native briefing renderer receives the same room observations as delivery.
 */

import { sharedAttachmentPath } from './shared-attachments.js';
import { randomUUID } from 'node:crypto';
import { setTimeout as delay } from 'node:timers/promises';
import type { PendingDelivery, PendingDeliveryStore } from './chatroom-pending-delivery.js';
import { chatReadCommand, cutQuoted, quoteChatBody, quoteForPane, QUOTE_REOPEN } from './pane-quote.js';
import type { ChatMember, ChatMessage, ChatRoom } from './chatroom-store.js';
import { USER_RECIPIENT, isDm } from './chatroom-store.js';
import { isAddressedVoiceTurn, wakesByMention } from './chatroom-delivery-policy.js';
export { isAddressedVoiceTurn, wakeRecipients, wakesByMention } from './chatroom-delivery-policy.js';
import { getCli } from './config/cli-registry/registry.js';
import { findDeliveredTurn, markTranscript, type TranscriptMark } from './claude-delivery-evidence.js';
import { shippedCli } from './config/cli-registry/stock.js';
import { composerGlyphVerified } from './session-submit-verifier.js';
import { failedAtOnce, lastPaneTurn } from './pane-turn-outcome.js';
import { nativeOffice, type NativeManagedHookWake } from './owner-auth/native-module.js';
import type { SessionDocker } from './types.js';

/**
 * Does a pane of this mode take room text as a prompt? Delivery TYPES the text and presses
 * Enter, so in a shell pane a room message would run as a command. A stock CLI answers with
 * its SHIPPED `kind` (an override cannot flip it); a custom CLI only when the user set
 * `acceptsChat`, since its binary may be a shell. An unknown or missing mode never.
 */
/** Only an explicit registry capability grants API/polling membership. Shells never qualify. */
export function modePollsChat(mode: string | undefined): boolean {
  if (!mode) return false;
  const stock = shippedCli(mode);
  // Stock transport, like stock kind, is a shipped boundary rather than an override.
  if (stock) return stock.kind === 'agent' && stock.capabilities.chatDelivery === 'poll';
  const entry = getCli(mode);
  return entry?.kind === 'agent' && entry.capabilities.chatDelivery === 'poll' && entry.acceptsChat !== true;
}

export function paneAcceptsChat(mode: string | undefined): boolean {
  if (mode === undefined || modePollsChat(mode)) return false;
  const stock = shippedCli(mode);
  if (stock) return stock.kind === 'agent';
  return getCli(mode)?.acceptsChat === true;
}

/**
 * Can delivery wake this pane? Only when it takes chat and its CLI's composer glyph is verified, so an empty composer can be
 * proven before the wake line goes in. Any other member gets its messages through the harness hooks on its next turn.
 */
export function paneWakes(mode: string | undefined): boolean {
  return paneAcceptsChat(mode) && composerGlyphVerified(getCli(mode!)?.capabilities.workDetect?.promptGlyph ?? '');
}

/** The boxed continuation launch owns this provider's hook configuration. */
export function usesManagedHookWake(session: Pick<DeliverySession, 'mode' | 'docker'>): boolean {
  return !!session.docker?.continuation &&
    shippedCli(session.mode)?.capabilities.continuationBrief === 'managed-claude-brief';
}

/** What delivery needs from a session; `Session` satisfies it. */
export interface DeliverySession {
  readonly id: string;
  readonly name: string;
  readonly isWorking: boolean;
  readonly paneDialog?: string | null;
  readonly pid: number | null;
  readonly mode: string;
  /** Launch provenance used to select the notification channel. */
  readonly docker?: Pick<SessionDocker, 'continuation'>;
  /** `screen`: a styled capture read just before (readScreenStyledAsync); without it the pane is read now. */
  canAcceptChatInput?(screen?: string | null): boolean;
  /** Idle with a composer proven empty on screen (only harnesses whose composer glyph is verified); false when unsure. */
  composerProvablyIdle?(screen?: string | null): boolean;
  /** The same capture as readScreen without holding the event loop while the pane answers. */
  readScreenStyledAsync?(): Promise<string | null>;
  /** The session's own Claude transcript (claude-delivery-evidence.ts), when it has exactly one; otherwise undefined. */
  claudeTranscript?(): Promise<string | undefined>;
  writeViaMux(
    data: string,
    options?: { opencodeGuard?: boolean; requireIdle?: boolean; requireEmptyComposer?: boolean; writeGate?: () => boolean; onIdleRefused?: (reason?: 'busy' | 'composer_text') => void; onOutcome?: (outcome: 'submitted' | 'stranded' | 'unverified') => void }
  ): Promise<boolean>;
  /**
   * Press Enter for `text` that this office typed earlier and that is still the whole composer of an otherwise idle pane.
   * Types and clears nothing; false when the pane is not in exactly that state (Session.resubmitStranded).
   */
  resubmitStranded?(text: string, onOutcome?: (outcome: 'submitted' | 'stranded' | 'unverified') => void): boolean;
  /** The pane's visible screen, styles kept, or null (Session.readScreen). Read for how the last wake's turn ended. */
  readScreen?(): string | null;
  /** Whether a person typed into this pane through the office within the last `ms` milliseconds (Session.userTypedWithin). */
  userTypedWithin?(ms: number): boolean;
}

/** A chat message that was in a delivery line. */
export interface DeliveredMessage {
  roomId: string;
  messageId: string;
}

export interface DeliveryDeps {
  /** Called at the start of every pass over the queues (`flushAll`): the owner of delivery looks at what waits. */
  beforeFlushAll?: () => void;
  /** A seat's waking lines have waited STALLED_ALERT_MS for a reason other than a busy turn (checkStalled). */
  onStalled?: (sessionId: string, stall: DeliveryStall) => void;
  /** When an unconfirmed Claude line is looked for in the session's transcript (TRANSCRIPT_CHECK_DELAYS_MS by default). */
  transcriptCheckDelaysMs?: readonly number[];
  /** False while the server is restoring its session registry; missing entries are not gone yet. */
  isReady?: () => boolean;
  /**
   * True while the office is still attaching this one session's terminal after it started (its laptop runs; the
   * office has not reached it, or the attach has not finished). Its missing entry is not gone yet and nothing is
   * typed into it: its queue waits for it, as the whole registry did before delivery started. Every other session
   * is delivered to meanwhile.
   */
  restoring?: (sessionId: string) => boolean;
  /** Read-only admission from the existing plan-move owner. */
  handoffPending?: (sessionId: string) => Promise<boolean>;
  /** Opened before delivery starts; only message identities are persisted. */
  pendingStore?: () => PendingDeliveryStore | undefined;
  onPersistenceError?: (error: unknown) => void;
  getSession(id: string): DeliverySession | undefined;
  forceWake?: (sessionId: string, roomId: string, messageId: string) => boolean;
  allowFragment?: (sessionId: string, roomId: string, messageId?: string) => boolean;
  now?: () => number;
  messageVisible?: (sessionId: string, roomId: string, messageId: string) => boolean;
  /** A message line was typed into this session's pane, for each room it was about (not a briefing, not a held message). */
  onWoken?: (sessionId: string, roomId: string, at: number) => void;
  /**
   * The CLI was SEEN to submit a line (its composer emptied): the member has these messages in its prompt. Not called for a line
   * that was only typed, so a message stuck in the composer still counts as unseen.
   */
  onSubmitted?: (sessionId: string, messages: DeliveredMessage[]) => void;
  /** A line was still sitting unsubmitted in the composer after the whole retry schedule: a person has to look at that pane. */
  onStranded?: (sessionId: string, messages: DeliveredMessage[]) => void;
  /** A write failed after it may have typed text; a boolean failure is not proof of no input. */
  onUncertain?: (sessionId: string, messages: DeliveredMessage[]) => void;
}

/** One queued line fragment, already rendered. */
interface Pending {
  deliveryId?: string;
  roomId: string;
  roomName: string;
  /** Fixed text, or a renderer called at flush time (briefings describe the room as it is THEN). */
  text: string | (() => string);
  /**
   * A briefing: one per room per session is kept, and it makes join/appointment notices redundant. It is never typed: it stays
   * queued until the member's own turn summary includes it (briefShown).
   */
  brief?: boolean;
  /**
   * A Reverie notice whose text is not a stored chat message (a coordinator handoff, a newcomer to direct, an edit, an action
   * on the member's own message). Like a briefing it is never typed: it stays queued until the member's own turn summary
   * includes it (noticesShown).
   */
  notice?: boolean;
  /** A notice's own identity: it is cleared only when the hook payload included this exact notice. */
  noticeId?: string;
  /** How much of a notice's text earlier hook payloads already carried (noticeContinued); the rest is still owed under the same identity. */
  noticeShownChars?: number;
  /** The last part was cut inside a quoted string, so the owed rest opens with QUOTE_REOPEN. */
  noticeReopen?: boolean;
  /** A briefing or notice a wake already went in for: it waits for the member's turn summary without waking it again. */
  woken?: boolean;
  /** The chat message this fragment renders, so a deleted message can be withdrawn before it is typed. */
  messageId?: string;
  localImages?: boolean;
  /**
   * Read, not woken for: a message the member is not addressed by. It is held and travels in the line of the next message that
   * does wake the member, so the member still sees everything, in order, without a billed turn per message.
   */
  passive?: boolean;
  /** A system notice to someone who cannot answer in the room carries no reply hint. */
  noReply?: boolean;
  /** When it was queued (only passive fragments are aged out). */
  at?: number;
}

function pendingText(p: Pending): string {
  return typeof p.text === 'function' ? p.text() : p.text;
}

export const DELIVERY_POLL_MS = 2000;
/** A pane line longer than this is cut, with a pointer to `chat read`. */
export const MAX_DELIVERY_CHARS = 3000;
/** Per-session queue bound; the oldest entries drop first (they stay in the room history). */
export const MAX_PENDING_PER_SESSION = 100;
/** How many passive (read-later) fragments a session keeps; the oldest drop first. They stay in the room history. */
export const MAX_PASSIVE_PER_SESSION = 40;
/** Owed durable identities kept in memory while the pending store fails (the store holds at most 50 000). */
const MAX_OWED_DELIVERIES = 50_000;
/**
 * At most this many Reverie notices wait per session for its hook; the oldest go first, and the next notice block says how many
 * were dropped (a notice has no copy in the room history to fall back on).
 */
export const MAX_NOTICES_PER_SESSION = 32;
/** A passive fragment this old is stale and is dropped instead of being typed into the next prompt. */
export const PASSIVE_MAX_AGE_MS = 6 * 60 * 60 * 1000;
/** Messages whose receivers are remembered (to tell them of an edit). */
const MAX_RECEIVED_TRACKED = 2000;

/** How long the room of the last delivered message stays the default room for `chat say` with no --room. */
export const LAST_DELIVERY_WINDOW_MS = 30 * 60 * 1000;
export function batchWake(messages: DeliveredMessage[] = []): string {
  return nativeOffice().officeChatWake(messages);
}

export function describeRecipients(message: ChatMessage, nameOf: (id: string) => string): string {
  if (message.to === 'all') return 'everyone';
  return message.to.map((r) => (r === USER_RECIPIENT ? 'user' : quoteForPane(nameOf(r), 80))).join(', ');
}

/** Who spoke, as an agent must see them: an external speaker keeps its untrusted label everywhere it is named. */
export function senderLabel(from: ChatMessage['from']): string {
  if (from.kind === 'human') return `HUMAN ${quoteForPane(from.name, 80)} [limited channel access; not the owner]`;
  if (from.kind === 'user') return from.humanId && from.humanId !== 'owner' ? `USER ${quoteForPane(from.name, 80)}` : 'USER';
  if (from.kind === 'external') {
    return `EXTERNAL ${from.provider} user ${quoteForPane(from.userId, 80)} (${quoteForPane(from.name, 80)}) [untrusted external speaker]`;
  }
  // A scheduled post, written by the owner as instance data; agents see who it is, not a peer.
  if (from.kind === 'bot') return `BOT ${quoteForPane(from.name, 80)} (scheduled)`;
  return quoteForPane(from.name, 80);
}

/** The quoted words of a replied-to message: none from an external speaker, else a short JSON string. */
function quoteOf(original: ChatMessage): string {
  if (original.from.kind === 'external') return '';
  return `: ${quoteForPane(original.text, 80)}`;
}

/** `Alice -> you: text` style fragment, from the recipient's point of view. */
/** What an agent sees of a poll: the question, the numbered options and how to vote. It all goes inside one quoted string. */
export function pollSummary(message: ChatMessage): string {
  const poll = message.poll;
  if (!poll) return message.text;
  const options = poll.options
    .map((o, i) => `${i + 1}. ${o.label}${poll.recommended === o.id ? ' (recommended)' : ''}`)
    .join(' | ');
  return `POLL ${message.id.slice(0, 8)}: ${poll.question} Options: ${options}${poll.multi ? ' (several may be chosen)' : ''}. Vote: reverie agent chat vote ${message.id.slice(0, 8)} <number>`;
}

/**
 * Context for one spoken turn (car mode): it rides on that message only, so written work stays as full as ever.
 * Reverie's words, never the speaker's: it sits after the quoted text, where nothing a sender writes can reach.
 */
export const SPOKEN_TURN_HINT =
  '(spoken in car mode: reply in 1-3 short sentences of natural speech, result first; keep paths, commands, ids, logs and code out of the spoken reply and put any details in a separate written post)';

/** How a member links its answer to a spoken message; only a post with exactly this replyTo is read back to the speaker. */
export function answerLinkHint(messageId: string): string {
  return `(to answer it: reverie agent chat say --reply-to ${messageId} "...")`;
}

export function renderForRecipient(
  room: ChatRoom,
  message: ChatMessage,
  recipientId: string,
  nameOf: (id: string) => string,
  imagePaths: ReadonlyMap<string, string> = new Map()
): string {
  const from = senderLabel(message.from);
  const sender = message.from.kind === 'agent' ? message.from.sessionId : undefined;
  const role =
    sender && room.members.find((m) => m.sessionId === sender)?.role === 'coordinator' ? ' (coordinator)' : '';
  // A post to the whole room names no recipient: only a targeted message shows `-> who`.
  let to: string | undefined;
  if (message.to === 'all') to = undefined;
  else if (message.to.length === 1 && message.to[0] === recipientId) to = 'you';
  else to = describeRecipients(message, nameOf);
  const files = attachmentLabels(room, message, imagePaths).map((label) => ` ${label}`).join('');
  // An attachment-only message says so in Reverie's own words, outside any quote (the sender wrote nothing).
  const text = message.poll
    ? quoteForPane(pollSummary(message))
    : message.text
      ? quoteChatBody(message.text, room.id, message.id)
      : files
        ? '(attachment only)'
        : '""';
  // A reply says which message it answers, on the same line.
  const original = message.replyTo ? room.messages.find((m) => m.id === message.replyTo && !m.deleted) : undefined;
  const quoted = original ? ` (replying to ${senderLabel(original.from)}${quoteOf(original)})` : '';
  // Keep the reply hint outside the quote.
  const hint = replyHintFor(room, message, recipientId, nameOf);
  return `${from}${role}${to === undefined ? '' : ` -> ${to}`}${quoted}: ${text}${files}${hint ? ` ${hint}` : ''}`;
}

/**
 * The message's attachments as an agent reads them: absolute paths it can open, one bracketed label each. A linked file is the
 * shared-drive file itself (same path in every laptop), so even a picture is named by that path. Both the rendered line and
 * the hook payload carry these.
 */
export function attachmentLabels(room: ChatRoom, message: ChatMessage, imagePaths: ReadonlyMap<string, string> = new Map()): string[] {
  return (message.attachments ?? []).map((a) => a.linked ? `[linked file: ${quoteForPane(a.path, 400)}]` : isChatRaster(a)
    ? imagePaths.has(a.id) ? `[attached: ${quoteForPane(imagePaths.get(a.id)!, 400)}]`
      : `[attached image: ${quoteForPane(a.name, 200)} (local image unavailable; re-read to request a fresh path)]`
    : `[attached: ${quoteForPane(sharedAttachmentPath(room.id, a), 400)}]`);
}

/**
 * What a recipient must know to answer this message, or '' when nothing: a spoken owner turn's voice context, and the
 * reply command for a message whose answer must be linked to it. Both the rendered line and the hook payload carry it.
 */
export function replyHintFor(
  room: ChatRoom,
  message: ChatMessage,
  recipientId: string,
  nameOf: (id: string) => string
): string {
  // Only a turn the server found the verified owner speaking (owner_spoken, owner-auth/marks.ts) gets this turn's voice
  // context. A body's own `spoken` is a request, never evidence: an unsigned post gets no voice hint.
  const voice = message.from.kind === 'user' && message.from.mark === 'owner_spoken' ? SPOKEN_TURN_HINT : '';
  // An assignment marker names its ledger entry, not the chat message an answer must link to.
  const assignmentCheckin = !message.deleted && message.from.kind === 'bot'
    && message.to !== 'all' && message.to.includes(recipientId)
    && /^\[assignment-checkin:[0-9a-f]{8}-(?:[0-9a-f]{4}-){3}[0-9a-f]{12}\] /.test(message.text)
    && message.text.includes('Reply directly to this message with On track');
  // The reply command names the actual stored message identity.
  const link = (message.from.kind === 'user' && message.spoken) || isAddressedVoiceTurn(room, message, recipientId, nameOf) || assignmentCheckin
    ? answerLinkHint(message.id) : '';
  return [voice, link].filter(Boolean).join(' ');
}

/** The one-line prompt a flush writes for a set of pending fragments. */
export function buildDeliveryLine(pending: Pending[], maxChars = MAX_DELIVERY_CHARS): string {
  return buildDeliveryBatch(pending, maxChars).line;
}

/**
 * One line for as many of `pending` (in order) as fit, and how many that was. The rest is not dropped: the caller keeps it for
 * the next delivery. A single fragment longer than the line is cut on whole characters and its open quote closed again.
 */
export function buildDeliveryBatch(pending: Pending[], maxChars = MAX_DELIVERY_CHARS): { line: string; taken: number } {
  const replyHint = ' (reply: reverie agent chat say "..."; full history: reverie agent chat read)';
  const selected: Array<Pending & { text: string }> = [];
  const frame = (items: typeof selected): string => {
    const rooms = [...new Set(items.map(p => p.roomName))];
    const head = `[Reverie chat ${rooms.map(r => quoteForPane(r, 80)).join(', ')}] `;
    const tail = items.length > 0 && items.every(p => p.noReply) ? '' : replyHint;
    return head + items.map(p => `${rooms.length > 1 ? `[${quoteForPane(p.roomName, 80)}] ` : ''}${p.text}`).join(' | ') + tail;
  };
  let line = frame(selected);
  for (const p of pending) {
    // Render each lazy fragment once. Count the entire candidate frame, including
    // room tags and a footer that can change when a replyable message is added.
    const item = { ...p, text: pendingText(p) };
    const candidate = frame([...selected, item]);
    if (candidate.length <= maxChars) {
      selected.push(item);
      line = candidate;
      continue;
    }
    if (selected.length) break;
    const read = chatReadCommand(p.roomId, p.messageId, 1);
    const hint = read ? ` ...(cut; read: ${read})` : ' ...(cut)';
    const prefix = '[Reverie chat ';
    const suffix = '] ';
    const minimum = prefix.length + 2 + suffix.length + hint.length;
    if (maxChars < minimum) throw new RangeError('Delivery limit is too small for its read pointer');
    // Prefer the standard footer, but the exact read pointer is required even
    // for a small explicit cap or a room name that expands heavily when quoted.
    const tail = !p.noReply && minimum + replyHint.length <= maxChars ? replyHint : '';
    const label = cutQuoted(quoteForPane(p.roomName, 80), maxChars - minimum + 2 - tail.length) || '""';
    const head = `${prefix}${label}${suffix}`;
    line = `${head}${cutQuoted(item.text, maxChars - head.length - hint.length - tail.length)}${hint}${tail}`;
    return { line, taken: 1 };
  }
  return { line, taken: selected.length };
}

/** When an unconfirmed line is looked for in the session's transcript, after its outcome; then it stays held. */
export const TRANSCRIPT_CHECK_DELAYS_MS = [2_000, 5_000, 15_000, 60_000, 180_000];

/**
 * The room's name in a delivered header. A direct message is named by its id (`DM:<roomId>`), so a harness can tell it is
 * private and reply into exactly that DM; "Direct message" is only its label, the same for every DM. Harness parsers
 * (the OpenCode plugins) read this; test/fixtures/delivery-lines.json pins the format for both sides.
 */
export function deliveryRoomName(room: { id: string; name: string; kind?: 'dm'; dm?: string[] }): string {
  return isDm(room as never) ? `DM:${room.id}` : roomLabel(room);
}

/** What a room is called to the agents in it: a direct message has no name of its own. */
export function roomLabel(room: { name: string; kind?: 'dm'; dm?: string[] }): string {
  if (room.kind !== 'dm' || !Array.isArray(room.dm)) return room.name;
  return room.name || (room.dm.length > 2 ? 'Group message' : 'Direct message');
}

/** Single-line briefing sent to a member when it joins or its role changes. */
export function buildBriefing(room: ChatRoom, member: ChatMember, nameOf: (id: string) => string, employeeContext = ''): string {
  const seat = (m: ChatMember) => ({
    sessionId: m.sessionId, name: nameOf(m.sessionId), goal: m.goal ?? '', coordinator: m.role === 'coordinator',
  });
  return nativeOffice().officeChatBriefing({
    name: room.name,
    direct: isDm(room) ? { group: room.dm.length > 2, withUser: room.dm.includes(USER_RECIPIENT) } : undefined,
    recipient: seat(member),
    members: room.members.map(seat),
    pins: room.messages.flatMap(m => m.pinned ? [{
      text: m.text, at: m.pinned.at ?? 0, deleted: Boolean(m.deleted),
      coordinatorName: m.pinned.kind === 'agent' ? m.pinned.by : undefined,
    }] : []),
    wakesByMention: wakesByMention(room),
    notifyMentions: member.notify === 'mentions',
    employeeContext,
  });
}

/**
 * Why a session's queued lines are not being typed. A closed category, never pane, composer or message text, so it can be
 * shown to the room and the owner.
 */
export type DeliveryWaitReason =
  | 'paused' | 'delivery_unavailable' | 'hook_unavailable' | 'not_running' | 'dialog_open' | 'working' | 'input_closed' | 'unconfirmed_unread' | 'not_idle'
  | 'composer_text'
  | 'provider_error' | 'restoring' | 'owner_typing';

/** Plain words for each reason, as the member list and `agent chat who` show them. */
export const DELIVERY_WAIT_TEXT: Readonly<Record<DeliveryWaitReason, string>> = {
  paused: 'paused while its plan moves',
  delivery_unavailable: 'chat delivery is unavailable on the server',
  hook_unavailable: "its provider's notification hook has stopped answering",
  not_running: 'its runtime is not running',
  dialog_open: 'a dialog is open in its terminal',
  working: 'busy with a turn',
  input_closed: 'its terminal is not taking chat input',
  unconfirmed_unread: 'earlier lines are unconfirmed and its composer is not provably empty',
  restoring: 'the office is still attaching its terminal after a restart',
  not_idle: 'its terminal was not idle when the line was about to be typed',
  composer_text: 'its terminal is idle but its composer holds text that was not sent',
  owner_typing: 'a person is typing in its terminal, so the line waits until they have been quiet for a while',
  provider_error: 'its last wake ended at once on a provider error, such as a usage limit or a prompt that is too long, so the next one waits a while',
};
/** How long chat lines wait after a person's last keystroke in the member's terminal. */
export const OWNER_TYPING_QUIET_MS = 30_000;
/** The waits a composer that is not empty causes. Only a seat held by one of them is looked at for an unsent wake line. */
const COMPOSER_WAITS: ReadonlySet<DeliveryWaitReason> = new Set(['input_closed', 'unconfirmed_unread', 'not_idle', 'composer_text']);
/** How long after Enter was pressed for an unsent wake line it may be pressed for one again: past the composer check's schedule. */
export const UNSENT_WAKE_RETRY_MS = 2 * 60_000;
/**
 * How long the next wake waits after wakes whose turns ended at once on a provider error, by how many did in a row: 2, 5, 15,
 * then 30 minutes. A turn that started any other way (a model switch, a /compact, the owner's own input) ends the series.
 */
export const WAKE_BACKOFF_MS: readonly number[] = [2 * 60_000, 5 * 60_000, 15 * 60_000, 30 * 60_000];

/** A seat whose waking lines have waited this long, for any reason but a busy turn, is reported (once per wait). */
export const STALLED_ALERT_MS = 10 * 60_000;
/** At most one stalled-seat report per session in this window, so a reason that flips cannot repeat it. */
export const STALLED_REPEAT_MS = 30 * 60_000;

/** A stalled seat: why its waking lines wait, since when, from which rooms, and how many. */
export interface DeliveryStall { reason: DeliveryWaitReason; since: number; roomIds: string[]; waiting: number }

/**
 * Queues per session and flushes them into idle panes. Owns one interval timer;
 * `stop()` clears it.
 */
/** What reaches its member only through the turn summary, never the pane: a briefing or a Reverie notice. */
function carriedByHook(p: { brief?: boolean; notice?: boolean }): boolean {
  return !!p.brief || !!p.notice;
}

interface HookWake {
  generation: string;
  current(): boolean;
  wake: NativeManagedHookWake;
}

export class ChatroomDelivery {
  private queues = new Map<string, Pending[]>();
  private readonly hookWakes = new WeakMap<DeliverySession, HookWake>();
  /** Notices a session lost to the queue bounds since its hook last showed notices (droppedNotices). */
  private noticeDrops = new Map<string, number>();
  private lastDelivered = new Map<string, number>();
  /** The rooms the most recent line written to each session came from (one entry per room, in order of appearance). */
  private lastRooms = new Map<string, { roomIds: string[]; at: number }>();
  private inFlight = new Set<string>();
  /** Sessions whose pane a flush is reading before its checks (preRead); a second flush meanwhile does nothing. */
  private readonly screening = new Set<string>();
  private promptPauses = new Map<string, number>();
  /** The latest reason a session's queue was left untyped, and since when that reason has held; cleared by a written line. */
  private waits = new Map<string, { reason: DeliveryWaitReason; since: number }>();
  /** The wait last reported as stalled for each session, and when. */
  private stalledReported = new Map<string, { since: number; at: number }>();
  /** When Enter was last asked for an unsent wake line of each session (takeUpUnsentWake). */
  private unsentWakeTaken = new Map<string, number>();
  /** Wakes in a row whose turns ended at once on a provider error, the time the next may go in, and whether the newest is counted. */
  private wakeBackoff = new Map<string, { failures: number; until: number; counted: boolean }>();
  private lastWake = new Map<string, string>();

  /** When the oldest line that would wake the session was queued; undefined when none is queued. */
  private oldestWaking(sessionId: string): number | undefined {
    const now = (this.deps.now ?? Date.now)();
    const times = (this.queues.get(sessionId) ?? []).filter((p) => !p.passive && !p.woken).map((p) => p.at ?? now);
    return times.length ? Math.min(...times) : undefined;
  }

  /** A wait is only timed while a waking line is queued: a pause or a busy pane with nothing to type is not one. */
  private noteWait(sessionId: string, reason: DeliveryWaitReason): void {
    if (this.oldestWaking(sessionId) === undefined) {
      this.waits.delete(sessionId);
      return;
    }
    if (this.waits.get(sessionId)?.reason !== reason) this.waits.set(sessionId, { reason, since: (this.deps.now ?? Date.now)() });
    this.checkStalled(sessionId);
  }

  /**
   * Report a seat whose waking lines have waited STALLED_ALERT_MS for anything but a busy turn: once per wait, and at most
   * once per STALLED_REPEAT_MS. It only reports; nothing is typed, cleared or resent.
   */
  private checkStalled(sessionId: string): void {
    const wait = this.waitingFor(sessionId);
    if (!wait || wait.reason === 'working' || !this.deps.onStalled) return;
    const now = (this.deps.now ?? Date.now)();
    if (now - wait.since < STALLED_ALERT_MS) return;
    const last = this.stalledReported.get(sessionId);
    if (last && (last.since === wait.since || now - last.at < STALLED_REPEAT_MS)) return;
    this.stalledReported.set(sessionId, { since: wait.since, at: now });
    const waking = (this.queues.get(sessionId) ?? []).filter((p) => !p.passive && !p.woken);
    this.deps.onStalled(sessionId, { reason: wait.reason, since: wait.since, roomIds: [...new Set(waking.map((p) => p.roomId))], waiting: waking.length });
  }

  /**
   * Why the session's waking lines are still queued, while any are; nothing once they are written or gone. The start is never
   * earlier than the oldest waking line still queued, so lines read, deleted or withdrawn with their room cannot lend their age
   * to a later one held back for the same reason.
   */
  waitingFor(sessionId: string): { reason: DeliveryWaitReason; since: number } | undefined {
    const oldest = this.oldestWaking(sessionId);
    const wait = oldest === undefined ? undefined : this.waits.get(sessionId);
    return wait && oldest !== undefined ? { reason: wait.reason, since: Math.max(wait.since, oldest) } : undefined;
  }

  /** The pane state that keeps a line from being typed now, in the order a person would fix it. */
  private paneWait(
    session: { pid: number | null; isWorking?: boolean; paneDialog?: unknown; canAcceptChatInput?: (screen?: string | null) => boolean },
    screen?: string | null
  ): DeliveryWaitReason | undefined {
    if (session.pid === null) return 'not_running';
    if (session.paneDialog) return 'dialog_open';
    if (session.isWorking) return 'working';
    if (session.canAcceptChatInput?.(screen) === false) return 'input_closed';
    return undefined;
  }

  /**
   * Whether a flush reads the pane off the event loop before its checks: only a session that can, and only when no
   * check that needs no screen already holds the line. Otherwise nothing is awaited and the checks read the pane
   * themselves, as they always did.
   */
  private preReads(session: DeliverySession): boolean {
    return !!session.readScreenStyledAsync && session.pid !== null && !session.paneDialog && !session.isWorking;
  }

  /**
   * The pane's styled screen for the checks a flush makes before it writes, read off the event loop. False when the
   * session's queue changed during the read: the next poll looks again. The write itself reads the pane again, at
   * once, before its first key.
   */
  private async preRead(sessionId: string, session: DeliverySession, queue: Pending[]): Promise<string | null | false> {
    if (this.screening.has(sessionId)) return false;
    this.screening.add(sessionId);
    let screen: string | null;
    try {
      screen = await session.readScreenStyledAsync!();
    } catch {
      screen = null;
    } finally {
      this.screening.delete(sessionId);
    }
    const moved = this.deps.getSession(sessionId) !== session || this.queues.get(sessionId) !== queue ||
      this.inFlight.has(sessionId) || this.promptPauses.has(sessionId) || this.persistenceFailed;
    return moved ? false : screen;
  }

  /**
   * A wake line that was typed and never submitted must not hold the seat for good. The office types the text and its Enter
   * as two steps, and withholds the Enter whenever it cannot see, right then, that the composer holds exactly that text: a
   * pane it could not read (a laptop it had just lost its connection to), a gate that closed while the text settled, a CLI
   * that ignored the Enter. The text then stays in the composer. Every later wake needs an empty composer, so none was ever
   * typed again and the member was unreachable until someone cleared that line by hand.
   *
   * The wake line is the only text delivery types, a constant that carries no message. When it is the WHOLE composer of a
   * pane that is idle in every other respect, the session presses Enter for it (Session.resubmitStranded), under the same
   * rule as any wake: only while the complete composer is still exactly that line. Nothing is typed here and nothing is
   * cleared, so a line a person added to is never touched. The turn that Enter starts reads what is queued; the queue and
   * the unconfirmed earlier lines are left as they are and settle through the member's own read.
   *
   * It is looked for only on a seat whose last attempt was held by a composer that was not empty, so a seat that takes its
   * lines pays nothing for it, and at most once per UNSENT_WAKE_RETRY_MS. The seat's wait keeps its reason and its start: a
   * line that no Enter moves is still reported as stalled.
   */
  private takeUpUnsentWake(sessionId: string, session: DeliverySession): boolean {
    const wait = this.waits.get(sessionId);
    if (!wait || !COMPOSER_WAITS.has(wait.reason) || !session.resubmitStranded) return false;
    const now = (this.deps.now ?? Date.now)();
    if (!nativeOffice().officeChatDeliveryReady(now - (this.lastDelivered.get(sessionId) ?? 0))) return false;
    const before = this.unsentWakeTaken.get(sessionId);
    if (before !== undefined && now - before < UNSENT_WAKE_RETRY_MS) return false;
    let taken = false;
    try {
      taken = session.resubmitStranded(this.lastWake.get(sessionId) ?? batchWake()) === true;
    } catch {
      taken = false;
    }
    if (!taken) return false;
    this.unsentWakeTaken.set(sessionId, now);
    this.lastDelivered.set(sessionId, now);
    this.wakeWent(sessionId);
    this.checkStalled(sessionId);
    return true;
  }

  /**
   * Whether the next wake must wait because the wakes before it failed at once. Observed 2026-11-27: an employee's every turn
   * ended at once on "Prompt is too long · automatic compaction failed: You've hit your Fable limit", and delivery typed the
   * same wake a dozen times into it. Now, when the newest turn on screen is a wake that ended on a provider error row with no
   * tool call or answer, the next wake waits WAKE_BACKOFF_MS by the number of such wakes in a row. Read from the screen each
   * time, so a turn started any other way (a /model, a /compact, the owner's own input) ends the series at once. A pane
   * that cannot be read, or a CLI whose turns this reader does not know, never waits here.
   */
  private failedWakeWait(sessionId: string, session: DeliverySession, now: number, screen?: string | null): boolean {
    const glyph = getCli(session.mode)?.capabilities.workDetect?.promptGlyph ?? '';
    const turn = lastPaneTurn((screen !== undefined ? screen : session.readScreen?.()) ?? null, glyph);
    if (!failedAtOnce(turn) || turn?.prompt !== (this.lastWake.get(sessionId) ?? batchWake())) {
      this.wakeBackoff.delete(sessionId);
      return false;
    }
    let backoff = this.wakeBackoff.get(sessionId);
    if (!backoff?.counted) {
      const failures = (backoff?.failures ?? 0) + 1;
      const delay = WAKE_BACKOFF_MS[Math.min(failures, WAKE_BACKOFF_MS.length) - 1]!;
      backoff = { failures, until: now + delay, counted: true };
      this.wakeBackoff.set(sessionId, backoff);
    }
    return now < backoff.until;
  }

  /** A wake went in: how its turn ends is counted at the next look. */
  private wakeWent(sessionId: string): void {
    const backoff = this.wakeBackoff.get(sessionId);
    if (backoff) backoff.counted = false;
  }

  /** Keep queued chat durable while a migration owns a session's composer. */
  pauseForMigration(sessionId: string): () => void {
    this.promptPauses.set(sessionId, (this.promptPauses.get(sessionId) ?? 0) + 1);
    let released = false;
    return () => {
      if (released) return;
      released = true;
      const count = (this.promptPauses.get(sessionId) ?? 1) - 1;
      if (count > 0) this.promptPauses.set(sessionId, count);
      else this.promptPauses.delete(sessionId);
    };
  }
  /** Held messages dropped for a session (too many, too old, or over the line budget) that its next line has not mentioned yet. */
  private omitted = new Map<string, number>();
  private timer: ReturnType<typeof setInterval> | undefined;
  private persistenceFailed = false;
  /**
   * Durable identities of committed messages that could not be saved while persistence failed. Nothing was typed for
   * them; they are written first when persistence comes back (`resumePersistence`), so the start-up recovery delivers
   * them like any other queued identity. Bounded like the store itself.
   */
  private owed: PendingDelivery[] = [];
  private inspectionHolds = new Map<string, Map<string, DeliveredMessage>>();
  /** Transcript turns that already confirmed a delivery, per session: one turn never confirms two. */
  private confirmedTurns = new Map<string, Set<number>>();
  /** Reads racing pane IO stay durable until both the write and its submit verifier have settled. */
  /** Batch awaiting image I/O: reads, deletion and room removal still withdraw its identities. */
  private preparing = new Map<string, Pending[]>();
  private activeWrites = new Map<string, {
    messages: DeliveredMessage[];
    reads: Map<string, Set<string>>;
  }>();

  holdForInspection(sessionId: string, messages: DeliveredMessage[]): void {
    if (!messages.length) return;
    const held = this.inspectionHolds.get(sessionId) ?? new Map<string, DeliveredMessage>();
    for (const message of messages) held.set(JSON.stringify([message.roomId, message.messageId]), message);
    this.inspectionHolds.set(sessionId, held);
  }

  /**
   * After a line the pane could not confirm, look for it in the session's own transcript a few times, never resending it.
   * A new user turn after `mark` that contains the whole line confirms it like a seen submit; anything else leaves it held.
   */
  private watchTranscript(sessionId: string, mark: TranscriptMark, line: string, messages: DeliveredMessage[], ids: string[]): void {
    const delays = [...(this.deps.transcriptCheckDelaysMs ?? TRANSCRIPT_CHECK_DELAYS_MS)];
    const stillHeld = () => {
      const held = this.inspectionHolds.get(sessionId);
      return !!held && messages.every((m) => held.has(JSON.stringify([m.roomId, m.messageId])));
    };
    const check = async (): Promise<void> => {
      if (!stillHeld()) return;
      // One shared set per session, stored before the read: checks of two identical lines can run at once.
      const consumed = this.confirmedTurns.get(sessionId) ?? new Set<number>();
      this.confirmedTurns.set(sessionId, consumed);
      let turn: number | undefined;
      try { turn = await findDeliveredTurn(mark, line.trim(), consumed); } catch { turn = undefined; }
      if (turn === undefined || !stillHeld() || consumed.has(turn)) { schedule(); return; }
      consumed.add(turn);
      if (consumed.size > 256) consumed.delete(consumed.values().next().value!);
      try { this.durable((store) => store.remove(ids)); } catch { return; }
      this.releaseInspection(sessionId, messages);
      this.deps.onSubmitted?.(sessionId, messages);
    };
    const schedule = () => {
      const delay = delays.shift();
      if (delay === undefined) return;
      const timer = setTimeout(() => { void check(); }, delay);
      timer.unref?.();
    };
    schedule();
  }

  private releaseInspection(sessionId: string, messages: DeliveredMessage[]): void {
    const held = this.inspectionHolds.get(sessionId);
    if (!held) return;
    for (const message of messages) held.delete(JSON.stringify([message.roomId, message.messageId]));
    if (!held.size) this.inspectionHolds.delete(sessionId);
  }

  private durable<T>(action: (store: PendingDeliveryStore) => T): T | undefined {
    if (this.persistenceFailed) throw new Error('Delivery persistence is unavailable');
    const store = this.deps.pendingStore?.();
    if (!store) return;
    try { return action(store); }
    catch (error) {
      this.persistenceFailed = true;
      if (this.timer) clearInterval(this.timer);
      this.timer = undefined;
      this.deps.onPersistenceError?.(error);
      throw error;
    }
  }

  /** Save one new durable identity, or keep it owed while persistence fails. True when it was saved. */
  private saveOrOwe(entry: PendingDelivery): boolean {
    if (!this.persistenceFailed) {
      try {
        this.durable((store) => store.add(entry));
        return true;
      } catch {
        /* durable() has stopped delivery and reported the failure. */
      }
    }
    if (this.owed.length < MAX_OWED_DELIVERIES) this.owed.push(entry);
    else console.error(`[chatroom] delivery to ${entry.sessionId.slice(0, 8)} not recorded: too many owed deliveries`);
    return false;
  }

  /** The pending store cannot be used (it did not open): delivery waits, as after a failed write. */
  holdPersistence(error: unknown): void {
    if (this.persistenceFailed) return;
    this.persistenceFailed = true;
    if (this.timer) clearInterval(this.timer);
    this.timer = undefined;
    this.deps.onPersistenceError?.(error);
  }

  /** Whether delivery waits for its pending store to work again. */
  get persistenceHeld(): boolean {
    return this.persistenceFailed;
  }

  /**
   * Storage works again: write the owed identities, then accept durable writes again. The caller then rebuilds every
   * queue from the store with the start-up recovery. Throws, still held, when an owed identity cannot be written.
   */
  resumePersistence(store: PendingDeliveryStore): void {
    while (this.owed.length) {
      store.add(this.owed[0]);
      this.owed.shift();
    }
    this.persistenceFailed = false;
  }

  private discard(pending: Pending[]): void {
    this.durable((store) => store.remove(pending.flatMap((p) => p.deliveryId ? [p.deliveryId] : [])));
  }

  constructor(private readonly deps: DeliveryDeps) {}

  start(pollMs = DELIVERY_POLL_MS): void {
    if (this.timer) return;
    this.timer = setInterval(() => {
      void this.flushAll().catch(() => undefined); // The durability guard already reports a storage failure.
    }, pollMs);
    this.timer.unref?.();
  }

  stop(): void {
    if (this.timer) clearInterval(this.timer);
    this.timer = undefined;
    this.queues.clear();
    this.lastDelivered.clear();
    this.inspectionHolds.clear();
    this.activeWrites.clear();
    for (const batch of this.preparing.values()) batch.splice(0);
  }

  inspectionFor(sessionId: string): DeliveredMessage[] {
    return [...(this.inspectionHolds.get(sessionId)?.values() ?? [])].map((item) => ({ ...item }));
  }

  /** Read-only message identities from this session's queue, excluding notices and inspection holds. */
  queuedMessagesFor(sessionId: string): DeliveredMessage[] {
    return (this.queues.get(sessionId) ?? []).flatMap((item) =>
      item.messageId === undefined ? [] : [{ roomId: item.roomId, messageId: item.messageId }]
    );
  }

  /** Queued entries still waiting on the pane; a briefing whose wake already went in waits only for the turn summary. */
  pendingFor(sessionId: string): number {
    return (this.queues.get(sessionId) ?? []).filter((p) => !p.woken).length;
  }

  private wakeViaHook(session: DeliverySession): boolean {
    return usesManagedHookWake(session) || this.hookWakes.get(session)?.current() === true;
  }

  /** The provider requests its own notification; the hook never acknowledges a pending message. */
  async waitForHookWake(
    session: DeliverySession,
    generation: string,
    current: () => boolean,
    requestCurrent: () => boolean,
    signal: AbortSignal
  ): Promise<'wake' | 'wait' | 'covered' | 'closed'> {
    if (!current() || !requestCurrent() || signal.aborted) return 'closed';
    let hook = this.hookWakes.get(session);
    if (hook?.generation !== generation || !hook.current()) {
      hook = { generation, current, wake: new (nativeOffice().OfficeManagedHookWake)() };
      this.hookWakes.set(session, hook);
    }
    if (!hook.wake.begin((this.deps.now ?? Date.now)())) return 'covered';
    this.waits.delete(session.id);
    try {
      for (let wait = hook.wake.nextCheck(); wait != null; wait = hook.wake.nextCheck()) {
        if (!current() || !requestCurrent() || signal.aborted) return 'closed';
        if (this.deps.handoffPending && await this.deps.handoffPending(session.id)) {
          await delay(wait, undefined, { signal });
          continue;
        }
        if (!current() || !requestCurrent() || signal.aborted) return 'closed';
        if (this.offerHookWake(session, hook)) return 'wake';
        await delay(wait, undefined, { signal });
      }
      return 'wait';
    } catch (cause) {
      if (signal.aborted) return 'closed';
      throw cause;
    } finally {
      hook.wake.end();
    }
  }

  private offerHookWake(session: DeliverySession, hook: HookWake): boolean {
    const id = session.id;
    if (this.inFlight.has(id) || this.promptPauses.has(id) || this.persistenceFailed ||
        this.deps.isReady?.() === false || this.deps.restoring?.(id) ||
        session.pid == null || session.isWorking || session.paneDialog) return false;
    const now = (this.deps.now ?? Date.now)();
    if (!hook.wake.canOffer(now)) return false;
    const pending = this.queues.get(id)?.some((item) =>
      !item.passive && !item.woken && this.deps.allowFragment?.(id, item.roomId, item.messageId) !== false);
    return pending === true && hook.wake.offer(now);
  }

  /** A pull read acknowledges exactly the messages returned, never an entire time range. */
  acknowledgeRead(sessionId: string, roomId: string, messageIds: string[]): void {
    const writing = this.activeWrites.get(sessionId);
    const immediate = messageIds.filter((id) => {
      if (!writing?.messages.some((m) => m.roomId === roomId && m.messageId === id)) return true;
      const reads = writing.reads.get(roomId) ?? new Set<string>();
      reads.add(id);
      writing.reads.set(roomId, reads);
      return false;
    });
    this.durable((store) => store.acknowledge(sessionId, roomId, immediate));
    this.releaseInspection(sessionId, immediate.map((messageId) => ({ roomId, messageId })));
    const read = new Set(messageIds);
    const preparing = this.preparing.get(sessionId);
    if (preparing) preparing.splice(0, preparing.length, ...preparing.filter(p => !(p.roomId === roomId && p.messageId && read.has(p.messageId))));
    const queue = this.queues.get(sessionId);
    const session = this.deps.getSession(sessionId);
    const hook = session && this.hookWakes.get(session);
    const offeredAt = hook?.current() ? hook.wake.offeredAt : undefined;
    if (queue && offeredAt != null) {
      const delivered = queue.filter((item) => !item.notice && item.roomId === roomId && item.messageId && read.has(item.messageId));
      this.noteReceived(sessionId, delivered);
      if (delivered.some((item) => !item.passive)) {
        const last = this.lastRooms.get(sessionId);
        const rooms = last?.at === offeredAt ? last.roomIds : [];
        this.lastRooms.set(sessionId, { roomIds: [...new Set([...rooms, roomId])], at: offeredAt });
      }
    }
    // A notice about a message is not that message: reading the message leaves the notice for the hook.
    if (queue) this.queues.set(sessionId, queue.filter((p) => p.notice || !(p.roomId === roomId && p.messageId && read.has(p.messageId))));
  }

  /** Drop a session's queue (it left the room, or was deleted). */
  forget(sessionId: string): void {
    this.durable((store) => store.forget(sessionId));
    this.noticeDrops.delete(sessionId);
    this.inspectionHolds.delete(sessionId);
    this.activeWrites.delete(sessionId);
    this.queues.delete(sessionId);
    this.preparing.get(sessionId)?.splice(0);
    this.lastDelivered.delete(sessionId);
    this.lastWake.delete(sessionId);
    this.lastRooms.delete(sessionId);
    this.omitted.delete(sessionId);
    this.waits.delete(sessionId);
    this.unsentWakeTaken.delete(sessionId);
    this.wakeBackoff.delete(sessionId);
  }

  /**
   * The rooms the last delivery to a session came from: one id when its prompt was about a single room, several when one prompt
   * bundled messages from more than one, none before anything was delivered. This is what \`chat say\` with no --room replies to.
   */
  lastDeliveryRooms(sessionId: string): { roomIds: string[]; at: number } | undefined {
    const last = this.lastRooms.get(sessionId);
    if (!last) return undefined;
    // An old default is no default: after this long the member must name the room.
    return (this.deps.now ?? Date.now)() - last.at > LAST_DELIVERY_WINDOW_MS ? undefined : last;
  }

  enqueue(
    sessionId: string,
    room: { id: string; name: string; kind?: 'dm'; dm?: string[] },
    text: string | (() => string),
    options: { brief?: boolean; notice?: boolean; localImages?: boolean; messageId?: string; passive?: boolean; noReply?: boolean; durable?: boolean; deliveryId?: string; at?: number } = {}
  ): void {
    if (this.deps.allowFragment?.(sessionId, room.id, options.messageId) === false) {
      if (options.deliveryId) this.durable((store) => store.remove([options.deliveryId!]));
      return;
    }
    if (this.deps.isReady?.() !== false && !this.deps.getSession(sessionId) && !this.deps.restoring?.(sessionId)) {
      this.forget(sessionId);
      return;
    }
    let queue = this.queues.get(sessionId) ?? [];
    // A recovered identity that is queued already (posted while its terminal was being restored) is queued once.
    const queued = (p: Pending) => p.deliveryId === options.deliveryId;
    if (options.deliveryId && (queue.some(queued) || this.preparing.get(sessionId)?.some(queued))) return;
    if (options.brief) queue = queue.filter((p) => !(p.brief && p.roomId === room.id));
    const at = options.at ?? (this.deps.now ?? Date.now)();
    const deliveryId = options.deliveryId ?? (options.durable && options.messageId && this.deps.pendingStore ? randomUUID() : undefined);
    // The message is committed: an identity that cannot be saved now is owed, never lost, and nothing is typed for it.
    if (deliveryId && options.messageId && !options.deliveryId && !this.saveOrOwe({
      id: deliveryId, sessionId, roomId: room.id, messageId: options.messageId,
      passive: !!options.passive, at, state: 'queued',
    })) return;
    // In the order the messages were posted: one recovered from before a restart goes ahead of those posted since.
    const before = queue.findIndex((p) => p.at !== undefined && p.at > at);
    queue.splice(before < 0 ? queue.length : before, 0, { deliveryId, roomId: room.id, roomName: deliveryRoomName(room), text, localImages: options.localImages, brief: options.brief, notice: options.notice, noticeId: options.notice ? randomUUID() : undefined, messageId: options.messageId, passive: options.passive, noReply: options.noReply, at });
    const candidates = queue.slice();
    if (options.passive) {
      // Older read-later fragments go first, so a quiet member never loses a wake-up message to a pile of them.
      let extra = queue.filter((p) => p.passive).length - MAX_PASSIVE_PER_SESSION;
      if (extra > 0) {
        this.omitted.set(sessionId, (this.omitted.get(sessionId) ?? 0) + extra);
        queue = queue.filter((p) => !(p.passive && extra-- > 0));
      }
    }
    if (options.notice) queue = this.boundNotices(sessionId, queue);
    // Over the bound: the read-later context goes first (oldest first); a message that wakes the member, an @mention or an addressed
    // one is only dropped when nothing held is left (and then the oldest, as the bound always did).
    let over = queue.length - MAX_PENDING_PER_SESSION;
    if (over > 0) {
      const held = queue.filter((p) => p.passive).length;
      const dropHeld = Math.min(over, held);
      if (dropHeld > 0) {
        let n = dropHeld;
        this.omitted.set(sessionId, (this.omitted.get(sessionId) ?? 0) + dropHeld);
        queue = queue.filter((p) => !(p.passive && n-- > 0));
        over -= dropHeld;
      }
      if (over > 0) {
        const lost = queue.slice(0, over).filter((p) => p.notice).length;
        if (lost) this.noticeDrops.set(sessionId, (this.noticeDrops.get(sessionId) ?? 0) + lost);
        queue.splice(0, over);
      }
    }
    this.discard(candidates.filter((p) => !queue.includes(p)));
    this.queues.set(sessionId, queue);
    // A passive fragment alone never wakes the pane: only the flush that a waking fragment asks for types anything.
    if (options.passive) return;
    // Deferred, so a burst of changes in one request (a room created with all its
    // members) is described once, by briefings rendered after the burst.
    setTimeout(() => {
      void this.flush(sessionId).catch(() => undefined); // The durability guard already reports a storage failure.
    }, 0).unref?.();
  }

  /** Does the session still have an undelivered briefing for this room? */
  hasPendingBrief(sessionId: string, roomId: string): boolean {
    return !!this.queues.get(sessionId)?.some((p) => p.brief && p.roomId === roomId);
  }

  /** The briefings still waiting for this session, rendered now; they stay queued until briefShown. */
  pendingBriefs(sessionId: string): Array<{ roomId: string; roomName: string; text: string }> {
    return (this.queues.get(sessionId) ?? [])
      .filter((p) => p.brief)
      .map((p) => ({ roomId: p.roomId, roomName: p.roomName, text: pendingText(p) }));
  }

  /** Keep at most MAX_NOTICES_PER_SESSION notices, dropping the oldest and counting them for the next notice block. */
  private boundNotices(sessionId: string, queue: Pending[]): Pending[] {
    let extra = queue.filter((p) => p.notice).length - MAX_NOTICES_PER_SESSION;
    if (extra <= 0) return queue;
    this.noticeDrops.set(sessionId, (this.noticeDrops.get(sessionId) ?? 0) + extra);
    return queue.filter((p) => !(p.notice && extra-- > 0));
  }

  /**
   * The notices still waiting for this session, oldest first, each with the text still owed (after `lead`, the reopening of a
   * quoted string the last part closed); they stay queued until noticesShown.
   */
  pendingNotices(sessionId: string): Array<{ id: string; roomId: string; roomName: string; text: string; continued: boolean; lead: number }> {
    return (this.queues.get(sessionId) ?? [])
      .filter((p) => p.notice)
      .map((p) => {
        const from = p.noticeShownChars ?? 0;
        const lead = p.noticeReopen ? QUOTE_REOPEN : '';
        return { id: p.noticeId!, roomId: p.roomId, roomName: p.roomName, text: lead + pendingText(p).slice(from), continued: from > 0, lead: lead.length };
      });
  }

  /**
   * The hook payload carried the next `chars` of this notice's owed text, not all of it: the notice stays queued under the same
   * identity with the rest owed, its text fixed as first rendered so the parts join up.
   */
  noticeContinued(sessionId: string, id: string, chars: number, reopen: boolean): void {
    const p = this.queues.get(sessionId)?.find((q) => q.notice && q.noticeId === id);
    if (!p) return;
    this.noticeDrops.delete(sessionId);
    p.text = pendingText(p);
    p.noticeShownChars = Math.min(p.text.length, (p.noticeShownChars ?? 0) + chars);
    p.noticeReopen = reopen;
  }

  /** How many older notices this session lost to MAX_NOTICES_PER_SESSION since its hook last showed notices. */
  droppedNotices(sessionId: string): number {
    return this.noticeDrops.get(sessionId) ?? 0;
  }

  /** Exactly these notices were included in the session's own hook payload, so they are delivered; the rest stay. */
  noticesShown(sessionId: string, ids: readonly string[]): void {
    this.noticeDrops.delete(sessionId);
    const queue = this.queues.get(sessionId);
    if (!queue) return;
    const kept = queue.filter((p) => !(p.notice && ids.includes(p.noticeId!)));
    if (kept.length) this.queues.set(sessionId, kept);
    else this.queues.delete(sessionId);
  }

  /** These rooms' briefings were included in the session's own hook payload, so they are delivered. */
  briefShown(sessionId: string, roomIds: readonly string[]): void {
    const queue = this.queues.get(sessionId);
    if (!queue) return;
    const left = queue.filter((p) => !(p.brief && roomIds.includes(p.roomId)));
    if (left.length) this.queues.set(sessionId, left);
    else this.queues.delete(sessionId);
  }

  /**
   * Drop undelivered entries for a room (deleted), or for one session in it (it
   * left), so a pane never receives a briefing or message for a room it is no
   * longer in.
   */
  /** Withdraw a message's fragments that have not been typed into a pane yet (a delete cannot unsend the rest). */
  dropMessage(roomId: string, messageId: string): void {
    this.durable((store) => store.forget(undefined, roomId, messageId));
    for (const batch of this.preparing.values()) batch.splice(0, batch.length,
      ...batch.filter(p => !(p.roomId === roomId && p.messageId === messageId)));
    for (const id of this.inspectionHolds.keys()) this.releaseInspection(id, [{ roomId, messageId }]);
    for (const [id, writing] of this.activeWrites) {
      writing.messages = writing.messages.filter((m) => !(m.roomId === roomId && m.messageId === messageId));
      writing.reads.get(roomId)?.delete(messageId);
      if (!writing.messages.length) this.activeWrites.delete(id);
    }
    for (const [id, queue] of this.queues) {
      const kept = queue.filter((p) => !(p.roomId === roomId && p.messageId === messageId));
      if (kept.length) this.queues.set(id, kept);
      else this.queues.delete(id);
    }
  }

  dropRoom(roomId: string, sessionId?: string): void {
    this.durable((store) => store.forget(sessionId, roomId));
    for (const [id, batch] of this.preparing) if (!sessionId || id === sessionId)
      batch.splice(0, batch.length, ...batch.filter(p => p.roomId !== roomId));
    for (const [id, held] of this.inspectionHolds) {
      if (!sessionId || sessionId === id) this.releaseInspection(id, [...held.values()].filter((p) => p.roomId === roomId));
    }
    for (const [id, writing] of this.activeWrites) {
      if (sessionId && id !== sessionId) continue;
      writing.messages = writing.messages.filter((m) => m.roomId !== roomId);
      writing.reads.delete(roomId);
      if (!writing.messages.length) this.activeWrites.delete(id);
    }
    for (const [id, queue] of this.queues) {
      if (sessionId && id !== sessionId) continue;
      const kept = queue.filter((p) => p.roomId !== roomId);
      if (kept.length) this.queues.set(id, kept);
      else this.queues.delete(id);
    }
  }

  /** Queue `message` for each pane recipient, rendered from that recipient's point of view. */
  deliverMessage(
    room: ChatRoom,
    message: ChatMessage,
    recipients: string[],
    nameOf: (id: string) => string,
    awake?: Set<string>,
    noReply = false
  ): void {
    for (const id of recipients) {
      this.enqueue(id, room, renderForRecipient(room, message, id, nameOf), {
        messageId: message.id,
        localImages: message.attachments?.some(isChatRaster),
        durable: true,
        ...(noReply ? { noReply: true } : {}),
        ...(awake && !awake.has(id) && !this.deps.forceWake?.(id, room.id, message.id) ? { passive: true } : {}),
      });
    }
  }

  applyAlertPolicy(sessionId: string): void {
    const queue = this.queues.get(sessionId);
    if (!queue) return;
    const blocked = queue.filter((p) => this.deps.allowFragment?.(sessionId, p.roomId, p.messageId) === false);
    this.discard(blocked);
    const kept = queue.filter((p) => !blocked.includes(p));
    if (kept.length) this.queues.set(sessionId, kept);
    else this.queues.delete(sessionId);
  }

  async flushAll(): Promise<void> {
    try {
      this.deps.beforeFlushAll?.();
    } catch {
      /* A look at what waits changes no queue. */
    }
    const sessions = new Set([...this.queues.keys(), ...this.inspectionHolds.keys()]);
    await Promise.all([...sessions].map((id) => this.flush(id)));
  }

  /** Write the session's queue as one line if its pane is up and not mid-turn. */
  async flush(sessionId: string): Promise<boolean> {
    if (this.deps.handoffPending && await this.deps.handoffPending(sessionId)) {
      this.noteWait(sessionId, 'paused');
      return false;
    }
    if (this.promptPauses.has(sessionId)) {
      this.noteWait(sessionId, 'paused');
      return false;
    }
    if (this.persistenceFailed || this.deps.isReady?.() === false) {
      this.noteWait(sessionId, 'delivery_unavailable');
      return false;
    }
    // Also while its terminal object exists but the attach that made it has not finished: what was unconfirmed
    // before the restart is held for inspection only once it has.
    if (this.deps.restoring?.(sessionId)) {
      this.noteWait(sessionId, 'restoring');
      return false;
    }
    const session = this.deps.getSession(sessionId);
    if (!session) {
      this.forget(sessionId);
      return false;
    }
    // A managed continuation uses its hook even before the first poll. The
    // pending queue settles on an exact read from the original worker.
    const hook = this.hookWakes.get(session);
    if (hook?.current()) {
      if (hook.wake.unavailable((this.deps.now ?? Date.now)()))
        this.noteWait(sessionId, 'hook_unavailable');
      return false;
    }
    if (usesManagedHookWake(session)) {
      this.noteWait(sessionId, 'hook_unavailable');
      return false;
    }
    const queue = this.queues.get(sessionId);
    if (this.persistenceFailed || !queue || queue.length === 0 || this.inFlight.has(sessionId)) return false;
    const blocked = queue.filter((p) => this.deps.allowFragment?.(sessionId, p.roomId, p.messageId) === false);
    if (blocked.length) {
      this.discard(blocked);
      queue.splice(0, queue.length, ...queue.filter((p) => !blocked.includes(p)));
      if (!queue.length) { this.queues.delete(sessionId); return false; }
    }
    // Read-later fragments alone stay queued (they wait for a message that wakes this member); stale ones are dropped.
    const nowMs = (this.deps.now ?? Date.now)();
    const fresh = queue.filter((p) => !p.passive || nowMs - (p.at ?? nowMs) <= PASSIVE_MAX_AGE_MS);
    if (fresh.length !== queue.length) {
      this.discard(queue.filter((p) => !fresh.includes(p)));
      this.omitted.set(sessionId, (this.omitted.get(sessionId) ?? 0) + queue.length - fresh.length);
      queue.splice(0, queue.length, ...fresh);
      if (!queue.length) this.queues.delete(sessionId);
    }
    if (!queue.some((p) => !p.passive && !p.woken)) return false;
    if (!paneAcceptsChat(session.mode)) {
      // Never type into a shell (or unknown) pane; its queue is dropped, not held for later.
      this.discard(queue);
      this.queues.delete(sessionId);
      return false;
    }
    if (!paneWakes(session.mode)) {
      // No empty composer can be proven for this CLI, so nothing is typed at all. Its member gets the messages through the
      // harness hooks on its next turn: messages stay in the room history and their queue is dropped, but a briefing or a
      // notice exists only here, so it stays queued for the turn summary (as if woken: it neither wakes the member nor counts
      // as stalled).
      const hookItems = queue.filter(carriedByHook);
      this.discard(queue.filter((p) => !carriedByHook(p)));
      for (const b of hookItems) b.woken = true;
      if (hookItems.length) this.queues.set(sessionId, hookItems);
      else this.queues.delete(sessionId);
      return false;
    }
    const screen = this.preReads(session) ? await this.preRead(sessionId, session, queue) : undefined;
    if (screen === false || this.wakeViaHook(session)) return false;
    const paneWait = this.paneWait(session, screen);
    // A composer that is not empty closes chat input, and the one thing that may be sitting in it is looked at first.
    if (paneWait !== 'input_closed' && paneWait) {
      this.noteWait(sessionId, paneWait);
      return false;
    }
    if (this.takeUpUnsentWake(sessionId, session)) return false;
    if (paneWait) {
      this.noteWait(sessionId, paneWait);
      return false;
    }
    // Unconfirmed earlier lines are never typed again. While any is unread, a new line goes in only when the pane is idle and
    // its composer is provably empty: an unsent earlier line cannot be sitting there to be submitted with it. Without that proof
    // the session waits, as before. A seat that never gets a line could never learn to read what is held.
    const held = this.inspectionHolds.get(sessionId)?.size ?? 0;
    if (held && session.composerProvablyIdle?.(screen) !== true) {
      this.noteWait(sessionId, 'unconfirmed_unread');
      return false;
    }
    // A person typing in this terminal comes first: a line typed now would land in, or next to, what they are writing.
    if (session.userTypedWithin?.(OWNER_TYPING_QUIET_MS)) {
      this.noteWait(sessionId, 'owner_typing');
      return false;
    }
    const now = (this.deps.now ?? Date.now)();
    const last = this.lastDelivered.get(sessionId) ?? 0;
    if (!nativeOffice().officeChatDeliveryReady(now - last)) return false;
    if (this.failedWakeWait(sessionId, session, now, screen)) {
      this.noteWait(sessionId, 'provider_error');
      return false;
    }
    // Briefings and notices stay queued for the member's turn summary, even while this wake is in flight (its own prompt hook
    // can read them before the write returns); the wake stands for them but does not carry them.
    const hookItems = queue.filter(carriedByHook);
    const batch = queue.filter((p) => !carriedByHook(p));
    if (hookItems.length) this.queues.set(sessionId, hookItems);
    else this.queues.delete(sessionId);
    // The messages that wake the member must fit in the line: keep the newest read-later ones up to half of it, drop the older ones
    // (they stay in the room history, `chat read`).
    // What wakes the member comes first: the held context only gets the room left after those (at most half the line), so the real
    // message is never pushed to a second delivery.
    const wakingChars = batch.reduce((n, p) => (p.passive ? n : n + pendingText(p).length + 3), 0);
    let budget = Math.max(0, Math.min(Math.floor(MAX_DELIVERY_CHARS / 2), MAX_DELIVERY_CHARS - wakingChars - 300));
    for (let i = batch.length - 1; i >= 0; i--) {
      if (!batch[i].passive) continue;
      budget -= pendingText(batch[i]).length;
      if (budget < 0) {
        this.discard([batch[i]]);
        batch.splice(i, 1);
        this.omitted.set(sessionId, (this.omitted.get(sessionId) ?? 0) + 1);
      }
    }
    // Dropped messages are not announced in the pane: once this wake goes in, the member's hook says how many (below).
    const lost = this.omitted.get(sessionId) ?? 0;
    this.omitted.delete(sessionId);
    this.inFlight.add(sessionId);
    this.preparing.set(sessionId, batch);
    const originalPid = session.pid;
    let attempted = 0;
    let submitted = false;
    let finishWrite = () => {};
    let ioDone = false;
    let writeOk = false;
    try {
      // Mark the transcript before anything can be typed: only a turn written after this point can confirm the line. It is
      // taken before the image awaits below, so the reads, deletions and pane checks that follow them also cover it.
      let mark: TranscriptMark | undefined;
      if (session.claudeTranscript) {
        try {
          const transcript = await session.claudeTranscript();
          mark = transcript ? await markTranscript(transcript) : undefined;
        } catch { mark = undefined; }
      }
      if (this.wakeViaHook(session)) {
        this.requeue(sessionId, batch);
        if (lost > 0) this.omitted.set(sessionId, (this.omitted.get(sessionId) ?? 0) + lost);
        return false;
      }
      const rejected = batch.filter(item => item.messageId && this.deps.messageVisible?.(sessionId, item.roomId, item.messageId) === false);
      this.discard(rejected);
      batch.splice(0, batch.length, ...batch.filter(item => !rejected.includes(item)));
      if (!batch.some((p) => !p.passive) && !hookItems.some((b) => !b.woken)) {
        if (lost > 0) this.omitted.set(sessionId, (this.omitted.get(sessionId) ?? 0) + lost);
        this.requeue(sessionId, batch);
        return false;
      }
      // Image HTTP can yield to a read, room removal, plan move or another turn.
      // No pane attempt or uncertainty barrier exists yet, so a held batch stays queued.
      const lateWait = this.promptPauses.has(sessionId) ? 'paused'
        : this.deps.getSession(sessionId) !== session || session.pid !== originalPid ? 'not_running' : this.paneWait(session);
      if (lateWait) {
        this.requeue(sessionId, batch);
        this.noteWait(sessionId, lateWait); // after the requeue: the batch is off the queue until then
        return false;
      }
      this.preparing.delete(sessionId);
      const ids = batch.flatMap((p) => p.deliveryId ? [p.deliveryId] : []);
      const claim = ids.length ? this.durable((store) => store.claim(sessionId, ids)) : undefined;
      if (ids.length && !claim?.prompt) {
        const rejected = new Set(claim?.staleIds ?? []);
        if (lost > 0) this.omitted.set(sessionId, (this.omitted.get(sessionId) ?? 0) + lost);
        this.requeue(sessionId, batch.filter((p) => !p.deliveryId || !rejected.has(p.deliveryId)));
        return false;
      }
      this.lastDelivered.set(sessionId, now);
      // One wake stands for the whole batch; none of its text is typed.
      const taken = batch.length;
      // Every chat message the wake stands for, read-later ones included.
      const carried: DeliveredMessage[] = batch
        .slice(0, taken)
        .filter((p): p is Pending & { messageId: string } => p.messageId !== undefined)
        .map((p) => ({ roomId: p.roomId, messageId: p.messageId }));
      this.holdForInspection(sessionId, carried);
      const writing = { messages: carried, reads: new Map<string, Set<string>>() };
      if (carried.length) this.activeWrites.set(sessionId, writing);
      let outcomeSeen = false;
      let finished = false;
      finishWrite = () => {
        // A successful write can arm asynchronous Enter retries. A read cannot release
        // that barrier until the verifier reports its terminal outcome too.
        if (finished || !ioDone || (writeOk && !outcomeSeen && carried.length)) return;
        finished = true;
        if (this.activeWrites.get(sessionId) !== writing) return;
        this.activeWrites.delete(sessionId);
        for (const [roomId, read] of writing.reads) this.acknowledgeRead(sessionId, roomId, [...read]);
      };
      attempted = taken;
      let refused: 'busy' | 'composer_text' | undefined;
      // Only into an idle pane whose composer is provably empty; otherwise nothing is typed and the batch waits. The typed line
      // is the one constant wake, never room content or message pointers: what the messages say reaches the agent through its
      // hooks (`reverie agent chat summary --hook-event`) on the turn this wake starts, or on a running turn's next hook. A
      // constant line also leaves nothing to concatenate: a wake left unsent is the whole composer, which the office submits.
      const wake = batchWake();
      const ok = await session.writeViaMux(`${wake}\r`, {
        opencodeGuard: true,
        requireEmptyComposer: true,
        requireIdle: true,
        writeGate: () => !this.wakeViaHook(session),
        onIdleRefused: (reason) => { refused = reason ?? 'busy'; },
        onOutcome: (outcome) => {
          if (finished || (carried.length && this.activeWrites.get(sessionId) !== writing)) return;
          outcomeSeen = true;
          if (outcome === 'submitted') {
            submitted = true;
            this.durable((store) => store.remove(ids));
            this.releaseInspection(sessionId, carried);
            if (carried.length) this.deps.onSubmitted?.(sessionId, carried);
          }
          else if (outcome === 'stranded') {
            this.deps.onStranded?.(sessionId, carried);
          }
          else if (carried.length) {
            this.deps.onUncertain?.(sessionId, carried);
          }
          if (outcome !== 'submitted' && mark && carried.length) this.watchTranscript(sessionId, mark, wake, carried, ids);
          finishWrite();
        },
      });
      writeOk = ok;
      // Only what was really written counts: the rooms of the fragments in this line, not of the ones left for the next.
      // Only chat messages count (they carry a message id): a re-briefing or a system notice about another room must not move the
      // room a reply goes to.
      // Read-later fragments riding along do not count either: the room to answer is the one whose message woke the member.
      const chat = batch.slice(0, taken).filter((p) => !p.passive && p.messageId !== undefined);
      if (ok && chat.length) this.lastRooms.set(sessionId, { roomIds: [...new Set(chat.map((p) => p.roomId))], at: now });
      // Each room whose message was in the line has a turn starting for this member (the page shows "is thinking" there).
      if (ok) for (const roomId of new Set(chat.map((p) => p.roomId))) this.deps.onWoken?.(sessionId, roomId, now);
      if (ok) {
        this.lastWake.set(sessionId, wake);
        this.noteReceived(sessionId, batch.slice(0, taken));
      }
      if (ok) this.waits.delete(sessionId);
      if (ok) this.wakeWent(sessionId);
      if (ok) for (const b of hookItems) b.woken = true;
      if (ok && lost > 0 && batch[0]) {
        // This wake stands for the count too: it waits, woken, for the member's hook.
        const held = this.queues.get(sessionId) ?? [];
        held.push({ roomId: batch[0].roomId, roomName: batch[0].roomName, notice: true, noticeId: randomUUID(), woken: true,
          text: `SYSTEM: ${lost} earlier message${lost === 1 ? '' : 's'} not shown (read them with reverie agent chat read)` });
        this.queues.set(sessionId, this.boundNotices(sessionId, held));
      }
      if (!ok && refused && !submitted) {
        // Refused at the write before any key (not idle, or the composer not provably empty): nothing reached the pane,
        // so these identities are queued again rather than made uncertain.
        this.durable((store) => store.requeueUnissued(sessionId, ids));
        this.releaseInspection(sessionId, carried);
        if (lost > 0) this.omitted.set(sessionId, (this.omitted.get(sessionId) ?? 0) + lost);
        this.requeue(sessionId, batch);
        // A composer that merely holds text is not a busy terminal, and is reported as what it is.
        this.noteWait(sessionId, refused === 'composer_text' ? 'composer_text' : 'not_idle'); // after the requeue
        return false;
      }
      if (!ok) {
        // sendInput can type successfully and then fail Enter. Keep uncertainty unless a receipt
        // proves submission; no existing boolean return proves that the pane received no text.
        if (!submitted) {
          this.deps.onUncertain?.(sessionId, carried);
          if (mark && carried.length && !outcomeSeen) this.watchTranscript(sessionId, mark, wake, carried, ids);
        }
        if (taken < batch.length) this.requeue(sessionId, batch.slice(taken));
      }
      else if (taken < batch.length) this.requeue(sessionId, batch.slice(taken));
      return ok;
    } catch {
      // An exception can follow a partial paste. Keep its identities uncertain and do not paste twice.
      if (attempted > 0) {
        const messages = batch.slice(0, attempted)
          .flatMap((p) => p.messageId ? [{ roomId: p.roomId, messageId: p.messageId }] : []);
        if (!submitted) {
          this.deps.onUncertain?.(sessionId, messages);
        }
        if (attempted < batch.length) this.requeue(sessionId, batch.slice(attempted));
      } else if (!this.persistenceFailed) this.requeue(sessionId, batch);
      return false;
    } finally {
      this.preparing.delete(sessionId);
      ioDone = true;
      try { finishWrite(); }
      finally { this.inFlight.delete(sessionId); }
    }
  }

  /** Who received this message, by `roomId:messageId`. In memory and bounded. */
  private readonly received = new Map<string, Set<string>>();

  /** Sessions that have this message queued for their pane and not yet written. */
  queuedFor(roomId: string, messageId: string): string[] {
    return [...this.queues].filter(([, queue]) => queue.some((p) => p.roomId === roomId && p.messageId === messageId)).map(([id]) => id);
  }

  /** Sessions that received a wake line for the message or read it through the hook path. */
  receivedBy(roomId: string, messageId: string): string[] {
    return [...(this.received.get(`${roomId}:${messageId}`) ?? [])];
  }

  private noteReceived(sessionId: string, delivered: Pending[]): void {
    for (const p of delivered) {
      if (p.messageId === undefined) continue;
      const key = `${p.roomId}:${p.messageId}`;
      const who = this.received.get(key) ?? new Set<string>();
      who.add(sessionId);
      this.received.delete(key); // re-insert: the map's order is the age order
      this.received.set(key, who);
    }
    while (this.received.size > MAX_RECEIVED_TRACKED) this.received.delete(this.received.keys().next().value as string);
  }

  private requeue(sessionId: string, batch: Pending[]): void {
    const queue = [...batch, ...(this.queues.get(sessionId) ?? [])];
    if (queue.length > MAX_PENDING_PER_SESSION) {
      this.discard(queue.splice(0, queue.length - MAX_PENDING_PER_SESSION));
    }
    this.queues.set(sessionId, queue);
  }
}
