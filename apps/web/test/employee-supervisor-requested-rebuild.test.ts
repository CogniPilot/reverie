/**
 * A rebuild an escalation agent asks for (supervisor-escalation.ts) is the supervisor's own step, taken at the start
 * of its next pass and under every bound the ladder keeps.
 */
import { describe, expect, it } from 'vitest';
import {
  EmployeeSupervisor,
  type EmployeeSupervisorPorts,
  type SupervisedEmployee,
  type SupervisorActionResult,
  type SupervisorAuditEntry,
} from '../src/employee-supervisor.js';
import type {
  SupervisorHistory,
  SupervisorObservation,
  SupervisorOtherWork,
  SupervisorProviderPresence,
} from '../src/employee-supervisor-policy.js';

const MINUTE = 60_000;

function world() {
  const employee: SupervisedEmployee = {
    id: 'a',
    name: 'A',
    owner: undefined,
    sessionId: 'session-a',
    sessionGeneration: 1,
    desiredRunning: true,
    onVacation: false,
    bindingMigration: false,
  };
  let glance: Omit<SupervisorObservation, 'move' | 'planSignedIn'> = {
    employeeId: 'a',
    name: 'A',
    desiredRunning: true,
    onVacation: false,
    bindingMigration: false,
    boxed: true,
    session: {
      available: true,
      runtimeHealth: 'healthy',
      // What an escalation is opened for: the office terminal lost its laptop.
      viewerHealth: 'disconnected',
      providerHealth: 'healthy',
      // The pane idle and silent since the start: the agent is between turns.
      turn: 'idle',
      idleSince: 1,
    },
    laptop: {
      record: { phase: 'ready', version: 2, operationId: 'op-a' },
      bound: true,
      policyApproved: true,
      restoration: { state: 'attached' },
      templateOnRecord: true,
      poolAlive: true,
    },
  };
  const state = {
    now: 10 * MINUTE,
    flags: { enabled: true, autoRepair: true },
    acts: [] as Array<{ action: string; proved: readonly string[] }>,
    audits: [] as SupervisorAuditEntry[],
    stored: new Map<string, SupervisorHistory>(),
    respond: async (): Promise<SupervisorActionResult> => ({ outcome: 'done', detail: 'rebuilt op-b' }),
    provider: 'running' as SupervisorProviderPresence,
    otherWork: false as SupervisorOtherWork['otherWork'],
    move: undefined as SupervisorObservation['move'],
  };
  const ports: EmployeeSupervisorPorts = {
    now: () => state.now,
    ready: () => true,
    employees: () => [employee],
    flags: () => state.flags,
    glance: () => glance,
    openMove: async () => state.move,
    readLaptop: async () => ({ state: 'ready', phase: 'ready', allowedActions: ['observe'] }),
    readSource: async () => 'running',
    readProvider: async () => state.provider,
    readOtherWork: async () => ({ otherWork: state.otherWork, processes: 0, at: state.now }),
    actions: {
      'rebuild-laptop': async (_employee, guard, _move, proved = []) => {
        guard();
        state.acts.push({ action: 'rebuild-laptop', proved });
        return state.respond();
      },
    },
    load: () => new Map(state.stored),
    save: async (histories) => {
      state.stored = new Map(histories);
    },
    audit: (entry) => void state.audits.push(entry),
    log: () => {},
  };
  const supervisor = new EmployeeSupervisor(ports, undefined, {
    actionsPerTick: 2,
    startupGraceMs: 0,
    actionWaitMs: 50,
    idleReadMs: 0,
    limitsCheckMs: 10 * MINUTE,
  });
  const tick = async (minutes = 0.5) => {
    state.now += minutes * MINUTE;
    await supervisor.tick();
  };
  const session = (over: Partial<SupervisorObservation['session']>) => {
    glance = { ...glance, session: { ...glance.session, ...over } };
  };
  return { state, supervisor, tick, session };
}

describe('a rebuild an escalation agent asked for', () => {
  it('waits for the next pass, proves only that the agent is between turns, and is counted like the ladder’s own', async () => {
    const w = world();
    await w.tick();
    const asked = w.supervisor.requestRebuild('a');
    expect(w.state.acts).toEqual([]);
    await w.tick();
    expect(await asked).toEqual({ outcome: 'done', detail: 'rebuilt op-b' });
    expect(w.state.acts).toEqual([{ action: 'rebuild-laptop', proved: ['agent-between-turns'] }]);
    const history = w.state.stored.get('a')!;
    expect(history.rebuilds).toHaveLength(1);
    expect(history.occupiedRebuildAt).toBe(w.state.now);
    expect(w.state.audits.map((row) => row.action)).toEqual(['supervisor_rebuild_laptop']);
  });

  it('keeps the limit of one an hour across the office and two a day per laptop', async () => {
    const w = world();
    await w.tick();
    const first = w.supervisor.requestRebuild('a');
    await w.tick();
    await first;
    const second = w.supervisor.requestRebuild('a');
    await w.tick(10);
    expect(await second).toMatchObject({ outcome: 'busy', detail: expect.stringContaining('one rebuild an hour') });
    const third = w.supervisor.requestRebuild('a');
    await w.tick(60);
    expect(await third).toMatchObject({ outcome: 'done' });
    const fourth = w.supervisor.requestRebuild('a');
    await w.tick(61);
    expect(await fourth).toMatchObject({ outcome: 'busy', detail: expect.stringContaining('daily limit') });
    expect(w.state.acts).toHaveLength(2);
  });

  it("gives the attempt back when the step finds a turn running, and keeps the owner's switch for repairs", async () => {
    const w = world();
    await w.tick();
    w.state.respond = async () => ({ outcome: 'busy', detail: 'a turn is in progress' });
    const busy = w.supervisor.requestRebuild('a');
    await w.tick();
    expect(await busy).toMatchObject({ outcome: 'busy' });
    expect(w.state.stored.get('a')?.occupiedRebuildAt).toBeUndefined();
    w.state.flags = { enabled: true, autoRepair: false };
    const off = w.supervisor.requestRebuild('a');
    await w.tick();
    expect(await off).toMatchObject({ outcome: 'busy', detail: 'The office supervisor was switched off' });
    expect(w.state.acts).toHaveLength(1);
  });

  it('refuses an employee who is not on the books and answers every request when it stops', async () => {
    const w = world();
    await w.tick();
    const unknown = w.supervisor.requestRebuild('zz');
    await w.tick();
    expect(await unknown).toMatchObject({ outcome: 'refused' });
    const pending = w.supervisor.requestRebuild('a');
    w.supervisor.close();
    expect(await pending).toMatchObject({ outcome: 'busy', detail: 'the office supervisor has stopped' });
  });
});

describe('a requested rebuild keeps every rule of the ladder’s own rebuild', () => {
  it('waits four hours for work the agent left running in the background, from when it was first seen', async () => {
    const w = world();
    await w.tick();
    w.session({ background: true });
    const first = w.supervisor.requestRebuild('a');
    await w.tick();
    expect(await first).toMatchObject({ outcome: 'busy', detail: 'the work the agent left running to finish' });
    const later = w.supervisor.requestRebuild('a');
    await w.tick(3 * 60);
    expect(await later).toMatchObject({ outcome: 'busy', detail: 'the work the agent left running to finish' });
    const due = w.supervisor.requestRebuild('a');
    await w.tick(61);
    expect(await due).toMatchObject({ outcome: 'done' });
    expect(w.state.acts).toHaveLength(1);
  });

  it('gives work the read inside the laptop found beside the agent the same time', async () => {
    const w = world();
    await w.tick();
    w.state.otherWork = true;
    const asked = w.supervisor.requestRebuild('a');
    await w.tick();
    expect(await asked).toMatchObject({ outcome: 'busy', detail: 'the work the agent left running to finish' });
    w.state.otherWork = 'unknown';
    const unknown = w.supervisor.requestRebuild('a');
    await w.tick(60);
    expect(await unknown).toMatchObject({ outcome: 'busy', detail: 'the work the agent left running to finish' });
    expect(w.state.acts).toEqual([]);
  });

  it('refuses a pane that printed a moment ago, a turn, an unread pane, a move, and an empty laptop', async () => {
    const w = world();
    await w.tick();
    const cases: Array<[() => void, RegExp]> = [
      [() => w.session({ idleSince: w.state.now }), /quiet a little longer/],
      [() => w.session({ turn: 'working', idleSince: undefined }), /current turn to end/],
      [() => w.session({ turn: 'unknown', idleSince: undefined }), /terminal/],
      [
        () => {
          w.session({ turn: 'idle', idleSince: 1 });
          w.state.move = { id: 'm', phase: 'waiting', docker: true, busy: false, allowedActions: [] };
        },
        /plan move owns/,
      ],
      [
        () => {
          w.state.move = undefined;
          w.state.provider = 'exited';
        },
        /empty laptop itself/,
      ],
    ];
    for (const [arrange, why] of cases) {
      arrange();
      const asked = w.supervisor.requestRebuild('a');
      await w.tick();
      expect(await asked).toMatchObject({ outcome: 'busy', detail: expect.stringMatching(why) });
    }
    expect(w.state.acts).toEqual([]);
  });
});

describe('a requested rebuild of an employee who is healthy again', () => {
  it('is refused, and nothing is rebuilt', async () => {
    const w = world();
    await w.tick();
    w.session({ viewerHealth: 'connected' });
    await w.tick();
    const asked = w.supervisor.requestRebuild('a');
    await w.tick();
    expect(await asked).toEqual({ outcome: 'refused', detail: 'the employee is healthy again; nothing was rebuilt' });
    expect(w.state.acts).toEqual([]);
  });
});
