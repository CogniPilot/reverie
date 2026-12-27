import { Session } from '../../src/session.js';
import { TmuxManager } from '../../src/tmux-manager.js';
import { getCli, registryFilePath, reloadCliRegistry } from '../../src/config/cli-registry/registry.js';
import { mkdirSync, rmSync, writeFileSync } from 'node:fs';
import { dirname } from 'node:path';
import { trustedFixtureOwner } from '../helpers/trusted-owner-fixture.js';
import { beforeEach, afterEach, describe, expect, it, vi } from 'vitest';
import Fastify, { type FastifyInstance } from 'fastify';
import fastifyCookie from '@fastify/cookie';
import { mkdtemp, rm } from 'node:fs/promises';
import { join } from 'node:path';
import { tmpdir } from 'node:os';
import { createMockRouteContext, type MockRouteContext } from '../mocks/index.js';
import { registerSessionRoutes } from '../../src/web/routes/session-routes.js';
import { installRouteErrorHandler } from '../../src/web/route-error-handler.js';
import { CompanyError, CompanyService } from '../../src/company-service.js';
import { CompanyStore } from '../../src/company-store.js';
import { ChatroomStore } from '../../src/chatroom-store.js';

// Launching needs an installed CLI; the thread test only checks what the launch is given.
vi.mock('../../src/utils/cli-resolver.js', async (original) => ({
  ...(await original<typeof import('../../src/utils/cli-resolver.js')>()),
  isCliAvailable: () => true,
  resolveCliBinDir: () => '/usr/bin',
  missingCliMessage: () => null,
}));

describe('temporary worker creation with company identity and channel inheritance', () => {
  let directory: string;
  let app: FastifyInstance;
  let ctx: MockRouteContext;
  let company: CompanyService;
  let rooms: ChatroomStore;
  const threads = new Map<string, string>();
  const ownedLaunches: Session[] = [];
  const ownedMuxes: TmuxManager[] = [];
  const failures: Array<{ employeeId?: string; replacedSessionIds: string[]; error: string }> = [];
  beforeEach(async () => {
    directory = await mkdtemp(join(tmpdir(), 'reverie-company-spawn-'));
    const store = new CompanyStore(join(directory, 'company.json'));
    await store.init();
    ctx = createMockRouteContext();
    rooms = new ChatroomStore();
    company = new CompanyService(store, {
      getSession: (id) => ctx.sessions.get(id),
      chatrooms: {
        rooms: () => rooms.list(),
        room: (id) => rooms.get(id),
        addMember: (id, sessionId, options) => rooms.addMember(id, sessionId, options).member,
      },
      research: { start: vi.fn(), inspect: vi.fn(), stop: vi.fn() },
      threadOf: (id) => threads.get(id),
    });
    threads.clear();
    failures.length = 0;
    app = Fastify();
    await app.register(fastifyCookie);
    registerSessionRoutes(app, ctx, { ...({ company, onReplacementFailed: (info) => failures.push(info) }), verifiedOwner: trustedFixtureOwner });
    installRouteErrorHandler(app);
    await app.ready();
  });
  afterEach(async () => {
    // These are only this fixture's test-mode mux/echo PTYs. Detaching leaves
    // their children running until the global safety cleanup; stop our own
    // verified children here instead.
    for (const session of ownedLaunches.splice(0)) await session.stop(true);
    for (const mux of ownedMuxes.splice(0)) mux.destroy();
    await app.close();
    rmSync(registryFilePath(), {force: true}); reloadCliRegistry();
    await rm(directory, { recursive: true, force: true });
  });
  const spawn = (extra = {}) =>
    app.inject({
      method: 'POST',
      url: '/api/sessions',
      headers: { 'x-reverie-parent-session': 'test-session-1' },
      payload: { workingDir: directory, mode: 'claude', ...extra },
    });

  // No parent header: the owner, not an agent.
  const owner = (extra = {}) =>
    app.inject({ method: 'POST', url: '/api/sessions', payload: { workingDir: directory, mode: 'claude', ...extra } });

  // These workflows actually launch a Session. The real manager's isolated
  // test mode runs canonical publication/row ownership while suppressing tmux
  // effects; an empty mock return cannot acknowledge a provider dispatch.
  const useOwnedLaunchMux = () => {
    const mux = new TmuxManager();
    ownedMuxes.push(mux);
    ctx.mux = mux as unknown as typeof ctx.mux;
    const add = ctx.addSession.getMockImplementation()!;
    ctx.addSession.mockImplementation(async session => {
      if (session instanceof Session && !ownedLaunches.includes(session)) ownedLaunches.push(session);
      return add(session);
    });
  };

  it('gives a generated agent identity and joins the parent’s only channel', async () => {
    const room = rooms.create('Engineering', undefined);
    rooms.addMember(room.id, 'test-session-1');
    const response = await spawn();
    expect(response.statusCode).toBe(200);
    const { session, identity } = response.json();
    expect(session.name).toMatch(/^Agent [a-f0-9]{8}$/);
    expect(identity.icon).toBeTruthy();
    expect(room.members.find((m) => m.sessionId === session.id)?.icon).toBe(identity.icon);
    expect(company.view().temporaryAgents[0].name).toBe(session.name);
    expect(company.view().employees).toHaveLength(0);
  });

  it('preserves explicitly chosen name/icon and requires an explicit channel when ambiguous', async () => {
    const one = rooms.create('Engineering', undefined);
    const two = rooms.create('Design', undefined);
    rooms.addMember(one.id, 'test-session-1');
    rooms.addMember(two.id, 'test-session-1');
    const chosen = await spawn({ name: 'Taylor', icon: '🎨', channelId: two.id });
    expect(chosen.json().session.name).toBe('Taylor');
    expect(two.members.find((m) => m.sessionId === chosen.json().session.id)?.icon).toBe('🎨');
    const ambiguous = await spawn();
    expect(ambiguous.json().identity.channelId).toBeUndefined();
    expect(one.members).toHaveLength(1);
    expect(two.members).toHaveLength(2);
  });

  it('refuses an employee\'s name and direct self-replacement, while the verified owner may replace by employee id', async () => {
    const abe = await company.hire({ name: 'Abe', icon: '🔭', position: 'Scientist', expertise: ['x'], sessionId: 'test-session-1', researchEnabled: false });
    const before = ctx.sessions.size;
    const byName = await spawn({ name: 'Abe' });
    expect(byName.json().success).toBe(false);
    expect(byName.json().error).toContain('existing employee');
    expect(byName.json().errorCode).toBe('CONFLICT');
    expect((await spawn({ employeeId: 'no-such-employee' })).json().errorCode).toBe('FORBIDDEN');
    expect(ctx.sessions.size).toBe(before);
    expect((await spawn({ employeeId: abe.id })).json().errorCode).toBe('FORBIDDEN');
    expect(ctx.sessions.size).toBe(before);
    const replaced = await owner({ employeeId: abe.id });
    expect(replaced.statusCode).toBe(200);
    const created = replaced.json().session;
    expect(company.view().employees).toHaveLength(1);
    expect(company.view().employees[0].sessionId).toBe(created.id);
    expect(company.view().temporaryAgents).toHaveLength(0);
  });

  it('resumes the employee\'s own thread when its session is replaced, whatever the old session ran', async () => {
    const abe = await company.hire({ name: 'Abe', icon: '🔭', position: 'Scientist', expertise: ['x'], sessionId: 'test-session-1', researchEnabled: false });
    await company.setThread(abe.id, undefined, 'ses_chosen');
    ctx.cleanupSession.mockImplementation(async (id: string) => void ctx.sessions.delete(id));
    const replaced = await owner({ employeeId: abe.id, mode: 'opencode' });
    expect(replaced.statusCode).toBe(200);
    const thread = (r: { json(): { session: { openCodeConfig?: { continueSession?: unknown } } } }) => r.json().session.openCodeConfig?.continueSession;
    expect(thread(replaced)).toBe('ses_chosen');
    // A caller's own thread choice is not overridden.
    const own = await owner({ employeeId: abe.id, mode: 'opencode', openCodeConfig: { continueSession: 'ses_caller' } });
    expect(own.statusCode).toBe(200);
    expect(thread(own)).toBe('ses_caller');
  });

  describe('replacing an employee that is still running its thread', () => {
    const hire = async () => {
      const abe = await company.hire({ name: 'Abe', icon: '🔭', position: 'Scientist', expertise: ['x'], sessionId: 'test-session-1', researchEnabled: false });
      await company.setThread(abe.id, undefined, 'ses_chosen');
      return abe;
    };

    it('stops the old session before the owner\'s replacement launches', async () => {
      const abe = await hire();
      const order: string[] = [];
      ctx.cleanupSession.mockImplementation(async (id: string) => {
        order.push(`stop ${id}`);
        ctx.sessions.delete(id);
      });
      const addSession = ctx.addSession.getMockImplementation()!;
      ctx.addSession.mockImplementation(async (session: { id: string }, ...rest: unknown[]) => {
        order.push(`add ${session.id}`);
        return addSession(session, ...rest);
      });
      const response = await owner({ employeeId: abe.id, mode: 'opencode' });
      expect(response.statusCode).toBe(200);
      expect(order[0]).toBe('stop test-session-1');
      expect(order[1]).toBe(`add ${response.json().session.id}`);
      expect(ctx.sessions.has('test-session-1')).toBe(false);
    });

    it('requires an approved plan operation for an agent caller, even the employee\'s own session', async () => {
      const abe = await hire();
      const response = await spawn({ employeeId: abe.id, mode: 'opencode' });
      expect(response.json().errorCode).toBe('FORBIDDEN');
      expect(response.json().error).toContain('approved plan operation');
      expect(ctx.cleanupSession).not.toHaveBeenCalled();
      expect(ctx.addSession).not.toHaveBeenCalled();
      expect(company.view().employees[0].sessionId).toBe('test-session-1');
    });

    it('tells an agent replacing its own running session to ask the owner', async () => {
      const abe = await hire();
      const response = await spawn({ employeeId: abe.id, mode: 'opencode' });
      expect(response.json().error).toContain('ask the owner');
    });

    it('reports a launch that throws after the old session was stopped, and frees the claim', async () => {
      const abe = await hire();
      ctx.cleanupSession.mockImplementation(async (id: string) => void ctx.sessions.delete(id));
      const addSession = ctx.addSession.getMockImplementation()!;
      ctx.addSession.mockRejectedValueOnce(new Error('tmux gone'));
      const failed = await owner({ employeeId: abe.id, mode: 'opencode' });
      expect(failed.statusCode).toBeGreaterThanOrEqual(500);
      expect(failures).toEqual([{ employeeId: abe.id, replacedSessionIds: ['test-session-1'], error: 'tmux gone' }]);
      ctx.addSession.mockImplementation(addSession);
      const retry = await owner({ employeeId: abe.id, mode: 'opencode' });
      expect(retry.json().error ?? '').not.toContain('already being replaced');
    });

    it('reports a failed rebind too, but not a refusal that stopped nothing', async () => {
      const abe = await hire();
      await spawn({ employeeId: abe.id, mode: 'opencode' });
      expect(failures).toEqual([]);
      ctx.cleanupSession.mockImplementation(async (id: string) => void ctx.sessions.delete(id));
      vi.spyOn(company, 'completeSpawn').mockRejectedValue(new CompanyError('Session already bound', 409));
      await owner({ employeeId: abe.id, mode: 'opencode' });
      expect(failures).toHaveLength(1);
      expect(failures[0].employeeId).toBe(abe.id);
    });

    it('lets only one launch at a time start on a thread, employee or not', async () => {
      let release!: () => void;
      const gate = new Promise<void>((resolve) => (release = resolve));
      const addSession = ctx.addSession.getMockImplementation()!;
      ctx.addSession.mockImplementationOnce(async (...args: unknown[]) => {
        await gate;
        return addSession(...args);
      });
      const body = { mode: 'opencode', openCodeConfig: { continueSession: 'ses_shared' } };
      const first = owner(body);
      await vi.waitFor(() => expect(ctx.addSession).toHaveBeenCalled());
      const second = await owner(body);
      expect(second.json().errorCode).toBe('CONFLICT');
      expect(second.json().error).toContain('Another launch');
      release();
      expect((await first).statusCode).toBe(200);
    });

    it('releases a replacement reservation if the original transport cannot be selected', async () => {
      const employee = await hire();
      ctx.captureSessionDeletion.mockImplementationOnce(() => { throw new Error('Original mux record changed'); });
      const body = { employeeId: employee.id, mode: 'opencode' };
      const refused = await owner(body);
      expect(refused.json().errorCode).toBe('CONFLICT');
      expect(ctx.cleanupSession).not.toHaveBeenCalled();
      expect(ctx.addSession).not.toHaveBeenCalled();
      ctx.cleanupSession.mockImplementation(async (id: string) => void ctx.sessions.delete(id));
      const retry = await owner(body);
      expect(retry.statusCode).toBe(200);
      expect(ctx.cleanupSession).toHaveBeenCalledExactlyOnceWith('test-session-1', true, 'employee_replaced');
    });

    it('refuses when the old session survives the stop, instead of running two on one thread', async () => {
      const abe = await hire();
      const response = await owner({ employeeId: abe.id, mode: 'opencode' });
      expect(ctx.cleanupSession).toHaveBeenCalledWith('test-session-1', true, 'employee_replaced');
      expect(response.json().errorCode).toBe('CONFLICT');
      expect(ctx.addSession).not.toHaveBeenCalled();
    });

    it('treats a header whose session cannot be found as no one, never as the owner', async () => {
      const abe = await hire();
      const response = await app.inject({
        method: 'POST',
        url: '/api/sessions',
        headers: { 'x-reverie-parent-session': 'test-session-1' },
        payload: { workingDir: directory, mode: 'opencode', employeeId: abe.id, parentSessionId: 'zzz' },
      });
      expect(response.json().errorCode).toBe('FORBIDDEN');
      expect(ctx.cleanupSession).not.toHaveBeenCalled();
      expect(ctx.addSession).not.toHaveBeenCalled();
      expect(company.view().employees[0].sessionId).toBe('test-session-1');
    });

    it('stops the old session when the owner asks for the employee\'s own thread explicitly, and refuses an agent', async () => {
      const abe = await hire();
      // The employee's own session owns that conversation, so the resume guard lets the request through to the thread guard.
      (ctx.sessions.get('test-session-1') as unknown as { claudeSessionId: string }).claudeSessionId = 'ses_chosen';
      const agent = await spawn({ employeeId: abe.id, mode: 'opencode', openCodeConfig: { continueSession: 'ses_chosen' } });
      expect(agent.json().errorCode).toBe('FORBIDDEN');
      expect(ctx.addSession).not.toHaveBeenCalled();
      ctx.cleanupSession.mockImplementation(async (id: string) => void ctx.sessions.delete(id));
      const response = await owner({ employeeId: abe.id, mode: 'opencode', openCodeConfig: { continueSession: 'ses_chosen' } });
      expect(response.statusCode).toBe(200);
      expect(ctx.cleanupSession).toHaveBeenCalledWith('test-session-1', true, 'employee_replaced');
    });

    it('resumes the old session\'s thread for an employee hired before threads were recorded', async () => {
      const abe = await company.hire({ name: 'Abe', icon: '🔭', position: 'Scientist', expertise: ['x'], sessionId: 'test-session-1', researchEnabled: false });
      expect(company.view().employees[0].threadId).toBeUndefined();
      ctx.store.getSession.mockImplementation((id: string) => (id === 'test-session-1' ? { openCodeConfig: { continueSession: 'ses_old' } } : undefined));
      ctx.cleanupSession.mockImplementation(async (id: string) => {
        ctx.sessions.delete(id);
        ctx.store.getSession.mockReturnValue(undefined);
      });
      const response = await owner({ employeeId: abe.id, mode: 'opencode' });
      expect(response.statusCode).toBe(200);
      expect(response.json().session.openCodeConfig?.continueSession).toBe('ses_old');
    });

    it('refuses any launch onto a thread another live session already runs', async () => {
      ctx.store.getSession.mockImplementation((id: string) => (id === 'test-session-1' ? { openCodeConfig: { continueSession: 'ses_busy' } } : undefined));
      const response = await owner({ mode: 'opencode', openCodeConfig: { continueSession: 'ses_busy' } });
      expect(response.json().errorCode).toBe('CONFLICT');
      expect(ctx.cleanupSession).not.toHaveBeenCalled();
      expect(ctx.addSession).not.toHaveBeenCalled();
    });

    it('holds a replacement while the old session is stopping past the preparation deadline', async () => {
      const abe = await hire();
      let release!: () => void;
      const gate = new Promise<void>((resolve) => (release = resolve));
      ctx.cleanupSession.mockImplementation(async (id: string) => {
        await gate;
        ctx.sessions.delete(id);
      });
      const first = owner({ employeeId: abe.id, mode: 'opencode' });
      await vi.waitFor(() => expect(ctx.cleanupSession).toHaveBeenCalled());
      const later = Date.now() + 121_000;
      const clock = vi.spyOn(Date, 'now').mockReturnValue(later);
      try {
        const second = await owner({ employeeId: abe.id, mode: 'opencode' });
        expect(second.json().errorCode).toBe('CONFLICT');
        expect(second.json().error).toContain('already being replaced');
      } finally {
        clock.mockRestore();
        release();
      }
      expect((await first).statusCode).toBe(200);
      expect(ctx.cleanupSession).toHaveBeenCalledTimes(1);
      expect(ctx.addSession).toHaveBeenCalledTimes(1);
    });

    it('reports an unconfirmed original stop and refuses another replacement', async () => {
      const abe = await hire();
      ctx.cleanupSession.mockRejectedValueOnce(new Error('stop acknowledgement was lost'));
      const failed = await owner({ employeeId: abe.id, mode: 'opencode' });
      expect(failed.json()).toMatchObject({
        errorCode: 'CONFLICT', recoveryRequired: true, sessionId: 'test-session-1', replacementClaim: 'held',
      });
      const retry = await owner({ employeeId: abe.id, mode: 'opencode' });
      expect(retry.json().error).toContain('already being replaced');
      expect(ctx.cleanupSession).toHaveBeenCalledTimes(1);
      expect(ctx.addSession).not.toHaveBeenCalled();
    });

    it('does not stop the old session when the request is refused later for another reason', async () => {
      const abe = await hire();
      const response = await app.inject({
        method: 'POST',
        url: '/api/quick-start',
        payload: { caseName: 'abe-restart', mode: 'opencode', employeeId: abe.id, customModel: { endpointId: 'missing', modelId: 'x' } },
      });
      expect(response.json().success).toBe(false);
      expect(ctx.cleanupSession).not.toHaveBeenCalled();
      expect(company.view().employees[0].sessionId).toBe('test-session-1');
    });

    it('removes the session it just started when the rebind fails, so no orphan keeps running', async () => {
      const abe = await hire();
      ctx.cleanupSession.mockImplementation(async (id: string) => void ctx.sessions.delete(id));
      vi.spyOn(company, 'completeSpawn').mockRejectedValue(new CompanyError('Session already bound', 409));
      const response = await owner({ employeeId: abe.id, mode: 'opencode' });
      expect(response.json().errorCode).toBe('CONFLICT');
      expect(response.json().recoveryRequired, response.body).toBeUndefined();
      const created = ctx.addSession.mock.calls[0][0];
      expect(ctx.cleanupSession).toHaveBeenCalledWith(created.id, true, 'spawn_failed',
        {session: created, owner: created.owner});
      expect(ctx.cleanupSession.mock.calls.find(call => call[0] === created.id)?.[3]?.session).toBe(created);
      expect(ctx.sessions.has(created.id)).toBe(false);
      expect(company.view().employees[0]).toMatchObject({id: abe.id, sessionId: 'test-session-1'});
    });

    it('does the same on quick-start', async () => {
      useOwnedLaunchMux();
      const abe = await hire();
      ctx.cleanupSession.mockImplementation(async (id: string) => void ctx.sessions.delete(id));
      vi.spyOn(company, 'completeSpawn').mockRejectedValue(new CompanyError('Session already bound', 409));
      const response = await app.inject({
        method: 'POST',
        url: '/api/quick-start',
        payload: { caseName: 'abe-restart', mode: 'opencode', employeeId: abe.id },
      });
      expect(response.json().success).toBe(false);
      expect(response.json().recoveryRequired, response.body).toBeUndefined();
      const created = ctx.addSession.mock.calls[0][0];
      expect(ctx.cleanupSession).toHaveBeenCalledWith(created.id, true, 'quick_start_error',
        {session: created, owner: created.owner});
      expect(ctx.cleanupSession.mock.calls.find(call => call[0] === created.id)?.[3]?.session).toBe(created);
      expect(ctx.sessions.has(created.id)).toBe(false);
      expect(company.view().employees[0]).toMatchObject({id: abe.id, sessionId: 'test-session-1'});
    });
  });

  it('refuses an unauthorized explicit channel before creating any session', async () => {
    const room = rooms.create('Private', undefined);
    const response = await spawn({ channelId: room.id });
    expect(response.json().success).toBe(false);
    expect(ctx.addSession).not.toHaveBeenCalled();
    expect(room.members).toHaveLength(0);
  });

  it('refuses invalid avatars, leaves shell session naming untouched and preserves explicit empty names', async () => {
    expect((await spawn({ icon: 'unbounded avatar' })).json().success).toBe(false);
    const shell = await spawn({ mode: 'shell', name: 'My shell' });
    expect(shell.json().session.name).toBe('My shell');
    expect(shell.json().identity).toBeUndefined();
    const empty = await spawn({ name: '' });
    expect(empty.json().identity.name).toBe('');
  });

  it('applies the same identity/channel workflow to the actual quick-start CLI spawn path', async () => {
    useOwnedLaunchMux();
    const room = rooms.create('Engineering', undefined);
    rooms.addMember(room.id, 'test-session-1');
    const response = await app.inject({
      method: 'POST',
      url: '/api/quick-start',
      headers: { 'x-reverie-parent-session': 'test-session-1' },
      payload: { caseName: 'company-worker', mode: 'claude' },
    });
    expect(response.statusCode).toBe(200);
    expect(response.json().success, response.body).not.toBe(false);
    const { sessionId, identity } = response.json();
    expect(sessionId).toBeTruthy();
    expect(ctx.sessions.get(sessionId)?.name).toBe(identity.name);
    expect(identity.name).toMatch(/^Agent [a-f0-9]{8}$/);
    expect(room.members.find((m) => m.sessionId === sessionId)?.icon).toBe(identity.icon);
    const chosen = await app.inject({
      method: 'POST',
      url: '/api/quick-start',
      headers: { 'x-reverie-parent-session': 'test-session-1' },
      payload: { caseName: 'company-worker2', mode: 'claude', sessionName: 'Taylor', icon: '🎨', chatroomId: room.id },
    });
    expect(chosen.json().identity).toEqual({ name: 'Taylor', icon: '🎨', channelId: room.id });
    expect(ctx.sessions.get(chosen.json().sessionId)?.name).toBe('Taylor');
  });

  it('rejects an unauthorized quick-start channel before any case or session is created', async () => {
    const room = rooms.create('Private', undefined);
    const response = await app.inject({
      method: 'POST',
      url: '/api/quick-start',
      headers: { 'x-reverie-parent-session': 'test-session-1' },
      payload: { caseName: 'never-created', chatroomId: room.id },
    });
    expect(response.json().success).toBe(false);
    expect(ctx.addSession).not.toHaveBeenCalled();
  });
  it.each(['create', 'quick-start'] as const)('preserves a declared custom thread codec and exclusive employee claim through actual %s construction', async path => {
    const mux = new TmuxManager(); ownedMuxes.push(mux);
    ctx.mux = mux as unknown as typeof ctx.mux;
    const custom = structuredClone(getCli('opencode')!);
    custom.id = 'custom-code' as typeof custom.id;
    mkdirSync(dirname(registryFilePath()), {recursive: true});
    writeFileSync(registryFilePath(), JSON.stringify({schemaVersion: 1, clis: {'custom-code': custom}}), {mode: 0o600});
    reloadCliRegistry();
    const employee = await company.hire({name: 'Codec worker', icon: '🔭', position: 'Engineer', expertise: ['x'], sessionId: 'test-session-1', researchEnabled: false});
    await company.setThread(employee.id, undefined, 'ses_codec_original');
    ctx.cleanupSession.mockImplementation(async (id: string) => void ctx.sessions.delete(id));
    const response = path === 'create'
      ? await owner({employeeId: employee.id, mode: 'custom-code'})
      : await app.inject({method: 'POST', url: '/api/quick-start', payload: {caseName: 'custom-code-replacement', employeeId: employee.id, mode: 'custom-code'}});
    expect(response.json().success, response.body).not.toBe(false);
    const sid = response.json().sessionId ?? response.json().session.id;
    const session = ctx.sessions.get(sid)! as unknown as Session; ownedLaunches.push(session);
    expect(session.toState().openCodeConfig?.continueSession).toBe('ses_codec_original');
    expect(ctx.cleanupSession).toHaveBeenCalledWith('test-session-1', true, 'employee_replaced');
    expect(company.view().employees[0]).toMatchObject({id: employee.id, sessionId: sid});
    ctx.store.getSession.mockImplementation((id: string) => id === sid ? session.toState() : undefined);
    const duplicate = await owner({mode: 'custom-code', openCodeConfig: {continueSession: 'ses_codec_original'}});
    expect(duplicate.json().errorCode).toBe('CONFLICT');
    expect(ctx.addSession).toHaveBeenCalledTimes(1);
  });

  it.each(['create', 'quick-start'] as const)('rejects an incompatible custom legacy codec before any stop or construction on %s', async path => {
    const custom = structuredClone(getCli('opencode')!);
    custom.id = 'custom-incompatible' as typeof custom.id;
    delete custom.launch.threadStateProfile; delete custom.capabilities.rebootRestore;
    custom.launch.legacyConfigAliases = {...custom.launch.legacyConfigAliases, resumeId: 'otherThread'};
    mkdirSync(dirname(registryFilePath()), {recursive: true});
    writeFileSync(registryFilePath(), JSON.stringify({schemaVersion: 1, clis: {'custom-incompatible': custom}}), {mode: 0o600});
    reloadCliRegistry();
    expect(getCli('custom-incompatible')).toBeDefined();
    const employee = await company.hire({name: 'Kept worker', icon: '🔭', position: 'Engineer', expertise: ['x'], sessionId: 'test-session-1', researchEnabled: false});
    const response = path === 'create'
      ? await owner({employeeId: employee.id, mode: 'custom-incompatible'})
      : await app.inject({method: 'POST', url: '/api/quick-start', payload: {caseName: 'incompatible-codec', employeeId: employee.id, mode: 'custom-incompatible'}});
    expect(response.json()).toMatchObject({success: false, errorCode: 'INVALID_INPUT'});
    expect(ctx.cleanupSession).not.toHaveBeenCalled(); expect(ctx.addSession).not.toHaveBeenCalled();
    expect(company.view().employees[0]).toMatchObject({id: employee.id, sessionId: 'test-session-1'});
  });


  it.each([
    ["create", "launch"],
    ["create", "env"],
    ["create", "cosmetic"],
    ["quick-start", "launch"],
    ["quick-start", "env"],
    ["quick-start", "cosmetic"],
  ] as const)(
    "revalidates original launch semantics after awaited config before any employee stop on %s (%s)",
    async (path, change) => {
      const original = structuredClone(getCli("opencode")!);
      original.id = "custom-code" as typeof original.id;
      mkdirSync(dirname(registryFilePath()), { recursive: true });
      const publish = (entry: typeof original) => {
        writeFileSync(
          registryFilePath(),
          JSON.stringify({ schemaVersion: 1, clis: { "custom-code": entry } }),
          { mode: 0o600 },
        );
        reloadCliRegistry();
      };
      publish(original);
      const mux = new TmuxManager();
      ownedMuxes.push(mux);
      ctx.mux = mux as unknown as typeof ctx.mux;
      const create = vi.spyOn(mux, "createSession");
      const employee = await company.hire({
        name: `Guard ${change}`,
        icon: "🔭",
        position: "Engineer",
        expertise: ["x"],
        sessionId: "test-session-1",
        researchEnabled: false,
      });
      await company.setThread(employee.id, undefined, `ses_guard_${change}`);
      let entered!: () => void, release!: () => void;
      const waiting = new Promise<void>((resolve) => {
        entered = resolve;
      });
      const resumed = new Promise<void>((resolve) => {
        release = resolve;
      });
      ctx.getGlobalNiceConfig.mockImplementationOnce(async () => {
        entered();
        await resumed;
        return undefined;
      });
      ctx.cleanupSession.mockImplementation(
        async (id: string) => void ctx.sessions.delete(id),
      );
      const pending =
        path === "create"
          ? owner({ employeeId: employee.id, mode: "custom-code" })
          : app.inject({
              method: "POST",
              url: "/api/quick-start",
              payload: {
                caseName: `protocol-${change}`,
                employeeId: employee.id,
                mode: "custom-code",
              },
            });
      // Inject is lazy until awaited; start the actual request before waiting on its config callback.
      const responsePending = Promise.resolve(pending);
      await waiting;
      const changed = structuredClone(original);
      if (change === "launch")
        changed.launch.variants[0].args.push({ lit: "--changed-protocol" });
      else if (change === "env")
        changed.env.exports.push({ name: "CODEC_GUARD_TEST", value: "changed" });
      else changed.label = "Cosmetic only";
      publish(changed);
      release();
      const response = await responsePending;
      if (change === "cosmetic") {
        expect(response.json().success, response.body).not.toBe(false);
        const sid = response.json().sessionId ?? response.json().session.id;
        ownedLaunches.push(ctx.sessions.get(sid)! as unknown as Session);
        expect(ctx.cleanupSession).toHaveBeenCalledOnce();
        expect(ctx.addSession).toHaveBeenCalledOnce();
      } else {
        expect(response.json()).toMatchObject({
          success: false,
          errorCode: "CONFLICT",
        });
        expect(ctx.cleanupSession).not.toHaveBeenCalled();
        expect(ctx.addSession).not.toHaveBeenCalled();
        expect(create).not.toHaveBeenCalled();
        expect(
          company.view().employees.find((row) => row.id === employee.id),
        ).toMatchObject({ sessionId: "test-session-1" });
      }
      ctx.cleanupSession.mockClear();
      ctx.addSession.mockClear();
    },
  );

});
