/** Coordinator/real private-file tests with an explicitly recording actor.
 * These tests never claim real Engine, account or paid-provider acceptance. */
import { afterEach, describe, it, expect, vi } from 'vitest';
import fs from 'node:fs/promises';
import { existsSync } from 'node:fs';
import { join } from 'node:path';
import { tmpdir } from 'node:os';
import { PlanMoves, PlanMoveAccountSnapshotChanged, PlanMoveComposerNotReady, PlanMoveError, type PlanMovePort, type PlanMoveInput } from '../src/plan-move.js';
import { PlanMoveStore, dockerPlanMoveNotIssuedOf } from '../src/plan-move-store.js';
import type { PlanMoveDockerActor, PlanMoveDockerJournal } from '../src/plan-move-docker.js';
import { dockerPlanJournalFixture } from './helpers/docker-plan-move-fixture.js';
import { DockerEmployeeContinuationError } from '../src/docker-employee-continuation.js';
import { dockerPlanMoveFailureMessage } from '../src/plan-move-docker-runner.js';
import { planMoveErrorCode } from '../src/plan-move-error-code.js';
import { ChatroomDelivery, type DeliverySession } from '../src/chatroom-delivery.js';
import { dockerPlanMaximumStates } from './helpers/docker-plan-capacity.js';
import { dockerPlanMoveHandoffDigest } from '../src/docker-plan-move-data.js';
const roots: string[] = [];
const DURABLE_SETTLEMENT_MS = 20_000;
afterEach(async () => {
  for (const root of roots.splice(0)) await fs.rm(root, { recursive: true, force: true, maxRetries: 2 });
});
async function fixture(forceBusy = false) {
  const root = await fs.mkdtemp(join(tmpdir(), 'native-move-coordinator-'));
  roots.push(root);
  await fs.chmod(root, 0o700);
  const f = dockerPlanJournalFixture(),
    store = new PlanMoveStore(join(root, 'moves.json'));
  const input: PlanMoveInput = {
    id: f.record.id,
    employeeId: f.record.employeeId,
    sessionId: f.record.oldSession,
    fromAccount: f.record.fromAccount,
    toAccount: f.record.toAccount,
    forceBusy,
    handoff: f.state.seed.handoff,
  };
  let authorized = true,
    retained: PlanMoveDockerJournal | undefined;
  let beforeHandoff: (() => Promise<void>) | undefined;
  const actor: PlanMoveDockerActor = {
    current: vi.fn(() => {
      if (!authorized) throw Error('permission revoked');
    }),
    snapshot: vi.fn(async () => ({
      backend: 'docker' as const,
      sessionId: input.sessionId,
      sessionGeneration: 1,
      name: f.record.name,
      account: input.fromAccount,
      working: forceBusy,
    })),
    reserve: vi.fn(async (_input, _owner, requestDigest) => ({ ...f.state.seed, forceBusy, requestDigest })),
    idle: vi.fn(async () => {}),
    prepare: vi.fn(async (_record, journal) => {
      retained = journal;
      journal.current();
      const durable = await store.dockerRecord(input.id);
      expect(durable.newSession).toBe(f.targetSid);
      expect(durable.dockerSettlementBudget).toBeDefined();
    }),
    stopSource: vi.fn(async (_record, journal) => {
      const before = journal.read();
      await journal.publish(before, { ...before, sourceStop: { ...f.closed.sourceStop!, epoch: journal.epoch } });
    }),
    start: vi.fn(async (_record, journal) => {
      const before = journal.read(),
        maximum = dockerPlanMaximumStates(before.seed, before.epoch)[1]!;
      // Recording native state only; actual effects belong to the separate
      // Engine acceptance suite, never these synthetic descriptor values.
      await journal.publish(before, {
        ...maximum,
        sourceStop: before.sourceStop,
        sourceReader: undefined,
        companyPublication: undefined,
        handoff: undefined,
      });
    }),
    verify: vi.fn(async (_record, journal) => () => {
      journal.current();
    }),
    finalize: vi.fn(async (_record, journal) => {
      let before = journal.read();
      await journal.publish(before, { ...before, companyPublication: { phase: 'issued', digest: 'a'.repeat(64) } });
      before = journal.read();
      await journal.publish(before, { ...before, companyPublication: { phase: 'published', digest: 'a'.repeat(64) } });
      await beforeHandoff?.();
      before = journal.read();
      await journal.publish(before, {
        ...before,
        handoff: { phase: 'issued', digest: dockerPlanMoveHandoffDigest(before.seed.handoff) },
      });
      before = journal.read();
      await journal.publish(before, { ...before, handoff: { ...before.handoff!, phase: 'submitted' } });
    }),
    inspectForContinuation: vi.fn(async () => ({ recording: true })),
    requireContinuation: vi.fn(() => {}),
  };
  const unexpected = () => {
    throw Error('legacy effect forbidden');
  };
  const port: PlanMovePort = {
    load: () => store.load(),
    save: (records) => store.save(records),
    dockerJournal: {
      reserve: (...args) => store.dockerReserve(...args),
      readCurrent: (...args) => store.dockerReadCurrent(...args),
      record: (id) => store.dockerRecord(id),
      current: (...args) => store.dockerCurrent(...args),
      publish: (...args) => store.dockerPublish(...args),
      claim: (...args) => store.dockerClaim(...args),
      phase: (...args) => store.dockerPhase(...args),
    },
    dockerReplacement: actor,
    snapshot: actor.snapshot,
    idle: vi.fn(unexpected),
    create: vi.fn(unexpected),
    start: vi.fn(unexpected),
    ready: vi.fn(unexpected),
    beforeStop: vi.fn(unexpected),
    binding: () => input.sessionId,
    exists: () => true,
    rebind: vi.fn(unexpected),
    stop: vi.fn(unexpected),
    audit: vi.fn(async () => {}),
  };
  const moves = new PlanMoves(port);
  const settled = async () => {
    // The positive composer case includes a real one-second read interval,
    // followed by several durable file acknowledgements on shared CI storage.
    const deadline = performance.now() + DURABLE_SETTLEMENT_MS;
    while (performance.now() < deadline) {
      const value = await moves.get(input.id, f.record.owner);
      if (
        value &&
        (value.phase === 'completed' || value.phase === 'failed' || value.allowedActions?.includes('continue-original'))
      )
        return value;
      await new Promise((resolve) => setTimeout(resolve, 10));
    }
    throw Error('coordinator did not settle');
  };
  return {
    input,
    store,
    moves,
    port,
    actor,
    settled,
    view: () => retained!,
    revoke: () => {
      authorized = false;
    },
    owner: f.record.owner,
    beforeHandoff: (wait: () => Promise<void>) => { beforeHandoff = wait; },
  };
}
describe('native plan coordinator with recording actor and actual protected journal', () => {
  it('holds only the published target automation until its original handoff is confirmed', async () => {
    const f = await fixture();
    let release!: () => void;
    const gate = new Promise<void>((resolve) => { release = resolve; });
    let entered = false;
    f.beforeHandoff(async () => { entered = true; await gate; });
    try {
      await f.moves.begin(f.input, f.owner);
      await vi.waitFor(() => expect(entered).toBe(true), { timeout: DURABLE_SETTLEMENT_MS });
      const target = (await f.moves.get(f.input.id, f.owner))!.newSession!;
      expect(await f.moves.automaticInputHeld(target)).toBe(true);
      expect(await f.moves.automaticInputHeld('another-session')).toBe(false);
      expect(await f.moves.get(f.input.id, f.owner)).not.toHaveProperty('automaticInputHeld');
      expect((await f.store.load())[0]).not.toHaveProperty('automaticInputHeld');
      const writes: string[] = [];
      const session: DeliverySession = {
        id: target, name: 'Synthetic target', mode: 'claude', pid: 42, isWorking: false,
        composerProvablyIdle: () => true,
        canAcceptChatInput: () => true,
        writeViaMux: async (text, options) => {
          writes.push(text);
          options?.onOutcome?.('submitted');
          return true;
        },
      };
      const chat = new ChatroomDelivery({
        getSession: (id) => id === target ? session : undefined,
        handoffPending: (id) => f.moves.automaticInputHeld(id),
      });
      chat.enqueue(target, { id: 'room', name: 'Synthetic room' }, 'Preserved queued notification', { messageId: 'message' });
      expect(await chat.flush(target)).toBe(false);
      expect(writes).toEqual([]);
      release();
      expect((await f.settled()).phase).toBe('completed');
      expect(await f.moves.automaticInputHeld(target)).toBe(false);
      expect(await chat.flush(target)).toBe(true);
      expect(writes).toHaveLength(1);
      expect(f.actor.start).toHaveBeenCalledTimes(1);
      expect(f.actor.finalize).toHaveBeenCalledTimes(1);
    } finally {
      release();
      await f.settled();
    }
  });

  it('retains automation on an unreadable move journal and retries the next read', async () => {
    const f = await fixture();
    const original = f.port.load;
    let failed = true;
    f.port.load = async () => {
      if (failed) throw Error('Temporarily unreadable move journal');
      return original();
    };
    expect(await f.moves.automaticInputHeld('a-session')).toBe(true);
    failed = false;
    expect(await f.moves.automaticInputHeld('a-session')).toBe(false);
    expect(f.actor.start).not.toHaveBeenCalled();
  });

  it('drops a staged proposal when the destination catalogue changes before publication', async () => {
    const f = await fixture(true);
    const reason = new PlanMoveError('The destination plan changed while checking sign-in');
    const target = {
      require: vi.fn(),
      refresh: vi.fn(async () => {
        expect(await f.moves.get(f.input.id, f.owner)).toBeUndefined();
        throw reason;
      }),
    };
    await expect(f.moves.begin(f.input, f.owner, f.port, undefined, target)).rejects.toBe(reason);
    expect(target.refresh).toHaveBeenCalledOnce();
    expect(await f.store.load()).toEqual([]);
    expect(await f.moves.get(f.input.id, f.owner)).toBeUndefined();
    expect(f.actor.prepare).not.toHaveBeenCalled();
    await f.moves.begin(f.input, f.owner);
    expect(await f.settled()).toMatchObject({ phase: 'completed' });
  });

  it('retains the original journal when the destination changes after publication', async () => {
    const f = await fixture(true);
    const reason = new PlanMoveError('The destination plan changed while checking sign-in');
    const target = {
      require: () => { if (existsSync(f.store.file)) throw reason; },
      refresh: async () => {},
    };
    await expect(f.moves.begin(f.input, f.owner, f.port, undefined, target)).rejects.toBe(reason);
    expect(f.actor.prepare).not.toHaveBeenCalled();
    expect(await f.store.dockerRecord(f.input.id)).toMatchObject({
      id: f.input.id, phase: 'recovery-required',
    });
  });

  it('continues a move that only lost a read, without an owner, and never repeats what was done', async () => {
    const f = await fixture(true);
    vi.mocked(f.actor.prepare).mockRejectedValueOnce(new Error('DOCKER_PLAN_SOURCE_UNCONFIRMED'));
    await f.moves.begin(f.input, f.owner);
    expect(await f.settled()).toMatchObject({ phase: 'completed' });
    expect(f.actor.prepare).toHaveBeenCalledTimes(2);
    expect(f.actor.stopSource).toHaveBeenCalledTimes(1);
    expect(f.actor.start).toHaveBeenCalledTimes(1);
  });
  it('holds a lost-read retry when the fresh journal belongs to a different request', async () => {
    const f = await fixture(true);
    vi.mocked(f.actor.prepare).mockRejectedValueOnce(new Error('DOCKER_PLAN_SOURCE_UNCONFIRMED'));
    const read = vi.spyOn(f.port.dockerJournal!, 'record').mockImplementation(async (id) => ({
      ...(await f.store.dockerRecord(id)),
      requestDigest: '0'.repeat(64),
    }));
    await f.moves.begin(f.input, f.owner);
    expect(await f.settled()).toMatchObject({ phase: 'recovery-required', error: 'The original Docker journal changed' });
    expect(read).toHaveBeenCalledOnce();
    expect(f.actor.prepare).toHaveBeenCalledTimes(1);
    expect(f.actor.inspectForContinuation).not.toHaveBeenCalled();
    expect(f.actor.stopSource).not.toHaveBeenCalled();
    expect(f.actor.start).not.toHaveBeenCalled();
    expect(await f.store.dockerRecord(f.input.id)).toMatchObject({
      phase: 'recovery-required',
      error: 'DOCKER_PLAN_SOURCE_UNCONFIRMED',
    });
  });
  it('holds a move that stopped with anything else at once', async () => {
    const f = await fixture(true);
    vi.mocked(f.actor.prepare).mockRejectedValueOnce(new Error('The selected account changed'));
    await f.moves.begin(f.input, f.owner);
    expect(await f.settled()).toMatchObject({ phase: 'recovery-required', error: 'The selected account changed' });
    expect(f.actor.prepare).toHaveBeenCalledTimes(1);
  });
  it('retires the source view only after checked completion, and retries failed cleanup without rewriting or replaying the move', async () => {
    const f = await fixture();
    let fail = true;
    f.actor.retireSource = vi.fn(async (record, journal) => {
      expect(record.phase).toBe('completed');
      expect(journal.publication).toBe('published');
      expect((await f.store.dockerRecord(record.id)).phase).toBe('completed');
      journal.current();
      if (fail) throw Error('previous terminal still attached');
    });
    await f.moves.begin(f.input, f.owner);
    expect(await f.settled()).toMatchObject({
      phase: 'completed',
      sourceViewRetirement: {
        state: 'unconfirmed',
        error: 'previous terminal still attached',
      },
      allowedActions: ['continue-original'],
    });
    expect(f.view().publication).toBe('published');
    expect(() => f.view().current()).not.toThrow();
    const durable = await f.store.dockerRecord(f.input.id);
    fail = false;
    await f.moves.continueDocker(
      f.input.id,
      { oldSession: f.input.sessionId, newSession: durable.newSession!, toAccount: f.input.toAccount },
      f.owner,
      f.port
    );
    expect(await f.settled()).toMatchObject({
      phase: 'completed',
      sourceViewRetirement: { state: 'completed' },
      allowedActions: [],
    });
    expect(f.actor.retireSource).toHaveBeenCalledTimes(2);
    expect(f.actor.stopSource).toHaveBeenCalledTimes(1);
    expect(f.actor.start).toHaveBeenCalledTimes(1);
    expect(f.actor.finalize).toHaveBeenCalledTimes(1);
    expect(await f.store.dockerRecord(f.input.id)).toEqual(durable);
  });
  it('exposes missing retirement acknowledgement after restart and keeps completed target status when readonly reinspection fails', async () => {
    const f = await fixture();
    await f.moves.begin(f.input, f.owner);
    await f.settled();
    const durable = await f.store.dockerRecord(f.input.id);
    const restarted = new PlanMoves({ ...f.port, sourceViewRetirementComplete: () => false });
    expect(await restarted.get(f.input.id, f.owner)).toMatchObject({
      phase: 'completed',
      sourceViewRetirement: { state: 'pending' },
      allowedActions: ['continue-original'],
    });
    vi.mocked(f.actor.inspectForContinuation).mockRejectedValueOnce(Error('target inspection unavailable'));
    await restarted.continueDocker(
      f.input.id,
      { oldSession: f.input.sessionId, newSession: durable.newSession!, toAccount: f.input.toAccount },
      f.owner,
      f.port
    );
    for (let i = 0; i < 100; i++) {
      const result = await restarted.get(f.input.id, f.owner);
      if (result?.phase === 'completed') {
        expect(result.sourceViewRetirement).toMatchObject({
          state: 'unconfirmed',
          error: 'target inspection unavailable',
        });
        break;
      }
      await new Promise((resolve) => setTimeout(resolve, 10));
      if (i === 99) throw Error('cleanup inspection did not settle');
    }
    expect(f.actor.start).toHaveBeenCalledTimes(1);
    expect(f.actor.finalize).toHaveBeenCalledTimes(1);
    expect(await f.store.dockerRecord(f.input.id)).toEqual(durable);
  });
  it('holds a forced move whose source turn started, before anything is stopped, and continues it later', async () => {
    const f = await fixture(true);
    let turn = true;
    f.port.beforeSourceStop = vi.fn(() => {
      if (turn) throw Error('The move is held before the old laptop is stopped: the agent is in a turn');
    });
    await f.moves.begin(f.input, f.owner);
    const held = await f.settled();
    expect(held).toMatchObject({ phase: 'recovery-required', allowedActions: ['continue-original'] });
    expect(held.error).toMatch(/held before the old laptop is stopped/);
    // A forced move skips the agent's idle gate, and the fence is the last read before the stop.
    expect(f.actor.idle).not.toHaveBeenCalled();
    expect(f.actor.prepare).toHaveBeenCalledTimes(1);
    expect(f.actor.stopSource).not.toHaveBeenCalled();
    expect(f.actor.start).not.toHaveBeenCalled();
    turn = false;
    await f.moves.continueDocker(
      held.id,
      { oldSession: held.oldSession, newSession: held.newSession!, toAccount: held.toAccount },
      f.owner,
      f.port
    );
    // The continuation writes several durable acknowledgements; shared CI storage can be slow.
    await vi.waitFor(async () => expect((await f.store.dockerRecord(held.id)).phase).toBe('completed'), {
      timeout: DURABLE_SETTLEMENT_MS,
    });
    expect(f.port.beforeSourceStop).toHaveBeenCalledTimes(2);
    expect(f.actor.stopSource).toHaveBeenCalledTimes(1);
    expect(f.actor.start).toHaveBeenCalledTimes(1);
  });

  it('keeps the continuation reserved across the journal read and refuses a revoked owner', async () => {
    const f = await fixture();
    vi.mocked(f.actor.prepare).mockRejectedValueOnce(Error('temporary preflight failure'));
    await f.moves.begin(f.input, f.owner);
    const previous = await f.settled();
    expect(previous.phase).toBe('recovery-required');
    const target = { oldSession: previous.oldSession, newSession: previous.newSession!, toAccount: previous.toAccount };
    let reading!: () => void;
    let release!: () => void;
    const entered = new Promise<void>((resolve) => { reading = resolve; });
    const blocked = new Promise<void>((resolve) => { release = resolve; });
    f.port.dockerJournal!.record = async (id) => {
      const disk = await f.store.dockerRecord(id);
      reading();
      await blocked;
      return disk;
    };
    let permitted = true;
    const pending = f.moves.continueDocker(previous.id, target, f.owner, f.port, () => {
      if (!permitted) throw new PlanMoveError('owner withdrew authority', 403);
    });
    await entered;
    try {
      await expect(f.moves.continueDocker(previous.id, target, f.owner, f.port))
        .rejects.toMatchObject({ status: 409, message: 'The move is still active' });
      permitted = false;
    } finally {
      release();
    }
    await expect(pending).rejects.toMatchObject({ status: 403, message: 'owner withdrew authority' });
    expect(f.actor.inspectForContinuation).not.toHaveBeenCalled();
    expect(await f.store.dockerRecord(previous.id)).toMatchObject({ phase: 'recovery-required' });
  });

  it('polls only a positively pending composer without repeating a provider dispatch or handoff', async () => {
    const f = await fixture();
    vi.mocked(f.actor.verify).mockRejectedValueOnce(new PlanMoveComposerNotReady());
    await f.moves.begin(f.input, f.owner);
    expect(await f.settled()).toMatchObject({ phase: 'completed' });
    expect(f.actor.verify).toHaveBeenCalledTimes(3);
    expect(f.actor.start).toHaveBeenCalledTimes(1);
    expect(f.actor.finalize).toHaveBeenCalledTimes(1);
    expect(f.actor.stopSource).toHaveBeenCalledTimes(1);
  });
  it.each(['unissued', 'issued', 'untyped'] as const)(
    'settles a stale account reservation through original recovery (%s)', async (mode) => {
      const f = await fixture();
      if (mode === 'issued') vi.mocked(f.actor.start).mockRejectedValueOnce(Error('paused after source stop'));
      else vi.mocked(f.actor.prepare).mockRejectedValueOnce(Error('temporary preflight failure'));
      await f.moves.begin(f.input, f.owner);
      const previous = await f.settled();
      expect(previous.phase).toBe('recovery-required');
      const error = new PlanMoveAccountSnapshotChanged();
      vi.mocked(f.actor.inspectForContinuation).mockRejectedValueOnce(mode === 'untyped' ? Error(error.message) : error);
      await f.moves.continueDocker(previous.id, {
        oldSession: previous.oldSession, newSession: previous.newSession!, toAccount: previous.toAccount,
      }, f.owner, f.port);
      await vi.waitFor(async () => {
        const stored = await f.store.dockerRecord(previous.id);
        expect(stored.error).toBe(error.message);
        expect(stored.phase).toBe(mode === 'unissued' ? 'failed' : 'recovery-required');
      });
      if (mode === 'unissued') await vi.waitFor(() => f.moves.assertAvailable(f.input.employeeId));
      else await expect(f.moves.assertAvailable(f.input.employeeId)).rejects.toThrow();
      expect(f.actor.stopSource).toHaveBeenCalledTimes(mode === 'issued' ? 1 : 0);
      expect(f.actor.start).toHaveBeenCalledTimes(mode === 'issued' ? 1 : 0);
    }
  );
  it('releases a cancelled idle wait only after its effect-free failure is durably acknowledged', async () => {
    const f = await fixture();
    let waiting!: () => void;
    const entered = new Promise<void>((resolve) => {
      waiting = resolve;
    });
    vi.mocked(f.actor.idle).mockImplementation(async (_record, _journal, signal) => {
      waiting();
      await new Promise<void>((_resolve, reject) =>
        signal.addEventListener('abort', () => reject(signal.reason), { once: true })
      );
    });
    await f.moves.begin(f.input, f.owner);
    await entered;
    await f.moves.cancel(f.input.id, f.owner);
    expect(await f.settled()).toMatchObject({ phase: 'failed', error: 'Move cancelled by the owner' });
    expect(await f.store.dockerRecord(f.input.id)).toMatchObject({ phase: 'failed' });
    await vi.waitFor(() => f.moves.assertAvailable(f.input.employeeId), { timeout: DURABLE_SETTLEMENT_MS });
    expect(f.actor.prepare).not.toHaveBeenCalled();
    expect(f.actor.stopSource).not.toHaveBeenCalled();
    expect(f.actor.start).not.toHaveBeenCalled();
  });
  it('keeps cancellation held when its durable failure acknowledgement is lost', async () => {
    const f = await fixture();
    let waiting!: () => void;
    const entered = new Promise<void>((resolve) => {
      waiting = resolve;
    });
    vi.mocked(f.actor.idle).mockImplementation(async (_record, _journal, signal) => {
      waiting();
      await new Promise<void>((_resolve, reject) =>
        signal.addEventListener('abort', () => reject(signal.reason), { once: true })
      );
    });
    const original = f.port.dockerJournal!.phase;
    f.port.dockerJournal!.phase = async (...args) => {
      const actual = await original(...args);
      if (args[2].phase === 'failed') throw Error('lost cancellation ACK');
      return actual;
    };
    await f.moves.begin(f.input, f.owner);
    await entered;
    await f.moves.cancel(f.input.id, f.owner);
    expect(await f.settled()).toMatchObject({ phase: 'recovery-required' });
    await expect(f.moves.assertAvailable(f.input.employeeId)).rejects.toThrow();
    expect(await f.store.dockerRecord(f.input.id)).toMatchObject({ phase: 'failed' });
    expect(f.actor.prepare).not.toHaveBeenCalled();
    expect(f.actor.stopSource).not.toHaveBeenCalled();
    expect(f.actor.start).not.toHaveBeenCalled();
  });
  it('binds an explicit source generation into the idempotent request instead of reusing another generation', async () => {
    const f = await fixture();
    vi.mocked(f.actor.prepare).mockRejectedValueOnce(Error('preflight held'));
    await f.moves.begin({ ...f.input, sessionGeneration: 1 }, f.owner);
    await f.settled();
    await expect(f.moves.begin({ ...f.input, sessionGeneration: 2 }, f.owner)).rejects.toThrow('another request');
    expect(f.actor.reserve).toHaveBeenCalledTimes(1);
    expect(f.actor.stopSource).not.toHaveBeenCalled();
  });
  it('reports a typed no-dispatch count-capacity refusal under the actual locked file despite a stale coordinator census', async () => {
    const f = await fixture();
    const history = Array.from({ length: 100 }, (_, i) => ({
      id: 'legacy-' + i,
      employeeId: 'history-' + i,
      name: 'Historical',
      oldSession: 'old-' + i,
      fromAccount: 'old',
      toAccount: 'other',
      phase: 'failed' as const,
      at: i,
    }));
    await f.store.save(history.slice(0, 99));
    await f.moves.list(f.owner);
    await f.store.save(history);
    let refusal: unknown;
    try {
      await f.moves.begin(f.input, f.owner);
    } catch (error) {
      refusal = error;
    }
    expect(dockerPlanMoveNotIssuedOf(refusal)).toMatchObject({
      id: f.input.id,
      employeeId: f.input.employeeId,
      sessionId: f.input.sessionId,
    });
    expect(await f.moves.get(f.input.id, f.owner)).toBeUndefined();
    await expect(f.moves.assertAvailable(f.input.employeeId)).resolves.toBeUndefined();
    expect(await f.store.load()).toHaveLength(100);
    expect(f.actor.prepare).not.toHaveBeenCalled();
    expect(f.actor.stopSource).not.toHaveBeenCalled();
  });
  it.each([undefined, 'DOCKER_POOL_CENSUS_UNCONFIRMED'])(
    'continues original closed-source preparation without recapturing idle or stopping it again (%s)',
    async (code) => {
      const f = await fixture();
      vi.mocked(f.actor.start).mockRejectedValueOnce(
        code ? new DockerEmployeeContinuationError(code) : Error('stopped before dispatch')
      );
      await f.moves.begin(f.input, f.owner);
      const held = await f.settled();
      expect(held).toMatchObject({ phase: 'recovery-required' });
      expect(held.error).toBeTruthy();
      expect(held.errorCode).toBe(code);
      const original = await f.store.dockerRecord(f.input.id);
      expect(original.dockerReplacement?.sourceStop?.phase).toBe('closed');
      vi.mocked(f.actor.idle).mockRejectedValue(Error('a stopped source has no composer'));
      vi.mocked(f.actor.stopSource).mockImplementation(async (_record, journal) => {
        expect(journal.read().sourceStop?.phase).toBe('closed'); // read original effect; never issue another STOP
      });
      const resumed = await f.moves.continueDocker(
        f.input.id,
        { oldSession: f.input.sessionId, newSession: original.newSession!, toAccount: f.input.toAccount },
        f.owner,
        f.port
      );
      const completed = await f.settled();
      const durable = await f.store.dockerRecord(f.input.id);
      expect(completed).toMatchObject({ phase: 'completed', handoffState: 'delivered' });
      expect(durable.phase).toBe('completed');
      for (const row of [durable, completed, resumed]) {
        expect(row).not.toHaveProperty('error');
        expect(row).not.toHaveProperty('errorCode');
      }
      expect(f.actor.finalize).toHaveBeenCalledTimes(1);
      expect(f.actor.idle).toHaveBeenCalledTimes(1);
      expect(f.actor.requireContinuation).toHaveBeenCalled();
      expect(f.port.stop).not.toHaveBeenCalled();
    }
  );
  it('settles a lost final write acknowledgement by fresh read-only inspection, without a second dispatch or handoff', async () => {
    const f = await fixture(),
      original = f.port.dockerJournal!.phase;
    let lose = true;
    f.port.dockerJournal!.phase = async (...args) => {
      const result = await original(...args);
      if (args[2].phase === 'completed' && lose) {
        lose = false;
        throw Error('lost final ACK', { cause: new DockerEmployeeContinuationError('DOCKER_POOL_CENSUS_UNCONFIRMED') });
      }
      return result;
    };
    await f.moves.begin(f.input, f.owner);
    expect(await f.settled()).toMatchObject({
      phase: 'recovery-required', error: 'lost final ACK', errorCode: 'DOCKER_POOL_CENSUS_UNCONFIRMED',
    });
    const durable = await f.store.dockerRecord(f.input.id);
    expect(durable.phase).toBe('completed');
    expect(() => f.view().current()).toThrow();
    await f.moves.continueDocker(
      f.input.id,
      { oldSession: f.input.sessionId, newSession: durable.newSession!, toAccount: f.input.toAccount },
      f.owner,
      f.port
    );
    const completed = await f.settled();
    expect(completed).toMatchObject({ phase: 'completed' });
    expect(completed).not.toHaveProperty('error');
    expect(completed).not.toHaveProperty('errorCode');
    expect(f.actor.start).toHaveBeenCalledTimes(1);
    expect(f.actor.finalize).toHaveBeenCalledTimes(1);
    expect(f.actor.stopSource).toHaveBeenCalledTimes(1);
    expect(f.port.stop).not.toHaveBeenCalled();
    expect(await f.store.dockerRecord(f.input.id)).toEqual(durable);
  });
  it.each([false, true])('durably reserves before effects, force=%s, and never calls legacy cleanup', async (force) => {
    const f = await fixture(force);
    await f.moves.begin(f.input, f.owner);
    expect(await f.settled()).toMatchObject({ phase: 'completed', backend: 'docker' });
    expect(f.actor.idle).toHaveBeenCalledTimes(force ? 0 : 1);
    expect(f.actor.stopSource).toHaveBeenCalledTimes(1);
    expect(f.actor.start).toHaveBeenCalledTimes(1);
    expect(f.actor.verify).toHaveBeenCalledTimes(2);
    for (const key of ['create', 'start', 'stop', 'rebind'] as const) expect(f.port[key]).not.toHaveBeenCalled();
    expect(f.view().publication).toBe('published');
    const record = await f.store.dockerRecord(f.input.id);
    expect(record).toMatchObject({
      phase: 'completed',
      sourceStopRequested: true,
      sourceCleanupVerified: true,
      dockerReplacement: { handoff: { phase: 'submitted' } },
    });
    const data = await f.moves.get(f.input.id, f.owner);
    expect(data).not.toHaveProperty('dockerReplacement');
    expect(data).not.toHaveProperty('dockerSettlementBudget');
    f.revoke();
    expect(() => f.view().current()).not.toThrow(); // completed read lifetime is independent of requester grant
  });
  it('holds the original reservation on preparation failure without source stop or rollback', async () => {
    const f = await fixture();
    vi.mocked(f.actor.prepare).mockRejectedValueOnce(Error('preflight refused'));
    await f.moves.begin(f.input, f.owner);
    expect(await f.settled()).toMatchObject({
      phase: 'recovery-required',
      error: 'preflight refused',
      allowedActions: ['continue-original'],
    });
    expect(f.actor.stopSource).not.toHaveBeenCalled();
    expect(f.actor.start).not.toHaveBeenCalled();
    expect(f.port.rebind).not.toHaveBeenCalled();
    expect(f.port.stop).not.toHaveBeenCalled();
    expect((await f.store.dockerRecord(f.input.id)).dockerReplacement?.seed.moveId).toBe(f.input.id);
  });
  it('rechecks native authority after the slow stop audit before any source effect', async () => {
    const f = await fixture();
    vi.mocked(f.port.audit).mockImplementation(async (record) => {
      if (record.phase === 'stopping') f.revoke();
    });
    await f.moves.begin(f.input, f.owner);
    expect(await f.settled()).toMatchObject({ phase: 'recovery-required', error: 'permission revoked' });
    expect(f.actor.stopSource).not.toHaveBeenCalled();
    expect(f.actor.start).not.toHaveBeenCalled();
    expect(f.view().publication).toBe('failed');
    expect(() => f.view().current()).toThrow();
  });
  it('rejects asynchronous verification fences without finalize or another paid start', async () => {
    const f = await fixture();
    vi.mocked(f.actor.verify).mockResolvedValueOnce((() => Promise.resolve()) as () => void);
    await f.moves.begin(f.input, f.owner);
    expect(await f.settled()).toMatchObject({
      phase: 'recovery-required',
      error: expect.stringContaining('synchronous'),
    });
    expect(f.actor.start).toHaveBeenCalledTimes(1);
    expect(f.actor.finalize).not.toHaveBeenCalled();
    expect(f.port.stop).not.toHaveBeenCalled();
  });
  it('tells a held resource step in a sentence, with its code, and leaves the move held for recovery', async () => {
    const f = await fixture();
    vi.mocked(f.actor.start).mockRejectedValueOnce(
      new DockerEmployeeContinuationError('DOCKER_RESOURCE_HELPER_RETRY_EXHAUSTED')
    );
    await f.moves.begin(f.input, f.owner);
    const held = await f.settled();
    expect(held).toMatchObject({ phase: 'recovery-required' });
    expect(held.error).toContain('failed three times in a row');
    expect(held.error).toContain('continue the move to try again, or abandon it.');
    expect(held.error).toContain('(DOCKER_RESOURCE_HELPER_RETRY_EXHAUSTED)');
    expect(f.actor.finalize).not.toHaveBeenCalled();
  });
  it("keeps a coded refusal's code beside its text, and no code for a refusal that has none", async () => {
    const coded = await fixture();
    vi.mocked(coded.actor.start).mockRejectedValueOnce(
      new DockerEmployeeContinuationError('DOCKER_RESOURCE_HELPER_RETRY_EXHAUSTED')
    );
    await coded.moves.begin(coded.input, coded.owner);
    const sentence = await coded.settled();
    // The text is the owner's sentence; the code beside it is the refusal's own.
    expect(sentence).toMatchObject({ phase: 'recovery-required', errorCode: 'DOCKER_RESOURCE_HELPER_RETRY_EXHAUSTED' });
    expect(sentence.error).toContain('failed three times in a row');
    const plain = await fixture(true);
    vi.mocked(plain.actor.prepare).mockRejectedValueOnce(new Error('DOCKER_LOOKS_LIKE_A_CODE but is a sentence'));
    await plain.moves.begin(plain.input, plain.owner);
    const held = await plain.settled();
    expect(held).toMatchObject({ phase: 'recovery-required', error: 'DOCKER_LOOKS_LIKE_A_CODE but is a sentence' });
    expect(held).not.toHaveProperty('errorCode');
  });
  it("takes a code only from the office's own coded refusals, through their causes, never from a message", () => {
    const coded = new DockerEmployeeContinuationError('DOCKER_PLAN_SOURCE_HOLDER_BUSY');
    expect(planMoveErrorCode(coded)).toBe('DOCKER_PLAN_SOURCE_HOLDER_BUSY');
    expect(planMoveErrorCode(new Error('step failed', { cause: new Error('wrapped', { cause: coded }) }))).toBe(
      'DOCKER_PLAN_SOURCE_HOLDER_BUSY'
    );
    // A message is never a code, even one shaped like a code.
    expect(planMoveErrorCode(new Error('DOCKER_PLAN_SOURCE_HOLDER_BUSY'))).toBeUndefined();
    expect(planMoveErrorCode(Object.assign(new Error('x'), { code: 'DOCKER_PLAN_SOURCE_HOLDER_BUSY' }))).toBeUndefined();
    // An own refusal whose code is not code-shaped is not kept.
    expect(planMoveErrorCode(new DockerEmployeeContinuationError('DOCKER_ token=secret'))).toBeUndefined();
    expect(planMoveErrorCode('DOCKER_PLAN_SOURCE_HOLDER_BUSY')).toBeUndefined();
  });
  it('words only the resource holds; every other failure keeps its own text', () => {
    const refused = dockerPlanMoveFailureMessage(new DockerEmployeeContinuationError('DOCKER_RESOURCE_HELPER_REFUSED'));
    expect(refused).toContain('does not repeat a refused change');
    expect(refused).toContain('abandon the move first.');
    expect(refused).not.toContain('try again');
    expect(dockerPlanMoveFailureMessage(new DockerEmployeeContinuationError('DOCKER_RESOURCE_HELPER_FAILED'))).toBe(
      'DOCKER_RESOURCE_HELPER_FAILED'
    );
    expect(dockerPlanMoveFailureMessage(new DockerEmployeeContinuationError('DOCKER_REBUILD_PLAN_MOVE_HELD'))).toBe(
      'DOCKER_REBUILD_PLAN_MOVE_HELD'
    );
    expect(dockerPlanMoveFailureMessage(Error('lost final ACK'))).toBe('lost final ACK');
    expect(dockerPlanMoveFailureMessage('text')).toBe('Docker plan move failed');
  });
});
