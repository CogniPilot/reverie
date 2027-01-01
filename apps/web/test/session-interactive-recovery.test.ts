import { acknowledgeMuxFixture } from './helpers/acknowledged-mux-fixture.js';
import { registeredMuxFixture } from './helpers/registered-mux-fixture.js';
import { randomUUID } from 'node:crypto';
import { trustedFixtureOwner } from './helpers/trusted-owner-fixture.js';
import { exitInteractiveClient, sessionTerminal } from './helpers/session-terminal.js';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { Session } from '../src/session.js';
import { REMOTE_SSH_SESSIONS_RETIRED, type RespawnPaneOptions, type TerminalMultiplexer } from '../src/mux-interface.js';
import { registerSessionRoutes } from '../src/web/routes/session-routes.js';
import { ApiErrorCode, httpStatusForErrorCode } from '../src/types.js';
import { createRouteTestHarness } from './routes/_route-test-utils.js';

const sessions: Session[] = [];
afterEach(async () => {
  // Fake attach clients have no OS process. Never signal a process or real tmux server.
  for (const session of sessions.splice(0)) await session.stop(false);
  vi.restoreAllMocks();
});

function fixture(extra: Record<string, unknown> = {}) {
  const registry = registeredMuxFixture({ sessionId: randomUUID(), muxName: 'reverie-aaaaaaaa',
    pid: 4241, workingDir: '/tmp', mode: 'opencode' });
  const mux = {
    ...registry,
    isAvailable: () => true,
    muxSessionExists: vi.fn(() => true),
    isPaneDead: vi.fn(() => true),
    respawnPane: vi.fn(async (options: RespawnPaneOptions) => {
      if (options.admitted && !options.admitted()) return null;
      await acknowledgeMuxFixture(options); // The synthetic successful launch boundary.
      return 4242 as number | null;
    }),
    clearPaneExit: vi.fn(),
  };
  const session = new Session({
    id: registry.subject.sessionId,
    workingDir: '/tmp', mode: 'opencode', useMux: true,
    mux: mux as unknown as TerminalMultiplexer,
    muxSession: registry.subject,
    openCodeConfig: { model: 'local/model', continueSession: 'ses_000000000000000000000001' },
    ...extra,
  });
  sessions.push(session);
  const attach = { pid: 999_999_999, kill: vi.fn() };
  Object.assign(session, { ptyProcess: attach, _pid: attach.pid });
  const terminal = sessionTerminal(session);
  terminal.bindClient('interactive', terminal.clientSlot!);
  return { session, mux, attach };
}

describe('interactive recovery with a retained attach client', () => {
  it('respawns a dead local pane in place with the stored thread, model and identity', async () => {
    const { session, mux, attach } = fixture();
    session.setPaneExit({ status: 137, at: 1000 });
    session.setOpenCodeThread('ses_000000000000000000000002');
    const before = session.toState();
    await session.startInteractive();
    expect(mux.respawnPane).toHaveBeenCalledOnce();
    expect(mux.respawnPane).toHaveBeenCalledWith(expect.objectContaining({
      sessionId: session.id, onlyIfDead: true,
      openCodeConfig: { model: 'local/model', continueSession: 'ses_000000000000000000000002' },
    }));
    expect(session.id).toBe(before.id);
    expect(session.pid).toBe(attach.pid);
    expect(attach.kill).not.toHaveBeenCalled();
    expect(session.paneExit).toBeUndefined();
    expect(mux.clearPaneExit).toHaveBeenCalledWith('reverie-aaaaaaaa');
    expect(session.paneLifecycleInFlight).toBe(false);
  });

  it('requires a current dead-pane observation rather than a cached exit or the attach pid', async () => {
    const { session, mux } = fixture();
    session.setPaneExit({ status: 137, at: 1000 });
    mux.isPaneDead.mockReturnValue(false);
    await expect(session.startInteractive()).rejects.toThrow('already has a running process');
    expect(mux.respawnPane).not.toHaveBeenCalled();
  });

  it('stops ordinary restart preparation when admission is withdrawn between provider effects', async () => {
    const { session, mux } = fixture();
    let allowed = true;
    vi.spyOn(session, 'applyFullAccessDefault').mockImplementation(async () => {
      allowed = false;
      return false;
    });
    const profile = vi.spyOn(
      session as unknown as { _prepareSelectedClaudeProfile(): Promise<void> },
      '_prepareSelectedClaudeProfile',
    );
    await expect(session.restartCli(() => true, () => allowed)).resolves.toBe(false);
    expect(profile).not.toHaveBeenCalled();
    expect(mux.respawnPane).not.toHaveBeenCalled();
    expect(session.paneLifecycleInFlight).toBe(false);
  });

  it('refuses an explicit restart when the registered pane cannot be read', async () => {
    const { session, mux } = fixture();
    const observe = vi.fn(async () => 'unknown' as const);
    Object.assign(mux, { observeStartupPane: observe });
    await expect(session.restartCli()).resolves.toBe(false);
    expect(observe).toHaveBeenCalledExactlyOnceWith(mux.subject.muxName);
    expect(mux.muxSessionExists).not.toHaveBeenCalled();
    expect(mux.respawnPane).not.toHaveBeenCalled();
  });

  it('refuses to restart a replacement installed during launch preparation', async () => {
    const { session, mux } = fixture();
    const replacement = { ...mux.subject, pid: 4243 };
    vi.spyOn(session, 'applyFullAccessDefault').mockImplementation(async () => {
      mux.sessions.set(session.id, replacement);
      Object.assign(session, { _muxSession: replacement });
      return [];
    });
    await expect(session.restartCli()).resolves.toBe(false);
    expect(mux.getSession(session.id)).toBe(replacement);
    expect(mux.respawnPane).not.toHaveBeenCalled();
    expect(mux.clearPaneExit).not.toHaveBeenCalled();
  });

  it.each([
    { useMux: false },
    { docker: { hostId: 'container-one', label: 'Container', containerName: 'test-container' } },
    { discoveredMuxSession: true },
  ])('does not reinterpret an unproven local CLI: %j', async (extra) => {
    const { session, mux } = fixture(extra);
    await expect(session.startInteractive()).rejects.toThrow('already has a running process');
    expect(mux.respawnPane).not.toHaveBeenCalled();
  });

  it('refuses to start an archived SSH session without changing its pane record', async () => {
    const { session, mux } = fixture({
      remote: { hostId: 'remote-one', label: 'Remote', host: 'remote.test', user: 'developer' },
    });
    await expect(session.startInteractive()).rejects.toThrow(REMOTE_SSH_SESSIONS_RETIRED);
    expect(mux.respawnPane).not.toHaveBeenCalled();
    expect(mux.clearPaneExit).not.toHaveBeenCalled();
  });

  it('preserves the exit breaker and the closing-session guard', async () => {
    const { session, mux } = fixture();
    for (let i = 0; i < 5; i++) exitInteractiveClient(session, 1, i);
    await expect(session.startInteractive()).rejects.toThrow('circuit breaker tripped');
    expect(mux.respawnPane).not.toHaveBeenCalled();
    session.resetRespawnBreaker(); session.markClosing(true);
    await expect(session.startInteractive()).rejects.toThrow('Session launch authorization changed');
    expect(mux.respawnPane).not.toHaveBeenCalled();
    session.markClosing(false);
  });

  it.each([false, true])('publishes the viewer detach only for its original pane (replaced: %s)', replaced => {
    const { session, mux, attach } = fixture();
    const setAttached = vi.fn();
    Object.assign(mux, {
      setAttached,
      capturePaneRegistration: (id: string, pane: typeof mux.subject) => () => mux.getSession(id) === pane,
    });
    let exit!: (event: { exitCode: number }) => void;
    Object.assign(attach, { onData: vi.fn(), onExit: (listen: typeof exit) => { exit = listen; } });
    (session as unknown as { _bindInteractivePty(binding: 'reconnect'): void })._bindInteractivePty('reconnect');
    if (replaced) mux.sessions.set(session.id, { ...mux.subject });

    const emit = vi.fn();
    session.on('exit', emit);
    exit({ exitCode: 7 });
    exit({ exitCode: 7 });
    expect(emit).toHaveBeenCalledExactlyOnceWith(7);
    if (replaced) expect(setAttached).not.toHaveBeenCalled();
    else expect(setAttached).toHaveBeenCalledExactlyOnceWith(session.id, false);
  });

  it('does not create a replacement session or clear its exit when the pane vanished or respawn failed', async () => {
    const { session, mux } = fixture();
    session.setPaneExit({ status: 137, at: 1000 });
    mux.muxSessionExists.mockReturnValue(false);
    await expect(session.startInteractive()).rejects.toThrow('could not be restarted');
    expect(mux.respawnPane).not.toHaveBeenCalled();
    mux.muxSessionExists.mockReturnValue(true); mux.respawnPane.mockResolvedValue(null);
    await expect(session.startInteractive()).rejects.toThrow('could not be restarted');
    expect(mux.respawnPane).toHaveBeenCalledOnce();
    expect(session.paneExit?.status).toBe(137);
    expect(mux.clearPaneExit).not.toHaveBeenCalled();
    expect(session.paneLifecycleInFlight).toBe(false);
  });

  it('refuses a concurrent interactive start while the first pane recovery is in flight', async () => {
    const { session, mux } = fixture();
    let release!: (pid: number) => Promise<void>;
    mux.respawnPane.mockImplementation(options => new Promise((resolve) => {
      release = async pid => {
        if (options.admitted && !options.admitted()) {resolve(null); return;}
        await acknowledgeMuxFixture(options);
        resolve(pid);
      };
    }));
    const first = session.startInteractive();
    await vi.waitFor(() => expect(mux.respawnPane).toHaveBeenCalledOnce());
    try {
      expect(session.paneLifecycleInFlight).toBe(true);
      await expect(session.startInteractive()).rejects.toThrow('Session launch is already in progress');
      expect(mux.respawnPane).toHaveBeenCalledOnce();
    } finally { await release(4242); await first; }
  });

  it('keeps ordinary restartCli forceful, while interactive recovery asks tmux to refuse a newly live pane', async () => {
    const { session, mux } = fixture();
    await session.restartCli();
    expect(mux.respawnPane.mock.calls[0][0].onlyIfDead).toBeUndefined();
    mux.respawnPane.mockClear();
    await session.startInteractive();
    expect(mux.respawnPane.mock.calls[0][0].onlyIfDead).toBe(true);
  });

  it('recovers through the real interactive route and persists the cleared pane exit', async () => {
    const { session, mux } = fixture();
    session.setPaneExit({ status: 137, at: 1000 });
    const { app, ctx } = await createRouteTestHarness((app, ctx) => {
      app.addHook('preSerialization', (_req, reply, payload: unknown, done) => {
        const body = payload as { success?: boolean; errorCode?: ApiErrorCode };
        if (body.success === false && body.errorCode) reply.code(httpStatusForErrorCode(body.errorCode));
        done(null, body.success === undefined ? { success: true, data: body } : body);
      });
      registerSessionRoutes(app, ctx, { ...({}), verifiedOwner: trustedFixtureOwner });
    });
    ctx.sessions.set(session.id, session as never);
    try {
      const response = await app.inject({ method: 'POST', url: `/api/sessions/${session.id}/interactive` });
      expect(response.statusCode).toBe(200);
      expect(response.json().success).toBe(true);
      expect(mux.respawnPane).toHaveBeenCalledOnce();
      expect(ctx.persistSessionState).toHaveBeenCalledWith(session);
      expect(session.toState().paneExit).toBeUndefined();
      expect(ctx.broadcast).toHaveBeenCalledWith('session:interactive', { id: session.id });
    } finally { await app.close(); }
  });
});
