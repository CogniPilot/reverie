/**
 * @fileoverview Pure rules for an employee whose own plan cannot be used (the plan fallback).
 *
 * The owner's standing grant (company setting `supervisorPlanFallback`, absent means on) lets the office move such an
 * employee to another plan through the ordinary plan move, and back once their own plan can be used again. Signing a
 * plan in stays the owner's: nothing here signs in, types at a sign-in screen or automates a provider login.
 *
 * What makes a plan unusable for an employee (`PlanUnusable`):
 * - `signed-out`: the plan is signed in nowhere. For a Claude plan that is the sign-in reconciler's own verdict
 *   (every holder was read on two passes in a row and none holds a sign-in that works); for another plan, the
 *   office's provider read says it is signed out on reads `signedOutPersistMs` apart.
 * - `refused`: the plan is signed in but the provider refuses to serve it: the newest turn on the employee's own
 *   screen failed at once, and the provider's own error row of it is a refusal (`readPlanScreen`: a disabled or
 *   suspended account, a subscription that is not active, a demand for credit, a 403 refusal of the account), on
 *   every look for `refusalPersistMs` and on at least `refusalTurns` separate turns. What an agent writes in an
 *   answer is never read for this: only the provider's error rows of a turn that did nothing else count. A refused
 *   copy of the sign-in is not this: the sign-in reconciler replaces it, and with no working copy left anywhere the
 *   plan is `signed-out`.
 *
 * A usage limit is never "unusable": it resets by itself, and a screen that shows one is read as `limit` whatever
 * else it shows. A per-model limit is the model fallback's; a plan at its account-wide limit is plan-limit-policy.ts's.
 *
 * The target of a move is chosen by one fixed rule (`chooseFallbackTarget`), and every move goes through
 * `PlanMoveRequests.requestPlanMove`, which checks it again.
 */
import { createHash } from 'node:crypto';
import { detectUsageLimitPause } from './usage-limit-patterns.js';
import { limitPromptSurface, readModelLimit } from './employee-model-policy.js';
import { paneQuiet, type SupervisorTurn } from './employee-supervisor-policy.js';
import { accountRefusal, failedAtOnce, paneTurns, type PaneTurn } from './pane-turn-outcome.js';

const MINUTE = 60_000;
const HOUR = 60 * MINUTE;

export interface PlanFallbackPolicy {
  /** How often the driver looks. */
  readonly lookMs: number;
  /** A refusal must be on the employee's screen at every look for this long. */
  readonly refusalPersistMs: number;
  /** ... and on at least this many separate turns that failed at once on it. */
  readonly refusalTurns: number;
  /** A plan that is not a Claude plan must read signed out for this long. */
  readonly signedOutPersistMs: number;
  /** Work an agent left running after its turn is waited for this long before a move stops it. */
  readonly backgroundMs: number;
  /** Least time between two automatic moves of one employee. */
  readonly employeeSpacingMs: number;
  /** A plan an automatic move of this employee failed to reach is not chosen for them again for this long. */
  readonly failedTargetMs: number;
  /** How often a notice about one plan is said again while it lasts. */
  readonly noticeRepeatMs: number;
  /** A plan on which extra (paid) usage was seen is not chosen as a target for this long. */
  readonly extraUsageMs: number;
  /** A plan has room when both of its windows are below these percentages. */
  readonly roomFiveHour: number;
  readonly roomWeekly: number;
}

export const PLAN_FALLBACK_POLICY: PlanFallbackPolicy = {
  lookMs: MINUTE,
  refusalPersistMs: 10 * MINUTE,
  refusalTurns: 2,
  signedOutPersistMs: 5 * MINUTE,
  backgroundMs: 30 * MINUTE,
  employeeSpacingMs: HOUR,
  failedTargetMs: 6 * HOUR,
  noticeRepeatMs: 24 * HOUR,
  extraUsageMs: 7 * 24 * HOUR,
  roomFiveHour: 80,
  roomWeekly: 90,
};

/** Why an employee's plan cannot be used. */
export type PlanUnusable =
  | { readonly kind: 'signed-out' }
  | { readonly kind: 'refused'; readonly reason: string; readonly since: number };

/** What the bottom of one agent screen says about its plan. */
export type PlanScreenReading =
  | { readonly kind: 'limit' }
  | {
      readonly kind: 'refused';
      readonly reason: string;
      readonly extraUsage: boolean;
      /** How many of the newest turns on screen, in a row, failed at once on a refusal. */
      readonly turns: number;
      /** Tells the turns on screen apart from those of an earlier look. */
      readonly turnKey: string;
    }
  | { readonly kind: 'clear'; readonly extraUsage: boolean };

/** Only the last rows count: a refusal further up is history the agent may have worked past. */
const SCREEN_ROWS = 15;

/** Words of a limit that resets by itself, in any provider's phrasing. Read before any refusal. */
const LIMIT_WORDS =
  /\b(?:usage limit|rate limit(?:ed)?|limit reached|hit your (?:\w+ )?limit|out of extra usage|try again (?:in|at)|resets? (?:at|in|on)?\s*\d|rate_limit_error|overloaded(?:_error)?|API Error:?\s*(?:429|529))\b/i;

const EXTRA_USAGE = /\bextra usage\b/i;

/** The rows `readPlanScreen` reads, for telling whether a screen changed since an earlier look. */
export function bottomRows(screen: string): string {
  return screen
    .split('\n')
    .map((row) => row.trimEnd())
    .filter((row) => row.trim() !== '')
    .slice(-SCREEN_ROWS)
    .join('\n');
}

/** The provider's refusal on a turn that failed at once, or undefined. */
function turnRefusal(turn: PaneTurn | undefined): string | undefined {
  if (!failedAtOnce(turn) || !turn!.errors.includes('account-refused')) return undefined;
  return accountRefusal(turn!.errorRows.join('\n'));
}

/**
 * What the bottom of one agent screen says about its plan. A limit wins over everything: a plan at its limit works
 * and resets by itself. A refusal counts only as the provider's own error row of the newest turn, a turn that failed
 * at once (`failedAtOnce`): an agent's answer that quotes a 403 or says an account is disabled is clear. `glyph` is
 * the CLI's composer glyph; a CLI whose turns `paneTurns` cannot read never reads refused. `null` for a screen that
 * could not be read.
 */
export function readPlanScreen(
  screen: string | null | undefined,
  now: number,
  glyph: string
): PlanScreenReading | null {
  if (typeof screen !== 'string') return null;
  const text = bottomRows(screen);
  const extraUsage = EXTRA_USAGE.test(text);
  if (
    LIMIT_WORDS.test(text) ||
    detectUsageLimitPause(text, now) !== null ||
    limitPromptSurface(screen) !== null ||
    readModelLimit(screen, now) !== null
  )
    return { kind: 'limit' };
  const turns = paneTurns(screen, glyph);
  const reason = turnRefusal(turns.at(-1));
  if (reason === undefined) return { kind: 'clear', extraUsage };
  let refusedTurns = 0;
  while (refusedTurns < turns.length && turnRefusal(turns[turns.length - 1 - refusedTurns]) !== undefined)
    refusedTurns++;
  const turnKey = createHash('sha256').update(JSON.stringify(turns)).digest('hex').slice(0, 32);
  return { kind: 'refused', reason, extraUsage, turns: refusedTurns, turnKey };
}

/** A refusal one employee's screen has shown on every look since `since`. */
export interface RefusalRun {
  readonly accountId: string;
  readonly reason: string;
  readonly since: number;
  readonly lastAt: number;
  /** Separate turns seen failing on the refusal during the run. */
  readonly turns: number;
  readonly turnKey: string;
}

/**
 * The next run of refusals for one employee after one look. A look that shows the plan working (clear or at a
 * limit) ends it; an unreadable look keeps it as it was; a look at another plan starts again. A look whose turns
 * differ from the last look's adds one separate turn; one that shows more refused turns in a row counts those.
 */
export function nextRefusalRun(
  run: RefusalRun | undefined,
  reading: PlanScreenReading | null,
  accountId: string,
  now: number
): RefusalRun | undefined {
  if (reading === null) return run && run.accountId === accountId ? run : undefined;
  if (reading.kind !== 'refused') return undefined;
  const fresh = { reason: reading.reason, lastAt: now, turnKey: reading.turnKey };
  if (!run || run.accountId !== accountId) return { accountId, since: now, turns: reading.turns, ...fresh };
  const turns = Math.max(run.turns + (run.turnKey === reading.turnKey ? 0 : 1), reading.turns);
  return { ...run, ...fresh, turns };
}

/** The refusal run has lasted long enough, over enough separate turns, to call the plan unusable. */
export function refusalHolds(run: RefusalRun | undefined, policy: PlanFallbackPolicy = PLAN_FALLBACK_POLICY): boolean {
  return !!run && run.turns >= policy.refusalTurns && run.lastAt - run.since >= policy.refusalPersistMs;
}

/** One plan as the target rule reads it. */
export interface FallbackPlan {
  readonly id: string;
  readonly label: string;
  readonly provider: string;
  /** The office's provider read says it is signed in. */
  readonly signedIn: boolean;
  /** The plan is unusable itself (signed in nowhere, or refused): never a target. */
  readonly unusable: boolean;
  /** Percent used of the five-hour and weekly windows, from a reading that is not stale; null when none says. */
  readonly fiveHour: number | null;
  readonly weekly: number | null;
  /** When each window resets (epoch ms), from the same reading; null or absent when it does not say. */
  readonly fiveHourResetAt?: number | null;
  readonly weeklyResetAt?: number | null;
  /** Weekly points used per hour lately (the Plans page's burn rate, `planPace`); null or absent without one. */
  readonly weeklyPerHour?: number | null;
  /** Billed per use rather than a subscription. No plan the office lists is, today; the rule refuses one anyway. */
  readonly payPerUse: boolean;
  /** When a screen on this plan last showed extra (paid) usage. */
  readonly extraUsageAt?: number;
  /** The office can start an agent on this plan's provider. */
  readonly harness: boolean;
  /** Employees on it now, and those an automatic move is taking there. */
  readonly occupants: number;
}

export interface FallbackTargetInput {
  readonly currentAccountId: string;
  readonly currentProvider: string;
  readonly plans: readonly FallbackPlan[];
  /** Plans an automatic move of this employee failed to reach, with when. */
  readonly failed?: ReadonlyMap<string, number>;
  readonly now: number;
  readonly policy?: PlanFallbackPolicy;
  /**
   * The employee cannot work where they are (their plan cannot be used, or it reached its limit): when no plan with
   * a usage reading qualifies, a plan the office has no recent reading of is chosen as the last resort.
   */
  readonly lastResort?: boolean;
  /** A further reason of the caller's to pass a plan over (it is at its limit by a screen, say), or undefined. */
  readonly refuse?: (plan: FallbackPlan) => string | undefined;
}

export interface FallbackTargetChoice {
  readonly target?: FallbackPlan;
  /** `same-provider`: the conversation continues. `other-provider`: a new conversation with the handoff. */
  readonly tier?: 'same-provider' | 'other-provider';
  /** The target is a plan the office has no recent usage reading of, chosen because no plan with one qualifies. */
  readonly lastResort?: true;
  /** Why every other plan was not chosen, in words for the owner. */
  readonly passed: readonly { readonly id: string; readonly label: string; readonly why: string }[];
}

/** The words of a plan passed over because a move of this employee there failed within `failedTargetMs`. */
export const MOVE_FAILED_RECENTLY = 'a move there failed recently';

/**
 * What `PlanFallback.requestPlanMove` answers while another move requested there has not closed. The office makes
 * one such move at a time, and each ends by itself, so a caller waits behind it (supervisor-escalation.ts).
 */
export const MOVE_IN_FLIGHT = 'Another plan move the office requested is still in flight';

/** The words of a plan passed over only because the office has no recent usage reading of it. */
export const NO_USAGE_READING =
  'the office has no recent usage reading of it, so it is chosen only when no plan with one qualifies';

/** Why one plan cannot be a target, or undefined when it can. */
export function targetRefusal(
  plan: FallbackPlan,
  failedAt: number | undefined,
  now: number,
  policy: PlanFallbackPolicy = PLAN_FALLBACK_POLICY,
  /** A plan with no usage reading may be chosen (`FallbackTargetInput.lastResort`); every other rule holds. */
  unread: 'refuse' | 'allow' = 'refuse'
): string | undefined {
  if (plan.payPerUse) return 'it is billed per use';
  if (!plan.harness) return 'the office cannot start an agent on it';
  if (plan.unusable) return 'it cannot be used itself';
  if (!plan.signedIn) return 'it is not signed in';
  if (plan.extraUsageAt !== undefined && now - plan.extraUsageAt < policy.extraUsageMs)
    return 'extra (paid) usage was seen on it';
  if (plan.fiveHour === null || plan.weekly === null) {
    if (unread === 'refuse') return NO_USAGE_READING;
  } else if (plan.fiveHour >= policy.roomFiveHour || plan.weekly >= policy.roomWeekly)
    return `it is near its limit (five-hour ${Math.round(plan.fiveHour)} %, week ${Math.round(plan.weekly)} %)`;
  if (failedAt !== undefined && now - failedAt < policy.failedTargetMs) return MOVE_FAILED_RECENTLY;
  return undefined;
}

/** Fewer employees first, then the plan with more room, then a fixed order. */
function spread(a: FallbackPlan, b: FallbackPlan): number {
  if (a.occupants !== b.occupants) return a.occupants - b.occupants;
  const used = (plan: FallbackPlan) => Math.max(plan.fiveHour ?? 100, plan.weekly ?? 100);
  if (used(a) !== used(b)) return used(a) - used(b);
  return a.id < b.id ? -1 : a.id > b.id ? 1 : 0;
}

/**
 * The fixed rule: a plan of the same provider first, then any other provider the office can start an agent on;
 * signed in, with room, never billed per use or seen spending extra usage; among those, the one with the fewest
 * employees. With `lastResort`, when none qualifies, the same rule once more admitting a plan the office has no
 * recent usage reading of. No target when none qualifies.
 */
export function chooseFallbackTarget(input: FallbackTargetInput): FallbackTargetChoice {
  const strict = pickTarget(input, 'refuse');
  if (strict.target || !input.lastResort) return strict;
  const loose = pickTarget(input, 'allow');
  return loose.target ? { ...loose, lastResort: true, passed: strict.passed } : strict;
}

function pickTarget(input: FallbackTargetInput, unread: 'refuse' | 'allow'): FallbackTargetChoice {
  const passed: { id: string; label: string; why: string }[] = [];
  const open: FallbackPlan[] = [];
  for (const plan of input.plans) {
    if (plan.id === input.currentAccountId) continue;
    const why =
      targetRefusal(plan, input.failed?.get(plan.id), input.now, input.policy, unread) ?? input.refuse?.(plan);
    if (why) passed.push({ id: plan.id, label: plan.label, why });
    else open.push(plan);
  }
  const same = open.filter((plan) => plan.provider === input.currentProvider).sort(spread);
  if (same[0]) return { target: same[0], tier: 'same-provider', passed };
  const other = open.sort(spread);
  if (other[0]) return { target: other[0], tier: 'other-provider', passed };
  return { passed };
}

/** What the office's terminal shows of the agent's turn, as the move gate reads it. */
export interface FallbackTurnReading {
  readonly turn: SupervisorTurn;
  readonly idleSince?: number;
  readonly background?: boolean;
  /** The agent is parked on the provider's sign-in screen, known by more than its words. */
  readonly parkedAtSignIn?: boolean;
}

export type FallbackTurnGate =
  | { readonly ok: true; readonly proof: 'agent-between-turns' | 'agent-parked-at-sign-in' }
  | { readonly ok: false; readonly waitingFor: string };

/**
 * A move stops the employee's laptop, so it is requested only between turns: the pane idle and silent for two
 * minutes (the supervisor's own `paneQuiet`), or the agent parked on the sign-in screen. Work it left running in the
 * background is given `backgroundMs` from when it was first seen. A pane the office cannot read is waited for.
 */
export function fallbackTurnGate(
  reading: FallbackTurnReading,
  backgroundSince: number | undefined,
  now: number,
  policy: PlanFallbackPolicy = PLAN_FALLBACK_POLICY
): FallbackTurnGate {
  if (reading.parkedAtSignIn) return { ok: true, proof: 'agent-parked-at-sign-in' };
  if (reading.turn === 'working') return { ok: false, waitingFor: 'the agent is in a turn' };
  if (!paneQuiet(reading, now))
    return { ok: false, waitingFor: 'the agent has not been idle and silent for two minutes' };
  if (!reading.background) return { ok: true, proof: 'agent-between-turns' };
  if (backgroundSince !== undefined && now - backgroundSince >= policy.backgroundMs)
    return { ok: true, proof: 'agent-between-turns' };
  return {
    ok: false,
    waitingFor: 'the agent left work running in the background, which is given up to thirty minutes',
  };
}

/** The plan reason in words. */
export function unusableWords(unusable: PlanUnusable): string {
  return unusable.kind === 'signed-out'
    ? 'it is signed in nowhere: neither the office nor any laptop holds a sign-in of it that works'
    : `the provider refuses it: ${unusable.reason}`;
}

const quoted = (label: string) => `“${label}”`;
const names = (rows: readonly string[]) =>
  rows.length <= 1 ? (rows[0] ?? '') : `${rows.slice(0, -1).join(', ')} and ${rows.at(-1)}`;

/** One affected employee in a plan notice. */
export interface NoticeEmployee {
  readonly name: string;
  /** Where the office moved or is moving them; absent when they wait. */
  readonly movedTo?: string;
  /** The move there has not finished yet. */
  readonly moving?: boolean;
  readonly otherProvider?: boolean;
}

/**
 * The owner's sentence about one unusable plan: which plan needs his sign-in, why, who is affected and what the
 * office did for each. Said once, and again at most once a day while it lasts. `grantOff`: the owner's standing
 * grant is off, so nobody is moved.
 */
export function describePlanUnusable(
  label: string,
  unusable: PlanUnusable,
  affected: readonly NoticeEmployee[],
  grantOff = false
): string {
  const moved = affected.filter((row) => row.movedTo);
  const waiting = affected.filter((row) => !row.movedTo).map((row) => row.name);
  const why = grantOff
    ? 'the company setting supervisorPlanFallback is off, so the office moves nobody'
    : 'no other plan qualifies right now';
  const parts = [
    `The plan ${quoted(label)} cannot be used: ${unusableWords(unusable)}.`,
    `Affected: ${names(affected.map((row) => row.name))}.`,
    ...moved.map(
      (row) =>
        `The office ${row.moving ? 'is moving' : 'moved'} ${row.name} to ${quoted(row.movedTo!)}` +
        (row.otherProvider ? ', another provider, where they start a new conversation with a handoff.' : '.')
    ),
    ...(waiting.length ? [`${names(waiting)} ${waiting.length === 1 ? 'waits' : 'wait'}: ${why}.`] : []),
    `Only the account holder can sign ${quoted(label)} in again (Plans).`,
    moved.length
      ? 'Once it can be used, the office moves them back by itself, unless you have moved them yourself.'
      : 'Once it can be used, the office starts them again by itself.',
  ];
  return parts.join(' ');
}

/** The sentence an employee's report carries while they wait for a target. */
export function describeWaiting(label: string, unusable: PlanUnusable, choice: FallbackTargetChoice): string {
  const why = choice.passed.length
    ? ` ${choice.passed.map((row) => `${quoted(row.label)}: ${row.why}`).join('; ')}.`
    : ' There is no other plan.';
  return (
    `Their plan ${quoted(label)} cannot be used (${unusableWords(unusable)}), and no other plan qualifies for a move.` +
    why +
    ` The owner's sign-in of ${quoted(label)} (Plans) ends this; the office keeps looking meanwhile.`
  );
}

function unusableHandoffHead(input: { fromLabel: string; toLabel: string; back: boolean; reason: string }): string {
  return input.back
    ? `The plan ${quoted(input.fromLabel)} you were moved to while your own plan could not be used is no longer needed: ` +
        `the office moved you back to your own plan ${quoted(input.toLabel)}.`
    : `The office moved you from the plan ${quoted(input.fromLabel)} to ${quoted(input.toLabel)} because ` +
        `${quoted(input.fromLabel)} could not be used (${input.reason}).`;
}

function limitHandoffHead(input: { fromLabel: string; toLabel: string; back: boolean; reason: string }): string {
  return input.back
    ? `Your own plan ${quoted(input.toLabel)} has room again: the office moved you back to it from ${quoted(input.fromLabel)}.`
    : `The office moved you from the plan ${quoted(input.fromLabel)} to ${quoted(input.toLabel)}: ${input.reason}.`;
}

/** The handoff typed into the new session. One line of plain text. */
export function fallbackHandoff(input: {
  readonly fromLabel: string;
  readonly toLabel: string;
  readonly back: boolean;
  readonly otherProvider: boolean;
  readonly reason: string;
  /** Why the move away was made: the plan could not be used (the default), or it was at or on course to its limit. */
  readonly cause?: 'unusable' | 'limit';
}): string {
  const head = input.cause === 'limit' ? limitHandoffHead(input) : unusableHandoffHead(input);
  const tail = input.otherProvider
    ? ' This is a new conversation on another provider: nothing of your previous conversation is here. Your home ' +
      'directory and files are unchanged. Read your own notes and memory, look at the office room and your assigned ' +
      'work, then carry on where you left off.'
    : ' Your conversation continues here. Carry on where you left off; a request that failed before the move may need ' +
      'to be made again.';
  return (head + tail).replace(/[\r\n]+/g, ' ');
}
