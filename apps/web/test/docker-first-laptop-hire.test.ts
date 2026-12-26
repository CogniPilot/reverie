/** Hiring into the laptop runtime, end to end: the hire route saves the employee's session without launching it and
 * records the first-laptop request; the supervisor gives the standing limits, makes the first laptop's source and
 * starts the ordinary laptop set-up, which launches the agent in the laptop. Fakes stand at the Engine and provider
 * boundaries only. */
import { createHash } from 'node:crypto';
import { access, mkdtemp, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import Fastify, { type FastifyInstance } from 'fastify';
import fastifyCookie from '@fastify/cookie';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { z } from 'zod';
import { CompanyService } from '../src/company-service.js';
import { CompanyStore } from '../src/company-store.js';
import { withDeferredQuickStart } from '../src/owner-auth/session-create-admission.js';
import { CASES_DIR } from '../src/web/route-helpers.js';
import {
  DockerEmployeeContinuation,
  dockerContinuationDigest,
  type DockerContainerObservation,
  type DockerContinuationEngine,
  type DockerContinuationSubject,
} from '../src/docker-employee-continuation.js';
import type { DockerEmployeePool, DockerEmployeeContinuationRecord } from '../src/docker-employee-continuation-data.js';
import { DockerEmployeeInspect, boxedOriginal } from '../src/docker-employee-engine-data.js';
import { DockerSupervisorLaptops } from '../src/docker-employee-supervisor-laptops.js';
import {
  EMPTY_SUPERVISOR_HISTORY,
  assessEmployee,
  type SupervisorObservation,
} from '../src/employee-supervisor-policy.js';
import type { SupervisedEmployee } from '../src/employee-supervisor.js';
import { registerCompanyHireRoutes } from '../src/web/routes/company-hire-routes.js';
import { registerSessionRoutes } from '../src/web/routes/session-routes.js';
import { installRouteErrorHandler } from '../src/web/route-error-handler.js';
import { Session } from '../src/session.js';
import { createMockRouteContext } from './mocks/index.js';
import { trustedFixtureOwner } from './helpers/trusted-owner-fixture.js';
import {
  deployment,
  firstLaptopFixture,
  hireId,
  hireSid,
  workerImage,
  manifest,
} from './helpers/docker-first-laptop-fixture.js';

const cleanups: Array<() => Promise<unknown>> = [];
afterEach(async () => {
  for (const cleanup of cleanups.splice(0).reverse()) await cleanup();
  vi.restoreAllMocks();
});

describe('the hire in the laptop runtime', () => {
  async function hireApp(laptop: { request: ReturnType<typeof vi.fn>; hired: ReturnType<typeof vi.fn> }) {
    const directory = await mkdtemp(join(tmpdir(), 'reverie-hire-laptop-'));
    cleanups.push(() => rm(directory, { recursive: true, force: true }));
    const sessions = new Map<string, { id: string; name: string }>();
    const order: string[] = [];
    const store = new CompanyStore(join(directory, 'company.json'));
    await store.init();
    const company = new CompanyService(store, {
      getSession: (id) => sessions.get(id) as never,
      chatrooms: { rooms: () => [], room: () => undefined, addMember: vi.fn() },
      research: { start: vi.fn(), stop: vi.fn(), inspect: vi.fn() },
    } as never);
    const start = vi.fn(async () => {
      order.push('start');
      sessions.set(hireSid, { id: hireSid, name: 'Grace' });
      return hireSid;
    });
    const stop = vi.fn(async () => {
      order.push('stop');
      sessions.delete(hireSid);
    });
    const forget = vi.fn(async () => {
      order.push('forget');
    });
    laptop.request.mockImplementation(async () => {
      order.push('request');
    });
    laptop.hired.mockImplementation(async () => {
      order.push('hired ' + store.snapshot().employees.length);
    });
    const app = Fastify();
    registerCompanyHireRoutes(app, {
      company,
      verifiedOwner: () => true,
      profiles: async () => [
        {
          id: 'claude-plan',
          label: 'Claude plan',
          provider: 'anthropic',
          configDir: directory,
          openCodeDataDir: directory,
        },
      ],
      endpoints: async () => [],
      captureRuntime: () => ({ mode: 'claude', workingDir: '/projects/cases/expert-grace', configs: {} }) as never,
      start,
      stop,
      forget,
      laptop: laptop as never,
    });
    installRouteErrorHandler(app);
    await app.ready();
    cleanups.push(() => app.close());
    const hire = () =>
      app.inject({
        method: 'POST',
        url: '/api/company/hire',
        payload: {
          name: 'Grace',
          icon: 'G',
          position: 'Engineer',
          expertise: ['compilers'],
          source: { kind: 'subscription', profileId: 'claude-plan' },
          mode: 'claude',
        },
      });
    return { hire, order, store, start, stop, forget };
  }

  it('records the first-laptop request before the employee is published, then lets the office session go', async () => {
    const laptop = { request: vi.fn(), hired: vi.fn() };
    const h = await hireApp(laptop);
    const response = await h.hire();
    expect(response.statusCode, response.body).toBe(200);
    expect(response.json().data).toMatchObject({ sessionId: hireSid, laptop: 'requested' });
    expect(h.order).toEqual(['start', 'request', 'hired 1']);
    expect(laptop.request).toHaveBeenCalledWith(hireSid, undefined);
    expect(h.store.snapshot().employees).toHaveLength(1);
  });

  it('a request that cannot be recorded leaves no employee and no running session behind', async () => {
    const laptop = { request: vi.fn(), hired: vi.fn() };
    const h = await hireApp(laptop);
    laptop.request.mockImplementation(async () => {
      throw Error('synthetic journal failure');
    });
    const response = await h.hire();
    expect(response.statusCode).toBe(500);
    expect(h.store.snapshot().employees).toEqual([]);
    expect(h.stop).toHaveBeenCalledWith(hireSid);
    expect(h.forget).toHaveBeenCalled();
    expect(laptop.hired).not.toHaveBeenCalled();
  });

  it('never undoes a published employee because the office could not let its session go', async () => {
    const laptop = { request: vi.fn(), hired: vi.fn() };
    const h = await hireApp(laptop);
    laptop.hired.mockImplementation(async () => {
      throw Error('synthetic discard failure');
    });
    const response = await h.hire();
    expect(response.statusCode).toBe(200);
    expect(h.store.snapshot().employees).toHaveLength(1);
    expect(h.stop).not.toHaveBeenCalled();
  });
});

describe('a quick start the office saves without launching', () => {
  async function routes() {
    const start = vi.spyOn(Session.prototype, 'startInteractive').mockResolvedValue(undefined);
    const app = Fastify({ logger: false });
    await app.register(fastifyCookie);
    const ctx = createMockRouteContext();
    registerSessionRoutes(app, ctx, { verifiedOwner: trustedFixtureOwner });
    installRouteErrorHandler(app);
    await app.ready();
    cleanups.push(() => app.close());
    const body = (patch: Record<string, unknown> = {}) => ({
      caseName: 'deferred-' + Math.random().toString(16).slice(2, 8),
      mode: 'claude',
      pinned: true,
      newCaseOnly: true,
      ...patch,
    });
    const quick = (payload: ReturnType<typeof body>) => app.inject({ method: 'POST', url: '/api/quick-start', payload });
    return { quick, start, body, ctx };
  }

  it('saves the session once with its exact internal request and starts no agent', async () => {
    const r = await routes();
    const payload = r.body();
    await withDeferredQuickStart({ owner: undefined, payload, authorized: () => true }, async () => {
      const response = await r.quick(payload);
      expect(response.statusCode, response.body).toBe(200);
      expect((await r.quick(payload)).statusCode).toBe(403);
    });
    expect(r.start).not.toHaveBeenCalled();
    expect(r.ctx.persistSessionState).toHaveBeenCalledTimes(1);
  });

  it('refuses a wire deferral and a deferred scope for an unpinned session', async () => {
    const r = await routes();
    expect((await r.quick(r.body({ launchDeferral: '12345678-1234-4234-8234-123456789012' }))).statusCode).toBe(403);
    const payload = r.body({ pinned: false });
    const response = await withDeferredQuickStart({ owner: undefined, payload, authorized: () => true }, () => r.quick(payload));
    expect(response.statusCode).toBe(403);
    expect(r.ctx.addSession).not.toHaveBeenCalled();
    expect(r.start).not.toHaveBeenCalled();
  });

  it('does not fall back to a live launch when the internal request differs from its scope', async () => {
    const r = await routes();
    const payload = r.body();
    const response = await withDeferredQuickStart({ owner: undefined, payload, authorized: () => true },
      () => r.quick({ ...payload, caseName: 'substituted-case' }));
    expect(response.statusCode).toBe(403);
    expect(r.ctx.addSession).not.toHaveBeenCalled();
    expect(r.start).not.toHaveBeenCalled();
  });

  it('does not make a case after the internal request loses authorization during template lookup', async () => {
    const r = await routes();
    const payload = r.body();
    let authorized = true;
    r.ctx.getDefaultClaudeMdPath.mockImplementationOnce(async () => {
      authorized = false;
      return undefined;
    });
    const response = await withDeferredQuickStart({ owner: undefined, payload, authorized: () => authorized }, () => r.quick(payload));
    expect(response.statusCode).toBe(403);
    await expect(access(join(CASES_DIR, payload.caseName))).rejects.toMatchObject({ code: 'ENOENT' });
    expect(r.ctx.addSession).not.toHaveBeenCalled();
    expect(r.start).not.toHaveBeenCalled();
  });
});

describe('the supervisor reads a new hire who has no laptop yet', () => {
  const observed = (laptop: Partial<SupervisorObservation['laptop']>): SupervisorObservation =>
    ({
      employeeId: hireId,
      name: 'Grace',
      desiredRunning: true,
      onVacation: false,
      bindingMigration: false,
      boxed: true,
      session: { available: false, runtimeHealth: 'unknown', viewerHealth: 'disconnected', providerHealth: 'unknown' },
      laptop: {
        record: null,
        bound: false,
        policyApproved: true,
        templateOnRecord: false,
        source: 'unknown',
        firstLaptop: true,
        standing: { enabled: true, limits: true, layout: true },
        ...laptop,
      },
    }) as SupervisorObservation;
  const ON = { enabled: true, autoRepair: true, relaunchAvailable: false };
  const since = (fingerprint: string) => ({ ...EMPTY_SUPERVISOR_HISTORY, fingerprint, since: 0 });

  it('starts the laptop, which makes the first source, with nothing asked of the owner', () => {
    const result = assessEmployee(observed({}), since('first-laptop'), ON, 60_000);
    expect(result).toMatchObject({
      condition: 'laptop-not-started',
      code: 'first-laptop',
      next: { action: 'start-continuation' },
    });
    expect(result.needsHuman).toBeUndefined();
  });

  it('gives the standing limits first, as for every employee without approved limits', () => {
    const result = assessEmployee(observed({ policyApproved: false }), since('no-policy'), ON, 60_000);
    expect(result.next.action).toBe('apply-standing-limits');
  });

  it('says plainly when the office has nothing approved to build a first laptop with', () => {
    const result = assessEmployee(
      observed({ standing: { enabled: true, limits: true, layout: false } }),
      since('first-laptop'),
      ON,
      60_000
    );
    expect(result.next.action).toBeNull();
    expect(result.needsHuman).toMatch(/no other laptop of this office has one/);
    expect(result.needsHuman).toMatch(/Create the first laptop of this office once with the host set-up/);
  });

  it('an employee who was not hired into the laptop runtime is still told what is missing', () => {
    const result = assessEmployee(observed({ firstLaptop: undefined }), since('no-laptop'), ON, 60_000);
    expect(result).toMatchObject({ code: 'no-laptop', next: { action: null } });
    expect(result.needsHuman).toMatch(/was not hired into the laptop runtime/);
  });
});

/** The laptop set-up's Engine side, as the continuation test fakes it, reading the source from the inventory. */
function continuationEngine(f: Awaited<ReturnType<typeof firstLaptopFixture>>) {
  let pool: DockerEmployeePool | null = null,
    destination: DockerContainerObservation | null = null;
  const inspect = (id: string) =>
    z
      .array(DockerEmployeeInspect)
      .length(1)
      .parse([f.engine.containers.get(id)])[0]!;
  const engine: DockerContinuationEngine = {
    image: vi.fn(async (original) => ({
      imageId: workerImage,
      sourceImageId: original.imageId,
      clientManifestDigest: manifest,
    })),
    observeSource: vi.fn(async (subject: DockerContinuationSubject) => {
      const ids = f.engine.sources(subject.employeeId).map((row) => String(row.Id));
      if (ids.length !== 1) throw Error('synthetic: no unique source');
      return { original: boxedOriginal(inspect(ids[0]!), subject, deployment), state: 'stopped' as const };
    }),
    validateCapabilities: vi.fn(async () => {}),
    preparePool: vi.fn(async (row: DockerEmployeeContinuationRecord) => {
      pool = {
        containerId: '9'.repeat(64),
        cgroupParent: 'synthetic.slice',
        policyDigest: dockerContinuationDigest(row.policy.pool),
        physicalDigest: '2'.repeat(64),
      };
    }),
    observePool: vi.fn(async () => pool),
    createDestination: vi.fn(async (row: DockerEmployeeContinuationRecord) => {
      destination = {
        original: { ...row.original, containerId: 'd'.repeat(64), imageId: workerImage },
        state: 'stopped',
        resources: null,
        provider: { kind: 'absent' },
        credentialDigest: null,
      };
    }),
    observeDestination: vi.fn(async () => destination),
    start: vi.fn(async () => {
      destination = { ...destination!, state: 'running' };
    }),
    configureResources: vi.fn(async (row: DockerEmployeeContinuationRecord) => {
      destination = { ...destination!, resources: structuredClone(row.policy) };
    }),
    provisionIdentity: vi.fn(async (_row: DockerEmployeeContinuationRecord, token: string) => {
      destination = { ...destination!, credentialDigest: createHash('sha256').update(token).digest('hex') };
    }),
  };
  const provider = {
    launch: vi.fn(async (row: DockerEmployeeContinuationRecord) => {
      destination = {
        ...destination!,
        provider: { kind: 'running', operationId: row.request.operationId, sessionId: row.request.sessionId },
      };
    }),
  };
  return { engine, provider, pool: () => pool };
}

async function office() {
  const f = await firstLaptopFixture();
  cleanups.push(f.cleanup);
  const set = continuationEngine(f);
  const make = () => {
    const firstLaptop = f.make();
    const service = new DockerEmployeeContinuation(f.store, set.engine, set.provider, {
      issue: () => 'synthetic-fixed-credential',
    });
    const laptops = new DockerSupervisorLaptops({
      company: f.company,
      store: f.store,
      engine: { observeDestination: set.engine.observeDestination },
      service,
      pool: { status: vi.fn(), repair: vi.fn() } as never,
      absent: { previewRebuild: vi.fn(), rebuild: vi.fn(), flightActive: () => false } as never,
      firstLaptop,
      sessions: { get: () => undefined },
      current: () => true,
    });
    return { firstLaptop, service, laptops };
  };
  const employee = (): SupervisedEmployee => {
    const row = f.companyStore.snapshot().employees.find((e) => e.id === hireId)!;
    return {
      id: row.id,
      name: row.name,
      owner: row.owner,
      sessionId: row.sessionId,
      sessionGeneration: row.sessionGeneration,
      desiredRunning: row.desiredRunning,
      onVacation: row.onVacation,
      bindingMigration: false,
    };
  };
  return { f, set, make, employee, guard: () => {} };
}

describe('a new hire ends with a laptop that runs their agent', () => {
  it('limits, first source, set-up and launch through the products own steps, with no owner step', async () => {
    const o = await office();
    await o.f.laptop.request(hireSid, undefined);
    const { laptops } = o.make();
    expect(laptops.glance(hireId)).toMatchObject({ record: null, policyApproved: false, firstLaptop: true });
    // The standing default limits, derived from the other employee's approved ones.
    expect(await laptops.applyStandingLimits(o.employee(), o.guard)).toMatchObject({ outcome: 'done' });
    expect(o.f.companyStore.snapshot().employees.find((e) => e.id === hireId)?.dockerResourcePolicy).toBeDefined();
    // The start step makes the source and sets the laptop up from it, to the launched agent.
    expect(await laptops.start(o.employee(), o.guard)).toEqual({ outcome: 'done', detail: 'ready' });
    expect(o.set.provider.launch).toHaveBeenCalledTimes(1);
    const row = o.f.store.record(hireId)!;
    expect(row).toMatchObject({
      phase: 'ready',
      employeeId: hireId,
      request: { sessionId: hireSid, enterOffice: false },
    });
    expect(row.original.home.source).toBe(`/synthetic-state/employees/${hireId}/home`);
    expect(row.original.containerId).toBe(
      o.f.journal.entry(hireSid)!.source.phase === 'created'
        ? (o.f.journal.entry(hireSid)!.source as { containerId: string }).containerId
        : ''
    );
    expect(o.f.companyStore.snapshot().employees.find((e) => e.id === hireId)?.dockerBinding).toMatchObject({
      sessionId: hireSid,
      containerId: 'd'.repeat(64),
    });
    // From now on the employee is an ordinary employee with a laptop record: never a first laptop again.
    expect(laptops.glance(hireId).firstLaptop).toBeUndefined();
    expect(o.f.engine.sources(hireId)).toHaveLength(1);
  });

  it('an office restart after the source was made continues from it and makes no second one', async () => {
    const o = await office();
    await o.f.laptop.request(hireSid, undefined);
    await o.make().laptops.applyStandingLimits(o.employee(), o.guard);
    const made = await o.make().firstLaptop.ensure(hireId, o.f.authority);
    // The office restarts here: everything is made again from disk.
    const { laptops } = o.make();
    expect(laptops.glance(hireId).firstLaptop).toBe(true);
    expect(await laptops.start(o.employee(), o.guard)).toEqual({ outcome: 'done', detail: 'ready' });
    expect(o.f.engine.sources(hireId).map((row) => row.Id)).toEqual([made.sourceContainerId]);
    expect(o.f.store.record(hireId)!.original.containerId).toBe(made.sourceContainerId);
  });

  it('a set-up that stops part-way is finished by the supervisor resending it, never by a second laptop', async () => {
    const o = await office();
    await o.f.laptop.request(hireSid, undefined);
    await o.make().laptops.applyStandingLimits(o.employee(), o.guard);
    // The shared pool is not seen at once after it was asked for: the set-up holds at that step.
    vi.mocked(o.set.engine.observePool).mockImplementationOnce(async () => null);
    const first = await o.make().laptops.start(o.employee(), o.guard);
    expect(first.outcome).not.toBe('done');
    expect(o.f.store.record(hireId)).toBeDefined();
    // The next pass, in a new office process: the record exists, so the employee is no longer a first laptop.
    const { laptops } = o.make();
    expect(laptops.glance(hireId).firstLaptop).toBeUndefined();
    expect(await laptops.start(o.employee(), o.guard)).toMatchObject({ outcome: 'refused' });
    const resent = await laptops.resend(o.employee(), o.guard);
    expect(resent).toEqual({ outcome: 'done', detail: 'ready' });
    expect(o.set.provider.launch).toHaveBeenCalledTimes(1);
    expect(o.f.engine.sources(hireId)).toHaveLength(1);
  });
});
