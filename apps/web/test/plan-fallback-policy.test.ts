import { describe, expect, it } from 'vitest';
import {
  PLAN_FALLBACK_POLICY,
  chooseFallbackTarget,
  describePlanUnusable,
  describeWaiting,
  fallbackHandoff,
  fallbackTurnGate,
  nextRefusalRun,
  readPlanScreen,
  refusalHolds,
  type FallbackPlan,
} from '../src/plan-fallback-policy.js';

const NOW = Date.UTC(2026, 10, 27, 12, 0, 0);
const MIN = 60_000;
const screen = (...rows: string[]) => ['some earlier output', ...rows, '❯ ', '  ? for shortcuts'].join('\n');

const plan = (id: string, over: Partial<FallbackPlan> = {}): FallbackPlan => ({
  id,
  label: id.toUpperCase(),
  provider: 'anthropic',
  signedIn: true,
  unusable: false,
  fiveHour: 10,
  weekly: 20,
  payPerUse: false,
  harness: true,
  occupants: 0,
  ...over,
});

describe('readPlanScreen: a plan that refuses use, a limit, or nothing', () => {
  it.each([
    ['Your organization has been disabled.', /disabled or suspended/],
    ['This account is suspended. Contact support.', /disabled or suspended/],
    ['Your subscription has expired. Renew to continue.', /subscription is not active/],
    ['API Error: 403 {"type":"error","error":{"type":"permission_error"}}', /403/],
    ['Credit balance is too low', /never buys/],
  ])('reads %s as a refusal', (text, reason) => {
    const reading = readPlanScreen(screen(text), NOW);
    expect(reading?.kind).toBe('refused');
    expect(reading && reading.kind === 'refused' && reading.reason).toMatch(reason);
  });

  it.each([
    'API Error: 401 {"type":"error","error":{"type":"authentication_error","message":"OAuth token has been revoked."}}',
    'Your access token could not be refreshed because your refresh token was already used.',
    'Invalid API key · Please run /login',
  ])('leaves %s to the sign-in repair: it is one copy of the sign-in, not the account', (text) => {
    expect(readPlanScreen(screen(text), NOW)).toEqual({ kind: 'clear', extraUsage: false });
  });

  it.each([
    "You've hit your limit · resets 3pm (America/New_York)",
    'Weekly limit reached ∙ resets Mon 12:00am',
    "You've hit your usage limit. Upgrade to Pro or try again in 2 hours 3 minutes.",
    "You've hit your Opus limit · resets 6pm",
    'API Error: 429 {"type":"error","error":{"type":"rate_limit_error"}}',
    "You're out of extra usage · resets 1pm (America/Los_Angeles)",
  ])('reads %s as a limit that resets by itself, never a refusal', (text) => {
    expect(readPlanScreen(screen(text), NOW)).toEqual({ kind: 'limit' });
  });

  it('reads a limit when a refusal shows beside it: the plan works and resets by itself', () => {
    expect(readPlanScreen(screen('API Error: 403 permission_error', '5-hour limit reached ∙ resets 8pm'), NOW)).toEqual(
      {
        kind: 'limit',
      }
    );
  });

  it('reads only the bottom of the screen, and nothing from a screen it cannot read', () => {
    const old = ['Your organization has been disabled.', ...Array.from({ length: 30 }, (_, i) => `line ${i}`)].join(
      '\n'
    );
    expect(readPlanScreen(old, NOW)).toEqual({ kind: 'clear', extraUsage: false });
    expect(readPlanScreen(null, NOW)).toBeNull();
  });

  it('notes extra usage on a screen that is not at a limit', () => {
    expect(readPlanScreen(screen('Now using extra usage'), NOW)).toEqual({ kind: 'clear', extraUsage: true });
  });
});

describe('a refusal must last before the plan is unusable', () => {
  const refused = readPlanScreen(screen('Your organization has been disabled.'), NOW);
  it('holds only after ten minutes of refusals on every look', () => {
    let run = nextRefusalRun(undefined, refused, 'a', NOW);
    run = nextRefusalRun(run, refused, 'a', NOW + 9 * MIN);
    expect(refusalHolds(run)).toBe(false);
    run = nextRefusalRun(run, refused, 'a', NOW + 10 * MIN);
    expect(refusalHolds(run)).toBe(true);
  });
  it('ends at a look that shows the plan working or at a limit, and starts over on another plan', () => {
    const run = nextRefusalRun(undefined, refused, 'a', NOW);
    expect(nextRefusalRun(run, { kind: 'clear', extraUsage: false }, 'a', NOW + MIN)).toBeUndefined();
    expect(nextRefusalRun(run, { kind: 'limit' }, 'a', NOW + MIN)).toBeUndefined();
    expect(nextRefusalRun(run, null, 'a', NOW + MIN)).toBe(run);
    expect(nextRefusalRun(run, refused, 'b', NOW + MIN)?.since).toBe(NOW + MIN);
  });
});

describe('chooseFallbackTarget: the fixed safe rule', () => {
  const choose = (plans: FallbackPlan[], failed?: Map<string, number>) =>
    chooseFallbackTarget({ currentAccountId: 'own', currentProvider: 'anthropic', plans, failed, now: NOW });

  it('takes another plan of the same provider before any other provider', () => {
    const choice = choose([
      plan('own'),
      plan('codex', { provider: 'openai', occupants: 0 }),
      plan('claude2', { occupants: 3 }),
    ]);
    expect(choice.target?.id).toBe('claude2');
    expect(choice.tier).toBe('same-provider');
  });

  it('takes another provider when no plan of the same provider qualifies', () => {
    const choice = choose([plan('own'), plan('claude2', { fiveHour: 95 }), plan('codex', { provider: 'openai' })]);
    expect(choice.target?.id).toBe('codex');
    expect(choice.tier).toBe('other-provider');
  });

  it('never takes a plan without room, without a reading, not signed in, unusable, billed per use or seen spending extra usage', () => {
    const choice = choose([
      plan('full', { weekly: 90 }),
      plan('unread', { fiveHour: null }),
      plan('out', { signedIn: false }),
      plan('broken', { unusable: true }),
      plan('metered', { payPerUse: true }),
      plan('extra', { extraUsageAt: NOW - 60 * MIN }),
      plan('noharness', { harness: false }),
    ]);
    expect(choice.target).toBeUndefined();
    expect(Object.fromEntries(choice.passed.map((row) => [row.id, row.why]))).toEqual({
      full: expect.stringMatching(/near its limit/),
      unread: expect.stringMatching(/no recent usage reading/),
      out: 'it is not signed in',
      broken: 'it cannot be used itself',
      metered: 'it is billed per use',
      extra: 'extra (paid) usage was seen on it',
      noharness: 'the office cannot start an agent on it',
    });
  });

  it('takes a plan again a week after extra usage was seen on it', () => {
    expect(choose([plan('extra', { extraUsageAt: NOW - PLAN_FALLBACK_POLICY.extraUsageMs })]).target?.id).toBe('extra');
  });

  it('spreads employees: the plan with the fewest employees, then the one with more room', () => {
    expect(choose([plan('b', { occupants: 2 }), plan('c', { occupants: 1 })]).target?.id).toBe('c');
    expect(choose([plan('b', { occupants: 1, weekly: 60 }), plan('c', { occupants: 1, weekly: 30 })]).target?.id).toBe(
      'c'
    );
  });

  it('passes over a plan a move of this employee failed to reach, for six hours', () => {
    const failed = new Map([['b', NOW - MIN]]);
    expect(choose([plan('b')], failed).target).toBeUndefined();
    expect(choose([plan('b')], new Map([['b', NOW - PLAN_FALLBACK_POLICY.failedTargetMs]])).target?.id).toBe('b');
  });
});

describe('fallbackTurnGate: never in the middle of a turn', () => {
  it('waits for a turn, for two quiet minutes and for a pane it cannot read', () => {
    expect(fallbackTurnGate({ turn: 'working' }, undefined, NOW).ok).toBe(false);
    expect(fallbackTurnGate({ turn: 'idle', idleSince: NOW - MIN }, undefined, NOW).ok).toBe(false);
    expect(fallbackTurnGate({ turn: 'unknown' }, undefined, NOW).ok).toBe(false);
    expect(fallbackTurnGate({ turn: 'idle', idleSince: NOW - 2 * MIN }, undefined, NOW)).toEqual({
      ok: true,
      proof: 'agent-between-turns',
    });
  });
  it('gives work left running thirty minutes, and takes an agent parked on the sign-in screen at once', () => {
    const quiet = { turn: 'idle' as const, idleSince: NOW - 5 * MIN, background: true };
    expect(fallbackTurnGate(quiet, NOW - 29 * MIN, NOW).ok).toBe(false);
    expect(fallbackTurnGate(quiet, NOW - 30 * MIN, NOW).ok).toBe(true);
    expect(fallbackTurnGate({ turn: 'unknown', parkedAtSignIn: true }, undefined, NOW)).toEqual({
      ok: true,
      proof: 'agent-parked-at-sign-in',
    });
  });
});

describe('what the owner and the employee are told', () => {
  it('names the plan that needs the owner’s sign-in and who is affected', () => {
    const line = describePlanUnusable('Max A', { kind: 'signed-out' }, [
      { name: 'Ada', movedTo: 'Max B' },
      { name: 'Bob', movedTo: 'Codex', moving: true, otherProvider: true },
      { name: 'Cy' },
    ]);
    expect(line).toMatch(/^The plan “Max A” cannot be used: it is signed in nowhere/);
    expect(line).toMatch(/Affected: Ada, Bob and Cy\./);
    expect(line).toMatch(/moved Ada to “Max B”\./);
    expect(line).toMatch(/is moving Bob to “Codex”, another provider, where they start a new conversation/);
    expect(line).toMatch(/Cy waits: no other plan qualifies right now\./);
    expect(line).toMatch(/Only the account holder can sign “Max A” in again \(Plans\)\./);
    expect(line).not.toMatch(/ — /);
    expect(describePlanUnusable('Max A', { kind: 'signed-out' }, [{ name: 'Cy' }], true)).toMatch(
      /supervisorPlanFallback is off, so the office moves nobody/
    );
  });

  it('says why no other plan qualified', () => {
    const text = describeWaiting(
      'Max A',
      { kind: 'refused', reason: 'the provider revoked the sign-in', since: NOW },
      {
        passed: [{ id: 'b', label: 'Max B', why: 'it is not signed in' }],
      }
    );
    expect(text).toMatch(/“Max B”: it is not signed in/);
    expect(text).toMatch(/owner's sign-in of “Max A”/);
  });

  it('writes a one-line handoff, and says a new provider starts a new conversation', () => {
    const same = fallbackHandoff({ fromLabel: 'A', toLabel: 'B', back: false, otherProvider: false, reason: 'x' });
    const other = fallbackHandoff({ fromLabel: 'A', toLabel: 'C', back: false, otherProvider: true, reason: 'x' });
    const back = fallbackHandoff({ fromLabel: 'B', toLabel: 'A', back: true, otherProvider: false, reason: 'x' });
    expect(same).toMatch(/conversation continues/);
    expect(other).toMatch(/new conversation on another provider/);
    expect(back).toMatch(/moved you back to your own plan “A”/);
    for (const text of [same, other, back]) expect(text).not.toMatch(/[\r\n]/);
  });
});
