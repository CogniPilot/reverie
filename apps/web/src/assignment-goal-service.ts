/**
 * @fileoverview Keeps each employee's own goal loop on their open Board assignments, and tells an agent that starts from
 * a new or shortened context to reread the rules room.
 *
 * `tick()` runs every GOAL_TICK_MS and looks at every employee who should be in the office:
 *
 * 1. Rules reminder (company setting `rulesReminder`, absent means on). The session counts every new or shortened
 *    context its agent reports (`Session.contextReset`: a compaction, a new conversation, or a session start of a CLI
 *    without office hooks). After one, the office types one line, at the agent's next idle moment, telling it to reread
 *    the room named `rules` with the agents' own read command. Nothing is sent when there is no such room or it is
 *    empty. Several new contexts before the line is typed get one line, and at most one line per employee is typed per
 *    RULES_REMINDER_MIN_INTERVAL_MS, so a compaction loop cannot flood the agent.
 * 2. Assignment goal (company setting `assignmentGoals`, absent means on; CLIs with `capabilities.nativeGoal`, today
 *    Claude Code). One goal line names every open (`todo`, `doing`) Board item the employee owns. The office types
 *    `/goal <line>` when no goal is set, replaces its own goal when the line changed, and types `/goal clear` when
 *    nothing is open any more. A goal the office did not set is left alone while it stands (assignment-goal-policy.ts).
 *    When both are due, the rules line goes first; the goal waits for the next idle moment, since each starts a turn.
 *    Each goal set or replaced starts a loop of turns, so across the whole office at most one is typed per
 *    GOAL_OFFICE_SPACING_MS: employees are looked at one after the other and their loops start one at a time.
 *    No goal is set or replaced where its turns could cost money (`goalBillingRefusal`): an API key or an endpoint of
 *    its own, a plan billed per use, extra usage seen on the plan within the plan fallback's week, or a usage limit or
 *    extra usage on screen now. Clearing the office's own goal is still allowed: it starts no turn.
 * 3. Stopped goal loop. A goal that is still shown while its agent sits idle at the prompt goes on only at the next
 *    prompt: a turn was interrupted, a rebuilt laptop or a relaunch continued the conversation (the goal comes back,
 *    no turn starts), or the provider ended a loop that made no progress. Once the pane has been idle for GOAL_STALL_MS
 *    (GOAL_STALL_BACKGROUND_MS beside work the agent left running), with assignments open and whoever set the goal,
 *    the office types GOAL_RESUME_LINE. It sets, replaces and clears no goal. The next such line waits
 *    GOAL_RESUME_BACKOFF_MS, so an agent whose loop stops again at once is not typed to over and over. The money rule
 *    and the one-at-a-time rule of a goal hold for it too.
 *
 * Everything is typed through the model service's one safe path (`typeIntoIdlePane`): only while the agent runs and
 * takes input, is not mid-turn, shows no start-up screen, dialog or menu, and its composer reads empty. Otherwise the
 * step waits for the next tick; a turn is never interrupted. A goal that never shows on screen is typed at most
 * GOAL_MAX_TRIES times, then tried again after GOAL_RETRY_BACKOFF_MS. Every reminder and every goal set, replaced,
 * cleared, ended or superseded is written to the office audit trail.
 *
 * The canonical Goals of the company (`/api/goals`) are not created here: creating one needs an authenticated owner or
 * employee principal, and the office has none of its own (docs/team-goal-management.md).
 *
 * Tests: `test/assignment-goal-service.test.ts`.
 *
 * @module assignment-goal-service
 */
import { guardedCallback } from './utils/guarded-callback.js';
import {
  GOAL_RESUME_FORGET_MS,
  GOAL_RESUME_LINE,
  assignmentGoalText,
  goalBillingRefusal,
  goalMoneyScreen,
  goalResumeDueAt,
  planAssignmentGoal,
  readGoalIndicator,
  readGoalLostToSignIn,
  rulesReminderLine,
  rulesRoom,
  type AssignmentGoal,
  type AssignmentGoalRecord,
  type ContextResetCause,
  type GoalIndicator,
  type GoalBilling,
  type GoalPlan,
  type GoalResumeRecord,
  type ShownGoal,
} from './assignment-goal-policy.js';
import type { AssignmentGoalStore } from './assignment-goal-store.js';
import type { AssignmentCard } from './board-types.js';
import type { ChatRoom } from './chatroom-store.js';
import type { CompanySettings } from './company-types.js';
import { typeIntoIdlePane, type ModelEmployee, type TypingSession } from './employee-model-service.js';
import type { SessionContextReset } from './session.js';
import { promptStillInComposer } from './session-submit-verifier.js';

/** How often every employee is looked at. */
export const GOAL_TICK_MS = 20_000;
/** The first look after boot waits for startup and restore. */
export const GOAL_FIRST_TICK_MS = 60_000;
/** How long a typed `/goal` is watched for on screen. */
export const GOAL_CONFIRM_MS = 20_000;
/** Typings of one goal that never showed on screen, before the office waits GOAL_RETRY_BACKOFF_MS. */
export const GOAL_MAX_TRIES = 3;
export const GOAL_RETRY_BACKOFF_MS = 6 * 60 * 60_000;
/** The least time between two goals the office sets for one employee: each starts a turn. */
export const GOAL_MIN_INTERVAL_MS = 5 * 60_000;
/**
 * The least time between two goals the office sets or replaces across the whole office. Each starts a loop of turns, so
 * agents start one at a time, never all at once after a start or a Board change.
 */
export const GOAL_OFFICE_SPACING_MS = 2 * 60_000;
/**
 * How often one goal is given again after the provider dropped it at a refused sign-in. Each time needs a read of
 * the laptop's sign-in, made after the goal was lost, that found it usable; past this many the goal stays ended.
 */
export const GOAL_SIGN_IN_RESETS = 3;
/** The least time between two rules reminders to one employee. */
export const RULES_REMINDER_MIN_INTERVAL_MS = 30 * 60_000;

/** The session calls the service needs; `Session` satisfies it. */
export interface GoalSession extends TypingSession {
  readonly id: string;
  readonly mode: string;
  readonly contextReset: SessionContextReset;
  /** When the pane was last found idle (the end of its last turn, or its start); 0 or absent when never. */
  readonly lastPromptTime?: number;
  /** What the idle pane says its agent left running (a monitor, a background shell), or nothing. */
  readonly watching?: string | null;
  readScreenAsync(): Promise<string | null>;
  /** Press Enter for the office's own line left unsent, only while the whole composer is that line and idle. */
  resubmitStranded?(text: string): boolean;
  /** A line a person submitted through the office (`Session` emits it for input from the owner's own routes). */
  on?(event: 'promptSubmitted', listener: (prompt: string) => void): unknown;
}

export interface AssignmentGoalAuditEntry {
  readonly admin: 'office assignment goals';
  readonly action: string;
  readonly target: string;
  readonly detail: Record<string, unknown>;
}

export interface AssignmentGoalDeps {
  store: Pick<AssignmentGoalStore, 'get' | 'set' | 'delete'>;
  employees(): readonly ModelEmployee[];
  session(sessionId: string): GoalSession | undefined;
  /** Available assignments in committed Board order. Undefined while the Board cannot be read. */
  assignments(employeeId: string): readonly AssignmentCard[] | undefined;
  rooms(): readonly ChatRoom[];
  settings(
    owner: string | undefined
  ): Pick<CompanySettings, 'assignmentGoals' | 'rulesReminder' | 'assignmentGoalsOnExtraUsage'>;
  /** Does this CLI have a goal loop the office can set (registry `capabilities.nativeGoal`)? */
  takesGoal(mode: string): boolean;
  /** May the office type a line into this CLI's pane (it has a composer, and does not read chat by polling)? */
  takesTypedLine(mode: string): boolean;
  /** The CLI's composer glyph (`capabilities.workDetect.promptGlyph`). */
  glyph(mode: string): string;
  /**
   * What this employee's turns cost (goalBillingRefusal): no goal is set, replaced or kept where they could cost
   * money. May read the plan list.
   */
  billing(employee: ModelEmployee): GoalBilling | Promise<GoalBilling>;
  /** Record in the plan's money facts that a screen of this employee showed extra (paid) usage or a usage limit. */
  noteMoney?(employee: ModelEmployee, seen: 'extra-usage' | 'limit'): void;
  /**
   * The last read of the plan sign-in this employee's laptop holds: whether it can be used, and when it was read.
   * Undefined when there is no such read. With this port, a goal lost to a refused sign-in is given again as soon
   * as a later read found a usable sign-in; without it, after the usual time between two goals.
   */
  signIn?(employee: ModelEmployee): { readonly usable: boolean; readonly checkedAt: number } | undefined;
  /**
   * Why the office is still restoring this session after it started, or undefined when it is not: its terminal is still
   * being attached, or chat delivery has not put back what it owed from before the restart.
   */
  restoring?(sessionId: string): string | undefined;
  /** Append to the office audit trail; may reject, never throws synchronously. */
  audit(entry: AssignmentGoalAuditEntry): Promise<void> | void;
  now?(): number;
  sleep?(ms: number): Promise<void>;
  log?(line: string): void;
}

/** What GET /api/company shows on an employee. */
export interface AssignmentGoalView {
  /** The goal line the office set or last set, and the Board items it names. */
  text?: string;
  items?: readonly string[];
  state: AssignmentGoalRecord['state'] | 'none';
  at?: number;
  /** What the office is waiting for, in plain words, when a step is due but not taken yet. */
  waiting?: string;
}

interface Attempt {
  command: string;
  tries: number;
  failedAt?: number;
}

export class AssignmentGoalService {
  /** Per employee: the session and its context-reset count already accounted for. */
  private readonly seen = new Map<string, { sessionId: string; count: number }>();
  /** Per employee: a new context whose reminder is still to be typed. */
  private readonly pendingReminder = new Map<string, { cause: ContextResetCause; at: number }>();
  private readonly lastReminderAt = new Map<string, number>();
  /** Per employee: when its agent last started a new conversation, which removes any goal. */
  private readonly newConversationAt = new Map<string, number>();
  private readonly lastGoalAt = new Map<string, number>();
  private readonly attempts = new Map<string, Attempt>();
  private readonly waits = new Map<string, string>();
  private readonly busy = new Set<string>();
  /** Per employee: the latest time the goal on screen can have been set (`GoalPlanInput.seenSetAt`). */
  private readonly seenSetAt = new Map<string, number>();
  /** Sessions whose submitted lines this service hears. */
  private readonly listening = new WeakSet<object>();
  /** Per employee: a line the office typed whose Enter was withheld, which may sit in the composer. */
  private readonly stranded = new Map<string, string>();
  /**
   * Per employee: the office's goal for these assignments (`key`) was dropped by the provider at a refused sign-in,
   * seen at `at`. `pending` until it is given again; `tries` counts how often it was (GOAL_SIGN_IN_RESETS).
   */
  private readonly signInLost = new Map<string, { key: string; at: number; tries: number; pending: boolean }>();
  /** Per employee: the resume lines typed for the goal on screen (GOAL_RESUME_BACKOFF_MS). Kept in memory only. */
  private readonly resumed = new Map<string, GoalResumeRecord>();
  /** Per employee: since when every look has found the pane of this session idle with a goal shown (`idleSince`). */
  private readonly idleSeen = new Map<string, { sessionId: string; since: number }>();
  /** When the office last typed a goal for anyone (GOAL_OFFICE_SPACING_MS). */
  private officeGoalAt: number | undefined;
  private ticking = false;
  private firstTick: ReturnType<typeof setTimeout> | undefined;
  private interval: ReturnType<typeof setInterval> | undefined;

  constructor(private readonly deps: AssignmentGoalDeps) {}

  start(): void {
    if (this.interval || this.firstTick) return;
    this.firstTick = setTimeout(() => {
      this.firstTick = undefined;
      void this.tick();
      this.interval = setInterval(
        guardedCallback('assignment goals', () => this.tick()),
        GOAL_TICK_MS
      );
      this.interval.unref?.();
    }, GOAL_FIRST_TICK_MS);
    this.firstTick.unref?.();
  }

  stop(): void {
    if (this.firstTick) clearTimeout(this.firstTick);
    if (this.interval) clearInterval(this.interval);
    this.firstTick = undefined;
    this.interval = undefined;
  }

  private now(): number {
    return (this.deps.now ?? Date.now)();
  }

  private log(line: string): void {
    (this.deps.log ?? console.log)(`[goals] ${line}`);
  }

  private audit(employee: ModelEmployee, action: string, detail: Record<string, unknown>): void {
    try {
      void Promise.resolve(
        this.deps.audit({
          admin: 'office assignment goals',
          action,
          target: employee.id,
          detail: { name: employee.name, ...detail },
        })
      ).catch(() => undefined);
    } catch {
      /* the log line is the record */
    }
  }

  /**
   * A rules reminder or a goal is being typed or watched for now, for anyone: an office restart would cut it off between
   * its record and its keys, or between its keys and what the screen showed.
   */
  typing(): string | undefined {
    return this.busy.size > 0 ? 'a rules reminder or an assignment goal that is being typed' : undefined;
  }

  /** What the office set as this employee's goal, and what it waits for. Read-only. */
  status(employeeId: string): AssignmentGoalView {
    const record = this.deps.store.get(employeeId);
    const waiting = this.waits.get(employeeId);
    if (!record) return { state: 'none', ...(waiting ? { waiting } : {}) };
    return {
      text: record.text,
      items: record.items,
      state: record.state,
      at: record.at,
      ...(waiting ? { waiting } : {}),
    };
  }

  /**
   * One look at every employee, one after the other, so a goal whose typing was refused gives its turn to the next
   * employee in the same look (GOAL_OFFICE_SPACING_MS). Overlapping ticks are skipped.
   */
  async tick(): Promise<void> {
    if (this.ticking) return;
    this.ticking = true;
    try {
      const employees = this.deps.employees().filter((e) => !e.onVacation && e.desiredRunning !== false);
      for (const employee of employees)
        await this.reconcile(employee).catch((error) => this.log(`${employee.name}: ${message(error)}`));
    } finally {
      this.ticking = false;
    }
  }

  /** One step for one employee: the rules reminder if one is due, else the goal. Single-flight per employee. */
  async reconcile(employee: ModelEmployee, waitMs = GOAL_CONFIRM_MS): Promise<void> {
    if (this.busy.has(employee.id)) return;
    const session = this.deps.session(employee.sessionId);
    if (!session) return;
    this.busy.add(employee.id);
    try {
      this.noteContextResets(employee, session);
      this.listen(employee, session);
      // Nothing is typed before the office has attached the terminal again and put back the chat owed from before.
      const restoring = this.deps.restoring?.(employee.sessionId);
      if (restoring) {
        this.waits.set(employee.id, `waits until ${restoring}`);
        return;
      }
      if (await this.takeUpStranded(employee, session)) return;
      const settings = this.deps.settings(employee.owner);
      if (await this.remindRules(employee, session, settings.rulesReminder !== false)) return;
      if (settings.assignmentGoals !== false && this.deps.takesGoal(session.mode))
        await this.applyGoal(employee, session, waitMs, settings.assignmentGoalsOnExtraUsage === true);
    } finally {
      this.busy.delete(employee.id);
    }
  }

  /** Take up the new contexts the session counted since the last look. A new session object counts from zero. */
  private noteContextResets(employee: ModelEmployee, session: GoalSession): void {
    const reset = session.contextReset;
    const seen = this.seen.get(employee.id);
    const before = seen && seen.sessionId === session.id && seen.count <= reset.count ? seen.count : 0;
    this.seen.set(employee.id, { sessionId: session.id, count: reset.count });
    if (reset.count <= before || reset.cause === 'none') return;
    this.pendingReminder.set(employee.id, { cause: reset.cause, at: reset.at });
    if (reset.conversationAt > (this.newConversationAt.get(employee.id) ?? 0))
      this.newConversationAt.set(employee.id, reset.conversationAt);
  }

  // ─── Rules reminder ──────────────────────────────────────────────────────────

  /** True when this look was spent on the reminder: it was typed, or it is due and the pane does not allow it yet. */
  private async remindRules(employee: ModelEmployee, session: GoalSession, enabled: boolean): Promise<boolean> {
    const pending = this.pendingReminder.get(employee.id);
    if (!pending) return false;
    const room =
      enabled && this.deps.takesTypedLine(session.mode) ? rulesRoom(this.deps.rooms(), employee.owner) : undefined;
    if (!room) {
      this.pendingReminder.delete(employee.id);
      return false;
    }
    const last = this.lastReminderAt.get(employee.id);
    if (last !== undefined && this.now() - last < RULES_REMINDER_MIN_INTERVAL_MS) return false;
    const line = rulesReminderLine(pending.cause, room);
    // A line whose write may have reached the pane counts as typed: it is never typed a second time.
    let unconfirmed = false;
    const refused = await typeIntoIdlePane(session, this.deps.glyph(session.mode), line, () => (unconfirmed = true));
    if (refused) {
      this.waits.set(employee.id, `the rules reminder waits: ${refused}`);
      return true;
    }
    this.waits.delete(employee.id);
    if (unconfirmed) this.strand(employee, line);
    this.pendingReminder.delete(employee.id);
    this.lastReminderAt.set(employee.id, this.now());
    this.log(
      `${employee.name}: ${unconfirmed ? 'unconfirmed: ' : ''}told to reread the rules room after ${pending.cause}`
    );
    this.audit(employee, unconfirmed ? 'rules_reminder_unconfirmed' : 'rules_reminder_sent', {
      cause: pending.cause,
      contextAt: pending.at,
      roomId: room.id,
      line,
    });
    return true;
  }

  // ─── Assignment goal ─────────────────────────────────────────────────────────

  private async applyGoal(
    employee: ModelEmployee,
    session: GoalSession,
    waitMs: number,
    onExtraUsage: boolean
  ): Promise<void> {
    if (session.pid === null) {
      this.idleSeen.delete(employee.id);
      return;
    }
    // A Board that cannot be read is no change: an empty list would clear every goal, and set them all again on load.
    const assignments = this.deps.assignments(employee.id);
    if (!assignments) {
      this.waits.set(employee.id, 'the goal stays as it is while the Board cannot be read');
      return;
    }
    const screen = await session.readScreenAsync();
    const indicator = readGoalIndicator(screen);
    if (!indicator) return;
    this.noteMoney(employee, session, screen);
    const seenSetAt = this.noteSetAt(employee, indicator);
    // The resume lines are counted for the goal on screen: with it gone, the next goal starts from none.
    if (indicator.state !== 'set') this.resumed.delete(employee.id);
    if (indicator.state !== 'set' || session.isWorking) this.idleSeen.delete(employee.id);
    const record = this.deps.store.get(employee.id);
    const desired = assignmentGoalText(assignments);
    const plan = planAssignmentGoal({
      desired,
      record,
      indicator,
      now: this.now(),
      newConversationAt: this.newConversationAt.get(employee.id) ?? 0,
      ...(seenSetAt === undefined ? {} : { seenSetAt }),
      ...(this.lostToSignIn(employee, screen, indicator.state === 'none' ? desired : null)
        ? { lostToSignIn: true }
        : {}),
    });
    // Mid-turn the screen is read too, so a goal someone set over the office's is seen while it is young; a pane
    // mid-turn may not show the indicator, so nothing else is taken from it, and nothing is typed.
    if (session.isWorking) {
      if (plan.kind === 'leave' && plan.record && record) await this.mark(employee, plan.record);
      return;
    }
    if ((plan.kind === 'none' || plan.kind === 'leave') && plan.record && record)
      await this.mark(employee, plan.record);
    // The office's own goal on screen where its turns could now cost money: it is cleared, and set again only once
    // the money facts allow it.
    if (ownGoalShown(plan, indicator, record)) {
      const refused = await this.moneyRefusal(employee, session, screen, onExtraUsage);
      if (refused) return this.clearGoal(employee, session, record!, waitMs, refused);
    }
    await this.follow(employee, session, plan, record, screen, waitMs, onExtraUsage);
    // The goal on screen stays as it is. With assignments open and the agent idle, its loop may have stopped.
    if ((plan.kind === 'none' || plan.kind === 'leave') && indicator.state === 'set' && desired)
      await this.resumeStopped(employee, session, screen, onExtraUsage);
  }

  /**
   * Since when the pane has been idle with its goal shown. The terminal says when it last found the pane idle
   * (`lastPromptTime`). One that has not found it so yet, because it was attached to an agent that was idle already (as
   * after an office restart), is counted from the first of this service's own looks, without a break and in the same
   * session, that found it idle with a goal shown; a look that finds a turn or no goal ends that run.
   */
  private idleSince(employee: ModelEmployee, session: GoalSession): number {
    const seen = this.idleSeen.get(employee.id);
    const since = seen?.sessionId === session.id ? seen.since : this.now();
    if (seen?.sessionId !== session.id) this.idleSeen.set(employee.id, { sessionId: session.id, since });
    return session.lastPromptTime && session.lastPromptTime > 0 ? session.lastPromptTime : since;
  }

  /**
   * Type the resume line when the goal loop has stopped (`goalResumeDueAt`): the agent has sat idle at its prompt with
   * the goal still shown. Typed as a goal is: only into an idle, empty composer, never where its turns could cost
   * money, and one start at a time across the office.
   */
  private async resumeStopped(
    employee: ModelEmployee,
    session: GoalSession,
    screen: string | null,
    onExtraUsage: boolean
  ): Promise<void> {
    const now = this.now();
    const idleSince = this.idleSince(employee, session);
    const background = !!session.watching;
    const before = this.resumed.get(employee.id);
    const due = goalResumeDueAt({ idleSince, background, now, ...(before ? { resumed: before } : {}) });
    if (due === undefined || now < due) return;
    const costs = await this.moneyRefusal(employee, session, screen, onExtraUsage);
    if (costs) {
      this.waits.set(employee.id, `no resume line is typed while ${costs}`);
      return;
    }
    const release = this.claimOfficeTurn(employee);
    if (!release) return;
    // A line whose write may have reached the pane counts as typed: it is never typed a second time.
    let unconfirmed = false;
    const refused = await typeIntoIdlePane(
      session,
      this.deps.glyph(session.mode),
      GOAL_RESUME_LINE,
      () => (unconfirmed = true)
    );
    if (refused) {
      release();
      this.waits.set(employee.id, `the resume line for its stopped goal waits: ${refused}`);
      return;
    }
    this.waits.delete(employee.id);
    if (unconfirmed) this.strand(employee, GOAL_RESUME_LINE);
    const count = before && now - before.lastAt < GOAL_RESUME_FORGET_MS ? before.count + 1 : 1;
    this.resumed.set(employee.id, { count, lastAt: this.now() });
    const idleMinutes = Math.round((now - idleSince) / 60_000);
    this.log(
      `${employee.name}: ${unconfirmed ? 'unconfirmed: ' : ''}idle for ${idleMinutes} min with its goal still set; ` +
        `typed the resume line (${count})`
    );
    this.audit(employee, unconfirmed ? 'assignment_goal_resume_unconfirmed' : 'assignment_goal_resumed', {
      idleMinutes,
      background,
      count,
      line: GOAL_RESUME_LINE,
    });
  }

  /** Why no goal may run for this employee now, from what its turns cost (`goalBillingRefusal`). */
  private async moneyRefusal(
    employee: ModelEmployee,
    session: GoalSession,
    screen: string | null,
    onExtraUsage: boolean
  ): Promise<string | undefined> {
    const billing = await this.deps.billing(employee);
    return goalBillingRefusal(billing, screen, this.deps.glyph(session.mode), this.now(), onExtraUsage);
  }

  /** Tell the plan's money facts what this screen showed of money, working or not. */
  private noteMoney(employee: ModelEmployee, session: GoalSession, screen: string | null): void {
    const seen = goalMoneyScreen(screen, this.deps.glyph(session.mode), this.now());
    if (!seen) return;
    try {
      this.deps.noteMoney?.(employee, seen);
    } catch (error) {
      this.log(`${employee.name}: ${message(error)}`);
    }
  }

  /** The step the plan names, at an idle moment. */
  private async follow(
    employee: ModelEmployee,
    session: GoalSession,
    plan: GoalPlan,
    record: AssignmentGoalRecord | undefined,
    screen: string | null,
    waitMs: number,
    onExtraUsage: boolean
  ): Promise<void> {
    switch (plan.kind) {
      case 'none':
      case 'leave':
        if (!this.pendingReminder.has(employee.id)) this.waits.delete(employee.id);
        return;
      case 'clear':
        return this.clearGoal(employee, session, record!, waitMs);
      case 'set': {
        const refused = await this.moneyRefusal(employee, session, screen, onExtraUsage);
        if (refused) {
          this.waits.set(employee.id, `no goal is set while ${refused}`);
          return;
        }
        return this.setGoal(employee, session, plan.goal, record, plan.shown, waitMs, plan.again === 'sign-in');
      }
    }
  }

  /**
   * May the goal for these assignments be given again because the provider dropped it at a refused sign-in? The
   * loss is remembered from the look that showed it, since the line scrolls away while the sign-in is put right.
   * `desired` is null while a goal is on screen or nothing is open, which ends what was remembered.
   */
  private lostToSignIn(employee: ModelEmployee, screen: string | null, desired: AssignmentGoal | null): boolean {
    let lost = this.signInLost.get(employee.id);
    if (!desired || (lost && lost.key !== desired.key)) {
      // A goal on screen leaves the count of an earlier loss of the same goal in place.
      if (!desired && lost && !lost.pending) return false;
      this.signInLost.delete(employee.id);
      if (!desired) return false;
      lost = undefined;
    }
    if (!lost?.pending && readGoalLostToSignIn(screen)) {
      lost = { key: desired.key, at: this.now(), tries: lost?.tries ?? 0, pending: true };
      this.signInLost.set(employee.id, lost);
      this.log(`${employee.name}: the provider dropped the goal at a refused sign-in`);
    }
    if (!lost?.pending || lost.tries >= GOAL_SIGN_IN_RESETS) return false;
    if (!this.deps.signIn) return true;
    const read = this.deps.signIn(employee);
    if (read?.usable && read.checkedAt >= lost.at) return true;
    this.waits.set(employee.id, 'the goal is given again once the laptop holds a sign-in that works');
    return false;
  }

  /** The latest time the goal on screen can have been set, over the looks since it showed. */
  private noteSetAt(employee: ModelEmployee, indicator: GoalIndicator): number | undefined {
    if (indicator.state !== 'set') {
      this.seenSetAt.delete(employee.id);
      return undefined;
    }
    const before = this.seenSetAt.get(employee.id);
    if (indicator.maxAgeMs === undefined) return before;
    const at = Math.max(before ?? 0, this.now() - indicator.maxAgeMs);
    this.seenSetAt.set(employee.id, at);
    return at;
  }

  /**
   * A line the owner (or anyone at the terminal through the office) submitted. `/goal …` is a goal the office did not
   * set taking the place of its own; `/goal clear` ends the office's goal. Either way the office's goal is no longer
   * the one on screen, whatever the elapsed time the indicator shows later.
   */
  private async userPrompt(employee: ModelEmployee, prompt: string): Promise<void> {
    const command = /^\s*\/goal(?:\s+(.*))?$/s.exec(prompt);
    if (!command) return;
    const record = this.deps.store.get(employee.id);
    if (!record || (record.state !== 'typed' && record.state !== 'set')) return;
    const cleared = (command[1] ?? '').trim().toLowerCase() === 'clear';
    await this.mark(employee, { ...record, previous: undefined, state: cleared ? 'ended' : 'superseded' });
  }

  /** Hear what is submitted in this session from now on; once per session object. */
  private listen(employee: ModelEmployee, session: GoalSession): void {
    if (!session.on || this.listening.has(session)) return;
    this.listening.add(session);
    session.on('promptSubmitted', (prompt: string) => {
      void this.userPrompt(employee, prompt).catch((error) => this.log(`${employee.name}: ${message(error)}`));
    });
  }

  /** Record a change the screen showed: the office's goal confirmed, ended by itself, or replaced by someone else. */
  private async mark(employee: ModelEmployee, record: AssignmentGoalRecord) {
    const state = record.state;
    await this.deps.store.set(employee.id, record);
    const action = state === 'set' ? 'assignment_goal_set' : `assignment_goal_${state}`;
    this.log(`${employee.name}: goal ${state}: ${record.text}`);
    this.audit(employee, action, { text: record.text, items: record.items });
  }

  /** May this command be typed now? Not while a goal was set a moment ago, nor while a failed one waits its backoff. */
  private mayType(employee: ModelEmployee, command: string, rateLimited: boolean): boolean {
    const last = this.lastGoalAt.get(employee.id);
    if (rateLimited && last !== undefined && this.now() - last < GOAL_MIN_INTERVAL_MS) {
      this.waits.set(employee.id, 'the last goal was set less than five minutes ago');
      return false;
    }
    const attempt = this.attempts.get(employee.id);
    if (attempt?.command !== command || attempt.failedAt === undefined) return true;
    if (this.now() - attempt.failedAt < GOAL_RETRY_BACKOFF_MS) return false;
    this.attempts.delete(employee.id);
    return true;
  }

  /**
   * Take the office's one goal turn: none while another employee's goal was typed less than GOAL_OFFICE_SPACING_MS ago.
   * Returns how to give it back when nothing was typed after all, or undefined when it is taken.
   */
  private claimOfficeTurn(employee: ModelEmployee): (() => void) | undefined {
    const last = this.officeGoalAt;
    const now = this.now();
    if (last !== undefined && now - last < GOAL_OFFICE_SPACING_MS) {
      this.waits.set(employee.id, 'goals start one at a time: another goal was set less than two minutes ago');
      return undefined;
    }
    this.officeGoalAt = now;
    return () => {
      if (this.officeGoalAt === now) this.officeGoalAt = last;
    };
  }

  private async setGoal(
    employee: ModelEmployee,
    session: GoalSession,
    goal: AssignmentGoal,
    previous: AssignmentGoalRecord | undefined,
    shown: ShownGoal | undefined,
    waitMs: number,
    /** Given again after a refused sign-in, with a read that says the sign-in works now: the earlier one started no turn. */
    again = false
  ): Promise<void> {
    const command = `/goal ${goal.text}`;
    const replaces = shown !== undefined;
    if (!this.mayType(employee, command, !(again && this.deps.signIn))) return;
    // Claimed before the first await, so two employees looked at in the same tick cannot both take the turn.
    const release = this.claimOfficeTurn(employee);
    if (!release) return;
    // Recorded before anything is typed, so an office restart in between still knows the goal is the office's.
    // A replacement keeps the goal it replaces, which stays the one on screen until the new one shows there.
    const record: AssignmentGoalRecord = {
      text: goal.text,
      items: goal.items,
      state: 'typed',
      at: this.now(),
      key: goal.key,
      ...(shown ? { previous: shown } : {}),
    };
    await this.deps.store.set(employee.id, record);
    const typed = await this.type(employee, session, command);
    const lost = again && typed ? this.signInLost.get(employee.id) : undefined;
    if (lost) {
      lost.tries += 1;
      lost.pending = false;
      this.log(`${employee.name}: goal given again after a refused sign-in (${lost.tries} of ${GOAL_SIGN_IN_RESETS})`);
    }
    if (typed === 'unconfirmed') {
      // It may sit in the composer, or have been sent: the record and the turn stay the office's.
      this.lastGoalAt.set(employee.id, this.now());
      return;
    }
    if (!typed) {
      // Nothing was typed: what the office owned before stands, and a goal typed by hand now is never taken for its own.
      release();
      await (previous ? this.deps.store.set(employee.id, previous) : this.deps.store.delete(employee.id));
      return;
    }
    this.lastGoalAt.set(employee.id, this.now());
    // A goal that was typed starts a turn itself, and the resume lines of the one before it no longer count.
    this.resumed.delete(employee.id);
    // A replacement shows as the indicator with a fresh elapsed time, or as the turn a new goal starts at once.
    const started = this.now();
    let turnStarted = false;
    const seen = await this.watch(session, waitMs, (screen) => {
      turnStarted ||= session.isWorking;
      const indicator = readGoalIndicator(screen);
      const fresh = (indicator?.state === 'set' && indicator.maxAgeMs) || 0;
      return indicator?.state === 'set' && (!replaces || turnStarted || fresh <= this.now() - started + 60_000);
    });
    if (seen) {
      await this.deps.store.set(employee.id, {
        text: goal.text,
        items: goal.items,
        state: 'set',
        at: record.at,
        key: goal.key,
      });
      this.attempts.delete(employee.id);
      this.log(`${employee.name}: goal ${replaces ? 'replaced' : 'set'}: ${goal.text}`);
      this.audit(employee, replaces ? 'assignment_goal_replaced' : 'assignment_goal_set', {
        text: goal.text,
        items: goal.items,
        total: goal.total,
        ...((shown ?? previous) ? { previous: (shown ?? previous)!.text } : {}),
      });
      return;
    }
    this.unconfirmed(employee, command);
  }

  private async clearGoal(
    employee: ModelEmployee,
    session: GoalSession,
    record: AssignmentGoalRecord,
    waitMs: number,
    why = 'no open assignments'
  ): Promise<void> {
    const command = '/goal clear';
    if (!this.mayType(employee, command, false) || (await this.type(employee, session, command)) !== 'typed') return;
    const shown = await this.watch(
      session,
      waitMs,
      (screen) => readGoalIndicator(screen)?.state === 'none' || /\b(?:Goal cleared:|No goal set)/.test(screen ?? '')
    );
    if (!shown) return this.unconfirmed(employee, command);
    await this.deps.store.set(employee.id, { ...record, state: 'cleared', at: this.now() });
    this.attempts.delete(employee.id);
    this.log(`${employee.name}: goal cleared, ${why}: ${record.text}`);
    this.audit(employee, 'assignment_goal_cleared', { text: record.text, items: record.items, why });
  }

  /**
   * Type one command. `unconfirmed`: it may have reached the pane without being sent (its Enter was withheld, or the
   * write failed after it began); it is never typed again, and the line left in the composer is taken up later
   * (`takeUpStranded`). Undefined: nothing was typed.
   */
  private async type(
    employee: ModelEmployee,
    session: GoalSession,
    command: string
  ): Promise<'typed' | 'unconfirmed' | undefined> {
    let unconfirmed = false;
    const refused = await typeIntoIdlePane(session, this.deps.glyph(session.mode), command, () => (unconfirmed = true));
    if (refused) {
      this.waits.set(employee.id, `the goal waits: ${refused}`);
      return undefined;
    }
    this.waits.delete(employee.id);
    if (!unconfirmed) return 'typed';
    this.strand(employee, command);
    return 'unconfirmed';
  }

  /** A line of the office's that may sit unsent in the composer: it is taken up at the next idle moment. */
  private strand(employee: ModelEmployee, line: string): void {
    this.stranded.set(employee.id, line);
    this.waits.set(
      employee.id,
      `${line.slice(0, 40)}… may sit unsent in the composer; Enter is pressed once the pane is idle`
    );
    this.log(`${employee.name}: ${line.slice(0, 60)} was not confirmed sent`);
  }

  /**
   * A line the office typed whose Enter was withheld. Enter is pressed for it only when the whole composer is exactly
   * that line and the pane is idle (`Session.resubmitStranded`, as for the office's own chat wake line). A composer
   * that no longer holds it (someone sent or cleared it) ends the wait. True when this look was spent on it.
   */
  private async takeUpStranded(employee: ModelEmployee, session: GoalSession): Promise<boolean> {
    const line = this.stranded.get(employee.id);
    if (line === undefined) return false;
    if (session.resubmitStranded?.(line)) {
      this.stranded.delete(employee.id);
      this.waits.delete(employee.id);
      this.log(`${employee.name}: pressed Enter for ${line.slice(0, 60)}, left unsent in the composer`);
      this.audit(employee, 'assignment_goal_line_resubmitted', { line });
      return true;
    }
    const screen = await session.readScreenAsync();
    if (screen !== null && promptStillInComposer(screen, line, this.deps.glyph(session.mode)) === false) {
      this.stranded.delete(employee.id);
      this.waits.delete(employee.id);
      return false;
    }
    return true;
  }

  /** Read the screen until `done` holds or the time is up. */
  private async watch(
    session: GoalSession,
    waitMs: number,
    done: (screen: string | null) => boolean
  ): Promise<boolean> {
    const sleep = this.deps.sleep ?? ((ms: number) => new Promise<void>((resolve) => setTimeout(resolve, ms)));
    const deadline = this.now() + waitMs;
    for (;;) {
      if (done(await session.readScreenAsync())) return true;
      if (this.now() >= deadline) return false;
      await sleep(1000);
    }
  }

  /** A typed command did not show on screen: try again at a later idle moment, a few times, then after a long wait. */
  private unconfirmed(employee: ModelEmployee, command: string): void {
    const previous = this.attempts.get(employee.id);
    const attempt: Attempt = { command, tries: previous?.command === command ? previous.tries + 1 : 1 };
    if (attempt.tries >= GOAL_MAX_TRIES) {
      attempt.failedAt = this.now();
      this.waits.set(
        employee.id,
        `${command.slice(0, 40)}… did not show on screen after ${attempt.tries} tries; tried again in six hours`
      );
      this.audit(employee, 'assignment_goal_unconfirmed', { command, tries: attempt.tries });
    }
    this.attempts.set(employee.id, attempt);
    this.log(`${employee.name}: ${command.slice(0, 60)} did not show on screen (try ${attempt.tries})`);
  }
}

/** The office's own goal is the one on screen: it is current, or about to be replaced by the office. */
function ownGoalShown(plan: GoalPlan, indicator: GoalIndicator, record: AssignmentGoalRecord | undefined): boolean {
  if (indicator.state !== 'set' || !record || (record.state !== 'typed' && record.state !== 'set')) return false;
  return plan.kind === 'none' || (plan.kind === 'set' && plan.replaces);
}

const message = (error: unknown) => (error instanceof Error ? error.message : String(error));
