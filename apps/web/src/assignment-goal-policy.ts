/**
 * @fileoverview Pure rules for an employee's goal and for the rules-room reminder. No I/O.
 *
 * - `assignmentGoalText`: one bounded goal line built from the employee's ordered open Board items.
 * - `readGoalIndicator`: does the pane show Claude Code's `◎ /goal active (3h)` indicator, and how old is that goal?
 * - `planAssignmentGoal`: set, replace, clear or leave the goal, given what the office set before and what the pane shows.
 *   A goal the office did not set is never touched.
 * - `rulesRoom` / `rulesReminderLine`: the one line that tells an agent with a new or shortened context to reread the
 *   rules room, or nothing when there is no such room or it is empty.
 *
 * Claude Code's goal loop (code.claude.com/docs/en/goal): `/goal <condition>` sets a goal and starts a turn at once;
 * typed while a goal is set, it replaces that goal. `/goal clear` removes it (`Goal cleared: …` or `No goal set`).
 * The loop ends by itself when its condition is met or cannot be met, and `/clear` also removes it. Nothing else ends it,
 * so the goal can also end when no permitted work remains and the agent reported the dependency.
 *
 * Tests: `test/assignment-goal-policy.test.ts`.
 *
 * @module assignment-goal-policy
 */
import type { AssignmentCard } from './board-types.js';
import type { ChatRoom } from './chatroom-store.js';
import { readPlanUsage } from './plan-fallback-policy.js';
import { nativeOffice } from './owner-auth/native-module.js';

export interface AssignmentGoal {
  /** The one line typed after `/goal `. */
  readonly text: string;
  /** The Board items it names, in order. */
  readonly items: readonly string[];
  /** All of the employee's open items, named or not. */
  readonly total: number;
  /**
   * Every open item with its status (`id:status`, sorted): what the goal stands for, whatever words it is put in. A
   * goal that ended is set again only once this changes (`sameAssignments`).
   */
  readonly key: string;
}

/**
 * The goal for an employee's open items, or null when there are none. Items are added in order while the line stays
 * within the prompt budget. The rest are counted, with the command that lists them.
 */
export function assignmentGoalText(open: readonly AssignmentCard[]): AssignmentGoal | null {
  return nativeOffice().officeAssignmentGoalText(open) ?? null;
}

/** What the pane shows of the provider's goal loop. */
export type GoalIndicator =
  | { readonly state: 'none' }
  /** `maxAgeMs`: the most the shown elapsed time can mean (`(3h)` is under four hours); absent when none is shown. */
  | { readonly state: 'set'; readonly maxAgeMs?: number };

/** Read the provider indicator through the same policy available to the standalone Office. */
export function readGoalIndicator(screen: string | null | undefined): GoalIndicator | null {
  return screen == null ? null : nativeOffice().officeAssignmentGoalIndicator(screen);
}

export function readGoalLostToSignIn(screen: string | null | undefined): boolean {
  return screen != null && nativeOffice().officeAssignmentGoalLostToSignIn(screen);
}

/** What the office remembers about the goal it set for one employee. */
export interface AssignmentGoalRecord {
  /** The goal line the office typed. */
  readonly text: string;
  /** The Board items it named. */
  readonly items: readonly string[];
  /**
   * typed: typed, not yet seen on screen. set: seen. ended: it went away by itself (met, impossible, or cleared by
   * someone). superseded: a goal the office did not set took its place. cleared: the office cleared it.
   */
  readonly state: 'typed' | 'set' | 'ended' | 'superseded' | 'cleared';
  /** When the office typed it (or, for cleared, cleared it). */
  readonly at: number;
  /**
   * Only while a replacement is `typed`: the office's own goal that was on screen when it was typed. It stays the goal
   * on screen until the replacement is seen there, so a replacement that never showed is typed again, never taken as set.
   */
  readonly previous?: ShownGoal;
  /** The assignments it stood for (`AssignmentGoal.key`); absent in a record from before it was kept. */
  readonly key?: string;
}

/** A goal of the office's that is on screen: its line, its items and when it was typed. */
export interface ShownGoal {
  readonly text: string;
  readonly items: readonly string[];
  readonly at: number;
  readonly key?: string;
}

export type GoalPlan =
  | { readonly kind: 'none'; readonly why: string; readonly record?: AssignmentGoalRecord }
  /** `shown`: for a replacement, the office's goal on screen that it replaces. */
  /** `again`: the same goal, given again because the provider dropped it at a refused sign-in. */
  | {
      readonly kind: 'set';
      readonly goal: AssignmentGoal;
      readonly replaces: boolean;
      readonly shown?: ShownGoal;
      readonly again?: 'sign-in';
    }
  | { readonly kind: 'clear' }
  | { readonly kind: 'leave'; readonly why: string; readonly record?: AssignmentGoalRecord };

export interface GoalPlanInput {
  readonly desired: AssignmentGoal | null;
  readonly record: AssignmentGoalRecord | undefined;
  readonly indicator: GoalIndicator;
  readonly now: number;
  /** When the agent last started a new conversation (fresh launch, `/clear`), which removes any goal; 0 when never. */
  readonly newConversationAt: number;
  /**
   * The latest time a goal on screen can have been set, over the looks since it showed (now less the most its
   * elapsed time can mean, at each look). One shown set after the office typed its own is someone else's, however
   * coarse the elapsed time it shows later (`(1h)` can mean up to two hours).
   */
  readonly seenSetAt?: number;
  /**
   * The office's goal was dropped by the provider at a refused sign-in (`readGoalLostToSignIn`), and the caller
   * allows giving it again now: the laptop holds a sign-in that works, and it was not given again too often.
   */
  readonly lostToSignIn?: boolean;
}

export function planAssignmentGoal(input: GoalPlanInput): GoalPlan {
  return nativeOffice().officeAssignmentGoalPlan({ ...input, desired: input.desired ?? undefined });
}

/** The one line that starts the next turn of a stopped loop. It sets, replaces and clears no goal. */
export function goalResumeLine(): string {
  return nativeOffice().officeAssignmentGoalResumeLine();
}

/** The resume lines the office typed for the goal on screen: how many, and when the last one. */
export interface GoalResumeRecord {
  readonly count: number;
  readonly lastAt: number;
}

export interface GoalStallInput {
  /** When the pane was last found idle: the end of its last turn, or its start. 0 when the office saw neither. */
  readonly idleSince: number;
  /** The idle pane shows work its agent left running. */
  readonly background: boolean;
  readonly now: number;
  readonly resumed?: GoalResumeRecord;
}

export function goalResumeDueAt(input: GoalStallInput): number | undefined {
  return nativeOffice().officeAssignmentGoalResumeDue(input) ?? undefined;
}

export function goalResumeSent(now: number, publishedAt: number, previous?: GoalResumeRecord): GoalResumeRecord {
  return nativeOffice().officeAssignmentGoalResumeSent(now, publishedAt, previous);
}

/** The room named `rules` of this owner, when it is live and has something in it; undefined otherwise. */
export function rulesRoom(rooms: readonly ChatRoom[], owner: string | undefined): ChatRoom | undefined {
  return rooms.find(
    (room) => nativeOffice().officeRulesRoom({
      name: room.name,
      owner: room.owner,
      direct: room.kind === 'dm',
      archived: Boolean(room.archivedAt),
    }, owner) && rulesContent(room).messages > 0
  );
}

function rulesContent(room: ChatRoom): { messages: number; hasPins: boolean } {
  return nativeOffice().officeRulesContent(room.messages.map((message) => ({
    kind: message.from.kind,
    deleted: Boolean(message.deleted),
    pinned: Boolean(message.pinned),
  })));
}

/** Why the agent's context is new, as the reminder says it. */
export type ContextResetCause = 'compaction' | 'new-conversation' | 'session-start';

/** The one line typed into the pane: reread the rules room with the agents' own command, then carry on. */
export function rulesReminderLine(cause: ContextResetCause, room: ChatRoom): string {
  const content = rulesContent(room);
  return nativeOffice().officeRulesReminder(cause, content.messages, content.hasPins);
}

/** What the office knows of what an employee's turns cost, for the goal loop. */
export interface GoalBilling {
  /** On a subscription plan, with no API key or endpoint of its own that is billed by the token. */
  readonly subscription: boolean;
  /** The plan fallback's plan list says the plan bills per use. */
  readonly payPerUse: boolean;
  /** When a screen on the plan last showed extra (paid) usage; null when the office cannot know (no plan fallback). */
  readonly extraUsageAt: number | undefined | null;
  /** The office's plan list names the plan, so what it says of its billing can be read. False fails the check. */
  readonly readable: boolean;
  /** When a screen on the plan last showed a usage limit, which on a plan with extra usage on leads into paid turns. */
  readonly limitAt?: number;
}

/** What a screen says of money for the goal loop: extra (paid) usage, a usage limit, or nothing. */
export type GoalMoneyObservation = 'extra-usage' | 'limit';

export function goalMoneyScreen(screen: string | null, now: number): GoalMoneyObservation | undefined {
  if (screen === null) return undefined;
  const reading = readPlanUsage(screen, now);
  return reading === 'clear' ? undefined : reading;
}

/**
 * Why no goal may be set or replaced for this employee now, or undefined when one may. A goal starts a loop of turns
 * that nothing but its condition ends, so it is set only where those turns cannot cost money: a subscription plan, not
 * billed per use, on which no extra usage was seen within the plan fallback's own week, and whose screen shows neither
 * a usage limit nor extra usage now, nor showed a limit within its shortest window. Missing billing evidence counts
 * as a refusal. `onExtraUsage` (company setting `assignmentGoalsOnExtraUsage`): the owner lets goals run on extra
 * usage, and only the rules that do not concern it are kept.
 */
export function goalBillingRefusal(
  billing: GoalBilling,
  screen: GoalMoneyObservation | undefined,
  now: number,
  onExtraUsage = false
): string | undefined {
  return nativeOffice().officeAssignmentGoalBilling({
    ...billing,
    extraUsageKnown: billing.extraUsageAt !== null,
    extraUsageAt: billing.extraUsageAt ?? undefined,
    permitExtraUsage: onExtraUsage,
    screen,
    now,
  }) ?? undefined;
}
