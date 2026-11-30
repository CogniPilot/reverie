import { describe, expect, it } from 'vitest';
import { PLAN_FALLBACK_POLICY } from '../src/plan-fallback-policy.js';
import {
  PLAN_LIMIT_POLICY,
  describePlanLimit,
  limitReason,
  readAccountLimit,
  readingExhaustion,
  screenExhaustion,
} from '../src/plan-limit-policy.js';

const NOW = Date.UTC(2026, 10, 28, 12, 0, 0);
const MIN = 60_000;
const HOUR = 60 * MIN;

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

describe('readingExhaustion: a plan whose own reading is used up', () => {
  it('names the weekly window at 100 % with the reset days away', () => {
    expect(readingExhaustion({ fiveHour: 0, weekly: 100, weeklyResetAt: NOW + 86 * HOUR }, NOW)).toEqual({
      window: 'weekly',
      resetAt: NOW + 86 * HOUR,
      source: 'reading',
    });
  });

  it('names the five-hour window, and the later reset when both are used up', () => {
    expect(readingExhaustion({ fiveHour: 100, weekly: 40, fiveHourResetAt: NOW + 3 * HOUR }, NOW)?.window).toBe(
      'five-hour'
    );
    expect(
      readingExhaustion(
        { fiveHour: 100, weekly: 100, fiveHourResetAt: NOW + 3 * HOUR, weeklyResetAt: NOW + 50 * HOUR },
        NOW
      )?.window
    ).toBe('weekly');
  });

  it('waits for a reset nearer than half an hour, and reads nothing below 100 % or without a reading', () => {
    expect(readingExhaustion({ fiveHour: 100, weekly: 40, fiveHourResetAt: NOW + 20 * MIN }, NOW)).toBeUndefined();
    expect(
      readingExhaustion({ fiveHour: 100, weekly: 40, fiveHourResetAt: NOW + PLAN_LIMIT_POLICY.nearResetMs }, NOW)
    ).toBeUndefined();
    expect(readingExhaustion({ fiveHour: 99, weekly: 99 }, NOW)).toBeUndefined();
    expect(readingExhaustion({ fiveHour: null, weekly: null }, NOW)).toBeUndefined();
  });

  it('counts a used-up window whose reset nothing states', () => {
    expect(readingExhaustion({ fiveHour: 0, weekly: 100, weeklyResetAt: null }, NOW)).toMatchObject({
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

describe('screenExhaustion: a screen limit counts for its plan unless the plan’s reading shows room', () => {
  const limit = { window: 'weekly' as const, resetAt: NOW + 80 * HOUR };

  it('counts with no reading, or a reading near the limit', () => {
    expect(screenExhaustion(limit, { fiveHour: null, weekly: null }, NOW, PLAN_FALLBACK_POLICY)).toMatchObject({
      source: 'screen',
      window: 'weekly',
    });
    expect(screenExhaustion(limit, undefined, NOW, PLAN_FALLBACK_POLICY)).toBeDefined();
    expect(screenExhaustion(limit, { fiveHour: 10, weekly: 97 }, NOW, PLAN_FALLBACK_POLICY)).toBeDefined();
  });

  it('does not count where the plan reads room in both windows, or the reset is near', () => {
    expect(screenExhaustion(limit, { fiveHour: 10, weekly: 40 }, NOW, PLAN_FALLBACK_POLICY)).toBeUndefined();
    expect(
      screenExhaustion(
        { ...limit, resetAt: NOW + 10 * MIN },
        { fiveHour: null, weekly: null },
        NOW,
        PLAN_FALLBACK_POLICY
      )
    ).toBeUndefined();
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
