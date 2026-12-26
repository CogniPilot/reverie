import { createHash } from 'node:crypto';
import { describe, expect, it, vi } from 'vitest';
import {
  DockerEmployeeContinuation,
  DockerEmployeeContinuationError,
  dockerContinuationFailureCauses,
  dockerContinuationDigest,
  type DockerContinuationAuthority,
  type DockerContinuationStore,
  type DockerContainerObservation,
} from '../src/docker-employee-continuation.js';
import type {
  DockerEmployeeContinuationRecord,
  DockerEmployeeBinding,
  DockerEmployeePool,
} from '../src/docker-employee-continuation-data.js';
import {
  DockerEmployeePlanReplacementWorkRecord,
  DockerEmployeeContinuationRecord as ContinuationRecordSchema,
} from '../src/docker-employee-continuation-data.js';
const eid = '10000000-0000-4000-8000-000000000001',
  sid = '20000000-0000-4000-8000-000000000002';
const oid = '30000000-0000-4000-8000-000000000003',
  cid = 'c'.repeat(64),
  destCid = 'd'.repeat(64),
  image = 'sha256:' + 'e'.repeat(64);
const destinationImage = 'sha256:' + '9'.repeat(64);
function fixture() {
  const poolPolicy = {
    memoryMaxBytes: 48 * 1024 ** 3,
    swapMaxBytes: 0,
    pidsMax: 8192,
    cpuWeight: 100,
    allowedCpus: [0, 1],
  };
  const policy = {
    memoryMaxBytes: 48 * 1024 ** 3,
    memoryHighBytes: 16 * 1024 ** 3,
    swapMaxBytes: 0,
    pidsMax: 512,
    cpuWeight: 100,
    allowedCpus: [0, 1],
    pool: poolPolicy,
  };
  const original = {
    containerId: cid,
    imageId: image,
    deployment: 'synthetic-native',
    employeeId: eid,
    sessionId: sid,
    home: {
      type: 'bind' as const,
      source: '/synthetic-retained-home',
      destination: '/home/agent' as const,
      readWrite: true as const,
    },
    mountDigest: 'a'.repeat(64),
    storageDigest: '7'.repeat(64),
    configurationDigest: 'b'.repeat(64),
  };
  let row: DockerEmployeeContinuationRecord | undefined,
    binding: DockerEmployeeBinding | undefined,
    pool: DockerEmployeePool | null = null;
  let destination: DockerContainerObservation | null = null,
    actor = true,
    office = true,
    sourceRunning = false;
  const subject = {
    employeeId: eid,
    sessionId: sid,
    sessionGeneration: 7,
    owner: 'synthetic-owner',
    sourceDigest: 'f'.repeat(64),
    providerSourceDigest: '7'.repeat(64),
    onVacation: true,
    desiredRunning: false,
  };
  const journal: string[] = [];
  const authority: DockerContinuationAuthority = {
    owner: subject.owner,
    require() {
      if (!actor) throw Error('revoked');
    },
    requireOffice() {
      if (!office) throw Error('office permission required');
    },
  };
  const store: DockerContinuationStore = {
    subject: () => ({ ...subject }),
    existingSubject: (_id, record) =>
      record.version !== 1 && record.providerSourceDigest === subject.providerSourceDigest ? { ...subject } : undefined,
    policy: () => structuredClone(policy),
    record: () => row,
    async replace(before, next, current) {
      current();
      expect(row).toEqual(before);
      journal.push(next.phase);
      row = structuredClone(next);
    },
    async enterOffice(_subject, current) {
      current();
      subject.onVacation = false;
      subject.desiredRunning = true;
    },
    async bind(_row, next, current) {
      current();
      binding = structuredClone(next);
    },
  };
  const engine = {
    image: vi.fn(async () => ({
      imageId: destinationImage,
      sourceImageId: image,
      clientManifestDigest: '4'.repeat(64),
    })),
    observeSource: vi.fn(async () => ({
      original: structuredClone(original),
      state: sourceRunning ? ('running' as const) : ('stopped' as const),
    })),
    validateCapabilities: vi.fn(async () => {}),
    preparePool: vi.fn(async () => {
      expect(row?.phase).toBe('pool-issued');
      pool = {
        containerId: '1'.repeat(64),
        cgroupParent: '/synthetic-box-parent',
        policyDigest: dockerContinuationDigest(policy.pool),
        physicalDigest: '2'.repeat(64),
      };
    }),
    observePool: vi.fn(async () => (pool ? structuredClone(pool) : null)),
    createDestination: vi.fn(async () => {
      expect(row?.phase).toBe('destination-issued');
      expect(sourceRunning).toBe(false);
      destination = {
        original: {
          ...structuredClone(original),
          containerId: destCid,
          imageId: destinationImage,
          deployment: 'synthetic-boxed',
          configurationDigest: '3'.repeat(64),
        },
        state: 'stopped',
        resources: null,
        provider: { kind: 'absent' },
        credentialDigest: null,
        neverStarted: true,
      };
    }),
    observeDestination: vi.fn(async () => (destination ? structuredClone(destination) : null)),
    start: vi.fn(async () => {
      expect(row?.phase).toBe('start-issued');
      expect(row?.destination?.containerId).toBe(destCid);
      destination = { ...destination!, state: 'running', neverStarted: undefined };
    }),
    configureResources: vi.fn(async () => {
      expect(row?.phase).toBe('resources-issued');
      destination = { ...destination!, resources: structuredClone(policy) };
    }),
    provisionIdentity: vi.fn(async (_row: DockerEmployeeContinuationRecord, token: string) => {
      expect(row?.phase).toBe('identity-issued');
      destination = { ...destination!, credentialDigest: createHash('sha256').update(token).digest('hex') };
    }),
  };
  const provider = {
    launch: vi.fn(async () => {
      expect(row?.phase).toBe('provider-issued');
      destination = { ...destination!, provider: { kind: 'running', operationId: oid, sessionId: sid } };
    }),
  };
  const identity = { issue: vi.fn(() => 'synthetic-fixed-credential') };
  const request = {
    operationId: oid,
    sessionId: sid,
    sessionGeneration: 7,
    containerId: cid,
    imageId: image,
    expectedPolicyDigest: dockerContinuationDigest(policy),
    expectedDestinationImageId: destinationImage,
    enterOffice: true,
  };
  const make = () => new DockerEmployeeContinuation(store, engine, provider, identity);
  return {
    service: make(),
    make,
    engine,
    provider,
    identity,
    request,
    authority,
    policy,
    subject,
    journal,
    store,
    original,
    setRecord: (value: DockerEmployeeContinuationRecord) => {
      row = structuredClone(value);
    },
    record: () => row,
    binding: () => binding,
    destination: () => destination,
    pool: () => pool,
    setDestination: (next: DockerContainerObservation) => {
      destination = next;
    },
    setPool: (next: DockerEmployeePool) => {
      pool = next;
    },
    startSource: () => {
      sourceRunning = true;
    },
    revoke: () => {
      actor = false;
    },
    revokeOffice: () => {
      office = false;
    },
  };
}
describe('owned boxed Docker employee continuation', () => {
  it('round-trips explicit legacy and current formats and rejects ambiguous source contracts', async () => {
    const f = fixture();
    await f.service.begin(eid, f.request, f.authority);
    const current = f.record()!;
    expect(current.version).toBe(2);
    expect(ContinuationRecordSchema.parse(JSON.parse(JSON.stringify(current)))).toEqual(current);
    const { providerSourceDigest: _source, ...common } = current as Extract<
      DockerEmployeeContinuationRecord,
      { version: 2 }
    >;
    const legacy = { ...common, version: 1, purpose: 'docker-employee-continuation-v1' };
    expect(ContinuationRecordSchema.parse(JSON.parse(JSON.stringify(legacy)))).toEqual(legacy);
    for (const invalid of [
      { ...current, providerSourceDigest: undefined },
      { ...current, providerSourceDigest: 'not-a-digest' },
      { ...current, purpose: 'docker-employee-continuation-v1' },
      { ...legacy, providerSourceDigest: _source },
      { ...legacy, purpose: 'docker-employee-continuation-v2' },
      { ...current, version: 3 },
    ])
      expect(ContinuationRecordSchema.safeParse(invalid).success).toBe(false);
  });
  it('reports one bounded failure without secrets, including frames after a large command message', () => {
    const error = Object.assign(new Error('PRIVATE-TOKEN'), { code: 'EACCES' });
    error.stack = 'PRIVATE-TOKEN\n'.repeat(3000) + '    at launch (/private/path/tmux-manager.js:2703:11)';
    expect(dockerContinuationFailureCauses(error)).toEqual([
      { errorType: 'Error', errno: 'EACCES', locations: [{ module: 'tmux-manager', line: 2703, column: 11 }] },
    ]);
    expect(JSON.stringify(dockerContinuationFailureCauses(error))).not.toMatch(/PRIVATE-TOKEN|private\/path/);
  });
  it('bounds cyclic causes and refuses arbitrary names, codes and stack filenames', () => {
    const error = Object.assign(new Error('SECRET'), {
      name: 'SECRET-NAME',
      code: 'SECRET-CODE',
      stack: 'Error\n at f (/SECRET-FILE.js:1:1)',
      cause: undefined as unknown,
    });
    error.cause = error;
    expect(dockerContinuationFailureCauses(error)).toEqual([{ errorType: 'OtherError', locations: [] }]);
    const hostile = Object.defineProperty({}, 'stack', {
      get() {
        throw Error('SECRET');
      },
    });
    expect(dockerContinuationFailureCauses(hostile)).toEqual([{ errorType: 'UninspectableError', locations: [] }]);
  });
  it('a failing reporter cannot release a failed provider attempt or dispatch it again', async () => {
    const f = fixture();
    f.provider.launch.mockRejectedValue(new Error('PRIVATE-TOKEN'));
    const reporter = vi.fn(
      (_failure: Parameters<NonNullable<ConstructorParameters<typeof DockerEmployeeContinuation>[4]>>[0]) => {
        throw Error('report sink unavailable');
      }
    );
    const service = new DockerEmployeeContinuation(f.store, f.engine, f.provider, f.identity, reporter);
    const failed = await service.begin(eid, f.request, f.authority);
    expect(failed).toMatchObject({ state: 'held', phase: 'provider-issued', allowedActions: ['observe'] });
    expect(reporter).toHaveBeenCalledOnce();
    expect(reporter.mock.calls[0]?.[0]).toMatchObject({ employeeId: eid, operationId: oid, phase: 'provider-issued' });
    expect(JSON.stringify(reporter.mock.calls)).not.toContain('PRIVATE-TOKEN');
    await service.observe(eid, oid, f.authority);
    expect(reporter).toHaveBeenCalledOnce();
    expect(f.provider.launch).toHaveBeenCalledOnce();
  });
  it('retains original stopped and journals NEW destination/pool and every effect before dispatch', async () => {
    const f = fixture();
    expect(await f.service.begin(eid, f.request, f.authority)).toMatchObject({ state: 'ready', phase: 'ready' });
    expect(f.journal).toEqual([
      'staged',
      'office-issued',
      'office-ready',
      'pool-issued',
      'pool-ready',
      'destination-issued',
      'destination-ready',
      'start-issued',
      'container-running',
      'resources-issued',
      'resources-ready',
      'identity-issued',
      'identity-ready',
      'provider-issued',
      'ready',
    ]);
    expect(f.record()!.original).toEqual(f.original);
    expect(f.binding()).toMatchObject({
      sessionId: sid,
      sessionGeneration: 7,
      containerId: destCid,
      imageId: destinationImage,
    });
    expect(f.record()!.destination!.home).toEqual(f.original.home);
    expect(f.engine.start).toHaveBeenCalledOnce();
    expect(f.provider.launch).toHaveBeenCalledOnce();
  });
  it.each(['preparePool', 'createDestination', 'start', 'configureResources', 'provisionIdentity'] as const)(
    'lost %s reply is inspected on the same original, never retransmitted',
    async (effect) => {
      const f = fixture(),
        original = f.engine[effect].getMockImplementation()!;
      f.engine[effect].mockImplementationOnce(async (...args: unknown[]) => {
        await Reflect.apply(original, undefined, args);
        throw Error('partial reply');
      });
      expect((await f.service.begin(eid, f.request, f.authority)).state).toBe('held');
      const counts = new Map(
        ['preparePool', 'createDestination', 'start', 'configureResources', 'provisionIdentity'].map((name) => [
          name,
          vi.mocked(f.engine[name as typeof effect]).mock.calls.length,
        ])
      );
      expect((await f.service.observe(eid, oid, f.authority)).state).toBe('pending');
      for (const name of [
        'preparePool',
        'createDestination',
        'start',
        'configureResources',
        'provisionIdentity',
      ] as const)
        expect(f.engine[name]).toHaveBeenCalledTimes(counts.get(name)!);
      expect(f.provider.launch).not.toHaveBeenCalled();
      expect((await f.service.begin(eid, f.request, f.authority)).state).toBe('ready');
      expect(f.engine[effect]).toHaveBeenCalledOnce();
    }
  );
  it.each([
    'DOCKER_CONTINUATION_CREATE_CONFIG_REJECTED',
    'DOCKER_CONTINUATION_CREATE_DEPENDENCY_MISSING',
    'DOCKER_CONTINUATION_CREATE_NAME_CONFLICT',
    'DOCKER_CONTINUATION_CREATE_UNCONFIRMED',
  ])('preserves typed create cause %s; only the same request sent again creates, once, under the same name', async (code) => {
    const f = fixture();
    f.engine.createDestination.mockImplementationOnce(async () => {
      throw new DockerEmployeeContinuationError(code);
    });
    expect(await f.service.begin(eid, f.request, f.authority)).toMatchObject({
      state: 'held',
      phase: 'destination-issued',
      code,
      allowedActions: ['observe'],
    });
    // A read issues nothing.
    expect(await f.make().observe(eid, oid, f.authority)).toMatchObject({
      state: 'held',
      phase: 'destination-issued',
      code: 'DOCKER_CONTINUATION_DESTINATION_NOT_CREATED',
      allowedActions: ['observe', 'continue'],
    });
    expect(f.engine.createDestination).toHaveBeenCalledOnce();
    expect(f.engine.start).not.toHaveBeenCalled();
    // No container exists, so the request sent again makes it. The engine's create is by the operation's fixed
    // name (`DockerEmployeeEngine.#createDestination`), so a create that did happen refuses a second one.
    expect(await f.make().begin(eid, f.request, f.authority)).toMatchObject({ state: 'ready', phase: 'ready' });
    expect(f.engine.createDestination).toHaveBeenCalledTimes(2);
    expect(f.provider.launch).toHaveBeenCalledOnce();
  });
  it('a create that was accepted after its answer was lost is found, and never made a second time', async () => {
    const f = fixture(),
      original = f.engine.createDestination.getMockImplementation()!;
    f.engine.createDestination.mockImplementationOnce(async (...args: unknown[]) => {
      await (original as (...values: unknown[]) => Promise<void>)(...args);
      throw Error('unknown accepted create');
    });
    expect(await f.service.begin(eid, f.request, f.authority)).toMatchObject({
      state: 'held',
      phase: 'destination-issued',
    });
    expect(await f.make().begin(eid, f.request, f.authority)).toMatchObject({ state: 'ready', phase: 'ready' });
    expect(f.engine.createDestination).toHaveBeenCalledOnce();
    expect(f.engine.start).toHaveBeenCalledOnce();
  });
  it('unknown provider outcome never launches twice, including after service reconstruction', async () => {
    const f = fixture();
    f.provider.launch.mockImplementationOnce(async () => {
      throw Error('dispatch may have happened');
    });
    expect(await f.service.begin(eid, f.request, f.authority)).toMatchObject({
      state: 'held',
      phase: 'provider-issued',
    });
    expect(await f.make().begin(eid, f.request, f.authority)).toMatchObject({
      state: 'held',
      phase: 'provider-issued',
    });
    expect(f.provider.launch).toHaveBeenCalledOnce();
    f.setDestination({ ...f.destination()!, provider: { kind: 'running', operationId: oid, sessionId: sid } });
    expect(await f.make().observe(eid, oid, f.authority)).toMatchObject({ state: 'ready' });
    expect(f.provider.launch).toHaveBeenCalledOnce();
  });
  it('reports an unparsable read of a ready laptop as a failed read, not as an unconfirmed effect', async () => {
    const f = fixture();
    expect(await f.service.begin(eid, f.request, f.authority)).toMatchObject({ state: 'ready', phase: 'ready' });
    // A busy box can answer a pool read with output that does not parse.
    f.engine.observePool.mockImplementationOnce(async () => JSON.parse('{"truncated'));
    expect(await f.service.observe(eid, oid, f.authority)).toMatchObject({
      state: 'held',
      phase: 'ready',
      code: 'DOCKER_CONTINUATION_UNCONFIRMED',
    });
    expect(f.provider.launch).toHaveBeenCalledOnce();
    // The next read decides again.
    expect(await f.service.observe(eid, oid, f.authority)).toMatchObject({ state: 'ready', phase: 'ready' });
  });
  it('Observe can acknowledge owned pool metadata but cannot create or start a destination', async () => {
    const f = fixture(),
      original = f.engine.preparePool.getMockImplementation()!;
    f.engine.preparePool.mockImplementationOnce(async () => {
      await original();
      throw Error('unknown');
    });
    await f.service.begin(eid, f.request, f.authority);
    expect(await f.service.observe(eid, oid, f.authority)).toMatchObject({ phase: 'pool-ready', state: 'pending' });
    expect(f.engine.preparePool).toHaveBeenCalledOnce();
    expect(f.engine.createDestination).not.toHaveBeenCalled();
    expect(f.engine.start).not.toHaveBeenCalled();
    expect(f.engine.configureResources).not.toHaveBeenCalled();
  });
  it('a second operation or foreign owner cannot take/drop the original completion', async () => {
    const f = fixture();
    await f.service.begin(eid, f.request, f.authority);
    await expect(
      f.service.begin(eid, { ...f.request, operationId: '40000000-0000-4000-8000-000000000004' }, f.authority)
    ).rejects.toMatchObject({ code: 'DOCKER_CONTINUATION_ORIGINAL_HELD' });
    await expect(f.service.observe(eid, oid, { ...f.authority, owner: 'foreign' })).rejects.toMatchObject({
      code: 'DOCKER_CONTINUATION_UNKNOWN_OPERATION',
    });
    expect(f.provider.launch).toHaveBeenCalledOnce();
  });
  it('recovery permission alone cannot end vacation or edit stored policy', async () => {
    const f = fixture();
    f.revokeOffice();
    await expect(f.service.begin(eid, f.request, f.authority)).rejects.toThrow();
    expect(f.record()).toBeUndefined();
    expect(f.engine.observeSource).not.toHaveBeenCalled();
    expect(f.subject.onVacation).toBe(true);
    await expect(
      f.service.begin(eid, { ...f.request, resources: { memoryMaxBytes: 1 } }, f.authority)
    ).rejects.toThrow();
  });
  it.each([
    'generation',
    'source-home',
    'destination-home',
    'destination-image',
    'destination-cid',
    'policy',
    'pool-physical',
    'source-running',
    'revocation',
  ] as const)('fresh %s change after destination creation prevents all later effects', async (change) => {
    const f = fixture(),
      original = f.engine.createDestination.getMockImplementation()!;
    f.engine.createDestination.mockImplementationOnce(async () => {
      await original();
      if (change === 'generation') f.subject.sessionGeneration++;
      if (change === 'source-home') f.original.home.source = '/replacement';
      if (change === 'destination-home')
        f.setDestination({
          ...f.destination()!,
          original: { ...f.destination()!.original, home: { ...f.original.home, source: '/replacement' } },
        });
      if (change === 'destination-image')
        f.setDestination({
          ...f.destination()!,
          original: { ...f.destination()!.original, imageId: 'sha256:' + '8'.repeat(64) },
        });
      if (change === 'destination-cid')
        f.setDestination({ ...f.destination()!, original: { ...f.destination()!.original, containerId: cid } });
      if (change === 'policy') f.policy.memoryMaxBytes--;
      if (change === 'pool-physical') f.setPool({ ...f.pool()!, physicalDigest: '8'.repeat(64) });
      if (change === 'source-running') f.startSource();
      if (change === 'revocation') f.revoke();
    });
    expect((await f.service.begin(eid, f.request, f.authority)).state).toBe('held');
    expect(f.engine.start).not.toHaveBeenCalled();
    expect(f.provider.launch).not.toHaveBeenCalled();
  });
  it('finite-high/pool capability denial is pre-effect and records no attempted operation', async () => {
    const f = fixture();
    f.engine.validateCapabilities.mockRejectedValueOnce(Error('actual aggregate/high capability unavailable'));
    await expect(f.service.begin(eid, f.request, f.authority)).rejects.toThrow('aggregate/high');
    expect(f.record()).toBeUndefined();
    expect(f.engine.preparePool).not.toHaveBeenCalled();
  });
  it('missing pool or mismatched actual high cannot masquerade as pending pre-effect readiness', async () => {
    const f = fixture();
    f.engine.configureResources.mockImplementationOnce(async () => {});
    expect(await f.service.begin(eid, f.request, f.authority)).toMatchObject({
      phase: 'resources-issued',
      state: 'held',
      code: 'DOCKER_CONTINUATION_RESOURCES_UNCONFIRMED',
    });
    expect(f.provider.launch).not.toHaveBeenCalled();
    expect(f.engine.provisionIdentity).not.toHaveBeenCalled();
    await f.service.observe(eid, oid, f.authority);
    expect(f.engine.configureResources).toHaveBeenCalledOnce();
  });
});

describe('same original proven-unissued helper continuation', () => {
  it('Observe never starts a created leaf helper; fresh protected continuation completes its one start', async () => {
    const f = fixture();
    f.engine.configureResources.mockImplementationOnce(async () => {
      f.record()!.tasks = [
        {
          role: 'leaf-helper',
          name: 'reverie-boxed-leaf-' + oid,
          imageId: 'sha256:' + '9'.repeat(64),
          configurationDigest: '8'.repeat(64),
          phase: 'created',
          containerId: '7'.repeat(64),
        },
      ];
      throw Error('authority ended before actual start');
    });
    const held = await f.service.begin(eid, f.request, f.authority);
    expect(held).toMatchObject({ phase: 'resources-issued', state: 'held', allowedActions: ['observe', 'continue'] });
    await f.service.observe(eid, oid, f.authority);
    expect(f.engine.configureResources).toHaveBeenCalledOnce();
    expect(f.provider.launch).not.toHaveBeenCalled();
    expect(await f.service.begin(eid, f.request, f.authority)).toMatchObject({ state: 'ready' });
    expect(f.engine.configureResources).toHaveBeenCalledTimes(2);
    expect(f.engine.start).toHaveBeenCalledOnce();
    expect(f.engine.createDestination).toHaveBeenCalledOnce();
    expect(f.provider.launch).toHaveBeenCalledOnce();
  });
  it('an issued leaf with unknown ACK cannot be promoted to known-unissued on a fresh effect request', async () => {
    const f = fixture();
    f.engine.configureResources.mockImplementationOnce(async () => {
      f.record()!.tasks = [
        {
          role: 'leaf-helper',
          name: 'reverie-boxed-leaf-' + oid,
          imageId: 'sha256:' + '9'.repeat(64),
          configurationDigest: '8'.repeat(64),
          phase: 'start-issued',
          containerId: '7'.repeat(64),
        },
      ];
      throw Error('unknown actual start reply');
    });
    await f.service.begin(eid, f.request, f.authority);
    expect((await f.service.begin(eid, f.request, f.authority)).state).toBe('held');
    expect(f.engine.configureResources).toHaveBeenCalledOnce();
    expect(f.provider.launch).not.toHaveBeenCalled();
  });
});

describe('a resource writer that failed terminally', () => {
  const leaf = (extra: Record<string, unknown>) =>
    ({
      role: 'leaf-helper',
      name: 'reverie-boxed-leaf-' + oid,
      imageId: 'sha256:' + '9'.repeat(64),
      configurationDigest: '8'.repeat(64),
      ...extra,
    }) as NonNullable<DockerEmployeeContinuationRecord['tasks']>[number];
  const failed = (failure: string, attempt?: number) =>
    leaf({ phase: 'failed', containerId: '7'.repeat(64), exitCode: 1, failure, ...(attempt ? { attempt } : {}) });
  it('holds with a sentence after three lost reads and is rerun by the same request sent again', async () => {
    const f = fixture();
    f.engine.configureResources.mockImplementationOnce(async () => {
      f.record()!.tasks = [failed('lost-process', 3)];
      throw new DockerEmployeeContinuationError('DOCKER_RESOURCE_HELPER_RETRY_EXHAUSTED');
    });
    const held = await f.service.begin(eid, f.request, f.authority);
    expect(held).toMatchObject({
      phase: 'resources-issued',
      state: 'held',
      code: 'DOCKER_RESOURCE_HELPER_RETRY_EXHAUSTED',
      allowedActions: ['observe', 'continue', 'retry', 'rebuild-preview'],
    });
    expect(held.message).toContain('three times in a row');
    // A read-only check names the same hold and starts nothing.
    const seen = await f.service.observe(eid, oid, f.authority);
    expect(seen).toMatchObject({
      state: 'held',
      code: 'DOCKER_RESOURCE_HELPER_RETRY_PENDING',
      allowedActions: ['observe', 'continue', 'retry', 'rebuild-preview'],
    });
    expect(seen.message).toContain('nothing is stuck');
    expect(f.engine.configureResources).toHaveBeenCalledOnce();
    expect(await f.service.begin(eid, f.request, f.authority)).toMatchObject({ state: 'ready' });
    expect(f.engine.configureResources).toHaveBeenCalledTimes(2);
    expect(f.engine.start).toHaveBeenCalledOnce();
    expect(f.engine.createDestination).toHaveBeenCalledOnce();
  });
  it.each([
    ['refused', 'DOCKER_RESOURCE_HELPER_REFUSED'],
    ['close-unconfirmed', 'DOCKER_RESOURCE_HELPER_CLOSE_UNCONFIRMED'],
    ['unknown', 'DOCKER_RESOURCE_HELPER_FAILURE_UNKNOWN'],
  ])('holds a %s failure for a rebuild and never reruns it', async (failure, code) => {
    const f = fixture();
    f.engine.configureResources.mockImplementationOnce(async () => {
      f.record()!.tasks = [failed(failure)];
      throw new DockerEmployeeContinuationError(code);
    });
    const expected = { phase: 'resources-issued', state: 'held', code, allowedActions: ['observe', 'rebuild-preview'] };
    const held = await f.service.begin(eid, f.request, f.authority);
    expect(held).toMatchObject(expected);
    expect(held.message).toContain('Rebuild laptop');
    expect(await f.service.observe(eid, oid, f.authority)).toMatchObject(expected);
    expect(await f.service.begin(eid, f.request, f.authority)).toMatchObject(expected);
    expect(f.engine.configureResources).toHaveBeenCalledOnce();
    expect(f.provider.launch).not.toHaveBeenCalled();
  });
  it('offers only a rebuild once every attempt of the operation is spent', async () => {
    const f = fixture();
    f.engine.configureResources.mockImplementationOnce(async () => {
      f.record()!.tasks = [failed('lost-process', 9)];
      throw new DockerEmployeeContinuationError('DOCKER_RESOURCE_HELPER_ATTEMPTS_SPENT');
    });
    const expected = { state: 'held', code: 'DOCKER_RESOURCE_HELPER_ATTEMPTS_SPENT' };
    expect(await f.service.begin(eid, f.request, f.authority)).toMatchObject(expected);
    const seen = await f.service.observe(eid, oid, f.authority);
    expect(seen).toMatchObject({ ...expected, allowedActions: ['observe', 'rebuild-preview'] });
    expect(await f.service.begin(eid, f.request, f.authority)).toMatchObject(expected);
    expect(f.engine.configureResources).toHaveBeenCalledOnce();
  });
  it('records a started writer that exited with an error before the next request reruns it; a read never does', async () => {
    const f = fixture();
    f.engine.configureResources.mockImplementationOnce(async () => {
      f.record()!.tasks = [leaf({ phase: 'start-issued', containerId: '7'.repeat(64) })];
      throw Error('office stopped while the writer ran');
    });
    const settle = vi.fn(async () => {
      expect(f.record()!.phase).toBe('resources-issued');
      f.record()!.tasks = [failed('lost-process')];
    });
    Object.assign(f.engine, { settleResourceWriter: settle });
    await f.service.begin(eid, f.request, f.authority);
    expect((await f.service.observe(eid, oid, f.authority)).state).toBe('held');
    expect(settle).not.toHaveBeenCalled();
    expect(f.engine.configureResources).toHaveBeenCalledOnce();
    expect(await f.service.begin(eid, f.request, f.authority)).toMatchObject({ state: 'ready' });
    expect(settle).toHaveBeenCalledOnce();
    expect(f.engine.configureResources).toHaveBeenCalledTimes(2);
  });
  it('leaves a started writer that is not proved failed exactly as held as before', async () => {
    const f = fixture();
    f.engine.configureResources.mockImplementationOnce(async () => {
      f.record()!.tasks = [leaf({ phase: 'start-issued', containerId: '7'.repeat(64) })];
      throw Error('unknown actual start reply');
    });
    const settle = vi.fn(async () => {});
    Object.assign(f.engine, { settleResourceWriter: settle });
    await f.service.begin(eid, f.request, f.authority);
    expect(await f.service.begin(eid, f.request, f.authority)).toMatchObject({
      state: 'held',
      allowedActions: ['observe'],
    });
    expect(settle).toHaveBeenCalledOnce();
    expect(f.engine.configureResources).toHaveBeenCalledOnce();
  });
});

describe('existing-provider identity survives observed native thread progress', () => {
  it('observes the same running provider after native progress without replaying its original launch', async () => {
    const f = fixture();
    expect((await f.service.begin(eid, f.request, f.authority)).state).toBe('ready');
    const originalDigest = f.record()!.sourceDigest;
    f.subject.sourceDigest = '8'.repeat(64);
    const result = await f.service.observe(eid, oid, f.authority);
    expect(result.state).toBe('ready');
    expect(f.record()!.sourceDigest).toBe(originalDigest);
    expect(f.provider.launch).toHaveBeenCalledTimes(1);
    await expect(f.service.begin(eid, f.request, f.authority)).rejects.toMatchObject({
      code: 'DOCKER_CONTINUATION_ORIGINAL_HELD',
    });
    expect(f.provider.launch).toHaveBeenCalledTimes(1);
  });
  it('refuses an actual existing-provider recipe change even when the physical process remains alive', async () => {
    const f = fixture();
    await f.service.begin(eid, f.request, f.authority);
    f.subject.sourceDigest = '8'.repeat(64);
    f.subject.providerSourceDigest = '9'.repeat(64);
    await expect(f.service.observe(eid, oid, f.authority)).rejects.toMatchObject({
      code: 'DOCKER_CONTINUATION_TARGET_CHANGED',
    });
    expect(f.provider.launch).toHaveBeenCalledTimes(1);
  });
});

describe('existing-provider observation keeps its captured operation across awaits', () => {
  it('refuses a same-employee replacement operation during native observation', async () => {
    const f = fixture();
    await f.service.begin(eid, f.request, f.authority);
    f.engine.observeSource.mockImplementationOnce(async () => {
      const original = f.record()!;
      await f.store.replace(
        original,
        { ...original, request: { ...original.request, operationId: '40000000-0000-4000-8000-000000000004' } },
        () => {}
      );
      return { original: structuredClone(f.original), state: 'stopped' };
    });
    await expect(f.service.observe(eid, oid, f.authority)).resolves.toMatchObject({
      state: 'held',
      code: 'DOCKER_CONTINUATION_ORIGINAL_CHANGED',
    });
    expect(f.provider.launch).toHaveBeenCalledTimes(1);
  });
});

async function replacementReadFixture() {
  const f = fixture();
  await f.service.begin(eid, f.request, f.authority);
  const old = f.record()!,
    source = f.binding()!;
  const targetSid = '40000000-0000-4000-8000-000000000004',
    targetOp = '50000000-0000-4000-8000-000000000005';
  const id = '6'.repeat(64),
    name = (role: string) => 'reverie-boxed-' + role + '-synthetic';
  const base = { imageId: 'sha256:' + '8'.repeat(64), configurationDigest: 'a'.repeat(64) };
  const row = ContinuationRecordSchema.parse({
    ...old,
    version: 3,
    purpose: 'docker-employee-plan-replacement-v3',
    phase: 'provider-issued',
    original: old.destination,
    request: {
      ...old.request,
      sessionId: targetSid,
      sessionGeneration: source.sessionGeneration + 1,
      operationId: targetOp,
      containerId: old.destination!.containerId,
      imageId: old.destination!.imageId,
    },
    workerImage: { ...old.workerImage, sourceImageId: old.destination!.imageId },
    credentialId: '60000000-0000-4000-8000-000000000006',
    providerSourceDigest: '7'.repeat(64),
    destination: { ...old.destination, containerId: id, sessionId: targetSid, storageDigest: 'a'.repeat(64) },
    planReplacement: {
      version: 1,
      purpose: 'docker-plan-replacement-provenance-v1',
      moveId: 'synthetic-move',
      source: {
        binding: source,
        continuationDigest: dockerContinuationDigest(old),
        providerSourceDigest: '7'.repeat(64),
      },
      account: {
        id: 'anthropic-target',
        provider: 'anthropic',
        projectionDigest: 'b'.repeat(64),
        contextDigest: 'c'.repeat(64),
      },
    },
    tasks: [
      {
        ...base,
        name: name('storage'),
        role: 'storage-holder',
        phase: 'running',
        containerId: '1'.repeat(64),
        initPid: 100,
        initStartTicks: '10',
      },
      {
        ...base,
        name: name('leaf'),
        role: 'leaf-helper',
        phase: 'completed',
        containerId: '2'.repeat(64),
        resultDigest: 'd'.repeat(64),
      },
      {
        ...base,
        name: name('identity'),
        role: 'identity-helper',
        phase: 'completed',
        containerId: '3'.repeat(64),
        resultDigest: 'e'.repeat(64),
      },
    ],
  });
  return { f, row };
}
describe('explicit cross-SID plan replacement read DATA', () => {
  it('retains honest source identity and separate target/account, while legacy shapes stay strict', async () => {
    const { row } = await replacementReadFixture();
    expect(ContinuationRecordSchema.parse(JSON.parse(JSON.stringify(row)))).toEqual(row);
    expect(row.request.sessionId).not.toBe(row.original.sessionId);
    expect(row.destination!.storageDigest).not.toBe(row.original.storageDigest); // protected account mount projection changes
    const { planReplacement: _plan, ...legacy } = row as Extract<DockerEmployeeContinuationRecord, { version: 3 }>;
    expect(
      ContinuationRecordSchema.safeParse({ ...legacy, version: 2, purpose: 'docker-employee-continuation-v2' }).success
    ).toBe(false);
  });
  it('allows mutable preparation only in the private work codec, never as a Company projection', async () => {
    const { row } = await replacementReadFixture();
    for (const phase of ['staged', 'pool-issued', 'identity-ready', 'resources-issued'] as const) {
      const work = { ...row, phase, tasks: undefined, destination: undefined };
      expect(DockerEmployeePlanReplacementWorkRecord.safeParse(work).success).toBe(true);
      expect(ContinuationRecordSchema.safeParse(work).success).toBe(false);
    }
    expect(
      ContinuationRecordSchema.safeParse({ ...row, tasks: row.tasks!.map((t) => ({ ...t, phase: 'created' })) }).success
    ).toBe(false);
  });
  it.each([
    'same-sid',
    'same-op',
    'wrong-generation',
    'same-credential',
    'foreign-source',
    'foreign-home',
    'foreign-target',
    'unknown-account',
    'secret-field',
  ] as const)('rejects %s rather than normalizing provenance', async (change) => {
    const { row } = await replacementReadFixture();
    if (row.version !== 3) throw Error('replacement required');
    const value = structuredClone(row);
    if (change === 'same-sid') value.request.sessionId = value.original.sessionId;
    if (change === 'same-op') value.request.operationId = value.planReplacement.source.binding.operationId;
    if (change === 'wrong-generation') value.request.sessionGeneration++;
    if (change === 'same-credential') value.credentialId = value.planReplacement.source.binding.credentialId;
    if (change === 'foreign-source') value.planReplacement.source.binding.containerId = 'f'.repeat(64);
    if (change === 'foreign-home') value.destination!.home.source = '/different-private-home';
    if (change === 'foreign-target') value.destination!.sessionId = value.original.sessionId;
    if (change === 'unknown-account') (value.planReplacement.account as { provider: string }).provider = 'unqualified';
    if (change === 'secret-field') Object.assign(value.planReplacement.account, { token: 'synthetic-secret' });
    expect(ContinuationRecordSchema.safeParse(value).success).toBe(false);
  });
  it('refuses ordinary begin before any native or provider call for an installed v3 projection', async () => {
    const { f, row } = await replacementReadFixture();
    f.setRecord(row);
    const before = f.engine.observeDestination.mock.calls.length,
      paid = f.provider.launch.mock.calls.length;
    await expect(f.make().begin(eid, row.request, f.authority)).rejects.toThrow('PRIVATE_OWNER_REQUIRED');
    expect(f.engine.observeDestination).toHaveBeenCalledTimes(before);
    expect(f.provider.launch).toHaveBeenCalledTimes(paid);
    expect(f.record()).toEqual(row);
  });
  it('never falls back to the legacy image allowlist when the v3 image reader is absent', async () => {
    const { f, row } = await replacementReadFixture();
    f.setRecord(row);
    f.subject.sessionId = row.request.sessionId;
    f.subject.sessionGeneration = row.request.sessionGeneration;
    Object.assign(f.engine, {
      observePlanReplacementSource: vi.fn(async () => ({ original: row.original, state: 'stopped' as const })),
    });
    f.engine.image.mockClear();
    const paid = f.provider.launch.mock.calls.length;
    expect(await f.make().observe(eid, row.request.operationId, f.authority)).toMatchObject({
      state: 'held',
      code: 'DOCKER_PLAN_REPLACEMENT_IMAGE_UNAVAILABLE',
    });
    expect(f.engine.image).not.toHaveBeenCalled();
    expect(f.provider.launch).toHaveBeenCalledTimes(paid);
  });
  it('read-only genuine observation can promote provider-issued to ready, never dispatch', async () => {
    const { f, row } = await replacementReadFixture();
    f.setRecord(row);
    f.subject.sessionId = row.request.sessionId;
    f.subject.sessionGeneration = row.request.sessionGeneration;
    Object.assign(f.engine, {
      observePlanReplacementSource: vi.fn(async () => ({ original: row.original, state: 'stopped' as const })),
      existingImage: vi.fn(async () => row.workerImage),
    });
    f.engine.image.mockClear();
    f.setDestination({
      original: row.destination!,
      state: 'running',
      resources: row.policy,
      credentialDigest: createHash('sha256').update('synthetic-fixed-credential').digest('hex'),
      provider: { kind: 'running', sessionId: row.request.sessionId, operationId: row.request.operationId },
    });
    const before = f.provider.launch.mock.calls.length;
    const result = await f.make().observe(eid, row.request.operationId, f.authority);
    expect(result).toMatchObject({ phase: 'ready', state: 'ready', allowedActions: ['observe'] });
    expect(f.engine.image).not.toHaveBeenCalled();
    expect(f.provider.launch).toHaveBeenCalledTimes(before);
  });
});

describe('published original resource revision consumption', () => {
  // Service routing only. The companion controller/real Engine case earns the
  // actual private native proof; this test does not manufacture native credit.
  it('asks the fixed Engine predicate only for a published original and preserves its immutable policy', async () => {
    const f = fixture();
    await f.service.begin(eid, f.request, f.authority);
    const original = structuredClone(f.record()!);
    const actual = { ...f.policy, memoryHighBytes: 48 * 1024 ** 3 };
    f.setDestination({ ...f.destination()!, resources: actual });
    f.engine.observeDestination.mockImplementation(async () => f.destination());
    const current = vi.fn((_row, value) => value === actual);
    Object.assign(f.engine, { existingResourcePolicyCurrent: current });
    const effects = { starts: f.engine.start.mock.calls.length, launches: f.provider.launch.mock.calls.length };
    expect(await f.service.observe(eid, oid, f.authority)).toMatchObject({ state: 'ready' });
    expect(current).toHaveBeenCalledWith(expect.objectContaining({ phase: 'ready' }), actual);
    expect(f.record()).toEqual(original);
    expect({ starts: f.engine.start.mock.calls.length, launches: f.provider.launch.mock.calls.length }).toEqual(
      effects
    );
    current.mockReturnValue(false);
    expect(await f.service.observe(eid, oid, f.authority)).toMatchObject({
      state: 'held',
      code: 'DOCKER_CONTINUATION_RESOURCES_UNCONFIRMED',
    });
    f.setRecord({ ...original, phase: 'resources-issued' });
    current.mockReturnValue(true);
    current.mockClear();
    expect(await f.service.observe(eid, oid, f.authority)).toMatchObject({
      state: 'held',
      code: 'DOCKER_CONTINUATION_RESOURCES_UNCONFIRMED',
    });
    expect(current).not.toHaveBeenCalled();
    expect({ starts: f.engine.start.mock.calls.length, launches: f.provider.launch.mock.calls.length }).toEqual(
      effects
    );
  });
});
describe('a launch that cannot work, and one that died at once', () => {
  const refusal = {
    code: 'DOCKER_CONTINUATION_LOCAL_MODEL_ENDPOINT_MISSING',
    message: "Synthetic's local model endpoint 'gone' is no longer saved in this office.",
  };
  it('refuses before the launch is recorded as issued, and the same step can be continued', async () => {
    const f = fixture();
    const preflight = vi.fn(async (): Promise<typeof refusal | undefined> => refusal);
    Object.assign(f.provider, { preflight });
    const held = await f.service.begin(eid, f.request, f.authority);
    expect(held).toEqual({
      operationId: oid,
      phase: 'identity-ready',
      state: 'held',
      allowedActions: ['observe', 'continue'],
      ...refusal,
    });
    expect(preflight).toHaveBeenCalledWith(
      expect.objectContaining({ phase: 'identity-ready' }),
      { modelSocketMounted: undefined },
      expect.any(Function)
    );
    expect(f.provider.launch).not.toHaveBeenCalled();
    expect(f.binding()).toBeUndefined();
    expect(f.journal).not.toContain('provider-issued');
    expect(f.record()?.phase).toBe('identity-ready');
    // Reading it again spends nothing and still offers the step.
    expect(await f.service.observe(eid, oid, f.authority)).toMatchObject({
      state: 'pending',
      phase: 'identity-ready',
      allowedActions: ['observe', 'continue'],
    });
    expect(preflight).toHaveBeenCalledOnce();
    // Still broken: refused again, still nothing launched.
    expect(await f.service.begin(eid, f.request, f.authority)).toMatchObject({ state: 'held', ...refusal });
    expect(f.provider.launch).not.toHaveBeenCalled();
    // Repaired: the one launch happens now.
    preflight.mockResolvedValue(undefined);
    f.setDestination({ ...f.destination()!, modelSocketMounted: true });
    expect(await f.service.begin(eid, f.request, f.authority)).toMatchObject({ state: 'ready', phase: 'ready' });
    expect(preflight).toHaveBeenLastCalledWith(expect.anything(), { modelSocketMounted: true }, expect.any(Function));
    expect(f.provider.launch).toHaveBeenCalledOnce();
  });
  it('lets the provider bring the sign-in up to date after the preflight and before the launch is issued', async () => {
    const f = fixture();
    const seen: string[] = [];
    const beforeLaunch = vi.fn(async (row: { phase: string }) => {
      seen.push(row.phase, String(f.journal.includes('provider-issued')));
    });
    Object.assign(f.provider, { beforeLaunch });
    expect(await f.service.begin(eid, f.request, f.authority)).toMatchObject({ state: 'ready', phase: 'ready' });
    expect(seen).toEqual(['identity-ready', 'false']);
    expect(f.provider.launch).toHaveBeenCalledOnce();
    // A launch that was refused first never reaches it.
    const held = fixture();
    const skipped = vi.fn(async () => undefined);
    Object.assign(held.provider, { beforeLaunch: skipped, preflight: vi.fn(async () => refusal) });
    expect(await held.service.begin(eid, held.request, held.authority)).toMatchObject({ state: 'held' });
    expect(skipped).not.toHaveBeenCalled();
  });
  it('a preflight that fails outright launches nothing and leaves the step where it was', async () => {
    const f = fixture();
    Object.assign(f.provider, {
      preflight: vi.fn(async () => {
        throw Error('endpoint store unavailable');
      }),
    });
    expect(await f.service.begin(eid, f.request, f.authority)).toMatchObject({
      state: 'held',
      phase: 'identity-ready',
      code: 'DOCKER_CONTINUATION_EFFECT_UNCONFIRMED',
    });
    expect(f.provider.launch).not.toHaveBeenCalled();
    expect(f.record()?.phase).toBe('identity-ready');
  });
  it('attaches how the provider ended to the hold, and keeps it after the laptop has let go of it', async () => {
    const f = fixture();
    const exit = {
      status: 1,
      signal: null,
      lines: ['Reverie Admin Harness could not start: Reverie API rejected the session lookup', 'Pane is dead (status 1)'],
    };
    f.provider.launch.mockImplementation(async () => {
      f.setDestination({ ...f.destination()!, provider: { kind: 'exited', exit } });
    });
    const held = await f.service.begin(eid, f.request, f.authority);
    expect(held).toEqual({
      operationId: oid,
      phase: 'provider-issued',
      state: 'held',
      allowedActions: ['observe'],
      code: 'DOCKER_CONTINUATION_PROVIDER_UNCONFIRMED',
      providerExit: exit,
    });
    // The laptop keeps the dead pane only for a bounded time.
    f.setDestination({ ...f.destination()!, provider: { kind: 'absent' } });
    expect(await f.service.observe(eid, oid, f.authority)).toMatchObject({
      state: 'held',
      code: 'DOCKER_CONTINUATION_PROVIDER_UNCONFIRMED',
      providerExit: exit,
    });
    // An exited provider is never a second launch, whoever asks.
    expect(await f.service.begin(eid, f.request, f.authority)).toMatchObject({ state: 'held', providerExit: exit });
    expect(f.provider.launch).toHaveBeenCalledOnce();
    // A provider seen running again owes nobody the old exit.
    f.setDestination({ ...f.destination()!, provider: { kind: 'running', operationId: oid, sessionId: sid } });
    const ready = await f.service.observe(eid, oid, f.authority);
    expect(ready).toMatchObject({ state: 'ready', phase: 'ready' });
    expect(ready.providerExit).toBeUndefined();
    f.setDestination({ ...f.destination()!, provider: { kind: 'absent' } });
    expect((await f.service.observe(eid, oid, f.authority)).providerExit).toBeUndefined();
  });
  it('offers recovery for an exited ready provider without holding the rebuild interlock', async () => {
    const f = fixture();
    expect(await f.service.begin(eid, f.request, f.authority)).toMatchObject({ state: 'ready', phase: 'ready' });
    const exit = { status: 1, signal: null, lines: ['Pane exited.'] };
    const started = Promise.withResolvers<void>();
    const release = Promise.withResolvers<void>();
    f.engine.observeDestination.mockImplementationOnce(async () => {
      started.resolve();
      await release.promise;
      return { ...f.destination()!, provider: { kind: 'exited', exit } };
    });
    const observed = f.service.observe(eid, oid, f.authority);
    await started.promise;
    expect(f.service.flightActive(eid)).toBe(false);
    release.resolve();
    expect(await observed).toMatchObject({
      phase: 'ready',
      state: 'held',
      code: 'DOCKER_CONTINUATION_PROVIDER_UNCONFIRMED',
      allowedActions: ['observe', 'rebuild-preview'],
      providerExit: exit,
    });
    expect(f.provider.launch).toHaveBeenCalledOnce();
  });
  it('a retained dead pane before any launch is still a foreign provider', async () => {
    const f = fixture();
    const start = f.engine.start.getMockImplementation()!;
    f.engine.start.mockImplementation(async () => {
      await start();
      f.setDestination({
        ...f.destination()!,
        provider: { kind: 'exited', exit: { status: 1, signal: null, lines: [] } },
      });
    });
    expect(await f.service.begin(eid, f.request, f.authority)).toMatchObject({
      state: 'held',
      code: 'DOCKER_CONTINUATION_FOREIGN_PROVIDER',
    });
    expect(f.provider.launch).not.toHaveBeenCalled();
  });
});

describe('limits put back without stopping a laptop', () => {
  const task = (role: string, extra: Record<string, unknown>) =>
    ({
      role,
      name: 'reverie-boxed-' + role + '-' + '6'.repeat(64),
      imageId: 'sha256:' + '9'.repeat(64),
      configurationDigest: '8'.repeat(64),
      ...extra,
    }) as NonNullable<DockerEmployeeContinuationRecord['tasks']>[number];
  const anchor = task('anchor', {
    phase: 'running',
    containerId: '1'.repeat(64),
    initPid: 100,
    initStartTicks: '10',
  });
  const started = task('pool-helper', { phase: 'start-issued', containerId: '7'.repeat(64) });

  it('records a set-up’s failed pool writer before the pool is read, then prepares the pool again', async () => {
    const f = fixture();
    f.engine.preparePool.mockImplementationOnce(async () => {
      f.record()!.tasks = [anchor, started];
      throw new DockerEmployeeContinuationError('DOCKER_RESOURCE_HELPER_FAILED');
    });
    const settle = vi.fn(async () => {
      expect(f.record()!.phase).toBe('pool-issued');
      f.record()!.tasks = [
        anchor,
        task('pool-helper', { phase: 'failed', containerId: '7'.repeat(64), exitCode: 1, failure: 'refused' }),
      ];
    });
    Object.assign(f.engine, { settlePoolWriter: settle });
    expect(await f.service.begin(eid, f.request, f.authority)).toMatchObject({
      phase: 'pool-issued',
      state: 'held',
      allowedActions: ['observe', 'continue'],
    });
    // A read names the hold, offers the request again and records nothing.
    expect(await f.service.observe(eid, oid, f.authority)).toMatchObject({
      state: 'held',
      code: 'DOCKER_CONTINUATION_POOL_UNCONFIRMED',
      allowedActions: ['observe', 'continue'],
    });
    expect(settle).not.toHaveBeenCalled();
    expect(f.engine.preparePool).toHaveBeenCalledOnce();
    expect(await f.service.begin(eid, f.request, f.authority)).toMatchObject({ state: 'ready' });
    expect(settle).toHaveBeenCalledOnce();
    expect(f.engine.preparePool).toHaveBeenCalledTimes(2);
  });

  it('never prepares the pool again beside a pool writer that is not proved failed', async () => {
    const f = fixture();
    f.engine.preparePool.mockImplementationOnce(async () => {
      f.record()!.tasks = [anchor, started];
      throw Error('unknown actual start reply');
    });
    f.engine.preparePool.mockImplementationOnce(async () => {
      throw new DockerEmployeeContinuationError('DOCKER_RESOURCE_POOL_WRITER_UNCONFIRMED');
    });
    Object.assign(f.engine, { settlePoolWriter: vi.fn(async () => {}) });
    await f.service.begin(eid, f.request, f.authority);
    expect(await f.service.begin(eid, f.request, f.authority)).toMatchObject({
      phase: 'pool-issued',
      state: 'held',
      code: 'DOCKER_RESOURCE_POOL_WRITER_UNCONFIRMED',
    });
    expect(f.provider.launch).not.toHaveBeenCalled();
  });

  async function published() {
    const f = fixture();
    expect((await f.service.begin(eid, f.request, f.authority)).state).toBe('ready');
    const repairResources = vi.fn(async () => {
      f.setDestination({ ...f.destination()!, resources: structuredClone(f.policy) });
    });
    Object.assign(f.engine, { repairResources });
    const effects = () =>
      [f.engine.preparePool, f.engine.createDestination, f.engine.start, f.engine.configureResources, f.provider.launch].map(
        (mock) => mock.mock.calls.length
      );
    return { f, repairResources, effects: effects(), count: effects };
  }

  it('keeps a published laptop held when its storage setup is unconfirmed', async () => {
    const { f, effects, count } = await published();
    const observeStorage = vi.fn(async () => 'unissued' as const);
    Object.assign(f.engine, { observeStorage });
    expect(await f.service.observe(eid, oid, f.authority)).toMatchObject({
      phase: 'ready', state: 'held', code: 'DOCKER_CONTINUATION_STORAGE_UNCONFIRMED',
      allowedActions: ['observe'],
    });
    expect(count()).toEqual(effects);
  });

  it('shares a stopped-laptop observation across overlapping reads', async () => {
    const { f, effects, count } = await published();
    f.setDestination({ ...f.destination()!, state: 'stopped', provider: { kind: 'absent' } });
    const entered = Promise.withResolvers<void>();
    const release = Promise.withResolvers<void>();
    f.engine.observePool.mockImplementationOnce(async () => {
      entered.resolve();
      await release.promise;
      return structuredClone(f.pool());
    });
    const first = f.service.observe(eid, oid, f.authority);
    await entered.promise;
    const second = f.service.observe(eid, oid, f.authority);
    let allowed = true;
    const revoked = f.service.observe(eid, oid, {
      ...f.authority,
      require: () => {
        if (!allowed) throw Error('Observation grant expired');
      },
    });
    const refusal = expect(revoked).rejects.toThrow('Observation grant expired');
    allowed = false;
    release.resolve();
    const held = {
      phase: 'ready', state: 'held', code: 'DOCKER_CONTINUATION_CONTAINER_STOPPED',
      allowedActions: ['observe'],
    };
    await expect(first).resolves.toMatchObject(held);
    await expect(second).resolves.toMatchObject(held);
    await refusal;
    expect(count()).toEqual(effects);
  });

  it('offers the pool repair for a running laptop whose shared pool is unconfirmed, and writes no leaf before it', async () => {
    const { f, repairResources, effects, count } = await published();
    const pool = f.pool()!;
    f.engine.observePool.mockImplementation(async () => null);
    const held = await f.service.observe(eid, oid, f.authority);
    expect(held).toMatchObject({
      phase: 'ready',
      state: 'held',
      code: 'DOCKER_CONTINUATION_POOL_UNCONFIRMED',
      allowedActions: ['observe', 'repair-pool'],
    });
    expect(held.message).toContain('docker-pool/repair');
    // A laptop repair does not write the pool, and leaves the laptop's own limits alone until the pool is confirmed.
    expect(await f.service.repair(eid, oid, f.authority)).toMatchObject({ state: 'held', allowedActions: ['observe', 'repair-pool'] });
    expect(repairResources).not.toHaveBeenCalled();
    f.engine.observePool.mockImplementation(async () => structuredClone(pool));
    expect(await f.service.observe(eid, oid, f.authority)).toMatchObject({ state: 'ready' });
    expect(count()).toEqual(effects);
  });

  it.each([
    ['limits the kernel no longer shows', null, 'DOCKER_CONTINUATION_RESOURCES_UNCONFIRMED'],
    ['an acknowledgement that is gone', 'DOCKER_RESOURCE_LEAF_ACK_MISSING', 'DOCKER_RESOURCE_LEAF_ACK_MISSING'],
  ] as const)('puts a running laptop’s own limits back in place for %s', async (_name, thrown, code) => {
    const { f, repairResources, effects, count } = await published();
    const ready = f.destination()!;
    if (thrown)
      f.engine.observeDestination.mockImplementation(async () => {
        if (f.destination()!.resources) return structuredClone(f.destination());
        throw new DockerEmployeeContinuationError(thrown);
      });
    f.setDestination({ ...ready, resources: null });
    const held = await f.service.observe(eid, oid, f.authority);
    expect(held).toMatchObject({ phase: 'ready', state: 'held', code, allowedActions: ['observe', 'repair'] });
    expect(held.message).toContain('docker-continuation/repair');
    expect(repairResources).not.toHaveBeenCalled();
    const record = structuredClone(f.record());
    expect(await f.service.repair(eid, oid, f.authority)).toMatchObject({ phase: 'ready', state: 'ready' });
    expect(repairResources).toHaveBeenCalledOnce();
    // Nothing of the set-up is issued again, and the record is exactly as it was.
    expect(count()).toEqual(effects);
    expect(f.record()).toEqual(record);
    expect(f.journal.filter((phase) => phase === 'provider-issued')).toHaveLength(1);
  });

  it('reports a refused repair as a hold and leaves the laptop as it was', async () => {
    const { f, repairResources, effects, count } = await published();
    f.setDestination({ ...f.destination()!, resources: null });
    repairResources.mockImplementationOnce(async () => {
      throw new DockerEmployeeContinuationError('DOCKER_RESOURCE_HELPER_FAILED');
    });
    expect(await f.service.repair(eid, oid, f.authority)).toMatchObject({
      phase: 'ready',
      state: 'held',
      code: 'DOCKER_RESOURCE_HELPER_FAILED',
    });
    expect(count()).toEqual(effects);
    // The read after it offers the repair again.
    expect(await f.service.observe(eid, oid, f.authority)).toMatchObject({ allowedActions: ['observe', 'repair'] });
  });

  it('repairs only a laptop whose set-up has finished, under the authority of its own record', async () => {
    const f = fixture();
    const repairResources = vi.fn(async () => {});
    Object.assign(f.engine, { repairResources });
    f.engine.preparePool.mockImplementationOnce(async () => {
      throw new DockerEmployeeContinuationError('DOCKER_RESOURCE_HELPER_FAILED');
    });
    await f.service.begin(eid, f.request, f.authority);
    await expect(f.service.repair(eid, oid, f.authority)).rejects.toMatchObject({
      code: 'DOCKER_RESOURCE_REPAIR_SCOPE_UNSUPPORTED',
    });
    await expect(f.service.repair(eid, '40000000-0000-4000-8000-000000000004', f.authority)).rejects.toMatchObject({
      code: 'DOCKER_CONTINUATION_UNKNOWN_OPERATION',
    });
    f.revoke();
    await expect(f.service.repair(eid, oid, f.authority)).rejects.toThrow('revoked');
    expect(repairResources).not.toHaveBeenCalled();
  });
});

describe('a create or start recorded as issued that left nothing behind', () => {
  // The office's own words for what the pool read before a create throws on a busy box (docker-engine-command.ts
  // `ResourceProbeReadRace`, wrapped by the resource controller after its repeated reads).
  const lostRead = () => new DockerEmployeeContinuationError('DOCKER_RESOURCE_PROBE_PROCESS_EXITED', 409);

  it('holds a create whose pool read failed as retryable, and the same request sent again makes the laptop', async () => {
    const f = fixture();
    f.engine.createDestination.mockImplementationOnce(async () => {
      throw lostRead();
    });
    const first = await f.service.begin(eid, f.request, f.authority);
    expect(first).toMatchObject({
      state: 'held',
      phase: 'destination-issued',
      code: 'DOCKER_RESOURCE_PROBE_PROCESS_EXITED',
    });
    expect(first.allowedActions).toEqual(['observe', 'continue']);
    expect(f.destination()).toBeNull();
    // A read issues nothing, and says what the request sent again does.
    const seen = await f.service.observe(eid, oid, f.authority);
    expect(seen).toMatchObject({ state: 'held', code: 'DOCKER_CONTINUATION_DESTINATION_NOT_CREATED' });
    expect(seen.allowedActions).toEqual(['observe', 'continue']);
    expect(f.engine.createDestination).toHaveBeenCalledOnce();
    // The supervisor's or the owner's continue, in a new office process too.
    expect(await f.make().begin(eid, f.request, f.authority)).toMatchObject({ state: 'ready', phase: 'ready' });
    expect(f.engine.createDestination).toHaveBeenCalledTimes(2);
    expect(f.engine.start).toHaveBeenCalledOnce();
    expect(f.provider.launch).toHaveBeenCalledOnce();
  });

  it('issues one create again per request, and a create that fails again stays retryable', async () => {
    const f = fixture();
    f.engine.createDestination.mockImplementation(async () => {
      throw lostRead();
    });
    await f.service.begin(eid, f.request, f.authority);
    const again = await f.service.begin(eid, f.request, f.authority);
    expect(again).toMatchObject({ state: 'held', phase: 'destination-issued' });
    expect(again.allowedActions).toContain('continue');
    expect(f.engine.createDestination).toHaveBeenCalledTimes(2);
  });

  it('starts again a laptop that was recorded as started and never ran', async () => {
    const f = fixture();
    f.engine.start.mockImplementationOnce(async () => {
      throw Error('start answer lost');
    });
    expect(await f.service.begin(eid, f.request, f.authority)).toMatchObject({
      state: 'held',
      phase: 'start-issued',
    });
    const seen = await f.service.observe(eid, oid, f.authority);
    expect(seen).toMatchObject({ state: 'held', code: 'DOCKER_CONTINUATION_START_NOT_ISSUED' });
    expect(seen.allowedActions).toEqual(['observe', 'continue']);
    expect(f.engine.start).toHaveBeenCalledOnce();
    expect(await f.make().begin(eid, f.request, f.authority)).toMatchObject({ state: 'ready', phase: 'ready' });
    expect(f.engine.start).toHaveBeenCalledTimes(2);
  });

  it('never starts again a laptop that ran and stopped', async () => {
    const f = fixture();
    f.engine.start.mockImplementationOnce(async () => {
      f.setDestination({ ...f.destination()!, state: 'stopped', neverStarted: undefined });
      throw Error('exited at once');
    });
    await f.service.begin(eid, f.request, f.authority);
    const again = await f.service.begin(eid, f.request, f.authority);
    expect(again).toMatchObject({ state: 'held', code: 'DOCKER_CONTINUATION_START_UNCONFIRMED' });
    expect(again.allowedActions).toEqual(['observe']);
    expect(f.engine.start).toHaveBeenCalledOnce();
  });

  it('a lost container after its creation was recorded is not made again', async () => {
    const f = fixture();
    expect(await f.service.begin(eid, f.request, f.authority)).toMatchObject({ state: 'ready' });
    f.setDestination(null as unknown as DockerContainerObservation);
    const held = await f.service.begin(eid, f.request, f.authority);
    expect(held).toMatchObject({ code: 'DOCKER_CONTINUATION_DESTINATION_UNCONFIRMED' });
    expect(held.allowedActions).toEqual(['observe']);
    expect(f.engine.createDestination).toHaveBeenCalledOnce();
  });
});

describe('an office restart in the middle of a set-up step', () => {
  /** Each effect of a set-up, by the mock that carries it out. */
  const effects = (f: ReturnType<typeof fixture>) =>
    ({
      preparePool: f.engine.preparePool,
      createDestination: f.engine.createDestination,
      start: f.engine.start,
      configureResources: f.engine.configureResources,
      provisionIdentity: f.engine.provisionIdentity,
      launch: f.provider.launch,
    }) as Record<string, ReturnType<typeof vi.fn>>;

  it.each(['preparePool', 'createDestination', 'start', 'configureResources', 'provisionIdentity', 'launch'])(
    'leaves a record that the next office continues after %s, without repeating a launch',
    async (step) => {
      const f = fixture();
      const effect = effects(f)[step]!;
      const original = effect.getMockImplementation()!;
      // The office stops for good while this effect is in flight: it never returns.
      effect.mockImplementationOnce(async (...args: unknown[]) => {
        await (original as (...values: unknown[]) => Promise<void>)(...args);
        await new Promise(() => {});
      });
      void f.service.begin(eid, f.request, f.authority).catch(() => undefined);
      for (let tries = 0; tries < 200 && effect.mock.calls.length === 0; tries++)
        await new Promise((resolve) => setTimeout(resolve, 1));
      expect(effect).toHaveBeenCalledOnce();
      expect(f.service.flightSince(eid)).toEqual(expect.any(Number));
      // A new office process reads the record and goes on from it.
      const next = f.make();
      const result = await next.begin(eid, f.request, f.authority);
      expect(result).toMatchObject({ state: 'ready', phase: 'ready' });
      expect(f.provider.launch).toHaveBeenCalledOnce();
      expect(effect).toHaveBeenCalledOnce();
    }
  );

  it('never launches again a provider whose launch was cut off before it was seen running', async () => {
    const f = fixture();
    // The launch is on record as issued, and the office stops before the provider shows.
    f.provider.launch.mockImplementationOnce(async () => {
      await new Promise(() => {});
    });
    void f.service.begin(eid, f.request, f.authority).catch(() => undefined);
    for (let tries = 0; tries < 200 && f.provider.launch.mock.calls.length === 0; tries++)
      await new Promise((resolve) => setTimeout(resolve, 1));
    const next = f.make();
    expect(await next.begin(eid, f.request, f.authority)).toMatchObject({
      state: 'held',
      phase: 'provider-issued',
      code: 'DOCKER_CONTINUATION_PROVIDER_UNCONFIRMED',
    });
    expect(f.provider.launch).toHaveBeenCalledOnce();
  });
});

describe('a laptop set-up whose GPU the container engine refuses', () => {
  /** The engine refuses the first start for the GPU; `gpuRefused` remembers that operation. */
  const refusing = () => {
    const f = fixture();
    const refused = new Set<string>();
    Object.assign(f.engine, {
      gpuRefused: vi.fn((row: DockerEmployeeContinuationRecord) => refused.has(row.request.operationId)),
    });
    f.engine.start.mockImplementationOnce(async () => {
      refused.add(oid);
      throw new DockerEmployeeContinuationError('DOCKER_CONTINUATION_GPU_UNAVAILABLE');
    });
    return { ...f, service: f.make() };
  };

  it('says so when the start is refused and on every read after it, so that the laptop is made again', async () => {
    const f = refusing();
    const first = await f.service.begin(eid, f.request, f.authority);
    expect(first).toMatchObject({ state: 'held', phase: 'start-issued', code: 'DOCKER_CONTINUATION_GPU_UNAVAILABLE' });
    const again = await f.service.observe(eid, oid, f.authority);
    expect(again).toMatchObject({ state: 'held', phase: 'start-issued', code: 'DOCKER_CONTINUATION_GPU_UNAVAILABLE' });
    expect(f.engine.start).toHaveBeenCalledTimes(1);
  });

  it('says that a ready laptop was made without the GPU, and nothing of the kind for one with it', async () => {
    const f = fixture();
    const ready = await f.service.begin(eid, f.request, f.authority);
    expect(ready.state).toBe('ready');
    expect(ready).not.toHaveProperty('gpuWithheld');
    f.setDestination({ ...f.destination()!, gpuWithheld: true });
    expect(await f.service.observe(eid, oid, f.authority)).toMatchObject({ state: 'ready', gpuWithheld: true });
  });
});

describe('a laptop that started from an office image without the worker tools', () => {
  const CODE = 'DOCKER_CONTINUATION_WORKER_TOOLS_MISSING';
  /** The start succeeds and the laptop runs; every read of it then meets the missing tools. */
  const started = () => {
    const f = fixture();
    const read = f.engine.observeDestination.getMockImplementation()!;
    f.engine.observeDestination.mockImplementation(async () => {
      const seen = await read();
      if (seen?.state === 'running') throw new DockerEmployeeContinuationError(CODE);
      return seen;
    });
    const failures: unknown[] = [];
    const service = new DockerEmployeeContinuation(f.store, f.engine, f.provider, f.identity, (failure) =>
      failures.push(failure)
    );
    return { ...f, service, failures };
  };

  it('is held under that name with what to do, at the step and on every read after it', async () => {
    const f = started();
    const first = await f.service.begin(eid, f.request, f.authority);
    expect(first).toMatchObject({ state: 'held', phase: 'start-issued', code: CODE, allowedActions: ['observe'] });
    expect(first.message).toContain('built without the worker tools');
    // Before, the step said only that an effect was unconfirmed and every later read "could not read the laptop".
    const again = await f.service.observe(eid, oid, f.authority);
    expect(again).toMatchObject({ state: 'held', phase: 'start-issued', code: CODE, allowedActions: ['observe'] });
    expect(again.message).toBe(first.message);
    expect(f.engine.start).toHaveBeenCalledOnce();
    expect(f.record()?.phase).toBe('start-issued');
    expect(f.failures).toHaveLength(1);
  });
});
