/** Rebalance configuration and human-readable notices for the native forecast. */
const MINUTE = 60_000;
const HOUR = 60 * MINUTE;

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

/** One employee's even share of the plan's rate, in points per hour of each window. */
export interface RateShare {
  readonly weekly: number;
  readonly fiveHour: number;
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

/** The reason a move ahead of a limit carries, for the audit, the handoff and the office room. */
export function forecastReason(label: string, forecast: PlanForecast): string {
  const short = forecast.short!;
  return (
    `“${label}” is on course to reach its ${short.window} limit around ${when(short.runsOutAt)}, ` +
    `${hoursText(short.resetAt - short.runsOutAt)} before it resets, so the office spreads its employees`
  );
}
