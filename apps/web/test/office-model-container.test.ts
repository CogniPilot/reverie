/**
 * @fileoverview The office supervising its model container (office-model-container.ts): the container it makes, its
 * start, a start refused for the GPU and tried again with backoff, an office restart that finds it running, its
 * replacement, demand-driven loading through it (local-model-on-demand.ts), the GPU readout while it is down
 * (host-gpu.ts), and the Engine adapter (docker-office-model-container.ts, docker-engine-command.ts).
 *
 * Port: N/A (controlled Engine and runtime fakes; temporary files only).
 */
import { describe, expect, it } from 'vitest';
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import vm from 'node:vm';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { PackagedDockerEngineCommand } from '../src/docker-engine-command.js';
import { findContainer, officeSelf } from '../src/docker-office-model-container.js';
import { dockerGpuRefusal } from '../src/docker-worker-gpu-availability.js';
import { readConfiguredGpu } from '../src/host-gpu.js';
import type { RuntimePart } from '../src/runtime-parts.js';
import { localModelUsers, type LocalModelDemandInput } from '../src/local-model-demand.js';
import { LocalModelOnDemand, type LocalModelAuditEntry } from '../src/local-model-on-demand.js';
import type { LocalModelOrder, LocalModelServerStatus } from '../src/local-model-server.js';
import {
  MODEL_CONTAINER_RETRY_FIRST_MS,
  MODEL_CONTAINER_RETRY_LONGEST_MS,
  MODEL_CONTAINER_STABLE_MS,
  OFFICE_MODEL_DEFINITION_LABEL,
  OfficeModelContainer,
  modelContainerDown,
  officeModelDefinition,
  officeModelSettings,
  type ModelContainerRow,
  type OfficeModelContainerAuditEntry,
  type OfficeSelf,
} from '../src/office-model-container.js';

const GPU = 'nvidia.com/gpu=GPU-35850527-2c54-02a5-1563-59b3042f27b0';
const RUNTIME =
  '/nix/store/r6bv8p3jdcgzz0zyj1nvr25vpz8qv66z-reverie-container-runtime-0.1.0/bin/reverie-container-runtime';
const IMAGE = 'sha256:' + 'c'.repeat(64);
const CDI_REFUSAL =
  'Command failed: /bin/docker --host unix:///run/reverie-engine/docker.sock container start x\n' +
  'Error response from daemon: failed to create task: CDI device injection failed: unresolvable CDI devices ' +
  GPU;

function bind(Source: string, Destination: string, RW = true) {
  return { Type: 'bind', Source, Destination, RW };
}

/** The office as the live deployment describes it: the shape of its real mounts, without any of its data. */
function self(overrides: Partial<OfficeSelf> = {}): OfficeSelf {
  return {
    name: 'reverie',
    image: IMAGE,
    user: '1000:100',
    entrypoint: ['/bin/tini', '-g', '-s', '--', RUNTIME, '/usr/local/bin/reverie-start'],
    mounts: [
      bind('/host/reverie/models', '/models', false),
      bind('/host/reverie/companies/default/data', '/instances/default'),
      bind('/host/reverie/companies/default/home', '/home/agent'),
      bind('/host/reverie/runtime/control', '/run/reverie-control'),
      bind('/var/run/docker.sock', '/run/reverie-engine/docker.sock', false),
    ],
    ...overrides,
  };
}

const ENV = {
  REVERIE_MODEL_CONTAINER_GPU: GPU,
  REVERIE_MODEL_SHARED_DIR: '/run/reverie-control/model-container',
  REVERIE_MODEL_CONTROL_SOCKET: '/run/reverie-control/model-container/model-control.sock',
  REVERIE_LOCAL_MODEL: '/models/qwen.gguf',
  REVERIE_LOCAL_MODEL_ALIAS: 'qwen3.8-27b-abliterated',
  REVERIE_LOCAL_MODEL_KEY_FILE: '/run/reverie-control/models/api-key',
  REVERIE_LOCAL_MODEL_SOCKET: '/run/reverie-control/models/default.sock',
  REVERIE_LOCAL_MODEL_MMPROJ: '',
  REVERIE_OWNER_PASSWORD: 'never passed on',
};

function settings(env: NodeJS.ProcessEnv = ENV) {
  const value = officeModelSettings(env);
  if (!value) throw Error('settings expected');
  return value;
}

function definition(office = self()) {
  const value = officeModelDefinition(office, settings());
  if ('refused' in value) throw Error(value.refused);
  return value;
}

describe('the model container the office makes', () => {
  it('holds the GPU, the model folder, the key and the shared directory, and nothing of the office data', () => {
    const made = definition();
    expect(made.name).toBe('reverie-model');
    const configuration = made.configuration as Record<string, Record<string, unknown> & unknown[]>;
    expect(configuration).toMatchObject({
      Image: IMAGE,
      User: '1000:100',
      Entrypoint: ['/bin/tini', '-g', '-s', '--', RUNTIME, '--model-only'],
      Cmd: [],
      NetworkDisabled: true,
      Labels: { 'org.reverie.purpose': 'office-model-v1', 'reverie.office.model.office': 'reverie' },
    });
    expect(configuration.Labels[OFFICE_MODEL_DEFINITION_LABEL]).toBe(made.digest);
    expect(configuration.HostConfig).toMatchObject({
      DeviceRequests: [{ Driver: 'cdi', Count: 0, DeviceIDs: [GPU] }],
      NetworkMode: 'none',
      ReadonlyRootfs: true,
      CapDrop: ['ALL'],
      SecurityOpt: ['no-new-privileges:true'],
      RestartPolicy: { Name: 'no' },
    });
    expect(configuration.HostConfig.Mounts).toEqual([
      {
        Type: 'bind',
        Source: '/host/reverie/models',
        Target: '/models',
        ReadOnly: true,
        BindOptions: { Propagation: 'rprivate' },
      },
      {
        Type: 'bind',
        Source: '/host/reverie/runtime/control/models/api-key',
        Target: '/run/reverie-model-key/api-key',
        ReadOnly: true,
        BindOptions: { Propagation: 'rprivate' },
      },
      {
        Type: 'bind',
        Source: '/host/reverie/runtime/control/model-container',
        Target: '/run/reverie-model-shared',
        ReadOnly: false,
        BindOptions: { Propagation: 'rprivate' },
      },
    ]);
    // The laptops' model socket folder, the company data, the home and the Engine are not given.
    const text = JSON.stringify(configuration);
    for (const absent of ['/instances/default', '/home/agent', 'docker.sock', 'control/models"', 'never passed on'])
      expect(text).not.toContain(absent);
    expect(configuration.Env).toEqual([
      'REVERIE_LOCAL_MODEL=/models/qwen.gguf',
      'REVERIE_LOCAL_MODEL_ALIAS=qwen3.8-27b-abliterated',
      'REVERIE_LOCAL_MODEL_KEY_FILE=/run/reverie-model-key/api-key',
      'REVERIE_MODEL_SHARED_DIR=/run/reverie-model-shared',
      'TMPDIR=/tmp',
    ]);
  });

  it('changes its digest with the image or the GPU, and not otherwise', () => {
    expect(definition().digest).toBe(definition().digest);
    expect(definition(self({ image: 'sha256:' + 'd'.repeat(64) })).digest).not.toBe(definition().digest);
    const other = officeModelDefinition(
      self(),
      settings({ ...ENV, REVERIE_MODEL_CONTAINER_GPU: 'nvidia.com/gpu=GPU-00000000-0000-0000-0000-000000000001' })
    );
    expect('digest' in other).toBe(true);
    expect('digest' in other && other.digest).not.toBe(definition().digest);
  });

  it('is not made where a part of it is missing, and says which', () => {
    const refused = (office: OfficeSelf, env: NodeJS.ProcessEnv = ENV) => {
      const value = officeModelDefinition(office, settings(env));
      return 'refused' in value ? value.refused : undefined;
    };
    expect(refused(self({ entrypoint: ['/bin/sh'] }))).toMatch(/no container runtime/);
    expect(refused(self({ mounts: self().mounts.filter((m) => m.Destination !== '/models') }))).toMatch(/model file/);
    expect(
      refused(
        self({ mounts: self().mounts.map((m) => (m.Destination === '/run/reverie-control' ? { ...m, RW: false } : m)) })
      )
    ).toMatch(/shared model directory/);
    expect(refused(self(), { ...ENV, REVERIE_MODEL_CONTAINER_GPU: 'all' })).toMatch(/GPU device/);
    expect(refused(self(), { ...ENV, REVERIE_LOCAL_MODEL: '/models/../etc/passwd' })).toMatch(/model file/);
    expect(officeModelSettings({ ...ENV, REVERIE_MODEL_CONTAINER_GPU: '' })).toBeUndefined();
    expect(officeModelSettings({ ...ENV, REVERIE_MODEL_SHARED_DIR: undefined })).toBeUndefined();
  });
});

/** The Engine as far as the model container goes. */
class FakeEngine {
  row: ModelContainerRow | null = null;
  calls: string[] = [];
  refuse?: string;
  busy = false;
  create(_name: string, configuration: Readonly<Record<string, unknown>>): string {
    this.calls.push('create');
    this.row = {
      id: 'e'.repeat(64),
      labels: configuration.Labels as Record<string, string>,
      running: false,
      exitCode: 0,
      error: '',
    };
    return this.row.id;
  }
  start(): void {
    this.calls.push('start');
    if (this.refuse) throw Error(this.refuse);
    this.row = { ...this.row!, running: true };
  }
  exit(code: number): void {
    this.row = { ...this.row!, running: false, exitCode: code };
  }
}

function supervised(engine = new FakeEngine()) {
  let now = 1_000_000;
  const audit: OfficeModelContainerAuditEntry[] = [];
  const lines: string[] = [];
  let selfReads = 0;
  const container = new OfficeModelContainer(settings(), {
    self: async () => {
      selfReads += 1;
      return self();
    },
    find: async () => engine.row,
    create: async (name, configuration) => engine.create(name, configuration),
    start: async () => engine.start(),
    stop: async () => {
      engine.calls.push('stop');
      engine.row = { ...engine.row!, running: false };
    },
    remove: async () => {
      engine.calls.push('remove');
      engine.row = null;
    },
    idle: async () => !engine.busy,
    gpuRefusal: dockerGpuRefusal,
    now: () => now,
    log: (line) => lines.push(line),
    audit: (entry) => audit.push(entry),
  });
  return {
    engine,
    container,
    audit,
    lines,
    selfReads: () => selfReads,
    after: (ms: number) => (now += ms),
    now: () => now,
  };
}

describe('the office supervising its model container', () => {
  it('makes and starts it when it is missing, and records both', async () => {
    const s = supervised();
    expect(await s.container.ensure()).toEqual({ state: 'running', name: 'reverie-model' });
    expect(s.engine.calls).toEqual(['create', 'start']);
    expect(s.audit.map((entry) => entry.action)).toEqual(['model_container_create', 'model_container_start']);
    // Running: nothing more is done, and the office's own container is read once.
    await s.container.ensure();
    expect(s.engine.calls).toEqual(['create', 'start']);
    expect(s.selfReads()).toBe(1);
  });

  it('shows a start refused for the GPU with its reason and tries again later, doubling the wait', async () => {
    const s = supervised();
    s.engine.refuse = CDI_REFUSAL;
    const first = await s.container.ensure();
    expect(first).toEqual({
      state: 'unavailable',
      reason: 'the GPU is unavailable: the container engine could not resolve the GPU device (CDI)',
      failures: 1,
      nextTryAt: s.now() + MODEL_CONTAINER_RETRY_FIRST_MS,
    });
    expect(modelContainerDown(s.container.view())).toMatch(
      /^the model container that holds the GPU is not running \(the GPU is unavailable: .*\); the office tries it again at \d\d:\d\d:\d\d UTC$/
    );
    // Before the wait has passed nothing is asked of the Engine.
    s.after(MODEL_CONTAINER_RETRY_FIRST_MS - 1);
    await s.container.ensure();
    expect(s.engine.calls).toEqual(['create', 'start']);
    s.after(1);
    expect(await s.container.ensure()).toMatchObject({
      failures: 2,
      nextTryAt: s.now() + 2 * MODEL_CONTAINER_RETRY_FIRST_MS,
    });
    expect(s.engine.calls).toEqual(['create', 'start', 'start']);
    for (let i = 0; i < 12; i += 1) {
      s.after(MODEL_CONTAINER_RETRY_LONGEST_MS);
      await s.container.ensure();
    }
    expect(s.container.view()).toMatchObject({ nextTryAt: s.now() + MODEL_CONTAINER_RETRY_LONGEST_MS });
    // The GPU is back: the next try starts it, and the reason goes.
    delete s.engine.refuse;
    s.after(MODEL_CONTAINER_RETRY_LONGEST_MS);
    expect(await s.container.ensure()).toEqual({ state: 'running', name: 'reverie-model' });
    expect(modelContainerDown(s.container.view())).toBeUndefined();
    // The failures count until it has run for ten minutes.
    s.engine.exit(1);
    expect(await s.container.ensure()).toMatchObject({ state: 'unavailable', failures: 15 });
  });

  it('starts one that exited again only after its wait, and starts counting afresh once it has run for ten minutes', async () => {
    const s = supervised();
    await s.container.ensure();
    s.engine.exit(1);
    expect(await s.container.ensure()).toMatchObject({
      state: 'unavailable',
      reason: 'the model container exited (status 1)',
      failures: 1,
    });
    s.after(MODEL_CONTAINER_RETRY_FIRST_MS);
    expect(await s.container.ensure()).toMatchObject({ state: 'running' });
    s.after(MODEL_CONTAINER_STABLE_MS);
    await s.container.ensure();
    s.engine.exit(1);
    expect(await s.container.ensure()).toMatchObject({ failures: 1 });
  });

  it('finds the model container still running after an office restart and leaves it as it is', async () => {
    const engine = new FakeEngine();
    engine.create('reverie-model', definition().configuration);
    engine.row = { ...engine.row!, running: true };
    engine.calls = [];
    const s = supervised(engine);
    expect(await s.container.ensure()).toEqual({ state: 'running', name: 'reverie-model' });
    expect(engine.calls).toEqual([]);
    expect(s.audit).toEqual([]);
    // One that was stopped while the office was away is started at once.
    engine.exit(0);
    const again = supervised(engine);
    await again.container.ensure();
    expect(engine.calls).toEqual(['start']);
  });

  it('replaces one made from another definition once its server has no open request', async () => {
    const engine = new FakeEngine();
    engine.create('reverie-model', definition(self({ image: 'sha256:' + 'd'.repeat(64) })).configuration);
    engine.row = { ...engine.row!, running: true };
    engine.calls = [];
    engine.busy = true;
    const s = supervised(engine);
    expect(await s.container.ensure()).toMatchObject({ state: 'running' });
    expect(engine.calls).toEqual([]);
    engine.busy = false;
    await s.container.ensure();
    expect(engine.calls).toEqual(['stop', 'remove', 'create', 'start']);
    expect(engine.row?.labels[OFFICE_MODEL_DEFINITION_LABEL]).toBe(definition().digest);
    expect(s.audit.map((entry) => entry.action)).toEqual([
      'model_container_replace',
      'model_container_create',
      'model_container_start',
    ]);
  });

  it('never touches a container under that name that the office did not make', async () => {
    const engine = new FakeEngine();
    engine.row = {
      id: 'f'.repeat(64),
      labels: { 'org.reverie.purpose': 'something-else' },
      running: false,
      exitCode: 0,
      error: '',
    };
    const s = supervised(engine);
    expect(await s.container.ensure()).toMatchObject({
      state: 'unavailable',
      reason: 'a container named reverie-model that the office did not make is in the way',
    });
    expect(engine.calls).toEqual([]);
  });
});

/** The model container's server as its control socket answers, reachable only while the container runs. */
class FakeServer {
  server: LocalModelServerStatus = {
    state: 'stopped',
    wanted: false,
    connections: 0,
    waiting: 0,
    restarts: 0,
    nextStartAt: null,
    lastExit: null,
    since: 0,
    accepted: true,
  };
  orders: LocalModelOrder[] = [];
  constructor(private readonly engine: FakeEngine) {}
  answer(order: LocalModelOrder, now: number): LocalModelServerStatus {
    if (!this.engine.row?.running) throw Error('connect ENOENT model-control.sock');
    this.orders.push(order);
    if (order === 'start' && this.server.state === 'stopped')
      this.server = { ...this.server, wanted: true, state: 'loading', since: now };
    else if (order === 'start') this.server = { ...this.server, wanted: true };
    else if (order === 'stop') this.server = { ...this.server, state: 'stopped', wanted: false, since: now };
    return { ...this.server, accepted: true };
  }
}

describe('demand-driven loading through the model container', () => {
  const MINUTE = 60_000;
  function office() {
    const s = supervised();
    const runtime = new FakeServer(s.engine);
    const audit: LocalModelAuditEntry[] = [];
    const jinx = {
      id: 'jinx',
      name: 'Jinx',
      sessionId: 'session-jinx',
      onVacation: false,
      desiredRunning: true,
      runtimeRecipe: { mode: 'claude', customModel: { endpointId: 'office', modelId: 'qwen' } },
    } as LocalModelDemandInput['employees'][number];
    let employees = [jinx];
    const driver = new LocalModelOnDemand({
      order: async (order) => runtime.answer(order, s.now()),
      users: async (server) =>
        localModelUsers({
          employees,
          sessions: [],
          saved: () => undefined,
          hosts: [{ id: 'office', label: 'Office model', baseUrl: 'http://127.0.0.1:8092' }],
          ...(server ? { server } : {}),
        }),
      container: () => s.container.ensure(),
      now: s.now,
      log: () => {},
      audit: (entry) => audit.push(entry),
    });
    return { s, runtime, driver, audit, jinx, set: (next: typeof employees) => (employees = next) };
  }

  it('shows the model as unavailable while the GPU is refused, and loads it once the container runs', async () => {
    const o = office();
    o.s.engine.refuse = CDI_REFUSAL;
    await o.driver.tick();
    expect(o.driver.view()).toMatchObject({
      state: 'unavailable',
      users: ['Jinx'],
      reason: 'the GPU is unavailable: the container engine could not resolve the GPU device (CDI)',
      nextStartAt: o.s.now() + MODEL_CONTAINER_RETRY_FIRST_MS,
    });
    expect(o.runtime.orders).toEqual([]);
    expect(o.driver.quiet()).toBe(true);
    delete o.s.engine.refuse;
    o.s.after(MODEL_CONTAINER_RETRY_FIRST_MS);
    await o.driver.tick();
    expect(o.runtime.orders).toEqual(['status', 'start']);
    expect(o.driver.view()).toMatchObject({ state: 'loading', users: ['Jinx'] });
    expect(o.audit.map((entry) => entry.action)).toEqual(['local_model_load']);
  });

  it('unloads the model when nobody needs it and keeps the container running without it', async () => {
    const o = office();
    await o.driver.tick();
    o.runtime.server = { ...o.runtime.server, state: 'ready', since: o.s.now() };
    o.set([]);
    o.s.after(MINUTE);
    await o.driver.tick();
    o.s.after(5 * MINUTE);
    await o.driver.tick();
    expect(o.runtime.server.state).toBe('stopped');
    expect(o.s.engine.row?.running).toBe(true);
    expect(o.s.engine.calls).toEqual(['create', 'start']);
    // She comes back: the server is loaded again in the same container.
    o.set([o.jinx]);
    o.s.after(MINUTE);
    await o.driver.tick();
    expect(o.runtime.server).toMatchObject({ state: 'loading', wanted: true });
    expect(o.audit.map((entry) => entry.action)).toEqual([
      'local_model_load',
      'local_model_unload',
      'local_model_load',
    ]);
  });

  it('sends start again to a model container that came back, since it forgets the office start', async () => {
    const o = office();
    await o.driver.tick();
    o.s.engine.exit(137);
    await o.driver.tick();
    expect(o.driver.view()).toMatchObject({ state: 'unavailable', reason: 'the model container exited (status 137)' });
    o.runtime.server = { ...o.runtime.server, state: 'stopped', wanted: false };
    o.s.after(MODEL_CONTAINER_RETRY_FIRST_MS);
    await o.driver.tick();
    expect(o.runtime.server).toMatchObject({ state: 'loading', wanted: true });
  });
});

describe('the GPU readout of an office whose GPU is in the model container', () => {
  it('says the model container is down instead of reading its last file, and reads its telemetry part otherwise', async () => {
    const directory = mkdtempSync(join(tmpdir(), 'office-model-gpu-'));
    try {
      const now = Date.now();
      writeFileSync(join(directory, 'gpu.json'), JSON.stringify({ updatedAt: now, gpus: [{ utilization: 5 }] }));
      writeFileSync(
        join(directory, 'runtime.json'),
        JSON.stringify({
          updatedAt: now,
          parts: {
            telemetry: { state: 'failing', reason: 'exited: 9', failures: 2, nextTryAt: now + 5000, since: now },
          },
        })
      );
      const env = {
        REVERIE_GPU_STATUS_FILE: join(directory, 'gpu.json'),
        REVERIE_MODEL_RUNTIME_STATUS_FILE: join(directory, 'runtime.json'),
        REVERIE_RUNTIME_STATUS_FILE: join(directory, 'office-runtime.json'),
      };
      expect(await readConfiguredGpu(env, now)).toMatchObject({ available: true, utilization: 5 });
      expect(await readConfiguredGpu(env, now, 'the model container that holds the GPU is not running (x)')).toEqual({
        available: false,
        utilization: null,
        memoryUsedMb: null,
        memoryTotalMb: null,
        count: 0,
        reason: 'the model container that holds the GPU is not running (x)',
      });
      writeFileSync(
        join(directory, 'gpu.json'),
        JSON.stringify({ updatedAt: now, gpus: [], unavailable: 'no driver' })
      );
      expect((await readConfiguredGpu(env, now)).reason).toMatch(/^GPU telemetry is not running \(exited: 9\)/);
    } finally {
      rmSync(directory, { recursive: true, force: true });
    }
  });

  it('is shown on the local plan card', () => {
    const html = readFileSync(new URL('../src/web/public/company-plans.html', import.meta.url), 'utf8');
    const source = html.slice(html.indexOf('function localModelServerLine('), html.indexOf('function localPlanCards('));
    const line = vm.runInNewContext(`${source}\nlocalModelServerLine`, { Date, Number, Array, Math }) as (
      server: Record<string, unknown>
    ) => string;
    expect(
      line({ state: 'unavailable', users: ['Jinx'], reason: 'the GPU is unavailable', nextStartAt: Date.now() + 5000 })
    ).toBe('Model unavailable: the GPU is unavailable; the office tries again within 1 min.');
  });
});

describe('the Engine adapter', () => {
  const id = 'a'.repeat(64);
  const mountinfo = `1 2 0:1 /docker/containers/${id}/hostname /etc/hostname rw - ext4 /dev/x rw\n`;

  it('reads the office as the container its mount table names', async () => {
    const asked: string[][] = [];
    const engine = {
      run: async (args: readonly string[]) => {
        asked.push([...args]);
        return JSON.stringify([
          {
            Id: id,
            Name: '/reverie',
            Image: IMAGE,
            Config: { User: '1000:100', Entrypoint: self().entrypoint },
            State: { Running: true },
            Mounts: [
              { Type: 'bind', Source: '/host/models', Destination: '/models', RW: false, Propagation: 'rprivate' },
            ],
          },
        ]);
      },
      createOfficeModel: async () => '',
    };
    expect(await officeSelf(engine, mountinfo)).toEqual({
      name: 'reverie',
      image: IMAGE,
      user: '1000:100',
      entrypoint: self().entrypoint,
      mounts: [{ Type: 'bind', Source: '/host/models', Destination: '/models', RW: false, Propagation: 'rprivate' }],
    });
    expect(asked).toEqual([['container', 'inspect', id]]);
    await expect(officeSelf(engine, '')).rejects.toThrow(/cannot tell/);
  });

  it('finds the model container only under its exact name', async () => {
    const replies: string[] = [];
    const engine = { run: async () => replies.shift() ?? '', createOfficeModel: async () => '' };
    expect(await findContainer(engine, 'reverie-model')).toBeNull();
    replies.push(
      id + '\n',
      JSON.stringify([
        {
          Id: id,
          Name: '/reverie-model',
          Image: IMAGE,
          Config: { Labels: { 'org.reverie.purpose': 'office-model-v1' } },
          State: { Running: false, ExitCode: 128, Error: 'unresolvable CDI devices' },
        },
      ])
    );
    expect(await findContainer(engine, 'reverie-model')).toEqual({
      id,
      labels: { 'org.reverie.purpose': 'office-model-v1' },
      running: false,
      exitCode: 128,
      error: 'unresolvable CDI devices',
    });
    replies.push(id + '\n' + 'b'.repeat(64) + '\n');
    await expect(findContainer(engine, 'reverie-model')).rejects.toThrow(/more than one/);
  });

  it('creates no container but the model container of the office it names', () => {
    const command = new PackagedDockerEngineCommand();
    const labels = { 'org.reverie.purpose': 'office-model-v1', 'reverie.office.model.office': 'reverie' };
    expect(() => command.createOfficeModel('reverie-boxed-x', { Labels: labels })).toThrow(/Fixed office model/);
    expect(() => command.createOfficeModel('other-model', { Labels: labels })).toThrow(/Fixed office model/);
    expect(() =>
      command.createOfficeModel('reverie-model', {
        Labels: { ...labels, 'org.reverie.purpose': 'boxed-nix-prepare-v1' },
      })
    ).toThrow(/Fixed office model/);
  });
});

describe('a local model the runtime cannot set up', () => {
  it('is unavailable with the runtime reason and next try, and nothing is ordered until it is set up', async () => {
    let part: RuntimePart = {
      state: 'failing',
      reason: 'model inputs must be existing regular files',
      failures: 2,
      nextTryAt: 5000,
      since: 0,
    };
    const orders: LocalModelOrder[] = [];
    const driver = new LocalModelOnDemand({
      order: async (order) => {
        orders.push(order);
        return {
          state: 'stopped',
          wanted: false,
          connections: 0,
          waiting: 0,
          restarts: 0,
          nextStartAt: null,
          lastExit: null,
          since: 0,
          accepted: true,
        };
      },
      users: async () => [{ kind: 'embeddings' }],
      part: async () => part,
      now: () => 0,
      log: () => {},
      audit: () => {},
    });
    await driver.tick();
    expect(driver.view()).toEqual({
      state: 'unavailable',
      users: ['memory search'],
      waiting: 0,
      restarts: 2,
      nextStartAt: 5000,
      reason: 'the local model could not be set up: model inputs must be existing regular files',
    });
    expect(orders).toEqual([]);
    part = { state: 'running', since: 1 };
    await driver.tick();
    expect(orders).toEqual(['status', 'start']);
  });
});
