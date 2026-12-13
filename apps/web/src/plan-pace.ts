/** Shared Plans API types and utilities for the per-agent burn report. */

export const WEEK_MS = 7 * 24 * 3600 * 1000;
export const BURN_WINDOW_MS = 6 * 3600 * 1000;
/** Samples spanning less than this cannot give a burn rate: two readings minutes apart say nothing about an hourly pace. */
export const MIN_BURN_SPAN_MS = 60 * 60 * 1000;
/** Two resets this close are the same period (providers round the reset instant differently). */
const SAME_RESET_MS = 5 * 60 * 1000;

export type PlanRecommendation = 'push' | 'steady' | 'ease' | 'stop' | 'login' | 'unknown';

export interface UsageWindow {
  usedPercentage: number;
  /** Epoch ms (or ISO) when the window resets. */
  resetAt: number | string;
}

export interface UsageSample {
  at: number;
  weekly: number;
  /** The reset the provider reported with this reading (epoch ms), so a reading is never mixed into another period's rate. */
  resetAt?: number;
  /** Set when the reading was filed under the wrong account; it is kept, but no rate, pace or plot uses it. */
  misattributed?: boolean;
}

export interface PlanPace {
  fiveHour: number | null;
  /** Actual reported five-hour reset, normalized to epoch ms; no inferred usage history. */
  fiveHourReset?: number | null;
  weekly: number | null;
  weekStart: number | null;
  weekReset: number | null;
  budgetStop: number | null;
  elapsed: number | null;
  pace: number | null;
  burnPerHour: number | null;
  /** Where the rate used for `projected` comes from: the recent samples, the average since the week began, or nothing yet. */
  burnBasis: 'recent' | 'average' | null;
  /** Points left in the week, hours to the reset, and the steady rate that would use exactly the rest by then. */
  remainingPct: number | null;
  hoursToReset: number | null;
  sustainablePctPerHour: number | null;
  projected: number | null;
  /** When weekly usage reaches 100 % at the same rate, if that is before the reset (epoch ms). */
  runsOutAt: number | null;
  recommendation: PlanRecommendation;
}

const round1 = (n: number): number => Math.round(n * 10) / 10;

export function toMs(value: number | string | undefined | null): number | null {
  if (value === undefined || value === null || value === '') return null;
  const ms = typeof value === 'number' ? (value < 1e12 ? value * 1000 : value) : Date.parse(value);
  return Number.isFinite(ms) ? ms : null;
}

/** Weekly points per hour over the burn window, from samples inside the current week only. */
const BURN_JUMP_PTS = 10;
const H_MS = 3600 * 1000;

export function burnRate(
  samples: UsageSample[],
  now: number,
  weekStart: number | null,
  weekReset: number | null = null
): number | null {
  const from = Math.max(now - BURN_WINDOW_MS, weekStart ?? -Infinity);
  const samePeriod = (s: UsageSample) =>
    weekReset === null || s.resetAt === undefined || !Number.isFinite(s.resetAt) || Math.abs(s.resetAt - weekReset) <= SAME_RESET_MS;
  const recent = samples
    .filter((s) => s.at >= from && s.at <= now && !s.misattributed && samePeriod(s))
    .sort((a, b) => a.at - b.at);
  // Usage never falls within one period, so a drop means a reset or a foreign reading slipped in; a jump of 10 points or more
  // inside an hour is the same thing seen from the other side (27 then 61). Use only the run after the last such break.
  let start = 0;
  for (let i = 1; i < recent.length; i++) {
    const rise = recent[i].weekly - recent[i - 1].weekly;
    if (rise < 0 || (rise >= BURN_JUMP_PTS && recent[i].at - recent[i - 1].at <= H_MS)) start = i;
  }
  const run = recent.slice(start);
  if (run.length < 2) return null;
  const span = run[run.length - 1].at - run[0].at;
  if (span < MIN_BURN_SPAN_MS) return null;
  // Least-squares slope over the run, so one noisy reading cannot swing the rate.
  const t0 = run[0].at;
  const n = run.length;
  const meanX = run.reduce((sum, s) => sum + (s.at - t0), 0) / n;
  const meanY = run.reduce((sum, s) => sum + s.weekly, 0) / n;
  let num = 0;
  let den = 0;
  for (const s of run) {
    num += (s.at - t0 - meanX) * (s.weekly - meanY);
    den += (s.at - t0 - meanX) ** 2;
  }
  if (den === 0) return null;
  return round1(Math.max(0, (num / den) * 3600 * 1000));
}

/**
 * The account a new session should use: signed in, not told to stop, of the requested
 * provider, with the most headroom (lowest pace; then the emptiest 5-hour window).
 */
export function suggestAccount<T extends { provider: string; pace: PlanPace; signedIn: boolean }>(
  rows: T[],
  provider: string
): T | null {
  const usable = rows.filter(
    (r) =>
      r.provider === provider && r.signedIn && r.pace.recommendation !== 'stop' && r.pace.recommendation !== 'login'
  );
  usable.sort((a, b) => (a.pace.pace ?? 0) - (b.pace.pace ?? 0) || (a.pace.fiveHour ?? 0) - (b.pace.fiveHour ?? 0));
  return usable[0] ?? null;
}
