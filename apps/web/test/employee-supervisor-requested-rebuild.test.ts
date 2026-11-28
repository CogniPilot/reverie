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
import type { SupervisorHistory, SupervisorObservation } from '../src/employee-supervisor-policy.js';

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
  const glance: Omit<SupervisorObservation, 'move' | 'planSignedIn'> = {
    employeeId: 'a',
    name: 'A',
    desiredRunning: true,
    onVacation: false,
    bindingMigration: false,
    boxed: true,
    session: { available: true, runtimeHealth: 'healthy', viewerHealth: 'connected', providerHealth: 'healthy' },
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
  };
  const ports: EmployeeSupervisorPorts = {
    now: () => state.now,
    ready: () => true,
    employees: () => [employee],
    flags: () => state.flags,
    glance: () => glance,
    openMove: async () => undefined,
    readLaptop: async () => ({ state: 'ready', phase: 'ready', allowedActions: ['observe'] }),
    readSource: async () => 'running',
    readProvider: async () => 'running',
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
  return { state, supervisor, tick };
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
