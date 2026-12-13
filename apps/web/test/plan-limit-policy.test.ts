import { describe, expect, it } from 'vitest';
import { PLAN_FALLBACK_POLICY, type FallbackPlan } from '../src/plan-fallback-policy.js';
import { assessPlanLimits } from '../src/plan-fallback-limits.js';
import {
  PLAN_LIMIT_POLICY,
  describePlanLimit,
  limitReason,
  readAccountLimit,
  type ScreenLimit,
} from '../src/plan-limit-policy.js';

const NOW = Date.UTC(2026, 10, 28, 12, 0, 0);
const MIN = 60_000;
const HOUR = 60 * MIN;
const policy = {
  nearResetMs: PLAN_LIMIT_POLICY.nearResetMs,
  screenLimitMs: PLAN_LIMIT_POLICY.screenLimitMs,
  roomFiveHour: PLAN_FALLBACK_POLICY.roomFiveHour,
  roomWeekly: PLAN_FALLBACK_POLICY.roomWeekly,
};
type Reading = Pick<FallbackPlan, 'fiveHour' | 'weekly' | 'fiveHourResetAt' | 'weeklyResetAt'>;

async function providerResult(plan: Reading) {
  const { limits } = await assessPlanLimits([{ id: 'p', ...plan }], [], NOW, policy);
  return limits[0]?.[1];
}

async function screenResult(limit: ScreenLimit, plan?: Reading) {
  const { limits } = await assessPlanLimits(plan ? [{ id: 'p', ...plan }] : [],
    [{ accountId: 'p', at: NOW, limit }], NOW, policy);
  return limits[0]?.[1];
}

/** Claude Code's weekly limit menu, as Burt's screen showed it. */
const WEEKLY_MENU = [
  'some earlier output',
  '⏺ Working on the board item.',
  "  ⎿  You've hit your weekly limit · resets Dec 2, 9am (UTC)",
  '',
  ' What do you want to do?',
  '',
  ' ❯ 1. Stop and wait for limit to reset',
  '   2. Wait here, then continue automatically',
  '   3. Switch to usage credits',
  '',
  ' Enter to confirm · Esc to cancel',
].join('\n');

describe('Native account limit assessment of provider readings', () => {
  it('names the weekly window at 100 % with the reset days away', async () => {
    expect(await providerResult({ fiveHour: 0, weekly: 100, weeklyResetAt: NOW + 86 * HOUR })).toEqual({
      window: 'weekly',
      resetAt: NOW + 86 * HOUR,
      source: 'reading',
    });
  });

  it('names the five-hour window, and the later reset when both are used up', async () => {
    expect((await providerResult({ fiveHour: 100, weekly: 40, fiveHourResetAt: NOW + 3 * HOUR }))?.window).toBe(
      'five-hour'
    );
    expect(
      (await providerResult(
        { fiveHour: 100, weekly: 100, fiveHourResetAt: NOW + 3 * HOUR, weeklyResetAt: NOW + 50 * HOUR },
      ))?.window
    ).toBe('weekly');
  });

  it('waits for a reset nearer than half an hour, and reads nothing below 100 % or without a reading', async () => {
    expect(await providerResult({ fiveHour: 100, weekly: 40, fiveHourResetAt: NOW + 20 * MIN })).toBeUndefined();
    expect(
      await providerResult({ fiveHour: 100, weekly: 40, fiveHourResetAt: NOW + PLAN_LIMIT_POLICY.nearResetMs })
    ).toBeUndefined();
    expect(await providerResult({ fiveHour: 99, weekly: 99 })).toBeUndefined();
    expect(await providerResult({ fiveHour: null, weekly: null })).toBeUndefined();
  });

  it('counts a used-up window whose reset nothing states', async () => {
    expect(await providerResult({ fiveHour: 0, weekly: 100, weeklyResetAt: null })).toMatchObject({
      window: 'weekly',
      resetAt: null,
    });
  });
});

describe('readAccountLimit: an account-wide limit on an agent’s screen', () => {
  it('reads Claude’s weekly limit menu with its reset', () => {
    expect(readAccountLimit(WEEKLY_MENU, NOW)).toEqual({ window: 'weekly', resetAt: Date.UTC(2026, 11, 2, 9, 0) });
  });

  it('reads the five-hour footer and an unnamed limit', () => {
    expect(readAccountLimit('⎿  5-hour limit reached ∙ resets 8pm (UTC)\n❯ ', NOW)?.window).toBe('five-hour');
    expect(readAccountLimit("⎿  You've hit your limit · resets 3pm (UTC)\n❯ ", NOW)?.window).toBe('unnamed');
  });

  it('leaves a per-model limit to the model fallback', () => {
    expect(readAccountLimit("⎿  You've hit your Fable limit · resets 3pm (UTC)\n❯ ", NOW)).toBeNull();
    expect(readAccountLimit('⎿  Opus weekly limit reached ∙ resets Dec 2, 1pm (UTC)\n❯ ', NOW)).toBeNull();
  });

  it('reads nothing of a rate limit, a reset already past, history further up or an unreadable screen', () => {
    expect(readAccountLimit('⎿  API Error: 429 rate limited, try again in 30s\n❯ ', NOW)).toBeNull();
    expect(readAccountLimit("⎿  You've hit your weekly limit · resets Nov 27, 9am (UTC)\n❯ ", NOW)).toBeNull();
    const pastHistory = ["⎿  You've hit your weekly limit · resets Dec 2, 9am (UTC)", ...Array(20).fill('work')];
    expect(readAccountLimit([...pastHistory, '❯ '].join('\n'), NOW)).toBeNull();
    expect(readAccountLimit(null, NOW)).toBeNull();
  });
});

describe('Native account limit assessment of terminal observations', () => {
  const limit = { window: 'weekly' as const, resetAt: NOW + 80 * HOUR };

  it('counts with no reading, or a reading near the limit', async () => {
    expect(await screenResult(limit, { fiveHour: null, weekly: null })).toMatchObject({
      source: 'screen',
      window: 'weekly',
    });
    expect(await screenResult(limit)).toBeDefined();
    expect(await screenResult(limit, { fiveHour: 10, weekly: 97 })).toBeDefined();
  });

  it('does not count where the plan reads room in both windows, or the reset is near', async () => {
    expect(await screenResult(limit, { fiveHour: 10, weekly: 40 })).toBeUndefined();
    expect(
      await screenResult(
        { ...limit, resetAt: NOW + 10 * MIN },
        { fiveHour: null, weekly: null }
      )
    ).toBeUndefined();
  });

  it('keeps provider evidence first and expires only older screen observations', async () => {
    const later = { window: 'five-hour' as const, resetAt: NOW + 2 * HOUR };
    const batch = await assessPlanLimits([{ id: 'p', fiveHour: 100, weekly: 20 }], [
      { accountId: 'p', at: NOW, limit },
      { accountId: 'q', at: NOW - policy.screenLimitMs - 1, limit },
      { accountId: 'q', at: NOW - policy.screenLimitMs, limit },
      { accountId: 'q', at: NOW, limit: later },
    ], NOW, policy);
    expect(batch).toEqual({
      limits: [
        ['p', { source: 'reading', window: 'five-hour', resetAt: null }],
        ['q', { ...limit, source: 'screen' }],
      ],
      expiredScreens: [1],
    });
  });
});

describe('describePlanLimit: the owner’s one line', () => {
  const limit = { window: 'weekly' as const, resetAt: Date.UTC(2026, 11, 2, 9, 0), source: 'reading' as const };

  it('says which limit, when it resets, who is on it and what the office does', () => {
    expect(describePlanLimit('Claude CogniPilot', limit, ['Burt', 'Ada'], { kind: 'moving' })).toBe(
      'The plan “Claude CogniPilot” reached its weekly limit, which resets 2026-12-02 09:00 UTC. On it: Burt and ' +
        'Ada. The office moves them one at a time to plans with room, between turns, and back once it has room again.'
    );
  });

  it('asks the owner only when no plan can take them, naming the soonest reset', () => {
    const line = describePlanLimit('A', limit, ['Burt'], {
      kind: 'owner',
      soonest: { label: 'B', resetAt: Date.UTC(2026, 10, 29, 6, 0) },
    });
    expect(line).toMatch(
      /No other plan the office has is signed in with room\. The soonest reset is “B” at 2026-11-29/
    );
    expect(line).toMatch(/Only you can sign in another plan or add one \(Plans\)/);
    expect(describePlanLimit('A', limit, ['Burt'], { kind: 'escalating' })).toMatch(/asks an agent/);
    expect(describePlanLimit('A', limit, ['Burt'], { kind: 'grant-off' })).toMatch(/supervisorPlanLimitMove/);
  });

  it('gives the move its reason', () => {
    expect(limitReason('A', limit)).toBe('“A” reached its weekly limit, which resets 2026-12-02 09:00 UTC');
  });
});
