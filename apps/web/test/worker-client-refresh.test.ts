/**
 * A laptop whose reverie client cannot follow the office's own is rebuilt by the supervisor onto the office's laptop
 * image, between the agent's turns and only while nothing else runs there (worker-client-refresh.ts).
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
} from '../src/employee-supervisor-policy.js';
import { WorkerClientFollowers } from '../src/worker-client-followers.js';
import * as fs from 'node:fs';
import { join } from 'node:path';
import { tmpdir } from 'node:os';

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
      viewerHealth: 'healthy',
      providerHealth: 'healthy',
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
    behind: true,
    acts: [] as Array<{ action: string; proved: readonly string[] }>,
    audits: [] as SupervisorAuditEntry[],
    logs: [] as string[],
    stored: new Map<string, SupervisorHistory>(),
    respond: async (): Promise<SupervisorActionResult> => ({ outcome: 'done', detail: 'rebuilt op-b' }),
    otherWork: false as SupervisorOtherWork['otherWork'],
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
    readOtherWork: async () => ({ otherWork: state.otherWork, processes: 0, at: state.now }),
    clientBehind: () => state.behind,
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
    log: (line) => void state.logs.push(line),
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

describe('a laptop whose reverie client cannot follow the office', () => {
  it('is rebuilt once the employee has been healthy ten minutes, between turns, with the reason proved', async () => {
    const w = world();
    await w.tick();
    expect(w.state.acts).toEqual([]);
    await w.tick(5);
    expect(w.state.acts).toEqual([]);
    await w.tick(6);
    expect(w.state.acts).toEqual([{ action: 'rebuild-laptop', proved: ['agent-between-turns', 'client-behind'] }]);
    const history = w.state.stored.get('a')!;
    expect(history.rebuilds).toHaveLength(1);
    expect(history.occupiedRebuildAt).toBe(w.state.now);
    expect(w.state.audits).toEqual([
      expect.objectContaining({
        action: 'supervisor_rebuild_laptop',
        detail: expect.objectContaining({
          condition: 'healthy',
          outcome: 'done',
          proved: ['agent-between-turns', 'client-behind'],
        }),
      }),
    ]);
    // Rebuilt onto the office's image, the laptop's client follows: nothing more is done.
    w.state.behind = false;
    await w.tick(120);
    expect(w.state.acts).toHaveLength(1);
  });

  it('waits out a turn and never takes a pane it does not read for idle', async () => {
    const w = world();
    await w.tick();
    w.session({ turn: 'working' });
    await w.tick(11);
    await w.tick(11);
    w.session({ turn: 'unknown' });
    await w.tick(11);
    expect(w.state.acts).toEqual([]);
    expect(w.state.logs.some((line) => line.includes("rebuild for the laptop's client waits"))).toBe(true);
    w.session({ turn: 'idle', idleSince: w.state.now });
    await w.tick(11);
    expect(w.state.acts).toHaveLength(1);
  });

  it('never discards work left running, however long it runs, and goes ahead once there is none', async () => {
    const w = world();
    await w.tick();
    w.session({ background: true });
    for (let hour = 0; hour < 6; hour++) await w.tick(60);
    w.session({ background: undefined });
    for (const other of [true, 'unknown'] as const) {
      w.state.otherWork = other;
      await w.tick(60);
    }
    expect(w.state.acts).toEqual([]);
    w.state.otherWork = false;
    await w.tick(11);
    expect(w.state.acts).toHaveLength(1);
  });

  it('keeps the limits of every rebuild: one an hour across the office and two a day per laptop', async () => {
    const w = world();
    await w.tick();
    await w.tick(11);
    expect(w.state.acts).toHaveLength(1);
    // The step said done, yet the laptop's client still cannot follow (as after a rebuild that kept the old image).
    await w.tick(11);
    expect(w.state.acts).toHaveLength(1);
    await w.tick(61);
    expect(w.state.acts).toHaveLength(2);
    for (let look = 0; look < 12; look++) await w.tick(61);
    expect(w.state.acts).toHaveLength(2);
  });

  it("is not made while the owner's switch for repairs is off, nor for a laptop whose client follows", async () => {
    const off = world();
    off.state.flags = { enabled: true, autoRepair: false };
    await off.tick();
    await off.tick(30);
    const follows = world();
    follows.state.behind = false;
    await follows.tick();
    await follows.tick(30);
    expect([...off.state.acts, ...follows.state.acts]).toEqual([]);
  });

  it("is not made while the owner has held it with supervisorClientRefresh, though repairs are on", async () => {
    const held = world();
    held.state.flags = { enabled: true, autoRepair: true, clientRefresh: false };
    await held.tick();
    await held.tick(30);
    expect(held.state.acts).toEqual([]);
  });

  it('is not made for an employee who has a problem; the repair steps see to that first', async () => {
    const w = world();
    // The office terminal lost its laptop: the ladder reconnects it.
    w.session({ viewerHealth: 'disconnected' });
    await w.tick();
    await w.tick(30);
    expect(w.state.acts.filter((act) => act.proved.includes('client-behind'))).toEqual([]);
  });

  it('is given back when the step finds a turn started, and tried again at a later look', async () => {
    const w = world();
    await w.tick();
    w.state.respond = async () => ({ outcome: 'busy', detail: 'a turn is in progress' });
    await w.tick(11);
    expect(w.state.acts).toHaveLength(1);
    expect(w.state.stored.get('a')?.occupiedRebuildAt).toBeUndefined();
    w.state.respond = async () => ({ outcome: 'done', detail: 'rebuilt op-c' });
    await w.tick(11);
    await w.tick(11);
    expect(w.state.acts).toHaveLength(2);
  });
});

describe('the clients that follow the office', () => {
  const dir = () => fs.mkdtempSync(join(tmpdir(), 'client-followers-'));

  it('are every client an office that serves its own has carried, kept across office updates', () => {
    const root = dir();
    const file = join(root, 'worker-client-followers.json');
    const first = WorkerClientFollowers.open(file, '1'.repeat(64));
    expect(first.follows('1'.repeat(64))).toBe(true);
    expect(first.follows('0'.repeat(64))).toBe(false);
    const next = WorkerClientFollowers.open(file, '2'.repeat(64));
    expect([next.follows('1'.repeat(64)), next.follows('2'.repeat(64)), next.follows('0'.repeat(64))]).toEqual([
      true,
      true,
      false,
    ]);
    expect(JSON.parse(fs.readFileSync(file, 'utf8')).digests).toEqual(['1'.repeat(64), '2'.repeat(64)]);
    fs.rmSync(root, { recursive: true, force: true });
  });

  it("know only the office's own client when the file cannot be read, and say so", () => {
    const root = dir();
    const file = join(root, 'worker-client-followers.json');
    fs.writeFileSync(file, '{not json');
    const lines: string[] = [];
    const followers = WorkerClientFollowers.open(file, '3'.repeat(64), (line) => lines.push(line));
    expect(followers.follows('3'.repeat(64))).toBe(true);
    expect(followers.follows('1'.repeat(64))).toBe(false);
    expect(lines).toEqual([expect.stringMatching(/could not be read/)]);
    fs.rmSync(root, { recursive: true, force: true });
  });
});
