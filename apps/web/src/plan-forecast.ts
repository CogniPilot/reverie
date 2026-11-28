/**
 * @fileoverview Pure forecast of a plan's usage windows, and the rules for spreading employees before a plan runs out
 * (the rebalance of plan-fallback.ts).
 *
 * Each window is projected at its current rate to its reset:
 * - weekly: the Plans page's burn rate (points per hour over the last six hours of samples in the same week, else the
 *   average since the week began; `planPace`), from a reading that is not stale;
 * - five-hour: the points used so far over the time the window has been open (it opens five hours before its stated
 *   reset), once it has been open `minFiveHourOpenMs`, so one early burst does not count as a rate.
 *
 * A window is short (`PlanForecast.short`) when at that rate it reaches 100 % more than `lostMs` before it resets:
 * everyone on the plan would then sit idle for that long. The office then moves just enough of the plan's employees,
 * at an even share each of its rate (`rebalanceNeed`), to plans of the same provider that keep room with them
 * (`fitRefusal`), one at a time and between turns. A share is in points of the plan it leaves; plans of one provider
 * and tier are alike, and a target must keep a margin (`roomWeekly`, `roomFiveHour`) with it, which covers a plan
 * somewhat smaller than the one it leaves. A plan with no rate yet is not forecast: nothing is moved on a guess.
 */
import type { FallbackPlan, PlanFallbackPolicy } from './plan-fallback-policy.js';

const MINUTE = 60_000;
const HOUR = 60 * MINUTE;
const FIVE_HOURS = 5 * HOUR;

export interface PlanForecastPolicy {
  /** A window that would run out this much before its reset or more is short. */
  readonly lostMs: number;
  /** The five-hour window has a rate once it has been open this long. */
  readonly minFiveHourOpenMs: number;
  /** After a move made ahead of a limit, the plan's rate (six hours of samples) is let settle this long. */
  readonly settleMs: number;
  /** A plan chosen for an employee by someone other than the office this recently is left alone ahead of a limit. */
  readonly chosenMs: number;
  /** How often the notice about one plan's forecast is said again while it lasts. */
  readonly noticeRepeatMs: number;
}

export const PLAN_FORECAST_POLICY: PlanForecastPolicy = {
  lostMs: 30 * MINUTE,
  minFiveHourOpenMs: 30 * MINUTE,
  settleMs: 6 * HOUR,
  chosenMs: 7 * 24 * HOUR,
  noticeRepeatMs: 24 * HOUR,
};

export type ForecastWindow = 'weekly' | 'five-hour';

/** One window projected to its reset at its current rate. */
export interface WindowForecast {
  /** Percent used now. */
  readonly used: number;
  readonly resetAt: number;
  /** Points per hour now. */
  readonly perHour: number;
  /** Percent used at the reset at this rate; over 100 when it runs out before. */
  readonly projected: number;
  /** When it reaches 100 % at this rate, if before its reset. */
  readonly runsOutAt: number | null;
}

export interface PlanForecast {
  readonly weekly?: WindowForecast;
  readonly fiveHour?: WindowForecast;
  /** The window that runs out first, more than `lostMs` before its reset. */
  readonly short?: { readonly window: ForecastWindow; readonly runsOutAt: number; readonly resetAt: number };
}

/** What the forecast reads of one plan. */
export type ForecastPlan = Pick<FallbackPlan, 'fiveHour' | 'weekly' | 'fiveHourResetAt' | 'weeklyResetAt'> & {
  readonly weeklyPerHour?: number | null;
};

const round1 = (n: number) => Math.round(n * 10) / 10;

function project(used: number, perHour: number, resetAt: number, now: number): WindowForecast {
  const hours = Math.max(0, (resetAt - now) / HOUR);
  const projected = used + perHour * hours;
  const runsOutAt = perHour > 0 && projected > 100 ? now + (Math.max(0, 100 - used) / perHour) * HOUR : null;
  return { used, resetAt, perHour: round1(perHour), projected: round1(projected), runsOutAt };
}

function weeklyForecast(plan: ForecastPlan, now: number): WindowForecast | undefined {
  const { weekly, weeklyResetAt: resetAt, weeklyPerHour: perHour } = plan;
  if (weekly === null || resetAt == null || resetAt <= now || perHour == null || perHour < 0) return undefined;
  return project(weekly, perHour, resetAt, now);
}

function fiveHourForecast(plan: ForecastPlan, now: number, policy: PlanForecastPolicy): WindowForecast | undefined {
  const { fiveHour, fiveHourResetAt: resetAt } = plan;
  if (fiveHour === null || resetAt == null || resetAt <= now || resetAt - now > FIVE_HOURS) return undefined;
  const open = now - (resetAt - FIVE_HOURS);
  if (open < policy.minFiveHourOpenMs) return undefined;
  return project(fiveHour, fiveHour / (open / HOUR), resetAt, now);
}

function shortOf(window: ForecastWindow, forecast: WindowForecast | undefined, policy: PlanForecastPolicy) {
  return forecast?.runsOutAt != null && forecast.resetAt - forecast.runsOutAt > policy.lostMs
    ? { window, runsOutAt: forecast.runsOutAt, resetAt: forecast.resetAt }
    : undefined;
}

/** Both windows of one plan projected to their resets, and the one that runs out first if any does. */
export function forecastPlan(
  plan: ForecastPlan,
  now: number,
  policy: PlanForecastPolicy = PLAN_FORECAST_POLICY
): PlanForecast {
  const weekly = weeklyForecast(plan, now),
    fiveHour = fiveHourForecast(plan, now, policy);
  const shorts = [shortOf('weekly', weekly, policy), shortOf('five-hour', fiveHour, policy)].filter(
    (row) => row !== undefined
  );
  const short = shorts.sort((a, b) => a.runsOutAt - b.runsOutAt)[0];
  return { ...(weekly ? { weekly } : {}), ...(fiveHour ? { fiveHour } : {}), ...(short ? { short } : {}) };
}

/** The forecast with the plan's rate scaled (`scale` of its employees left on it). */
function scaled(forecast: PlanForecast, scale: number, now: number, policy: PlanForecastPolicy): boolean {
  const again = (row: WindowForecast | undefined) =>
    row ? project(row.used, row.perHour * scale, row.resetAt, now) : undefined;
  return !!(
    shortOf('weekly', again(forecast.weekly), policy) ?? shortOf('five-hour', again(forecast.fiveHour), policy)
  );
}

/**
 * How many of the plan's `occupants` must leave, each taking an even share of its rate, so that no window runs out
 * more than `lostMs` before its reset. 0 when none is short.
 */
export function rebalanceNeed(
  forecast: PlanForecast,
  occupants: number,
  now: number,
  policy: PlanForecastPolicy = PLAN_FORECAST_POLICY
): number {
  if (!forecast.short || occupants <= 0) return 0;
  for (let leave = 1; leave < occupants; leave++)
    if (!scaled(forecast, (occupants - leave) / occupants, now, policy)) return leave;
  return occupants;
}

/** One employee's even share of the plan's rate, in points per hour of each window. */
export interface RateShare {
  readonly weekly: number;
  readonly fiveHour: number;
}

export function shareOf(forecast: PlanForecast, occupants: number): RateShare {
  const n = Math.max(1, occupants);
  return { weekly: (forecast.weekly?.perHour ?? 0) / n, fiveHour: (forecast.fiveHour?.perHour ?? 0) / n };
}

/**
 * Why this plan cannot take an employee with this share of a rate without coming near its limit before its resets,
 * or undefined when it can: at its own rate plus the share, the week stays under `roomWeekly` and the five-hour
 * window under `roomFiveHour` (a window not open yet starts empty and lasts five hours).
 */
export function fitRefusal(
  plan: ForecastPlan,
  share: RateShare,
  now: number,
  room: Pick<PlanFallbackPolicy, 'roomFiveHour' | 'roomWeekly'>,
  policy: PlanForecastPolicy = PLAN_FORECAST_POLICY
): string | undefined {
  if (plan.weekly === null || plan.fiveHour === null) return 'the office has no recent usage reading of it';
  if (plan.weeklyResetAt == null || plan.weeklyResetAt <= now) return 'its weekly reset is not known';
  const weekly = project(plan.weekly, (plan.weeklyPerHour ?? 0) + share.weekly, plan.weeklyResetAt, now);
  if (weekly.projected >= room.roomWeekly)
    return `with them it would reach about ${Math.round(weekly.projected)} % of its week before the reset`;
  const own = fiveHourForecast(plan, now, policy);
  const open = plan.fiveHourResetAt != null && plan.fiveHourResetAt > now;
  const fiveHour = open
    ? project(plan.fiveHour, (own?.perHour ?? 0) + share.fiveHour, plan.fiveHourResetAt!, now)
    : project(0, share.fiveHour, now + FIVE_HOURS, now);
  if (fiveHour.projected >= room.roomFiveHour)
    return `with them it would reach about ${Math.round(fiveHour.projected)} % of its five-hour window`;
  return undefined;
}

const when = (at: number) => new Date(at).toISOString().slice(0, 16).replace('T', ' ') + ' UTC';
const hoursText = (ms: number) => {
  const hours = Math.round(ms / HOUR);
  return hours >= 1 ? `about ${hours} hour${hours === 1 ? '' : 's'}` : `about ${Math.round(ms / MINUTE)} minutes`;
};

/** What the office does ahead of one plan's limit, for its one line. */
export type ForecastNoticeOutcome =
  | { readonly kind: 'moving'; readonly count: number }
  | { readonly kind: 'no-room' }
  | { readonly kind: 'grant-off' };

/**
 * The one line, in the office room and to the coordinating agents, about a plan on course to run out before its
 * reset: when, how long before the reset, how many are on it and how fast it is used, and what the office does.
 */
export function describeForecast(
  label: string,
  forecast: PlanForecast,
  occupants: number,
  outcome: ForecastNoticeOutcome
): string {
  const short = forecast.short!;
  const window = short.window === 'weekly' ? forecast.weekly! : forecast.fiveHour!;
  const head =
    `The plan “${label}” is on course to reach its ${short.window} limit around ${when(short.runsOutAt)}, ` +
    `${hoursText(short.resetAt - short.runsOutAt)} before it resets at ${when(short.resetAt)} ` +
    `(${occupants} on it, about ${window.perHour} points an hour, ${Math.round(window.used)} % used).`;
  switch (outcome.kind) {
    case 'moving':
      return (
        `${head} The office moves ${outcome.count === 1 ? 'one of them' : `${outcome.count} of them`}, one at a ` +
        'time between turns, to plans of the same provider with room, and back once it has room again.'
      );
    case 'no-room':
      return (
        `${head} No plan of the same provider has room for any of them now; the office looks again, and moves them ` +
        'once the limit is reached.'
      );
    case 'grant-off':
      return `${head} The company setting supervisorPlanRebalance is off, so the office moves nobody ahead of it.`;
  }
}

/** A plan on course to run out, and how many of its employees the office moves ahead of it. */
export interface PlanSpread {
  readonly forecast: PlanForecast;
  /** Employees to move off it in all, counting those moved within `settleMs` (its rate still counts them). */
  readonly need: number;
  /** Moved off it within `settleMs`, or on their way. */
  readonly moved: number;
  /** One employee's even share of its rate. */
  readonly share: RateShare;
}

/**
 * The spread for one plan with `on` employees on it now and `moved` moved off it within `settleMs`, or undefined
 * when it is not on course to run out. Its rate still counts those moved off, so they count as employees here.
 */
export function spreadOf(
  forecast: PlanForecast,
  on: number,
  moved: number,
  now: number,
  policy: PlanForecastPolicy = PLAN_FORECAST_POLICY
): PlanSpread | undefined {
  if (!forecast.short || on + moved <= 0) return undefined;
  const occupants = on + moved;
  return {
    forecast,
    need: rebalanceNeed(forecast, occupants, now, policy),
    moved,
    share: shareOf(forecast, occupants),
  };
}

/**
 * Who is moved first ahead of a limit, least disruption first: an employee who coordinates no room before one who
 * does, then the one idle longest, then by id.
 */
export function spreadOrder<T extends { readonly id: string; readonly coordinator?: boolean }>(
  rows: readonly T[],
  idleSince: (row: T) => number | undefined
): T[] {
  const idle = (row: T) => idleSince(row) ?? Number.MAX_SAFE_INTEGER;
  return [...rows].sort(
    (a, b) =>
      Number(!!a.coordinator) - Number(!!b.coordinator) || idle(a) - idle(b) || (a.id < b.id ? -1 : a.id > b.id ? 1 : 0)
  );
}

/** The reason a move ahead of a limit carries, for the audit, the handoff and the office room. */
export function forecastReason(label: string, forecast: PlanForecast): string {
  const short = forecast.short!;
  return (
    `“${label}” is on course to reach its ${short.window} limit around ${when(short.runsOutAt)}, ` +
    `${hoursText(short.resetAt - short.runsOutAt)} before it resets, so the office spreads its employees`
  );
}
