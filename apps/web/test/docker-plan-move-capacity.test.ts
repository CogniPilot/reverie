import { describe, it, expect, afterEach, vi } from 'vitest';
import { nativeOffice } from '../src/owner-auth/native-module.js';
import Fastify from 'fastify';
import cookie from '@fastify/cookie';
import { registerPlanMoveRoutes } from '../src/web/routes/plan-move-routes.js';
import { StaleExpirationMap } from '../src/utils/stale-expiration-map.js';
import type { AuthSessionRecord } from '../src/web/ports/auth-port.js';
import type { PlanMoves, PlanMoveExecutor } from '../src/plan-move.js';
import { mkdtemp, rm, readFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { dockerPlanJournalFixture } from './helpers/docker-plan-move-fixture.js';
import { dockerPlanMaximumStates, dockerPlanMaximumStateBytes } from './helpers/docker-plan-capacity.js';
import { assertDockerPlanMoveTransition, DockerPlanMoveJournalState } from '../src/docker-plan-move-data.js';
import { DockerEmployeeContinuationRecord } from '../src/docker-employee-continuation-data.js';
import { dockerContinuationDigest } from '../src/docker-employee-continuation.js';
import { PlanMoveStore, dockerPlanMoveNotIssuedOf } from '../src/plan-move-store.js';
import type { PlanMoveRecord } from '../src/plan-move.js';
import { dockerPlanMaterial } from '../src/docker-plan-material.js';
const cleanup: string[] = [];
afterEach(async () => {
  vi.restoreAllMocks();
  for (const dir of cleanup.splice(0)) await rm(dir, { recursive: true, force: true });
});
async function store() {
  const dir = await mkdtemp(join(tmpdir(), 'plan-capacity-'));
  cleanup.push(dir);
  return new PlanMoveStore(join(dir, 'moves.json'));
}
function candidate(index: number, huge = false) {
  const f = dockerPlanJournalFixture(),
    seed = structuredClone(f.state.seed);
  const id = (prefix: string) => prefix + '0000000-0000-4000-8000-' + String(index + 1).padStart(12, '0');
  const row = seed.source.record;
  row.employeeId = id('1');
  row.request.sessionId = id('2');
  row.request.operationId = id('3');
  row.credentialId = id('6');
  row.original = {
    ...row.original,
    containerId: '1' + String(index + 1).padStart(63, '0'),
    employeeId: row.employeeId,
    sessionId: row.request.sessionId,
  };
  row.request.containerId = row.original.containerId;
  row.destination = {
    ...row.destination!,
    containerId: '2' + String(index + 1).padStart(63, '0'),
    employeeId: row.employeeId,
    sessionId: row.request.sessionId,
  };
  if (huge) {
    const maximum = dockerPlanMaximumStates(f.state.seed, f.epoch)[1]!.work!;
    row.policy = maximum.policy;
    row.request.expectedPolicyDigest = dockerContinuationDigest(row.policy);
    row.original.home.source = '\0'.repeat(4096);
    row.destination.home.source = row.original.home.source;
    row.pool = maximum.pool;
    row.tasks = maximum.tasks;
    row.ephemeralRestoration = structuredClone(maximum.ephemeralRestoration);
    for (const attempt of row.ephemeralRestoration!.attempts) {
      attempt.request.employeeId = row.employeeId;
      attempt.request.sessionId = row.request.sessionId;
      attempt.request.operationId = row.request.operationId;
      attempt.request.sessionGeneration = row.request.sessionGeneration;
    }
  }
  seed.source.record = DockerEmployeeContinuationRecord.parse(row);
  seed.source.binding = {
    ...seed.source.binding,
    containerId: row.destination!.containerId,
    originalDigest: dockerContinuationDigest(row.destination),
    policyDigest: dockerContinuationDigest(row.policy),
    sessionId: row.request.sessionId,
    operationId: row.request.operationId,
    credentialId: row.credentialId,
  };
  seed.moveId = 'capacity-' + index;
  seed.target.sessionId = id('4');
  seed.target.operationId = id('5');
  seed.target.credentialId = id('7');
  const state = DockerPlanMoveJournalState.parse({ ...f.state, seed });
  const record: PlanMoveRecord = {
    ...f.record,
    id: seed.moveId,
    employeeId: row.employeeId,
    oldSession: row.request.sessionId,
    newSession: seed.target.sessionId,
    dockerReplacement: state,
  };
  return { record, state };
}
function compactCompletion(state: ReturnType<typeof candidate>['state']) {
  const maximum = dockerPlanMaximumStates(state.seed, state.epoch)[1]!;
  return DockerPlanMoveJournalState.parse({
    ...maximum,
    work: {
      ...maximum.work!,
      phase: 'ready',
      ephemeralRestoration: undefined,
      pool: { ...maximum.work!.pool!, cgroupParent: '/synthetic-pool' },
    },
  });
}
async function publishMaximum(
  s: PlanMoveStore,
  record: PlanMoveRecord,
  maximum: ReturnType<typeof dockerPlanMaximumStates>[number]
) {
  const original = record.dockerReplacement!,
    reader = maximum.sourceReader!;
  if (reader.phase !== 'closed' || !reader.init) throw Error('Maximum closed reader required');
  let state = DockerPlanMoveJournalState.parse({ ...original, sourceStop: maximum.sourceStop });
  await s.dockerPublish(record.id, original, state, () => {});
  const base = {
    version: reader.version,
    purpose: reader.purpose,
    name: reader.name,
    imageId: reader.imageId,
    configurationDigest: reader.configurationDigest,
  };
  for (const cursor of [
    { ...base, phase: 'create-issued' },
    { ...base, phase: 'created', containerId: reader.containerId },
    { ...base, phase: 'start-issued', containerId: reader.containerId },
    { ...base, phase: 'running', containerId: reader.containerId, init: reader.init },
    { ...base, phase: 'close-issued', containerId: reader.containerId, init: reader.init },
    reader,
  ]) {
    const next = DockerPlanMoveJournalState.parse({ ...state, sourceReader: cursor });
    await s.dockerPublish(record.id, state, next, () => {});
    state = next;
  }
  const issued = DockerPlanMoveJournalState.parse({ ...maximum, handoff: { ...maximum.handoff!, phase: 'issued' } });
  await s.dockerPublish(record.id, state, issued, () => {});
  return s.dockerPublish(record.id, issued, maximum, () => {});
}
describe('whole-document native settlement capacity', () => {
  // The maximum-size cases publish multiple complete journal documents through the native store.
  const maximumDocumentTimeoutMs = 180_000;
  it.each([undefined, 'session-v1'] as const)(
    'retains reserved %s namespace through every maximum-state/reload and refuses retrofit',
    (runtimeNamespace) => {
      const f = dockerPlanJournalFixture(),
        seed = structuredClone(f.state.seed);
      if (runtimeNamespace) seed.target.runtimeNamespace = runtimeNamespace;
      const states = dockerPlanMaximumStates(seed, f.epoch);
      for (const state of states) {
        const restored = DockerPlanMoveJournalState.parse(JSON.parse(JSON.stringify(state)));
        expect(restored.seed.target.runtimeNamespace).toBe(runtimeNamespace);
        if (restored.work) {
          expect(restored.work.planReplacement.runtimeNamespace).toBe(runtimeNamespace);
          const changed = structuredClone(restored);
          if (runtimeNamespace) delete changed.work!.planReplacement.runtimeNamespace;
          else changed.work!.planReplacement.runtimeNamespace = 'session-v1';
          expect(DockerPlanMoveJournalState.safeParse(changed).success).toBe(false);
        }
      }
    }
  );
  it('retains a bounded selected model in the immutable seed and its reserved settlement states', () => {
    const f = dockerPlanJournalFixture();
    const next = DockerPlanMoveJournalState.parse({
      ...f.state,
      seed: {
        ...f.state.seed,
        target: { ...f.state.seed.target, model: '"'.repeat(1024) },
      },
    });
    expect(() => assertDockerPlanMoveTransition(f.state, next)).toThrow('immutable seed');
    for (const maximum of dockerPlanMaximumStates(next.seed, next.epoch))
      expect(maximum.seed.target.model).toBe(next.seed.target.model);
    expect(dockerPlanMaximumStateBytes(next.seed, next.epoch)).toBeGreaterThan(
      dockerPlanMaximumStateBytes(f.state.seed, f.epoch) + 1024
    );
    for (const model of ['', 'x'.repeat(1025)])
      expect(
        DockerPlanMoveJournalState.safeParse({
          ...next,
          seed: {
            ...next.seed,
            target: { ...next.seed.target, model },
          },
        }).success
      ).toBe(false);
    expect(f.state.seed.target).not.toHaveProperty('model');
  });
  it('binds resolved metadata to the selected work atomically and never retrofits historical work', () => {
    const f = dockerPlanJournalFixture();
    const material = {
      context: { source: { kind: 'none' as const }, roles: [], conversation: null },
      authDigest: 'a'.repeat(64),
    };
    const selected = dockerPlanMaterial(
      {
        operationId: f.targetOp,
        sessionId: f.targetSid,
        provider: f.state.seed.target.provider,
        accountId: f.state.seed.target.accountId,
        context: material.context,
      },
      material.authDigest
    );
    const work = {
      ...f.work,
      planReplacement: {
        ...f.work.planReplacement,
        account: {
          ...f.work.planReplacement.account,
          projectionDigest: selected.projectionDigest,
          contextDigest: selected.contextInputDigest,
        },
      },
    };
    const resolved = DockerPlanMoveJournalState.parse({ ...f.closed, work, material });
    expect(() => assertDockerPlanMoveTransition(f.closed, resolved)).not.toThrow();
    const historical = DockerPlanMoveJournalState.parse({ ...f.closed, work });
    expect(() => assertDockerPlanMoveTransition(f.closed, historical)).toThrow('resolved material');
    expect(() => assertDockerPlanMoveTransition(historical, resolved)).toThrow('Historical');
    expect(() => assertDockerPlanMoveTransition(resolved, historical)).toThrow('material changed');
    expect(DockerPlanMoveJournalState.safeParse({ ...f.closed, material }).success).toBe(false);
    expect(
      DockerPlanMoveJournalState.safeParse({ ...resolved, material: { ...material, authDigest: 'b'.repeat(64) } })
        .success
    ).toBe(false);
    expect(
      DockerPlanMoveJournalState.safeParse({
        ...resolved,
        material: { ...material, auth: 'credential must not enter journal' },
      }).success
    ).toBe(false);
    expect(
      DockerPlanMoveJournalState.safeParse({
        ...resolved,
        work: {
          ...work,
          planReplacement: {
            ...work.planReplacement,
            account: { ...work.planReplacement.account, contextDigest: 'f'.repeat(64) },
          },
        },
      }).success
    ).toBe(false);
    const changedMaterial = { ...material, authDigest: 'b'.repeat(64) };
    const changedSelection = dockerPlanMaterial(
      {
        operationId: f.targetOp,
        sessionId: f.targetSid,
        provider: f.state.seed.target.provider,
        accountId: f.state.seed.target.accountId,
        context: material.context,
      },
      changedMaterial.authDigest
    );
    const changed = DockerPlanMoveJournalState.parse({
      ...resolved,
      material: changedMaterial,
      work: {
        ...work,
        planReplacement: {
          ...work.planReplacement,
          account: {
            ...work.planReplacement.account,
            projectionDigest: changedSelection.projectionDigest,
          },
        },
      },
    });
    expect(() => assertDockerPlanMoveTransition(resolved, changed)).toThrow('material changed');
  });
  it.each(['anthropic', 'openai'] as const)('reserves maximum escaped resolved metadata for %s', (provider) => {
    const f = dockerPlanJournalFixture();
    f.state.seed.target.provider = provider;
    const states = dockerPlanMaximumStates(f.state.seed, f.epoch);
    const material = states[1]!.material!;
    expect(material.context.source.kind).toBe('home');
    if (material.context.source.kind !== 'home') throw Error('Expected maximum home context');
    const paths = [material.context.source.relative, material.context.conversation!.relative];
    for (const relative of paths) {
      expect(relative).toHaveLength(32);
      expect(relative.reduce((n, part) => n + Buffer.byteLength(part) + 1, 0)).toBe(4096);
    }
    const selected = dockerPlanMaterial(
      {
        operationId: f.targetOp,
        sessionId: f.targetSid,
        provider,
        accountId: f.state.seed.target.accountId,
        context: material.context,
      },
      material.authDigest
    );
    expect(states[1]!.work!.planReplacement.account.projectionDigest).toBe(selected.projectionDigest);
    expect(states[1]!.work!.planReplacement.account.contextDigest).toBe(selected.contextInputDigest);
    expect(Buffer.byteLength(JSON.stringify(states[1]))).toBeLessThanOrEqual(
      dockerPlanMaximumStateBytes(f.state.seed, f.epoch)
    );
    const opposite = {
      ...material,
      context: { ...material.context, roles: [provider === 'anthropic' ? 'codex-sessions' : 'claude-projects'] },
    };
    expect(DockerPlanMoveJournalState.safeParse({ ...states[1], material: opposite }).success).toBe(false);
  });
  it('requires the original handoff input intent and retains uncertain input without permitting a replay', () => {
    const f = candidate(0),
      completed = dockerPlanMaximumStates(f.state.seed, f.state.epoch)[1]!;
    const before = DockerPlanMoveJournalState.parse({ ...completed, handoff: undefined });
    const issued = DockerPlanMoveJournalState.parse({
      ...completed,
      handoff: { ...completed.handoff!, phase: 'issued' },
    });
    expect(() => assertDockerPlanMoveTransition(before, completed)).toThrow('original input intent');
    expect(() => assertDockerPlanMoveTransition(before, issued)).not.toThrow();
    expect(() => assertDockerPlanMoveTransition(issued, completed)).not.toThrow();
    expect(() => assertDockerPlanMoveTransition(issued, before)).toThrow('publication changed');
    expect(() => assertDockerPlanMoveTransition(completed, issued)).toThrow('publication changed');
    expect(() =>
      DockerPlanMoveJournalState.parse({ ...issued, handoff: { ...issued.handoff!, digest: '0'.repeat(64) } })
    ).toThrow();
  });
  it('decodes constructive maxima including all32 escaped paths and duplicated source identities', async () => {
    const f = candidate(0, true),
      s = await store();
    await s.save([f.record]);
    expect(Buffer.byteLength(JSON.stringify(f.state.seed.source.record))).toBeGreaterThan(850000);
    const maximum = dockerPlanMaximumStateBytes(f.state.seed, f.state.epoch);
    expect(maximum).toBeGreaterThan(1_700_000);
    const actual = await s.dockerRecord(f.record.id);
    expect(actual.dockerSettlementBudget?.maxRecordBytes).toBeGreaterThan(maximum + 24000);
    expect(
      dockerPlanMaximumStates(f.state.seed, f.state.epoch)[0]!.work!.planReplacement.source.networkIds
    ).toHaveLength(16);
    for (const witness of dockerPlanMaximumStates(f.state.seed, f.state.epoch))
      expect(DockerPlanMoveJournalState.parse(JSON.parse(JSON.stringify(witness)))).toEqual(witness);
    expect(
      Buffer.byteLength(
        JSON.stringify(dockerPlanMaximumStates(f.state.seed, f.state.epoch)[0]!.work!.ephemeralRestoration)
      )
    ).toBeGreaterThan(800000);
  });
  it('refuses only the new original before publication while keeping all prior closure reserves', async () => {
    const s = await store(),
      rows: PlanMoveRecord[] = [];
    let denied: unknown, next: ReturnType<typeof candidate> | undefined;
    for (let i = 0; i < 8; i++) {
      const f = candidate(i, true);
      try {
        await s.save([...rows, f.record]);
        rows.push(f.record);
      } catch (error) {
        denied = error;
        next = f;
        break;
      }
    }
    expect(rows.length).toBeGreaterThanOrEqual(3);
    expect(rows.length).toBeLessThanOrEqual(4);
    const before = await readFile(s.file, 'utf8'),
      receipt = dockerPlanMoveNotIssuedOf(denied);
    expect(receipt).toMatchObject({
      purpose: 'docker-plan-move-not-issued-v1',
      code: 'CAPACITY',
      action: 'begin',
      publication: 'not-issued',
      id: next!.record.id,
      employeeId: next!.record.employeeId,
      sessionId: next!.record.oldSession,
      sessionGeneration: 1,
      toAccount: next!.record.toAccount,
      requestDigest: next!.record.requestDigest,
    });
    expect(await readFile(s.file, 'utf8')).toBe(before);
    await expect(s.dockerRecord(next!.record.id)).rejects.toThrow();
    // Each earlier request can still publish the complete maximum state: no effect
    // dispatch here, only real canonical file writes testing the reserved bound.
    for (const row of rows) {
      const state = row.dockerReplacement!,
        maximum = dockerPlanMaximumStates(state.seed, state.epoch)[1]!;
      await publishMaximum(s, row, maximum);
    }
    expect((await readFile(s.file)).byteLength).toBeLessThanOrEqual(8 * 1024 * 1024);
    expect(dockerPlanMoveNotIssuedOf(new Error('Plan move settlement capacity is unavailable'))).toBeUndefined();
    expect(dockerPlanMoveNotIssuedOf({ notIssued: receipt })).toBeUndefined();
  }, maximumDocumentTimeoutMs);
  it('releases only immutable terminal growth reserve while retaining every source/account history', async () => {
    const s = await store(),
      rows: PlanMoveRecord[] = [];
    let next: ReturnType<typeof candidate> | undefined;
    for (let i = 0; i < 8; i++) {
      const f = candidate(i, true);
      try {
        await s.save([...rows, f.record]);
        rows.push(f.record);
      } catch {
        next = f;
        break;
      }
    }
    for (let i = 0; i < rows.length; i++) {
      const row = rows[i]!,
        done = compactCompletion(row.dockerReplacement!);
      const actual = await publishMaximum(s, row, done);
      rows[i] = { ...actual, phase: 'completed' };
    }
    await s.save(rows);
    await s.save([...rows, next!.record]);
    expect((await s.load()).map((r) => r.id)).toEqual([...rows, next!.record].map((r) => r.id));
    for (const row of rows) {
      const original = await s.dockerRecord(row.id);
      expect(original.dockerReplacement!.seed.source.record).toEqual(row.dockerReplacement!.seed.source.record);
      expect(() =>
        s.dockerCurrent(row.id, row.dockerReplacement!.epoch, dockerContinuationDigest(row.dockerReplacement!.seed))
      ).toThrow('cannot dispatch');
      await expect(s.dockerPublish(row.id, row.dockerReplacement!, row.dockerReplacement!, () => {})).rejects.toThrow(
        'immutable'
      );
    }
    await expect(s.save([{ ...rows[0]!, phase: 'recovery-required' }, ...rows.slice(1), next!.record])).rejects.toThrow(
      'immutable'
    );
  }, maximumDocumentTimeoutMs);
  it('retains a failed unissued cursor as immutable history without reserving new effects forever', async () => {
    const s = await store(),
      f = candidate(0);
    await s.save([f.record]);
    const failed: PlanMoveRecord = {
      ...(await s.dockerRecord(f.record.id)),
      phase: 'failed',
      error: 'Cancelled before source intent',
    };
    await s.save([failed]);
    expect(() => s.dockerCurrent(f.record.id, f.state.epoch, dockerContinuationDigest(f.state.seed))).toThrow(
      'cannot dispatch'
    );
    await expect(
      s.dockerClaim(
        f.record.id,
        f.state,
        '90000000-0000-4000-8000-000000000009',
        () => {},
        () => {}
      )
    ).rejects.toThrow('immutable');
    expect((await s.dockerRecord(f.record.id)).phase).toBe('failed');
  });

  it('bounds the optional source reader and refuses scope changes or paid dispatch before closure', () => {
    const f = candidate(0),
      maximum = dockerPlanMaximumStates(f.state.seed, f.state.epoch)[1]!,
      reader = maximum.sourceReader!;
    if (reader.phase !== 'closed' || !reader.init) throw Error('Maximum reader required');
    const base = {
      version: reader.version,
      purpose: reader.purpose,
      name: reader.name,
      imageId: reader.imageId,
      configurationDigest: reader.configurationDigest,
      phase: 'create-issued' as const,
    };
    expect(() => DockerPlanMoveJournalState.parse({ ...f.state, sourceReader: base })).toThrow();
    const stopped = DockerPlanMoveJournalState.parse({ ...f.state, sourceStop: maximum.sourceStop });
    const created = DockerPlanMoveJournalState.parse({ ...stopped, sourceReader: base });
    expect(() => assertDockerPlanMoveTransition(stopped, created)).not.toThrow();
    expect(() => assertDockerPlanMoveTransition(stopped, maximum)).toThrow('original create intent');
    expect(() => assertDockerPlanMoveTransition(created, stopped)).toThrow('scope changed');
    expect(() =>
      DockerPlanMoveJournalState.parse({ ...maximum, sourceReader: { ...reader, imageId: 'sha256:' + '0'.repeat(64) } })
    ).toThrow();
    expect(() =>
      DockerPlanMoveJournalState.parse({
        ...maximum,
        sourceReader: { ...base, phase: 'running', containerId: reader.containerId, init: reader.init },
      })
    ).toThrow();
    expect(() =>
      assertDockerPlanMoveTransition(maximum, {
        ...maximum,
        sourceReader: { ...reader, terminalStateDigest: '0'.repeat(64) },
      })
    ).toThrow('cursor changed');
    expect(() => DockerPlanMoveJournalState.parse({ ...created, sourceReader: { ...base, token: 'never' } })).toThrow();
  });
  it('never turns a lost consuming lock-close acknowledgement into not-issued authority', async () => {
    const s = await store();
    const next = candidate(0).record;
    const { dockerReplacement: _cursor, dockerSettlementBudget: _budget, ...historical } = next;
    await s.save(Array.from({ length: 100 }, (_, index) => ({
      ...historical, id: 'settled-' + index, phase: 'failed',
    })));
    const reserve = () => s.dockerReserve(next, () => {}).catch((error: unknown) => error);
    expect(dockerPlanMoveNotIssuedOf(await reserve())).toBeDefined();
    const before = await readFile(s.file, 'utf8');
    const prototype = nativeOffice().OfficePlanMoveJournalLock.prototype;
    const close = prototype.close;
    const consumed = vi.spyOn(prototype, 'close').mockImplementationOnce(function (this: typeof prototype) {
      close.call(this);
      throw Error('Lost lock close acknowledgement');
    });
    const error = await reserve();
    expect(consumed).toHaveBeenCalledOnce();
    expect(error).toEqual(Error('Lost lock close acknowledgement'));
    expect(dockerPlanMoveNotIssuedOf(error)).toBeUndefined();
    expect(await readFile(s.file, 'utf8')).toBe(before);
  });
  it('surfaces only the exact genuine capacity origin through the ordinary owner force HTTP route', async () => {
    const s = await store(),
      rows: PlanMoveRecord[] = [];
    let next: ReturnType<typeof candidate> | undefined, error: unknown;
    for (let i = 0; i < 8; i++) {
      const f = candidate(i, true);
      f.record.owner = undefined;
      f.state.seed.source.record.owner = undefined;
      try {
        await s.save([...rows, f.record]);
        rows.push(f.record);
      } catch (value) {
        next = f;
        error = value;
        break;
      }
    }
    const receipt = dockerPlanMoveNotIssuedOf(error)!;
    expect(receipt).toBeDefined();
    const app = Fastify();
    await app.register(cookie);
    const sessions = new StaleExpirationMap<string, AuthSessionRecord>({ ttlMs: 60_000 });
    sessions.set('owner', { ip: '127.0.0.1', ua: 'synthetic', createdAt: Date.now(), method: 'basic' });
    let failure = error,
      dispatches = 0;
    // Actual HTTP and actual Store-origin classification only. Physical actor ports
    // are absent: this test does not claim native plan admission/closure.
    registerPlanMoveRoutes(
      app,
      {
        begin: async () => {
          dispatches++;
          throw failure;
        },
      } as unknown as PlanMoves,
      { authSessions: sessions },
      undefined,
      () =>
        ({
          snapshot: async () => ({
            sessionId: next!.record.oldSession,
            account: next!.record.fromAccount,
            name: 'Synthetic',
            working: false,
            mode: 'claude',
          }),
        }) as unknown as PlanMoveExecutor,
      async () => ({ mode: 'claude' })
    );
    await app.ready();
    try {
      const body = {
        id: next!.record.id,
        employeeId: next!.record.employeeId,
        sessionId: next!.record.oldSession,
        toAccount: next!.record.toAccount,
        handoff: 'Synthetic handoff.',
      };
      const invoke = (payload = body) =>
        app.inject({
          method: 'POST',
          url: '/api/plans/moves/force',
          headers: { host: 'office.test', origin: 'https://office.test', cookie: 'reverie_session=owner' },
          payload,
        });
      const denied = await invoke();
      expect(denied.statusCode).toBe(409);
      expect(denied.json().notIssued).toEqual(receipt);
      expect((await invoke({ ...body, id: 'different-original' })).json()).not.toHaveProperty('notIssued');
      failure = Object.assign(Error('Plan move settlement capacity is unavailable'), { notIssued: receipt });
      expect((await invoke()).json()).not.toHaveProperty('notIssued');
      expect(dispatches).toBe(3);
      expect(await readFile(s.file, 'utf8')).not.toContain(next!.record.id);
    } finally {
      sessions.dispose();
      await app.close();
    }
  });
});
