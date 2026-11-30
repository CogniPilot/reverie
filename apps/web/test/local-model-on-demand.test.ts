/**
 * @fileoverview The office's local model server on demand: who needs it (local-model-demand.ts), when it is
 * loaded and unloaded, the driver that sends the orders (local-model-on-demand.ts), the control socket client
 * (local-model-server.ts) and the owner's view on GET /api/model-endpoints.
 *
 * Port: N/A (Fastify inject; a Unix socket under the OS temporary directory stands in for the runtime).
 */
import { afterEach, describe, expect, it } from 'vitest';
import Fastify from 'fastify';
import { mkdtempSync, readFileSync, rmSync } from 'node:fs';
import vm from 'node:vm';
import { createServer, type Server } from 'node:net';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import type { CompanyEmployee } from '../src/company-types.js';
import { getDataDir } from '../src/config/instance.js';
import { writeCustomModelHosts, type CustomModelHost } from '../src/custom-model-hosts.js';
import { resolveBoxedLocalModel, servedByOfficeModel } from '../src/docker-employee-local-model.js';
import { getCli } from '../src/config/cli-registry/registry.js';
import {
  LOCAL_MODEL_UNLOAD_GRACE_MS,
  localModelUsers,
  planLocalModel,
  type LocalModelDemandInput,
  type LocalModelUser,
} from '../src/local-model-demand.js';
import { LocalModelOnDemand, type LocalModelAuditEntry } from '../src/local-model-on-demand.js';
import {
  localModelControlSocket,
  orderLocalModel,
  type LocalModelOrder,
  type LocalModelServerStatus,
} from '../src/local-model-server.js';
import { registerCustomModelRoutes } from '../src/web/routes/custom-model-routes.js';
import type { SessionState } from '../src/types.js';

const OFFICE: CustomModelHost = { id: 'office', label: 'Office model', baseUrl: 'http://127.0.0.1:8092', apiKey: 'k' };
const CLOUD: CustomModelHost = { id: 'cloud', label: 'Cloud', baseUrl: 'https://models.example/v1' };
const MINUTE = 60_000;

type Employee = LocalModelDemandInput['employees'][number];

function employee(name: string, overrides: Partial<Employee> = {}): Employee {
  return {
    id: name.toLowerCase(),
    name,
    sessionId: 'session-' + name.toLowerCase(),
    onVacation: false,
    desiredRunning: true,
    runtimeRecipe: {
      mode: 'claude',
      customModel: { endpointId: 'office', modelId: 'qwen' },
    } as Employee['runtimeRecipe'],
    ...overrides,
  };
}

function input(overrides: Partial<LocalModelDemandInput> = {}): LocalModelDemandInput {
  return { employees: [], sessions: [], saved: () => undefined, hosts: [OFFICE, CLOUD], ...overrides };
}

function status(overrides: Partial<LocalModelServerStatus> = {}): LocalModelServerStatus {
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
    ...overrides,
  };
}

describe('who needs the office model', () => {
  it('counts an employee in the office whose recipe selects the office model, and nobody out of it', () => {
    const jinx = employee('Jinx');
    expect(localModelUsers(input({ employees: [jinx] }))).toEqual([{ kind: 'employee', id: 'jinx', name: 'Jinx' }]);
    // Out of the office: the vacation route saves both fields.
    expect(localModelUsers(input({ employees: [{ ...jinx, onVacation: true, desiredRunning: false }] }))).toEqual([]);
    // Stopped on purpose without being out of the office.
    expect(localModelUsers(input({ employees: [{ ...jinx, desiredRunning: false }] }))).toEqual([]);
  });

  it('ignores an employee whose recipe selects another endpoint, and an office model nobody saved', () => {
    const cloud = employee('Ada', {
      runtimeRecipe: {
        mode: 'claude',
        customModel: { endpointId: 'cloud', modelId: 'm' },
      } as Employee['runtimeRecipe'],
    });
    expect(localModelUsers(input({ employees: [cloud] }))).toEqual([]);
    expect(localModelUsers(input({ employees: [employee('Jinx')], hosts: [CLOUD] }))).toEqual([]);
    expect(servedByOfficeModel({ baseUrl: 'http://localhost:8092/v1' })).toBe(true);
    expect(servedByOfficeModel({ baseUrl: 'http://127.0.0.1:8080' })).toBe(false);
    expect(servedByOfficeModel({ baseUrl: 'https://127.0.0.1:8092' })).toBe(false);
    expect(servedByOfficeModel({ baseUrl: 'http://192.168.1.5:8092' })).toBe(false);
  });

  it('reads an older employee record whose model selection lives only in the saved session', () => {
    const older = employee('Jinx', { runtimeRecipe: undefined });
    const saved = (id: string): Pick<SessionState, 'customModel'> | undefined =>
      id === 'session-jinx' ? { customModel: { endpointId: 'office', modelId: 'qwen' } } : undefined;
    expect(localModelUsers(input({ employees: [older], saved }))).toEqual([
      { kind: 'employee', id: 'jinx', name: 'Jinx' },
    ]);
  });

  it('counts a running session of no employee, and never an employee session on its own', () => {
    const sessions = [
      {
        id: 'own',
        name: 'Owner terminal',
        pid: 42,
        status: 'idle' as const,
        customModel: { endpointId: 'office', modelId: 'qwen' },
      },
      {
        id: 'gone',
        name: 'Stopped',
        pid: null,
        status: 'stopped' as const,
        customModel: { endpointId: 'office', modelId: 'qwen' },
      },
      {
        id: 'session-jinx',
        name: 'Jinx',
        pid: 7,
        status: 'busy' as const,
        customModel: { endpointId: 'office', modelId: 'qwen' },
      },
    ];
    const away = employee('Jinx', { onVacation: true, desiredRunning: false });
    expect(localModelUsers(input({ employees: [away], sessions }))).toEqual([
      { kind: 'session', id: 'own', name: 'Owner terminal' },
    ]);
  });

  it('counts memory search when its embedding URL is the office model, and every open request', () => {
    expect(localModelUsers(input({ embedUrl: 'http://127.0.0.1:8092/v1' }))).toEqual([{ kind: 'embeddings' }]);
    expect(localModelUsers(input({ embedUrl: 'http://127.0.0.1:8080/v1' }))).toEqual([]);
    expect(localModelUsers(input({ server: { connections: 2 } }))).toEqual([{ kind: 'requests', count: 2 }]);
  });
});

describe('when the office model is loaded and unloaded', () => {
  const someone: LocalModelUser[] = [{ kind: 'employee', id: 'jinx', name: 'Jinx' }];

  it('starts the server as soon as anyone needs it, once', () => {
    expect(planLocalModel(someone, status(), 1000, 5000)).toEqual({ order: 'start' });
    expect(planLocalModel(someone, status({ state: 'loading', wanted: true }), undefined, 5000)).toEqual({});
    // A request waiting while nobody else needs the server is demand too.
    expect(planLocalModel([{ kind: 'requests', count: 1 }], status({ state: 'loading' }), 0, 0)).toEqual({
      order: 'start',
    });
  });

  it('keeps a loaded server for five minutes after the last need ends, then unloads it', () => {
    const ready = status({ state: 'ready', wanted: true, since: 0 });
    const first = planLocalModel([], ready, undefined, 10 * MINUTE);
    expect(first).toEqual({ idleSince: 10 * MINUTE, unloadAt: 10 * MINUTE + LOCAL_MODEL_UNLOAD_GRACE_MS });
    expect(planLocalModel([], ready, first.idleSince, 14 * MINUTE).order).toBeUndefined();
    expect(planLocalModel([], ready, first.idleSince, 15 * MINUTE)).toEqual({ order: 'stop', idleSince: 10 * MINUTE });
    // Someone needing it again inside the grace forgets the idle time.
    expect(planLocalModel(someone, ready, first.idleSince, 14 * MINUTE)).toEqual({});
  });

  it('keeps a server that became ready after its last need for five minutes from then', () => {
    const late = status({ state: 'ready', wanted: false, since: 12 * MINUTE });
    expect(planLocalModel([], late, 10 * MINUTE, 16 * MINUTE).unloadAt).toBe(17 * MINUTE);
    expect(planLocalModel([], late, 10 * MINUTE, 17 * MINUTE).order).toBe('stop');
  });

  it('withdraws the office start of a server nobody needs that is not loaded, and waits out a stop', () => {
    expect(planLocalModel([], status({ state: 'restarting', wanted: true }), undefined, 0).order).toBe('stop');
    expect(planLocalModel([], status({ state: 'stopped', wanted: true }), undefined, 0).order).toBe('stop');
    expect(planLocalModel([], status({ state: 'stopped' }), undefined, 0).order).toBeUndefined();
    expect(planLocalModel([], status({ state: 'stopping' }), undefined, 0).order).toBeUndefined();
  });
});

/** A runtime stand-in with the runtime's rules: start is idempotent, stop is refused while requests are open. */
class FakeRuntime {
  server = status();
  orders: LocalModelOrder[] = [];
  answer(order: LocalModelOrder, now: number): LocalModelServerStatus {
    this.orders.push(order);
    if (order === 'start') {
      this.server = { ...this.server, wanted: true, accepted: true };
      if (this.server.state === 'stopped') this.server = { ...this.server, state: 'loading', since: now };
    } else if (order === 'stop' && this.server.connections > 0) return { ...this.server, accepted: false };
    else if (order === 'stop') this.server = { ...this.server, state: 'stopped', wanted: false, since: now };
    return { ...this.server, accepted: true };
  }
}

describe('the office driver', () => {
  function office() {
    const runtime = new FakeRuntime();
    let now = 0;
    let employees = [employee('Jinx')];
    const audit: LocalModelAuditEntry[] = [];
    const lines: string[] = [];
    const driver = new LocalModelOnDemand({
      order: async (order) => runtime.answer(order, now),
      users: async (server) => localModelUsers(input({ employees, server })),
      now: () => now,
      log: (line) => lines.push(line),
      audit: (entry) => audit.push(entry),
    });
    return {
      runtime,
      driver,
      audit,
      lines,
      at: (minutes: number) => (now = minutes * MINUTE),
      set: (next: Employee[]) => (employees = next),
    };
  }

  it('unloads the model five minutes after its only user goes out of the office, and loads it when she returns', async () => {
    const o = office();
    await o.driver.tick();
    expect(o.runtime.orders).toEqual(['status', 'start']);
    expect(o.driver.view()).toMatchObject({ state: 'loading', users: ['Jinx'] });
    expect(o.driver.quiet()).toBe(true);
    o.runtime.server = { ...o.runtime.server, state: 'ready', since: 1 * MINUTE };
    o.at(30);
    await o.driver.tick();
    expect(o.driver.quiet()).toBe(false);
    o.set([employee('Jinx', { onVacation: true, desiredRunning: false })]);
    o.at(31);
    await o.driver.tick();
    expect(o.driver.view()).toMatchObject({ state: 'ready', users: [], unloadAt: 36 * MINUTE });
    o.at(35);
    await o.driver.tick();
    expect(o.runtime.orders.filter((order) => order === 'stop')).toEqual([]);
    o.at(36);
    await o.driver.tick();
    expect(o.runtime.server.state).toBe('stopped');
    expect(o.audit.map((entry) => entry.action)).toEqual(['local_model_load', 'local_model_unload']);
    expect(o.driver.view()).toMatchObject({ state: 'stopped', users: [] });
    o.set([employee('Jinx')]);
    o.at(50);
    await o.driver.tick();
    expect(o.runtime.server).toMatchObject({ state: 'loading', wanted: true });
    expect(o.audit.at(-1)).toMatchObject({ action: 'local_model_load', detail: { users: ['Jinx'] } });
  });

  it('loads the model for a request that waits while nobody is in the office, and keeps it while one is open', async () => {
    const o = office();
    o.set([]);
    o.runtime.server = status({ state: 'loading', connections: 1, waiting: 1 });
    await o.driver.tick();
    expect(o.runtime.orders).toEqual(['status', 'start']);
    expect(o.driver.view()).toMatchObject({ users: ['one open request'], waiting: 1 });
    // The request is relayed for a long time: it is demand on every tick.
    o.runtime.server = { ...o.runtime.server, state: 'ready', waiting: 0, since: 1 * MINUTE };
    o.at(20);
    await o.driver.tick();
    expect(o.runtime.orders.includes('stop')).toBe(false);
    o.runtime.server = { ...o.runtime.server, connections: 0 };
    o.at(21);
    await o.driver.tick();
    expect(o.driver.view()?.unloadAt).toBe(26 * MINUTE);
  });

  it('leaves the server loaded when its stop is refused for a request that just arrived', async () => {
    const o = office();
    o.set([]);
    o.runtime.server = status({ state: 'ready', wanted: true, since: 0 });
    await o.driver.tick();
    o.at(5);
    o.runtime.answer = function (order, now) {
      // A request arrives between the status and the stop.
      if (order === 'stop') this.server = { ...this.server, connections: 1 };
      return FakeRuntime.prototype.answer.call(this, order, now);
    };
    await o.driver.tick();
    expect(o.runtime.server.state).toBe('ready');
    expect(o.audit).toEqual([]);
    expect(o.lines.at(-1)).toContain('unload deferred');
  });

  it('shows an unreadable runtime instead of guessing, and logs one failure once', async () => {
    const lines: string[] = [];
    const driver = new LocalModelOnDemand({
      order: async () => {
        throw new Error('connect ENOENT');
      },
      users: async () => [],
      now: () => 0,
      log: (line) => lines.push(line),
      audit: () => {},
    });
    await driver.tick();
    await driver.tick();
    expect(driver.view()).toMatchObject({ state: 'unknown', error: 'connect ENOENT' });
    expect(driver.quiet()).toBe(true);
    expect(lines).toEqual(['[local-model] connect ENOENT']);
  });
});

describe('the control socket client', () => {
  let directory: string | undefined;
  let server: Server | undefined;
  afterEach(() => {
    server?.close();
    if (directory) rmSync(directory, { recursive: true, force: true });
    server = directory = undefined;
  });

  function runtime(reply: (line: string) => string | undefined): string {
    directory = mkdtempSync(join(tmpdir(), 'lmc-'));
    const socket = join(directory, 'control.sock');
    server = createServer((connection) => {
      connection.setEncoding('utf8');
      connection.once('data', (line: string) => {
        const answer = reply(line);
        if (answer !== undefined) connection.end(answer);
      });
    });
    server.listen(socket);
    return socket;
  }

  it('sends one command line and reads the status line', async () => {
    const seen: string[] = [];
    const socket = runtime((line) => {
      seen.push(line);
      return JSON.stringify(status({ state: 'ready', wanted: true, connections: 1 })) + '\n';
    });
    await new Promise((resolve) => server!.once('listening', resolve));
    await expect(orderLocalModel(socket, 'start')).resolves.toMatchObject({ state: 'ready', connections: 1 });
    expect(seen).toEqual(['start\n']);
  });

  it('refuses an answer it does not understand', async () => {
    const socket = runtime(() => '{"error":"unknown command"}\n');
    await new Promise((resolve) => server!.once('listening', resolve));
    await expect(orderLocalModel(socket, 'status')).rejects.toThrow('not understood');
  });

  it('is configured only by an absolute control socket path', () => {
    expect(localModelControlSocket({ REVERIE_MODEL_CONTROL_SOCKET: '/tmp/x/model-control.sock' })).toBe(
      '/tmp/x/model-control.sock'
    );
    expect(localModelControlSocket({ REVERIE_MODEL_CONTROL_SOCKET: 'relative.sock' })).toBeUndefined();
    expect(localModelControlSocket({})).toBeUndefined();
  });
});

describe('an employee coming back to the office', () => {
  it('launches whatever the model server is doing: a loading or stopped model is a wait, never a refusal', () => {
    // The launch check reads configuration only. Its requests wait at the model socket while the model loads.
    const jinx = employee('Jinx') as CompanyEmployee;
    const resolution = resolveBoxedLocalModel({
      entry: getCli('hands'),
      employee: jinx,
      saved: { customModel: { endpointId: 'office', modelId: 'qwen' } } as SessionState,
      hosts: [{ ...OFFICE, models: ['qwen'] }],
      modelSocketMounted: true,
    });
    expect(resolution.kind).toBe('ready');
    // The same change that brings her back makes her demand, before her laptop runs.
    expect(
      localModelUsers(input({ employees: [employee('Jinx', { onVacation: false, desiredRunning: true })] }))
    ).toHaveLength(1);
  });
});

describe('GET /api/model-endpoints', () => {
  it('says on the office model endpoint what the server does and who it is loaded for', async () => {
    await writeCustomModelHosts(getDataDir(), [OFFICE, CLOUD]);
    const app = Fastify();
    const view = { state: 'ready' as const, users: ['Jinx'], waiting: 0, restarts: 0 };
    registerCustomModelRoutes(app, { localModel: () => ({ view: () => view }) });
    const hosts = (await app.inject({ method: 'GET', url: '/api/model-endpoints' })).json() as Array<
      Record<string, unknown>
    >;
    expect(hosts.find((host) => host.id === 'office')).toMatchObject({ server: view, apiKeySet: true });
    expect(hosts.find((host) => host.id === 'office')).not.toHaveProperty('apiKey');
    expect(hosts.find((host) => host.id === 'cloud')).not.toHaveProperty('server');
    await app.close();
  });
});

describe('the local plan card', () => {
  const html = readFileSync(new URL('../src/web/public/company-plans.html', import.meta.url), 'utf8');
  const source = html.slice(html.indexOf('function localModelServerLine('), html.indexOf('function localPlanCards('));
  const line = vm.runInNewContext(`${source}\nlocalModelServerLine`, { Date, Number, Array, Math }) as (
    server: Record<string, unknown>
  ) => string;

  it('says what the office model server does and who it is loaded for', () => {
    expect(line({ state: 'ready', users: ['Jinx'] })).toBe('Model loaded for Jinx.');
    expect(line({ state: 'ready', users: [], unloadAt: Date.now() + 4.5 * MINUTE })).toBe(
      'Model loaded. Nobody needs it now; it unloads within 5 min.'
    );
    expect(line({ state: 'loading', users: ['Jinx'], waiting: 2 })).toBe('Model loading for Jinx; 2 waiting.');
    expect(line({ state: 'stopped', users: [] })).toBe('Model not loaded; it loads when someone needs it.');
    expect(line({ state: 'restarting', users: ['Jinx'], nextStartAt: Date.now() + 5000 })).toBe(
      'Model server stopped unexpectedly; it starts again within 1 min for Jinx.'
    );
    expect(line({ state: 'unknown', users: [] })).toBe('The office could not read its model server.');
  });
});
