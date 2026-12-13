/** Shared Plans API types and utilities for the per-agent burn report. */

export const WEEK_MS = 7 * 24 * 3600 * 1000;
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


export function toMs(value: number | string | undefined | null): number | null {
  if (value === undefined || value === null || value === '') return null;
  const ms = typeof value === 'number' ? (value < 1e12 ? value * 1000 : value) : Date.parse(value);
  return Number.isFinite(ms) ? ms : null;
}
