/** Source assembly lifecycle controls; actual canonical services, owned fixtures, app.inject only. */
import fs from 'node:fs/promises';
import { join } from 'node:path';
import { tmpdir } from 'node:os';
import * as nativeFs from 'node:fs';
import Fastify from 'fastify';
import cookie from '@fastify/cookie';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { CompanyStore } from '../src/company-store.js';
import { CompanyService, type CompanyServiceDeps } from '../src/company-service.js';
import { EmployeeSchema } from '../src/company-types.js';
import {
  DOCKER_WORKER_IDENTITY_HEADER,
  DockerWorkerIdentityAuthentication,
  registerDockerWorkerIdentity,
} from '../src/docker-worker-identity.js';
import { OwnerAuthStore } from '../src/owner-auth/store.js';
import { OwnerAuthService } from '../src/owner-auth/service.js';
import { registerOwnerPolicy } from '../src/owner-auth/policy.js';
import {
  createGoalServerAssembly,
  type GoalServerInput,
  type GoalServerProvisioning,
} from '../src/goal-server-assembly.js';
import { registerGoalServiceRoutes } from '../src/web/routes/goal-routes.js';
import { INACCESSIBLE_GOAL_AUTH } from '../src/goal-access.js';
import type { SessionRegistryReader } from '../src/rest-canonical-metadata.js';

describe('actual canonical Goal server assembly lifecycle', () => {
  let root: string,
    owner: OwnerAuthService,
    token: string,
    store: CompanyStore,
    config: GoalServerProvisioning,
    clock: number;
  const apps: ReturnType<typeof Fastify>[] = [];
  beforeEach(async () => {
    root = await fs.mkdtemp(join(tmpdir(), 'goal-assembly-fixture-'));
    clock = Date.now();
    owner = new OwnerAuthService({
      store: new OwnerAuthStore(join(root, 'owner-auth.json')),
      auditFile: join(root, 'audit.jsonl'),
      setupEnabled: true,
      now: () => clock,
    });
    const credentials = { username: 'SYNTHETIC_ASSEMBLY_OWNER', password: 'synthetic-Owner!31-assembly' };
    await owner.setup(credentials.username, credentials.password, credentials.password, '127.0.0.1');
    token = (await owner.login(credentials.username, credentials.password, '127.0.0.1')).session!;
    store = new CompanyStore(join(root, 'company.json'));
    await store.init();
    await store.update(() => {});
    const file = join(root, 'nonces.json');
    await fs.writeFile(
      file,
      JSON.stringify({
        version: 1,
        storeId: '11111111-2222-4333-8444-555555555555',
        capacity: 2,
        revision: 0,
        clockFloor: 100000,
        entries: [],
      })
    );
    await fs.writeFile(file + '.lock', '');
    const flock = nativeFs.realpathSync(
      (process.env.PATH ?? '')
        .split(':')
        .map((path) => join(path, 'flock'))
        .find((path) => nativeFs.existsSync(path))!
    );
    config = {
      kind: 'canonical-goal-provisioning',
      mode: 'owner-and-employee',
      issuer: () => undefined,
      custody: {
        assertPrivateCustody: (path) => {
          if (path !== store.file) throw Error('wrong synthetic scope');
        },
      },
      nonce: {
        file,
        storeId: '11111111-2222-4333-8444-555555555555',
        capacity: 2,
        flockExecutable: flock,
        authorityNamespace: join(root, 'authority'),
        assertPrivateCustody: (scope) => {
          if (scope.file !== file) throw Error('wrong nonce scope');
        },
        now: () => 100000,
      },
    };
  });
  afterEach(async () => {
    for (const app of apps.splice(0)) await app.close();
    if (root?.startsWith(join(tmpdir(), 'goal-assembly-fixture-'))) await fs.rm(root, { recursive: true, force: true });
  });
  const company = (auth: ReturnType<typeof createGoalServerAssembly>['authentication'], canonical = store) =>
    new CompanyService(canonical, {
      goalAuthentication: auth,
      getSession: () => undefined,
      chatrooms: {
        rooms: () => [],
        room: () => undefined,
        addMember: () => {
          throw Error('not used');
        },
        setStatus: () => {
          throw Error('not used');
        },
      },
      research: {
        inspect: async () => undefined,
        start: async () => {
          throw Error('no effect');
        },
        stop: async () => {
          throw Error('no effect');
        },
      },
    } as CompanyServiceDeps);
  const sessions = { getSession: () => undefined } as Pick<SessionRegistryReader, 'getSession'>;
  const retirement = { isRetired: () => false };
  const request = (app: ReturnType<typeof Fastify>) =>
    app.inject({ method: 'GET', url: '/api/goals', headers: { host: 'localhost', cookie: 'reverie_owner=' + token } });
  it('refuses until the actual CompanyService is attached and refuses duplicate attachment', async () => {
    const assembly = createGoalServerAssembly(owner, store.file, config),
      service = company(assembly.authentication),
      app = Fastify();
    apps.push(app);
    await app.register(cookie);
    assembly.register(app);
    registerGoalServiceRoutes(app, service.goals);
    await app.ready();
    expect((await request(app)).statusCode).toBe(403);
    assembly.attach(service, sessions, retirement);
    expect((await request(app)).statusCode).toBe(200);
    expect(() => assembly.attach(service, sessions, retirement)).toThrow('attachment refused');
    expect(app.server.listening).toBe(false);
  });
  it('refuses a different canonical store filename before attachment', async () => {
    const assembly = createGoalServerAssembly(owner, store.file, config),
      different = new CompanyStore(join(root, 'wrong-company.json'));
    expect(() => assembly.attach(company(assembly.authentication, different), sessions, retirement)).toThrow(
      'attachment refused'
    );
    expect(await fs.readdir(root)).not.toContain('wrong-company.json');
  });
  it('has no production trust fallback even after a real owner and canonical services attach', async () => {
    const assembly = createGoalServerAssembly(owner, store.file),
      service = company(assembly.authentication),
      app = Fastify();
    apps.push(app);
    await app.register(cookie);
    assembly.register(app);
    assembly.attach(service, sessions, retirement);
    registerGoalServiceRoutes(app, service.goals);
    expect((await request(app)).statusCode).toBe(403);
  });

  it('authorizes Goal creation through the boxed worker hook with current grants and private custody', async () => {
    const manager = EmployeeSchema.parse({
      id: 'aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa',
      sessionId: 'bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb',
      name: 'Synthetic manager',
      icon: 'G',
      position: 'Coordinator',
      expertise: ['fixture'],
      createdAt: 1,
      permissions: { manageGoals: true },
    });
    const target = EmployeeSchema.parse({
      ...manager,
      id: 'cccccccc-cccc-4ccc-8ccc-cccccccccccc',
      sessionId: 'dddddddd-dddd-4ddd-8ddd-dddddddddddd',
      name: 'Synthetic teammate',
      permissions: { manageGoals: false },
    });
    await store.update((state) => {
      state.employees.push(manager, target);
    });
    const binding = {
      employeeId: manager.id,
      sessionId: manager.sessionId,
      sessionGeneration: manager.sessionGeneration,
      owner: undefined,
      containerId: 'e'.repeat(64),
      credentialId: 'eeeeeeee-eeee-4eee-8eee-eeeeeeeeeeee',
    };
    let current = true,
      custody = true,
      custodyChecks = 0;
    const recordedEpoch = { id: binding.containerId, pid: 22, started: 'first' };
    let liveEpoch: typeof recordedEpoch | undefined = recordedEpoch;
    const publicationChecks: string[] = [];
    const probeDeadlines: number[] = [];
    let recordingPublication = false;
    let expireOwnerAtCustody = false;
    const workers = new DockerWorkerIdentityAuthentication(
      'ffffffff-ffff-4fff-8fff-ffffffffffff',
      Buffer.alloc(32, 82),
      {
        binding: (id) => (id === manager.id && current ? binding : undefined),
        keyCurrent: () => true,
      }
    );
    const boxed = {
      kind: 'boxed-goal-provisioning' as const,
      custody: {
        observeActor: (file, id, deadline, expected) => {
          probeDeadlines.push(deadline);
          if (recordingPublication) publicationChecks.push('actor');
          config.custody.assertPrivateCustody(file);
          if (!custody || liveEpoch?.id !== id || (expected && expected !== liveEpoch))
            throw Error('synthetic actor epoch lost');
          return liveEpoch;
        },
        assertPrivateCustody: (file) => {
          if (recordingPublication) publicationChecks.push('custody');
          custodyChecks++;
          config.custody.assertPrivateCustody(file);
          if (!custody) throw Error('synthetic custody lost');
          if (expireOwnerAtCustody) clock += 366 * 24 * 60 * 60 * 1000;
        },
      },
    } satisfies GoalServerInput;
    expect(() => createGoalServerAssembly(owner, store.file, boxed)).toThrow(
      'requires the boxed employee identity hook'
    );
    const assembly = createGoalServerAssembly(owner, store.file, boxed, 'boxed');
    const app = Fastify();
    apps.push(app);
    await app.register(cookie);
    registerDockerWorkerIdentity(app, workers, '', { requireMachineProof: true });
    assembly.register(app);
    registerOwnerPolicy(app, {
      service: owner,
      goalRequest: assembly.authorizeRequest,
      ctx: { sessions: new Map() },
      isCapabilityRequest: () => false,
      relations: {
        known: () => false,
        related: () => false,
        upward: () => false,
        keeper: () => false,
        admin: () => false,
      },
    });
    const service = company(assembly.authentication);
    assembly.attach(
      service,
      {
        getSession: (id) =>
          id === manager.sessionId
            ? ({ id, isRunning: () => true } as ReturnType<SessionRegistryReader['getSession']>)
            : undefined,
      },
      retirement
    );
    registerGoalServiceRoutes(app, service.goals);

    const headers = {
      [DOCKER_WORKER_IDENTITY_HEADER]: workers.issue(binding, () => true),
      'x-reverie-parent-session': manager.sessionId,
    };
    const create = (attempt: string, requestHeaders: Record<string, string> = headers) =>
      app.inject({
        method: 'POST',
        url: '/api/goals',
        headers: requestHeaders,
        payload: {
          createId: attempt,
          employeeId: target.id,
          sessionId: target.sessionId,
          sessionGeneration: target.sessionGeneration,
          objective: 'Synthetic objective',
          nextAction: 'Check the fixture',
        },
      });

    const beforeUnauthenticated = custodyChecks;
    expect((await create('parent-only', { 'x-reverie-parent-session': manager.sessionId })).statusCode).toBe(403);
    expect((await create('legacy-proof', { ...headers, 'x-reverie-goal-assertion': 'synthetic' })).statusCode).toBe(
      403
    );
    expect((await create('mixed-owner', { ...headers, cookie: 'reverie_owner=' + token })).statusCode).toBe(403);
    expect(custodyChecks).toBe(beforeUnauthenticated);
    custody = false;
    expect((await create('missing-custody')).statusCode).toBe(403);
    custody = true;
    await store.update((state) => {
      state.employees[0]!.permissions.manageGoals = false;
    });
    expect((await create('missing-grant')).statusCode).toBe(403);
    await store.update((state) => {
      state.employees[0]!.permissions.manageGoals = true;
    });
    const open = fs.open.bind(fs);
    for (const changed of [undefined, { ...recordedEpoch, started: 'restarted' }]) {
      liveEpoch = recordedEpoch;
      const spy = vi.spyOn(fs, 'open').mockImplementation(async (...args: Parameters<typeof fs.open>) => {
        const handle = await open(...args);
        if (String(args[0]).startsWith(`${store.file}.`) && args[1] === 'wx') {
          const sync = handle.sync.bind(handle);
          handle.sync = async () => {
            await sync();
            liveEpoch = changed;
          };
        }
        return handle;
      });
      try {
        expect((await create('actor-changed-before-publish')).statusCode).toBe(403);
        expect(store.snapshot().goals).toHaveLength(0);
      } finally {
        spy.mockRestore();
      }
    }
    liveEpoch = recordedEpoch;
    const observePublication = vi.spyOn(fs, 'open').mockImplementation(async (...args: Parameters<typeof fs.open>) => {
      const handle = await open(...args);
      if (String(args[0]).startsWith(`${store.file}.`) && args[1] === 'wx') {
        const sync = handle.sync.bind(handle);
        handle.sync = async () => {
          await sync();
          recordingPublication = true;
        };
      }
      return handle;
    });
    try {
      probeDeadlines.length = 0;
      expect((await create('issued')).statusCode).toBe(200);
      expect(publicationChecks.at(-1)).toBe('actor');
      expect(probeDeadlines).toHaveLength(4);
      expect(new Set(probeDeadlines).size).toBe(1);
    } finally {
      observePublication.mockRestore();
      recordingPublication = false;
    }
    expect((await create('issued')).statusCode).toBe(200);
    expect(store.snapshot().goals).toMatchObject([{ employeeId: target.id, sessionId: target.sessionId }]);
    expect((await app.inject({ method: 'GET', url: '/api/goals', headers })).statusCode).toBe(200);
    expect((await app.inject({ method: 'POST', url: '/api/goal-grants', headers, payload: {} })).statusCode).toBe(403);
    current = false;
    expect((await create('stale-laptop')).statusCode).toBe(403);
    expect(store.snapshot().goals).toHaveLength(1);
    const expireAtPublish = vi.spyOn(fs, 'open').mockImplementation(async (...args: Parameters<typeof fs.open>) => {
      const handle = await open(...args);
      if (String(args[0]).startsWith(`${store.file}.`) && args[1] === 'wx') {
        const sync = handle.sync.bind(handle);
        handle.sync = async () => {
          await sync();
          expireOwnerAtCustody = true;
        };
      }
      return handle;
    });
    try {
      expect((await create('owner-expires-during-custody', { cookie: 'reverie_owner=' + token, host: 'localhost', origin: 'http://localhost' })).statusCode).toBe(403);
      expect(expireOwnerAtCustody).toBe(true);
      expect(owner.session(token)).toBeUndefined();
      expect(store.snapshot().goals).toHaveLength(1);
    } finally {
      expireAtPublish.mockRestore();
    }
    workers.close();
  });
  it('rejects mixed canonical provisioning and low-level injection rather than choosing a bypass', () => {
    expect(() =>
      createGoalServerAssembly(owner, store.file, {
        ...config,
        employee: INACCESSIBLE_GOAL_AUTH,
      } as unknown as GoalServerInput)
    ).toThrow('Ambiguous');
  });
  it.each([undefined, '', 'employee', 'OWNER-ONLY', true])(
    'refuses an absent or unsupported trusted mode: %s',
    (mode) => {
      expect(() =>
        createGoalServerAssembly(owner, store.file, { ...config, mode } as unknown as GoalServerProvisioning)
      ).toThrow('Unsupported Goal integration mode');
    }
  );
  it('owner-only employee authenticate/current always refuse without even reading issuer or nonce ports', async () => {
    const issuer = vi.fn(() => {
      throw Error('employee issuer must remain untouched');
    });
    const nonce = vi.fn(() => {
      throw Error('employee nonce must remain untouched');
    });
    const provisioning = {
      ...config,
      mode: 'owner-only' as const,
      get issuer() {
        return issuer();
      },
      get nonce() {
        return nonce();
      },
    };
    const assembly = createGoalServerAssembly(owner, store.file, provisioning);
    const request = { method: 'GET', headers: {}, routeOptions: { url: '/api/goals' }, cookies: {} };
    await expect(assembly.authentication.authenticate(request)).rejects.toThrow();
    expect(() =>
      assembly.authentication.assertCurrent(
        { kind: 'employee', employeeId: 'worker', sessionId: 'synthetic', sessionGeneration: 1 },
        request
      )
    ).toThrow();
    expect(issuer).not.toHaveBeenCalled();
    expect(nonce).not.toHaveBeenCalled();
  });
  it('owner-only real owner-cookie expiry denies the existing session without an employee fallback', async () => {
    const assembly = createGoalServerAssembly(owner, store.file, { ...config, mode: 'owner-only' }),
      service = company(assembly.authentication),
      app = Fastify();
    apps.push(app);
    await app.register(cookie);
    assembly.register(app);
    assembly.attach(service, sessions, retirement);
    registerGoalServiceRoutes(app, service.goals);
    expect((await request(app)).statusCode).toBe(200);
    clock += 366 * 24 * 60 * 60 * 1000;
    expect(owner.session(token)).toBeUndefined();
    expect((await request(app)).statusCode).toBe(403);
  });
});
