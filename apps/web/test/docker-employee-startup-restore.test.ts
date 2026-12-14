/** Real startup, StateStore/CompanyStore and boxed Runtime; only Docker and PTY
 * physical I/O are controlled. No native/installed/provider acceptance. */
import assert from 'node:assert/strict';
import { dockerContinuationDigest } from '../src/docker-employee-continuation.js';
import fs from 'node:fs';
import { createHash } from 'node:crypto';
import { createRequire } from 'node:module';
import { spawnSync } from 'node:child_process';
import type { FastifyInstance } from 'fastify';
import { runBoxedStartupNamespace } from './fixtures/boxed-webserver-startup.js';
import type { DockerEmployeeContinuationRecord } from '../src/docker-employee-continuation-data.js';
import type { DockerEngineCommand } from '../src/docker-engine-command.js';
import { DOCKER_UNBOUND_IDENTITY_ARCHIVE_PROGRAM } from '../src/docker-employee-credential-installer.js';
import type { DockerContinuationTask, DockerContinuationTaskRole } from '../src/docker-continuation-task.js';

const eid = '11111111-1111-4111-8111-111111111111';
const sid = '22222222-2222-4222-8222-222222222222';
const oid = '33333333-3333-4333-8333-333333333333';
const thread = '44444444-4444-4444-8444-444444444444';
const staleEid = '66666666-6666-4666-8666-666666666666';
const staleSid = '77777777-7777-4777-8777-777777777777';
const staleOperation = '88888888-8888-4888-8888-888888888888';
const retiredSid = 'aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa';
const sourceId = '1'.repeat(64),
  destinationId = '2'.repeat(64);

async function exerciseSignedBoardWrites(app: FastifyInstance, headers: Record<string, string>, ifRev: number) {
  const foreign = await app.inject({
    method: 'PATCH', url: '/api/board/issues/i-other', headers,
    payload: { ifRev, title: 'A foreign edit' },
  });
  assert.equal(foreign.statusCode, 403);
  const reassignment = await app.inject({
    method: 'PATCH', url: '/api/board/issues/i-selected', headers,
    payload: { ifRev, owner: staleEid },
  });
  assert.equal(reassignment.statusCode, 403);
  const completed = await app.inject({
    method: 'PATCH', url: '/api/board/issues/i-selected', headers,
    payload: { ifRev, status: 'done' },
  });
  assert.equal(completed.statusCode, 200, completed.body);
  assert.equal(completed.json().data.rev, ifRev + 1);
  assert.equal(typeof completed.json().data.item.doneAt, 'number');
  const filed = await app.inject({
    method: 'POST', url: '/api/board/issues', headers,
    payload: { ifRev: ifRev + 1, status: 'doing', title: 'A request from the attached employee' },
  });
  assert.equal(filed.statusCode, 200, filed.body);
  const { item, rev } = filed.json().data;
  assert.equal(rev, ifRev + 2);
  assert.equal(item.requester, eid);
  assert.equal(item.status, 'triage');
  return { item, rev };
}

async function exerciseSignedBoardTrack(app: FastifyInstance, headers: Record<string, string>, ifRev: number) {
  const head = 'a'.repeat(40);
  const digest = 'b'.repeat(64);
  const url = '/api/board/issues/i-selected/track';
  const payload = { op: 'head', sha: head, ifRev };
  assert.equal((await app.inject({ method: 'POST', url, payload })).statusCode, 401);
  const posted = await app.inject({ method: 'POST', url, headers, payload });
  assert.equal(posted.statusCode, 200, posted.body);
  assert.equal(posted.json().data.rev, ifRev + 1);
  const foreign = await app.inject({
    method: 'POST', url: '/api/board/issues/i-other/track', headers, payload: { ...payload, ifRev: ifRev + 1 },
  });
  assert.equal(foreign.statusCode, 403);
  const review = { op: 'review', head, kind: 'text', verdict: 'GO', bodySha256: digest, ifRev: ifRev + 1 };
  const forged = await app.inject({ method: 'POST', url, headers, payload: { ...review, by: 'Foreign reviewer' } });
  assert.equal(forged.statusCode, 400);
  const approved = await app.inject({ method: 'POST', url, headers, payload: review });
  assert.equal(approved.statusCode, 200, approved.body);
  assert.equal(approved.json().data.item.track.reviews[0].by, 'Synthetic');
  const applied = await app.inject({
    method: 'POST', url, headers, payload: { op: 'applied', head, bodySha256: digest, ifRev: ifRev + 2 },
  });
  assert.equal(applied.statusCode, 200, applied.body);
  const { item, rev } = applied.json().data;
  assert.equal(rev, ifRev + 3);
  assert.equal(item.track.applied[0].approved, true);
  return { track: item.track, rev };
}

async function exerciseInstalledBoard(app: FastifyInstance, headers: Record<string, string>, ifRev: number) {
  const { item, rev: issueRev } = await exerciseSignedBoardWrites(app, headers, ifRev);
  const { track, rev } = await exerciseSignedBoardTrack(app, headers, issueRev);
  const { BoardStore } = await import('../src/board-store.js');
  const reopened = new BoardStore('/fixture/data/board.json');
  await reopened.init();
  assert.equal(reopened.rev, rev);
  assert.equal(reopened.issue('i-selected')?.status, 'done');
  assert.equal(reopened.issue('i-other')?.title, 'i-other');
  assert.deepEqual(reopened.issue(item.id), item);
  assert.deepEqual(reopened.issue('i-selected')?.track, track);
  assert.equal(reopened.issue('i-other')?.track, undefined);
}
const target = 'sha256:' + 'a'.repeat(64),
  sourceImage = 'sha256:' + 'c'.repeat(64);
const helper = 'sha256:' + 'd'.repeat(64),
  manifest = 'b'.repeat(64);
const deployment = 'synthetic-startup';
const pane = {
  paneId: '%1',
  panePid: 41,
  paneStartTicks: '12345',
  hooks: { kind: 'generation', generation: 'synthetic-startup-hook' },
};
interface PhysicalMount {
  Type: string;
  Source: string;
  Target: string;
  ReadOnly?: boolean;
}
interface PhysicalHost {
  PidMode?: string;
  Binds?: string[];
  Mounts?: PhysicalMount[];
  [key: string]: unknown;
}
interface PhysicalConfig {
  Labels?: Record<string, string> | null;
  [key: string]: unknown;
}
interface Raw {
  Id: string;
  Image: string;
  Config: PhysicalConfig;
  HostConfig: PhysicalHost;
  Mounts: unknown[];
  State: {
    Status?: string;
    Running: boolean;
    Paused?: boolean;
    Restarting?: boolean;
    Dead?: boolean;
    OOMKilled?: boolean;
    Pid?: number;
    ExitCode?: number;
    StartedAt?: string;
  };
}
const noop = () => {};
const file = '/fixture/protocol.json';
const missingInstallerScenario = (scenario: string) => scenario.startsWith('retained-ready-missing-installer');

class PhysicalDocker implements DockerEngineCommand {
  readonly containers = new Map<string, Raw>();
  readonly logs = new Map<string, string>();
  mutations = 0;
  configured = false;
  high = false;
  highBytes = 16 * 1024 ** 3;
  tokenDigest = '';
  absent = false;
  providerAbsent = false;
  constructor(readonly boxId: string) {}
  observation(worker: boolean) {
    const anchor = [...this.containers].find(
      ([, r]) => r.Config.Labels?.['reverie.box.resource.role'] === 'anchor'
    )?.[0];
    assert(anchor);
    const parent = '/reverie.slice/reverie-box.slice/reverie-box-' + this.boxId + '.slice';
    return {
      version: 1,
      purpose: 'reverie-boxed-resource-observation-v1',
      boxId: this.boxId,
      parent: { path: parent, dev: '1', ino: '2' },
      anchor: {
        id: anchor,
        pid: 100,
        startTicks: '10',
        path: parent + '/docker-' + anchor + '.scope',
        dev: '1',
        ino: '3',
      },
      worker: worker
        ? {
            id: destinationId,
            pid: 200,
            startTicks: '20',
            path: parent + '/docker-' + destinationId + '.scope',
            dev: '1',
            ino: '4',
          }
        : null,
      resources: {
        memoryMax: this.configured ? String(48 * 1024 ** 3) : 'max',
        memoryHigh: worker && this.high ? String(this.highBytes) : 'max',
        swapMax: '0',
        pidsMax: this.configured ? String(worker ? 512 : 8192) : 'max',
        cpuWeight: '100',
        cpuMax: 'max 100000',
        cpusetCpus: '0-1',
        cpusetCpusEffective: '0-1',
        cpusetMemsEffective: '0',
      },
    };
  }
  storage(destination = false) {
    return {
      version: 1,
      purpose: 'reverie-boxed-storage-observation-v1',
      holderStartTicks: destination ? null : '30',
      home: { dev: '1', ino: '2', uid: 1000, gid: 100, mode: 16832 },
      nix: { dev: '1', ino: '3', uid: 1000, gid: 100, mode: 16832 },
    };
  }
  async create(_name: string, config: Readonly<Record<string, unknown>>, current: () => void) {
    current();
    this.mutations++;
    const labels = config.Labels as Record<string, string>;
    const id = labels['reverie.boxed.operation'] ? destinationId : String(this.containers.size + 3).padStart(64, '0');
    const host = structuredClone(config.HostConfig) as PhysicalHost;
    host.PidMode ??= '';
    const mounts =
      host.Mounts?.map((m: PhysicalMount) => ({
        Type: m.Type,
        Source: m.Source,
        Destination: m.Target,
        RW: !m.ReadOnly,
        Propagation: 'rprivate',
      })) ??
      (host.Binds ?? []).map((v: string) => {
        const [Source, Destination, mode] = v.split(':');
        return { Type: 'bind', Source, Destination, RW: mode === 'rw' };
      });
    this.containers.set(id, {
      Id: id,
      Image: config.Image as string,
      Config: structuredClone(config) as PhysicalConfig,
      HostConfig: host,
      Mounts: mounts,
      State: {
        Status: 'created',
        Running: false,
        Paused: false,
        Restarting: false,
        Dead: false,
        OOMKilled: false,
        Pid: 0,
        ExitCode: 0,
      },
    });
    return id;
  }
  async run(args: readonly string[], input?: string): Promise<string> {
    if (args[0] === 'image')
      return JSON.stringify([
        {
          Id: args[2],
          RootFS: { Layers: args[2] === sourceImage ? ['old'] : ['old', 'new'] },
          Config: {
            Entrypoint: ['/opt/reverie/perf/bin/reverie-worker-init'],
            Cmd: null,
            Env: ['HOME=/home/agent', 'PATH=/bin'],
            Labels: { 'org.reverie.worker-client.manifest': manifest },
          },
        },
      ]);
    if (args[0] === 'container' && args[1] === 'inspect') {
      const value = this.containers.get(args[2]!);
      assert(value, 'Unknown fixture CID ' + args[2]);
      return JSON.stringify([value]);
    }
    if (args[0] === 'container' && args[1] === 'ls') {
      if (args.includes('label=reverie.managed=1')) return '';
      const filters = args.flatMap((v, i) => (v === '--filter' ? [args[i + 1]!] : []));
      return [...this.containers]
        .filter(
          ([id, r]) =>
            !(this.absent && id === destinationId) &&
            filters.every((f) => {
              if (f.startsWith('id=')) return id === f.slice(3);
              if (f.startsWith('name=')) return r.Config.Labels?.['reverie.box.resource.name'] === f.slice(5);
              if (!f.startsWith('label=')) return true;
              const [key, ...rest] = f.slice(6).split('=');
              return r.Config.Labels?.[key!] === rest.join('=');
            })
        )
        .map(([id]) => id)
        .join('\n');
    }
    if (args[0] === 'container' && args[1] === 'start') {
      this.mutations++;
      const id = args.at(-1)!,
        raw = this.containers.get(id)!;
      const role = raw.Config.Labels?.['reverie.box.resource.role'];
      const storage = raw.Config.Labels?.['reverie.box.storage.operation'] !== undefined;
      const identity = raw.Config.Labels?.['reverie.box.identity.operation'] !== undefined;
      const running = role === 'anchor' || storage;
      raw.State = {
        Status: running ? 'running' : 'exited',
        Running: running,
        Paused: false,
        Restarting: false,
        Dead: false,
        OOMKilled: false,
        Pid: role === 'anchor' ? 100 : storage ? 300 : 0,
        ExitCode: 0,
      };
      if (role === 'pool-helper') this.configured = true;
      if (role === 'leaf-helper') this.high = true;
      if (role && role !== 'anchor') this.logs.set(id, JSON.stringify(this.observation(role === 'leaf-helper')));
      if (storage) this.logs.set(id, JSON.stringify(this.storage()));
      if (identity) {
        assert(input);
        this.tokenDigest = createHash('sha256').update(input).digest('hex');
        this.logs.set(
          id,
          JSON.stringify({
            version: 1,
            purpose: 'reverie-worker-credential-installed-v1',
            manifestDigest: manifest,
            sessionId: sid,
            tokenDigest: this.tokenDigest,
            homeDev: '1',
            homeIno: '2',
          })
        );
      }
      return id;
    }
    if (args[0] === 'container' && args[1] === 'wait') return '0\n';
    if (args[0] === 'logs' || (args[0] === 'container' && args[1] === 'logs')) return this.logs.get(args.at(-1)!)!;
    if (args[0] === 'exec') {
      if (args.includes('/bin/cat')) return '1 (worker) S ' + [...Array(18).fill('0'), '20', '0'].join(' ') + '\n';
      if (args.includes('probe-pool') || args.includes('probe-worker'))
        return JSON.stringify(this.observation(args.includes('probe-worker')));
      if (args.includes('storage-status')) return JSON.stringify(this.storage());
      if (args.includes('probe-storage')) return JSON.stringify(this.storage(true));
      if (args.includes('credential-status'))
        return JSON.stringify({
          version: 1,
          purpose: 'reverie-worker-credential-readback-v1',
          manifestDigest: manifest,
          sessionId: sid,
          tokenDigest: this.tokenDigest,
        });
      if (args.includes('status')) return '{}';
      if (args.includes(DOCKER_UNBOUND_IDENTITY_ARCHIVE_PROGRAM)) return 'ABSENT\n';
      if ((args.includes('presence') || args.includes('observe')) && this.providerAbsent) return 'ABSENT\n';
      if (args.includes('presence') || args.includes('observe'))
        return JSON.stringify({ ...pane, hooks: args.at(-1) === 'none' ? { kind: 'none' } : pane.hooks });
    }
    throw Error('Unexpected Docker physical request: ' + JSON.stringify(args));
  }
  save() {
    fs.writeFileSync(
      file,
      JSON.stringify({
        boxId: this.boxId,
        containers: [...this.containers],
        logs: [...this.logs],
        configured: this.configured,
        high: this.high,
        highBytes: this.highBytes,
        tokenDigest: this.tokenDigest,
      }),
      { mode: 0o600 }
    );
  }
  static load() {
    const data = JSON.parse(fs.readFileSync(file, 'utf8'));
    const p = new PhysicalDocker(data.boxId);
    for (const [id, v] of data.containers) p.containers.set(id, v);
    for (const [id, v] of data.logs) p.logs.set(id, v);
    p.configured = data.configured;
    p.high = data.high;
    p.highBytes = data.highBytes ?? 16 * 1024 ** 3;
    p.tokenDigest = data.tokenDigest;
    return p;
  }
}
async function seed(scenario: string) {
  const [
    { nativeOffice },
    { dockerContinuationDigest },
    { DockerEmployeeInspect, boxedOriginal },
    { DockerEmployeeEngine },
    { DockerContainedResources },
    { DockerEmployeeStorage },
    { CompanyStore },
    { EmployeeSchema, CompanySettingsSchema },
    { StateStore },
    { Session },
  ] = await Promise.all([
    import('../src/owner-auth/native-module.js'),
    import('../src/docker-employee-continuation.js'),
    import('../src/docker-employee-engine-data.js'),
    import('../src/docker-employee-engine.js'),
    import('../src/docker-contained-resource-controller.js'),
    import('../src/docker-employee-storage.js'),
    import('../src/company-store.js'),
    import('../src/company-types.js'),
    import('../src/state-store.js'),
    import('../src/session.js'),
  ]);
  fs.mkdirSync('/fixture/work', { mode: 0o700 });
  const key = nativeOffice().OfficeWorkerKey.open('/fixture/data/docker-runtime');
  const boxId = dockerContinuationDigest({ instanceId: key.instanceId, deployment });
  key.close();
  const physical = new PhysicalDocker(boxId);
  const policy = {
    memoryMaxBytes: 48 * 1024 ** 3,
    memoryHighBytes: 16 * 1024 ** 3,
    swapMaxBytes: 0,
    pidsMax: 512,
    cpuWeight: 100,
    allowedCpus: [0, 1],
    pool: { memoryMaxBytes: 48 * 1024 ** 3, swapMaxBytes: 0, pidsMax: 8192, cpuWeight: 100, allowedCpus: [0, 1] },
  };
  const source = DockerEmployeeInspect.parse({
    Id: sourceId,
    Image: sourceImage,
    State: { Running: false, Paused: false, Restarting: false, Dead: false },
    Config: {
      User: '1000:100',
      Entrypoint: ['/opt/reverie/perf/bin/reverie-worker-init'],
      Cmd: null,
      Env: ['HOME=/home/agent', 'PATH=/bin'],
      WorkingDir: '/fixture/work',
      Labels: { 'reverie.worker': deployment, 'reverie.employee': eid, 'reverie.session': sid },
    },
    Mounts: [
      { Type: 'bind', Source: '/synthetic/home', Destination: '/home/agent', RW: true, Propagation: 'rprivate' },
      { Type: 'bind', Source: '/synthetic/nix', Destination: '/nix', RW: true, Propagation: 'rprivate' },
    ],
    HostConfig: {
      Privileged: false,
      OomKillDisable: false,
      Memory: 16 * 1024 ** 3,
      MemorySwap: 16 * 1024 ** 3,
      PidsLimit: 512,
      CgroupParent: 'legacy.slice',
      CapDrop: ['ALL'],
      SecurityOpt: ['no-new-privileges'],
      Mounts: [],
    },
  });
  physical.containers.set(sourceId, source);
  const subject = {
    employeeId: eid,
    sessionId: sid,
    sessionGeneration: 1,
    owner: undefined,
    sourceDigest: 'e'.repeat(64),
    providerSourceDigest: 'e'.repeat(64),
    onVacation: false,
    desiredRunning: true,
  };
  const row: DockerEmployeeContinuationRecord = {
    version: 1,
    purpose: 'docker-employee-continuation-v1',
    employeeId: eid,
    request: {
      operationId: oid,
      sessionId: sid,
      sessionGeneration: 1,
      containerId: sourceId,
      imageId: sourceImage,
      expectedPolicyDigest: dockerContinuationDigest(policy),
      expectedDestinationImageId: target,
      enterOffice: false,
    },
    sourceDigest: subject.sourceDigest,
    original: boxedOriginal(source, subject, deployment),
    workerImage: { imageId: target, sourceImageId: sourceImage, clientManifestDigest: manifest },
    policy,
    credentialId: '55555555-5555-4555-8555-555555555555',
    phase: 'pool-issued',
  };
  const tasks = new Map<DockerContinuationTaskRole, DockerContinuationTask>();
  const { allowedDockerTaskTransition } = await import('../src/docker-continuation-task.js');
  const journal = {
    read: (_r: DockerEmployeeContinuationRecord, role: DockerContinuationTaskRole) => tasks.get(role),
    publish: async (
      _r: DockerEmployeeContinuationRecord,
      before: DockerContinuationTask | undefined,
      next: DockerContinuationTask,
      current: () => void
    ) => {
      current();
      assert.deepEqual(tasks.get(next.role), before);
      assert(allowedDockerTaskTransition(before, next));
      tasks.set(next.role, structuredClone(next));
      return row;
    },
  };
  const resources = new DockerContainedResources(physical, journal, {
    boxId,
    deployment,
    helperImageId: helper,
    selectedWorkerContainerIds: () => (row.destination ? [destinationId] : []),
  });
  const engine = new DockerEmployeeEngine(
    physical,
    deployment,
    resources,
    { imageId: target, clientManifestDigest: manifest, sourceImageIds: [sourceImage] },
    journal,
    helper,
    boxId
  );
  const storage = new DockerEmployeeStorage(physical, journal, helper, async () => source, boxId);
  await storage.prepare(row, noop);
  await resources.preparePool(row, noop);
  row.pool = (await resources.observePool(row))!;
  await engine.createDestination(row, noop);
  const destination = physical.containers.get(destinationId)!;
  destination.HostConfig.OomKillDisable = false;
  destination.State = {
    Status: 'running',
    Running: true,
    Paused: false,
    Restarting: false,
    Dead: false,
    OOMKilled: false,
    Pid: 200,
    StartedAt: '2026-11-16T10:00:00.000000000Z',
  };
  row.destination = boxedOriginal(DockerEmployeeInspect.parse(destination), subject, deployment, true);
  await resources.configure(row, noop);
  row.phase = 'identity-issued';
  let installedToken = 'synthetic-test-token-not-server-authority';
  if (missingInstallerScenario(scenario)) {
    const { DockerWorkerIdentityAuthentication } = await import('../src/docker-worker-identity.js');
    const issuerKey = nativeOffice().OfficeWorkerKey.open('/fixture/data/docker-runtime');
    const issuer = new DockerWorkerIdentityAuthentication(issuerKey.instanceId, issuerKey, {
      keyCurrent: () => issuerKey.current(),
      binding: () => undefined,
    });
    installedToken = issuer.issue(
      {
        employeeId: eid,
        sessionId: sid,
        sessionGeneration: 1,
        owner: undefined,
        containerId: destinationId,
        credentialId: scenario.endsWith('-bad-token') ? '99999999-9999-4999-8999-999999999999' : row.credentialId,
      },
      () => true
    );
    issuer.close();
    issuerKey.close();
  }
  await engine.provisionIdentity(row, installedToken, noop);
  row.phase =
    scenario.startsWith('issued-') || scenario.startsWith('codex-') || scenario.startsWith('ram-')
      ? 'provider-issued'
      : 'ready';
  row.tasks = [...tasks.values()];
  const docker = {
    hostId: 'boxed-runtime',
    label: 'Synthetic',
    engine: 'docker' as const,
    image: target,
    containerName: destinationId,
    hostWorkspacePath: '/',
    containerWorkdir: '/fixture/work',
    network: 'bridge' as const,
    mountCredentials: false,
    hooksEnabled: false,
    resumeOnStart: true,
    owned: false,
    daemonHost: 'unix:///run/reverie-engine/docker.sock',
    continuation: {
      operationId: oid,
      employeeId: eid,
      sessionGeneration: 1,
      clientManifestDigest: manifest,
      apiUrl: 'http://reverie:3000',
    },
  };
  const writer = new StateStore('/fixture/data/state.json');
  const data = {
    id: sid,
    name: 'Synthetic',
    mode: scenario.startsWith('codex-') ? 'codex' : 'claude',
    ...(scenario.startsWith('codex-')
      ? { codexConfig: { dangerouslyBypassApprovals: true, resumeSessionId: thread } }
      : {}),
    workingDir: '/fixture/work',
    status: 'busy',
    pid: 23,
    createdAt: 1,
    lastActivityAt: 1,
    currentTaskId: null,
    pinned: true,
    desiredRunning: true,
    docker,
    claudeSessionChain: [thread],
  } as import('../src/types.js').SessionState;
  writer.setSession(sid, data);
  if (scenario === 'attached') {
    writer.setSession(retiredSid, {
      ...structuredClone(data),
      id: retiredSid,
      pinned: false,
      status: 'stopped',
      pid: null,
      providerDispatchHeld: true,
      terminalInputHeld: true,
      nativePlanRetiredBy: 'bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb',
    });
  }

  const original = new Session({ ...data, publicationStore: writer });
  const publication = writer.stageProviderLaunch(original, {
    transport: 'docker',
    current: () => true,
    snapshot: () => original.toPersistedState(),
  });
  await publication.prepare(original, {
    kind: 'mux',
    sessionId: sid,
    owner: null,
    mode: data.mode ?? 'claude',
    command: 'controlled-known-returned-docker',
    cwd: '/fixture/work',
    environment: {},
  });
  publication.claim();
  publication.settle(true);
  await original.stop(false);
  writer.flush();
  if (scenario === 'unknown' || scenario === 'issued-held') {
    writer.setSession(sid, { ...writer.getSession(sid)!, providerDispatchHeld: true });
    writer.flush();
  }
  const employee = EmployeeSchema.parse({
    id: eid,
    sessionId: sid,
    sessionGeneration: 1,
    name: 'Synthetic',
    icon: 'S',
    position: 'Employee',
    expertise: ['testing'],
    createdAt: 1,
    onVacation: scenario === 'ram-offline' || missingInstallerScenario(scenario),
    desiredRunning: !['desired-off', 'ram-offline'].includes(scenario) && !missingInstallerScenario(scenario),
    dockerResourcePolicy: policy,
    dockerBinding: {
      version: 1,
      operationId: oid,
      credentialId: row.credentialId,
      sessionId: sid,
      sessionGeneration: 1,
      containerId: destinationId,
      imageId: target,
      originalDigest: dockerContinuationDigest(row.destination),
      policyDigest: dockerContinuationDigest(policy),
    },
  });
  const { dockerEmployeeSourceDigest } = await import('../src/docker-employee-store.js');
  row.sourceDigest = dockerEmployeeSourceDigest(employee, writer.getSession(sid)!);
  const company = new CompanyStore('/fixture/data/company.json');
  await company.init();
  let staleEmployee: typeof employee | undefined, staleRow: DockerEmployeeContinuationRecord | undefined;
  if (scenario === 'attached') {
    // A second canonical identity is deliberately FIRST in startup order. Its
    // migration will lose the canonical boundary; the healthy physical provider
    // above must still restore. These additional descriptors are fixture DATA,
    // not new Docker CREATE/START operations.
    const badSourceId = '7'.repeat(64),
      badDestinationId = '8'.repeat(64);
    staleRow = structuredClone(row);
    staleRow.employeeId = staleEid;
    staleRow.request = { ...row.request, operationId: staleOperation, sessionId: staleSid, containerId: badSourceId };
    staleRow.original = { ...row.original, employeeId: staleEid, sessionId: staleSid, containerId: badSourceId };
    staleRow.destination = {
      ...row.destination!,
      employeeId: staleEid,
      sessionId: staleSid,
      containerId: badDestinationId,
    };
    staleEmployee = EmployeeSchema.parse({
      ...employee,
      id: staleEid,
      sessionId: staleSid,
      name: 'Stale migration',
      dockerBinding: {
        ...employee.dockerBinding!,
        operationId: staleOperation,
        sessionId: staleSid,
        containerId: badDestinationId,
        originalDigest: dockerContinuationDigest(staleRow.destination),
      },
    });
    writer.setSession(staleSid, {
      ...structuredClone(writer.getSession(sid)!),
      id: staleSid,
      name: 'Stale migration',
      docker: {
        ...docker,
        containerName: badDestinationId,
        continuation: { ...docker.continuation, operationId: staleOperation, employeeId: staleEid },
      },
    });
    writer.flush();
    staleRow.sourceDigest = dockerEmployeeSourceDigest(staleEmployee, writer.getSession(staleSid)!);
    const badPhysical = structuredClone(physical.containers.get(destinationId)!);
    badPhysical.Id = badDestinationId;
    badPhysical.Config.Labels = {
      ...badPhysical.Config.Labels,
      'reverie.boxed.employee': staleEid,
      'reverie.boxed.session': staleSid,
      'reverie.boxed.operation': staleOperation,
    };
    badPhysical.State = { ...badPhysical.State, Status: 'exited', Running: false, Pid: 0 };
    physical.containers.set(badDestinationId, badPhysical);
  }
  await company.update((state) => {
    state.employees = staleEmployee ? [staleEmployee, employee] : [employee];
    state.settings = [CompanySettingsSchema.parse({ autoWakeEnabled: false })];
    state.dockerEmployeeContinuations = staleRow ? [staleRow, row] : [row];
  });
  if (scenario.startsWith('ram-') && scenario !== 'ram-later') {
    const { DockerResourceRevisionStore } = await import('../src/docker-resource-revisions.js');
    const revisions = new DockerResourceRevisionStore('/fixture/data/docker-resource-revisions');
    await revisions.approve(
      {
        revision: '99999999-9999-4999-8999-999999999999',
        owner: null,
        scope: 'all-current-and-future',
        memoryHighBytes: 48 * 1024 ** 3,
      },
      null,
      noop
    );
    revisions.close();
  }
  physical.save();
}
async function startup(scenario: string) {
  const physical = PhysicalDocker.load();
  if (scenario === 'retained-ready-without-original' || missingInstallerScenario(scenario)) {
    assert(physical.containers.delete(sourceId), 'Remove only the obsolete original after genuine READY setup');
    assert(physical.containers.has(destinationId), 'Keep the exact published boxed destination');
    assert.equal(
      [...physical.containers.values()].filter((raw) => raw.Config.Labels?.['reverie.worker'] === deployment).length,
      0,
      'The retained boxed provider has no legacy original labels'
    );
  }
  let removedInstaller: { id: string; raw: Raw } | undefined;
  if (missingInstallerScenario(scenario)) {
    const state = JSON.parse(fs.readFileSync('/fixture/data/company.json', 'utf8'));
    const installer = state.dockerEmployeeContinuations[0].tasks.find(
      (task: DockerContinuationTask) => task.role === 'identity-helper'
    );
    assert(installer?.containerId);
    const raw = physical.containers.get(installer.containerId);
    assert(raw);
    removedInstaller = { id: installer.containerId, raw };
    assert(physical.containers.delete(installer.containerId));
  }
  physical.absent = ['absent', 'issued-absent'].includes(scenario);
  if (physical.absent) assert(physical.containers.delete(destinationId), 'Absent means the exact container is gone');
  physical.providerAbsent = scenario === 'ram-absent';
  if (scenario.startsWith('ram-') && scenario !== 'ram-unsupported') physical.highBytes = 48 * 1024 ** 3;
  const { PackagedDockerEngineCommand } = await import('../src/docker-engine-command.js');
  const originalRun = PackagedDockerEngineCommand.prototype.run,
    originalCreate = PackagedDockerEngineCommand.prototype.create;
  const observedCommands: string[][] = [];
  let installerCensuses = 0;
  PackagedDockerEngineCommand.prototype.run = async (args, input) => {
    observedCommands.push([...args]);
    if (args.includes('label=reverie.box.identity.employee=' + eid)) {
      installerCensuses++;
      if (scenario.endsWith('-census-malformed')) return 'not-an-engine-container-id';
      if (scenario.endsWith('-census-unknown')) throw Error('Controlled completed inventory reply unavailable');
      if (scenario.endsWith('-key-revoked') && installerCensuses === 3)
        fs.appendFileSync('/fixture/data/docker-runtime/worker-identity.json', ' ');
    }
    const result = await physical.run(args, input);
    if (scenario.endsWith('-reappears') && args.includes('credential-status')) {
      assert(removedInstaller);
      physical.containers.set(removedInstaller.id, removedInstaller.raw);
    }
    return result;
  };
  PackagedDockerEngineCommand.prototype.create = physical.create.bind(physical);
  const require = createRequire(import.meta.url),
    pty = require('node-pty');
  const oldSpawn = pty.spawn;
  let ptys = 0,
    spawnAttempts = 0;
  const writes: string[] = [];
  let failWrite = false;
  pty.spawn = (program: string, args: string[]) => {
    assert.equal(program, process.execPath);
    assert.deepEqual(args, [
      '-e',
      'if (process.stdin.isTTY) process.stdin.setRawMode(true); process.stdin.pipe(process.stdout);',
    ]);
    spawnAttempts++;
    if (scenario === 'ram-attach-failed') throw Error('Controlled attach transport reply lost');
    ptys++;
    let exit: ((event: { exitCode: number; signal: number }) => void) | undefined;
    return {
      pid: 2147483647,
      cols: 80,
      rows: 24,
      process: 'tmux',
      write: (data: string) => {
        writes.push(data);
        if (failWrite) throw Error('Controlled physical write reply lost');
      },
      resize: noop,
      pause: noop,
      resume: noop,
      onData: () => ({ dispose: noop }),
      onExit: (fn: typeof exit) => {
        exit = fn;
        return { dispose: noop };
      },
      kill: () => exit?.({ exitCode: 0, signal: 0 }),
    };
  };
  const { PROVIDER_LAUNCH_DISK_KEY } = await import('../src/provider-launch-publication.js');
  const before = JSON.parse(fs.readFileSync('/fixture/data/state.json', 'utf8'))[PROVIDER_LAUNCH_DISK_KEY];
  const { CompanyDockerContinuationStore } = await import('../src/docker-employee-store.js');
  const { CompanyError } = await import('../src/company-service.js');
  const migrationPrototype = CompanyDockerContinuationStore.prototype;
  const originalMigration = migrationPrototype.migrateProviderSource;
  const oldBatchDescriptor = Object.getOwnPropertyDescriptor(migrationPrototype, 'migrateProviderSources');
  const migrations: string[] = [];
  let legacyBatchCalls = 0;
  if (scenario === 'attached') {
    migrationPrototype.migrateProviderSource = function (employeeId, current) {
      migrations.push(employeeId);
      if (employeeId === staleEid)
        return Promise.reject(new CompanyError('Synthetic canonical recipe changed during migration', 409));
      return originalMigration.call(this, employeeId, current);
    };
    // Causal compatibility port for the prior whole-batch Runtime: its global
    // call encounters exactly the SAME first-row failure before any viewer
    // restoration. Current Runtime must call the real per-employee boundary.
    Object.defineProperty(migrationPrototype, 'migrateProviderSources', {
      configurable: true,
      value: async function (this: InstanceType<typeof CompanyDockerContinuationStore>, current: () => void) {
        legacyBatchCalls++;
        let changed = 0;
        for (const employee of this.company.store.snapshot().employees)
          changed += await this.migrateProviderSource(employee.id, current);
        return changed;
      },
    });
  }
  if (scenario === 'attached') {
    const { BoardStore } = await import('../src/board-store.js');
    const board = new BoardStore('/fixture/data/board.json');
    await board.init();
    await board.update({}, (state) => {
      for (const [id, owner] of [['i-selected', eid], ['i-other', staleEid]] as const) {
        state.issues.push({
          id, owner, title: id, status: 'todo', tags: [], links: [], scale: 'day', createdAt: 1, updatedAt: 1,
        });
      }
    });
  }
  const { WebServer } = await import('../src/web/server.js');
  const server = new WebServer(0, false, false, '0.0.0.0');
  if (scenario === 'attached') {
    // Physical enumeration can retain a dead remain-on-exit pane. It must not
    // resurrect an acknowledged old view or erase its saved conversation.
    const mux = (server as unknown as { mux: import('../src/mux-interface.js').TerminalMultiplexer }).mux;
    const reconcile = mux.reconcileSessions.bind(mux),
      sessions = mux.getSessions.bind(mux);
    mux.reconcileSessions = async () => {
      const result = await reconcile();
      return { ...result, alive: [...result.alive, retiredSid] };
    };
    mux.getSessions = () => [
      ...sessions(),
      {
        sessionId: retiredSid,
        muxName: 'synthetic-retired',
        workingDir: '/fixture/work',
        mode: 'claude',
        name: 'Retired source',
        createdAt: 1,
      } as import('../src/mux-interface.js').MuxSession,
    ];
  }
  try {
    await server.start();
    const internal = server as unknown as {
      sessions: Map<string, import('../src/session.js').Session>;
      dockerEmployeeRuntime: { restorationReports: readonly { state: string; sessionId: string; code?: string }[] };
      store: import('../src/state-store.js').StateStore;
      companyService: import('../src/company-service.js').CompanyService;
      terminalInput: import('../src/web/terminal-input-service.js').TerminalInputService;
      workerProviderHealth: {
        refresh(): Promise<void>;
        read(id: string): import('../src/types/provider-health.js').ProviderHealth | undefined;
      };
    };
    assert.equal(JSON.parse(fs.readFileSync('/fixture/data/company.json', 'utf8')).settings[0].autoWakeEnabled, false);
    const app = (server as unknown as { app: import('fastify').FastifyInstance }).app;
    const enrollment = await app.inject({
      method: 'POST',
      url: '/api/owner/setup',
      headers: { host: 'reverie:3000', origin: 'http://reverie:3000' },
      payload: {
        username: 'synthetic-startup',
        password: 'Azure-river-maple-73!',
        confirmation: 'Azure-river-maple-73!',
      },
    });
    assert.equal(enrollment.statusCode, 200, 'Only the actual private fixture owner setup may authenticate the read');
    const cookies = enrollment.headers['set-cookie'];
    assert(cookies);
    const cookie = (Array.isArray(cookies) ? cookies : [cookies]).map((value) => value.split(';')[0]).join('; ');
    if (missingInstallerScenario(scenario)) {
      assert.equal(internal.sessions.get(sid), undefined, 'OFF attendance must not publish a viewer');
      const original = JSON.parse(fs.readFileSync('/fixture/data/company.json', 'utf8')).dockerEmployeeContinuations[0];
      const entered = await app.inject({
        method: 'POST',
        url: '/api/company/employees/' + eid + '/vacation',
        headers: { host: 'reverie:3000', origin: 'http://reverie:3000', cookie },
        payload: { enabled: false },
      });
      assert.equal(entered.statusCode, 200, entered.body);
      assert.equal(
        entered.json().data.startup.state,
        scenario === 'retained-ready-missing-installer' ? 'started' : 'blocked',
        entered.body
      );
      assert.deepEqual(
        JSON.parse(fs.readFileSync('/fixture/data/company.json', 'utf8')).dockerEmployeeContinuations[0],
        original,
        'Read-only recovery must retain the missing installer task and all launch history unchanged'
      );
    }
    if (scenario === 'retained-ready-without-original') {
      const retained = JSON.parse(fs.readFileSync('/fixture/data/company.json', 'utf8')).dockerEmployeeContinuations[0];
      assert.equal(retained.version, 2, 'The actual canonical provider-source migration must earn the retained v2 row');
      assert.equal(retained.phase, 'ready');
      assert.equal(retained.destination.containerId, destinationId);
      const policy = await app.inject({
        method: 'GET',
        url: '/api/company/employees/' + eid + '/docker-policy',
        headers: { host: 'reverie:3000', cookie },
      });
      assert.equal(physical.mutations, 0, 'Retained selection must not recreate a source, helper or provider');
      assert.deepEqual(
        JSON.parse(fs.readFileSync('/fixture/data/state.json', 'utf8'))[PROVIDER_LAUNCH_DISK_KEY],
        before
      );
      assert.equal(policy.statusCode, 200, 'READY selection must use the exact retained boxed row: ' + policy.body);
      const selected = policy.json().data;
      assert.equal(
        selected.containerId,
        sourceId,
        'Selection retains the original request correlation, not a new source'
      );
      assert.equal(selected.imageId, sourceImage);
      assert.equal(selected.operationId, oid);
      assert.equal(selected.originalRequest.containerId, sourceId, 'Preserve the historical request unchanged');
      assert.deepEqual(selected.allowedActions, ['observe']);
      assert.notEqual(selected.state, 'stopped', 'A deleted ancestor cannot supply a fresh stopped observation');
      assert.equal(
        observedCommands.some((args) => args.includes('label=reverie.worker=' + deployment)),
        false,
        'An existing READY row must not fall back to legacy original discovery'
      );
      assert.equal(
        observedCommands.some((args) => args[0] === 'container' && args[1] === 'inspect' && args[2] === sourceId),
        false,
        'Read-only current provider/view observation must not require the deleted ancestor'
      );
    }
    if (scenario === 'ram-later' || scenario === 'ram-offline') {
      const initial = await app.inject({
        method: 'GET',
        url: '/api/sessions/' + sid,
        headers: { host: 'reverie:3000', cookie },
      });
      assert.equal(initial.statusCode, 404);
      if (scenario === 'ram-later') {
        const published = await app.inject({
          method: 'PUT',
          url: '/api/company/docker-resources/default',
          headers: { host: 'reverie:3000', origin: 'http://reverie:3000', cookie },
          payload: {
            revision: '99999999-9999-4999-8999-999999999999',
            expectedRevision: null,
            scope: 'all-current-and-future',
            memoryHighBytes: 48 * 1024 ** 3,
          },
        });
        assert.equal(published.statusCode, 200);
        assert.equal(published.json().data.enforcement, 'not-observed');
      } else {
        assert.equal(
          JSON.parse(fs.readFileSync('/fixture/data/docker-resource-revisions/revisions.json', 'utf8')).attempts.length,
          0
        );
        const entered = await app.inject({
          method: 'POST',
          url: '/api/company/employees/' + eid + '/vacation',
          headers: { host: 'reverie:3000', origin: 'http://reverie:3000', cookie },
          payload: { enabled: false },
        });
        assert.equal(entered.statusCode, 200);
      }
    }
    const shouldAttach =
      [
        'attached',
        'retained-ready-without-original',
        'retained-ready-missing-installer',
        'issued-live',
        'ram-startup',
        'ram-later',
        'ram-offline',
        'ram-unsupported',
      ].includes(scenario) || scenario.startsWith('codex-');
    if (shouldAttach || scenario === 'ram-attach-failed') {
      const deadline = performance.now() + 15_000;
      const ready = () => {
        const session = internal.sessions.get(sid);
        if (scenario === 'ram-attach-failed')
          return !!session && internal.dockerEmployeeRuntime.restorationReports.some(
            (report) => report.sessionId === sid && report.state === 'held'
          );
        return !!session && session.pid !== null && session.dockerContinuationViewCurrent && ptys === 1 &&
          (scenario === 'ram-offline' || scenario === 'retained-ready-missing-installer' ||
            internal.dockerEmployeeRuntime.restorationReports.some(
              (report) => report.sessionId === sid && report.state === 'attached'
            ));
      };
      while (!ready() && performance.now() < deadline) await new Promise<void>((resolve) => setTimeout(resolve, 50));
      assert(ready(), 'The provider viewer must settle before inspecting its startup state');
    }
    if (scenario.startsWith('ram-')) {
      const observation = await app.inject({
        method: 'GET',
        url: '/api/company/employees/' + eid + '/docker-resources',
        headers: { host: 'reverie:3000', cookie },
      });
      assert.equal(observation.statusCode, 200);
      assert.equal(
        observation.json().data.actualMemoryHighBytes,
        (scenario === 'ram-unsupported' ? 16 : 48) * 1024 ** 3
      );
      assert.equal(observation.json().data.desiredMemoryHighBytes, 48 * 1024 ** 3);
      const ledger = JSON.parse(fs.readFileSync('/fixture/data/docker-resource-revisions/revisions.json', 'utf8'));
      if (['ram-startup', 'ram-later', 'ram-offline', 'ram-attach-failed'].includes(scenario)) {
        assert.equal(ledger.attempts.length, 1);
        assert.equal(ledger.attempts[0].state, 'observed');
        assert.equal(observation.json().data.approvalSource, 'owner-revision');
      } else {
        assert.equal(ledger.attempts.length, 0);
        assert.equal(observation.json().data.approved, scenario === 'ram-unsupported');
      }
      const retained = JSON.parse(fs.readFileSync('/fixture/data/company.json', 'utf8'));
      assert.equal(retained.dockerEmployeeContinuations[0].phase, 'provider-issued');
      assert.equal(retained.dockerEmployeeContinuations[0].policy.memoryHighBytes, 16 * 1024 ** 3);
      assert.equal(retained.employees[0].dockerResourcePolicy.memoryHighBytes, 16 * 1024 ** 3);
      assert.equal(
        retained.employees[0].dockerBinding.policyDigest,
        dockerContinuationDigest(retained.dockerEmployeeContinuations[0].policy)
      );
      assert.equal(
        physical.mutations,
        0,
        'Default convergence/adoption must not replay provider/destination or create a helper here'
      );
    }
    const response = await app.inject({
      method: 'GET',
      url: '/api/sessions/' + sid,
      headers: { host: 'reverie:3000', cookie },
    });
    assert.equal(response.statusCode, shouldAttach || scenario === 'ram-attach-failed' ? 200 : 404);
    assert(internal.workerProviderHealth, 'Docker health must exist without a retired host worker socket');
    assert.equal(process.env.REVERIE_WORKER_SOCKET, undefined);
    if (shouldAttach)
      assert.equal(
        internal.workerProviderHealth.read(sid)?.state,
        'healthy',
        'Post-listen Docker polling must run without the retired host-worker socket'
      );
    await internal.workerProviderHealth.refresh();
    if (shouldAttach) {
      assert.equal(internal.workerProviderHealth.read(sid)?.state, 'healthy');
      const current = await app.inject({
        method: 'GET',
        url: '/api/sessions/' + sid,
        headers: { host: 'reverie:3000', cookie },
      });
      assert.equal(current.statusCode, 200);
      assert.equal(current.json().success, true);
      assert.equal(
        current.json().data.providerHealth?.state,
        'healthy',
        'Actual Session HTTP DTO must expose fresh Docker native health'
      );
      const company = await app.inject({
        method: 'GET',
        url: '/api/company',
        headers: { host: 'reverie:3000', cookie },
      });
      const e = company.json().data.employees.find((e: { id: string }) => e.id === eid);
      assert.equal(e.dockerProviderPlacement, current.json().data.providerHealth.dockerPlacement);
    }

    if (scenario === 'issued-live') {
      assert.equal(internal.workerProviderHealth.read(sid)?.state, 'healthy');
      const response = await app.inject({
        method: 'GET',
        url: '/api/company',
        headers: { host: 'reverie:3000', cookie },
      });
      assert.equal(response.statusCode, 200);
      const employee = response.json().data.employees.find((e: { id: string }) => e.id === eid);
      assert.equal(employee.providerHealth?.state, 'healthy');
      assert.equal(employee.dockerProviderPlacement, employee.providerHealth.dockerPlacement);
      assert.equal(
        JSON.parse(fs.readFileSync('/fixture/data/company.json', 'utf8')).dockerEmployeeContinuations[0].phase,
        'provider-issued'
      );
    }
    const session = internal.sessions.get(sid),
      reports = internal.dockerEmployeeRuntime.restorationReports;
    if (scenario === 'ram-attach-failed') {
      assert(session, 'An unknown attachment preserves its original candidate and dispatch fence');
      assert.equal(
        session.dockerContinuationViewCurrent,
        false,
        'Failed publication poisons its minted view even while canonical attendance/allowance stays true'
      );
      assert.equal(session.providerDispatchHeld, true);
      assert.equal(session.providerInputHeld, true);
      assert.equal(session.pid, null);
      assert.equal(ptys, 0);
      assert.equal(spawnAttempts, 1);
      assert(reports.some((report) => report.sessionId === sid && report.state === 'held'));
    } else if (shouldAttach) {
      assert(session, 'A genuine existing provider must restore a Session with empty control-local mux');
      if (scenario === 'retained-ready-without-original') assert.equal(session.docker?.containerName, destinationId);
      assert.equal(session.dockerContinuationViewCurrent, true);
      assert.equal(session.providerDispatchHeld, true);
      assert.equal(session.providerInputHeld, false);
      assert.equal(session.claudeSessionId, thread);
      assert.equal(session.claudeSessionIdPending, false);
      assert.equal(ptys, 1);
      if (!['ram-offline', 'retained-ready-missing-installer'].includes(scenario))
        assert(reports.some((r) => r.sessionId === sid && r.state === 'attached'));
    } else {
      assert.equal(session, undefined);
      assert.equal(ptys, 0);
      if (!['desired-off', 'ram-offline'].includes(scenario) && !missingInstallerScenario(scenario))
        assert(reports.some((r) => r.sessionId === sid && r.state === 'held'));
    }
    assert.equal(writes.length, 0, 'Restoring an existing viewer must not type or replay a draft');
    if (scenario.startsWith('codex-')) {
      assert(session);
      assert.equal(session.workspaceHookConfiguration, 'opted-out');
      assert.equal(session.admitHookReport('forged-generation'), 'refused');
      const headers = { host: 'reverie:3000', origin: 'http://reverie:3000', cookie, 'x-reverie-input-protocol': '2' };
      const post = (input: string, seq: number) =>
        app.inject({
          method: 'POST',
          url: '/api/sessions/' + sid + '/input',
          headers,
          payload: { input, useMux: false, clientId: 'namespace-http', seq },
        });
      const denied = await app.inject({
        method: 'POST',
        url: '/api/sessions/' + sid + '/input',
        headers: { host: 'reverie:3000', origin: 'http://reverie:3000', 'x-reverie-input-protocol': '2' },
        payload: { input: 'forbidden', useMux: false },
      });
      assert.equal(denied.statusCode, 401);
      assert.equal(writes.length, 0);
      const http = await post('http-original', 1);
      assert.equal(http.json().success, true);
      assert.deepEqual(writes, ['http-original']);
      assert.equal((await post('http-original', 1)).json().success, true);
      assert.deepEqual(writes, ['http-original']);
      const { default: WebSocket } = await import('ws');
      const ws = new WebSocket(
        'ws://127.0.0.1:' + server.boundPort + '/ws/sessions/' + sid + '/terminal?inputProtocol=2',
        { headers: { Host: 'reverie:3000', Origin: 'http://reverie:3000', Cookie: cookie } }
      );
      await new Promise<void>((resolve, reject) => {
        ws.once('open', resolve);
        ws.once('error', reject);
      });
      const send = (text: string, seq: number) =>
        new Promise<Record<string, unknown>>((resolve, reject) => {
          const timer = setTimeout(() => reject(Error('Actual WS input ACK missing')), 5000);
          const listener = (data: unknown) => {
            const x = JSON.parse(String(data));
            if (x.t === 'ia' && x.seq === seq) {
              clearTimeout(timer);
              ws.off('message', listener);
              resolve(x);
            }
          };
          ws.on('message', listener);
          ws.send(JSON.stringify({ t: 'i', d: text, cid: 'namespace-ws', seq, useMux: false }));
        });
      try {
        assert.equal((await send('ws-original', 1)).confirmed, true);
        assert.deepEqual(writes, ['http-original', 'ws-original']);
        assert.equal((await send('ws-original', 1)).confirmed, true);
        assert.equal(writes.length, 2);
        // Trusted input leases recheck actual canonical scoped permissions and
        // actual Session identity immediately before bytes, not only at capture.
        const { CompanyStore } = await import('../src/company-store.js');
        const { EmployeeSchema } = await import('../src/company-types.js');
        const { Session } = await import('../src/session.js');
        const actorSid = '66666666-6666-4666-8666-666666666666',
          actorId = '77777777-7777-4777-8777-777777777777';
        const actor = new Session({ id: actorSid, mode: 'shell', workingDir: '/fixture/work' });
        internal.sessions.set(actorSid, actor);
        const canonical = new CompanyStore('/fixture/data/company.json');
        await canonical.init();
        await canonical.update((state) => {
          state.employees.push(
            EmployeeSchema.parse({
              id: actorId,
              name: 'Scoped synthetic actor',
              icon: 'A',
              sessionId: actorSid,
              sessionGeneration: 1,
              position: 'Tester',
              expertise: ['testing'],
              desiredRunning: true,
              onVacation: false,
              createdAt: 1,
              permissions: { recoverEmployees: true },
            })
          );
        });
        const grant = internal.companyService.recoveryAction(eid, undefined, actorSid);
        const permissionCurrent = () => {
          try {
            grant.require();
            return true;
          } catch {
            return false;
          }
        };
        const permissionLease = internal.terminalInput.begin(
          session,
          { input: 'revoked-grant', useMux: false },
          permissionCurrent
        );
        assert.equal(permissionLease.state, 'admitted');
        await canonical.update((state) => {
          state.employees.find((e) => e.id === actorId)!.permissions.recoverEmployees = false;
        });
        assert.equal(permissionCurrent(), false);
        assert(permissionLease.state === 'admitted');
        assert.equal(permissionLease.operation.writeRaw(), false);
        permissionLease.operation.refuse();
        assert.equal(writes.length, 2);
        internal.sessions.delete(actorSid);
        await actor.stop(false);
        await canonical.update((state) => {
          state.employees = state.employees.filter((e) => e.id !== actorId);
        });
        assert.equal(session.providerDispatchHeld, true, 'Input must not clear original paid-effect fence');
        assert.throws(() => session.assertProviderLaunchAdmission());
        if (scenario === 'codex-identity') {
          const ownerLease = internal.terminalInput.begin(
            session,
            { input: 'old-owner', useMux: false },
            () => internal.sessions.get(sid) === session
          );
          assert(ownerLease.state === 'admitted');
          session.owner = 'replacement-owner';
          assert.equal(ownerLease.operation.writeRaw(), false);
          ownerLease.operation.refuse();
          assert.equal((await send('foreign-owner-ws', 2)).held, true);
          assert.equal(writes.length, 2);
        } else if (scenario === 'codex-stale') {
          const { CompanyStore } = await import('../src/company-store.js');
          const canonical = new CompanyStore('/fixture/data/company.json');
          await canonical.init();
          await canonical.update((state) => {
            state.employees[0]!.owner = 'replacement-owner';
          });
          assert.equal(session.dockerContinuationViewCurrent, false);
          assert.equal((await post('stale-http', 2)).json().success, false);
          assert.equal((await send('stale-ws', 2)).held, true);
          assert.equal(writes.length, 2);
        } else {
          failWrite = true;
          assert.equal((await post('uncertain-original', 2)).json().success, false);
          assert.equal(session.terminalInputHeld, true);
          assert.equal(writes.length, 3);
          failWrite = false;
          assert.equal((await post('uncertain-original', 2)).json().success, false);
          assert.equal((await send('unknown-must-not-replay', 2)).held, true);
          assert.equal(writes.length, 3);
        }
      } finally {
        ws.close();
        await new Promise<void>((resolve) => {
          if (ws.readyState === WebSocket.CLOSED) resolve();
          else ws.once('close', () => resolve());
        });
      }
    }
    if (scenario === 'attached') {
      assert.equal(internal.sessions.has(retiredSid), false, 'Dead retired pane must not restore an allocation');
      const retired = internal.store.getSession(retiredSid);
      assert(retired, 'Retired history must survive canonical startup stale cleanup');
      assert.equal(retired.nativePlanRetiredBy, 'bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb');
      assert.deepEqual(retired.claudeSessionChain, [thread]);
      assert.deepEqual(migrations.slice(0, 2), [staleEid, eid], 'Bad identity must be encountered before healthy one');
      assert.equal(legacyBatchCalls, 0, 'Startup must contain migration failures per employee');
      assert.equal(internal.sessions.has(staleSid), false);
      assert(
        reports.some(
          (report) =>
            report.sessionId === staleSid &&
            report.state === 'held' &&
            report.code === 'DOCKER_CONTINUATION_EXISTING_VIEW_UNCONFIRMED'
        )
      );
      assert(reports.some((report) => report.sessionId === sid && report.state === 'attached'));
      const state = JSON.parse(fs.readFileSync('/fixture/data/company.json', 'utf8'));
      assert.equal(
        state.dockerEmployeeContinuations.find((row: { employeeId: string }) => row.employeeId === staleEid).version,
        1,
        'Failed legacy migration must not publish even metadata'
      );
      assert.equal(
        state.dockerEmployeeContinuations.find((row: { employeeId: string }) => row.employeeId === eid).version,
        2,
        'Healthy employee must use the actual canonical migration method'
      );
      const { nativeOffice } = await import('../src/owner-auth/native-module.js');
      const key = nativeOffice().OfficeWorkerKey.open('/fixture/data/docker-runtime');
      const issuer = key.credentials();
      try {
        const row = state.dockerEmployeeContinuations.find((entry: { employeeId: string }) => entry.employeeId === eid);
        const signed = issuer.issue(JSON.stringify({
          employeeId: eid, sessionId: sid, sessionGeneration: row.request.sessionGeneration,
          containerId: destinationId, credentialId: row.credentialId,
        }));
        const headers = { host: 'reverie:3000', 'x-reverie-worker-identity': signed, 'x-reverie-parent-session': sid };
        const journal = await app.inject({ method: 'GET', url: '/api/agent/journal/map', headers });
        assert.equal(journal.statusCode, 200, 'The installed worker can read its journal through the actual live selection');
        const board = await app.inject({ method: 'GET', url: '/api/board/issues?mine=true&fields=id', headers });
        assert.equal(board.statusCode, 200, 'The installed worker can scope Board issues to its own employee');
        assert.deepEqual(board.json().data.issues, [{ id: 'i-selected' }]);
        const context = await app.inject({ method: 'GET', url: '/api/board/issue-context', headers });
        assert.equal(context.statusCode, 200, context.body);
        assert(context.json().data.roster.some((employee: { id: string; name: string }) => employee.id === eid && employee.name === 'Synthetic'));
        const boardRev = board.json().data.rev;
        const ownerHeaders = { host: 'reverie:3000', origin: 'http://reverie:3000', cookie };
        const saved = await app.inject({
          method: 'PATCH', url: '/api/board/issues/i-selected', headers: ownerHeaders,
          payload: { ifRev: boardRev, title: 'Updated on the installed Board' },
        });
        assert.equal(saved.statusCode, 200, saved.body);
        const repeated = await app.inject({
          method: 'PATCH', url: '/api/board/issues/i-selected', headers: ownerHeaders,
          payload: { ifRev: boardRev, title: 'A stale edit' },
        });
        assert.equal(repeated.statusCode, 409);
        const { BoardStore } = await import('../src/board-store.js');
        const reopened = new BoardStore('/fixture/data/board.json');
        await reopened.init();
        assert.equal(reopened.rev, boardRev + 1);
        assert.equal(reopened.issue('i-selected')?.title, 'Updated on the installed Board');
        await exerciseInstalledBoard(app, headers, boardRev + 1);
        const stale = await app.inject({ method: 'GET', url: '/api/agent/journal/map', headers: {
          ...headers, 'x-reverie-parent-session': staleSid,
        } });
        assert.equal(stale.statusCode, 403);
        const staleBoard = await app.inject({ method: 'GET', url: '/api/board/issues?mine=true', headers: {
          ...headers, 'x-reverie-parent-session': staleSid,
        } });
        assert.equal(staleBoard.statusCode, 403);
      } finally {
        issuer.close();
        key.close();
      }
    }
    assert.equal(physical.mutations, 0, 'Startup must not create/start/dispatch any provider');
    internal.store.flush();
    assert.deepEqual(JSON.parse(fs.readFileSync('/fixture/data/state.json', 'utf8'))[PROVIDER_LAUNCH_DISK_KEY], before);
    console.log(JSON.stringify({ scenario, passed: true, ptys, physicalMutations: physical.mutations }));
  } finally {
    await server.stop();
    for (const session of (
      server as unknown as { sessions: Map<string, import('../src/session.js').Session> }
    ).sessions.values())
      await session.stop(false);
    pty.spawn = oldSpawn;
    migrationPrototype.migrateProviderSource = originalMigration;
    if (oldBatchDescriptor) Object.defineProperty(migrationPrototype, 'migrateProviderSources', oldBatchDescriptor);
    else Reflect.deleteProperty(migrationPrototype, 'migrateProviderSources');
    PackagedDockerEngineCommand.prototype.run = originalRun;
    PackagedDockerEngineCommand.prototype.create = originalCreate;
  }
}
if (process.argv.includes('--namespace')) {
  const scenario = process.argv.at(-1)!;
  const child = spawnSync(process.execPath, ['--import', 'tsx', import.meta.filename, '--seed', scenario], {
    encoding: 'utf8',
    timeout: 20_000,
  });
  process.stdout.write(child.stdout);
  process.stderr.write(child.stderr);
  assert.equal(child.status, 0, 'Canonical fixture seed refused');
  await startup(scenario);
} else if (process.argv.includes('--seed')) {
  await seed(process.argv.at(-1)!);
} else {
  const { describe, it } = await import('vitest');
  describe('actual boxed WebServer startup restores only existing provider viewers', () => {
    for (const scenario of [
      'attached',
      'retained-ready-without-original',
      'retained-ready-missing-installer',
      'retained-ready-missing-installer-bad-token',
      'retained-ready-missing-installer-census-malformed',
      'retained-ready-missing-installer-census-unknown',
      'retained-ready-missing-installer-reappears',
      'retained-ready-missing-installer-key-revoked',
      'absent',
      'desired-off',
      'unknown',
      'issued-live',
      'issued-absent',
      'issued-held',
      'codex-input',
      'codex-stale',
      'codex-identity',
      'ram-startup',
      'ram-later',
      'ram-offline',
      'ram-absent',
      'ram-unsupported',
      'ram-attach-failed',
    ])
      it(
        scenario === 'attached' ? 'attached despite an unrelated canonical migration failure' : scenario,
        () => runBoxedStartupNamespace('test/docker-employee-startup-restore.test.ts', scenario),
        60_000
      );
  });
}
