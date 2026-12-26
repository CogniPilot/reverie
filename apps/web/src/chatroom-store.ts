/**
 * @fileoverview Chatrooms: a shared conversation between the user and a set of
 * sessions, one of which may be appointed coordinator.
 *
 * Pure state plus a persistence adapter. The store knows nothing about panes or
 * SSE; `chatroom-delivery.ts` turns a posted message into pane input and the
 * route module broadcasts. Rooms persist to `chatrooms.json` in the instance data
 * dir (mode 0600, tmp+rename), because messages can carry anything a prompt can.
 *
 * Model:
 * - A room has members (session ids), each with a role (`coordinator` | `agent`)
 *   and a short synopsis: `goal` and `progress`, written by the agent itself or
 *   by the user.
 * - A message comes from the user, a member session, or the system (joins,
 *   appointments). It goes to everyone (`to: 'all'`) or to a list of recipients,
 *   where a recipient is a member session id or the literal `user`.
 * - At most one coordinator per room; appointing a new one demotes the old.
 * - A direct message is a room with `kind: 'dm'` and its participants in `dm`
 *   (sorted: `user` and/or session ids). Its `members` are the participant sessions;
 *   the user is implicit in every room, so the user reads every DM. A DM has no
 *   coordinator. A two-person DM is unique per pair, has no name of its own (the label
 *   comes from the participants) and stays between those two: once one has left,
 *   nobody posts. A group DM may be named, takes new
 *   participants and lets one leave, and any number of them may share people.
 * - An ordinary room sits in a `workspace` (a Reverie case or project; the rail icon)
 *   under an optional `category`, and can be archived: read-only, kept for history.
 * - `userReadAt` is the user's read cursor; `unreadFor()` counts what came after it.
 */

import { recentMessages } from './chat-window.js';
import { isDm } from './chatroom-delivery-policy.js';
import { nativeOffice, type ChatHistoryRequest, type ExactReadKey } from './owner-auth/native-module.js';
import type { RoomOverride } from './roles.js';
import fs from 'node:fs/promises';
import { dirname } from 'node:path';

export type ChatRole = 'coordinator' | 'agent';

export interface ChatMember {
  sessionId: string;
  role: ChatRole;
  goal: string;
  /** One emoji or a 1-2 character glyph shown as the member's avatar; absent = initial on its accent colour. */
  icon?: string;
  /** The member's profile image (`/api/avatars/<id>?v=<ms>`), shown instead of `icon` when set. */
  avatar?: string;
  /**
   * This member answers spoken turns (push-to-talk through the local voice service).
   * Set explicitly by the user or the coordinator; never inferred from a name.
   */
  voice?: true;
  /**
   * Posts to the room but never receives deliveries: a non-agent session (a shell running a
   * watcher) whose pane must not be typed into. Only the user adds one.
   */
  postOnly?: true;
  /**
   * The agent session that added this member (a coordinator's add, a room it created, an invite).
   * Absent when the user, the host or a service added it, or for members older than this field.
   * Owner sign-in counts only owner-made seats when deciding which agent may type into which session.
   */
  addedBy?: string;
  /**
   * `mentions`: this member chose to be woken only by what is meant for it (a direct @name, a reply to its message, a message
   * addressed to it, and always the owner); everything else still reaches it with its next prompt. Absent = woken as the room says.
   */
  notify?: 'mentions';
  progress: string;
  /** A short "away" note others see next to the name ("back at 3"); absent = here. */
  away?: string;
  joinedAt: number;
  updatedAt: number;
  /** The last name its session was seen with, so a member whose session is gone keeps its name instead of showing an id. */
  lastName?: string;
}

/**
 * Set server-side only (owner-auth/marks.ts): a cookie-verified owner typed (or said) this user
 * message. Absent on every other message; a user message without it is the owner by absence only.
 */
export type ChatOwnerMark = 'owner_typed' | 'owner_spoken';

export type ChatSender =
  | { kind: 'user'; name: string; mark?: ChatOwnerMark; humanId?: string }
  | { kind: 'human'; name: string; humanId: string; access: 'limited' }
  | {
      kind: 'external';
      name: string;
      provider: 'slack' | 'discord';
      connectionId: string;
      channelId: string;
      userId: string;
      messageId: string;
    }
  | { kind: 'agent'; sessionId: string; name: string; employeeId?: string }
  /** A post-only scheduled sender (see chat-bots.ts): never a member, never reads, shown with a BOT badge. */
  | { kind: 'bot'; botId: string; name: string; icon?: string }
  | { kind: 'system'; name: string; /** The member a join line is about, for its avatar. */ sessionId?: string };

/** `user` addresses the human; anything else is a member session id. */
export type ChatRecipient = string;
export const USER_RECIPIENT = 'user';

export type ChatWakeMode = 'all' | 'mentions';

/** Who may find and enter a room: `private` (members only; the default) or `public` (any agent can list it and join). */
export type ChatVisibility = 'public' | 'private';

export interface ChatMessage {
  /** Server-only delivery eligibility at commit; stripped from public message views. */
  phoneWakes?: string[];
  id: string;
  roomId: string;
  at: number;
  from: ChatSender;
  to: 'all' | ChatRecipient[];
  text: string;
  /** Files attached to the message (chatroom-files.ts); `path` is where agents read them. */
  attachments?: ChatAttachment[];
  /** Set when the user deleted the message: its content is gone from the room (kept in the audit log), this tombstone stays. */
  deleted?: { at: number; by: string; /** Rank of whoever deleted it; absent means the Owner (100), as for deletions made before roles. A restore needs at least this rank. */ byRank?: number; /** The files stay referenced so the upload sweep keeps them for a restore. */ attachments?: ChatAttachment[] };
  /** The id of the earlier message in this room that this one answers (a Discord-style reply). */
  replyTo?: string;
  /** Additional messages answered by this post. Only the primary link directs voice playback. */
  alsoAnswers?: string[];
  /** Reactions: emoji (or `:emote:`) -> who reacted ('user' or session ids). */
  reactions?: Record<string, string[]>;
  /** Spoken turns: a dashboard path that plays this message's audio (voice-turn-routes.ts). */
  audioUrl?: string;
  /** Spoken turns are shown in the room but never typed into a pane (the voice service already answered). */
  voice?: true;
  /**
   * Said aloud and transcribed by the phone (car mode). Unlike `voice`, it is an ordinary
   * message the member answers as usual; the flag only marks it as speech.
   */
  spoken?: true;
  /** A poll: `text` is its question. Votes are kept per voter. */
  poll?: ChatPoll;
  /** Set when the owner edited the message's text: `text` is the new text, the original is in the audit log. */
  edited?: { at: number };
  /** Pinned in the room (a rule or an announcement): who pinned it and when. Pinned messages feed the members' briefing. */
  pinned?: { at: number; by: string; /** The user's pin or the room coordinator's: the coordinator cannot unpin the user's. */ kind: 'user' | 'agent' };
}

export interface ChatPollOption {
  id: string;
  label: string;
}

export interface ChatPoll {
  question: string;
  options: ChatPollOption[];
  /** Several options may be chosen. */
  multi?: true;
  /** After this time (ms) the poll takes no more votes. */
  closesAt?: number;
  /** The option the poll's author suggests (an option id). */
  recommended?: string;
  /** Set when the poll was closed early. */
  closed?: { at: number; by: string };
  /** Voter ('user' or a member's session id) -> the option ids chosen. */
  votes: Record<string, string[]>;
}

export interface ChatAttachment {
  id: string;
  name: string;
  size: number;
  type: string;
  /** Absolute path of the stored file on this machine; for a linked file, its path on the shared drive. */
  path: string;
  /** A reference to a shared-drive file, read live, rather than a copy (chat-linked-files.ts). */
  linked?: true;
}

export function pollIsOpen(poll: ChatPoll, now: number): boolean {
  return nativeOffice().officeChatPollOpen(Boolean(poll.closed), poll.closesAt, now);
}

export interface ChatRoom {
  id: string;
  /** Empty for a DM (its label is derived from the participants). */
  name: string;
  /** Absent for an ordinary room. */
  kind?: 'dm';
  /** A DM's participants: `user` and/or session ids (two, or a group of up to ten people). */
  dm?: string[];
  /** An ordinary room's workspace (a Reverie case or project); absent = the default one. */
  workspace?: string;
  /** An ordinary room's category heading inside its workspace. */
  category?: string;
  /** What the channel is for, shown in its header (ordinary rooms only). */
  topic?: string;
  /** When the room was archived (read-only); absent = active. */
  archivedAt?: number;
  /**
   * Who a post to the whole room wakes: `all` (every member, as always) or `mentions` (the @mentioned, the author replied to, the
   * coordinator; the rest read it with their next prompt). Absent = the console's default (REVERIE_CHAT_WAKE, else `all`).
   */
  wake?: ChatWakeMode;
  /** Absent = private. A direct message is always private. */
  visibility?: ChatVisibility;
  /** The owner's place for this channel in their sidebar (1 is first); channels the owner never placed come after the placed ones. */
  position?: number;
  /** Channel allow/deny overrides for roles and members (roles-contract section 5); absent = none. Edited through the overrides API. */
  overrides?: RoomOverride[];
  /** The user's read cursor (ms): messages after it are unread. */
  userReadAt?: number;
  /** Per authenticated owner identity: hide messages through this timestamp in that owner's DM view only. */
  ownerHistoryAfter?: Record<string, number>;
  /** Multi-user owner; undefined in single-user mode. */
  owner?: string;
  createdAt: number;
  members: ChatMember[];
  messages: ChatMessage[];
}

export function chatWindowSize(): number {
  return nativeOffice().officeChatWindowSize();
}

/** A message as the chat shows it: a tombstone keeps its file references in the store (so the upload sweep leaves the files for a restore) but never shows them. */
export function shownMessage(m: ChatMessage): ChatMessage {
  return m.deleted?.attachments ? { ...m, deleted: { at: m.deleted.at, by: m.deleted.by } } : m;
}
export const MAX_MESSAGE_CHARS = 8000;
// Validate icons through the same rule used when a member's profile is saved.
export function normalizeIcon(raw: string): string | undefined {
  return nativeOffice().officeChatNormalizeIcon(raw) ?? undefined;
}

/** Deterministic accent hue (0-359) for a session id, so every avatar looks assigned. */
export function accentHue(sessionId: string): number {
  let h = 2166136261;
  for (let i = 0; i < sessionId.length; i++) {
    h ^= sessionId.charCodeAt(i);
    h = Math.imul(h, 16777619);
  }
  return (h >>> 0) % 360;
}

export class ChatroomError extends Error {
  constructor(
    message: string,
    readonly code: 'NOT_FOUND' | 'INVALID_INPUT' | 'CONFLICT' | 'UNAVAILABLE'
  ) {
    super(message);
  }
}

function roomResult<T>(result: unknown): T {
  const response = result as { value: T } | { error: string; code: ChatroomError['code'] };
  if ('error' in response) throw new ChatroomError(response.error, response.code);
  return response.value;
}

function roomCommand<T>(command: object): T {
  return roomResult<T>(JSON.parse(nativeOffice().officeChatRoomCommand(JSON.stringify(command))));
}

function interact<T>(command: object): T {
  return roomResult<T>(JSON.parse(nativeOffice().officeChatInteraction(JSON.stringify(command))));
}

export function prepareChatPoll(
  input: { question: string; options: string[]; multi?: boolean; closesAt?: number; recommended?: string },
  now: number,
): ChatPoll {
  return interact<ChatPoll>({ op: 'createPoll', ...input, now });
}

export function chatPollTotals(poll: ChatPoll): number[] {
  return interact<number[]>({ op: 'totals', poll });
}

export function assertInitialRoomMembers(count: number): void {
  roomCommand<null>({ op: 'initialMembers', count });
}

function applyFields(record: object, patch: Record<string, unknown>): void {
  for (const [key, value] of Object.entries(patch)) {
    if (value === null) Reflect.deleteProperty(record, key);
    else Reflect.set(record, key, value);
  }
}

interface RosterChanges {
  patches: Array<[number, Record<string, unknown>]>;
  created?: ChatMember;
  keep?: number[];
  dm?: string[];
  selected?: number;
  changed: boolean;
}

function applyRoster(room: ChatRoom, result: RosterChanges): { member?: ChatMember; added: boolean; changed: boolean } {
  const { members } = room;
  if (result.created) members.push(result.created);
  for (const [index, patch] of result.patches) applyFields(members[index], patch);
  if (result.keep) room.members = result.keep.map(index => members[index]);
  if (result.dm) room.dm = result.dm;
  return {
    member: result.selected === undefined ? undefined : members[result.selected],
    added: result.created !== undefined,
    changed: result.changed,
  };
}

function changeRoster(room: ChatRoom, command: object): { member?: ChatMember; added: boolean; changed: boolean } {
  const { kind, dm, archivedAt, members } = room;
  return applyRoster(room, roomCommand<RosterChanges>({ ...command, room: { kind, dm, archivedAt, members } }));
}

/** The former seat retained by a room handoff for history and restore. */
export interface RetiredSession {
  sessionId: string;
  name: string;
  successorId: string;
  at: number;
  owner?: string;
  rooms: Array<{ roomId: string; roomName: string; member: ChatMember }>;
}

interface SessionHandoff {
  rooms: Array<{ id: string; changes: RosterChanges }>;
  retired: RetiredSession[];
}

function requiredRosterMember(result: { member?: ChatMember }): ChatMember {
  if (!result.member) throw new Error('Rust roster transition did not select a member');
  return result.member;
}

export const MAX_REPLY_TARGETS = 8;
export function replyTargets(m: Pick<ChatMessage, 'replyTo' | 'alsoAnswers'>): string[] {
  return m.replyTo ? [m.replyTo, ...(m.alsoAnswers ?? [])] : [];
}

export type ChatMessageAction =
  | { kind: 'edit'; by: string; text: string; ownerVerified?: boolean }
  | { kind: 'delete'; by: string; rank?: number }
  | { kind: 'restore'; by: string }
  | { kind: 'pin'; by: string; byKind: 'user' | 'agent'; on: boolean; direct: boolean; count: number }
  | { kind: 'closePoll'; by: string; coordinator: boolean; closesOthers: boolean };

export class ChatroomStore {
  private readonly rooms = new (nativeOffice().OfficeChatRegistry)();
  private readonly auditedMessages = new Set<string>();

  constructor(
    rooms: ChatRoom[] = [],
    private readonly historicalMessage?: (roomId: string, messageId: string) => ChatMessage | undefined
  ) {
    for (const room of rooms) {
      // A room from before read cursors starts read up to its newest message, so the
      // first load does not light up every room.
      if (typeof room.userReadAt !== 'number') room.userReadAt = room.messages.at(-1)?.at ?? room.createdAt;
      this.rooms.insert(room);
    }
  }

  /**
   * Put every room back to `rooms` (a change the database did not commit). A room that still exists
   * keeps its object, so whoever holds it sees the rollback; rooms not in `rooms` go.
   */
  reset(rooms: ChatRoom[]): void {
    for (const [current, room] of this.rooms.reconcile(rooms)) {
      for (const key of Object.keys(current)) if (!(key in room)) delete (current as unknown as Record<string, unknown>)[key];
      Object.assign(current, room);
    }
  }

  list(): ChatRoom[] {
    return this.rooms.values().sort((a, b) => a.createdAt - b.createdAt);
  }

  get(id: string): ChatRoom | undefined {
    return this.rooms.get(id) ?? undefined;
  }

  /** Rooms the session belongs to. */
  roomsFor(sessionId: string): ChatRoom[] {
    return this.list().filter((r) => r.members.some((m) => m.sessionId === sessionId));
  }

  require(id: string): ChatRoom {
    const room = this.get(id);
    if (!room) throw new ChatroomError(`No chatroom ${id}`, 'NOT_FOUND');
    return room;
  }

  create(
    name: string,
    owner: string | undefined,
    now = Date.now(),
    placement: { workspace?: string; category?: string } = {}
  ): ChatRoom {
    return this.directoryCommand<ChatRoom>({ op: 'create', name, owner, now, ...placement });
  }

  private directoryCommand<T>(command: object): T {
    return roomResult<T>(this.rooms.directory(JSON.stringify(command)));
  }

  private updateSettings(room: ChatRoom, change: object): ChatRoom {
    const { kind, dm, userReadAt, archivedAt } = room;
    const patch = roomCommand<Record<string, string | number | null>>({
      ...change,
      room: { kind, dm, userReadAt, archivedAt },
    });
    applyFields(room, patch);
    return room;
  }

  /** Move an ordinary room to another workspace or category (`''` clears one). */
  place(id: string, placement: { workspace?: string; category?: string }): ChatRoom {
    return this.updateSettings(this.require(id), { op: 'place', ...placement });
  }

  /** Archive (read-only, kept for history) or restore an ordinary room. */
  archive(id: string, archived: boolean, now = Date.now()): ChatRoom {
    return this.updateSettings(this.require(id), { op: 'archive', archived, now });
  }

  /** Set how a room wakes its members (`default` removes the room's own setting). A direct message has none. */
  setWake(id: string, mode: ChatWakeMode | 'default'): ChatRoom {
    return this.updateSettings(this.require(id), { op: 'wake', mode });
  }

  /**
   * Set the owner's order of channels: the rooms listed get positions 1..n in the order given. Unknown ids, repeats and direct messages
   * are skipped. Returns the rooms that were placed.
   */
  setOrder(ids: string[]): ChatRoom[] {
    return this.directoryCommand<ChatRoom[]>({ op: 'order', ids });
  }

  /** Set one member's own notification choice (`all` removes it). */
  setNotify(roomId: string, sessionId: string, mode: 'all' | 'mentions'): ChatMember {
    return requiredRosterMember(changeRoster(this.require(roomId), { op: 'notify', member: sessionId, mode }));
  }

  /** Make an ordinary room public or private. */
  setVisibility(id: string, visibility: ChatVisibility): ChatRoom {
    return this.updateSettings(this.require(id), { op: 'visibility', public: visibility === 'public' });
  }

  /** The two-person DM between `a` and `b`, if there is one. */
  findDm(a: string, b: string): ChatRoom | undefined {
    return this.directoryCommand<ChatRoom | null | undefined>({ op: 'findDm', a, b }) ?? undefined;
  }

  /**
   * Open a DM between `participants` (`user` and/or session ids). Two people reuse
   * their DM when there is one; three or more always start a new group (optionally
   * named).
   */
  openDm(
    participants: string[],
    owner: string | undefined,
    options: { name?: string; now?: number } = {}
  ): { room: ChatRoom; created: boolean } {
    const now = options.now ?? Date.now();
    return this.directoryCommand<{ room: ChatRoom; created: boolean }>({
      op: 'openDm', participants, owner, name: options.name, now,
    });
  }

  /** Move the user's read cursor forward (never back). */
  markRead(roomId: string, at?: number, newest?: number): number {
    const room = this.updateSettings(this.require(roomId), {
      op: 'read', at: at === Infinity ? 'Infinity' : at, newest,
    });
    return room.userReadAt ?? 0;
  }

  rename(id: string, name: string): ChatRoom {
    return this.edit(id, { name });
  }

  /** Apply related room settings together. */
  edit(id: string, change: { name?: string; topic?: string }): ChatRoom {
    return this.updateSettings(this.require(id), { op: 'edit', ...change });
  }

  delete(id: string): boolean {
    return this.rooms.remove(id);
  }

  member(roomId: string, sessionId: string): ChatMember | undefined {
    return this.get(roomId)?.members.find((m) => m.sessionId === sessionId);
  }

  coordinator(roomId: string): ChatMember | undefined {
    return this.get(roomId)?.members.find((m) => m.role === 'coordinator');
  }

  /** Add a member, or update the goal of an existing one. Returns whether it was new. */
  addMember(
    roomId: string,
    sessionId: string,
    options: { role?: ChatRole; goal?: string; icon?: string; voice?: boolean; postOnly?: boolean; addedBy?: string; pollingLead?: boolean } = {},
    now = Date.now()
  ): { member: ChatMember; added: boolean } {
    const result = changeRoster(this.require(roomId), { op: 'join', member: sessionId, options, now });
    return { member: requiredRosterMember(result), added: result.added };
  }

  removeMember(roomId: string, sessionId: string): boolean {
    return changeRoster(this.require(roomId), { op: 'depart', member: sessionId }).changed;
  }

  /** Transfer the seat and its inherited settings to a successor in the rooms the caller may touch. */
  replaceMember(oldId: string, newId: string, rooms: ChatRoom[]): ChatRoom[] {
    return rooms.filter(room =>
      changeRoster(room, { op: 'replace', member: oldId, successor: newId, now: Date.now() }).changed);
  }

  prepareSessionHandoff(input: {
    member: string; successor: string; name: string; now: number;
    rooms: ChatRoom[]; retired: RetiredSession[];
  }): SessionHandoff | null {
    const rooms = input.rooms.map(({ id, name, owner, kind, dm, archivedAt, members }) =>
      ({ id, name, owner, kind, dm, archivedAt, members }));
    return roomCommand<SessionHandoff | null>({ ...input, op: 'replaceSession', rooms });
  }

  applySessionHandoff(plan: SessionHandoff): void {
    for (const { id, changes } of plan.rooms) applyRoster(this.require(id), changes);
  }

  /** Appoint a coordinator, or clear the role with null. */
  setCoordinator(roomId: string, sessionId: string | null, now = Date.now(), pollingLead = false): ChatMember | undefined {
    return changeRoster(this.require(roomId), { op: 'appoint', member: sessionId, now, pollingLead }).member;
  }

  setStatus(
    roomId: string,
    sessionId: string,
    status: { goal?: string; progress?: string; away?: string; icon?: string; voice?: boolean; avatar?: string },
    now = Date.now(),
    pollingLead = false
  ): ChatMember {
    return requiredRosterMember(changeRoster(this.require(roomId), { op: 'status', member: sessionId, options: status, now, pollingLead }));
  }

  post(
    roomId: string,
    from: ChatSender,
    text: string,
    to: 'all' | ChatRecipient[] = 'all',
    now = Date.now(),
    extra: { audioUrl?: string; voice?: true; spoken?: true; attachments?: ChatAttachment[]; replyTo?: string; alsoAnswers?: string[]; poll?: ChatPoll } = {}
  ): ChatMessage {
    const room = this.require(roomId);
    const request = JSON.stringify({
      room: {
        id: room.id,
        archived: Boolean(room.archivedAt),
        participants: isDm(room) ? room.dm : undefined,
        members: room.members.map(member => member.sessionId),
        lastAt: room.messages.at(-1)?.at,
      },
      from, to, now, extra,
    });
    const prepared = nativeOffice().officeChatPreparePost(request, text, encodedTarget => {
      const target = JSON.parse(encodedTarget) as string;
      // A current tombstone takes precedence over its durable predecessor.
      const original = room.messages.find((m) => m.id === target)
        ?? this.historicalMessage?.(roomId, target);
      return original && JSON.stringify({ id: original.id, roomId: original.roomId, deleted: Boolean(original.deleted) });
    });
    const result = JSON.parse(prepared.envelope) as { message: ChatMessage } | { code: 'INVALID_INPUT' | 'CONFLICT'; error: string };
    if ('error' in result) throw new ChatroomError(result.error, result.code);
    if (prepared.text === undefined) throw new Error('Rust prepared a chat message without its body');
    const { message } = result;
    message.text = prepared.text;
    room.messages.push(message);
    // Past the recent window the oldest wait here until the service has archived them (dropArchived).
    return message;
  }

  /** Each room's messages past the recent window, oldest first, for the next archive save. */
  overflow(): Array<{ room: ChatRoom; messages: ChatMessage[] }> {
    const out: Array<{ room: ChatRoom; messages: ChatMessage[] }> = [];
    const limit = chatWindowSize();
    for (const room of this.rooms.values()) {
      const over = room.messages.length - limit;
      if (over > 0) out.push({ room, messages: room.messages.slice(0, over) });
    }
    return out;
  }

  /** Drop archived messages from the front of a room: only those still at the front, by id. Returns how many. */
  dropArchived(roomId: string, ids: ReadonlySet<string>): number {
    const room = this.get(roomId);
    if (!room) return 0;
    let n = 0;
    while (n < room.messages.length && ids.has(room.messages[n].id)) n++;
    room.messages.splice(0, n);
    return n;
  }

  /** Messages after `since` (exclusive, ms), newest `limit`. */
  /** The message with this id, tombstones included. */
  findMessage(roomId: string, messageId: string): ChatMessage {
    const message = this.require(roomId).messages.find((m) => m.id === messageId);
    if (!message) throw new ChatroomError('No such message', 'NOT_FOUND');
    return message;
  }

  exactMessage(key: ExactReadKey, session: object | undefined): ChatMessage {
    return roomResult<ChatMessage>(this.rooms.exact(
      key, session, () => this.historicalMessage?.(key.roomId, key.messageId),
    ));
  }

  historyPage(roomId: string, request: ChatHistoryRequest) {
    const page = this.rooms.historyPage(roomId, request);
    return page.kind === 'page' ? { ...page, messages: page.messages.map(shownMessage) } : page;
  }

  /** Hold the observed message while Rust validates, audits and prepares its replacement. */
  async mutateMessage(
    roomId: string, messageId: string, action: ChatMessageAction, file: string, at: number,
  ): Promise<{ message: ChatMessage; changed: boolean }> {
    const room = this.require(roomId);
    const original = this.findMessage(roomId, messageId);
    this.assertMessageAvailable(original);
    const observed = JSON.stringify(original);
    this.auditedMessages.add(messageId);
    try {
      const raw = await nativeOffice().officeChatMutateMessage(file, JSON.stringify({ message: original, action, at }));
      const result = JSON.parse(raw) as
        | { message: ChatMessage }
        | { unchanged: true }
        | { code: ChatroomError['code']; error: string };
      if ('error' in result) throw new ChatroomError(result.error, result.code);
      const index = room.messages.indexOf(original);
      if (this.get(roomId) !== room || index < 0 || JSON.stringify(original) !== observed) {
        throw new ChatroomError('The message changed during the operation', 'CONFLICT');
      }
      if ('unchanged' in result) return { message: original, changed: false };
      room.messages[index] = result.message;
      return { message: result.message, changed: true };
    } finally {
      this.auditedMessages.delete(messageId);
    }
  }

  assertMessageAvailable(message: ChatMessage): void {
    if (this.auditedMessages.has(message.id)) throw new ChatroomError('This message is already being changed', 'CONFLICT');
  }

  /** The room's pinned messages, newest pin first. */
  pinned(roomId: string): ChatMessage[] {
    const { messages } = this.require(roomId);
    const times = messages.map(message => message.pinned && !message.deleted ? message.pinned.at ?? 0 : null);
    return nativeOffice().officeChatPinnedIndices(times).map(index => messages[index]);
  }

  react(roomId: string, messageId: string, emoji: string, who: string, on?: boolean): Record<string, string[]> {
    const message = this.findMessage(roomId, messageId);
    this.assertMessageAvailable(message);
    const { deleted, reactions } = message;
    const result = interact<Record<string, string[]> | null>({ op: 'react', message: { deleted, reactions }, emoji, who, on });
    if (result) message.reactions = result;
    else delete message.reactions;
    return result ?? {};
  }

  vote(roomId: string, messageId: string, who: string, tokens: string[], now: number): { poll: ChatPoll; before: string[]; message: ChatMessage } {
    const room = this.require(roomId);
    const message = this.findMessage(roomId, messageId);
    this.assertMessageAvailable(message);
    const { deleted, poll } = message;
    const { before, votes } = interact<{ before: string[]; votes: ChatPoll['votes'] }>({
      op: 'vote', message: { deleted, poll }, who, tokens, now, members: room.members.map(member => member.sessionId),
    });
    if (!poll) throw new Error('Rust accepted a vote on a message without a poll');
    poll.votes = votes;
    return { poll, before, message };
  }

  messages(roomId: string, options: { since?: number; limit?: number } = {}): ChatMessage[] {
    const room = this.require(roomId);
    return recentMessages(room.messages, options.since, options.limit).map(shownMessage);
  }

  toJSON(): ChatRoom[] {
    return this.list();
  }
}

export { isDm } from './chatroom-delivery-policy.js';

/** In a two-person DM, the participant that is not `self` (`user` or a session id). */
export function dmPeer(room: ChatRoom, self: string): string | undefined {
  return isDm(room) && room.dm.length === 2 && room.dm.includes(self) ? room.dm.find((p) => p !== self) : undefined;
}

/** Is `@name` in the text (not inside a word or an address like a@b, and not followed by a name character)? Case-insensitive. */
export function textMentions(text: string | undefined, name: string): boolean {
  return Boolean(text && nativeOffice().officeChatMentionsName(text, name));
}

/** Words that name the owner or the whole room: `@user`, `@owner`, `@everyone`, and the owner's own name. */
export function mentionsOwner(text: string | undefined, ownerNames: readonly string[] = []): boolean {
  return ['user', 'owner', 'everyone', ...ownerNames].some((n) => textMentions(text, n));
}

/**
 * The user's unread state for a room: `unread` counts messages after the read cursor
 * that someone other than the user wrote (system lines excluded); `mentions` those
 * that name the user (`@user`, `@owner`, their own name) or the whole room (`@everyone`), or were
 * addressed to them in an older room, which is every one of them in a DM with the user.
 */
export function unreadFor(room: ChatRoom, ownerNames: readonly string[] = [], humanId = 'owner'): { unread: number; mentions: number } {
  const since = room.userReadAt ?? 0;
  const withUser = isDm(room) && room.dm.includes(USER_RECIPIENT);
  let unread = 0;
  let mentions = 0;
  for (let i = room.messages.length - 1; i >= 0; i--) {
    const m = room.messages[i];
    if (m.at <= since) break;
    const otherHuman = (m.from.kind === 'user' || m.from.kind === 'human') && (m.from.humanId || 'owner') !== humanId;
    if ((m.from.kind !== 'agent' && !otherHuman) || m.deleted) continue;
    unread++;
    // A mention of the owner: a message addressed to them (older rooms), or one that @names them or everyone.
    if (withUser || (m.to !== 'all' && m.to.includes(USER_RECIPIENT)) || (m.to === 'all' && mentionsOwner(m.text, ownerNames))) mentions++;
  }
  return { unread, mentions };
}

/**
 * Who should RECEIVE a message in their pane: every member except the sender for
 * a room-wide message, else the listed member sessions. `user` is never a pane.
 */
/** Can any agent find this room and join it? Only an ordinary room the owner made public. */
export function isPublicRoom(room: ChatRoom): boolean {
  return !isDm(room) && room.visibility === 'public';
}

export function messageRecipients(room: ChatRoom, message: ChatMessage): string[] {
  return nativeOffice().officeChatRecipients(
    room.members.map(member => member.sessionId), message.to === 'all' ? undefined : message.to,
    message.from.kind === 'agent' ? message.from.sessionId : undefined, message.from.kind === 'system',
  );
}

/**
 * Resolve a recipient token an agent or the browser typed: `user`, `all`,
 * `coordinator`, a member's full id, a unique id prefix of 8+ chars, or a member's
 * name (case-insensitive, via `nameOf`). Returns `undefined` when nothing (or
 * more than one member) matches, never a guess.
 */
export function resolveRecipient(
  room: ChatRoom,
  token: string,
  nameOf: (sessionId: string) => string | undefined
): ChatRecipient | 'all' | undefined {
  const t = token.trim();
  if (!t) return undefined;
  const lower = t.toLowerCase();
  if (lower === 'user' || lower === 'human' || lower === 'me') return USER_RECIPIENT;
  if (lower === 'all' || lower === 'everyone' || lower === 'room') return 'all';
  if (lower === 'coordinator' || lower === 'orchestrator') {
    return room.members.find((m) => m.role === 'coordinator')?.sessionId;
  }
  const exact = room.members.find((m) => m.sessionId === t);
  if (exact) return exact.sessionId;
  const byName = room.members.filter((m) => nameOf(m.sessionId)?.toLowerCase() === lower);
  if (byName.length === 1) return byName[0].sessionId;
  if (byName.length > 1) return undefined;
  if (t.length >= 8) {
    const byPrefix = room.members.filter((m) => m.sessionId.startsWith(t));
    if (byPrefix.length === 1) return byPrefix[0].sessionId;
  }
  return undefined;
}

// ─── Persistence ─────────────────────────────────────────────────────────────

export async function loadChatrooms(file: string): Promise<ChatRoom[]> {
  try {
    const parsed = JSON.parse(await fs.readFile(file, 'utf-8')) as unknown;
    if (!Array.isArray(parsed)) return [];
    return parsed.filter(
      (r): r is ChatRoom =>
        !!r &&
        typeof r === 'object' &&
        typeof (r as ChatRoom).id === 'string' &&
        typeof (r as ChatRoom).name === 'string' &&
        Array.isArray((r as ChatRoom).members) &&
        Array.isArray((r as ChatRoom).messages)
    );
  } catch {
    return [];
  }
}

export async function saveChatrooms(file: string, rooms: ChatRoom[]): Promise<void> {
  await fs.mkdir(dirname(file), { recursive: true });
  const tmp = `${file}.${process.pid}.tmp`;
  await fs.writeFile(tmp, JSON.stringify(rooms), { mode: 0o600 });
  await fs.rename(tmp, file);
}
