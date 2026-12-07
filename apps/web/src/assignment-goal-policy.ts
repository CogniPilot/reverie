/**
 * @fileoverview Pure rules for an employee's goal and for the rules-room reminder. No I/O.
 *
 * - `openAssignments` / `assignmentGoalText`: one goal line built from every open Board item an employee owns (`doing`
 *   first, then by due time, then oldest first), each as its id and a short title, bounded in length.
 * - `readGoalIndicator`: does the pane show Claude Code's `◎ /goal active (3h)` indicator, and how old is that goal?
 * - `planAssignmentGoal`: set, replace, clear or leave the goal, given what the office set before and what the pane shows.
 *   A goal the office did not set is never touched.
 * - `rulesRoom` / `rulesReminderLine`: the one line that tells an agent with a new or shortened context to reread the
 *   rules room, or nothing when there is no such room or it is empty.
 *
 * Claude Code's goal loop (code.claude.com/docs/en/goal): `/goal <condition>` sets a goal and starts a turn at once;
 * typed while a goal is set, it replaces that goal. `/goal clear` removes it (`Goal cleared: …` or `No goal set`).
 * The loop ends by itself when its condition is met or cannot be met, and `/clear` also removes it. Nothing else ends it,
 * so every goal the office sets also counts as met once the agent is blocked, or an item needs the owner, and it said so
 * in the office room (GOAL_STOP_CLAUSE).
 *
 * Tests: `test/assignment-goal-policy.test.ts`.
 *
 * @module assignment-goal-policy
 */
import type { Issue } from './board-types.js';
import type { ChatRoom } from './chatroom-store.js';
import { PLAN_FALLBACK_POLICY, readPlanScreen } from './plan-fallback-policy.js';
import { redact } from './supervisor-escalation-policy.js';
import { stripAnsi } from './utils/index.js';

/** The longest goal line the office types. Claude takes 4,000 characters; a goal is read on every turn. */
export const GOAL_TEXT_MAX = 600;
/** The longest title of one item inside the goal line. */
export const GOAL_TITLE_MAX = 80;
/** How the office reads the full list when the line names only the first items. */
export const GOAL_LIST_COMMAND = 'reverie board show --mine';
/** How an agent closes an item: the goal's condition names it, so the loop knows what "met" is. */
export const GOAL_CLOSE_COMMAND = 'reverie board issue move <id> done';
/**
 * The goal's other way to be met, so the loop it starts can end without every item finished: the agent is blocked, or an
 * item needs the owner, and it said so in the office room (the owner's room named `reverie`). Always the end of the line.
 */
export const GOAL_STOP_CLAUSE =
  ' Or else you are blocked, or an item needs the owner, and you said so in the office room (reverie agent chat say --room reverie).';
/** The rules room, found by name, never by id. */
export const RULES_ROOM_NAME = 'rules';
/** The agents' own command to read a room; more than this many messages needs `--limit`. */
const CHAT_READ_DEFAULT_LIMIT = 30;
const CHAT_READ_MAX_LIMIT = 200;
/** A visible goal younger than the office's own by more than this was set by someone else. */
const OWN_GOAL_MARGIN_MS = 2 * 60_000;

const OPEN_STATUSES = new Set<Issue['status']>(['todo', 'doing']);

/** An employee's open Board items in the goal's order: in progress first, then by due time, then oldest first. */
export function openAssignments(issues: readonly Issue[], employeeId: string): Issue[] {
  return issues
    .filter((issue) => issue.owner === employeeId && OPEN_STATUSES.has(issue.status))
    .sort(
      (a, b) =>
        Number(b.status === 'doing') - Number(a.status === 'doing') ||
        (a.end ?? Number.MAX_SAFE_INTEGER) - (b.end ?? Number.MAX_SAFE_INTEGER) ||
        a.createdAt - b.createdAt ||
        a.id.localeCompare(b.id)
    );
}

/** One item as the goal names it: its id, a short title with no secrets, quotes or line breaks, and `doing` if so. */
function goalItem(issue: Issue): string {
  const title = redact(issue.title, GOAL_TITLE_MAX).replace(/["“”]/g, "'").replace(/\s+/g, ' ');
  return `${issue.id} "${title}"${issue.status === 'doing' ? ' (doing)' : ''}`;
}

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
 * within GOAL_TEXT_MAX; the rest are counted, with the command that lists them. GOAL_STOP_CLAUSE always ends it.
 */
export function assignmentGoalText(open: readonly Issue[]): AssignmentGoal | null {
  if (open.length === 0) return null;
  const head = `Each of your open Reverie Board assignments is finished and moved to done (${GOAL_CLOSE_COMMAND}):`;
  const named: Issue[] = [];
  const line = (count: number, items: readonly Issue[]) => {
    const rest = open.length - count;
    const more = rest > 0 ? `; and ${rest} more (${GOAL_LIST_COMMAND})` : '';
    return `${head} ${items.map(goalItem).join('; ')}${more}.`;
  };
  const budget = GOAL_TEXT_MAX - GOAL_STOP_CLAUSE.length;
  for (const issue of open) {
    if (named.length > 0 && line(named.length + 1, [...named, issue]).length > budget) break;
    named.push(issue);
  }
  let text = line(named.length, named);
  // One item whose title alone is too long still fits: the line is cut, never dropped.
  if (text.length > budget) text = text.slice(0, budget - 1) + '…';
  text += GOAL_STOP_CLAUSE;
  return { text, items: named.map((issue) => issue.id), total: open.length, key: assignmentsKey(open) };
}

/** The open items and their statuses, in a fixed order. */
function assignmentsKey(open: readonly Issue[]): string {
  return open
    .map((issue) => `${issue.id}:${issue.status}`)
    .sort()
    .join(',');
}

/**
 * Does a goal the office set stand for these same assignments? By the items and their statuses, never by the words:
 * a new wording of the line (the stop clause, a title edit) is no new assignment. A record from before the key was
 * kept is compared by its item ids.
 */
function sameAssignments(record: AssignmentGoalRecord, desired: AssignmentGoal): boolean {
  if (record.key !== undefined) return record.key === desired.key;
  const ids = (items: readonly string[]) => [...items].sort().join(',');
  return desired.total === desired.items.length && ids(record.items) === ids(desired.items);
}

/** What the pane shows of the provider's goal loop. */
export type GoalIndicator =
  | { readonly state: 'none' }
  /** `maxAgeMs`: the most the shown elapsed time can mean (`(3h)` is under four hours); absent when none is shown. */
  | { readonly state: 'set'; readonly maxAgeMs?: number };

const UNIT_MS: Readonly<Record<string, number>> = { s: 1000, m: 60_000, h: 3_600_000, d: 86_400_000 };
/** Claude's indicator, right-aligned on its own row above the composer or among the footer items. */
const INDICATOR = /◎\s*\/goal\s+(?:active|paused)\b(?:\s*\((\d+)\s*([smhd]))?/i;
const INDICATOR_ROWS = 15;

/** Read the goal indicator from the bottom of a pane; null when the pane could not be read. */
export function readGoalIndicator(screen: string | null | undefined): GoalIndicator | null {
  if (screen === null || screen === undefined) return null;
  const rows = stripAnsi(screen).split('\n').slice(-INDICATOR_ROWS);
  for (const row of rows.reverse()) {
    const match = INDICATOR.exec(row);
    if (!match) continue;
    if (!match[1] || !match[2]) return { state: 'set' };
    return { state: 'set', maxAgeMs: (Number(match[1]) + 1) * UNIT_MS[match[2].toLowerCase()] };
  }
  return { state: 'none' };
}

/**
 * Claude's own line for a goal it dropped because the provider refused the sign-in. It ends "Run /goal again to
 * continue.": the goal was never pursued. A pane wraps it between any two words.
 */
const LOST_TO_SIGN_IN = /Goal\s+cleared\s+after\s+an\s+unrecoverable\s+error\s+\(authentication\s+failed\)/g;
/** The echo of a goal that was set, which follows every `/goal <condition>`. */
const GOAL_SET_ECHO = /Goal\s+set:/g;

/** Is the last goal event the pane shows a goal dropped at a refused sign-in? False when the pane could not be read. */
export function readGoalLostToSignIn(screen: string | null | undefined): boolean {
  if (screen === null || screen === undefined) return false;
  const text = stripAnsi(screen);
  const last = (pattern: RegExp) => {
    let at = -1;
    for (const match of text.matchAll(pattern)) at = match.index;
    return at;
  };
  const lost = last(LOST_TO_SIGN_IN);
  return lost >= 0 && lost > last(GOAL_SET_ECHO);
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

/** The record in a new state; a replacement's earlier goal is dropped with it. */
function withState(
  record: AssignmentGoalRecord | ShownGoal,
  state: AssignmentGoalRecord['state']
): AssignmentGoalRecord {
  return {
    text: record.text,
    items: record.items,
    state,
    at: record.at,
    ...(record.key === undefined ? {} : { key: record.key }),
  };
}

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

/** Is the goal on screen the one the office set? Only a goal it typed and has not seen replaced. */
function officeOwns(input: GoalPlanInput): boolean {
  const { record, indicator, now } = input;
  if (!record || (record.state !== 'typed' && record.state !== 'set') || indicator.state !== 'set') return false;
  if (input.seenSetAt !== undefined && input.seenSetAt > record.at + OWN_GOAL_MARGIN_MS) return false;
  // A goal that has run for less time than the office's has been set since, by someone else.
  return indicator.maxAgeMs === undefined || indicator.maxAgeMs >= now - record.at - OWN_GOAL_MARGIN_MS;
}

/**
 * The next step for one employee's goal. The office sets the goal to all of the employee's open items; replaces it only
 * when that line changed; clears it when nothing is open; and never touches a goal it did not set. A goal of its own
 * that went away by itself is not typed again with the same text, unless the agent has started a new conversation since,
 * or the provider dropped it at a refused sign-in: that goal was never pursued.
 */
export function planAssignmentGoal(input: GoalPlanInput): GoalPlan {
  const { desired, record, indicator } = input;
  const live = record && (record.state === 'typed' || record.state === 'set');
  if (indicator.state === 'set') {
    if (!officeOwns(input))
      return {
        kind: 'leave',
        why: 'a goal the office did not set is active',
        ...(live ? { record: withState(record, 'superseded') } : {}),
      };
    return planOwnGoal(desired, record!, indicator, input.now);
  }
  // No goal on screen. One the office saw before has ended: met, found impossible, cleared by someone, or by /clear.
  const state = record?.state === 'set' ? 'ended' : record?.state;
  // A typed goal never seen is let go once nothing is open, so a later goal set by hand is never taken for it.
  const ended =
    record?.state === 'set' || (record?.state === 'typed' && !desired) ? { record: withState(record, 'ended') } : {};
  if (!desired) return { kind: 'none', why: 'no open assignments', ...ended };
  if (state === 'ended' && sameAssignments(record!, desired) && input.newConversationAt <= record!.at) {
    if (input.lostToSignIn) return { kind: 'set', goal: desired, replaces: false, again: 'sign-in' };
    return {
      kind: 'none',
      why: 'the same goal ended by itself; it is set again once the assignments change',
      ...ended,
    };
  }
  return { kind: 'set', goal: desired, replaces: false };
}

/**
 * The step for a goal of the office's own on screen. A replacement still `typed` counts as shown only when the goal on
 * screen is younger than the one it replaces; until then the earlier goal is what the agent pursues.
 */
function planOwnGoal(
  desired: AssignmentGoal | null,
  record: AssignmentGoalRecord,
  indicator: Extract<GoalIndicator, { state: 'set' }>,
  now: number
): GoalPlan {
  const earlier = record.state === 'typed' ? record.previous : undefined;
  const newer = indicator.maxAgeMs !== undefined && indicator.maxAgeMs < now - (earlier?.at ?? 0) - OWN_GOAL_MARGIN_MS;
  const onScreen: ShownGoal = earlier && !newer ? earlier : record;
  if (!desired) return { kind: 'clear' };
  if (desired.text !== onScreen.text)
    return {
      kind: 'set',
      goal: desired,
      replaces: true,
      shown: {
        text: onScreen.text,
        items: onScreen.items,
        at: onScreen.at,
        ...(onScreen.key === undefined ? {} : { key: onScreen.key }),
      },
    };
  if (onScreen !== record)
    return {
      kind: 'none',
      why: 'the earlier goal is still on screen and current again',
      record: withState(onScreen, 'set'),
    };
  return {
    kind: 'none',
    why: 'the goal is current',
    ...(record.state === 'typed' ? { record: withState(record, 'set') } : {}),
  };
}

const MINUTE = 60_000;

/**
 * An agent that has sat idle at its prompt this long with a goal still shown has a loop that stopped. A loop that runs
 * starts its next turn when one ends, and the provider's own retries after an error come within minutes. The loop
 * stops with its goal still set when a turn is interrupted, when a new process continues the conversation (a rebuilt
 * laptop, a relaunch: the goal comes back and no turn starts), and when the provider ends a loop that made no
 * progress. In each case it goes on only at the next prompt (code.claude.com/docs/en/goal).
 */
export const GOAL_STALL_MS = 10 * MINUTE;
/**
 * The same, while the pane shows work the agent left running (a background shell, a monitor). The provider checks in
 * on such work by itself 30 minutes, one hour and two hours apart, then no more until the next prompt; the office
 * waits past the longest of those.
 */
export const GOAL_STALL_BACKGROUND_MS = 150 * MINUTE;
/** The wait after the Nth resume line to one employee before the next one; the last value repeats. */
export const GOAL_RESUME_BACKOFF_MS: readonly number[] = [30 * MINUTE, 60 * MINUTE, 120 * MINUTE, 360 * MINUTE];
/** After this long without a resume line the count of them starts over. */
export const GOAL_RESUME_FORGET_MS = 12 * 60 * MINUTE;
/** The one line that starts the next turn of a stopped loop. It sets, replaces and clears no goal. */
export const GOAL_RESUME_LINE =
  `Reverie: your goal is still set and you have open Board assignments (${GOAL_LIST_COMMAND}), but no turn is ` +
  'running. Carry on with them. If you are blocked, or an item needs the owner, say so in the office room ' +
  '(reverie agent chat say --room reverie).';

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

/**
 * When the resume line is due for an idle agent whose goal is still shown: once the pane has been idle for
 * GOAL_STALL_MS (GOAL_STALL_BACKGROUND_MS beside work left running), and not sooner after the last such line than
 * GOAL_RESUME_BACKOFF_MS allows. Undefined while the office does not know since when the pane is idle.
 */
export function goalResumeDueAt(input: GoalStallInput): number | undefined {
  if (!(input.idleSince > 0)) return undefined;
  const stalled = input.idleSince + (input.background ? GOAL_STALL_BACKGROUND_MS : GOAL_STALL_MS);
  const sent = input.resumed;
  if (!sent || sent.count < 1 || input.now - sent.lastAt >= GOAL_RESUME_FORGET_MS) return stalled;
  const wait = GOAL_RESUME_BACKOFF_MS[Math.min(sent.count, GOAL_RESUME_BACKOFF_MS.length) - 1]!;
  return Math.max(stalled, sent.lastAt + wait);
}

/** The room named `rules` of this owner, when it is live and has something in it; undefined otherwise. */
export function rulesRoom(rooms: readonly ChatRoom[], owner: string | undefined): ChatRoom | undefined {
  return rooms.find(
    (room) =>
      room.kind !== 'dm' &&
      !room.archivedAt &&
      room.owner === owner &&
      room.name.trim().toLowerCase() === RULES_ROOM_NAME &&
      ruleMessages(room) > 0
  );
}

function ruleMessages(room: ChatRoom): number {
  return room.messages.filter((message) => !message.deleted && message.from.kind !== 'system').length;
}

/** Why the agent's context is new, as the reminder says it. */
export type ContextResetCause = 'compaction' | 'new-conversation' | 'session-start';

/** The one line typed into the pane: reread the rules room with the agents' own command, then carry on. */
export function rulesReminderLine(cause: ContextResetCause, room: ChatRoom): string {
  const count = ruleMessages(room);
  const limit = count > CHAT_READ_DEFAULT_LIMIT ? ` --limit ${Math.min(count, CHAT_READ_MAX_LIMIT)}` : '';
  const what = cause === 'compaction' ? 'your context was compacted' : 'you are starting from a new context';
  return `Reverie: ${what}. Reread the rules channel first with reverie agent chat read --room ${RULES_ROOM_NAME}${limit}, then carry on.`;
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

/** A usage limit seen on a plan holds goals off for the length of its shortest window. */
export const GOAL_LIMIT_HOLD_MS = 5 * 60 * 60_000;

/** What a screen says of money for the goal loop: extra (paid) usage, a usage limit, or nothing. */
export function goalMoneyScreen(
  screen: string | null,
  glyph: string,
  now: number
): 'extra-usage' | 'limit' | undefined {
  const reading = readPlanScreen(screen, now, glyph);
  if (reading?.kind === 'limit') return 'limit';
  return reading?.extraUsage ? 'extra-usage' : undefined;
}

/**
 * Why no goal may be set or replaced for this employee now, or undefined when one may. A goal starts a loop of turns
 * that nothing but its condition ends, so it is set only where those turns cannot cost money: a subscription plan, not
 * billed per use, on which no extra usage was seen within the plan fallback's own week, and whose screen shows neither
 * a usage limit nor extra usage now, nor showed a limit within GOAL_LIMIT_HOLD_MS. What the office cannot know counts
 * as a refusal. `onExtraUsage` (company setting `assignmentGoalsOnExtraUsage`): the owner lets goals run on extra
 * usage, and only the rules that do not concern it are kept.
 */
export function goalBillingRefusal(
  billing: GoalBilling,
  screen: string | null,
  glyph: string,
  now: number,
  onExtraUsage = false
): string | undefined {
  if (!billing.subscription) return 'it runs on an API key or an endpoint of its own, which bills per use';
  if (!billing.readable) return 'the office cannot read how its plan bills';
  if (billing.payPerUse) return 'its plan bills per use';
  if (onExtraUsage) return undefined;
  if (billing.extraUsageAt === null) return 'the office cannot tell whether extra (paid) usage was seen on its plan';
  if (billing.extraUsageAt !== undefined && now - billing.extraUsageAt < PLAN_FALLBACK_POLICY.extraUsageMs)
    return 'extra (paid) usage was seen on its plan this week';
  if (billing.limitAt !== undefined && now - billing.limitAt < GOAL_LIMIT_HOLD_MS)
    return 'its plan reached a usage limit in the last five hours';
  const seen = goalMoneyScreen(screen, glyph, now);
  if (seen === 'limit') return 'its plan is at a usage limit';
  if (seen === 'extra-usage') return 'its screen shows extra (paid) usage';
  return undefined;
}
