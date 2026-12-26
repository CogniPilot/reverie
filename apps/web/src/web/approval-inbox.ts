import {sessionProviderLeaseOwner, sessionProviderLeaseCurrent, sessionProviderLeaseSameEpoch, type SessionProviderLease} from '../session-provider-lease.js';
/**
 * @fileoverview Approvals Inbox: server-side registry of prompts waiting on a human.
 *
 * One cross-session queue of pending Claude prompts (permission dialogs,
 * AskUserQuestion/elicitation questions, idle prompts), fed by `/api/hook-event`
 * and answered via `POST /api/approvals/:id/answer`. Before this store existed,
 * pending prompts lived only in `app.js` memory (SSE-transient, lost on reload)
 * and the push notification Approve/Deny buttons had nothing to act on.
 * Design: `docs/approvals-inbox-plan.md`.
 *
 * Invariants:
 * - At most ONE active item per session: the Claude TUI shows one dialog at a
 *   time, so a new prompt supersedes the session's previous item.
 * - Module-level singleton in the style of `session-wait-registry.ts`: no
 *   `Session` import, no IO; the server injects emit callbacks (`onPending`/
 *   `onUpdated`/`onResolved`), which keeps this unit-testable and cycle-free.
 * - Items are in-memory only. A server restart drops them; the next prompt
 *   re-fires the hook. Claude-mode sessions only (hooks fire for nothing else).
 * - Answer flow is take-then-write: `take()` removes the item BEFORE keystrokes
 *   are sent so a double-tap cannot double-send; `restore()` re-inserts on a
 *   failed write unless a newer prompt arrived meanwhile.
 * - Acknowledgement (`acknowledge()`, idle items only) is NOT resolution: the
 *   item stays pending, it just stops arming the tab alert on every client.
 *
 * @consumedby web/routes/hook-event-routes (notePrompt/resolve), web/routes/approval-routes,
 *   web/session-listener-wiring (working/exit resolution), web/server (emit callbacks + stop)
 *
 * @module web/approval-inbox
 */

import { nativeOffice, type NativeApprovalInbox, type NativeApprovalPrompt } from '../owner-auth/native-module.js';

// ─── Types ───────────────────────────────────────────────────────────────────

export type ApprovalKind = 'permission' | 'question' | 'idle';

export type ApprovalResolution =
  | 'answered'
  | 'resolved_in_terminal'
  | 'superseded'
  | 'session_ended'
  | 'dismissed'
  | 'expired';

/** A numbered choice parsed from the captured dialog frame. */
export interface ApprovalOption {
  n: number;
  label: string;
}

export interface ApprovalItem {
  /** `${sessionId}:${seq}`, stable across re-captures, unique per prompt. */
  id: string;
  sessionId: string;
  sessionName: string;
  kind: ApprovalKind;
  createdAt: number;
  /** Sanitized hook fields (already bounded by sanitizeHookData). */
  toolName?: string;
  toolSummary?: string;
  message?: string;
  cwd?: string;
  /** ANSI-stripped tail of the visible pane frame at capture time. */
  context?: string;
  /**
   * Set when a human looked at the session (the web UI selecting its tab). The
   * item stays PENDING and answerable, only its tab alert is spent: clients
   * skip re-arming the alert for an acknowledged item when they seed from
   * `GET /api/approvals`, which is what makes "I checked it" survive a reload
   * and reach the user's other devices. See `acknowledge()`.
   */
  acknowledgedAt?: number;
  /**
   * Why the item arrived already acknowledged, for display only: the inbox
   * writes `watching 1 monitor` for a session that went quiet because work it
   * started itself is still running. A human acknowledgement leaves this unset,
   * so a card can say "quiet, watching 1 monitor" rather than implying somebody
   * looked. ⚠️ Pane-derived text, so it is bounded at the source and must not
   * reach the DOM as markup — see `watchingLabel()` in `session-activity.ts`.
   */
  acknowledgedReason?: string;
  /**
   * Present only when the frame parsed confidently. Gates which digits the
   * answer endpoint accepts; absent → only approve('1')/deny(Esc) are allowed.
   */
  options?: ApprovalOption[];
  /**
   * When true the dialog belongs to a third-party TUI whose keystrokes Reverie
   * cannot verify (today: DeepSeek Harness / `hooks: 'supervised'`). The item
   * is an ALERT only: the answer route refuses keystrokes, push omits Approve/
   * Deny actions, and the UI offers "Open session" instead of answer buttons.
   */
  answerInTerminal?: boolean;
}

export interface ApprovalResolvedInfo {
  id: string;
  sessionId: string;
  kind: ApprovalKind;
  resolution: ApprovalResolution;
}

interface NotePromptArgs {
  /** Private authority issued by the original Session; never copied to ApprovalItem. */
  providerLease?: SessionProviderLease;
  sessionId: string;
  sessionName: string;
  kind: ApprovalKind;
  toolName?: string;
  toolSummary?: string;
  message?: string;
  cwd?: string;
  /**
   * What the session's pane says is still running in the background
   * (`Session.watching`, e.g. `1 monitor`). An idle prompt from such a session
   * opens ALREADY acknowledged: see `notePrompt()`.
   */
  watching?: string | null;
  /**
   * Alert-only item: answer in the terminal, not via Approve/Deny. See
   * `ApprovalItem.answerInTerminal`.
   */
  answerInTerminal?: boolean;
  /** Returns the raw (ANSI-bearing) pane frame, or null when unavailable. */
  capture?: () => string | null;
}

// ─── Tunables ────────────────────────────────────────────────────────────────

/**
 * The Notification hook can fire before Ink finishes painting the dialog, so a
 * single delayed re-capture picks up the frame the immediate capture missed.
 */
const RECAPTURE_DELAY_MS = 600;
/**
 * Delayed staleness pass for the late-hook case (see notePrompt). Comfortably
 * clear of RECAPTURE_DELAY_MS so a dialog Ink has not painted yet is never
 * mistaken for one that is gone.
 */
const STALE_CHECK_DELAY_MS = 3000;
export function normalizeCapturedFrame(raw: string | null | undefined): string | undefined {
  return raw ? nativeOffice().officeApprovalCapture(raw) ?? undefined : undefined;
}

export function parseDialogOptions(context: string | undefined): ApprovalOption[] | undefined {
  return context ? nativeOffice().officeApprovalChoices(context) ?? undefined : undefined;
}

export class ApprovalInbox {
  private nativeInbox?: NativeApprovalInbox;
  /** Post-capture timers per item id (re-capture + the delayed staleness check). */
  private itemTimers = new Map<string, ReturnType<typeof setTimeout>[]>();
  /** Capture callbacks kept for answer-time re-verification; dropped on remove. */
  private captures = new WeakMap<ApprovalItem, () => string | null>();
  private providerLeases = new WeakMap<ApprovalItem, SessionProviderLease>();
  private prompts = new WeakMap<ApprovalItem, NativeApprovalPrompt>();

  private get registry(): NativeApprovalInbox {
    return this.nativeInbox ??= new (nativeOffice().OfficeApprovalInbox)();
  }

  /** Emit callbacks, injected by the server (SSE broadcast + push). */
  onPending?: (item: ApprovalItem) => void;
  onUpdated?: (item: ApprovalItem) => void;
  onResolved?: (info: ApprovalResolvedInfo) => void;

  /**
   * Record a prompt for a session, superseding any previous item, and return
   * the new item. Captures context immediately and once more after a short
   * delay (see RECAPTURE_DELAY_MS).
   *
   * ⚠️ An idle prompt from a session that is WATCHING its own background work
   * opens already acknowledged (`args.watching`). Claude Code ends the turn
   * after arming a monitor or backgrounding a shell and then reports the pane
   * idle a minute later, so the alert that follows asks a human to look at a
   * session that wants nothing from them. Acknowledging is deliberately what
   * happens here rather than skipping the item: the prompt is real and stays
   * pending, answerable and available as Read My Mind context, and only the
   * alert it would have armed is spent. A wrong label therefore costs a card
   * that does not blink, never an alert that was never created.
   *
   * It re-arms by itself. The next idle prompt supersedes this item and builds
   * a fresh one, so once the background work ends and the session goes quiet
   * for an ordinary reason, that item carries no acknowledgement and alerts
   * normally. Only `idle` is eligible: a permission or question dialog blocks
   * the agent whatever else it started, so its alert must survive.
   */
  notePrompt(args: NotePromptArgs): ApprovalItem | undefined {
    if (args.providerLease && !sessionProviderLeaseCurrent(args.providerLease)) return;
    const original = this.registry.answering(args.sessionId);
    if (original && sessionProviderLeaseSameEpoch(this.providerLeases.get(original), args.providerLease)) {
      // A retrying producer cannot recreate consent while its first answer is
      // dispatching or unknown, even while take() has removed the visible item.
      const prompt = this.prompts.get(original);
      if (prompt && prompt.state !== 'dispatching') this.registry.restore(prompt, original);
      this.onUpdated?.(original);
      return original;
    }
    const createdAt = Date.now();
    const prompt = this.registry.create(args.sessionId, createdAt);
    if (!prompt) return;
    const item: ApprovalItem = {
      id: prompt.id,
      sessionId: args.sessionId,
      sessionName: args.sessionName,
      kind: args.kind,
      createdAt,
      toolName: args.toolName,
      toolSummary: args.toolSummary,
      message: args.message,
      cwd: args.cwd,
      ...(args.answerInTerminal ? { answerInTerminal: true } : {}),
    };
    if (args.kind === 'idle' && args.watching) {
      item.acknowledgedAt = item.createdAt;
      item.acknowledgedReason = `watching ${args.watching}`;
    }
    if (args.providerLease) this.providerLeases.set(item, args.providerLease);
    this.applyCapture(item, args.capture);
    if (args.providerLease && !sessionProviderLeaseCurrent(args.providerLease)) return;
    this.resolveForSession(args.sessionId, 'superseded');
    if (!this.registry.publish(prompt, item)) return;
    this.prompts.set(item, prompt);
    if (args.capture) this.captures.set(item, args.capture);
    this.onPending?.(item);
    if (args.capture && this.registry.current(item.sessionId) === item) {
      // Pass 1 (600ms): enrich the card with the painted frame.
      this.scheduleForItem(item, RECAPTURE_DELAY_MS, () => {
        this.applyCapture(item, args.capture);
        this.onUpdated?.(item);
      });
      // Pass 2: the late-hook staleness check. Claude Code fires the
      // Notification behind the dialog, so a prompt answered before the hook
      // lands creates an item for a dialog that is ALREADY gone: nothing ever
      // parsed, so the "options vanished" test can never fire, `stop` may have
      // gone by already, and the red alert then outlived reloads until the 12h
      // TTL. This pass re-reads the pane and resolves when the frame proves no
      // dialog is up. Deliberately LATER than the re-capture, whose whole
      // reason for existing is that Ink may not have painted the dialog yet:
      // resolving inside that window could clear the alert for a dialog that
      // was about to appear.
      this.scheduleForItem(item, STALE_CHECK_DELAY_MS, () => {
        this.verifyStillAnswerable(item.id);
      });
    }
    return item;
  }

  /**
   * Answer-time guard: re-capture the pane and check the dialog is still on
   * screen before keystrokes are sent at it. If the dialog is gone (answered in
   * the terminal moments ago) the item resolves and the answer is refused,
   * because the digit would land in whatever now has focus.
   *
   * A fresh frame that parses NO options is conclusive in two cases, and only
   * those; anything else stays answerable, so an unreadable capture keeps the
   * alert rather than losing a live dialog:
   *
   * 1. The item HAD parsed options. They cannot vanish while the dialog is up.
   * 2. The frame shows Claude actively running a turn. A modal dialog BLOCKS
   *    the turn, so a working line and a dialog cannot coexist — measured on
   *    v2.1.237: a live-dialog frame carries neither the `… (13s` timer nor
   *    even the `esc to interrupt` footer, which the dialog replaces with
   *    `Enter to select · ↑/↓ to navigate · Esc to cancel`.
   *
   * Case 2 is what closes the late-hook hole. Claude Code fires the
   * Notification behind the dialog, so a prompt answered before the hook lands
   * produces an item whose FIRST capture already has no dialog in it — never
   * parsed, so case 1 can never fire, and the red alert then outlived even
   * `stop` (which had already fired) and survived reloads until the 12h TTL.
   */
  verifyStillAnswerable(id: string): boolean {
    const item = this.getById(id);
    if (!item) return false;
    if (item.kind === 'idle') return true;
    const capture = this.captures.get(item);
    if (!capture) return true;
    let raw: string | null = null;
    try {
      raw = capture();
    } catch {
      // An unreadable capture leaves the current item answerable.
    }
    if (this.registry.current(item.sessionId) !== item) return false;
    if (!raw) return true;
    const evidence = nativeOffice().officeInspectApprovalCapture(raw, item.options !== undefined);
    if (evidence.gone) {
      this.remove(item, 'resolved_in_terminal');
      return false;
    }
    if (evidence.context != null && evidence.choices != null) {
      item.context = evidence.context;
      item.options = evidence.choices;
    }
    return true;
  }

  /**
   * "This session's pane started moving again": re-verify its pending DIALOG
   * item against the screen and resolve it if the dialog is gone.
   *
   * The staleness check itself lived only in `GET /api/approvals`, which
   * nothing calls while a page is open (`seedApprovals()` runs on init and
   * reconnect), so a dialog answered in the terminal kept its red tab alert for
   * the whole rest of the turn. The `working` signal is exactly the moment an
   * answer lands, and routing it through `verifyStillAnswerable` is what makes
   * it safe to act on for a permission/question item: `working` is heuristic
   * and can flap, but it only decides WHEN to look — the pane decides the
   * outcome, and an unreadable capture keeps the alert.
   *
   * Cheap by construction: a Map miss unless a dialog item is actually pending,
   * and the item is gone after the first successful resolve.
   */
  resolveIfDialogGone(sessionId: string): void {
    const item = this.getForSession(sessionId);
    if (!item || item.kind === 'idle') return;
    this.verifyStillAnswerable(item.id);
  }

  /** Pending item for a session, TTL-checked. */
  getForSession(sessionId: string): ApprovalItem | undefined {
    const item = this.registry.current(sessionId);
    if (!item) return undefined;
    if (this.prompts.get(item)?.expired(Date.now())) {
      this.remove(item, 'expired');
      return undefined;
    }
    return item;
  }

  /** Only private original-account evidence can authorize visibility after SID reuse. */
  originalOwner(item: ApprovalItem): {owner: string | undefined} | undefined {
    return sessionProviderLeaseOwner(this.providerLeases.get(item));
  }

  /** Prompt-bearing SSE must not borrow a successor's account from its reused SID. */
  notificationOwner(item: ApprovalItem, session: {owner?: string} | undefined): {owner: string | undefined} | undefined {
    const original = this.originalOwner(item);
    return original && session && original.owner === session.owner ? original : undefined;
  }

  /** Original consent is single-attempt: uncertainty cannot become retry authority. */
  beginAnswer(item: ApprovalItem): boolean {
    const prompt = this.prompts.get(item);
    return prompt ? this.registry.begin(prompt, item) : false;
  }

  settleAnswer(item: ApprovalItem, confirmed: boolean): boolean {
    const prompt = this.prompts.get(item);
    return prompt ? this.registry.settle(prompt, confirmed) : false;
  }

  /** Response-only diagnostic; it never substitutes for the private lease at dispatch. */
  answerStatus(item: ApprovalItem, session: object | undefined): {answerState: 'current'} | {answerState: 'held'; heldReason: string} {
    const state = this.prompts.get(item)?.state;
    if (session && 'terminalInputHeld' in session && session.terminalInputHeld === true) return {answerState: 'held',
      heldReason: 'Terminal input has an unconfirmed outcome. Do not send another answer until the original input is reconciled.'};
    if (state === 'unconfirmed') return {answerState: 'held',
      heldReason: 'An earlier answer attempt has an unconfirmed outcome. Do not replay it; wait for an observed resolution or a new provider generation.'};
    if (state === 'answered') return {answerState: 'held', heldReason: 'This approval has already been answered. Do not replay it.'};
    return state === 'pending' && session && this.providerCurrent(item, session) ? {answerState: 'current'} : {answerState: 'held',
      heldReason: 'This approval is not bound to the current provider. Wait for a new provider prompt; do not replay this answer.'};
  }

  /** Shared GET/SSE projection: diagnostics never become control authority. */
  publicItem(item: ApprovalItem, session: object | undefined) {
    return {...item, ...this.answerStatus(item, session)};
  }

  /** A restored/copied item lacks proof and stays held; it is never rebound by SID. */
  providerCurrent(item: ApprovalItem, session: object): boolean {
    return sessionProviderLeaseCurrent(this.providerLeases.get(item), session);
  }

  /** Pending item by id, TTL-checked. */
  getById(id: string): ApprovalItem | undefined {
    const item = this.getForSession(sessionIdOf(id));
    return item?.id === id ? item : undefined;
  }

  /** All pending items, TTL-swept, oldest first. */
  listPending(): ApprovalItem[] {
    for (const sessionId of this.registry.sessions()) this.getForSession(sessionId);
    return this.registry.values();
  }

  /**
   * Remove the item as `answered` and return it, or undefined if it is no
   * longer pending. Callers send keystrokes AFTER a successful take, and
   * `restore()` on a failed write.
   */
  take(id: string): ApprovalItem | undefined {
    const item = this.getById(id);
    if (!item) return undefined;
    this.remove(item, 'answered');
    return item;
  }

  /** Re-insert a taken item after a failed write, unless superseded meanwhile. */
  restore(item: ApprovalItem): void {
    const prompt = this.prompts.get(item) ?? this.registry.unbound(item.sessionId, item.id, item.createdAt);
    if (!this.registry.restore(prompt, item)) return;
    this.prompts.set(item, prompt);
    this.onPending?.(item);
  }

  /**
   * Mark a session's pending item as SEEN by a human, and return it (undefined
   * when there is nothing to acknowledge or it is already acknowledged). The
   * item is NOT resolved: an idle prompt a human glanced at is still unanswered,
   * so it stays in the inbox, stays answerable, and stays available as Read My
   * Mind context. Only the tab alert it armed is spent.
   *
   * ⚠️ `kinds` defaults to `['idle']` and callers must keep it that narrow:
   * looking at a permission/question dialog does not answer it, so the red
   * "needs you" alert has to survive being viewed.
   */
  acknowledge(sessionId: string, kinds: ApprovalKind[] = ['idle']): ApprovalItem | undefined {
    const item = this.getForSession(sessionId);
    if (!item || !kinds.includes(item.kind) || item.acknowledgedAt) return undefined;
    item.acknowledgedAt = Date.now();
    this.onUpdated?.(item);
    return item;
  }

  /** Remove an item without keystrokes (user chose Dismiss). */
  dismiss(id: string): boolean {
    const item = this.getById(id);
    if (!item) return false;
    this.remove(item, 'dismissed');
    return true;
  }

  /**
   * Resolve a session's pending item, if any (stop hook, exit, ...). `kinds`
   * restricts which item kinds the signal may clear: the heuristic `working`
   * transition passes `['idle']` so a mid-turn flap cannot false-clear a
   * pending permission/question dialog.
   */
  resolveForSession(sessionId: string, resolution: ApprovalResolution, kinds?: ApprovalKind[]): void {
    const item = this.registry.current(sessionId) ?? this.registry.answering(sessionId);
    if (!item) return;
    if (kinds && !kinds.includes(item.kind)) return;
    this.remove(item, resolution);
  }

  /** Clear all timers (shutdown/tests). Items become inert; no events fire after this. */
  stop(): void {
    this.registry.stop();
    for (const timers of this.itemTimers.values()) for (const timer of timers) clearTimeout(timer);
    this.itemTimers.clear();
    this.captures = new WeakMap();
  }

  /**
   * Run `fn` after `delayMs` if the item is still the live one for its session,
   * tracking the timer so `remove()`/`stop()` can cancel it.
   */
  private scheduleForItem(item: ApprovalItem, delayMs: number, fn: () => void): void {
    const timer = setTimeout(() => {
      const timers = this.itemTimers.get(item.id)?.filter((t) => t !== timer) ?? [];
      if (timers.length > 0) this.itemTimers.set(item.id, timers);
      else this.itemTimers.delete(item.id);
      if (this.registry.current(item.sessionId) !== item) return;
      fn();
    }, delayMs);
    this.itemTimers.set(item.id, [...(this.itemTimers.get(item.id) ?? []), timer]);
  }

  private applyCapture(item: ApprovalItem, capture?: () => string | null): void {
    if (!capture) return;
    let raw: string | null = null;
    try {
      raw = capture();
    } catch {
      // Capture is best-effort; the card still renders from hook fields.
    }
    const context = normalizeCapturedFrame(raw);
    if (!context) return;
    item.context = context;
    // Idle prompts are not dialogs; never offer digit answers for them.
    if (item.kind === 'idle') return;
    const options = parseDialogOptions(context);
    // ⚠️ ADD-ONLY: a re-capture that parses NOTHING must never erase options a
    // previous capture found. Claude Code delays the Notification hook behind
    // the dialog (measured 6s here, up to ~30s), so the 600ms re-capture very
    // often lands AFTER the user has already answered in the terminal, on a
    // frame with no dialog in it. Clearing the field there was the whole bug:
    // `verifyStillAnswerable` reads a MISSING `options` as "never parsed" and
    // keeps such an item answerable by design, so a cleared field made the item
    // permanently unsweepable — the red "needs you" alert then survived every
    // `GET /api/approvals` and every page reload and only went away on `stop`
    // (owner report 2026-08-20: a confirmed question left a tab flowing red for
    // ~8 minutes while the turn ran on), and the stale card still accepted an
    // answer, typing a bare `1` into a composer with no dialog under it.
    // Keeping the parse means a later capture is CONCLUSIVE: options present +
    // fresh frame without them == answered in the terminal.
    if (options) item.options = options;
  }

  private remove(item: ApprovalItem, resolution: ApprovalResolution): void {
    const prompt = this.prompts.get(item);
    if (!prompt) return;
    this.registry.remove(prompt, resolution);
    this.captures.delete(item);
    for (const timer of this.itemTimers.get(item.id) ?? []) clearTimeout(timer);
    this.itemTimers.delete(item.id);
    this.onResolved?.({ id: item.id, sessionId: item.sessionId, kind: item.kind, resolution });
  }
}

function sessionIdOf(itemId: string): string {
  return itemId.slice(0, itemId.lastIndexOf(':'));
}

/** Process-wide singleton, mirroring `sessionWaits`. */
export const approvalInbox = new ApprovalInbox();
