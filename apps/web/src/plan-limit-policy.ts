/**
 * @fileoverview Pure rules for a plan that reached its usage limit (the plan limit move of plan-fallback.ts).
 *
 * A plan is at its limit (`PlanExhaustion`) when one of its two windows is used up and the reset is further away
 * than `nearResetMs`:
 * - by its usage reading: the five-hour or the weekly window reads 100 % on a reading that is not stale (Claude's
 *   usage read or status line, Codex's rate-limit read; see `fallbackPlanReading`);
 * - by an employee's own screen: the agent stopped on an account-wide limit notice (`readAccountLimit`), with a reset
 *   time that parses, while the agent is not in a turn. A notice that names a model ("You've hit your Fable limit",
 *   "Opus weekly limit reached") is a per-model limit, which the model fallback handles (`modelLimitFallback`), and
 *   is not read here. A screen limit counts only while the plan's own fresh reading does not show room in both
 *   windows: then it is not the plan's.
 *
 * A limit whose reset is near is waited for: the agent carries on after it, and a move would cost more. A plan at its
 * limit with the reset further away leaves its employees with nothing to do for hours or days, so the office moves
 * them, between turns, to a plan with room (plan-fallback.ts). Nothing here types a key: Claude's limit menu offers
 * usage credits, and the move needs no answer to it.
 */
import { detectUsageLimitPause } from './usage-limit-patterns.js';
import { MODEL_FAMILIES, readModelLimit } from './employee-model-policy.js';
import { bottomRows, type FallbackPlan, type PlanFallbackPolicy } from './plan-fallback-policy.js';

const MINUTE = 60_000;

export interface PlanLimitPolicy {
  /** A limit that resets sooner than this is waited for. */
  readonly nearResetMs: number;
  /** An account-wide limit seen on an employee's screen counts for its plan this long after the last look that saw it. */
  readonly screenLimitMs: number;
  /** An employee left on a plan at its limit this long, with no move under way, is escalated to an agent. */
  readonly stuckMs: number;
  /** Requests for a limit move that the move service refused, in a row, before the employee is escalated. */
  readonly refusedRequests: number;
}

export const PLAN_LIMIT_POLICY: PlanLimitPolicy = {
  nearResetMs: 30 * MINUTE,
  screenLimitMs: 10 * MINUTE,
  stuckMs: 2 * 60 * MINUTE,
  refusedRequests: 3,
};

/** Which window a limit is of. `unnamed`: a screen that said a limit was hit without naming the window. */
export type LimitWindow = 'weekly' | 'five-hour' | 'unnamed';

/** A plan at its usage limit, with the reset further away than `nearResetMs`. */
export interface PlanExhaustion {
  readonly window: LimitWindow;
  /** When the limit resets, epoch ms, or null when nothing says. */
  readonly resetAt: number | null;
  /** What showed it: the plan's usage reading or an employee's screen. */
  readonly source: 'reading' | 'screen';
}

/** The reset is further away than the bound, or not known at all. */
function farReset(resetAt: number | null | undefined, now: number, policy: PlanLimitPolicy): boolean {
  return resetAt === null || resetAt === undefined || resetAt - now > policy.nearResetMs;
}

/**
 * The plan's own usage reading says one of its windows is used up, with the reset further away than `nearResetMs`.
 * When both are, the one that resets later. Undefined otherwise, and for a plan with no reading.
 */
export function readingExhaustion(
  plan: Pick<FallbackPlan, 'fiveHour' | 'weekly' | 'fiveHourResetAt' | 'weeklyResetAt'>,
  now: number,
  policy: PlanLimitPolicy = PLAN_LIMIT_POLICY
): PlanExhaustion | undefined {
  const weekly =
    plan.weekly !== null && plan.weekly >= 100 && farReset(plan.weeklyResetAt, now, policy)
      ? { window: 'weekly' as const, resetAt: plan.weeklyResetAt ?? null, source: 'reading' as const }
      : undefined;
  const fiveHour =
    plan.fiveHour !== null && plan.fiveHour >= 100 && farReset(plan.fiveHourResetAt, now, policy)
      ? { window: 'five-hour' as const, resetAt: plan.fiveHourResetAt ?? null, source: 'reading' as const }
      : undefined;
  if (weekly && fiveHour) return (fiveHour.resetAt ?? Infinity) > (weekly.resetAt ?? Infinity) ? fiveHour : weekly;
  return weekly ?? fiveHour;
}

/** An account-wide limit an agent's screen shows: the window it names, and its stated reset. */
export interface ScreenLimit {
  readonly window: LimitWindow;
  readonly resetAt: number;
}

const MODEL_WORD = new RegExp(`\\b(?:${MODEL_FAMILIES.join('|')})\\b`, 'i');
const WEEKLY_WORD = /\bweek(?:ly)?\b/i;
const FIVE_HOUR_WORD = /\b(?:5|five)[- ]hour\b|\bsession limit\b/i;

/**
 * The account-wide usage limit at the bottom of an agent's screen (the rows `readPlanScreen` reads), or null. Only a
 * notice with a reset time that parses and is still ahead counts: "You've hit your weekly limit · resets Dec 2, 9am
 * (UTC)", "5-hour limit reached ∙ resets 8pm", "Limit reached · resets 1pm". A notice that names a model is a
 * per-model limit and reads null, as does a rate limit or an overloaded provider, which pass in minutes.
 */
export function readAccountLimit(screen: string | null | undefined, now: number): ScreenLimit | null {
  if (typeof screen !== 'string') return null;
  const rows = bottomRows(screen).split('\n');
  const found = detectUsageLimitPause(rows.join('\n'), now);
  if (!found || found.resetAt <= now || readModelLimit(screen, now) !== null) return null;
  const head = found.matched.slice(0, 24);
  const row = [...rows].reverse().find((text) => text.includes(head)) ?? found.matched;
  const before = row.slice(0, Math.max(0, row.indexOf(head)) + head.length);
  if (MODEL_WORD.test(before)) return null;
  const window = WEEKLY_WORD.test(row) ? 'weekly' : FIVE_HOUR_WORD.test(row) ? 'five-hour' : 'unnamed';
  return { window, resetAt: found.resetAt };
}

/**
 * A plan at its limit by an employee's screen: the notice's reset is further away than `nearResetMs`, and the plan's
 * own fresh reading does not show room in both windows (`roomFiveHour`, `roomWeekly`). Undefined otherwise.
 */
export function screenExhaustion(
  limit: ScreenLimit,
  plan: Pick<FallbackPlan, 'fiveHour' | 'weekly'> | undefined,
  now: number,
  fallback: Pick<PlanFallbackPolicy, 'roomFiveHour' | 'roomWeekly'>,
  policy: PlanLimitPolicy = PLAN_LIMIT_POLICY
): PlanExhaustion | undefined {
  if (!farReset(limit.resetAt, now, policy)) return undefined;
  const room =
    plan !== undefined &&
    plan.fiveHour !== null &&
    plan.weekly !== null &&
    plan.fiveHour < fallback.roomFiveHour &&
    plan.weekly < fallback.roomWeekly;
  return room ? undefined : { window: limit.window, resetAt: limit.resetAt, source: 'screen' };
}

/** A time in words: `2026-12-02 09:00 UTC`. */
export function limitTime(at: number): string {
  return new Date(at).toISOString().slice(0, 16).replace('T', ' ') + ' UTC';
}

/** What the limit is, in words: `reached its weekly limit, which resets 2026-12-02 09:00 UTC`. */
export function limitWords(exhaustion: PlanExhaustion): string {
  const which = exhaustion.window === 'unnamed' ? 'its usage limit' : `its ${exhaustion.window} limit`;
  const reset = exhaustion.resetAt === null ? '' : `, which resets ${limitTime(exhaustion.resetAt)}`;
  return `reached ${which}${reset}`;
}

const quoted = (label: string) => `“${label}”`;
const names = (rows: readonly string[]) =>
  rows.length <= 1 ? (rows[0] ?? '') : `${rows.slice(0, -1).join(', ')} and ${rows.at(-1)}`;

/** What the office does about the employees of one plan at its limit, for the owner's one line. */
export type LimitNoticeOutcome =
  | { readonly kind: 'moving' }
  | { readonly kind: 'grant-off' }
  /** No plan the office may move them to, and none an agent could: only the owner can add room. */
  | { readonly kind: 'owner'; readonly soonest?: { readonly label: string; readonly resetAt: number } }
  /** No plan the fixed rule may move them to now, but an agent may find one. */
  | { readonly kind: 'escalating' };

/**
 * The one line in the office room about one plan at its limit: which plan, which limit and when it resets, who is on
 * it, and what the office does. Said once per limit, and again at most once a day while it lasts.
 */
export function describePlanLimit(
  label: string,
  exhaustion: PlanExhaustion,
  affected: readonly string[],
  outcome: LimitNoticeOutcome
): string {
  const who = names(affected);
  const head = `The plan ${quoted(label)} ${limitWords(exhaustion)}. On it: ${who}.`;
  switch (outcome.kind) {
    case 'moving':
      return (
        `${head} The office moves ${affected.length === 1 ? 'them' : 'them one at a time'} to plans with room, ` +
        'between turns, and back once it has room again.'
      );
    case 'grant-off':
      return (
        `${head} The company setting supervisorPlanLimitMove (or supervisorPlanFallback, supervisorEnabled or ` +
        'supervisorAutoRepair) is off, so the office moves nobody; they carry on after the reset.'
      );
    case 'escalating':
      return (
        `${head} No plan qualifies for the office's own move right now; it keeps looking and asks an agent to look ` +
        'into it.'
      );
    case 'owner': {
      const soonest = outcome.soonest
        ? ` The soonest reset is ${quoted(outcome.soonest.label)} at ${limitTime(outcome.soonest.resetAt)}.`
        : '';
      return (
        `${head} No other plan the office has is signed in with room.${soonest} They wait and carry on by ` +
        'themselves after a reset. Only you can sign in another plan or add one (Plans) to have them work sooner.'
      );
    }
  }
}

/** The reason a limit move carries, for the audit, the handoff and the office room. */
export function limitReason(label: string, exhaustion: PlanExhaustion): string {
  return `${quoted(label)} ${limitWords(exhaustion)}`;
}
