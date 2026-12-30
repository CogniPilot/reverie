import { trustedFixtureOwner } from '../helpers/trusted-owner-fixture.js';
/**
 * POST /api/sessions/:id/mode: the owner switches a pinned session's CLI and the pane restarts IN PLACE.
 * Owner only, pinned only, local only, an enabled registry CLI only, never while busy or mid-switch.
 * The audit line comes first; a failed restart puts the old mode back on the session and the mux record;
 * processes of the old command that outlive the restart are reported and never signalled.
 */
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

const log = vi.fn();
vi.mock('../../src/session-lifecycle-log.js', async (orig) => {
  const actual = await orig<typeof import('../../src/session-lifecycle-log.js')>();
  return { ...actual, getLifecycleLog: () => ({ log, query: async () => [] }) };
});
/** The terminal owner's reads of the old pane tree and of which of it outlived the restart. */
const tree = { snapshot: vi.fn(() => [] as { pid: number; startTime: number }[]), left: vi.fn(() => [] as { pid: number; startTime: number }[]) };
const disabled = new Set<string>();
vi.mock('../../src/config/cli-registry/registry.js', async (orig) => {
  const actual = await orig<typeof import('../../src/config/cli-registry/registry.js')>();
  return {
    ...actual,
    getCli: (id: string) => {
      const e = actual.getCli(id);
      return e && disabled.has(id) ? { ...e, enabled: false } : e;
    },
  };
});

import { createRouteTestHarness, type RouteTestHarness } from './_route-test-utils.js';
import { registerSessionRoutes } from '../../src/web/routes/session-routes.js';
import { LiveSessionMap } from '../../src/rust-front/live-session-map.js';

const url = '/api/sessions/test-session-1/mode';

describe('POST /api/sessions/:id/mode', () => {
  let h: RouteTestHarness;
  let muxPid: number;

  beforeEach(async () => {
    log.mockClear();
    tree.snapshot.mockReset().mockReturnValue([{ pid: 100, startTime: 7 }, { pid: 101, startTime: 8 }]);
    tree.left.mockReset().mockReturnValue([]);
    disabled.clear();
    h = await createRouteTestHarness((app, ctx) => registerSessionRoutes(app, ctx, { verifiedOwner: trustedFixtureOwner }), {
      nativeSessions: new LiveSessionMap(),
    });
    Object.assign(h.ctx.mux, {
      paneTree: async (pid: number) => tree.snapshot(pid as never),
      survivors: async (t: unknown) => tree.left(t as never),
    });
    h.ctx._session.mode = 'opencode';
    h.ctx._session.pinned = true;
    muxPid = 100;
    const record = { sessionId: h.ctx._session.id, get pid() { return muxPid; } };
    (h.ctx.mux.getSession as ReturnType<typeof vi.fn>).mockReturnValue(record);
    h.ctx._session.restartCli.mockImplementation(async () => {
      muxPid = 200;
      return true;
    });
  });

  afterEach(async () => {
    await h.app.close();
  });

  const post = (payload: unknown, headers: Record<string, string> = {}) =>
    h.app.inject({ method: 'POST', url, payload: payload as never, headers });
  const untouched = () => {
    expect(h.ctx._session.mode).toBe('opencode');
    expect(h.ctx._session.restartCli).not.toHaveBeenCalled();
    expect(h.ctx.mux.updateSessionMode).not.toHaveBeenCalled();
    expect(log).not.toHaveBeenCalled();
  };

  it('switches, restarts the pane in place once, persists, and audits before and after', async () => {
    const res = await post({ mode: 'claude' });
    expect(res.statusCode).toBe(200);
    expect(res.json().data).toEqual({ from: 'opencode', to: 'claude', oldPid: 100, newPid: 200, survivors: [] });
    expect(h.ctx._session.mode).toBe('claude');
    expect(h.ctx.mux.updateSessionMode).toHaveBeenCalledWith('test-session-1', 'claude');
    expect(h.ctx._session.restartCli).toHaveBeenCalledTimes(1);
    expect(h.ctx.mux.killSession).not.toHaveBeenCalled();
    expect(h.ctx.persistSessionState).toHaveBeenCalled();
    expect(tree.snapshot).toHaveBeenCalledWith(100);
    expect(log.mock.calls.map((c) => c[0].reason)).toEqual(['requested', 'switched']);
    expect(log.mock.calls[0][0]).toMatchObject({ event: 'mode_set', mode: 'opencode', extra: { from: 'opencode', to: 'claude', by: 'owner', oldPid: 100 } });
    // The audit line is written before anything changes.
    expect(log.mock.invocationCallOrder[0]).toBeLessThan(h.ctx._session.publishModeSelection.mock.invocationCallOrder[0]);
    expect(log.mock.calls[1][0]).toMatchObject({ mode: 'claude', extra: { newPid: 200, survivors: [] } });
  });

  it('switches back the same way', async () => {
    await post({ mode: 'claude' });
    const res = await post({ mode: 'opencode' });
    expect(res.statusCode).toBe(200);
    expect(res.json().data).toMatchObject({ from: 'claude', to: 'opencode' });
    expect(h.ctx._session.mode).toBe('opencode');
  });

  it('refuses an agent caller, whoever it is, and changes nothing', async () => {
    for (const who of ['test-session-1', 'someone-else', '']) {
      expect((await post({ mode: 'claude' }, { 'x-reverie-parent-session': who })).statusCode, who).toBe(403);
    }
    untouched();
  });

  it('refuses a malformed body', async () => {
    for (const body of [{}, { mode: '' }, { mode: 'Claude' }, { mode: '../x' }, { mode: '-x' }, { mode: 'a'.repeat(65) },
      { mode: 42 }, { mode: 'claude', force: true }]) {
      expect((await post(body)).statusCode, JSON.stringify(body)).toBe(400);
    }
    untouched();
  });

  it('refuses an unpinned, remote, Docker or busy session, the same mode, and an unknown or disabled CLI', async () => {
    h.ctx._session.pinned = false;
    expect((await post({ mode: 'claude' })).statusCode).toBe(409);
    h.ctx._session.pinned = true;
    h.ctx._session.remote = { host: 'x' };
    expect((await post({ mode: 'claude' })).statusCode).toBe(400);
    h.ctx._session.remote = undefined;
    h.ctx._session.docker = { image: 'x' };
    expect((await post({ mode: 'claude' })).statusCode).toBe(400);
    h.ctx._session.docker = undefined;
    expect((await post({ mode: 'opencode' })).statusCode).toBe(400);
    expect((await post({ mode: 'no-such-cli' })).statusCode).toBe(400);
    disabled.add('claude');
    expect((await post({ mode: 'claude' })).statusCode).toBe(400);
    disabled.clear();
    h.ctx._session.isBusy.mockReturnValue(true);
    expect((await post({ mode: 'claude' })).statusCode).toBe(409);
    untouched();
  });

  it('refuses a session without a pane record', async () => {
    (h.ctx.mux.getSession as ReturnType<typeof vi.fn>).mockImplementation(() => null);
    expect((await post({ mode: 'claude' })).statusCode).toBe(409);
    untouched();
  });

  it('refuses to switch after the original registration was removed and reinserted during pane inspection', async () => {
    tree.snapshot.mockImplementationOnce(() => {
      const original = h.ctx._session;
      h.ctx.sessions.delete(original.id);
      h.ctx.sessions.set(original.id, original);
      return [];
    });
    expect((await post({ mode: 'claude' })).statusCode).toBe(409);
    untouched();
  });

  it('does not publish a switched mode to a session reinserted during persistence', async () => {
    h.ctx.persistSessionState.mockImplementationOnce(() => {
      const session = h.ctx._session;
      h.ctx.sessions.delete(session.id);
      h.ctx.sessions.set(session.id, session);
    });
    expect((await post({ mode: 'claude' })).statusCode).toBe(409);
    expect(h.ctx._session.restartCli).toHaveBeenCalledOnce();
    expect(h.ctx.broadcast).not.toHaveBeenCalled();
    expect(tree.left).not.toHaveBeenCalled();
  });

  it('refuses an inspected mode that was replaced and selected again before dispatch', async () => {
    tree.snapshot.mockImplementationOnce(() => {
      h.ctx._session.setMode('shell');
      h.ctx._session.setMode('opencode');
      return [];
    });
    expect((await post({ mode: 'claude' })).statusCode).toBe(409);
    untouched();
  });

  it.each(['task', 'working', 'dialog', 'submit'])('leaves the pane alone when inspection finds new work (%s)', async kind => {
    tree.snapshot.mockImplementationOnce(() => {
      const session = h.ctx._session;
      if (kind === 'task') Object.assign(session, { runningTaskCount: 1 });
      if (kind === 'working') session.isWorking = true;
      if (kind === 'dialog') Object.assign(session, { paneDialog: { kind: 'permission' } });
      if (kind === 'submit') session.lastSubmitAt = Date.now();
      return [];
    });
    const res = await post({ mode: 'claude' });
    expect(res.statusCode, res.body).toBe(409);
    expect(res.json().errorCode).toBe('SESSION_BUSY');
    untouched();
  });

  it('checks the original pane registration even if its object and PID were reused', async () => {
    let registered = true;
    Object.assign(h.ctx.mux, { capturePaneRegistration: () => () => registered });
    tree.snapshot.mockImplementationOnce(() => { registered = false; return []; });
    expect((await post({ mode: 'claude' })).statusCode).toBe(409);
    untouched();
  });

  it('never starts the selected CLI when the mux refuses to record the switch', async () => {
    vi.mocked(h.ctx.mux.updateSessionMode).mockReturnValueOnce(false);
    const res = await post({ mode: 'claude' });
    expect(res.statusCode, res.body).toBe(409);
    expect(h.ctx._session.mode).toBe('opencode');
    expect(h.ctx._session.restartCli).not.toHaveBeenCalled();
    expect(tree.left).not.toHaveBeenCalled();
  });

  it('does not replace a different command which appeared during the mux update', async () => {
    vi.mocked(h.ctx.mux.updateSessionMode).mockImplementationOnce(() => { muxPid = 300; return true; });
    const res = await post({ mode: 'claude' });
    expect(h.ctx._session.restartCli).not.toHaveBeenCalled();
    expect(h.ctx.mux.updateSessionMode).toHaveBeenCalledOnce();
    expect(res.statusCode, res.body).toBe(409);
    expect(h.ctx.persistSessionState).not.toHaveBeenCalled();
  });

  it('does not publish a rollback after the restored mux mode triggers a new selection', async () => {
    h.ctx._session.restartCli.mockResolvedValue(false);
    vi.mocked(h.ctx.mux.updateSessionMode).mockReturnValueOnce(true).mockImplementationOnce(() => {
      h.ctx._session.setMode('shell');
      return true;
    });
    const res = await post({ mode: 'claude' });
    expect(h.ctx._session.mode).toBe('shell');
    expect(h.ctx.persistSessionState).not.toHaveBeenCalled();
    expect(h.ctx.broadcast).not.toHaveBeenCalled();
    expect(res.statusCode, res.body).toBe(409);
    expect(log.mock.calls.map(([entry]) => entry.reason)).toEqual(['requested']);
  });

  it('never reports success for a replacement command observed during survivor lookup', async () => {
    tree.left.mockImplementationOnce(() => { muxPid = 300; return []; });
    const res = await post({ mode: 'claude' });
    expect(res.statusCode, res.body).toBe(409);
    expect(h.ctx._session.restartCli).toHaveBeenCalledOnce();
    expect(log.mock.calls.map(([entry]) => entry.reason)).toEqual(['requested']);
  });

  it('refuses a source reselected by an observer after the switch was admitted', async () => {
    log.mockImplementationOnce(() => {
      h.ctx._session.setMode('shell');
      h.ctx._session.setMode('opencode');
    });
    expect((await post({ mode: 'claude' })).statusCode).toBe(409);
    expect(h.ctx._session.mode).toBe('opencode');
    expect(h.ctx._session.restartCli).not.toHaveBeenCalled();
    expect(h.ctx.mux.updateSessionMode).not.toHaveBeenCalled();
  });

  it('leaves a newly selected runtime in place when the old restart reports failure', async () => {
    h.ctx._session.restartCli.mockImplementation(async () => {
      h.ctx._session.setMode('shell');
      h.ctx._session.setMode('claude');
      return false;
    });
    expect((await post({ mode: 'claude' })).statusCode).toBe(409);
    expect(h.ctx._session.mode).toBe('claude');
    expect(h.ctx._session.publishModeSelection).not.toHaveBeenCalledWith('opencode');
    expect(h.ctx.mux.updateSessionMode).toHaveBeenCalledTimes(1);
    expect(h.ctx.persistSessionState).not.toHaveBeenCalled();
  });

  it('a restart that fails or throws puts the old mode back on the session and the mux record', async () => {
    for (const fail of [async () => false, async () => { throw new Error('tmux gone'); }]) {
      log.mockClear();
      (h.ctx.mux.updateSessionMode as ReturnType<typeof vi.fn>).mockClear();
      h.ctx._session.restartCli.mockImplementation(fail);
      const res = await post({ mode: 'claude' });
      expect(res.statusCode).toBe(500);
      expect(h.ctx._session.mode).toBe('opencode');
      expect((h.ctx.mux.updateSessionMode as ReturnType<typeof vi.fn>).mock.calls).toEqual([
        ['test-session-1', 'claude'],
        ['test-session-1', 'opencode'],
      ]);
      expect(log.mock.calls.map((c) => c[0].reason)).toEqual(['requested', 'restart_failed']);
    }
  });

  it('a second switch while one is running is refused', async () => {
    let release: (v: boolean) => void = () => {};
    h.ctx._session.restartCli.mockImplementation(() => new Promise<boolean>((r) => (release = r)));
    // inject() is lazy until awaited; Promise.resolve starts it now.
    const first = Promise.resolve(post({ mode: 'claude' }));
    await vi.waitFor(() => expect(h.ctx._session.restartCli).toHaveBeenCalled());
    const second = await post({ mode: 'shell' });
    expect(second.statusCode).toBe(409);
    release(true);
    expect((await first).statusCode).toBe(200);
    expect(h.ctx._session.restartCli).toHaveBeenCalledTimes(1);
    expect(h.ctx._session.mode).toBe('claude');
    // Released after the first finishes.
    h.ctx._session.restartCli.mockImplementation(async () => true);
    expect((await post({ mode: 'opencode' })).statusCode).toBe(200);
  });

  it('reports old processes that outlived the restart, and signals nothing', async () => {
    const kill = vi.spyOn(process, 'kill');
    tree.left.mockReturnValue([{ pid: 101, startTime: 8 }]);
    const res = await post({ mode: 'claude' });
    expect(res.statusCode).toBe(200);
    expect(res.json().data.survivors).toEqual([101]);
    expect(tree.left).toHaveBeenCalledWith([{ pid: 100, startTime: 7 }, { pid: 101, startTime: 8 }]);
    expect(log.mock.calls[1][0]).toMatchObject({ reason: 'switched_with_survivors', extra: { survivors: [101] } });
    expect(kill).not.toHaveBeenCalled();
    kill.mockRestore();
  });
});

describe('Session.setMode', () => {
  it('changes the mode for the next launch and keeps the OpenCode thread in the saved state', async () => {
    const { Session } = await vi.importActual<typeof import('../../src/session.js')>('../../src/session.js');
    const { nativeOpenCodeThread } = await import('../../src/reboot-restore.js');
    const s = new Session({ workingDir: '/tmp', mode: 'opencode', openCodeConfig: { continueSession: 'ses_kept00000' } } as ConstructorParameters<typeof Session>[0]);
    s.setMode('shell');
    expect(s.mode).toBe('shell');
    expect(s.toState().mode).toBe('shell');
    expect(s.toState().openCodeConfig).toEqual({ continueSession: 'ses_kept00000' });
    s.setMode('opencode');
    expect(nativeOpenCodeThread(s.toState())).toBe('ses_kept00000');
  });

  it('refuses an unknown CLI and keeps its mode', async () => {
    const { Session } = await vi.importActual<typeof import('../../src/session.js')>('../../src/session.js');
    const s = new Session({ workingDir: '/tmp', mode: 'opencode' } as ConstructorParameters<typeof Session>[0]);
    expect(() => s.setMode('no-such-cli' as never)).toThrow(/No CLI registry entry/);
    expect(s.mode).toBe('opencode');
  });
});

describe('Session.setMode and typed prompts', () => {
  it('follows the new CLI: a shell takes no prompts, a prompt CLI does', async () => {
    const { Session } = await vi.importActual<typeof import('../../src/session.js')>('../../src/session.js');
    const s = new Session({ workingDir: '/tmp', mode: 'opencode' } as ConstructorParameters<typeof Session>[0]);
    const seen: string[] = [];
    s.on('promptSubmitted', (p: string) => seen.push(p));
    s.trackUserInput('first\r');
    s.setMode('shell');
    s.trackUserInput('second\r');
    s.setMode('claude');
    s.trackUserInput('third\r');
    expect(seen).toEqual(['first', 'third']);
  });
});
