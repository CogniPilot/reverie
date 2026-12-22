/**
 * The handoff a closed plan move still owes its employee: the real private move journal, the real record of typed
 * handoffs and the real supervisor ports, with a recording terminal. No Engine, no provider, nothing live.
 */
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import fs from 'node:fs';
import { mkdtemp, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { getCli } from '../src/config/cli-registry/registry.js';
import { dockerPlanMaximumStates } from './helpers/docker-plan-capacity.js';
import { DockerPlanMoveJournalState, dockerPlanMoveHandoffDigest } from '../src/docker-plan-move-data.js';
import { officeSupervisorPorts, type OfficeSupervisorDeps } from '../src/employee-supervisor-office.js';
import { classifyEmployee, type SupervisorObservation } from '../src/employee-supervisor-policy.js';
import { PlanMoveHandoffStore } from '../src/plan-move-handoff-store.js';
import { PlanMoveOwedHandoffs, type OwedHandoffSession } from '../src/plan-move-owed-handoff.js';
import { PlanMoveStore } from '../src/plan-move-store.js';
import { PlanMoves, type PlanMovePort } from '../src/plan-move.js';
import { dockerPlanJournalFixture } from './helpers/docker-plan-move-fixture.js';

let directory: string;
beforeEach(async () => {
  directory = await mkdtemp(join(tmpdir(), 'plan-owed-handoff-'));
});
afterEach(async () => {
  await rm(directory, { recursive: true, force: true });
});

type Reached = 'unpublished' | 'published' | 'typing' | 'submitted';
/**
 * A held laptop move over the real journal, stopped where `reached` says: before it switched the employee, after
 * the switch with no handoff, in the middle of typing the handoff, or with the handoff confirmed.
 */
async function heldMove(reached: Reached) {
  const fx = dockerPlanJournalFixture();
  const store = new PlanMoveStore(join(directory, 'moves.json'));
  await store.save([fx.record]);
  await store.dockerPublish(fx.record.id, fx.state, fx.closed, () => {});
  // Recording native state only, as the journal suites do: no Engine effect.
  const maximum = dockerPlanMaximumStates(fx.closed.seed, fx.closed.epoch)[1]!;
  const digest = dockerPlanMoveHandoffDigest(fx.closed.seed.handoff);
  const at = (handoff: unknown) =>
    DockerPlanMoveJournalState.parse({
      ...maximum,
      sourceStop: fx.closed.sourceStop,
      sourceReader: undefined,
      companyPublication: reached === 'unpublished' ? undefined : maximum.companyPublication,
      handoff,
    });
  // The journal takes a handoff only in its own order: nothing, then issued, then submitted.
  const steps = [
    at(undefined),
    ...(reached === 'typing' || reached === 'submitted' ? [at({ phase: 'issued', digest })] : []),
    ...(reached === 'submitted' ? [at({ phase: 'submitted', digest })] : []),
  ];
  let state = fx.closed;
  for (const next of steps) {
    await store.dockerPublish(fx.record.id, state, next, () => {});
    state = next;
  }
  const port = {
    load: () => store.load(),
    save: (records) => store.save(records),
    dockerJournal: {
      record: (id: string) => store.dockerRecord(id),
      abandonOwner: (...args: Parameters<PlanMoveStore['abandonOwnerDockerMove']>) =>
        store.abandonOwnerDockerMove(...args),
    },
  } as unknown as PlanMovePort;
  const moves = new PlanMoves(port);
  const employee = { id: fx.record.employeeId, owner: fx.record.owner, sessionId: state.seed.target.sessionId };
  const close = () => moves.abandonHeldDockerMove(fx.record.id, employee.id, employee.owner);
  /** The same move as it stands once it completed: the employee arrived on the new session. The journal is read
   * as it is and only the move's own row is marked completed, at `at`. */
  const complete = async (at = Date.now() + 60_000) => {
    const rows = await store.load();
    for (const row of rows) if (row.id === fx.record.id) Object.assign(row, { phase: 'completed', at });
    return new PlanMoves({ load: async () => structuredClone(rows), save: async () => {} } as unknown as PlanMovePort);
  };
  return { fx, state, moves, employee, close, complete, text: state.seed.handoff, digest };
}

/** A terminal at an idle, empty Claude composer. It records what is typed into it. */
function terminal() {
  const mark = getCli('claude')!.capabilities.composerReadyMark!;
  const state = { idle: true, working: false, pid: 7 as number | null, typed: [] as string[], confirm: true };
  const session: OwedHandoffSession = {
    mode: 'claude',
    get pid() {
      return state.pid;
    },
    paneDialog: null,
    get isWorking() {
      return state.working;
    },
    terminalBuffer: `ready\n${mark}\n`,
    muxName: 'synthetic',
    captureInputAdmission: (caller) => () => !caller || caller(),
    composerProvablyIdle: () => state.idle,
    writeViaMux: async (text, options) => {
      if (options.admitted && !options.admitted()) return false;
      state.typed.push(text);
      if (state.confirm) options.onOutcome('submitted');
      return true;
    },
  };
  return { session, state };
}

function handoffs(moves: PlanMoves, session: OwedHandoffSession | undefined, clock = { now: Date.now() + 1 }) {
  const file = join(directory, 'plan-move-handoffs.json');
  const store = new PlanMoveHandoffStore(file, () => clock.now);
  const service = new PlanMoveOwedHandoffs({ moves, store, session: () => session, now: () => clock.now });
  const receipt = () => JSON.parse(fs.readFileSync(file, 'utf8')).moves as Record<
    string, { phase: 'issued' | 'delivered'; digest: string }
  >;
  return { file, store, service, clock, receipt };
}
const yes = () => true;

describe('what a closed move owes', () => {
  it('preserves the digest of the exact body and Enter used by existing handoff receipts', () => {
    expect(dockerPlanMoveHandoffDigest('resume\r\nwork')).toBe(
      'dca6886be1ef262fa1bfeb38ece31608f428e74faad8324c0ce8d90cf88dac9a'
    );
  });

  it('names the handoff of a move that completed without typing it', async () => {
    const m = await heldMove('published');
    // A held move owes nothing yet: it may still type its handoff itself.
    expect(await m.moves.owedHandoffs(m.employee.owner)).toEqual([]);
    const at = Date.now() + 5,
      completed = await m.complete(at);
    expect(await completed.owedHandoffs(m.employee.owner)).toEqual([
      {
        moveId: m.fx.record.id,
        employeeId: m.employee.id,
        sessionId: m.employee.sessionId,
        text: m.text,
        typed: false,
        closedAt: at,
      },
    ]);
    expect(await completed.owedHandoffs('someone-else')).toEqual([]);
  });
  it('names none for a move closed without completing, even one that switched the employee', async () => {
    for (const reached of ['published', 'typing'] as const) {
      await rm(join(directory, 'moves.json'), { force: true });
      await rm(join(directory, 'moves.json.lock'), { force: true });
      const m = await heldMove(reached);
      expect(await m.close()).toMatchObject({ phase: 'failed' });
      expect(await m.moves.owedHandoffs(m.employee.owner), reached).toEqual([]);
    }
  });
  it('names none for a move that never switched the employee, or whose handoff is confirmed', async () => {
    for (const reached of ['unpublished', 'submitted'] as const) {
      await rm(join(directory, 'moves.json'), { force: true });
      await rm(join(directory, 'moves.json.lock'), { force: true });
      const m = await heldMove(reached);
      await m.close();
      expect(await m.moves.owedHandoffs(m.employee.owner), reached).toEqual([]);
      expect((await m.moves.get(m.fx.record.id, m.employee.owner))!.handoffState).toBe(
        reached === 'submitted' ? 'delivered' : undefined
      );
    }
  });
  it('says so when the move itself had begun to type the handoff', async () => {
    const m = await heldMove('typing');
    expect(await (await m.complete()).owedHandoffs(m.employee.owner)).toMatchObject([{ typed: true }]);
  });
});

describe('typing the handoff a completed move owes', () => {
  it('types exactly the move’s text once, with issued on record before the first byte, and then owes nothing', async () => {
    const m = await heldMove('published');
    const t = terminal();
    expect(await handoffs(m.moves, t.session).service.owed(m.employee)).toBeUndefined();
    const completed = await m.complete(Date.now() + 10),
      h = handoffs(completed, t.session);
    expect(await h.service.owed(m.employee)).toEqual({ moveId: m.fx.record.id, state: 'owed' });
    const write = t.session.writeViaMux;
    let onRecord: unknown;
    t.session.writeViaMux = async (text, options) => {
      onRecord = h.receipt()[m.fx.record.id]?.phase;
      return write(text, options);
    };
    expect(await h.service.deliver(m.employee, m.fx.record.id, yes)).toEqual({
      outcome: 'done',
      detail: 'handoff delivered ' + m.fx.record.id,
    });
    expect(onRecord).toBe('issued');
    expect(t.state.typed).toEqual([m.text + '\r']);
    expect(h.receipt()[m.fx.record.id]).toMatchObject({ phase: 'delivered', digest: m.digest });
    // Nothing is owed any more, in this office process or the next, and a repeat types nothing.
    expect(await h.service.owed(m.employee)).toBeUndefined();
    const later = handoffs(await m.complete(Date.now() + 10), t.session);
    expect(await later.service.owed(m.employee)).toBeUndefined();
    expect(await h.service.deliver(m.employee, m.fx.record.id, yes)).toMatchObject({ outcome: 'refused' });
    expect(t.state.typed).toHaveLength(1);
  });

  it('types nothing while the agent is not idle at an empty composer, and records nothing', async () => {
    const m = await heldMove('published');
    const t = terminal();
    const moves = await m.complete();
    const h = handoffs(moves, t.session);
    const attempt = () => h.service.deliver(m.employee, m.fx.record.id, yes);
    t.state.idle = false;
    expect(await attempt()).toMatchObject({ outcome: 'busy' });
    t.state.idle = true;
    t.state.working = true;
    expect(await attempt()).toMatchObject({ outcome: 'busy' });
    t.state.working = false;
    t.state.pid = null;
    expect(await attempt()).toMatchObject({ outcome: 'busy' });
    t.state.pid = 7;
    // The caller's guard no longer holds: the terminal admits no input.
    expect(await h.service.deliver(m.employee, m.fx.record.id, () => false)).toMatchObject({ outcome: 'busy' });
    // No terminal at all.
    expect(await handoffs(moves, undefined).service.deliver(m.employee, m.fx.record.id, yes)).toMatchObject({
      outcome: 'busy',
    });
    expect(t.state.typed).toEqual([]);
    expect(h.receipt()).toEqual({});
    expect(await h.service.owed(m.employee)).toEqual({ moveId: m.fx.record.id, state: 'owed' });
    expect(await attempt()).toMatchObject({ outcome: 'done' });
  });

  it('never types a handoff twice: one that was typed and not confirmed stays unconfirmed', async () => {
    const m = await heldMove('published');
    const t = terminal();
    const moves = await m.complete();
    const h = handoffs(moves, t.session);
    const submit = vi.fn(async () => {
      throw new Error('Recovery instruction submission was not confirmed');
    });
    const service = new PlanMoveOwedHandoffs({ moves, store: h.store, session: () => t.session, submit });
    expect(await service.deliver(m.employee, m.fx.record.id, yes)).toMatchObject({ outcome: 'failed' });
    expect(h.receipt()[m.fx.record.id]).toMatchObject({ phase: 'issued' });
    expect(await service.owed(m.employee)).toEqual({ moveId: m.fx.record.id, state: 'unconfirmed' });
    // Asked again, by this process or a later one: refused before the terminal is touched.
    expect(await service.deliver(m.employee, m.fx.record.id, yes)).toMatchObject({ outcome: 'refused' });
    expect(await h.service.deliver(m.employee, m.fx.record.id, yes)).toMatchObject({ outcome: 'refused' });
    expect(submit).toHaveBeenCalledTimes(1);
    expect(t.state.typed).toEqual([]);
  });

  it('never types a handoff the move itself had begun to type', async () => {
    const m = await heldMove('typing');
    const t = terminal();
    const moves = await m.complete();
    const h = handoffs(moves, t.session);
    expect(await h.service.owed(m.employee)).toEqual({ moveId: m.fx.record.id, state: 'unconfirmed' });
    expect(await h.service.deliver(m.employee, m.fx.record.id, yes)).toMatchObject({ outcome: 'refused' });
    expect(t.state.typed).toEqual([]);
  });

  it('holds an issued handoff when the selected terminal changes during dispatch', async () => {
    const m = await heldMove('published');
    const original = terminal();
    const replacement = terminal();
    const moves = await m.complete();
    const h = handoffs(moves, original.session);
    let selected = original.session;
    const write = original.session.writeViaMux;
    original.session.writeViaMux = async (text, options) => {
      selected = replacement.session;
      return write(text, options);
    };
    const service = new PlanMoveOwedHandoffs({ moves, store: h.store, session: () => selected });
    expect(await service.deliver(m.employee, m.fx.record.id, yes)).toMatchObject({ outcome: 'failed' });
    expect(h.receipt()[m.fx.record.id]?.phase).toBe('issued');
    expect(await service.deliver(m.employee, m.fx.record.id, yes)).toMatchObject({ outcome: 'refused' });
    expect(original.state.typed).toEqual([]);
    expect(replacement.state.typed).toEqual([]);
  });

  it('types nothing for a move that was closed before the office kept the record', async () => {
    // The move was closed by hand long ago. A new version of the office starts and finds its journal.
    const m = await heldMove('published');
    const at = Date.now() + 5,
      moves = await m.complete(at);
    const t = terminal();
    const h = handoffs(moves, t.session, { now: at + 60_000 });
    expect(await h.service.owed(m.employee)).toBeUndefined();
    expect(await h.service.deliver(m.employee, m.fx.record.id, yes)).toMatchObject({ outcome: 'refused' });
    expect(t.state.typed).toEqual([]);
  });

  it('types nothing into a session the employee has left, or when the record cannot be read', async () => {
    const m = await heldMove('published');
    const t = terminal();
    const moves = await m.complete();
    const h = handoffs(moves, t.session);
    const moved = { ...m.employee, sessionId: 'another-session' };
    expect(await h.service.owed(moved)).toBeUndefined();
    expect(await h.service.deliver(moved, m.fx.record.id, yes)).toMatchObject({ outcome: 'refused' });
    expect(await h.service.owed({ ...m.employee, id: 'someone-else' })).toBeUndefined();
    // The record is damaged: what was typed is not known, so nothing is typed and that is what is said.
    fs.writeFileSync(h.file, 'not json');
    expect(await h.service.owed(m.employee)).toEqual({ moveId: m.fx.record.id, state: 'unconfirmed' });
    expect(await h.service.deliver(m.employee, m.fx.record.id, yes)).toMatchObject({ outcome: 'refused' });
    expect(t.state.typed).toEqual([]);
  });
});

describe('an employee is never left on a new session without its handoff, and never called healthy meanwhile', () => {
  /** The supervisor's real ports over the real journal and the real handoff record. */
  function office(
    m: Awaited<ReturnType<typeof heldMove>>,
    session: OwedHandoffSession,
    withHandoffs = true,
    // The operation the employee's laptop record carries: by default the one the move started from.
    operationId = m.state.seed.source.record.request.operationId
  ) {
    const h = handoffs(m.moves, session);
    const row = {
      id: m.employee.id,
      name: 'Stan',
      owner: m.employee.owner,
      sessionId: m.employee.sessionId,
      sessionGeneration: 2,
      desiredRunning: true,
      onVacation: false,
    };
    const calls: string[] = [];
    const ports = officeSupervisorPorts({
      company: {
        registeredEmployees: () => [row],
        view: () => ({ settings: {} }),
        employeeRecoveryAvailable: () => true,
        store: { publicationUnconfirmed: false },
      },
      session: () => ({ pid: 7, status: 'idle', runtimeHealth: 'healthy', isWorking: false }),
      ready: () => true,
      laptops: {
        glance: () => ({
          record: { phase: 'ready', version: 3, operationId },
          bound: true,
          policyApproved: true,
          templateOnRecord: true,
        }),
        flightActive: () => false,
      },
      restorations: () => [{ employeeId: row.id, state: 'attached' }],
      ownerStopPending: () => false,
      moves: m.moves,
      ...(withHandoffs ? { handoffs: h.service } : {}),
      moveExecutor: () => {
        calls.push('executor');
        return {};
      },
      planSignedIn: async () => true,
      wake: async () => ({ awakened: [], skipped: [] }),
      load: () => new Map(),
      save: async () => {},
      audit: () => {},
      log: () => {},
    } as unknown as OfficeSupervisorDeps);
    const employee = ports.employees()[0]!;
    const seen = async (): Promise<SupervisorObservation> => {
      const move = await ports.openMove(employee);
      return { ...ports.glance(employee), ...(move ? { move } : {}) };
    };
    return { ports, employee, seen, calls, h };
  }
  const pass = () => {};

  it('closes a move that switched the employee without owing or typing its handoff afterwards', async () => {
    const m = await heldMove('published');
    const t = terminal();
    const o = office(m, t.session);
    const held = (await o.ports.openMove(o.employee))!;
    expect(held).toMatchObject({ phase: 'recovery-required', docker: true });
    expect(await o.ports.actions['abandon-move']!(o.employee, pass, held)).toMatchObject({ outcome: 'done' });
    // Closed without completing: nothing is owed, nothing is continued, nothing is typed.
    const after = await o.seen();
    expect(after.move).toBeUndefined();
    expect(classifyEmployee(after)).toMatchObject({ condition: 'healthy' });
    expect(await o.ports.actions['continue-move']!(o.employee, pass, { ...held, phase: 'handoff-owed' } as never)).toMatchObject({
      outcome: 'refused',
    });
    expect(t.state.typed).toEqual([]);
    expect(o.calls).toEqual([]);
  });

  it('closes such a move even where the office has no way to type a handoff', async () => {
    const m = await heldMove('published');
    const t = terminal();
    const o = office(m, t.session, false);
    const held = (await o.ports.openMove(o.employee))!;
    expect(await o.ports.actions['abandon-move']!(o.employee, pass, held)).toMatchObject({ outcome: 'done' });
    expect(await m.moves.get(m.fx.record.id, m.employee.owner)).toMatchObject({ phase: 'failed' });
  });

  it('closes, and never continues, a move that a later laptop operation overtook', async () => {
    const m = await heldMove('published');
    const t = terminal();
    expect((await office(m, t.session).ports.openMove(office(m, t.session).employee))!.allowedActions).toContain(
      'continue-original'
    );
    // A rebuild made the laptop record the employee now has: its operation is neither the move's source nor its work.
    const o = office(m, t.session, true, '70000000-0000-4000-8000-000000000077');
    const held = (await o.ports.openMove(o.employee))!;
    expect(held.allowedActions).toEqual(['abandon']);
    expect(await o.ports.actions['continue-move']!(o.employee, pass, held)).toMatchObject({
      outcome: 'refused',
      detail: "a later laptop operation replaced the move's laptop",
    });
    expect(o.calls).toEqual([]);
    expect(await o.ports.actions['abandon-move']!(o.employee, pass, held)).toMatchObject({ outcome: 'done' });
  });

  it('closes a move that never switched the employee without owing anything', async () => {
    const m = await heldMove('unpublished');
    const t = terminal();
    const o = office(m, t.session, false);
    // The employee is still on the session they came from.
    const employee = { ...o.employee, sessionId: m.fx.record.oldSession };
    expect(await o.ports.actions['abandon-move']!(employee, pass, (await o.ports.openMove(o.employee))!)).toMatchObject(
      {
        outcome: 'done',
      }
    );
    expect(await office(m, t.session).ports.openMove(o.employee)).toBeUndefined();
  });

  it('says that a handoff of unknown outcome is not known, and has no step for it', async () => {
    const m = await heldMove('typing');
    const t = terminal();
    const o = office({ ...m, moves: await m.complete() }, t.session);
    const seen = await o.seen();
    expect(seen.move).toMatchObject({ phase: 'handoff-unconfirmed' });
    expect(classifyEmployee(seen).sentence).toMatch(
      /nothing confirmed that it was submitted\. It is never typed twice\.$/
    );
    expect(t.state.typed).toEqual([]);
  });
});
