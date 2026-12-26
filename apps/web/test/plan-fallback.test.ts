import { describe, expect, it, vi } from 'vitest';
import * as native from '../src/native-request.js';
import {
  PlanFallback,
  type FallbackEmployee,
  type FallbackPlanReading,
  type PlanFallbackPorts,
} from '../src/plan-fallback.js';
import { emptyPlanFallbackState, type PlanFallbackState } from '../src/plan-fallback-store.js';
import type { PlanMoveExecutor, PlanMoveInput, PlanMoveRecord } from '../src/plan-move.js';
import type { FallbackTurnReading } from '../src/plan-fallback-policy.js';

const MIN = 60_000;
const HOUR = 60 * MIN;
const START = Date.UTC(2026, 10, 27, 9, 0, 0);

interface World {
  now: number;
  employees: FallbackEmployee[];
  plans: FallbackPlanReading[];
  screens: Map<string, string | null>;
  turns: Map<string, FallbackTurnReading>;
  nowhere: Set<string>;
  somewhere: Set<string>;
  ownerSignedInAt: Map<string, number>;
  granted: boolean;
  records: Map<string, PlanMoveRecord>;
  begun: { input: PlanMoveInput; owner: string | undefined; state: PlanFallbackState }[];
  posts: string[];
  audits: { action: string; target: string }[];
  saved: PlanFallbackState;
  busy?: string;
}

const employee = (id: string, plan: string, over: Partial<FallbackEmployee> = {}): FallbackEmployee => ({
  id,
  name: id[0]!.toUpperCase() + id.slice(1),
  sessionId: `s-${id}`,
  sessionGeneration: 1,
  inOffice: true,
  bindingMigration: false,
  docker: true,
  plan: { id: plan, label: plan.toUpperCase(), provider: plan.startsWith('codex') ? 'openai' : 'anthropic' },
  ...over,
});
const reading = (id: string, over: Partial<FallbackPlanReading> = {}): FallbackPlanReading => ({
  id,
  label: id.toUpperCase(),
  provider: id.startsWith('codex') ? 'openai' : 'anthropic',
  signedIn: true,
  signedOut: false,
  fiveHour: 10,
  weekly: 20,
  payPerUse: false,
  harness: true,
  ...over,
});

function world(employees: FallbackEmployee[], plans: FallbackPlanReading[], saved = emptyPlanFallbackState()): World {
  return {
    now: START,
    employees,
    plans,
    screens: new Map(),
    turns: new Map(),
    nowhere: new Set(),
    somewhere: new Set(),
    ownerSignedInAt: new Map(),
    granted: true,
    records: new Map(),
    begun: [],
    posts: [],
    audits: [],
    saved,
  };
}

function ports(w: World): PlanFallbackPorts {
  const executor = {
    snapshot: async (employeeId: string) => {
      const row = w.employees.find((e) => e.id === employeeId)!;
      return {
        backend: 'docker' as const,
        sessionId: row.sessionId,
        sessionGeneration: row.sessionGeneration,
        name: row.name,
        account: row.plan!.id,
        working: false,
      };
    },
  } as unknown as PlanMoveExecutor;
  return {
    now: () => w.now,
    ready: () => true,
    granted: () => w.granted,
    employees: () => w.employees,
    screen: async (e) => w.screens.get(e.id) ?? '❯ ',
    glyph: () => '❯',
    turn: (e) => w.turns.get(e.id) ?? { turn: 'idle', idleSince: w.now - 5 * MIN },
    signedInNowhere: (id) => w.nowhere.has(id),
    signedInSomewhere: (id) => w.somewhere.has(id),
    plans: async () => w.plans,
    ownerSignedInAt: (id) => w.ownerSignedInAt.get(id),
    moves: {
      list: async () => [...w.records.values()],
      get: async (id) => w.records.get(id),
      begin: async (input, owner) => {
        w.begun.push({ input, owner, state: structuredClone(w.saved) });
        const record = {
          id: input.id,
          employeeId: input.employeeId,
          name: input.employeeId,
          oldSession: input.sessionId,
          fromAccount: input.fromAccount,
          toAccount: input.toAccount,
          phase: 'waiting' as const,
          at: w.now,
        };
        w.records.set(input.id, record);
        return record;
      },
    },
    targetMode: async (id) => (id.startsWith('codex') ? 'codex' : 'claude'),
    busy: () => w.busy,
    supervisor: { name: 'office supervisor', executor: () => executor },
    post: (_owner, text) => w.posts.push(text),
    audit: (entry) => w.audits.push({ action: entry.action, target: entry.target }),
    log: () => {},
    load: () => structuredClone(w.saved),
    storeReadable: () => true,
    save: async (state) => {
      w.saved = structuredClone(state);
    },
  };
}

/** Advance one look and tick. */
async function look(w: World, fallback: PlanFallback, minutes = 1): Promise<void> {
  w.now += minutes * MIN;
  await fallback.tick();
}

/** The move the office asked for ends with the employee on its target (or not). */
function finish(w: World, phase: 'completed' | 'failed' = 'completed', arrived = phase === 'completed'): void {
  const last = w.begun.at(-1)!;
  w.records.set(last.input.id, { ...w.records.get(last.input.id)!, phase });
  if (arrived)
    w.employees = w.employees.map((e) =>
      e.id === last.input.employeeId
        ? {
            ...e,
            plan: {
              id: last.input.toAccount,
              label: last.input.toAccount.toUpperCase(),
              provider: w.plans.find((p) => p.id === last.input.toAccount)!.provider,
            },
          }
        : e
    );
}

describe('plan fallback: a plan signed in nowhere', () => {
  it('moves the employee to another plan of the same provider, forced, through the move service', async () => {
    const w = world(
      [employee('ada', 'max-a')],
      [reading('max-a', { signedIn: false }), reading('codex'), reading('max-b')]
    );
    w.nowhere.add('max-a');
    const fallback = new PlanFallback(ports(w));
    await look(w, fallback);
    expect(w.begun).toHaveLength(1);
    expect(w.begun[0]!.input).toMatchObject({
      employeeId: 'ada',
      fromAccount: 'max-a',
      toAccount: 'max-b',
      forceBusy: true,
      targetMode: 'claude',
    });
    expect(w.begun[0]!.input.handoff).toMatch(/conversation continues/);
    // The move and the way back were on record before the move was asked for.
    expect(w.begun[0]!.state.inFlight).toMatchObject({ employeeId: 'ada', kind: 'away', originalAccountId: 'max-a' });
    expect(w.audits.map((row) => row.action)).toContain('plan-fallback-move');
    expect(fallback.reports(undefined)[0]).toMatchObject({ employeeId: 'ada', state: 'moving' });
    expect(w.posts).toEqual([
      expect.stringMatching(/^The plan “MAX-A” cannot be used: it is signed in nowhere.*is moving Ada to “MAX-B”/),
    ]);
  });

  it('moves nobody while the grant is off, and says so', async () => {
    const w = world([employee('ada', 'max-a')], [reading('max-a'), reading('max-b')]);
    w.nowhere.add('max-a');
    w.granted = false;
    const fallback = new PlanFallback(ports(w));
    await look(w, fallback);
    expect(w.begun).toHaveLength(0);
    expect(fallback.reports(undefined)[0]).toMatchObject({
      state: 'waiting',
      needsOwner: 'Sign the plan “MAX-A” in again (Plans).',
    });
    expect(w.posts[0]).toMatch(/supervisorPlanFallback is off, so the office moves nobody/);
  });

  it('never moves an employee who is out of the office, mid-turn, or beside another step', async () => {
    const w = world(
      [employee('ada', 'max-a', { inOffice: false }), employee('bob', 'max-a'), employee('cy', 'max-a')],
      [reading('max-a'), reading('max-b')]
    );
    w.nowhere.add('max-a');
    w.turns.set('bob', { turn: 'working' });
    w.turns.set('cy', { turn: 'idle', idleSince: START });
    const fallback = new PlanFallback(ports(w));
    await look(w, fallback); // cy has been quiet for one minute only
    expect(w.begun).toHaveLength(0);
    w.busy = 'a laptop operation';
    await look(w, fallback, 5);
    expect(w.begun).toHaveLength(0);
    w.busy = undefined;
    await look(w, fallback);
    expect(w.begun.map((row) => row.input.employeeId)).toEqual(['cy']);
    const reports = Object.fromEntries(fallback.reports(undefined).map((row) => [row.employeeId, row]));
    expect(reports.ada!.sentence).toMatch(/out of the office/);
    expect(reports.bob!.sentence).toMatch(/in a turn/);
  });

  it('moves one employee at a time office-wide, and spreads them across plans', async () => {
    const w = world(
      [employee('ada', 'max-a'), employee('bob', 'max-a')],
      [reading('max-a'), reading('max-b'), reading('max-c')]
    );
    w.nowhere.add('max-a');
    const fallback = new PlanFallback(ports(w));
    await look(w, fallback);
    await look(w, fallback);
    expect(w.begun).toHaveLength(1);
    finish(w);
    await look(w, fallback);
    expect(w.begun).toHaveLength(2);
    expect(w.begun.map((row) => row.input.toAccount).sort()).toEqual(['max-b', 'max-c']);
  });

  it('waits, and says once, when no plan qualifies; it says it again only a day later', async () => {
    const w = world(
      [employee('ada', 'max-a')],
      [
        reading('max-a'),
        reading('max-b', { fiveHour: 95 }),
        reading('max-c', { signedIn: false }),
        reading('api', { payPerUse: true }),
      ]
    );
    w.nowhere.add('max-a');
    const fallback = new PlanFallback(ports(w));
    await look(w, fallback);
    for (let i = 0; i < 30; i++) await look(w, fallback, 30);
    expect(w.begun).toHaveLength(0);
    expect(w.posts).toHaveLength(1);
    expect(w.posts[0]).toMatch(/Ada waits: no other plan qualifies/);
    const report = fallback.reports(undefined)[0]!;
    expect(report.state).toBe('waiting');
    expect(report.sentence).toMatch(
      /“MAX-B”: it is near its limit.*“MAX-C”: it is not signed in.*“API”: it is billed per use/
    );
    await look(w, fallback, 24 * 60);
    expect(w.posts).toHaveLength(2);
  });

  it('moves to another provider when no plan of the same one qualifies, with a handoff for a new conversation', async () => {
    const w = world([employee('ada', 'max-a')], [reading('max-a'), reading('codex')]);
    w.nowhere.add('max-a');
    const fallback = new PlanFallback(ports(w));
    await look(w, fallback);
    expect(w.begun[0]!.input).toMatchObject({ toAccount: 'codex', targetMode: 'codex' });
    expect(w.begun[0]!.input.handoff).toMatch(/new conversation on another provider/);
  });
});

describe('plan fallback: a plan that refuses use, and a limit', () => {
  const wake = '❯ Reverie: new chat messages are waiting. Read them with reverie agent chat read.';
  const error403 = '  ⎿  API Error: 403 {"type":"error","error":{"type":"permission_error"}}';
  /** Two wakes that each failed at once on the provider's 403, then the composer. */
  const disabled = [wake, error403, wake, error403, '❯ '].join('\n');
  const quoted403 = [wake, '● The endpoint answers 403 Forbidden without the scope; I added it.', '❯ '].join('\n');

  it('moves only after the refusal was on every look for ten minutes', async () => {
    const w = world([employee('ada', 'max-a')], [reading('max-a'), reading('max-b')]);
    w.screens.set('ada', disabled);
    const fallback = new PlanFallback(ports(w));
    for (let i = 0; i < 9; i++) await look(w, fallback);
    expect(w.begun).toHaveLength(0);
    await look(w, fallback, 2);
    expect(w.begun).toHaveLength(1);
    expect(w.begun[0]!.input.handoff).toMatch(/403/);
  });

  it('never takes an agent’s own words for a refusal, and never moves a colleague for them', async () => {
    const w = world([employee('ada', 'max-a'), employee('bob', 'max-a')], [reading('max-a'), reading('max-b')]);
    w.screens.set('bob', quoted403);
    const fallback = new PlanFallback(ports(w));
    for (let i = 0; i < 30; i++) await look(w, fallback);
    expect(w.begun).toHaveLength(0);
    expect(w.posts).toHaveLength(0);
    expect(w.saved.marks).toEqual({});
  });

  it('never marks a plan for one failed turn, however long it stays on screen', async () => {
    const w = world([employee('ada', 'max-a')], [reading('max-a'), reading('max-b')]);
    w.screens.set('ada', [wake, error403, '❯ '].join('\n'));
    const fallback = new PlanFallback(ports(w));
    for (let i = 0; i < 60; i++) await look(w, fallback);
    expect(w.begun).toHaveLength(0);
    w.screens.set('ada', disabled);
    await look(w, fallback);
    expect(w.begun.map((row) => row.input.employeeId)).toEqual(['ada']);
  });

  it('moves only the employee whose own screen shows the refusal, never a colleague on the same plan', async () => {
    const w = world([employee('ada', 'max-a'), employee('bob', 'max-a')], [reading('max-a'), reading('max-b')]);
    w.screens.set('bob', disabled);
    const fallback = new PlanFallback(ports(w));
    for (let i = 0; i < 12; i++) await look(w, fallback);
    expect(w.begun.map((row) => row.input.employeeId)).toEqual(['bob']);
    finish(w);
    w.screens.set('bob', '❯ ');
    for (let i = 0; i < 180; i++) await look(w, fallback);
    expect(w.begun.map((row) => row.input.employeeId)).toEqual(['bob']);
    expect(fallback.reports(undefined).map((row) => row.employeeId)).toEqual(['bob']);
    await expect(
      fallback.requestPlanMove({ employeeId: 'ada', toAccount: 'max-b', reason: 'test', kind: 'away' })
    ).rejects.toThrow(/own screen does not show/);
  });

  it('never moves for a usage limit, which resets by itself', async () => {
    const w = world([employee('ada', 'max-a')], [reading('max-a'), reading('max-b')]);
    w.screens.set('ada', "You've hit your limit · resets 3pm (UTC)\n❯ ");
    const fallback = new PlanFallback(ports(w));
    for (let i = 0; i < 30; i++) await look(w, fallback);
    expect(w.begun).toHaveLength(0);
    expect(w.posts).toHaveLength(0);
  });

  it('does not take a refusal on one screen for the plan while another agent on it is served', async () => {
    const w = world([employee('ada', 'max-a'), employee('bob', 'max-a')], [reading('max-a'), reading('max-b')]);
    w.screens.set('ada', disabled);
    w.turns.set('bob', { turn: 'working' });
    const fallback = new PlanFallback(ports(w));
    for (let i = 0; i < 15; i++) await look(w, fallback);
    expect(w.begun).toHaveLength(0);
  });
});

describe('plan fallback: back to the employee’s own plan', () => {
  async function movedAway() {
    const w = world([employee('ada', 'max-a')], [reading('max-a'), reading('max-b')]);
    w.nowhere.add('max-a');
    const fallback = new PlanFallback(ports(w));
    await look(w, fallback);
    finish(w);
    w.nowhere.delete('max-a');
    await look(w, fallback);
    return { w, fallback };
  }

  it('records the original plan, and moves the employee back once the owner signed it in', async () => {
    const { w, fallback } = await movedAway();
    expect(fallback.placement('ada')).toMatchObject({ originalAccountId: 'max-a', movedTo: 'max-b' });
    expect(w.posts.at(-1)).toMatch(/The office moved Ada from “MAX-A” to “MAX-B”/);
    await look(w, fallback, 120);
    expect(w.begun).toHaveLength(1);
    expect(fallback.reports(undefined)[0]).toMatchObject({
      state: 'moved',
      needsOwner: expect.stringMatching(/MAX-A/),
    });
    w.ownerSignedInAt.set('max-a', w.now);
    await look(w, fallback);
    expect(w.begun).toHaveLength(2);
    expect(w.begun[1]!.input).toMatchObject({ fromAccount: 'max-b', toAccount: 'max-a', forceBusy: true });
    expect(w.begun[1]!.input.handoff).toMatch(/moved you back to your own plan “MAX-A”/);
    finish(w);
    await look(w, fallback);
    expect(fallback.placement('ada')).toBeUndefined();
    expect(w.posts.at(-1)).toMatch(/“MAX-A” can be used again: the office moved Ada back to it from “MAX-B”/);
  });

  it('leaves the employee where the owner put them when he moved them in between', async () => {
    const { w, fallback } = await movedAway();
    w.employees = [employee('ada', 'max-c')];
    w.plans.push(reading('max-c'));
    await look(w, fallback, 120);
    expect(fallback.placement('ada')).toBeUndefined();
    expect(w.audits.map((row) => row.action)).toContain('plan-fallback-forget');
    w.ownerSignedInAt.set('max-a', w.now);
    await look(w, fallback, 120);
    expect(w.begun).toHaveLength(1);
  });

  it('keeps the move and the way back across an office restart in the middle of the move', async () => {
    const w = world([employee('ada', 'max-a')], [reading('max-a'), reading('max-b')]);
    w.nowhere.add('max-a');
    const first = new PlanFallback(ports(w));
    await look(w, first);
    first.close();
    // A new office process: the move is still open, so nothing more is asked for.
    const second = new PlanFallback(ports(w));
    await look(w, second);
    await look(w, second, 120);
    expect(w.begun).toHaveLength(1);
    expect(second.inFlight()).toMatchObject({ employeeId: 'ada', toAccount: 'max-b' });
    finish(w);
    const third = new PlanFallback(ports(w));
    w.nowhere.delete('max-a');
    await look(w, third);
    expect(third.placement('ada')).toMatchObject({ originalAccountId: 'max-a', movedTo: 'max-b' });
  });

  it('remembers a move that failed, and passes over that plan for the employee', async () => {
    const w = world([employee('ada', 'max-a')], [reading('max-a'), reading('max-b')]);
    w.nowhere.add('max-a');
    const fallback = new PlanFallback(ports(w));
    await look(w, fallback);
    finish(w, 'failed');
    await look(w, fallback, 120);
    expect(w.begun).toHaveLength(1);
    expect(w.saved.failed.ada).toHaveProperty('max-b');
    expect(fallback.reports(undefined)[0]!.sentence).toMatch(/a move there failed recently/);
  });
});

describe('plan fallback: requestPlanMove for an appointed caller', () => {
  it('does not call the plan mover when its in-flight record cannot be saved', async () => {
    const w = world([employee('ada', 'max-a')], [reading('max-a'), reading('max-b')]);
    const fallback = new PlanFallback({
      ...ports(w),
      save: async () => { throw new Error('Store refused the write'); },
    });

    await expect(
      fallback.requestPlanMove({ employeeId: 'ada', toAccount: 'max-b', reason: 'a better plan' })
    ).rejects.toThrow('The office could not record the plan move');
    expect(w.begun).toEqual([]);
    expect(w.audits).toEqual([]);
  });

  it('waits for the current account-limit assessment before accepting a destination', async () => {
    const w = world([employee('ada', 'max-a')], [reading('max-a'), reading('max-b')]);
    const controller = new PlanFallback(ports(w));
    const requested = Promise.withResolvers<void>();
    const receipt = Promise.withResolvers<string>();
    const run = native.nativeRequest;
    let checkingLimits = false;
    let preflightWhileCheckingLimits = false;
    const request = vi.spyOn(native, 'nativeRequest').mockImplementation((path, args, input, max) => {
      if (args[0] !== '--plan-limits') {
        preflightWhileCheckingLimits ||= checkingLimits;
        return run(path, args, input, max);
      }
      checkingLimits = true;
      requested.resolve();
      return receipt.promise;
    });
    const tick = controller.tick();
    try {
      await requested.promise;
      const move = controller.requestPlanMove({
        employeeId: 'ada', toAccount: 'max-b', reason: 'test',
      }, ports(w).supervisor);
      const refused = expect(move).rejects.toThrow(/reached its weekly limit/);
      await new Promise<void>((resolve) => setImmediate(resolve));
      checkingLimits = false;
      receipt.resolve(JSON.stringify({
        limits: [['max-b', { source: 'screen', window: 'weekly', resetAt: START + HOUR }]],
        expiredScreens: [],
      }));
      await refused;
      expect(preflightWhileCheckingLimits).toBe(false);
      expect(w.begun).toHaveLength(0);
    } finally {
      receipt.resolve(JSON.stringify({ limits: [], expiredScreens: [] }));
      await tick;
      request.mockRestore();
    }
  });

  it('applies the same checks: a target without room, an employee out of the office, a second move in flight', async () => {
    const w = world(
      [employee('ada', 'max-a'), employee('bob', 'max-a', { inOffice: false }), employee('cy', 'max-a')],
      [reading('max-a'), reading('max-b'), reading('full', { weekly: 99 })]
    );
    const fallback = new PlanFallback(ports(w));
    const actor = ports(w).supervisor;
    await expect(
      fallback.requestPlanMove({ employeeId: 'ada', toAccount: 'full', reason: 'test' }, actor)
    ).rejects.toThrow(/near its limit/);
    await expect(
      fallback.requestPlanMove({ employeeId: 'bob', toAccount: 'max-b', reason: 'test' }, actor)
    ).rejects.toThrow(/out of the office/);
    await expect(
      fallback.requestPlanMove({ employeeId: 'ada', toAccount: 'max-b', reason: 'test', kind: 'away' }, actor)
    ).rejects.toThrow(/can be used/);
    expect(fallback.inFlight()).toBeUndefined();
    await fallback.requestPlanMove({ employeeId: 'ada', toAccount: 'max-b', reason: 'a better plan' }, actor);
    await expect(
      fallback.requestPlanMove({ employeeId: 'cy', toAccount: 'max-b', reason: 'test' }, actor)
    ).rejects.toThrow(/still in flight/);
    expect(w.begun).toHaveLength(1);
  });
});

describe('plan fallback: one move per employee an hour, whoever asks', () => {
  it('refuses an appointed caller’s second move of the same employee within the hour', async () => {
    const w = world([employee('ada', 'max-a'), employee('cy', 'max-a')], [reading('max-a'), reading('max-b')]);
    const fallback = new PlanFallback(ports(w));
    const actor = ports(w).supervisor;
    await fallback.requestPlanMove({ employeeId: 'ada', toAccount: 'max-b', reason: 'a better plan' }, actor);
    finish(w);
    await look(w, fallback, 10);
    expect(fallback.inFlight()).toBeUndefined();
    await expect(
      fallback.requestPlanMove({ employeeId: 'ada', toAccount: 'max-a', reason: 'back again' }, actor)
    ).rejects.toThrow(/at most once an hour/);
    // Another employee is not held by it.
    await fallback.requestPlanMove({ employeeId: 'cy', toAccount: 'max-b', reason: 'a better plan' }, actor);
    finish(w);
    await look(w, fallback, 51);
    await fallback.requestPlanMove({ employeeId: 'ada', toAccount: 'max-a', reason: 'back again' }, actor);
    expect(w.begun.map((row) => [row.input.employeeId, row.input.toAccount])).toEqual([
      ['ada', 'max-b'],
      ['cy', 'max-b'],
      ['ada', 'max-a'],
    ]);
  });
});

describe('plan fallback: the last read before a move it requested stops the old laptop', () => {
  it('holds the move once a turn started, and passes a move it did not request', async () => {
    const w = world([employee('ada', 'max-a')], [reading('max-a'), reading('max-b')]);
    const fallback = new PlanFallback(ports(w));
    const record = await fallback.requestPlanMove(
      { employeeId: 'ada', toAccount: 'max-b', reason: 'a better plan' },
      ports(w).supervisor
    );
    const stop = { id: record.id, employeeId: 'ada', oldSession: 's-ada' };
    expect(() => fallback.sourceStopFence(stop)).not.toThrow();
    w.turns.set('ada', { turn: 'working' });
    expect(() => fallback.sourceStopFence(stop)).toThrow(
      /held before the old laptop is stopped: the agent is in a turn/
    );
    w.turns.set('ada', { turn: 'idle', idleSince: w.now - 30_000 });
    expect(() => fallback.sourceStopFence(stop)).toThrow(/idle and silent for two minutes/);
    expect(w.audits.map((row) => row.action)).toContain('plan-fallback-move-held');
    // The owner's own forced move is not this office's: it passes unread.
    expect(() => fallback.sourceStopFence({ ...stop, id: 'owner-move' })).not.toThrow();
    w.now += 3 * MIN;
    expect(() => fallback.sourceStopFence(stop)).not.toThrow();
  });
});

describe('plan fallback: what it keeps and reads', () => {
  it('keeps its state private and refuses to replace an unrecognized document', async () => {
    const { mkdtemp, readFile, rm, writeFile, stat } = await import('node:fs/promises');
    const { tmpdir } = await import('node:os');
    const { join } = await import('node:path');
    const { PlanFallbackStore } = await import('../src/plan-fallback-store.js');
    const dir = await mkdtemp(join(tmpdir(), 'plan-fallback-'));
    try {
      const store = new PlanFallbackStore(join(dir, 'plan-fallback.json'));
      const state = {
        ...emptyPlanFallbackState(),
        placements: {
          ada: { originalAccountId: 'max-a', originalLabel: 'A', movedTo: 'max-b', movedToLabel: 'B', movedAt: START },
        },
      };
      await store.save(state);
      expect(store.load()).toEqual(state);
      expect((await stat(join(dir, 'plan-fallback.json'))).mode & 0o777).toBe(0o600);
      await writeFile(join(dir, 'plan-fallback.json'), '{"version":2}');
      expect(store.load()).toEqual(emptyPlanFallbackState());
      expect(store.readable()).toBe(false);
      await expect(store.save(state)).rejects.toThrow('STORE_CHANGED');
      expect(await readFile(join(dir, 'plan-fallback.json'), 'utf8')).toBe('{"version":2}');
    } finally {
      await rm(dir, { recursive: true, force: true });
    }
  });

  it('takes a sign-in of a plan only from the owner’s sign-in on the Plans page, never from a credential rewrite', async () => {
    const { mkdtemp, rm, writeFile } = await import('node:fs/promises');
    const { tmpdir } = await import('node:os');
    const { join } = await import('node:path');
    const { officePlanFallbackPorts } = await import('../src/plan-fallback-office.js');
    const dir = await mkdtemp(join(tmpdir(), 'plan-fallback-signin-'));
    try {
      // A token refresh rewrites the office's credential file just now.
      await writeFile(join(dir, '.credentials.json'), '{}');
      const signIn: { at?: number } = {};
      const office = officePlanFallbackPorts({
        company: { registeredEmployees: () => [], view: () => ({ settings: {} }) } as never,
        session: () => undefined,
        ready: () => true,
        plans: {
          rows: async () => ({ accounts: [] }),
          account: async () => ({ id: 'max-a', provider: 'anthropic', realDir: dir }) as never,
        },
        logins: { signedInAt: () => signIn.at },
        moves: { list: async () => [], get: async () => undefined, begin: async () => ({}) as never },
        supervisorExecutor: () => ({}) as never,
        busy: () => undefined,
        post: () => {},
        audit: () => {},
        load: () => emptyPlanFallbackState(),
        storeReadable: () => true,
        save: async () => {},
      });
      expect(office.ownerSignedInAt('max-a')).toBeUndefined();
      signIn.at = START;
      expect(office.ownerSignedInAt('max-a')).toBe(START);
    } finally {
      await rm(dir, { recursive: true, force: true });
    }
  });

  it('reads the owner’s sign-ins from the record the Rust Office writes, again on every call', async () => {
    const { chmod, mkdtemp, rm, writeFile } = await import('node:fs/promises');
    const { tmpdir } = await import('node:os');
    const { join } = await import('node:path');
    const { recordedPlanSignIns } = await import('../src/plan-fallback-office.js');
    const dir = await mkdtemp(join(tmpdir(), 'plan-sign-ins-'));
    try {
      await chmod(dir, 0o700);
      const logins = recordedPlanSignIns(dir);
      // No sign-in has finished yet: the Office has written nothing.
      expect(logins.signedInAt('max-a')).toBeUndefined();
      const record = (signedIn: Record<string, number>) =>
        writeFile(join(dir, 'plan-sign-ins.json'), JSON.stringify({ version: 1, signedIn }), { mode: 0o600 });
      await record({ 'max-a': START });
      expect(logins.signedInAt('max-a')).toBe(START);
      expect(logins.signedInAt('max-b')).toBeUndefined();
      await record({ 'max-a': START + HOUR, 'max-b': START });
      expect(logins.signedInAt('max-a')).toBe(START + HOUR);
      expect(logins.signedInAt('max-b')).toBe(START);
      // A record that cannot be read is no sign-in.
      await writeFile(join(dir, 'plan-sign-ins.json'), 'not a record', { mode: 0o600 });
      expect(logins.signedInAt('max-a')).toBeUndefined();
    } finally {
      await rm(dir, { recursive: true, force: true });
    }
  });

  it('counts usage only from a fresh reading, and needs all three switches', async () => {
    const { fallbackPlanReading, planFallbackGranted } = await import('../src/plan-fallback-office.js');
    const row = {
      id: 'max-a',
      label: 'A',
      provider: 'anthropic',
      signedIn: true,
      authState: 'signed-in',
      usageSource: 'history',
      usageStale: true,
      pace: { fiveHour: 10, weekly: 20 },
    } as unknown as Parameters<typeof fallbackPlanReading>[0];
    expect(fallbackPlanReading(row)).toMatchObject({ fiveHour: null, weekly: null, payPerUse: false, harness: true });
    expect(fallbackPlanReading({ ...row, usageSource: 'provider', usageStale: false })).toMatchObject({
      fiveHour: 10,
      weekly: 20,
    });
    expect(planFallbackGranted({})).toBe(true);
    expect(planFallbackGranted({ supervisorPlanFallback: false })).toBe(false);
    expect(planFallbackGranted({ supervisorAutoRepair: false })).toBe(false);
    expect(planFallbackGranted({ supervisorEnabled: false })).toBe(false);
  });
});

describe('plan fallback: the owner’s read', () => {
  it('shows each plan with why the rule would not choose it, to the signed-in owner only', async () => {
    const Fastify = (await import('fastify')).default;
    const { registerPlanFallbackRoutes } = await import('../src/web/routes/plan-fallback-routes.js');
    const w = world([employee('ada', 'max-a')], [reading('max-a'), reading('full', { fiveHour: 99 })]);
    const fallback = new PlanFallback(ports(w));
    let owner = false;
    const app = Fastify();
    registerPlanFallbackRoutes(
      app,
      () => owner,
      () => fallback,
      () => true
    );
    try {
      expect((await app.inject({ method: 'GET', url: '/api/plans/fallback' })).statusCode).toBe(403);
      owner = true;
      const body = (await app.inject({ method: 'GET', url: '/api/plans/fallback' })).json();
      expect(body.data.granted).toBe(true);
      expect(body.data.inFlight).toBeNull();
      expect(body.data.plans).toEqual([
        expect.objectContaining({ id: 'max-a', provider: 'anthropic', payPerUse: false, occupants: 1 }),
        expect.objectContaining({ id: 'full', notTarget: expect.stringMatching(/near its limit/) }),
      ]);
      expect(body.data.plans[0]).not.toHaveProperty('notTarget');
    } finally {
      await app.close();
    }
  });
});

describe('the money facts other readers ask for', () => {
  it('names a plan the list does not hold as unreadable, and keeps what other readers saw on screens', async () => {
    const w = world([employee('ada', 'max')], [reading('max')]);
    const fallback = new PlanFallback(ports(w));
    expect(await fallback.moneyFacts('max')).toEqual({ readable: true, payPerUse: false });
    expect(await fallback.moneyFacts('unknown')).toEqual({ readable: false, payPerUse: false });
    fallback.noteMoneyScreen('max', 'limit');
    fallback.noteMoneyScreen('max', 'extra-usage');
    expect(await fallback.moneyFacts('max')).toEqual({
      readable: true,
      payPerUse: false,
      extraUsageAt: w.now,
      limitAt: w.now,
    });
    w.now += HOUR - 1;
    fallback.noteMoneyScreen('max', 'extra-usage');
    expect((await fallback.moneyFacts('max')).extraUsageAt).toBe(START);
    w.now++;
    fallback.noteMoneyScreen('max', 'extra-usage');
    expect((await fallback.moneyFacts('max')).extraUsageAt).toBe(w.now);
  });

  it('treats paid usage history as unreadable when the native snapshot is held', async () => {
    const w = world([employee('ada', 'max')], [reading('max'), reading('max-b')]);
    const fallback = new PlanFallback({ ...ports(w), storeReadable: () => false });
    expect(await fallback.moneyFacts('max')).toEqual({ readable: false, payPerUse: false });
    await expect(
      fallback.requestPlanMove({ employeeId: 'ada', toAccount: 'max-b', reason: 'a better plan' })
    ).rejects.toThrow('The office cannot read its plan moves');
    expect(w.begun).toEqual([]);
  });
});

describe('plan fallback: usage readings that do not disqualify a plan with room', () => {
  it('reads a fresh reading with no five-hour window as an empty five-hour window, not as no reading', async () => {
    const { fallbackPlanReading } = await import('../src/plan-fallback-office.js');
    // The shape of a Claude plan nobody has used in the last five hours, as the office read it live.
    const row = {
      id: 'max-b',
      label: 'B',
      provider: 'anthropic',
      signedIn: true,
      authState: 'signed-in',
      usageSource: 'provider',
      usageStale: false,
      pace: { fiveHour: null, weekly: 10 },
    } as unknown as Parameters<typeof fallbackPlanReading>[0];
    expect(fallbackPlanReading(row)).toMatchObject({ fiveHour: 0, weekly: 10 });
    // No week either: no reading at all.
    expect(fallbackPlanReading({ ...row, pace: { ...row.pace, weekly: null } })).toMatchObject({
      fiveHour: null,
      weekly: null,
    });
    // A stale reading stays no reading.
    expect(fallbackPlanReading({ ...row, usageSource: 'statusline', usageStale: true })).toMatchObject({
      fiveHour: null,
      weekly: null,
    });
  });

  it('moves an employee off a plan signed in nowhere to an unread plan when no plan with a reading qualifies', async () => {
    const w = world(
      [employee('ada', 'max-a')],
      [
        reading('max-a', { signedIn: false }),
        reading('max-b', { fiveHour: null, weekly: null }),
        reading('max-c', { weekly: 95 }),
      ]
    );
    w.nowhere.add('max-a');
    const fallback = new PlanFallback(ports(w));
    await look(w, fallback);
    expect(w.begun.map((row) => row.input.toAccount)).toEqual(['max-b']);
  });

  it('takes a plan with a reading over an unread one', async () => {
    const w = world(
      [employee('ada', 'max-a')],
      [
        reading('max-a', { signedIn: false }),
        reading('max-b', { fiveHour: null, weekly: null }),
        reading('codex', { weekly: 30 }),
      ]
    );
    w.nowhere.add('max-a');
    const fallback = new PlanFallback(ports(w));
    await look(w, fallback);
    expect(w.begun.map((row) => row.input.toAccount)).toEqual(['codex']);
  });

  it('refuses an appointed caller’s choice of an unread plan: the last resort is the office’s own move only', async () => {
    const w = world([employee('ada', 'max-a')], [reading('max-a'), reading('max-b', { fiveHour: null, weekly: null })]);
    const fallback = new PlanFallback(ports(w));
    await look(w, fallback);
    await expect(
      fallback.requestPlanMove({ employeeId: 'ada', toAccount: 'max-b', reason: 'agent choice', kind: 'choice' })
    ).rejects.toThrow(/no recent usage reading/);
  });
});

describe('plan fallback: a plan at its usage limit', () => {
  const RESET = START + 86 * HOUR;
  const atLimit = (id: string, over: Partial<FallbackPlanReading> = {}) =>
    reading(id, { fiveHour: 0, weekly: 100, weeklyResetAt: RESET, ...over });
  /** Claude Code's weekly limit menu, as Burt's screen showed it. */
  const MENU = [
    '⏺ Working on the board item.',
    "  ⎿  You've hit your weekly limit · resets Dec 2, 9am (UTC)",
    ' What do you want to do?',
    ' ❯ 1. Stop and wait for limit to reset',
    '   2. Wait here, then continue automatically',
    '   3. Switch to usage credits',
    ' Enter to confirm · Esc to cancel',
  ].join('\n');
  const withCoordinators = (w: World, told: string[], over: Partial<PlanFallbackPorts> = {}): PlanFallbackPorts => ({
    ...ports(w),
    tellCoordinators: (_owner, text) => told.push(text),
    ...over,
  });

  it('moves everyone on it, one at a time between turns, to the plan with room, and tells the room and the coordinators once', async () => {
    const w = world([employee('ada', 'max-a'), employee('burt', 'max-a')], [atLimit('max-a'), reading('max-b')]);
    const told: string[] = [];
    const fallback = new PlanFallback(withCoordinators(w, told));
    await look(w, fallback);
    expect(w.begun).toHaveLength(1);
    expect(w.begun[0]!.input).toMatchObject({
      employeeId: 'ada',
      fromAccount: 'max-a',
      toAccount: 'max-b',
      forceBusy: true,
    });
    expect(w.begun[0]!.input.handoff).toMatch(
      /moved you from the plan “MAX-A” to “MAX-B”: “MAX-A” reached its weekly limit/
    );
    expect(w.begun[0]!.state.inFlight).toMatchObject({ kind: 'limit', originalAccountId: 'max-a' });
    expect(w.audits.map((row) => row.action)).toContain('plan-fallback-limit-move');
    expect(w.posts).toEqual([
      expect.stringMatching(
        /^The plan “MAX-A” reached its weekly limit, which resets 2026-11-30 23:00 UTC\. On it: Ada and Burt\. The office moves them one at a time/
      ),
    ]);
    expect(told).toEqual(w.posts);
    // Burt waits for the one move in flight, and is not someone the escalations would ask for help meanwhile.
    expect(fallback.reports(undefined).find((row) => row.employeeId === 'burt')).toMatchObject({ state: 'waiting' });
    expect(fallback.escalationReports(undefined)).toEqual([
      expect.objectContaining({ employeeId: 'burt', condition: 'move-in-progress', code: 'PLAN_LIMIT_NO_MOVE' }),
    ]);
    finish(w);
    await look(w, fallback);
    expect(w.posts.at(-1)).toMatch(/^The office moved Ada from “MAX-A” to “MAX-B”: “MAX-A” reached its weekly limit/);
    expect(w.begun.map((row) => row.input.employeeId)).toEqual(['ada', 'burt']);
    // Said once: the next looks repeat nothing.
    await look(w, fallback);
    expect(w.posts.filter((text) => text.startsWith('The plan “MAX-A”'))).toHaveLength(1);
  });

  it('reads the limit from the agent’s own screen when the plan has no reading, and types nothing into the menu', async () => {
    const w = world(
      [employee('burt', 'max-a')],
      [reading('max-a', { fiveHour: null, weekly: null }), reading('max-b', { weekly: 10, fiveHour: 0 })]
    );
    w.screens.set('burt', MENU);
    const fallback = new PlanFallback(ports(w));
    await look(w, fallback);
    expect(w.begun.map((row) => row.input.toAccount)).toEqual(['max-b']);
    expect((await fallback.planView()).find((row) => row.id === 'max-a')).toMatchObject({
      limit: { window: 'weekly', source: 'screen', resetAt: Date.UTC(2026, 11, 2, 9, 0) },
      notTarget: expect.stringMatching(/reached its weekly limit/),
    });
  });

  it('waits for a reset within half an hour, and for the agent between turns', async () => {
    const soon = world(
      [employee('ada', 'max-a')],
      [atLimit('max-a', { weeklyResetAt: START + 20 * MIN }), reading('max-b')]
    );
    const near = new PlanFallback(ports(soon));
    await look(soon, near);
    expect(soon.begun).toHaveLength(0);
    const busy = world([employee('ada', 'max-a')], [atLimit('max-a'), reading('max-b')]);
    busy.turns.set('ada', { turn: 'working' });
    const fallback = new PlanFallback(ports(busy));
    await look(busy, fallback);
    expect(busy.begun).toHaveLength(0);
    expect(fallback.reports(undefined)[0]!.sentence).toMatch(
      /The office moves them to “MAX-B”; it is waiting because the agent is in a turn/
    );
  });

  it('never moves anyone to a plan at its limit; with every plan used up only the owner is told, once, with the soonest reset', async () => {
    const w = world(
      [employee('ada', 'max-a')],
      [
        atLimit('max-a'),
        atLimit('max-b', { weeklyResetAt: START + 30 * HOUR }),
        atLimit('codex', { weeklyResetAt: RESET }),
      ]
    );
    const fallback = new PlanFallback(ports(w));
    await look(w, fallback);
    expect(w.begun).toHaveLength(0);
    expect(fallback.reports(undefined)[0]).toMatchObject({
      state: 'waiting',
      needsOwner: expect.stringMatching(/Sign in another plan/),
    });
    expect(w.posts).toEqual([expect.stringMatching(/Only you can sign in another plan or add one \(Plans\)/)]);
    expect(w.posts[0]).toMatch(/The soonest reset is “MAX-B” at 2026-11-28 15:00 UTC/);
    // Nothing for an agent to do: it is not escalated.
    expect(fallback.escalationReports(undefined)[0]).toMatchObject({ condition: 'move-in-progress' });
    expect(fallback.escalationReports(undefined)[0]).not.toHaveProperty('needsHuman');
  });

  it('asks an agent to look into it once the office’s own move failed and no other plan qualifies', async () => {
    const w = world([employee('ada', 'max-a')], [atLimit('max-a'), reading('max-b')]);
    const fallback = new PlanFallback(ports(w));
    await look(w, fallback);
    finish(w, 'failed', false);
    await look(w, fallback);
    expect(w.audits.map((row) => row.action)).toContain('plan-fallback-move-failed');
    expect(w.begun).toHaveLength(1);
    expect(fallback.escalationReports(undefined)).toEqual([
      expect.objectContaining({
        employeeId: 'ada',
        sessionId: 's-ada',
        condition: 'unknown',
        code: 'PLAN_LIMIT_NO_MOVE',
        needsHuman: expect.stringMatching(/Choose a plan with room/),
      }),
    ]);
    expect(fallback.reports(undefined)[0]).not.toHaveProperty('needsOwner');
  });

  it('moves nobody while the owner’s standing grant for limit moves is off, and asks nobody', async () => {
    const w = world([employee('ada', 'max-a')], [atLimit('max-a'), reading('max-b')]);
    const fallback = new PlanFallback({ ...ports(w), granted: (_owner, grant) => grant !== 'limit' });
    await look(w, fallback);
    expect(w.begun).toHaveLength(0);
    expect(w.posts[0]).toMatch(/supervisorPlanLimitMove .* is off, so the office moves nobody/);
    expect(fallback.escalationReports(undefined)[0]).toMatchObject({ condition: 'move-in-progress' });
    await expect(
      fallback.requestPlanMove({ employeeId: 'ada', toAccount: 'max-b', reason: 'test', kind: 'limit' })
    ).rejects.toThrow(/supervisorPlanLimitMove/);
  });

  it('refuses a limit move off a plan that has room', async () => {
    const w = world([employee('ada', 'max-a')], [reading('max-a'), reading('max-b')]);
    const fallback = new PlanFallback(ports(w));
    await look(w, fallback);
    await expect(
      fallback.requestPlanMove({ employeeId: 'ada', toAccount: 'max-b', reason: 'test', kind: 'limit' })
    ).rejects.toThrow(/has not reached a usage limit/);
  });

  it('moves them back once their own plan has room again', async () => {
    const w = world([employee('ada', 'max-a')], [atLimit('max-a'), reading('max-b')]);
    const fallback = new PlanFallback(ports(w));
    await look(w, fallback);
    finish(w);
    await look(w, fallback);
    expect(fallback.placement('ada')).toMatchObject({ originalAccountId: 'max-a', movedTo: 'max-b', cause: 'limit' });
    // Still at its limit: no move back.
    await look(w, fallback, 90);
    expect(w.begun).toHaveLength(1);
    w.plans = [reading('max-a', { weekly: 2, fiveHour: 0 }), reading('max-b')];
    // The plans are read again within two minutes.
    await look(w, fallback, 2);
    expect(w.begun).toHaveLength(2);
    expect(w.begun[1]!.input).toMatchObject({ fromAccount: 'max-b', toAccount: 'max-a' });
    expect(w.begun[1]!.input.handoff).toMatch(/^Your own plan “MAX-A” has room again: the office moved you back to it/);
    finish(w);
    await look(w, fallback);
    expect(w.posts.at(-1)).toMatch(/The plan “MAX-A” has room again: the office moved Ada back to it from “MAX-B”/);
    expect(fallback.placement('ada')).toBeUndefined();
  });
});

describe('the escalations read an employee on a plan at its limit', () => {
  it('replaces a healthy supervisor report and keeps a laptop problem', async () => {
    const { withPlanLimitReports } = await import('../src/plan-fallback-limits.js');
    const base = { sessionId: 's', sessionGeneration: 1, sentence: 'x', checkedAt: START };
    const limit = { ...base, employeeId: 'ada', condition: 'unknown' as const, code: 'PLAN_LIMIT_NO_MOVE' };
    expect(
      withPlanLimitReports(
        [
          { ...base, employeeId: 'ada', condition: 'healthy' },
          { ...base, employeeId: 'burt', condition: 'viewer-lost' },
        ],
        [limit, { ...limit, employeeId: 'burt' }, { ...limit, employeeId: 'cleo' }]
      ).map((row) => [row.employeeId, row.condition])
    ).toEqual([
      ['ada', 'unknown'],
      ['burt', 'viewer-lost'],
      ['cleo', 'unknown'],
    ]);
  });
});

describe('the standing grant and the record of a limit move', () => {
  it('needs supervisorPlanLimitMove beside the plan fallback grant, both on when absent', async () => {
    const { planMoveGranted } = await import('../src/plan-fallback-office.js');
    expect(planMoveGranted({}, 'limit')).toBe(true);
    expect(planMoveGranted({ supervisorPlanLimitMove: false }, 'limit')).toBe(false);
    expect(planMoveGranted({ supervisorPlanLimitMove: false })).toBe(true);
    expect(planMoveGranted({ supervisorPlanFallback: false }, 'limit')).toBe(false);
    expect(planMoveGranted({ supervisorAutoRepair: false }, 'limit')).toBe(false);
    expect(planMoveGranted({}, 'rebalance')).toBe(true);
    expect(planMoveGranted({ supervisorPlanRebalance: false }, 'rebalance')).toBe(false);
    expect(planMoveGranted({ supervisorPlanRebalance: false }, 'limit')).toBe(true);
    expect(planMoveGranted({ supervisorPlanFallback: false }, 'rebalance')).toBe(false);
  });

  it('keeps a limit move in flight and the way back across a restart', async () => {
    const { mkdtemp, rm } = await import('node:fs/promises');
    const { tmpdir } = await import('node:os');
    const { join } = await import('node:path');
    const { PlanFallbackStore } = await import('../src/plan-fallback-store.js');
    const dir = await mkdtemp(join(tmpdir(), 'plan-limit-store-'));
    try {
      const store = new PlanFallbackStore(join(dir, 'plan-fallback.json'));
      const state = {
        ...emptyPlanFallbackState(),
        placements: {
          ada: {
            originalAccountId: 'a',
            originalLabel: 'A',
            movedTo: 'b',
            movedToLabel: 'B',
            movedAt: START,
            cause: 'limit' as const,
          },
        },
        inFlight: {
          moveId: 'm1',
          employeeId: 'burt',
          kind: 'limit' as const,
          actor: 'office supervisor',
          fromAccount: 'a',
          fromLabel: 'A',
          toAccount: 'b',
          toLabel: 'B',
          originalAccountId: 'a',
          originalLabel: 'A',
          reason: 'at its limit',
          at: START,
        },
        notices: { 'limit:a': { since: START, at: START } },
      };
      await store.save(state);
      expect(new PlanFallbackStore(join(dir, 'plan-fallback.json')).load()).toEqual(state);
    } finally {
      await rm(dir, { recursive: true, force: true });
    }
  });
});

describe('plan fallback: ahead of a limit', () => {
  // 70 % used at 0.9 points an hour with 60 hours to go: out after 33 hours. Two of three must leave.
  const busy = (id: string, over: Partial<FallbackPlanReading> = {}) =>
    reading(id, { fiveHour: 0, weekly: 70, weeklyPerHour: 0.9, weeklyResetAt: START + 60 * HOUR, ...over });
  const roomy = (id: string, over: Partial<FallbackPlanReading> = {}) =>
    reading(id, { fiveHour: 0, weekly: 10, weeklyPerHour: 0, weeklyResetAt: START + 100 * HOUR, ...over });
  const three = () => [
    employee('ada', 'max-a', { coordinator: true }),
    employee('burt', 'max-a'),
    employee('cleo', 'max-a'),
  ];
  const idleSince = (w: World, minutes: Record<string, number>) => {
    for (const [id, ago] of Object.entries(minutes)) w.turns.set(id, { turn: 'idle', idleSince: w.now - ago * MIN });
  };

  it('moves just enough employees, least disruption first, to a plan of the same provider, and says so in advance', async () => {
    const w = world(three(), [busy('max-a'), roomy('max-b')]);
    idleSince(w, { ada: 90, burt: 30, cleo: 60 });
    const told: string[] = [];
    const fallback = new PlanFallback({ ...ports(w), tellCoordinators: (_o, text) => told.push(text) });
    await look(w, fallback);
    expect(w.begun.map((row) => [row.input.employeeId, row.input.toAccount])).toEqual([['cleo', 'max-b']]);
    expect(w.begun[0]!.state.inFlight).toMatchObject({ kind: 'rebalance' });
    expect(w.begun[0]!.input.handoff).toMatch(
      /“MAX-A” is on course to reach its weekly limit around .*Your conversation continues/
    );
    expect(w.audits.map((row) => row.action)).toContain('plan-fallback-rebalance-move');
    expect(w.posts).toEqual([
      expect.stringMatching(
        /^The plan “MAX-A” is on course to reach its weekly limit around 2026-11-28 18:21 UTC, about 27 hours before it resets .*\(3 on it, about 0\.9 points an hour, 70 % used\)\. The office moves 2 of them/
      ),
    ]);
    expect(told).toEqual(w.posts);
    const view = (await fallback.planView()).find((row) => row.id === 'max-a');
    expect(view).toMatchObject({
      forecast: { weekly: { projected: 124 }, short: { window: 'weekly' } },
      spread: { need: 2, moved: 1 },
    });
    finish(w);
    await look(w, fallback);
    expect(fallback.placement('cleo')).toMatchObject({
      cause: 'rebalance',
      movedFrom: 'max-a',
      originalAccountId: 'max-a',
    });
    expect(w.posts.at(-1)).toMatch(/^The office moved Cleo from “MAX-A” to “MAX-B” ahead of its limit/);
    expect(w.begun.map((row) => row.input.employeeId)).toEqual(['cleo', 'burt']);
    finish(w);
    // Enough have left: the coordinator stays, and the rate is let settle.
    await look(w, fallback);
    await look(w, fallback, 30);
    expect(w.begun).toHaveLength(2);
    expect(w.posts.filter((text) => /^The plan “MAX-A” is on course/.test(text))).toHaveLength(1);
  });

  it('never moves anyone ahead of a limit to another provider, and says that no plan has room', async () => {
    const w = world(three(), [busy('max-a'), roomy('codex')]);
    const fallback = new PlanFallback(ports(w));
    await look(w, fallback);
    expect(w.begun).toHaveLength(0);
    expect(w.posts).toEqual([
      expect.stringMatching(/No plan of the same provider has room .* once the limit is reached/),
    ]);
  });

  it('passes over a target that would itself run out with them', async () => {
    const w = world(three(), [busy('max-a'), roomy('max-b', { weekly: 60, weeklyPerHour: 0.5 })]);
    const fallback = new PlanFallback(ports(w));
    await look(w, fallback);
    expect(w.begun).toHaveLength(0);
  });

  it('leaves alone an employee someone else moved onto the plan this week', async () => {
    const w = world(three(), [busy('max-a'), roomy('max-b')]);
    idleSince(w, { ada: 90, burt: 30, cleo: 60 });
    w.records.set('owner-move', {
      id: 'owner-move',
      employeeId: 'cleo',
      name: 'cleo',
      oldSession: 's-old',
      fromAccount: 'max-b',
      toAccount: 'max-a',
      phase: 'completed',
      at: w.now - 24 * HOUR,
    });
    const fallback = new PlanFallback(ports(w));
    await look(w, fallback);
    expect(w.begun.map((row) => row.input.employeeId)).toEqual(['burt']);
  });

  it('moves nobody ahead of a limit while supervisorPlanRebalance is off', async () => {
    const w = world(three(), [busy('max-a'), roomy('max-b')]);
    const fallback = new PlanFallback({ ...ports(w), granted: (_owner, grant) => grant !== 'rebalance' });
    await look(w, fallback);
    expect(w.begun).toHaveLength(0);
    expect(w.posts).toEqual([expect.stringMatching(/supervisorPlanRebalance is off/)]);
  });

  it('moves them back once the plans have settled and their own plan has room for them', async () => {
    // All of max-a's rate moves with Burt: max-b, with 10 % used and the same 60 hours to go, keeps room for it.
    const target = roomy('max-b', { weeklyResetAt: START + 60 * HOUR });
    const w = world([employee('burt', 'max-a')], [busy('max-a'), target]);
    const fallback = new PlanFallback(ports(w));
    await look(w, fallback);
    finish(w);
    await look(w, fallback);
    expect(fallback.placement('burt')).toMatchObject({ cause: 'rebalance' });
    // The week of max-a now lasts: still no move back until the six hours have passed.
    w.plans = [busy('max-a', { weeklyPerHour: 0.1 }), target];
    await look(w, fallback, 3 * 60);
    expect(w.begun).toHaveLength(1);
    expect(fallback.reports(undefined)[0]!.sentence).toMatch(/lets the plans settle until/);
    await look(w, fallback, 3 * 60 + 1);
    expect(w.begun.map((row) => row.input.toAccount)).toEqual(['max-b', 'max-a']);
    expect(w.begun[1]!.input.handoff).toMatch(/^Your own plan “MAX-A” has room again/);
  });

  it('reads the Plans page’s rate for the week, the average one included', async () => {
    const { fallbackPlanReading } = await import('../src/plan-fallback-office.js');
    const row = {
      id: 'max-a',
      label: 'A',
      provider: 'anthropic',
      signedIn: true,
      authState: 'signed-in',
      usageSource: 'provider',
      usageStale: false,
      pace: { fiveHour: 10, fiveHourReset: START + HOUR, weekly: 40, weekReset: START + 50 * HOUR, burnPerHour: 0.7 },
    } as unknown as Parameters<typeof fallbackPlanReading>[0];
    expect(fallbackPlanReading(row)).toMatchObject({
      weeklyPerHour: 0.7,
      weeklyResetAt: START + 50 * HOUR,
      fiveHourResetAt: START + HOUR,
    });
    const average = {
      ...row,
      pace: { ...row.pace, burnPerHour: null, burnBasis: 'average', projected: 90, hoursToReset: 50 },
    };
    expect(fallbackPlanReading(average as typeof row).weeklyPerHour).toBe(1);
  });
});

describe('plan fallback: ahead of a limit, the target counts those already sent there', () => {
  it('stops sending employees to a plan once those sent lately would bring it near its limit', async () => {
    // 70 % at 0.9 an hour, 60 hours to go, four on it: three must leave, 0.225 points an hour each.
    const from = reading('max-a', { fiveHour: 0, weekly: 70, weeklyPerHour: 0.9, weeklyResetAt: START + 60 * HOUR });
    // 70 % used: one share takes it to about 84 %, two to about 97 %.
    const to = reading('max-b', { fiveHour: 0, weekly: 70, weeklyPerHour: 0, weeklyResetAt: START + 60 * HOUR });
    const w = world(
      ['ada', 'burt', 'cleo', 'dora'].map((id) => employee(id, 'max-a')),
      [from, to]
    );
    const fallback = new PlanFallback(ports(w));
    await look(w, fallback);
    expect(w.begun).toHaveLength(1);
    finish(w);
    await look(w, fallback);
    await look(w, fallback, 5);
    expect(w.begun).toHaveLength(1);
  });
});

describe('plan fallback: a plan at its usage limit, over hours', () => {
  const atLimit = (id: string, resetIn = 86) =>
    reading(id, { fiveHour: 0, weekly: 100, weeklyResetAt: START + resetIn * HOUR });

  it('never escalates while only the owner can add room, however long it lasts', async () => {
    const w = world([employee('ada', 'max-a')], [atLimit('max-a'), atLimit('max-b', 30)]);
    const fallback = new PlanFallback(ports(w));
    await look(w, fallback);
    await look(w, fallback, 3 * 60);
    expect(fallback.escalationReports(undefined)[0]).toMatchObject({ condition: 'move-in-progress' });
    expect(fallback.escalationReports(undefined)[0]).not.toHaveProperty('needsHuman');
  });

  it('escalates an employee the office has not moved off a plan at its limit for two hours', async () => {
    const w = world([employee('ada', 'max-a')], [atLimit('max-a'), reading('max-b')]);
    w.turns.set('ada', { turn: 'working' });
    const fallback = new PlanFallback(ports(w));
    await look(w, fallback);
    expect(fallback.escalationReports(undefined)[0]).toMatchObject({ condition: 'move-in-progress' });
    await look(w, fallback, 2 * 60);
    expect(fallback.escalationReports(undefined)[0]).toMatchObject({ condition: 'unknown', since: START + MIN });
  });
});

describe('plan fallback: ahead of a limit, those moved off a plan at its limit count too', () => {
  it('counts an employee the office moved to the target off a limit as one more share there', async () => {
    const limit = reading('max-c', { fiveHour: 0, weekly: 100, weeklyResetAt: START + 86 * HOUR });
    // One share (0.3 an hour for 60 hours) takes max-b from 60 % to 78 %; two would take it to 96 %.
    const from = reading('max-a', { fiveHour: 0, weekly: 70, weeklyPerHour: 0.9, weeklyResetAt: START + 60 * HOUR });
    const to = reading('max-b', { fiveHour: 0, weekly: 60, weeklyPerHour: 0, weeklyResetAt: START + 60 * HOUR });
    const w = world(
      [employee('ada', 'max-a'), employee('burt', 'max-a'), employee('cleo', 'max-a'), employee('dora', 'max-c')],
      [from, to, limit]
    );
    const fallback = new PlanFallback(ports(w));
    await look(w, fallback);
    expect(w.begun.map((row) => [row.input.employeeId, row.input.toAccount])).toEqual([['dora', 'max-b']]);
    finish(w);
    await look(w, fallback);
    await look(w, fallback, 5);
    expect(w.begun).toHaveLength(1);
  });
});
