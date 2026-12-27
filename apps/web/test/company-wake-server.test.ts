import { describe, it, expect, vi } from 'vitest';
import { WebServer } from '../src/web/server.js';
import { LiveSessionMap, type LiveSessionCleanup } from '../src/rust-front/live-session-map.js';
import { SseEvent } from '../src/web/sse-events.js';
import { Session } from '../src/session.js';
import { StateStore } from '../src/state-store.js';
import type { TabLayoutService } from '../src/tab-layout-service.js';
import type { FastifyInstance } from 'fastify';

type CleanupServer = {
  app: FastifyInstance;
  sessions: LiveSessionMap;
  store: StateStore;
  companyService: {setDesiredRunning: (...args: unknown[]) => Promise<void>};
  tabLayouts: Pick<TabLayoutService, 'markRestorationComplete'> & {withOwner: (owner: string, task: () => Promise<void>) => Promise<void>};
  cleanupSession: (id: string, kill: boolean, reason: string, expected: {session: Session; owner: string | undefined}) => Promise<void>;
  _doCleanupSession: (...args: unknown[]) => Promise<void>;
  broadcast: (event: string, data: unknown) => void;
};

function serverFixture() {
  const runtime = new Session({ id: 'runtime', workingDir: '/synthetic-cleanup', mode: 'claude' });
  const markClosing = vi.spyOn(runtime, 'markClosing');
  const save = vi.fn(async () => {});
  const stop = vi.fn(async (_id: string, { claim }: { claim: LiveSessionCleanup }) => {
    claim.publish();
  });
  const server = Object.assign(Object.create(WebServer.prototype), {
    sessions: new LiveSessionMap().set('runtime', runtime),
    companyService: { setDesiredRunning: save },
    removeSessionWithLayout: stop,
    broadcast: vi.fn(),
  });
  return { server, save, stop, markClosing };
}
describe('company recovery server stop boundary', () => {
  it('durably commits intentional stop before any process termination', async () => {
    const f = serverFixture();
    const order: string[] = [];
    f.save.mockImplementation(async () => {
      order.push('saved');
    });
    f.stop.mockImplementation(async (_id, { claim }) => {
      order.push('terminated');
      claim.publish();
    });
    await f.server.cleanupSession('runtime', true);
    expect(order).toEqual(['saved', 'terminated']);
    expect(f.save).toHaveBeenCalledWith('runtime', false, expect.any(Function));
  });
  it('refuses process termination if the stop ledger cannot be committed', async () => {
    const f = serverFixture();
    f.save.mockRejectedValue(new Error('disk full'));
    await expect(f.server.cleanupSession('runtime', true)).rejects.toThrow('disk full');
    expect(f.stop).not.toHaveBeenCalled();
    expect(f.server.sessions.cleanupPending('runtime')).toBe(false);
    expect(f.markClosing).toHaveBeenLastCalledWith(false);
  });
  it('normal console shutdown preserves running intent for the next outer-supervisor start', async () => {
    const f = serverFixture();
    await f.server.cleanupSession('runtime', false);
    expect(f.save).not.toHaveBeenCalled();
    expect(f.stop).toHaveBeenCalledWith('runtime', expect.objectContaining({ claim: expect.any(Object) }));
  });
  it('does not stop a replacement installed while saving an ordinary deletion', async () => {
    const f = serverFixture();
    const successor = { markClosing: vi.fn() } as unknown as Session;
    f.save.mockImplementationOnce(async () => { f.server.sessions.set('runtime', successor); });
    await expect(f.server.cleanupSession('runtime', true)).rejects.toThrow(/original session changed/);
    expect(f.stop).not.toHaveBeenCalled();
    expect(f.server.sessions.get('runtime')).toBe(successor);
    expect(f.server.sessions.cleanupPending('runtime')).toBe(false);
  });
  it.each(['mode', 'stop'])('keeps a bulk deletion bound to the transport selected before an intervening %s', async change => {
    const f = serverFixture();
    const session = f.server.sessions.get('runtime') as Session;
    const later = f.server.captureSessionDeletion(session, 'bulk-delete');
    if (change === 'mode') {
      session.setMode('shell');
      session.setMode('claude');
    } else {
      await session.stop(false);
    }
    expect(await later()).toBe(false);
    expect(f.save).not.toHaveBeenCalled();
    expect(f.stop).not.toHaveBeenCalled();
    expect(f.markClosing).not.toHaveBeenCalled();
    expect(f.server.sessions.get('runtime')).toBe(session);
    expect(await f.server.captureSessionDeletion(session, 'delete')()).toBe(true);
  });

  it('rechecks the captured transport at the durable stop intent callback', async () => {
    const f = serverFixture();
    const session = f.server.sessions.get('runtime') as Session;
    const persist = vi.fn();
    f.server.companyService.setDesiredRunning = async (_id: string, _running: boolean, admitted: () => boolean) => {
      session.setMode('shell');
      session.setMode('claude');
      if (admitted()) persist();
    };
    const remove = f.server.captureSessionDeletion(session, 'delete');
    await expect(remove()).rejects.toThrow(/original session changed/);
    expect(persist).not.toHaveBeenCalled();
    expect(f.stop).not.toHaveBeenCalled();
    expect(f.server.sessions.cleanupPending(session.id)).toBe(false);
    expect(f.markClosing).toHaveBeenLastCalledWith(false);
  });

  it('consumes a refused employee selection without a stop and allows a new request', async () => {
    const f = serverFixture();
    const session = f.server.sessions.get('runtime');
    const remove = f.server.captureSessionDeletion(session, 'replace-employee');
    expect(await remove(() => false)).toBe(false);
    expect(await remove(() => true)).toBe(false);
    expect(f.save).not.toHaveBeenCalled();
    expect(f.stop).not.toHaveBeenCalled();
    expect(await f.server.captureSessionDeletion(session, 'replace-employee')(() => true)).toBe(true);
    expect(f.stop).toHaveBeenCalledOnce();
  });

  it('leaves the original registration available if a runtime change precedes the first native cleanup turn', async () => {
    const f = serverFixture();
    const session = f.server.sessions.get('runtime') as Session;
    const pending = f.server.cleanupSession(session.id, true);
    session.setMode('shell');
    session.setMode('claude');
    await expect(pending).rejects.toThrow(/original session changed/);
    expect(f.save).not.toHaveBeenCalled();
    expect(f.stop).not.toHaveBeenCalled();
    expect(f.server.sessions.get(session.id)).toBe(session);
    expect(f.server.sessions.cleanupPending(session.id)).toBe(false);
  });

  it('spends a deletion selection only on its original registration', async () => {
    const f = serverFixture();
    const session = f.server.sessions.get('runtime');
    const before = f.server.captureSessionDeletion(session, 'bulk-delete');
    f.server.sessions.delete('runtime');
    f.server.sessions.set('runtime', session);

    expect(await before()).toBe(false);
    expect(f.save).not.toHaveBeenCalled();
    expect(f.stop).not.toHaveBeenCalled();
    expect(f.server.sessions.get('runtime')).toBe(session);

    const current = f.server.captureSessionDeletion(session, 'delete');
    expect(await current()).toBe(true);
    expect(f.save).toHaveBeenCalledOnce();
    expect(f.stop).toHaveBeenCalledOnce();
    expect(f.server.sessions.has('runtime')).toBe(false);
  });
});

// Actual WebServer cleanup and owner-layout lock; no provider or CLI is started.
describe('candidate cleanup retains its original asynchronous subject', () => {
  it.each(['desired-state', 'layout-lock', 'transport-stop', 'layout-publish'] as const)('rejects a same-SID successor during %s', async (boundary) => {
    const { Session } = await import('../src/session.js');
    const { SINGLE_USER_LAYOUT_OWNER } = await import('../src/tab-layout-persistence.js');
    const server = new WebServer(0, false, true, '127.0.0.1') as unknown as CleanupServer;
    const original = new Session({ id: 'cleanup-original', workingDir: '/synthetic-cleanup', mode: 'claude' });
    const successor = new Session({ id: original.id, workingDir: '/synthetic-successor', mode: 'claude' });
    const oldStop = vi.spyOn(original, 'stop').mockResolvedValue();
    const newStop = vi.spyOn(successor, 'stop').mockResolvedValue();
    let entered!: () => void, release!: () => void;
    const waiting = new Promise<void>(resolve => { entered = resolve; });
    const held = new Promise<void>(resolve => { release = resolve; });
    server.sessions.set(original.id, original);
    let lock: Promise<void> | undefined;
    if (boundary === 'desired-state') {
      server.companyService = { setDesiredRunning: vi.fn(async () => { entered(); await held; }) };
    } else if (boundary === 'layout-lock') {
      server.companyService = { setDesiredRunning: vi.fn(async () => {}) };
      server.tabLayouts.markRestorationComplete();
      lock = server.tabLayouts.withOwner(SINGLE_USER_LAYOUT_OWNER, async () => { entered(); await held; });
      await waiting;
    } else {
      server.companyService = {setDesiredRunning: vi.fn(async () => {})};
      if (boundary === 'transport-stop') oldStop.mockImplementation(async () => {entered(); await held;});
      else {
        server.tabLayouts.markRestorationComplete();
        const cleanup = server._doCleanupSession.bind(server);
        vi.spyOn(server, '_doCleanupSession').mockImplementation(async (...args: unknown[]) => {
          const result = await cleanup(...args);
          server.sessions.set(original.id, successor);
          return result;
        });
      }
    }
    const layoutWrite = vi.spyOn(server.store, 'commitTabLayoutProjection');
    const deletion = vi.spyOn(server, 'broadcast');
    try {
      const cleaning = server.cleanupSession(original.id, true, 'spawn_failed', { session: original, owner: original.owner });
      if (boundary === 'desired-state' || boundary === 'transport-stop') await waiting;
      else if (boundary === 'layout-lock') await vi.waitFor(() => expect(server.sessions.cleanupPending(original.id)).toBe(true));
      if (boundary !== 'layout-publish') server.sessions.set(original.id, successor);
      release();
      await lock;
      await expect(cleaning).rejects.toThrow(/cleanup.*required/i);
      expect(server.sessions.get(original.id)).toBe(successor);
      expect(newStop).not.toHaveBeenCalled();
      expect(oldStop).toHaveBeenCalledTimes(boundary === 'transport-stop' || boundary === 'layout-publish' ? 1 : 0);
      expect(layoutWrite).not.toHaveBeenCalled();
      expect(deletion.mock.calls.filter(([event]: [string]) => event === SseEvent.SessionDeleted)).toHaveLength(0);
    } finally {
      release();
      await lock;
      server.sessions.clear();
      await server.app.close();
      vi.restoreAllMocks();
    }
  });

  it.each(['worker', 'worker-empty', 'unregistered-local'] as const)('refuses unproved %s stop authority before changing running intent or observers', async kind => {
    const { Session } = await import('../src/session.js');
    if (kind.startsWith('worker')) vi.stubEnv('REVERIE_WORKER_SOCKET', '/run/synthetic-worker.sock');
    const server = new WebServer(0, false, true, '127.0.0.1') as unknown as CleanupServer;
    const record = {sessionId: 'native-original', muxName: 'reverie-native', pid: 8001, createdAt: 1,
      workingDir: '/synthetic', mode: 'claude', attached: true};
    const mux = {getSession: () => kind === 'worker' ? record : undefined, killSession: vi.fn(), killSessionIfCurrent: vi.fn()};
    const original = new Session({id: record.sessionId, workingDir: record.workingDir, mode: 'claude',
      ...(kind === 'worker-empty' ? {} : {mux: mux as never, useMux: true, muxSession: record as never})});
    const save = vi.fn(); server.companyService = {setDesiredRunning: save};
    server.sessions.set(original.id, original);
    const stop = vi.spyOn(original, 'stop');
    try {
      await expect(server.cleanupSession(original.id, true, 'spawn_failed', {session: original, owner: undefined}))
        .rejects.toThrow(/original provider stop authority is unavailable/);
      expect(save).not.toHaveBeenCalled(); expect(stop).not.toHaveBeenCalled();
      expect(mux.killSession).not.toHaveBeenCalled(); expect(mux.killSessionIfCurrent).not.toHaveBeenCalled();
      expect(server.sessions.get(original.id)).toBe(original);
      expect(server.sessions.cleanupPending(original.id)).toBe(false);
    } finally {
      server.sessions.clear(); await server.app.close(); vi.unstubAllEnvs(); vi.restoreAllMocks();
      await original.stop(false);
    }
  });

  it.each([false, true])('retires a stopped local registration and its saved row (pinned=%s)', async (pinned) => {
    const { Session } = await import('../src/session.js');
    const server = new WebServer(0, false, true, '127.0.0.1') as unknown as CleanupServer;
    const original = new Session({id: `unstarted-original-${pinned}`, workingDir: '/synthetic', mode: 'claude'});
    if (pinned) original.setPinned(true);
    server.store.setSession(original.id, original.toState());
    const save = vi.fn(async () => {}); server.companyService = {setDesiredRunning: save};
    server.sessions.set(original.id, original);
    const stop = vi.spyOn(original, 'stop');
    try {
      await server.cleanupSession(original.id, true, 'spawn_failed', {session: original, owner: undefined});
      expect(save).toHaveBeenCalledOnce(); expect(stop).toHaveBeenCalledOnce();
      expect(server.sessions.has(original.id)).toBe(false);
      expect(server.sessions.cleanupPending(original.id)).toBe(false);
      const retired = server.store.getSession(original.id);
      if (pinned) expect(retired).toMatchObject({ pinned: true, status: 'stopped' });
      else expect(retired).toBeNull();
    } finally {
      server.store.removeSession(original.id);
      server.sessions.clear();
      await server.app.close();
      vi.restoreAllMocks();
    }
  });

  it('rejects a duplicate sampler and ignores disposal of a previous subscription', async () => {
    const server = new WebServer(0, false, true, '127.0.0.1') as unknown as CleanupServer;
    const start = () => server.store.startUsageSampling(server.sessions);
    const first = start();
    let next: (() => void) | undefined;
    try {
      expect(start).toThrow(/already active/);
      first();
      next = start();
      first();
      expect(start).toThrow(/already active/);
    } finally {
      first();
      next?.();
      await server.app.close();
    }
  });

  it.each(['replacement', 'lost reply'])('accounts for the retired session at publication despite %s', async (failure) => {
    const server = new WebServer(0, false, true, '127.0.0.1') as unknown as CleanupServer;
    const original = new Session({ id: 'usage-at-retirement', workingDir: '/synthetic', mode: 'claude' });
    const successor = new Session({ id: original.id, workingDir: '/successor', mode: 'claude' });
    const observe = (session: Session, tokens: number) =>
      (session as unknown as { parseTokensFromStatusLine(text: string): void }).parseTokensFromStatusLine(tokens + ' tokens');
    server.companyService = { setDesiredRunning: vi.fn(async () => { observe(original, 200); }) };
    server.sessions.set(original.id, original);
    observe(original, 100);
    observe(successor, 500);
    // Neither the cleanup caller nor a replacement projection supplies usage at deletion.
    vi.spyOn(original, 'registrationSource', 'get').mockReturnValue(successor.registrationSource);
    const store = server.store;
    store.setSession(original.id, original.toState());
    const before = store.getGlobalStats();
    const daily = store.getDailyStats().find(row => row.date === new Date().toISOString().slice(0, 10));
    const publish = store.publishSessionRetirement.bind(store);
    let published = false;
    vi.spyOn(store, 'publishSessionRetirement').mockImplementationOnce(claim => {
      published = publish(claim);
      if (failure === 'lost reply') throw new Error('lost retirement reply');
      server.sessions.set(original.id, successor);
      return published;
    });
    try {
      await expect(server.cleanupSession(original.id, true, 'spawn_failed', { session: original, owner: undefined }))
        .rejects.toThrow(failure === 'lost reply' ? /lost retirement reply/ : /original session changed/);
      expect(published).toBe(true);
      expect(server.sessions.get(original.id)).toBe(failure === 'replacement' ? successor : undefined);
      await store.saveNowAsync();
      for (const snapshot of [store, new StateStore()]) {
        expect(snapshot.getSession(original.id)).toBeNull();
        expect(snapshot.getGlobalStats()).toMatchObject({
          totalInputTokens: before.totalInputTokens + 120,
          totalOutputTokens: before.totalOutputTokens + 80,
        });
        expect(snapshot.getDailyStats()[0]).toMatchObject({
          inputTokens: (daily?.inputTokens ?? 0) + 120,
          outputTokens: (daily?.outputTokens ?? 0) + 80,
        });
      }
      expect(original.pendingDailyUsage ?? null).toBeNull();
      expect(successor.pendingDailyUsage).toEqual({ inputTokens: 300, outputTokens: 200 });
    } finally {
      store.removeSession(original.id);
      server.sessions.clear();
      await server.app.close();
      vi.restoreAllMocks();
    }
  });

  it('keeps the original registration and saved row if retirement fails during native removal', async () => {
    const server = new WebServer(0, false, true, '127.0.0.1') as unknown as CleanupServer;
    const original = new Session({ id: 'retirement-failure', workingDir: '/synthetic', mode: 'claude' });
    const saved = original.toState();
    server.store.setSession(original.id, saved);
    server.sessions.set(original.id, original);
    server.companyService = { setDesiredRunning: vi.fn(async () => {}) };
    const refusal = new Error('synthetic retirement storage failure');
    vi.spyOn(server.store, 'publishSessionRetirement').mockImplementationOnce(() => { throw refusal; });
    const broadcast = vi.spyOn(server, 'broadcast');
    try {
      await expect(server.cleanupSession(original.id, true, 'spawn_failed', { session: original, owner: undefined }))
        .rejects.toBe(refusal);
      expect(server.sessions.get(original.id)).toBe(original);
      expect(server.sessions.cleanupPending(original.id)).toBe(false);
      expect(server.store.getSession(original.id)).toEqual(saved);
      expect(broadcast).not.toHaveBeenCalledWith(SseEvent.SessionDeleted, { id: original.id });
    } finally {
      server.store.removeSession(original.id);
      server.sessions.clear();
      await server.app.close();
      vi.restoreAllMocks();
    }
  });
});
