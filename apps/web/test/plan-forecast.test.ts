import { describe, expect, it } from 'vitest';
import { chooseFallbackTarget, projectedFallbackPlans, targetRefusals, type ProjectionInput } from '../src/plan-fallback-decisions.js';
import type { FallbackPlan } from '../src/plan-fallback-policy.js';
import { describeForecast, PLAN_FORECAST_POLICY, type RateShare } from '../src/plan-forecast.js';

const NOW = Date.UTC(2026, 10, 28, 12, 0, 0);
const MIN = 60_000;
const HOUR = 60 * MIN;
const PURDUE = { fiveHour: 10, weekly: 66, weeklyPerHour: 0.9, weeklyResetAt: NOW + 100 * HOUR, fiveHourResetAt: null };
const WINDOW = { fiveHour: 0, weekly: 70, weeklyPerHour: 0.9, weeklyResetAt: NOW + 60 * HOUR, fiveHourResetAt: null };

function plan(input: Partial<FallbackPlan>): FallbackPlan {
  return {
    id: 'claude-purdue', label: 'Claude Purdue', provider: 'anthropic',
    signedIn: true, unusable: false, fiveHour: 0, weekly: 0, payPerUse: false, harness: true, occupants: 1,
    ...input,
  };
}

async function project(input: Partial<FallbackPlan>, views: ProjectionInput = { on: 0, moved: 0 }) {
  const result = await projectedFallbackPlans({
    plans: [plan(input)], now: NOW, forecastPolicy: PLAN_FORECAST_POLICY, project: () => views,
  });
  return result.projections[0]!;
}

async function refusal(input: Partial<FallbackPlan>, share: RateShare) {
  const [refused] = await targetRefusals({
    plans: [plan(input)], now: NOW,
    fit: { policy: PLAN_FORECAST_POLICY, incoming: () => ({ kind: 'departure', provider: 'anthropic', share, arrived: 0 }) },
  });
  return refused?.why;
}

describe('native rebalance forecasts', () => {
  it('projects the week and says when it runs out before the reset', async () => {
    const { forecast } = await project(PURDUE);
    expect(forecast.weekly).toMatchObject({ used: 66, perHour: 0.9, projected: 156 });
    expect(forecast.weekly!.runsOutAt).toBeCloseTo(NOW + (34 / 0.9) * HOUR, -3);
    expect(forecast.short).toMatchObject({ window: 'weekly', resetAt: NOW + 100 * HOUR });
  });

  it('only marks a runout more than half an hour before the reset', async () => {
    expect((await project({ ...PURDUE, weeklyPerHour: 0.3 })).forecast.short).toBeUndefined();
    const row = { ...PURDUE, weekly: 99.6, weeklyPerHour: 0.4, weeklyResetAt: NOW + 70 * MIN };
    expect((await project(row)).forecast.short).toBeUndefined();
  });

  it('projects nothing without a rate or reset', async () => {
    expect((await project({ ...PURDUE, weeklyPerHour: null })).forecast).toEqual({});
    expect((await project({ ...PURDUE, weeklyResetAt: null })).forecast).toEqual({});
  });

  it('derives the five-hour rate from a window open for at least half an hour', async () => {
    const open = (minutes: number, used: number) =>
      project({ fiveHour: used, weekly: 20, fiveHourResetAt: NOW + 5 * HOUR - minutes * MIN });
    const { forecast } = await open(60, 40);
    expect(forecast.fiveHour).toMatchObject({ perHour: 40, projected: 200 });
    expect(forecast.short).toMatchObject({ window: 'five-hour', runsOutAt: NOW + 1.5 * HOUR });
    expect((await open(20, 40)).forecast.fiveHour).toBeUndefined();
    expect((await open(60, 10)).forecast.short).toBeUndefined();
  });

  it('accounts for recent departures and returns the order for the remaining staff', async () => {
    const result = await project(WINDOW, { on: 3, moved: 0 });
    expect(result.spread).toEqual({ need: 2, moved: 0, share: { weekly: 0.3, fiveHour: 0 } });
    const target = plan({ ...WINDOW, id: 'target', weekly: 0, weeklyPerHour: 0 });
    const choice = await chooseFallbackTarget({
      plans: [target], currentAccountId: 'claude-purdue', currentProvider: 'anthropic', now: NOW,
      fit: {
        policy: PLAN_FORECAST_POLICY,
        incoming: () => ({ kind: 'departure', provider: 'anthropic', share: result.spread!.share, arrived: 0 }),
        employees: [
          { id: 'cleo', coordinator: false, idleSince: NOW - 10 * MIN },
          { id: 'burt', coordinator: true, idleSince: NOW - 90 * MIN },
          { id: 'ada', coordinator: false, idleSince: NOW - 60 * MIN },
        ],
      },
    });
    expect(choice.target).toBe(target);
    expect(choice.order).toEqual([2, 0, 1]);
    expect((await project(WINDOW, { on: 2, moved: 1 })).spread).toMatchObject({ need: 2, moved: 1 });
    expect((await project(WINDOW, { on: 1, moved: 0 })).spread).toMatchObject({ need: 1 });
    expect((await project({ ...WINDOW, weeklyPerHour: 0.2 }, { on: 3, moved: 0 })).spread).toBeNull();
  });

  it('requires the destination to keep room in both windows with the transferred share', async () => {
    const share = { weekly: 0.3, fiveHour: 5 };
    const target = { fiveHour: 0, weekly: 10, weeklyPerHour: 0, weeklyResetAt: NOW + 105 * HOUR, fiveHourResetAt: null };
    expect(await refusal(target, share)).toBeUndefined();
    expect(await refusal({ ...target, weekly: 60, weeklyPerHour: 0.5 }, share)).toMatch(/would reach about 144 % of its week/);
    expect(await refusal(target, { weekly: 0.3, fiveHour: 20 })).toMatch(/five-hour window/);
    expect(await refusal({ ...target, weeklyResetAt: null }, share)).toMatch(/reset is not known/);
    expect(await refusal({ ...target, weekly: null }, share)).toMatch(/no recent usage reading/);
  });
});

describe('forecast notice', () => {
  it('says when and how far before reset the plan runs out, and what the office does', async () => {
    const { forecast } = await project(PURDUE);
    expect(describeForecast('Claude Purdue', forecast, 4, { kind: 'moving', count: 2 })).toBe(
      'The plan “Claude Purdue” is on course to reach its weekly limit around 2026-11-30 01:46 UTC, about 62 hours ' +
        'before it resets at 2026-12-02 16:00 UTC (4 on it, about 0.9 points an hour, 66 % used). The office moves 2 ' +
        'of them, one at a time between turns, to plans of the same provider with room, and back once it has room again.'
    );
    expect(describeForecast('P', forecast, 1, { kind: 'no-room' })).toMatch(/moves them once the limit is reached/);
    expect(describeForecast('P', forecast, 1, { kind: 'grant-off' })).toMatch(/supervisorPlanRebalance is off/);
  });
});
