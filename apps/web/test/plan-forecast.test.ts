import { describe, expect, it } from 'vitest';
import { PLAN_FALLBACK_POLICY } from '../src/plan-fallback-policy.js';
import {
  describeForecast,
  fitRefusal,
  forecastPlan,
  rebalanceNeed,
  shareOf,
  spreadOf,
  spreadOrder,
} from '../src/plan-forecast.js';

const NOW = Date.UTC(2026, 10, 28, 12, 0, 0);
const MIN = 60_000;
const HOUR = 60 * MIN;

/** Claude Purdue as the office read it live: 66 % of the week used at 0.9 points an hour, 100 hours to go. */
const PURDUE = { fiveHour: 10, weekly: 66, weeklyPerHour: 0.9, weeklyResetAt: NOW + 100 * HOUR, fiveHourResetAt: null };

describe('forecastPlan: each window projected to its reset at its current rate', () => {
  it('projects the week and says when it runs out before the reset', () => {
    const forecast = forecastPlan(PURDUE, NOW);
    expect(forecast.weekly).toMatchObject({ used: 66, perHour: 0.9, projected: 156 });
    expect(forecast.weekly!.runsOutAt).toBeCloseTo(NOW + (34 / 0.9) * HOUR, -3);
    expect(forecast.short).toMatchObject({ window: 'weekly', resetAt: NOW + 100 * HOUR });
  });

  it('is not short when the rate lasts to the reset, or ends less than half an hour before it', () => {
    expect(forecastPlan({ ...PURDUE, weeklyPerHour: 0.3 }, NOW).short).toBeUndefined();
    // 99.6 % and 0.4 points an hour: 100 % one hour in, with the reset 70 minutes away.
    expect(
      forecastPlan({ ...PURDUE, weekly: 99.6, weeklyPerHour: 0.4, weeklyResetAt: NOW + 70 * MIN }, NOW).short
    ).toBeUndefined();
  });

  it('forecasts nothing without a rate or a reset: nothing is moved on a guess', () => {
    expect(forecastPlan({ ...PURDUE, weeklyPerHour: null }, NOW)).toEqual({});
    expect(forecastPlan({ ...PURDUE, weeklyResetAt: null }, NOW)).toEqual({});
  });

  it('rates the five-hour window by what it used since it opened, once it has been open half an hour', () => {
    const open = (minutes: number, used: number) =>
      forecastPlan({ fiveHour: used, weekly: 20, fiveHourResetAt: NOW + 5 * HOUR - minutes * MIN }, NOW);
    expect(open(60, 40).fiveHour).toMatchObject({ perHour: 40, projected: 200 });
    expect(open(60, 40).short).toMatchObject({ window: 'five-hour', runsOutAt: NOW + 1.5 * HOUR });
    expect(open(20, 40).fiveHour).toBeUndefined();
    expect(open(60, 10).short).toBeUndefined();
  });
});

describe('rebalanceNeed and fitRefusal: just enough employees, to plans that keep room with them', () => {
  // 70 % used at 0.9 points an hour with 60 hours to go: out after 33 hours.
  const plan = { fiveHour: 0, weekly: 70, weeklyPerHour: 0.9, weeklyResetAt: NOW + 60 * HOUR, fiveHourResetAt: null };

  it('moves the fewest employees that let the rest last to the reset', () => {
    const forecast = forecastPlan(plan, NOW);
    // Two of three leave: one third of the rate takes the week to 88 %.
    expect(rebalanceNeed(forecast, 3, NOW)).toBe(2);
    expect(rebalanceNeed(forecast, 1, NOW)).toBe(1);
    expect(rebalanceNeed(forecastPlan({ ...plan, weeklyPerHour: 0.2 }, NOW), 3, NOW)).toBe(0);
    expect(shareOf(forecast, 3)).toEqual({ weekly: 0.3, fiveHour: 0 });
    expect(spreadOf(forecast, 2, 1, NOW)).toMatchObject({ need: 2, moved: 1, share: { weekly: 0.3 } });
  });

  it('takes a target only while it keeps room with the share added in both windows', () => {
    const share = { weekly: 0.3, fiveHour: 5 };
    const target = {
      fiveHour: 0,
      weekly: 10,
      weeklyPerHour: 0,
      weeklyResetAt: NOW + 105 * HOUR,
      fiveHourResetAt: null,
    };
    expect(fitRefusal(target, share, NOW, PLAN_FALLBACK_POLICY)).toBeUndefined();
    expect(fitRefusal({ ...target, weekly: 60, weeklyPerHour: 0.5 }, share, NOW, PLAN_FALLBACK_POLICY)).toMatch(
      /would reach about 144 % of its week/
    );
    expect(fitRefusal(target, { weekly: 0.3, fiveHour: 20 }, NOW, PLAN_FALLBACK_POLICY)).toMatch(/five-hour window/);
    expect(fitRefusal({ ...target, weeklyResetAt: null }, share, NOW, PLAN_FALLBACK_POLICY)).toMatch(
      /reset is not known/
    );
    expect(fitRefusal({ ...target, weekly: null }, share, NOW, PLAN_FALLBACK_POLICY)).toMatch(
      /no recent usage reading/
    );
  });

  it('moves first who disturbs least: not a coordinator, then the one idle longest', () => {
    const idle = new Map([
      ['ada', NOW - 60 * MIN],
      ['burt', NOW - 90 * MIN],
      ['cleo', NOW - 10 * MIN],
    ]);
    const rows = [{ id: 'cleo' }, { id: 'burt', coordinator: true }, { id: 'ada' }];
    expect(spreadOrder(rows, (row) => idle.get(row.id)).map((row) => row.id)).toEqual(['ada', 'cleo', 'burt']);
  });
});

describe('describeForecast: the line said before a plan runs out', () => {
  it('says when, how long before the reset, how fast, and what the office does', () => {
    const forecast = forecastPlan(PURDUE, NOW);
    expect(describeForecast('Claude Purdue', forecast, 4, { kind: 'moving', count: 2 })).toBe(
      'The plan “Claude Purdue” is on course to reach its weekly limit around 2026-11-30 01:46 UTC, about 62 hours ' +
        'before it resets at 2026-12-02 16:00 UTC (4 on it, about 0.9 points an hour, 66 % used). The office moves 2 ' +
        'of them, one at a time between turns, to plans of the same provider with room, and back once it has room again.'
    );
    expect(describeForecast('P', forecast, 1, { kind: 'no-room' })).toMatch(/moves them once the limit is reached/);
    expect(describeForecast('P', forecast, 1, { kind: 'grant-off' })).toMatch(/supervisorPlanRebalance is off/);
  });
});
