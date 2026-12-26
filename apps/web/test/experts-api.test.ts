import { trustedFixtureOwner } from './helpers/trusted-owner-fixture.js';
/**
 * Experts hiring API over the Rust-owned `experts.json`: the store adapter (fresh reads, replacement
 * of exactly the state read, the unconfirmed-write fence), delegate-gated hiring with caps,
 * notice-or-rollback, audit lines, retirement that keeps the employee and its data, delegate launch
 * limits, hire requests and the per-hire budget stop (fake time, fake plans). The Office answers the
 * template, settings and hiring-permission routes; its own tests cover them. All data here is synthetic.
 */
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { mkdtemp, readFile, rm, stat, writeFile, mkdir } from 'node:fs/promises';
import { join } from 'node:path';
import { tmpdir } from 'node:os';
import Fastify, { type FastifyInstance } from 'fastify';
import { CompanyStore } from '../src/company-store.js';
import { CompanyService } from '../src/company-service.js';
import { ChatroomStore } from '../src/chatroom-store.js';
import { DAY_MS, ExpertStore, expertHireUsage, sessionCreateBody, type SessionLaunch, type ExpertSettings, type ExpertState, type ExpertTemplate } from '../src/experts.js';
import { nativeOffice } from '../src/owner-auth/native-module.js';
import {
  registerExpertRoutes,
  type ExpertAuditEntry,
  type ExpertRoutes,
  type PlanReading,
} from '../src/web/routes/expert-routes.js';
import { installRouteErrorHandler } from '../src/web/route-error-handler.js';
import { classify } from '../src/owner-auth/policy.js';

const HEADER = 'x-reverie-parent-session';
const DELEGATE = '00000027-002e-4000-8000-00000000003d';
const OTHER_AGENT = '00000027-002e-4000-8000-00000000003e';

const alpha = {
  id: 'alpha',
  name: 'Alpha',
  icon: 'A',
  role: 'Compiler reviewer',
  persona: 'A careful reviewer of compiler changes. Contact: reviewer@example.com',
  expertise: ['parsing', 'code generation'],
  kind: 'expert',
  defaults: { mode: 'claude' },
  rooms: [] as string[],
};
const beta = {
  name: 'Beta',
  icon: 'B',
  role: 'Test writer',
  persona: 'Writes small, focused tests.',
  expertise: ['testing'],
  kind: 'implementer',
  defaults: { mode: 'claude', effort: 'medium' },
};

interface FakeSession {
  id: string;
  name: string;
  owner?: string;
  mode: string;
}

describe('experts api', () => {
  let dir: string;
  let seedDir: string;
  let file: string;
  let app: FastifyInstance;
  let rooms: ChatroomStore;
  let company: CompanyService;
  let sessions: Map<string, FakeSession>;
  let audits: ExpertAuditEntry[];
  let launches: SessionLaunch[];
  let stopped: string[];
  let noticeFails: boolean;
  let activationFails: boolean;
  let creationFails: boolean;
  let creationFailsAfter: boolean;
  let activationFailsAfter: boolean;
  let bindingFails: boolean;
  let auditFails: boolean;
  let inviteFailsAsync: boolean;
  let activated: string[];
  let clock: number;
  let noticeRoom: string;
  let sideRoom: string;
  let counter: number;
  let plans: PlanReading[] | Error;
  let plansGate: Promise<void> | undefined;
  let planReadEntered: (() => void) | undefined;
  let routes: ExpertRoutes;
  let expertStore: ExpertStore;
  let stopFails: Set<string>;
  let sendFails: boolean;
  const MIN = 60 * 1000;

  const build = async (opts: { seed?: boolean; fallbackRoom?: string | null; noSend?: boolean } = {}) => {
    const store = new ExpertStore(file, opts.seed === false ? undefined : seedDir, () => clock);
    expertStore = store;
    app = Fastify();
    installRouteErrorHandler(app);
    routes = registerExpertRoutes(app, {
      ...{
        store,
        callerSession: (req) => {
          const raw = req.headers[HEADER];
          return typeof raw === 'string' && sessions.has(raw.trim()) ? raw.trim() : undefined;
        },
        createSession: async (_req, launch) => {
          sessionCreateBody(launch); // the real body builder must accept every launch the routes produce
          launches.push(launch);
          if (creationFails) throw new Error('Synthetic creation rejection without a no-effect receipt');
          const id = `hired-${++counter}`;
          sessions.set(id, { id, name: launch.name, mode: launch.mode });
          if (creationFailsAfter) throw new Error('Synthetic post-creation rejection before SID return');
          return id;
        },
        startSession: async (id, admitted) => {
          expect(admitted()).toBe(true);
          expect(company.view().employees.some((employee) => employee.sessionId === id)).toBe(true);
          expect(rooms.get(sideRoom)!.members.some((member) => member.sessionId === id)).toBe(true);
          if (activationFails) throw new Error('Synthetic startup failure');
          activated.push(id);
          if (activationFailsAfter) throw new Error('Synthetic failure after launch');
        },
        stopSession: async (id) => {
          if (stopFails.has(id)) throw new Error('tmux did not answer');
          stopped.push(id);
          sessions.delete(id);
        },
        sessionExists: (id) => sessions.has(id),
        employeeSession: (id, owner) => company.view(owner).employees.find((employee) => employee.id === id)?.sessionId,
        employeeForSession: (id, owner) => company.view(owner).employees.find((employee) => employee.sessionId === id),
        employeeNames: (owner) => company.view(owner).employees.map((employee) => employee.name),
        validateHireReportingLine: (owner, reportsTo) => company.validateHireReportingLine(owner, reportsTo),
        hireEmployee: (input, admitted) => company.hire({ ...input, researchEnabled: false }, admitted),
        inviteEmployee: async (employeeId, roomId, owner) => {
          if (inviteFailsAsync) { await Promise.resolve(); throw new Error('Synthetic asynchronous invite failure'); }
          company.invite(employeeId, roomId, owner);
        },
        postNotice: (roomId, text) => {
          if (noticeFails) throw new Error('room unavailable');
          rooms.post(roomId, { kind: 'system', name: 'experts' }, text, 'all', clock);
        },
        audit: async (entry) => {
          if (auditFails) throw new Error('Synthetic audit failure');
          audits.push(entry);
        },
        noticeRoomFallback: opts.fallbackRoom === null ? undefined : (opts.fallbackRoom ?? noticeRoom),
        roomExists: (roomId) => !!rooms.get(roomId),
        readPlans: async () => {
          planReadEntered?.();
          if (plansGate) await plansGate;
          if (plans instanceof Error) throw plans;
          return structuredClone(plans);
        },
        sendToSession: opts.noSend
          ? undefined
          : (roomId, sessionId, text) => {
              if (sendFails) throw new Error('pane closed');
              rooms.post(roomId, { kind: 'system', name: 'experts' }, text, [sessionId], clock);
            },
        budgetCheckEveryMs: 0,
        now: () => clock,
      },
      verifiedOwner: trustedFixtureOwner,
    });
    await app.ready();
  };

  const req = (method: 'GET' | 'POST', url: string, payload?: unknown, agent?: string) =>
    app.inject({ method, url, payload: payload as never, headers: agent === undefined ? {} : { [HEADER]: agent } });
  const state = async () => JSON.parse(await readFile(file, 'utf8'));
  /** The owner's settings, as the Office's settings route stores them: the given fields, the rest at their defaults. */
  const setSettings = (settings: Record<string, unknown>) =>
    expertStore.update((state) => { state.settings = settings as unknown as ExpertSettings; });
  /** A template, as the Office's template route stores it. */
  const putTemplate = (id: string, body: Record<string, unknown>) =>
    expertStore.update((state) => {
      const { id: _id, ...fields } = body;
      const at = state.templates.findIndex((template) => template.id === id);
      const createdAt = at < 0 ? clock : state.templates[at].createdAt;
      const template = { ...fields, id, createdAt, updatedAt: clock } as unknown as ExpertTemplate;
      if (at < 0) state.templates.push(template);
      else state.templates[at] = template;
    });
  const activeHires = () => expertHireUsage(expertStore.snapshot(), clock).active;
  /** The store's next replacement runs, reaches the disk, and is then reported as unconfirmed. */
  const unconfirmedAfter = (phase: string) => {
    const native = nativeOffice();
    const replace = native.officeExpertsReplace.bind(native);
    return vi.spyOn(native, 'officeExpertsReplace').mockImplementation((root, seed, now, expected, next) => {
      const outcome = replace(root, seed, now, expected, next);
      if (!JSON.parse(next).hires.some((hire: { startup: { phase: string } }) => hire.startup.phase === phase)) return outcome;
      return { replaced: false, problem: { status: 503, message: 'Synthetic unconfirmed write', uncertain: true } };
    });
  };
  const hire = (id: string, agent?: string, extra: Record<string, unknown> = {}) =>
    req(
      'POST',
      `/api/experts/${id}/hire`,
      { workingDir: dir, reason: 'Need a reviewer for the parser work', ...extra },
      agent
    );

  beforeEach(async () => {
    dir = await mkdtemp(join(tmpdir(), 'experts-api-'));
    seedDir = join(dir, 'seed');
    await mkdir(seedDir);
    await writeFile(join(seedDir, 'alpha.json'), JSON.stringify(alpha));
    await writeFile(join(seedDir, 'beta.json'), JSON.stringify(beta));
    await writeFile(join(seedDir, 'broken.json'), '{ not json');
    await mkdir(join(dir, 'data'), { mode: 0o700 });
    file = join(dir, 'data', 'experts.json');
    sessions = new Map([
      [DELEGATE, { id: DELEGATE, name: 'Delegate', mode: 'claude' }],
      [OTHER_AGENT, { id: OTHER_AGENT, name: 'Other', mode: 'claude' }],
    ]);
    audits = [];
    launches = [];
    stopped = [];
    noticeFails = false;
    activationFails = false;
    creationFails = false;
    creationFailsAfter = false;
    activationFailsAfter = false;
    bindingFails = false;
    auditFails = false;
    inviteFailsAsync = false;
    activated = [];
    stopFails = new Set();
    sendFails = false;
    counter = 0;
    clock = Date.parse('2026-10-15T12:00:00Z');
    plans = [{ id: 'plan-a', weeklyPercent: 40, updatedAt: clock }];
    plansGate = undefined;
    planReadEntered = undefined;
    rooms = new ChatroomStore();
    noticeRoom = rooms.create('notices', undefined, clock).id;
    sideRoom = rooms.create('reviews', undefined, clock).id;
    const companyStore = new CompanyStore(join(dir, 'company.json'));
    await companyStore.init();
    company = new CompanyService(companyStore, {
      getSession: (id) => sessions.get(id),
      bindIdentity: () => { if (bindingFails) throw new Error('Synthetic post-commit identity binding failure'); },
      chatrooms: {
        rooms: () => rooms.list(),
        room: (id) => rooms.get(id),
        addMember: (id, sessionId, options) => rooms.addMember(id, sessionId, options).member,
        setStatus: () => {
          throw new Error('unused');
        },
      },
      research: {
        start: async () => {
          throw new Error('unused');
        },
        inspect: async () => undefined,
        stop: async () => undefined,
      },
      now: () => clock,
    });
    await build();
  });

  afterEach(async () => {
    vi.restoreAllMocks();
    await app.close();
    await rm(dir, { recursive: true, force: true });
  });

  it('seeds from the seed directory on first read, skipping invalid files, and writes 0600', async () => {
    const ids = expertStore.snapshot().templates.map((template) => template.id);
    expect(ids).toEqual(['alpha', 'beta']);
    expect((await stat(file)).mode & 0o777).toBe(0o600);
    expect(expertStore.snapshot().templates[1]).toMatchObject({ name: 'Beta', kind: 'implementer', expertise: ['testing'], rooms: [] });
    expect((await state()).templates.map((template: { id: string }) => template.id)).toEqual(ids);
  });

  it('starts empty without a seed directory, with the default settings', async () => {
    await app.close();
    await build({ seed: false });
    const empty = expertStore.snapshot();
    expect(empty.templates).toEqual([]);
    expect(empty.settings).toMatchObject({ hireDelegates: [], hireEmployeeDelegates: [], maxHiresPerDay: 2, maxActive: 5 });
  });

  it('reads the file again for every decision, so a change the Office made is never undone', async () => {
    // The Office writes the same file under the same lock; here another store stands in for it.
    const office = new ExpertStore(file, seedDir, () => clock);
    await office.update((state) => { state.settings.maxActive = 9; });
    expect(expertStore.snapshot().settings.maxActive).toBe(9);
    await expertStore.update((state) => { state.settings.maxHiresPerDay = 7; });
    expect((await state()).settings).toMatchObject({ maxActive: 9, maxHiresPerDay: 7 });
    // A change made between this store's read and its write is kept: the write is repeated on the new state.
    const native = nativeOffice();
    const replace = native.officeExpertsReplace.bind(native);
    let raced = false;
    const spy = vi.spyOn(native, 'officeExpertsReplace').mockImplementation((root, seed, now, expected, next) => {
      if (!raced) {
        raced = true;
        const theirs = JSON.parse(expected);
        theirs.settings.hireDelegates = [OTHER_AGENT];
        expect(replace(root, seed, now, expected, JSON.stringify(theirs)).replaced).toBe(true);
      }
      return replace(root, seed, now, expected, next);
    });
    let runs = 0;
    await expertStore.update((state) => { runs += 1; state.settings.maxActive += 1; });
    spy.mockRestore();
    expect(runs).toBe(2);
    expect((await state()).settings).toMatchObject({ maxActive: 10, maxHiresPerDay: 7, hireDelegates: [OTHER_AGENT] });
  });

  it('reports a damaged file and never overwrites it', async () => {
    await expertStore.load();
    await writeFile(file, '{ not json');
    await expect(expertStore.load()).rejects.toMatchObject({ status: 503 });
    expect(() => expertStore.snapshot()).toThrow('experts.json is damaged');
    await expect(expertStore.update((state) => { state.settings.maxActive = 1; })).rejects.toMatchObject({ status: 503 });
    expect((await hire('alpha')).statusCode).toBe(503);
    expect(await readFile(file, 'utf8')).toBe('{ not json');
    expect(expertStore.storageUncertain).toBe(false);
  });

  it('an employee hiring grant follows the employee to its current session', async () => {
    await putTemplate('alpha', { ...alpha, rooms: [sideRoom] });
    const employee = await company.hire({ name: 'Mover', icon: 'M', position: 'Builder', expertise: ['building'], sessionId: DELEGATE, researchEnabled: false });
    await setSettings({ hireDelegates: ['unrelated-legacy'], hireEmployeeDelegates: [employee.id], delegateWorkingRoot: dir, maxActive: 7 });
    await company.rebind(employee.id, undefined, OTHER_AGENT);
    expect((await hire('alpha', DELEGATE)).statusCode).toBe(403);
    expect((await hire('alpha', OTHER_AGENT)).statusCode).toBe(200);
  });

  it('rechecks a queued retirement after the authorized employee moves, before stopping anyone', async () => {
    await putTemplate('alpha', { ...alpha, rooms: [sideRoom] });
    await putTemplate('beta', { ...beta, rooms: [sideRoom] });
    const employee = await company.hire({ name: 'Mover', icon: 'M', position: 'Builder', expertise: ['building'], sessionId: DELEGATE, researchEnabled: false });
    await setSettings({ maxActive: 7, delegateWorkingRoot: dir, hireEmployeeDelegates: [employee.id] });
    const target = (await hire('alpha')).json().data.hire;
    let release!: () => void;
    const entered = new Promise<void>((resolve) => { planReadEntered = resolve; });
    plansGate = new Promise<void>((resolve) => { release = resolve; });
    const holding = hire('beta', undefined, { budgetStop: { planId: 'plan-a', weeklyPercent: 90 } }).then(value => value);
    await entered;
    const queued = req('POST', '/api/experts/alpha/retire', { sessionId: target.sessionId, reason: 'Finish review' }, DELEGATE).then(value => value);
    await new Promise<void>((resolve) => setImmediate(resolve));
    await company.rebind(employee.id, undefined, OTHER_AGENT);
    release();
    expect((await holding).statusCode).toBe(200);
    expect((await queued).statusCode).toBe(403);
    expect(stopped).toEqual([]);
    expect((await state()).hires.find((row: any) => row.id === target.id).status).toBe('active');
  });

  describe('hiring', () => {
    beforeEach(async () => {
      await setSettings({ hireDelegates: [DELEGATE], noticeRoomId: noticeRoom, delegateWorkingRoot: dir });
      await putTemplate('alpha', { ...alpha, rooms: [sideRoom] });
      audits.length = 0;
    });

    it('lets the owner hire: session, employee, rooms, one notice, audit line', async () => {
      const res = await hire('alpha');
      expect(res.statusCode).toBe(200);
      const { sessionId, employeeId, hire: record } = res.json().data;
      expect(launches).toEqual([
        expect.objectContaining({ workingDir: dir, mode: 'claude', name: 'Alpha', icon: 'A' }),
      ]);
      const employee = company.view().employees.find((e) => e.id === employeeId);
      expect(employee).toMatchObject({
        sessionId,
        name: 'Alpha',
        position: 'Compiler reviewer',
        researchEnabled: false,
      });
      expect(rooms.get(sideRoom)!.members.map((m) => m.sessionId)).toContain(sessionId);
      const notices = rooms.get(noticeRoom)!.messages.filter((m) => m.from.kind === 'system');
      expect(notices).toHaveLength(1);
      expect(notices[0].text).toContain('Expert hired');
      expect(record).toMatchObject({ templateId: 'alpha', by: 'owner', status: 'active' });
      expect((await state()).hires).toHaveLength(1);
      expect(audits).toEqual([
        expect.objectContaining({
          action: 'expert_hire',
          target: 'alpha',
          detail: expect.objectContaining({ template: 'alpha', sessionId, by: 'owner' }),
        }),
      ]);
    });

    it('disambiguates repeated template hires against actual company names before launch, preserving stable identities', async () => {
      await setSettings({ maxHiresPerDay: 10, maxActive: 10 });
      const first = (await hire('alpha')).json().data;
      await company.hire({
        name: 'ALPHA 2',
        icon: 'A',
        position: 'Existing colleague',
        expertise: ['Testing'],
        sessionId: OTHER_AGENT,
        researchEnabled: false,
      });
      const second = (await hire('alpha')).json().data;
      const third = (await hire('alpha')).json().data;
      expect(launches.map((launch) => launch.name)).toEqual(['Alpha', 'Alpha 3', 'Alpha 4']);
      expect(company.view().employees.map((employee) => employee.name)).toEqual([
        'Alpha',
        'ALPHA 2',
        'Alpha 3',
        'Alpha 4',
      ]);
      expect(new Set([first.employeeId, second.employeeId, third.employeeId]).size).toBe(3);
      expect((await state()).hires.map((record: any) => record.templateId)).toEqual(['alpha', 'alpha', 'alpha']);
      expect(rooms.get(noticeRoom)!.messages.at(-1)?.text).toContain('Alpha 4');
    });

    it('lets a listed delegate hire and refuses an unlisted or unknown agent', async () => {
      const refused = await hire('alpha', OTHER_AGENT);
      expect(refused.statusCode).toBe(403);
      const garbage = await hire('alpha', 'garbage');
      expect(garbage.statusCode).toBe(403);
      const empty = await hire('alpha', '');
      expect(empty.statusCode).toBe(403);
      expect(launches).toHaveLength(0);
      expect(company.view().employees).toHaveLength(0);
      const ok = await hire('alpha', DELEGATE);
      expect(ok.statusCode).toBe(200);
      expect(ok.json().data.hire.by).toBe(`agent:${DELEGATE}`);
      expect(audits.at(-1)).toMatchObject({ admin: `agent:${DELEGATE}`, action: 'expert_hire' });
    });

    it('a delegated hire cannot grant employee permissions through its input or template', async () => {
      const refused = await hire('alpha', DELEGATE, { permissions: { recoverEmployees: true } });
      expect(refused.statusCode).toBe(400);
      expect(launches).toHaveLength(0);
      const ok = await hire('alpha', DELEGATE);
      expect(ok.statusCode).toBe(200);
      expect(company.view().employees[0].permissions).toEqual({
        recoverEmployees: false,
        manageOffice: false,
        moveOwnPlan: false,
        managePlans: false,
        manageGoals: false,
        manageModels: false,
      });
    });

    it('refuses the third hire in 24 hours with 409 and creates nothing', async () => {
      expect((await hire('alpha')).statusCode).toBe(200);
      expect((await hire('alpha')).statusCode).toBe(200);
      const before = await readFile(file, 'utf8');
      const third = await hire('alpha');
      expect(third.statusCode).toBe(409);
      expect(launches).toHaveLength(2);
      expect(company.view().employees).toHaveLength(2);
      expect(await readFile(file, 'utf8')).toBe(before);
      // Retiring does not refund the day's count; the next day it opens again.
      const first = (await state()).hires[0];
      await req('POST', '/api/experts/alpha/retire', { sessionId: first.sessionId, reason: 'Work is finished' });
      expect((await hire('alpha')).statusCode).toBe(409);
      clock += 24 * 60 * 60 * 1000 + 1;
      expect((await hire('alpha')).statusCode).toBe(200);
    });

    it('refuses at the active cap with 409 and never retires anyone to make room', async () => {
      await setSettings({
        hireDelegates: [DELEGATE],
        noticeRoomId: noticeRoom,
        delegateWorkingRoot: dir,
        maxActive: 1,
        maxHiresPerDay: 10,
      });
      expect((await hire('alpha')).statusCode).toBe(200);
      const res = await hire('beta');
      expect(res.statusCode).toBe(409);
      expect(launches).toHaveLength(1);
      expect(stopped).toHaveLength(0);
      expect((await state()).hires.map((h: { status: string }) => h.status)).toEqual(['active']);
    });

    it('retains a launch and reports its unconfirmed notice instead of undoing the employee', async () => {
      noticeFails = true;
      const res = await hire('alpha');
      expect(res.statusCode).toBe(200);
      expect(launches).toHaveLength(1);
      expect(stopped).toEqual([]);
      expect(sessions.has('hired-1')).toBe(true);
      expect(company.view().employees).toHaveLength(1);
      expect(rooms.get(sideRoom)!.members.map(member => member.sessionId)).toContain('hired-1');
      expect(res.json().data.hire).toMatchObject({ notice: 'unconfirmed', startup: { phase: 'launch-returned', sessionGeneration: 1 } });
      expect((await state()).hires).toHaveLength(1);
      expect(audits).toHaveLength(1);
    });

    it('retains identity and rooms when startup rejects without a no-effect receipt', async () => {
      activationFails = true;
      const response = await hire('alpha', DELEGATE);
      expect(response.statusCode).toBe(503);
      expect(response.json()).toMatchObject({ success: false, recovery: { kind: 'hire-retained', sessionId: 'hired-1', employeeId: expect.any(String), hireId: expect.any(String) } });
      expect(activated).toEqual([]);
      expect(stopped).toEqual([]);
      expect(sessions.has('hired-1')).toBe(true);
      expect(company.view().employees.map(employee => employee.id)).toEqual([response.json().recovery.employeeId]);
      expect(rooms.get(sideRoom)!.members.map(member => member.sessionId)).toContain('hired-1');
      expect((await state()).hires[0]).toMatchObject({ id: response.json().recovery.hireId, startup: { phase: 'recovery-required', sessionGeneration: 1 } });
      expect(rooms.get(noticeRoom)!.messages.some((message) => message.text.includes('Expert hired'))).toBe(false);
    });

    it('retains the exact canonical identity when launch effects precede a rejected startup Promise', async () => {
      activationFailsAfter = true;
      const response = await hire('alpha');
      expect(response.statusCode).toBe(503);
      expect(activated).toEqual(['hired-1']);
      const retained = response.json().recovery;
      expect(company.view().employees).toEqual([expect.objectContaining({ id: retained.employeeId, sessionId: retained.sessionId, sessionGeneration: 1 })]);
      expect((await state()).hires).toEqual([expect.objectContaining({ id: retained.hireId, status: 'active', startup: { phase: 'recovery-required', sessionGeneration: 1 } })]);
      expect(stopped).toEqual([]);
      expect(activeHires()).toBe(1);
      expect(sessions.has(retained.sessionId)).toBe(true); // session existence is separate from launch/readiness proof
    });

    it('preserves the exact newly-created session employee after the actual post-commit bind callback throws', async () => {
      bindingFails = true;
      const response = await hire('alpha');
      expect(response.statusCode).toBe(503);
      const retained = response.json().recovery;
      expect(company.view().employees).toEqual([expect.objectContaining({ id: retained.employeeId, sessionId: 'hired-1' })]);
      expect((await state()).hires[0]).toMatchObject({ id: retained.hireId, startup: { phase: 'not-issued', sessionGeneration: 1 } });
      expect(activated).toEqual([]);
      expect(stopped).toEqual([]);
      expect(sessions.has('hired-1')).toBe(true);
    });

    it('does not substitute a same-name employee when canonical creation rejects before returning an identity', async () => {
      const original = await company.hire({ name: 'Existing', icon: 'E', position: 'Reviewer', expertise: ['Testing'], sessionId: OTHER_AGENT, researchEnabled: false });
      const spy = vi.spyOn(company, 'hire').mockRejectedValueOnce(new Error('Unclassified canonical creation rejection'));
      const response = await hire('alpha');
      spy.mockRestore();
      expect(response.statusCode).toBe(503);
      expect(response.json().recovery).toEqual({ kind: 'hire-retained', sessionId: 'hired-1' });
      expect(company.view().employees.map(employee => employee.id)).toEqual([original.id]);
      expect(stopped).toEqual([]);
      expect(activated).toEqual([]);
      expect(sessions.has('hired-1')).toBe(true);
    });

    it('does not publish an unverified EID from a mismatched canonical creation result', async () => {
      sessions.get(OTHER_AGENT)!.owner = 'foreign-owner';
      const foreign = await company.hire({ owner: 'foreign-owner', name: 'Foreign reviewer', icon: 'F', position: 'Reviewer', expertise: ['Testing'], sessionId: OTHER_AGENT, researchEnabled: false });
      const spy = vi.spyOn(company, 'hire').mockResolvedValueOnce({ ...foreign, sessionId: 'hired-1' });
      const response = await hire('alpha');
      spy.mockRestore();
      expect(response.statusCode).toBe(503);
      expect(response.json().recovery).toEqual({ kind: 'hire-retained', sessionId: 'hired-1' });
      expect(response.body).not.toContain(foreign.id);
      expect(response.body).not.toContain(foreign.sessionId);
      expect(activated).toEqual([]);
      expect(stopped).toEqual([]);
    });

    it('awaits rejected room invitations before startup and retains the canonical identity as not-issued', async () => {
      inviteFailsAsync = true;
      const response = await hire('alpha');
      expect(response.statusCode).toBe(503);
      expect(activated).toEqual([]);
      expect(stopped).toEqual([]);
      expect(company.view().employees[0].id).toBe(response.json().recovery.employeeId);
      expect((await state()).hires[0].startup.phase).toBe('not-issued');
      expect(rooms.get(sideRoom)!.members.some(member => member.sessionId === response.json().recovery.sessionId)).toBe(false);
    });

    it('reports an unconfirmed audit without undoing a returned launch', async () => {
      auditFails = true;
      const response = await hire('alpha');
      expect(response.statusCode).toBe(200);
      expect(response.json().data.hire).toMatchObject({ audit: 'unconfirmed', notice: 'posted', startup: { phase: 'launch-returned' } });
      expect(stopped).toEqual([]);
      expect(company.view().employees).toHaveLength(1);
    });

    it('fences an unconfirmed issued write, preserves its disk row, and never dispatches or overwrites it', async () => {
      const spy = unconfirmedAfter('issued');
      const response = await hire('alpha');
      spy.mockRestore();
      expect(response.statusCode).toBe(503);
      expect(activated).toEqual([]);
      expect(stopped).toEqual([]);
      const before = await readFile(file, 'utf8');
      expect(JSON.parse(before).hires[0].startup.phase).toBe('issued');
      expect(expertStore.storageUncertain).toBe(true);
      expect((await hire('alpha')).statusCode).toBe(503);
      expect(launches).toHaveLength(1);
      expect(await readFile(file, 'utf8')).toBe(before);
      await app.close();
      await build({ seed: false });
      expect(expertStore.snapshot().hires[0].startup.phase).toBe('issued');
      expect(activated).toEqual([]); // reloading is inspection, never startup replay
    });

    it('retains a live launch when its launch-returned result write is unconfirmed', async () => {
      const spy = unconfirmedAfter('launch-returned');
      const response = await hire('alpha');
      spy.mockRestore();
      expect(response.statusCode).toBe(503);
      expect(activated).toEqual(['hired-1']);
      expect(stopped).toEqual([]);
      expect(company.view().employees[0].id).toBe(response.json().recovery.employeeId);
      expect((await state()).hires[0].startup.phase).toBe('launch-returned');
      expect(expertStore.storageUncertain).toBe(true);
    });

    it('refuses a delegate revoked since admission when the issued state is published, before launch', async () => {
      const delegate = await company.hire({ name: 'Delegate', icon: 'D', position: 'Reviewer', expertise: ['Testing'], sessionId: DELEGATE, researchEnabled: false });
      const settings = expertStore.snapshot().settings;
      await setSettings({ ...settings, hireDelegates: [], hireEmployeeDelegates: [delegate.id] });
      const update = expertStore.update.bind(expertStore);
      const spy = vi.spyOn(expertStore, 'update').mockImplementation(async (mutate, validate) => {
        // The employee moves after the prepared row is on disk and before the issued one is published.
        if (expertStore.snapshot().hires.some((hire) => hire.startup.phase === 'prepared'))
          await company.rebind(delegate.id, undefined, OTHER_AGENT);
        return update(mutate, validate);
      });
      const response = await hire('alpha', DELEGATE);
      spy.mockRestore();
      expect(response.statusCode).toBe(503);
      expect(activated).toEqual([]);
      expect(stopped).toEqual([]);
      expect((await state()).hires[0]).toMatchObject({ startup: { phase: 'prepared' } });
      expect(company.view().employees.some(employee => employee.id === response.json().recovery.employeeId)).toBe(true);
      expect(expertStore.storageUncertain).toBe(false);
      await expertStore.update(state => { state.settings.maxActive += 1; });
      expect((await state()).settings.maxActive).toBe(settings.maxActive + 1);
    });

    it('rechecks an owner cap lowered after canonical creation without deleting the employee or launching', async () => {
      const actualHire = company.hire.bind(company);
      const spy = vi.spyOn(company, 'hire').mockImplementationOnce(async input => {
        const employee = await actualHire(input);
        await expertStore.update(state => { state.settings.maxActive = 0; });
        return employee;
      });
      const response = await hire('alpha');
      spy.mockRestore();
      expect(response.statusCode).toBe(503);
      expect(activated).toEqual([]);
      expect(stopped).toEqual([]);
      expect((await state()).hires[0].startup.phase).toBe('not-issued');
      expect(company.view().employees[0].id).toBe(response.json().recovery.employeeId);
      expect(expertStore.storageUncertain).toBe(false);
    });

    it('keeps the writer usable after an authority refusal at publication, and writes nothing', async () => {
      const before = await readFile(file, 'utf8');
      const maxActive = expertStore.snapshot().settings.maxActive;
      const revoked = new Error('Synthetic permission revoked');
      // Authority is checked before the change and again once it is made, with nothing in between and the write.
      let checks = 0;
      await expect(expertStore.update(state => { state.settings.maxActive += 1; }, () => {
        if (++checks === 2) throw revoked;
      })).rejects.toBe(revoked);
      expect(checks).toBe(2);
      expect(await readFile(file, 'utf8')).toBe(before);
      expect(expertStore.snapshot().settings.maxActive).toBe(maxActive);
      expect(expertStore.storageUncertain).toBe(false);
      await expertStore.update(state => { state.settings.maxActive += 1; });
      expect((await state()).settings.maxActive).toBe(maxActive + 1);
    });

    it('fences every later write once one write is unconfirmed, and not for a refused one', async () => {
      const native = nativeOffice();
      const refusal = { replaced: false, problem: { status: 500, message: 'Synthetic refusal', uncertain: false } };
      const spy = vi.spyOn(native, 'officeExpertsReplace').mockReturnValueOnce(refusal);
      await expect(expertStore.update(state => { state.settings.maxActive += 1; })).rejects.toThrow('Synthetic refusal');
      expect(expertStore.storageUncertain).toBe(false);
      spy.mockReturnValueOnce({ replaced: false, problem: { ...refusal.problem, status: 503, uncertain: true } });
      await expect(expertStore.update(state => { state.settings.maxActive += 1; })).rejects.toMatchObject({ status: 503 });
      spy.mockRestore();
      expect(expertStore.storageUncertain).toBe(true);
      await expect(expertStore.update(() => {})).rejects.toThrow('unconfirmed write');
    });

    it('reads legacy hire records without inventing launch receipts', async () => {
      await hire('alpha');
      const current = await state();
      expect(current.version).toBe(2);
      const legacy = { ...current, version: 1, hires: current.hires.map(({ startup: _startup, notice: _notice, audit: _audit, ...hire }: any) => hire) };
      await app.close();
      await writeFile(file, JSON.stringify(legacy));
      await build({ seed: false });
      const loaded = expertStore.snapshot().hires[0];
      expect(loaded.employeeId).toBe(current.hires[0].employeeId);
      expect(loaded.startup).toEqual({ phase: 'legacy' });
      expect((await state()).version).toBe(1); // migration is read-only until a confirmed store write
      await expertStore.update((state) => { state.settings.maxActive += 1; });
      expect((await state()).version).toBe(2);
    });

    it('rejects malformed startup states, reverse transitions, binding changes, and removal of retained history', async () => {
      await hire('alpha');
      const before = await readFile(file, 'utf8');
      await expect(expertStore.update(state => { state.hires[0].startup = { phase: 'launch-returned', sessionGeneration: 1, online: true } as never; })).rejects.toThrow('The experts change was refused');
      await expect(expertStore.update(state => { state.hires[0].startup = { phase: 'issued' } as never; })).rejects.toThrow('The experts change was refused');
      await expect(expertStore.update(state => { state.hires[0].startup = { phase: 'prepared', sessionGeneration: 1 }; })).rejects.toThrow('Invalid retained');
      await expect(expertStore.update(state => { state.hires[0].sessionId = OTHER_AGENT; })).rejects.toThrow('Invalid retained');
      await expect(expertStore.update(state => { state.hires[0].startup = { phase: 'launch-returned', sessionGeneration: 2 }; })).rejects.toThrow('Invalid retained');
      await expect(expertStore.update(state => { state.hires = []; })).rejects.toThrow('history cannot be removed');
      expect(await readFile(file, 'utf8')).toBe(before);
      expect(expertStore.storageUncertain).toBe(false); // a refused change is never an unconfirmed one
    });

    it('requires non-empty EID and SID on every non-legacy startup', async () => {
      await hire('alpha');
      const row = expertStore.snapshot().hires[0];
      const before = await readFile(file, 'utf8');
      for (const field of ['employeeId', 'sessionId'] as const) {
        for (const value of [undefined, '', '   ']) {
          await expect(expertStore.update(state => {
            state.hires.push({ ...row, id: 'invalid-prepared-row', [field]: value, startup: { phase: 'prepared', sessionGeneration: 1 } } as never);
          }), `${field}/${String(value)}`).rejects.toThrow('The experts change was refused');
        }
      }
      expect(await readFile(file, 'utf8')).toBe(before);
      expect(expertStore.storageUncertain).toBe(false);
    });

    it('refuses to hire with no notice room configured, before creating anything', async () => {
      await app.close();
      await build({ fallbackRoom: null });
      await setSettings({ hireDelegates: [DELEGATE] });
      const res = await hire('alpha');
      expect(res.statusCode).toBe(503);
      expect(launches).toHaveLength(0);
      expect(company.view().employees).toHaveLength(0);
    });

    it('retires: stops the session, keeps the employee and its data, audits and posts a notice', async () => {
      const workFile = join(dir, 'notes.txt');
      await writeFile(workFile, 'kept');
      const { sessionId, employeeId } = (await hire('alpha')).json().data;
      const notAllowed = await req(
        'POST',
        '/api/experts/alpha/retire',
        { sessionId, reason: 'Work is finished' },
        OTHER_AGENT
      );
      expect(notAllowed.statusCode).toBe(403);
      const res = await req('POST', '/api/experts/alpha/retire', { sessionId, reason: 'Work is finished' }, DELEGATE);
      expect(res.statusCode).toBe(200);
      expect(res.json().data).toMatchObject({
        notice: true,
        hire: { status: 'retired', retiredBy: `agent:${DELEGATE}` },
      });
      expect(stopped).toEqual([sessionId]);
      expect(company.view().employees.map((e) => e.id)).toEqual([employeeId]);
      expect(await readFile(workFile, 'utf8')).toBe('kept');
      expect(audits.at(-1)).toMatchObject({
        action: 'expert_retire',
        detail: expect.objectContaining({ template: 'alpha', sessionId, by: `agent:${DELEGATE}` }),
      });
      const retiredText = rooms.get(noticeRoom)!.messages.at(-1)!.text;
      expect(retiredText).toContain('Expert retired');
      expect(retiredText).toContain('Removed: the session (its console row, running process and paste uploads)');
      expect(retiredText).toContain("Kept: the hire and employee records, the working directory, the agent's memory");
      expect((await req('POST', '/api/experts/alpha/retire', { sessionId, reason: 'again please' })).statusCode).toBe(
        404
      );
    });

    it.each([false, true])('retiring a moved employee never stops an original session reused by another identity (%s)', async reused => {
      const {sessionId, employeeId} = (await hire('alpha')).json().data;
      await company.rebind(employeeId, undefined, OTHER_AGENT);
      if (reused) await company.hire({name: 'Unrelated worker', sessionId, icon: 'X', position: 'Reviewer', expertise: ['systems']});
      const before = expertStore.snapshot();
      const response = await req('POST', '/api/experts/alpha/retire', {sessionId, reason: 'Finish this hire'});
      expect(response.statusCode).toBe(409);
      expect(stopped).toEqual([]);
      expect(expertStore.snapshot()).toEqual(before);
      expect(company.view().employees.find(employee => employee.id === employeeId)?.sessionId).toBe(OTHER_AGENT);
    });

    it.each(['foreign', 'foreign-ledger-scope', 'missing'])('retirement refuses a hire whose employee binding is %s', async kind => {
      const {sessionId, employeeId} = (await hire('alpha')).json().data;
      await company.store.update(state => {
        if (kind === 'missing') state.employees = state.employees.filter(employee => employee.id !== employeeId);
        else state.employees.find(employee => employee.id === employeeId)!.owner = 'foreign-owner';
      });
      if (kind === 'foreign-ledger-scope') {
        // Import a foreign ledger fixture through the reader; the checked writer forbids changing a retained binding.
        const foreign = await state();
        foreign.hires.find((hire: any) => hire.employeeId === employeeId)!.owner = 'foreign-owner';
        await writeFile(file, JSON.stringify(foreign));
        await app.close();
        await build({ seed: false });
      }
      const response = await req('POST', '/api/experts/alpha/retire', {sessionId, reason: 'Finish this hire'});
      expect([403, 404, 409]).toContain(response.statusCode);
      expect(stopped).toEqual([]);
      expect(expertStore.snapshot().hires.find(hire => hire.employeeId === employeeId)?.status).toBe('active');
    });

    it.each([
      ['mode', { mode: 'claude' }],
      ['accountProfileId', { accountProfileId: 'work' }],
      ['an out-of-root workingDir', { workingDir: '/' }],
      ['a workingDir that climbs out of the root', { workingDir: 'UP' }],
    ])('refuses a delegate hire that sets %s with 403 and creates nothing', async (_label, given) => {
      const extra: Record<string, unknown> = 'workingDir' in given && given.workingDir === 'UP' ? { workingDir: `${dir}/..` } : given;
      const before = await readFile(file, 'utf8');
      const res = await hire('alpha', DELEGATE, extra);
      expect(res.statusCode).toBe(403);
      expect(launches).toHaveLength(0);
      expect(company.view().employees).toHaveLength(0);
      expect(await readFile(file, 'utf8')).toBe(before);
      expect(audits).toHaveLength(0);
      // The owner may still choose these.
      if (!('workingDir' in extra)) expect((await hire('alpha', undefined, extra)).statusCode).toBe(200);
    });

    it('refuses every delegate hire while no delegateWorkingRoot is set', async () => {
      await setSettings({ hireDelegates: [DELEGATE], noticeRoomId: noticeRoom });
      const res = await hire('alpha', DELEGATE);
      expect(res.statusCode).toBe(403);
      expect(launches).toHaveLength(0);
    });

    it('can require a budget stop on delegate hires (off by default)', async () => {
      await setSettings({
        hireDelegates: [DELEGATE],
        noticeRoomId: noticeRoom,
        delegateWorkingRoot: dir,
        requireBudgetStopForDelegates: true,
      });
      expect((await hire('alpha', DELEGATE)).statusCode).toBe(400);
      expect(launches).toHaveLength(0);
      expect((await hire('alpha')).statusCode).toBe(200);
      const ok = await hire('alpha', DELEGATE, { budgetStop: { planId: 'plan-a', weeklyPercent: 80 } });
      expect(ok.statusCode).toBe(200);
      expect(ok.json().data.hire.budgetStop).toEqual({ planId: 'plan-a', weeklyPercent: 80 });
    });
  });

  describe('budget stop', () => {
    const stop = { planId: 'plan-a', weeklyPercent: 80 };
    const setWeekly = (weeklyPercent: number | null, updatedAt = clock) => {
      plans = [{ id: 'plan-a', weeklyPercent, updatedAt }];
    };
    const noticeTexts = () =>
      rooms
        .get(noticeRoom)!
        .messages.filter((m) => m.to === 'all')
        .map((m) => m.text);
    const checkpoints = (sessionId: string) =>
      rooms
        .get(noticeRoom)!
        .messages.filter((m) => Array.isArray(m.to) && m.to.includes(sessionId))
        .map((m) => m.text);
    const hireWithStop = async () => {
      const res = await hire('alpha', undefined, { budgetStop: stop });
      expect(res.statusCode).toBe(200);
      return res.json().data as { sessionId: string; hire: { id: string } };
    };
    const record = async (id: string) => (await state()).hires.find((h: { id: string }) => h.id === id);

    it('a moved hire with a reused original SID receives neither a checkpoint nor a stop', async () => {
      const hired = await hireWithStop();
      const employee = company.view().employees.find(employee => employee.sessionId === hired.sessionId)!;
      await company.rebind(employee.id, undefined, OTHER_AGENT);
      await company.hire({name: 'Unrelated worker', sessionId: hired.sessionId, icon: 'X', position: 'Reviewer', expertise: ['systems']});
      setWeekly(90);
      const result = await routes.checkBudgetStops(clock);
      expect(result.unchecked).toContain(hired.hire.id);
      expect(result.triggered).toEqual([]); expect(result.retired).toEqual([]);
      expect(checkpoints(hired.sessionId)).toEqual([]); expect(stopped).toEqual([]);
      expect((await record(hired.hire.id)).status).toBe('active');
    });

    it('a move after a budget checkpoint retains active quota and never stops the reused original SID', async () => {
      const hired = await hireWithStop(); setWeekly(90);
      expect((await routes.checkBudgetStops(clock)).triggered).toEqual([hired.hire.id]);
      const employee = company.view().employees.find(employee => employee.sessionId === hired.sessionId)!;
      await company.rebind(employee.id, undefined, OTHER_AGENT);
      await company.hire({name: 'Unrelated worker', sessionId: hired.sessionId, icon: 'X', position: 'Reviewer', expertise: ['systems']});
      clock += DAY_MS;
      const result = await routes.checkBudgetStops(clock);
      expect(result.failed).toContain(hired.hire.id);
      expect(result.retired).toEqual([]); expect(stopped).toEqual([]);
      expect((await record(hired.hire.id)).status).toBe('active');
    });

    beforeEach(async () => {
      await setSettings({ hireDelegates: [DELEGATE], noticeRoomId: noticeRoom, delegateWorkingRoot: dir });
      await putTemplate('alpha', { ...alpha, rooms: [sideRoom] });
    });

    it('validates the budget stop at hire', async () => {
      expect((await hire('alpha', undefined, { budgetStop: { planId: 'nope', weeklyPercent: 80 } })).statusCode).toBe(
        400
      );
      expect((await hire('alpha', undefined, { budgetStop: { planId: 'plan-a', weeklyPercent: 0 } })).statusCode).toBe(
        400
      );
      expect(
        (await hire('alpha', undefined, { budgetStop: { planId: 'plan-a', weeklyPercent: 101 } })).statusCode
      ).toBe(400);
      expect((await hire('alpha', undefined, { budgetStop: { planId: 'plan-a' } })).statusCode).toBe(400);
      expect(launches).toHaveLength(0);
      // Plans unreadable at hire: accepted, and the hourly check reports it.
      plans = new Error('usage endpoint down');
      expect((await hire('alpha', undefined, { budgetStop: stop })).statusCode).toBe(200);
    });

    it('stores the stop, joins the notice room, and does not trigger below the threshold', async () => {
      const { sessionId, hire: h } = await hireWithStop();
      expect(await record(h.id)).toMatchObject({ budgetStop: stop });
      expect(rooms.get(noticeRoom)!.members.map((m) => m.sessionId)).toContain(sessionId);
      setWeekly(79.9);
      const result = await routes.checkBudgetStops(clock);
      expect(result).toEqual({ triggered: [], retired: [], unchecked: [], failed: [] });
      expect(checkpoints(sessionId)).toEqual([]);
      expect((await record(h.id)).budgetStop.triggeredAt).toBeUndefined();
    });

    it('triggers at the threshold: checkpoint request, notice, then retires after the grace', async () => {
      const { sessionId, hire: h } = await hireWithStop();
      setWeekly(80);
      const at = clock;
      expect((await routes.checkBudgetStops(at)).triggered).toEqual([h.id]);
      expect(checkpoints(sessionId)).toEqual([
        'Budget stop: save your work and write a handoff now; this session stops in 10 minutes.',
      ]);
      expect(noticeTexts().at(-1)).toContain('Budget stop triggered');
      expect(noticeTexts().at(-1)).toContain('the session was asked to save its work');
      expect(noticeTexts().at(-1)).not.toContain('NOT told');
      expect((await record(h.id)).budgetStop.triggeredAt).toBe(at);
      // Checking again during the grace neither repeats the request nor stops early.
      clock = at + 9 * MIN;
      setWeekly(95);
      expect(await routes.checkBudgetStops(clock)).toEqual({ triggered: [], retired: [], unchecked: [], failed: [] });
      expect(checkpoints(sessionId)).toHaveLength(1);
      expect(stopped).toEqual([]);
      clock = at + 10 * MIN;
      expect((await routes.checkBudgetStops(clock)).retired).toEqual([h.id]);
      expect(stopped).toEqual([sessionId]);
      expect(await record(h.id)).toMatchObject({ status: 'retired', retiredBy: 'budget-stop' });
      expect(audits.at(-1)).toMatchObject({
        action: 'expert_retire',
        detail: expect.objectContaining({ by: 'budget-stop' }),
      });
      expect(noticeTexts().at(-1)).toContain('Expert retired');
      expect(noticeTexts().at(-1)).toContain('by budget-stop');
    });

    it('refuses at hire a stop the fresh plan reading has already reached; a stale one is accepted', async () => {
      setWeekly(85);
      const res = await hire('alpha', undefined, { budgetStop: stop });
      expect(res.statusCode).toBe(400);
      expect(res.json().error).toContain('budgetStop: plan plan-a is already at 85% weekly');
      expect(launches).toHaveLength(0);
      setWeekly(85, clock - 3 * 60 * MIN);
      expect((await hire('alpha', undefined, { budgetStop: stop })).statusCode).toBe(200);
    });

    it.each([
      ['the message fails', false, 'pane closed'],
      ['there is no channel to the session', true, 'no channel to the session'],
    ])('says the session was NOT told when %s, and still retires after the grace', async (_label, noSend, reason) => {
      if (noSend) {
        await app.close();
        await build({ noSend: true });
      }
      sendFails = true;
      const { sessionId, hire: h } = await hireWithStop();
      setWeekly(90);
      const at = clock;
      expect((await routes.checkBudgetStops(at)).triggered).toEqual([h.id]);
      const text = noticeTexts().at(-1)!;
      expect(text).toContain(`the session was NOT told (${reason}); retiring anyway in 10 minutes.`);
      expect(text).not.toContain('was asked');
      expect(checkpoints(sessionId)).toEqual([]);
      clock = at + 10 * MIN;
      expect((await routes.checkBudgetStops(clock)).retired).toEqual([h.id]);
    });

    it('a retire whose save fails after the stop is retried by saving only, never stopping twice', async () => {
      const { sessionId, hire: h } = await hireWithStop();
      setWeekly(90);
      const at = clock;
      await routes.checkBudgetStops(at);
      const realUpdate = expertStore.update.bind(expertStore);
      let failSave = true;
      const updates = vi.spyOn(expertStore, 'update').mockImplementation((mutate) => {
        if (failSave) {
          failSave = false;
          return Promise.reject(new Error('disk full'));
        }
        return realUpdate(mutate);
      });
      clock = at + 10 * MIN;
      const pass = await routes.checkBudgetStops(clock);
      expect(pass.failed).toEqual([h.id]);
      expect(stopped).toEqual([sessionId]);
      expect(await record(h.id)).toMatchObject({ status: 'active' });
      expect(noticeTexts().at(-1)).toBe(
        `Budget stop could not retire session ${sessionId}: disk full; retrying hourly.`
      );
      clock += 60 * MIN;
      expect((await routes.checkBudgetStops(clock)).retired).toEqual([h.id]);
      expect(stopped).toEqual([sessionId]); // no second stopSession: the session is gone
      expect(await record(h.id)).toMatchObject({ status: 'retired', retiredBy: 'budget-stop' });
      updates.mockRestore();
    });

    it('a failing retire does not block the other hires, notices once an hour and is retried', async () => {
      const first = await hireWithStop();
      const second = await hireWithStop();
      setWeekly(90);
      const at = clock;
      expect((await routes.checkBudgetStops(at)).triggered).toEqual([first.hire.id, second.hire.id]);
      stopFails.add(first.sessionId);
      clock = at + 10 * MIN;
      const pass = await routes.checkBudgetStops(clock);
      expect(pass.retired).toEqual([second.hire.id]);
      expect(pass.failed).toEqual([first.hire.id]);
      expect(stopped).toEqual([second.sessionId]);
      const failNotices = () => noticeTexts().filter((t) => t.startsWith('Budget stop could not retire'));
      expect(failNotices()).toEqual([
        `Budget stop could not retire session ${first.sessionId}: tmux did not answer; retrying hourly.`,
      ]);
      expect(await record(first.hire.id)).toMatchObject({
        status: 'active',
        budgetStop: { retireFailNoticeAt: clock },
      });
      clock += 30 * MIN;
      expect((await routes.checkBudgetStops(clock)).failed).toEqual([first.hire.id]);
      expect(failNotices()).toHaveLength(1);
      stopFails.clear();
      clock += 60 * MIN;
      expect((await routes.checkBudgetStops(clock)).retired).toEqual([first.hire.id]);
      expect(await record(first.hire.id)).toMatchObject({ status: 'retired', retiredBy: 'budget-stop' });
    });

    it('triggers above the threshold too', async () => {
      const { hire: h } = await hireWithStop();
      setWeekly(97.5);
      expect((await routes.checkBudgetStops(clock)).triggered).toEqual([h.id]);
    });

    it('resumes the countdown after a restart mid-grace', async () => {
      const { sessionId, hire: h } = await hireWithStop();
      setWeekly(85);
      const at = clock;
      await routes.checkBudgetStops(at);
      await app.close();
      await build(); // a fresh store reads the record from disk
      clock = at + 5 * MIN;
      expect(await routes.checkBudgetStops(clock)).toEqual({ triggered: [], retired: [], unchecked: [], failed: [] });
      expect(checkpoints(sessionId)).toHaveLength(1);
      expect(stopped).toEqual([]);
      clock = at + 10 * MIN;
      expect((await routes.checkBudgetStops(clock)).retired).toEqual([h.id]);
      expect(stopped).toEqual([sessionId]);
    });

    it('a stale reading gives a notice once a day and never stops the session', async () => {
      const { sessionId, hire: h } = await hireWithStop();
      setWeekly(99, clock - 2 * 60 * MIN - 1);
      expect((await routes.checkBudgetStops(clock)).unchecked).toEqual([h.id]);
      expect(noticeTexts().filter((t) => t.startsWith('Budget stop cannot be checked'))).toHaveLength(1);
      expect(noticeTexts().at(-1)).toContain('stale');
      clock += 60 * MIN;
      await routes.checkBudgetStops(clock);
      expect(noticeTexts().filter((t) => t.startsWith('Budget stop cannot be checked'))).toHaveLength(1);
      clock += 24 * 60 * MIN;
      await routes.checkBudgetStops(clock);
      expect(noticeTexts().filter((t) => t.startsWith('Budget stop cannot be checked'))).toHaveLength(2);
      expect(stopped).toEqual([]);
      expect(checkpoints(sessionId)).toEqual([]);
      expect(await record(h.id)).toMatchObject({ status: 'active' });
    });

    it('a missing reading (unreadable plans or no weekly figure) gives a notice and no stop', async () => {
      const { hire: h } = await hireWithStop();
      plans = new Error('usage endpoint down');
      expect((await routes.checkBudgetStops(clock)).unchecked).toEqual([h.id]);
      expect(noticeTexts().at(-1)).toContain('the plans cannot be read');
      clock += 25 * 60 * MIN;
      setWeekly(null);
      expect((await routes.checkBudgetStops(clock)).unchecked).toEqual([h.id]);
      expect(noticeTexts().at(-1)).toContain('no weekly reading');
      expect(stopped).toEqual([]);
      expect(await record(h.id)).toMatchObject({ status: 'active' });
    });
  });

  describe('hire requests', () => {
    const ask = (agent: string | undefined, extra: Record<string, unknown> = {}, id = 'alpha') =>
      req(
        'POST',
        `/api/experts/${id}/hire-requests`,
        { workingDir: dir, reason: 'Need a second parser reviewer', ...extra },
        agent
      );
    const decide = (requestId: string, verb: 'approve' | 'decline' | 'withdraw', agent?: string, body: unknown = {}) =>
      req('POST', `/api/experts-hire-requests/${requestId}/${verb}`, body, agent);
    const employee = (name: string) => company.view().employees.find((e) => e.name === name);

    beforeEach(async () => {
      await setSettings({
        hireDelegates: [DELEGATE],
        noticeRoomId: noticeRoom,
        delegateWorkingRoot: dir,
        maxHiresPerDay: 3,
      });
      await putTemplate('alpha', { ...alpha, rooms: [sideRoom] });
    });

    it('a delegate asks for a full hire; nothing is created until the owner approves', async () => {
      const asked = await ask(DELEGATE, {
        name: 'Parsa',
        position: 'Parser reviewer',
        rooms: [sideRoom],
        mode: 'codex',
      });
      expect(asked.statusCode).toBe(200);
      const request = asked.json().data.request;
      expect(request).toMatchObject({
        templateId: 'alpha',
        status: 'pending',
        requestedBy: `agent:${DELEGATE}`,
        fields: { name: 'Parsa', position: 'Parser reviewer', rooms: [sideRoom], mode: 'codex' },
      });
      expect(launches).toEqual([]);
      expect(company.view().employees).toEqual([]);
      expect(rooms.get(noticeRoom)!.messages.at(-1)!.text).toContain(
        `Hire request ${request.id} from agent:${DELEGATE}`
      );
      expect(audits.at(-1)).toMatchObject({
        action: 'expert_hire_request',
        target: 'alpha',
        detail: { requestId: request.id },
      });
      // The owner sees every request; the delegate its own; an unlisted agent nothing.
      expect((await req('GET', '/api/experts-hire-requests')).json().data.requests).toHaveLength(1);
      expect((await req('GET', '/api/experts-hire-requests', undefined, DELEGATE)).json().data.requests).toHaveLength(
        1
      );
      expect((await req('GET', '/api/experts-hire-requests', undefined, OTHER_AGENT)).statusCode).toBe(403);
      expect((await ask(OTHER_AGENT)).statusCode).toBe(403);
    });

    it('the owner approves once: the hire runs as the owner with the overrides, and the request records it', async () => {
      const lead = (await hire('alpha')).json().data.employeeId;
      const requestId = (
        await ask(DELEGATE, { name: 'Parsa', position: 'Parser reviewer', reportsTo: lead, mode: 'codex' })
      ).json().data.request.id;
      expect((await decide(requestId, 'approve', DELEGATE)).statusCode).toBe(403); // never the delegate itself
      const approved = await decide(requestId, 'approve');
      expect(approved.statusCode).toBe(200);
      const data = approved.json().data;
      expect(data.request).toMatchObject({ status: 'approved', decidedBy: 'owner', hireId: data.hire.id });
      expect(data.hire).toMatchObject({ by: 'owner', requestId, templateId: 'alpha' });
      expect(launches.at(-1)).toMatchObject({ name: 'Parsa', mode: 'codex' }); // the owner path allows the requested harness
      expect(employee('Parsa')).toMatchObject({
        position: 'Parser reviewer',
        reportsTo: lead,
        sessionId: data.sessionId,
      });
      expect(rooms.get(sideRoom)!.members.some((m) => m.sessionId === data.sessionId)).toBe(true);
      expect(rooms.get(noticeRoom)!.messages.at(-1)!.text).toContain(
        `approving request ${requestId} from agent:${DELEGATE}`
      );
      expect(audits.map((a) => a.action).slice(-2)).toEqual(['expert_hire', 'expert_hire_request_approve']);
      for (const verb of ['approve', 'decline'] as const) expect((await decide(requestId, verb)).statusCode).toBe(409);
      expect(launches).toHaveLength(2);
    });

    it('leaves a preflight refusal pending but holds a rejected launch and its identity against replay', async () => {
      const requestId = (await ask(DELEGATE)).json().data.request.id;
      await setSettings({
        hireDelegates: [DELEGATE],
        noticeRoomId: noticeRoom,
        delegateWorkingRoot: dir,
        maxHiresPerDay: 0,
      });
      expect((await decide(requestId, 'approve')).statusCode).toBe(409); // today's cap, as for any owner hire
      await setSettings({
        hireDelegates: [DELEGATE],
        noticeRoomId: noticeRoom,
        delegateWorkingRoot: dir,
        maxHiresPerDay: 3,
      });
      activationFails = true;
      expect((await decide(requestId, 'approve')).statusCode).toBe(503); // a rejected launch has no no-effect receipt
      activationFails = false;
      expect(company.view().employees).toHaveLength(1);
      expect((await state()).hireRequests[0]).toMatchObject({ id: requestId, status: 'approving', hireId: expect.any(String) });
      expect((await decide(requestId, 'approve')).statusCode).toBe(409);
      expect((await decide(requestId, 'decline')).statusCode).toBe(409);
      expect(launches).toHaveLength(1);
      expect(stopped).toEqual([]);
    });

    it.each([false, true])('holds an unreturned session creation across restart without inventing identity (effect=%s)', async afterEffect => {
      const requestId = (await ask(DELEGATE)).json().data.request.id;
      creationFails = !afterEffect;
      creationFailsAfter = afterEffect;
      const response = await decide(requestId, 'approve');
      expect(response.statusCode).toBe(503);
      expect(response.json().recovery).toEqual({ kind: 'hire-retained', requestId });
      const before = await readFile(file, 'utf8');
      const reservation = (await state()).hireRequests[0].reservation;
      expect(reservation).toEqual({ phase: 'creation-issued', at: clock });
      expect(sessions.has('hired-1')).toBe(afterEffect); // only the synthetic IO fixture knows whether this call took effect
      expect(company.view().employees).toEqual([]);
      expect(activeHires()).toBe(1);
      await app.close();
      await build({ seed: false });
      expect((await decide(requestId, 'approve')).statusCode).toBe(409);
      expect((await decide(requestId, 'decline')).statusCode).toBe(409);
      await expect(expertStore.update(state => { delete state.hireRequests[0].reservation; })).rejects.toThrow('cannot be cleared or replayed');
      expect(await readFile(file, 'utf8')).toBe(before);
      expect(launches).toHaveLength(1);
      expect(activated).toEqual([]);
      expect(stopped).toEqual([]);
      await expect(expertStore.update(state => { state.hireRequests[0].reservation = { ...reservation, sessionId: 'invented' }; })).rejects.toThrow();
      await expect(expertStore.update(state => { state.hireRequests[0].reservation = { phase: 'session-bound', at: clock } as never; })).rejects.toThrow();
      expect(await readFile(file, 'utf8')).toBe(before);
    });

    it('retains the exact session reservation across restart when canonical creation has an unclassified outcome', async () => {
      const requestId = (await ask(DELEGATE)).json().data.request.id;
      const failure = vi.spyOn(company, 'hire').mockRejectedValueOnce(new Error('Unclassified identity result'));
      const response = await decide(requestId, 'approve');
      failure.mockRestore();
      expect(response.statusCode).toBe(503);
      expect(response.json().recovery).toEqual({ kind: 'hire-retained', sessionId: 'hired-1' });
      expect((await state()).hireRequests[0]).toMatchObject({ status: 'approving', reservation: { phase: 'session-bound', sessionId: 'hired-1', at: clock } });
      expect(activeHires()).toBe(1);
      await app.close();
      await build({ seed: false });
      expect((await decide(requestId, 'approve')).statusCode).toBe(409);
      expect((await decide(requestId, 'decline')).statusCode).toBe(409);
      await expect(expertStore.update(state => { state.hireRequests[0].status = 'pending'; })).rejects.toThrow('cannot be cleared or replayed');
      await expect(expertStore.update(state => { delete state.hireRequests[0].reservation; })).rejects.toThrow('cannot be cleared or replayed');
      await expect(expertStore.update(state => { state.hireRequests[0].reservation = { phase: 'creation-issued', at: clock }; })).rejects.toThrow('cannot be cleared or replayed');
      await expect(expertStore.update(state => { state.hireRequests[0].reservation = { phase: 'session-bound', sessionId: 'different-session', at: clock }; })).rejects.toThrow('cannot be cleared or replayed');
      expect(launches).toHaveLength(1);
      expect(activated).toEqual([]);
      expect(stopped).toEqual([]);
    });

    it('keeps a linked may-issued approval after a launch rejection and restart', async () => {
      const requestId = (await ask(DELEGATE)).json().data.request.id;
      activationFailsAfter = true;
      const response = await decide(requestId, 'approve');
      expect(response.statusCode).toBe(503);
      const before = await readFile(file, 'utf8');
      const retained = response.json().recovery;
      await app.close();
      await build({ seed: false });
      expect((await state()).hireRequests[0]).toMatchObject({ status: 'approving', hireId: retained.hireId, reservation: { phase: 'session-bound', sessionId: retained.sessionId } });
      expect((await decide(requestId, 'approve')).statusCode).toBe(409);
      expect((await decide(requestId, 'decline')).statusCode).toBe(409);
      expect(await readFile(file, 'utf8')).toBe(before);
      expect(company.view().employees.map(employee => employee.id)).toEqual([retained.employeeId]);
      expect(activated).toEqual(['hired-1']);
      expect(stopped).toEqual([]);
    });

    it('rejects changes to linked approval owner, author, template and fields through the checked store', async () => {
      const requestId = (await ask(DELEGATE)).json().data.request.id;
      expect((await decide(requestId, 'approve')).statusCode).toBe(200);
      const before = await readFile(file, 'utf8');
      const mutations: Array<(state: ExpertState) => void> = [
        state => { state.hireRequests[0].owner = 'foreign-owner'; },
        state => { state.hireRequests[0].requestedBy = `agent:${OTHER_AGENT}`; },
        state => { state.hireRequests[0].templateId = 'beta'; },
        state => { state.hireRequests[0].templateSha256 = 'f'.repeat(64); },
        state => { state.hireRequests[0].fields.reason = 'Rewrite approved intent'; },
        state => { state.hires[0].by = `agent:${OTHER_AGENT}`; },
        state => { state.hires[0].templateId = 'beta'; },
        state => { state.hires[0].owner = 'foreign-owner'; },
      ];
      for (const mutate of mutations) await expect(expertStore.update(mutate)).rejects.toThrow();
      expect(await readFile(file, 'utf8')).toBe(before);
      expect(expertStore.storageUncertain).toBe(false);
    });

    it('rejects a new hireId link unless its next-state hire matches the exact request reservation', async () => {
      const requestId = (await ask(DELEGATE)).json().data.request.id;
      await expertStore.update(state => {
        state.hireRequests[0].status = 'approving';
        state.hireRequests[0].reservation = { phase: 'creation-issued', at: clock };
      });
      const before = await readFile(file, 'utf8');
      const mutations: Array<(state: ExpertState) => void> = [
        state => { state.hireRequests[0].hireId = 'missing-hire'; },
        state => { state.hires[0].requestId = 'other-request'; },
        state => { state.hires[0].owner = 'foreign-owner'; },
        state => { state.hires[0].sessionId = 'different-session'; },
        state => { state.hires[0].templateId = 'beta'; },
        state => { state.hires[0].by = `agent:${DELEGATE}`; },
        state => { delete state.hireRequests[0].reservation; },
      ];
      for (const mismatch of mutations) {
        await expect(expertStore.update(state => {
          const request = state.hireRequests[0];
          request.status = 'approving';
          request.reservation = { phase: 'session-bound', sessionId: 'synthetic-reserved-session', at: clock };
          request.hireId = 'synthetic-hire';
          // Rejected metadata fixture only; no employee or native launch authority is constructed.
          state.hires.push({ id: request.hireId, templateId: request.templateId, requestId, owner: request.owner,
            sessionId: request.reservation.sessionId, employeeId: 'synthetic-canonical-eid', by: 'owner',
            reason: request.fields.reason, hiredAt: clock, status: 'active', startup: { phase: 'prepared', sessionGeneration: 1 } });
          mismatch(state);
        })).rejects.toThrow(/new hire approval link|cannot be cleared or replayed/);
      }
      expect(await readFile(file, 'utf8')).toBe(before);
      expect(activated).toEqual([]);
      expect(stopped).toEqual([]);
      expect(expertStore.storageUncertain).toBe(false);
    });

    it('refuses a foreign-scoped imported request before creating any session', async () => {
      const requestId = (await ask(DELEGATE)).json().data.request.id;
      const imported = await state();
      imported.hireRequests[0].owner = 'foreign-owner';
      await app.close();
      await writeFile(file, JSON.stringify(imported));
      await build({ seed: false });
      expect((await decide(requestId, 'approve')).statusCode).toBe(403);
      expect((await decide(requestId, 'decline')).statusCode).toBe(403);
      expect((await req('GET', '/api/experts-hire-requests')).json().data.requests).toEqual([]);
      expect(launches).toEqual([]);
      expect(company.view().employees).toEqual([]);
    });

    it('refuses a request whose template changed since, an unknown reporting line, or a name already taken', async () => {
      const changed = (await ask(DELEGATE)).json().data.request.id;
      clock += 1000;
      await putTemplate('alpha', { ...alpha, rooms: [sideRoom], role: 'Different role' });
      const refused = await decide(changed, 'approve');
      expect(refused.statusCode).toBe(409);
      expect(refused.json().error).toContain('template changed');
      const nobody = (await ask(DELEGATE, { reportsTo: 'no-such-employee' })).json().data.request.id;
      expect((await decide(nobody, 'approve')).statusCode).toBe(400);
      await hire('alpha');
      const taken = (await ask(DELEGATE, { name: 'Alpha' })).json().data.request.id;
      expect((await decide(taken, 'approve')).statusCode).toBe(409);
      expect(company.view().employees.map((e) => e.name)).toEqual(['Alpha']);
      expect(launches).toHaveLength(1); // read-only reporting preflight runs before creating a session
      expect(stopped).toHaveLength(0);
    });

    it('declines with a note, lets only the requester withdraw, and caps open requests per delegate', async () => {
      const one = (await ask(DELEGATE)).json().data.request.id;
      expect((await decide(one, 'decline', DELEGATE)).statusCode).toBe(403);
      const declined = await decide(one, 'decline', undefined, { note: 'Not this week' });
      expect(declined.json().data.request).toMatchObject({ status: 'declined', note: 'Not this week' });
      const two = (await ask(DELEGATE)).json().data.request.id;
      await setSettings({ hireDelegates: [DELEGATE, OTHER_AGENT], noticeRoomId: noticeRoom, delegateWorkingRoot: dir });
      expect((await decide(two, 'withdraw', OTHER_AGENT)).statusCode).toBe(403);
      expect((await decide(two, 'withdraw', DELEGATE)).json().data.request.status).toBe('withdrawn');
      for (let i = 0; i < 5; i++) expect((await ask(DELEGATE)).statusCode).toBe(200);
      expect((await ask(DELEGATE)).statusCode).toBe(409);
      expect(launches).toEqual([]);
    });

    it('validates the request itself: owner uses the hire route, unknown rooms, fields and credentials are refused', async () => {
      expect((await ask(undefined)).statusCode).toBe(400);
      expect((await ask(DELEGATE, { rooms: ['no-such-room'] })).statusCode).toBe(400);
      expect((await ask(DELEGATE, { permissions: { recoverEmployees: true } })).statusCode).toBe(400);
      expect((await ask(DELEGATE, { reason: 'token ghp_' + 'a'.repeat(36) })).statusCode).toBe(400);
      expect((await ask(DELEGATE, {}, 'nobody')).statusCode).toBe(404);
      expect((await state()).hireRequests).toEqual([]);
    });

    it('hires only the exact template the request named: an edit during the approval, even in the same millisecond, refuses it', async () => {
      // Review control HIRE-REQUEST-TEMPLATE-BINDING1 (1): the template changes while the approval waits on its async plan check.
      const during = (await ask(DELEGATE, { budgetStop: { planId: 'plan-a', weeklyPercent: 80 } })).json().data.request
        .id;
      let release!: () => void;
      plansGate = new Promise<void>((resolve) => {
        release = resolve;
      });
      const approving = decide(during, 'approve');
      await new Promise((r) => setTimeout(r, 20));
      clock += 1000;
      await putTemplate('alpha', { ...alpha, rooms: [sideRoom], defaults: { mode: 'codex' } });
      release();
      plansGate = undefined;
      const refused = await approving;
      expect(refused.statusCode).toBe(409);
      expect(refused.json().error).toContain('template changed');
      expect(launches).toEqual([]);
      expect((await state()).hireRequests.find((r: { id: string }) => r.id === during).status).toBe('pending');
      // (2): the template changes without its timestamp moving, so only its content tells.
      const same = (await ask(DELEGATE)).json().data.request.id;
      await putTemplate('alpha', { ...alpha, rooms: [sideRoom], defaults: { mode: 'claude' }, role: 'Edited in the same ms' });
      expect((await decide(same, 'approve')).statusCode).toBe(409);
      expect(launches).toEqual([]);
      // A request made against the current template still hires it.
      const fresh = (await ask(DELEGATE)).json().data.request.id;
      expect((await decide(fresh, 'approve')).statusCode).toBe(200);
      expect(launches).toHaveLength(1);
    });

    it('lets the owner close an approval a restart left unfinished, without hiring', async () => {
      const requestId = (await ask(DELEGATE)).json().data.request.id;
      await expertStore.update((s) => {
        s.hireRequests[0].status = 'approving';
      });
      expect((await decide(requestId, 'approve')).statusCode).toBe(409);
      expect((await decide(requestId, 'decline')).json().data.request.status).toBe('declined');
      expect(launches).toEqual([]);
    });
  });

  it('owner policy: reads and hire/retire are open to agents, changes are owner-only', () => {
    expect(classify('GET', '/api/experts', '/api/experts')).toBe('agent');
    expect(classify('GET', '/api/experts/:id', '/api/experts/alpha')).toBe('agent');
    expect(classify('POST', '/api/experts/:id/hire', '/api/experts/alpha/hire')).toBe('agent');
    expect(classify('POST', '/api/experts/:id/retire', '/api/experts/alpha/retire')).toBe('agent');
    expect(classify('POST', '/api/experts/:id/hire-requests', '/api/experts/alpha/hire-requests')).toBe('agent');
    expect(classify('GET', '/api/experts-hire-requests', '/api/experts-hire-requests')).toBe('agent');
    expect(
      classify('POST', '/api/experts-hire-requests/:requestId/withdraw', '/api/experts-hire-requests/r/withdraw')
    ).toBe('agent');
    expect(
      classify('POST', '/api/experts-hire-requests/:requestId/approve', '/api/experts-hire-requests/r/approve')
    ).toBe('owner');
    expect(
      classify('POST', '/api/experts-hire-requests/:requestId/decline', '/api/experts-hire-requests/r/decline')
    ).toBe('owner');
    expect(classify('PUT', '/api/experts/:id', '/api/experts/alpha')).toBe('owner');
    expect(classify('DELETE', '/api/experts/:id', '/api/experts/alpha')).toBe('owner');
    expect(classify('PUT', '/api/experts-settings', '/api/experts-settings')).toBe('owner');
  });
});
