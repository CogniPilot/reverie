/**
 * Reboot-restore route: what happens when a rebuild gets part-way and then fails.
 *
 * The other route test file deliberately uses workspaces that do not exist, so it
 * never reaches `new Session()`. This one mocks the `Session` module so the route
 * runs its whole construction path — `addSession`, `setupSessionListeners`,
 * prepares the saved session, starts it and then throws.
 *
 * The mock is the only way in. Driven against a real server, `startInteractive()`
 * does not throw for either obvious cause: the CLI resolver finds its binary by
 * absolute path rather than through PATH, and tmux falls back to another
 * directory rather than failing when it cannot enter the workspace. A mux-layer
 * failure is what is left, and it cannot be provoked from a test. Without the
 * mock this path would go unexercised, which is how the original version of this
 * route shipped a session leak the tests could not see.
 *
 * It also covers the session caps, because those too are only reachable once the
 * route is actually willing to build something.
 */
import { mkdirSync, mkdtempSync, renameSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { describe, it, expect, afterEach, vi, beforeEach } from 'vitest';
import Fastify, { type FastifyInstance } from 'fastify';
import fastifyCookie from '@fastify/cookie';

/** Set per test: whether the mocked `startInteractive()` rejects. */
let startShouldThrow = false;
let beforeDispatch: (() => void) | undefined;
let afterDispatch: ((session: { providerDispatchHeld: boolean }) => void) | undefined;
/** Ordering log, so a test can assert what ran before the pane spawned. */
const callOrder: string[] = [];

vi.mock('../../src/session.js', () => ({
  Session: class {
    id: string;
    mode: string;
    name?: string;
    workingDir: string;
    owner?: string;
    claudeSessionId: string | null = null;
    providerDispatchHeld = false;
    constructor(config: { id: string; mode?: string; name?: string; workingDir: string; owner?: string }) {
      this.id = config.id;
      this.mode = config.mode ?? 'claude';
      this.name = config.name;
      this.workingDir = config.workingDir;
      this.owner = config.owner;
    }
    async startInteractive(admitted?: () => boolean, mayDispatch?: () => boolean) {
      beforeDispatch?.();
      if (admitted?.() === false || mayDispatch?.() === false) throw new Error('Launch authorization changed');
      callOrder.push('startInteractive');
      afterDispatch?.(this);
      if (startShouldThrow) throw new Error('spawn claude ENOENT');
    }
    /** The mock route context projects a session through this on broadcast. */
    toState() {
      return { id: this.id, mode: this.mode, name: this.name, workingDir: this.workingDir, owner: this.owner };
    }
  },
}));

const { registerRebootRestoreRoutes } = await import('../../src/web/routes/reboot-restore-routes.js');
const { rebootRestoreRegistry } = await import('../../src/web/reboot-restore-registry.js');
const { installRouteErrorHandler } = await import('../../src/web/route-error-handler.js');
const { httpStatusForErrorCode } = await import('../../src/types.js');
const { SessionCapacityError } = await import('../../src/session-capacity.js');
const { createMockRebootRestoreContext } = await import('../mocks/index.js');
type ApiErrorCode = import('../../src/types.js').ApiErrorCode;
type RebootRestoreEntry = import('../../src/reboot-restore.js').RebootRestoreEntry;
type SessionState = import('../../src/types.js').SessionState;

/** A real directory, so the route's workspace checks pass and it reaches the build. */
const WORKSPACE = process.cwd();

function offerEntry(sessionId: string, owner?: string): RebootRestoreEntry {
  return {
    sessionId,
    name: `session ${sessionId}`,
    workingDir: WORKSPACE,
    owner,
    mode: 'claude',
    resumeConversationId: `conv-${sessionId}`,
    state: {
      id: sessionId,
      pid: null,
      status: 'idle',
      workingDir: WORKSPACE,
      currentTaskId: null,
      createdAt: 1_760_000_000_000,
      mode: 'claude',
      owner,
    } as SessionState,
  };
}

async function createHarness(ctx: ReturnType<typeof createMockRebootRestoreContext>): Promise<FastifyInstance> {
  const app = Fastify({ logger: false });
  await app.register(fastifyCookie);
  registerRebootRestoreRoutes(app, ctx as never, () => true);
  app.addHook('preSerialization', (req, reply, payload: unknown, done) => {
    if (!req.url.startsWith('/api')) return done(null, payload);
    if (payload === null || typeof payload !== 'object') return done(null, payload);
    const p = payload as { success?: unknown; errorCode?: unknown };
    if (p.success === false) {
      if (reply.statusCode === 200 && typeof p.errorCode === 'string') {
        reply.code(httpStatusForErrorCode(p.errorCode as ApiErrorCode));
      }
      return done(null, payload);
    }
    if (p.success === true) return done(null, payload);
    return done(null, { success: true, data: payload });
  });
  installRouteErrorHandler(app);
  await app.ready();
  return app;
}

beforeEach(() => {
  startShouldThrow = false;
  beforeDispatch = undefined;
  afterDispatch = undefined;
  callOrder.length = 0;
});

afterEach(() => {
  rebootRestoreRegistry.reset();
  vi.clearAllMocks();
});

describe('a rebuild that fails after the session is registered', () => {
  it('reports why it failed rather than blaming the workspace', async () => {
    startShouldThrow = true;
    rebootRestoreRegistry.set([offerEntry('a')]);
    const ctx = createMockRebootRestoreContext({ workspaceHooksEnabled: false });
    const app = await createHarness(ctx);

    const res = (await app.inject({ method: 'POST', url: '/api/reboot-restore/restore', payload: {} })).json().data;
    expect(res.restored).toEqual([]);
    // Not `workspace-missing`: the directory is there, the agent would not start.
    expect(res.skipped).toEqual([{ sessionId: 'a', reason: 'rebuild-failed' }]);
    await app.close();
  });

  it('does not leave a registered session with no pane behind it', async () => {
    startShouldThrow = true;
    rebootRestoreRegistry.set([offerEntry('a')]);
    const ctx = createMockRebootRestoreContext({ workspaceHooksEnabled: false });
    const app = await createHarness(ctx);

    await app.inject({ method: 'POST', url: '/api/reboot-restore/restore', payload: {} });
    // The session reached ctx.sessions via addSession; the route has to take it
    // back out, or the board shows a tab whose pane never existed.
    expect(ctx.discardPartiallyBuiltSession).toHaveBeenCalledWith('a');
    expect(ctx.sessions.has('a')).toBe(false);
    // NOT the user-initiated delete: that would bank this session's historical
    // tokens into the lifetime totals, demote a pinned record to `stopped`, and
    // delete the workspace's .reverie-uploads.
    expect(ctx.cleanupSession).not.toHaveBeenCalled();
    await app.close();
  });

  it('keeps the entry on offer, so the user can fix the PATH and click again', async () => {
    startShouldThrow = true;
    rebootRestoreRegistry.set([offerEntry('a')]);
    const ctx = createMockRebootRestoreContext({ workspaceHooksEnabled: false });
    const app = await createHarness(ctx);

    await app.inject({ method: 'POST', url: '/api/reboot-restore/restore', payload: {} });
    const left = (await app.inject({ method: 'GET', url: '/api/reboot-restore' })).json().data;
    expect(left.sessions.map((s: { id: string }) => s.id)).toEqual(['a']);
    await app.close();
  });

  it('keeps the offer when another registration briefly uses the original slot', async () => {
    rebootRestoreRegistry.set([offerEntry('a')]);
    const ctx = createMockRebootRestoreContext({ workspaceHooksEnabled: false });
    ctx.getClaudeModeConfig.mockImplementationOnce(async () => {
      ctx.sessions.set('a', { ...ctx._session, id: 'a' });
      ctx.sessions.delete('a');
      return {};
    });
    const app = await createHarness(ctx);
    try {
      const request = () => app.inject({ method: 'POST', url: '/api/reboot-restore/restore', payload: {} });
      expect((await request()).json().data.skipped).toEqual([{ sessionId: 'a', reason: 'rebuild-failed' }]);
      expect(ctx.addSession).not.toHaveBeenCalled();
      expect((await request()).json().data.restored).toMatchObject([{ id: 'a' }]);
      expect(ctx.addSession).toHaveBeenCalledOnce();
    } finally {
      await app.close();
    }
  });
});

describe('the original reboot workspace', () => {
  it.each(['file', 'configuration', 'listeners', 'dispatch'] as const)(
    'keeps the offer and starts nothing when the directory changes at %s',
    async (phase) => {
      const root = mkdtempSync(join(tmpdir(), 'restore-dir-'));
      const dir = join(root, 'workspace');
      const original = join(root, 'original');
      const entry = offerEntry('saved');
      entry.workingDir = dir;
      entry.state.workingDir = dir;
      const ctx = createMockRebootRestoreContext({ workspaceHooksEnabled: false });
      const app = await createHarness(ctx);
      try {
        mkdirSync(dir);
        rebootRestoreRegistry.set([entry]);
        const replace = () => {
          renameSync(dir, original);
          if (phase === 'file') writeFileSync(dir, 'regular file');
          else mkdirSync(dir);
        };
        if (phase === 'file') replace();
        else if (phase === 'configuration') {
          ctx.getClaudeModeConfig.mockImplementationOnce(async () => { replace(); return {}; });
        } else if (phase === 'listeners') {
          ctx.setupSessionListeners.mockImplementationOnce(async () => { replace(); });
        } else beforeDispatch = replace;
        const restore = () => app.inject({ method: 'POST', url: '/api/reboot-restore/restore', payload: {} });
        expect((await restore()).json().data).toEqual({
          restored: [],
          skipped: [{ sessionId: 'saved', reason: 'workspace-missing' }],
        });
        expect(callOrder).not.toContain('startInteractive');
        expect(ctx.sessions.has('saved')).toBe(false);
        expect(ctx.persistSessionStateNow).not.toHaveBeenCalled();
        if (phase === 'file' || phase === 'configuration') expect(ctx.addSession).not.toHaveBeenCalled();
        beforeDispatch = undefined;
        renameSync(dir, join(root, 'replacement'));
        renameSync(original, dir);
        expect((await restore()).json().data.restored).toMatchObject([{ id: 'saved' }]);
        expect(callOrder.filter(step => step === 'startInteractive')).toHaveLength(1);
      } finally {
        await app.close();
        rmSync(root, { recursive: true, force: true });
      }
    },
  );
});

describe('a conversation resumed while a restore is running', () => {
  it.each(['configuration', 'listeners', 'launch'] as const)(
    'protects the other pane when it opens during %s',
    async (phase) => {
      const entry = offerEntry('saved');
      rebootRestoreRegistry.set([entry]);
      const ctx = createMockRebootRestoreContext({ workspaceHooksEnabled: false });
      const resume = () => { ctx._session.claudeSessionId = entry.resumeConversationId; };
      if (phase === 'configuration') {
        ctx.getClaudeModeConfig.mockImplementationOnce(async () => { resume(); return {}; });
      } else if (phase === 'listeners') {
        ctx.setupSessionListeners.mockImplementationOnce(async () => { resume(); });
      } else {
        beforeDispatch = resume;
      }
      const app = await createHarness(ctx);
      try {
        const reply = await app.inject({ method: 'POST', url: '/api/reboot-restore/restore', payload: {} });
        expect(reply.json().data).toEqual({
          restored: [],
          skipped: [{ sessionId: entry.sessionId, reason: 'already-live' }],
        });
        expect(callOrder).not.toContain('startInteractive');
        expect(ctx.persistSessionState).not.toHaveBeenCalled();
        expect(ctx.persistSessionStateNow).not.toHaveBeenCalled();
        expect(ctx.cleanupSession).not.toHaveBeenCalled();
        expect(ctx.sessions.get(ctx._session.id)).toBe(ctx._session);
        expect(ctx.sessions.has(entry.sessionId)).toBe(false);
        if (phase === 'configuration') {
          expect(ctx.addSession).not.toHaveBeenCalled();
          expect(ctx.discardPartiallyBuiltSession).not.toHaveBeenCalled();
        } else {
          expect(ctx.discardPartiallyBuiltSession).toHaveBeenCalledWith(entry.sessionId);
        }
        expect(rebootRestoreRegistry.list(() => true)).toEqual([]);
      } finally {
        await app.close();
      }
    },
  );

  it('refuses dispatch and keeps the offer if the live observation fails', async () => {
    rebootRestoreRegistry.set([offerEntry('saved')]);
    const ctx = createMockRebootRestoreContext({ workspaceHooksEnabled: false });
    const app = await createHarness(ctx);
    try {
      beforeDispatch = () => {
        ctx.store.getSession.mockImplementationOnce(() => { throw new Error('Observation lost'); });
      };
      const request = () => app.inject({ method: 'POST', url: '/api/reboot-restore/restore', payload: {} });
      expect((await request()).json().data.skipped).toEqual([{ sessionId: 'saved', reason: 'rebuild-failed' }]);
      expect(callOrder).toEqual([]);
      expect(ctx.sessions.has('saved')).toBe(false);
      beforeDispatch = undefined;
      expect((await request()).json().data.restored).toMatchObject([{ id: 'saved' }]);
      expect(callOrder).toEqual(['startInteractive']);
    } finally {
      await app.close();
    }
  });

  it('keeps the exact registration it just published eligible to resume its own conversation', async () => {
    const entry = offerEntry('saved');
    rebootRestoreRegistry.set([entry]);
    const ctx = createMockRebootRestoreContext({ workspaceHooksEnabled: false });
    ctx.setupSessionListeners.mockImplementationOnce(async () => {
      ctx.sessions.get(entry.sessionId)!.claudeSessionId = entry.resumeConversationId;
    });
    const app = await createHarness(ctx);
    try {
      const reply = await app.inject({ method: 'POST', url: '/api/reboot-restore/restore', payload: {} });
      expect(reply.json().data.restored).toMatchObject([{ id: entry.sessionId }]);
      expect(callOrder).toEqual(['startInteractive']);
      expect(ctx.discardPartiallyBuiltSession).not.toHaveBeenCalled();
    } finally {
      await app.close();
    }
  });
});

describe('a provider whose start could not be confirmed', () => {
  it.each(['retained', 'write failed', 'replaced'] as const)(
    'preserves the original hold without attempting another launch (%s)',
    async (state) => {
      const entry = offerEntry('uncertain');
      rebootRestoreRegistry.set([entry]);
      const ctx = createMockRebootRestoreContext({ workspaceHooksEnabled: false });
      if (state === 'write failed') ctx.persistSessionStateNow.mockImplementationOnce(() => {
        throw new Error('Original provider status could not be saved');
      });
      const replacement = { ...ctx._session, id: entry.sessionId };
      let original: unknown;
      afterDispatch = session => {
        original = session;
        session.providerDispatchHeld = true;
        if (state === 'replaced') ctx.sessions.set(entry.sessionId, replacement);
        throw new Error('Provider reply lost');
      };
      const app = await createHarness(ctx);
      try {
        const restore = () => app.inject({ method: 'POST', url: '/api/reboot-restore/restore', payload: {} });
        const response = await restore();
        expect(response.statusCode).toBe(200);
        expect(response.json().data).toEqual({
          restored: [],
          skipped: [{ sessionId: entry.sessionId, reason: 'operation-unconfirmed' }],
        });
        expect(ctx.discardPartiallyBuiltSession).not.toHaveBeenCalled();
        expect(ctx.cleanupSession).not.toHaveBeenCalled();
        expect(ctx.sessions.get(entry.sessionId)).toBe(state === 'replaced' ? replacement : original);
        if (state === 'replaced') {
          expect(ctx.persistSessionStateNow).not.toHaveBeenCalled();
          expect(ctx.broadcast).not.toHaveBeenCalled();
        } else {
          expect(ctx.persistSessionStateNow).toHaveBeenCalledWith(original);
          expect(ctx.broadcast).toHaveBeenCalledOnce();
        }
        expect(rebootRestoreRegistry.list(() => true)).toEqual([]);
        expect((await restore()).json().data).toEqual({ restored: [], skipped: [] });
        expect(callOrder).toEqual(['startInteractive']);
      } finally {
        await app.close();
      }
    },
  );
});

describe('settling a reboot restore', () => {
  it.each(['history', 'save', 'announce', 'replacement'] as const)(
    'never discards or reoffers a started pane after a %s failure',
    async failure => {
      const entry = offerEntry('started');
      rebootRestoreRegistry.set([entry]);
      const ctx = createMockRebootRestoreContext({ workspaceHooksEnabled: false });
      const replacement = { ...ctx._session, id: entry.sessionId };
      let original: unknown;
      afterDispatch = session => {
        original = session;
        if (failure === 'replacement') ctx.sessions.set(entry.sessionId, replacement);
      };
      const fail = () => { throw new Error('Synthetic restore failure'); };
      if (failure === 'history') ctx.preparePersistedSessionRestore.mockReturnValueOnce({
        beforeSpawn: vi.fn(async () => {}), afterSpawn: vi.fn(fail),
      });
      if (failure === 'save') ctx.persistSessionStateNow.mockImplementationOnce(fail);
      if (failure === 'announce') ctx.broadcast.mockImplementationOnce(fail);
      const app = await createHarness(ctx);
      const request = () => app.inject({ method: 'POST', url: '/api/reboot-restore/restore', payload: {} });
      try {
        const { data } = (await request()).json();
        expect(callOrder).toEqual(['startInteractive']);
        expect(ctx.discardPartiallyBuiltSession).not.toHaveBeenCalled();
        expect(ctx.sessions.get(entry.sessionId)).toBe(failure === 'replacement' ? replacement : original);
        expect(ctx.persistSessionState).not.toHaveBeenCalled();
        expect(ctx.persistSessionStateNow).toHaveBeenCalledTimes(failure === 'save' || failure === 'announce' ? 1 : 0);
        if (failure === 'announce') {
          expect(data).toMatchObject({ restored: [{ id: entry.sessionId }], skipped: [] });
          expect(ctx.broadcast).toHaveBeenCalledOnce();
        } else {
          expect(data).toEqual({
            restored: [], skipped: [{ sessionId: entry.sessionId, reason: 'operation-unconfirmed' }],
          });
        }
        expect(rebootRestoreRegistry.list(() => true)).toEqual([]);
        expect((await request()).json().data).toEqual({ restored: [], skipped: [] });
        expect(callOrder).toEqual(['startInteractive']);
      } finally { await app.close(); }
    },
  );

  it('cleans the original registration if capacity is lost before launch', async () => {
    const entry = offerEntry('limited');
    rebootRestoreRegistry.set([entry]);
    const ctx = createMockRebootRestoreContext({ workspaceHooksEnabled: false });
    ctx.setupSessionListeners.mockRejectedValueOnce(new SessionCapacityError({
      atGlobalCap: true, atUserCap: false, globalLimit: 50,
    }));
    const app = await createHarness(ctx);
    try {
      const result = await app.inject({ method: 'POST', url: '/api/reboot-restore/restore', payload: {} });
      expect(result.json().data.skipped).toEqual([{ sessionId: entry.sessionId, reason: 'capacity-reached' }]);
      expect(ctx.discardPartiallyBuiltSession).toHaveBeenCalledWith(entry.sessionId);
      expect(ctx.sessions.has(entry.sessionId)).toBe(false);
      expect(rebootRestoreRegistry.list(() => true).map(row => row.sessionId)).toEqual([entry.sessionId]);
      expect(callOrder).toEqual([]);
    } finally { await app.close(); }
  });

  it('keeps an uncertain discard out of the next pass and restores the remaining entries', async () => {
    const first = offerEntry('unconfirmed');
    const second = offerEntry('next');
    rebootRestoreRegistry.set([first, second]);
    const ctx = createMockRebootRestoreContext({ workspaceHooksEnabled: false });
    ctx.setupSessionListeners.mockRejectedValueOnce(new Error('Listener failure'));
    ctx.discardPartiallyBuiltSession.mockRejectedValueOnce(new Error('Discard reply lost'));
    const app = await createHarness(ctx);
    try {
      const result = await app.inject({ method: 'POST', url: '/api/reboot-restore/restore', payload: {} });
      expect(result.json().data).toMatchObject({
        restored: [{ id: second.sessionId }],
        skipped: [{ sessionId: first.sessionId, reason: 'operation-unconfirmed' }],
      });
      expect(ctx.discardPartiallyBuiltSession).toHaveBeenCalledOnce();
      expect(rebootRestoreRegistry.list(() => true)).toEqual([]);
      expect(callOrder).toEqual(['startInteractive']);
    } finally { await app.close(); }
  });
});

describe('a rebuild that succeeds', () => {
  it('re-applies the persisted state before the record is written again', async () => {
    rebootRestoreRegistry.set([offerEntry('a')]);
    const ctx = createMockRebootRestoreContext({ workspaceHooksEnabled: false });
    const app = await createHarness(ctx);

    const res = (await app.inject({ method: 'POST', url: '/api/reboot-restore/restore', payload: {} })).json().data;
    expect(res.restored.map((s: { id: string }) => s.id)).toEqual(['a']);
    // A session built from a record carries none of the pin, token totals or
    // custom-model selection, so persisting it first would replace the fuller
    // record with the reduced one.
    expect(ctx.preparePersistedSessionRestore).toHaveBeenCalledOnce();
    const restore = ctx.preparePersistedSessionRestore.mock.results[0].value;
    const reapplyOrder = restore.afterSpawn.mock.invocationCallOrder[0];
    expect(ctx.persistSessionState).not.toHaveBeenCalled();
    expect(ctx.persistSessionStateNow).toHaveBeenCalledOnce();
    const persistOrder = ctx.persistSessionStateNow.mock.invocationCallOrder[0];
    expect(reapplyOrder).toBeLessThan(persistOrder);
    await app.close();
  });

  it('shapes the pane before it spawns, and restores the history after', async () => {
    rebootRestoreRegistry.set([offerEntry('a')]);
    const ctx = createMockRebootRestoreContext({ workspaceHooksEnabled: false });
    ctx.preparePersistedSessionRestore.mockImplementation(() => ({
      beforeSpawn: vi.fn(async () => { callOrder.push('reapply:before-spawn'); }),
      afterSpawn: vi.fn(() => { callOrder.push('reapply:after-spawn'); }),
    }));
    (ctx.setupSessionListeners as ReturnType<typeof vi.fn>).mockImplementation(async () => {
      callOrder.push('setupSessionListeners');
    });
    const app = await createHarness(ctx);

    await app.inject({ method: 'POST', url: '/api/reboot-restore/restore', payload: {} });
    // `setupSessionListeners()` READS the image-watcher flag that `before-spawn`
    // restores, so the phase has to precede it or the session comes back
    // reporting the watcher as on with nothing watching. The custom-model
    // environment has to reach the process, and the token totals must not land
    // on a session whose pane never started.
    expect(callOrder).toEqual([
      'reapply:before-spawn',
      'setupSessionListeners',
      'startInteractive',
      'reapply:after-spawn',
    ]);
    await app.close();
  });

  it('tells every other board about the rebuilt session', async () => {
    rebootRestoreRegistry.set([offerEntry('a')]);
    const ctx = createMockRebootRestoreContext({ workspaceHooksEnabled: false });
    const app = await createHarness(ctx);

    await app.inject({ method: 'POST', url: '/api/reboot-restore/restore', payload: {} });
    expect(ctx.broadcast).toHaveBeenCalledWith('session:created', expect.anything());
    await app.close();
  });

  it('spends the entry, so it is no longer on offer', async () => {
    rebootRestoreRegistry.set([offerEntry('a')]);
    const ctx = createMockRebootRestoreContext({ workspaceHooksEnabled: false });
    const app = await createHarness(ctx);

    await app.inject({ method: 'POST', url: '/api/reboot-restore/restore', payload: {} });
    const left = (await app.inject({ method: 'GET', url: '/api/reboot-restore' })).json().data;
    expect(left.sessions).toEqual([]);
    await app.close();
  });
});

describe('the session caps', () => {
  it('preserves a capacity refusal when the native driver reaches registration', async () => {
    rebootRestoreRegistry.set([offerEntry('a')]);
    const ctx = createMockRebootRestoreContext({ workspaceHooksEnabled: false });
    ctx.addSession.mockRejectedValueOnce(new SessionCapacityError({
      atGlobalCap: true, atUserCap: false, globalLimit: 50,
    }));
    const app = await createHarness(ctx);
    try {
      const response = await app.inject({ method: 'POST', url: '/api/reboot-restore/restore', payload: {} });
      expect(response.json().data).toEqual({ restored: [], skipped: [{ sessionId: 'a', reason: 'capacity-reached' }] });
      expect(ctx.setupSessionListeners).not.toHaveBeenCalled();
      expect(rebootRestoreRegistry.list(() => true).map(entry => entry.sessionId)).toEqual(['a']);
    } finally {
      await app.close();
    }
  });

  it('counts the sessions it is itself creating, not just the ones it started with', async () => {
    rebootRestoreRegistry.set([offerEntry('a'), offerEntry('b')]);
    const ctx = createMockRebootRestoreContext({ workspaceHooksEnabled: false });
    // One seat short of the documented maximum of 50, counting the session the
    // mock context seeds. A check that ran once before the loop would restore
    // BOTH entries; only a per-iteration check refuses the second.
    for (let i = 0; i < 48; i += 1) {
      ctx.sessions.set(`filler-${i}`, { id: `filler-${i}`, owner: undefined } as never);
    }
    const app = await createHarness(ctx);

    const res = (await app.inject({ method: 'POST', url: '/api/reboot-restore/restore', payload: {} })).json().data;
    expect(res.restored.map((s: { id: string }) => s.id)).toEqual(['a']);
    expect(res.skipped).toEqual([{ sessionId: 'b', reason: 'capacity-reached' }]);

    // Refused rather than lost: closing a session and clicking again works.
    const left = (await app.inject({ method: 'GET', url: '/api/reboot-restore' })).json().data;
    expect(left.sessions.map((s: { id: string }) => s.id)).toEqual(['b']);
    await app.close();
  });

  it('refuses every entry when the board is already at the cap', async () => {
    rebootRestoreRegistry.set([offerEntry('a'), offerEntry('b')]);
    const ctx = createMockRebootRestoreContext({ workspaceHooksEnabled: false });
    for (let i = 0; i < 50; i += 1) {
      ctx.sessions.set(`filler-${i}`, { id: `filler-${i}`, owner: undefined } as never);
    }
    const app = await createHarness(ctx);

    const res = (await app.inject({ method: 'POST', url: '/api/reboot-restore/restore', payload: {} })).json().data;
    expect(res.restored).toEqual([]);
    expect(res.skipped.map((s: { reason: string }) => s.reason)).toEqual(['capacity-reached', 'capacity-reached']);
    await app.close();
  });
});

describe('a failure before any entry is considered', () => {
  it('returns the whole plan rather than spending it', async () => {
    rebootRestoreRegistry.set([offerEntry('a'), offerEntry('b')]);
    const ctx = createMockRebootRestoreContext({ workspaceHooksEnabled: false });
    (ctx.getWorkspaceHooksEnabled as ReturnType<typeof vi.fn>).mockRejectedValue(new Error('settings unreadable'));
    const app = await createHarness(ctx);

    const res = await app.inject({ method: 'POST', url: '/api/reboot-restore/restore', payload: {} });
    expect(res.statusCode).toBeGreaterThanOrEqual(500);

    // The plan cannot be rebuilt once boot has pruned the records, so a throw
    // anywhere in the route has to hand the entries back.
    const left = (await app.inject({ method: 'GET', url: '/api/reboot-restore' })).json().data;
    expect(left.sessions.map((s: { id: string }) => s.id).sort()).toEqual(['a', 'b']);
    await app.close();
  });

  it('releases the single flight, so the next click is not refused', async () => {
    rebootRestoreRegistry.set([offerEntry('a')]);
    const ctx = createMockRebootRestoreContext({ workspaceHooksEnabled: false });
    (ctx.getWorkspaceHooksEnabled as ReturnType<typeof vi.fn>).mockRejectedValue(new Error('settings unreadable'));
    const app = await createHarness(ctx);

    await app.inject({ method: 'POST', url: '/api/reboot-restore/restore', payload: {} });
    const next = rebootRestoreRegistry.begin();
    expect(next).toBeDefined();
    next!.finish();
    await app.close();
  });
});

describe('a dismiss that lands while a restore is running', () => {
  it('wins when an admin is restoring the entries and their owner dismisses', async () => {
    const theirs = offerEntry('theirs', 'bob');
    rebootRestoreRegistry.set([theirs]);
    // An admin may spend another user's entries, so the caller doing the restore
    // and the owner of what is being restored are different people.
    const flight = rebootRestoreRegistry.begin('admin')!;
    const taken = flight.take(() => true);
    expect(taken.map((e) => e.sessionId)).toEqual(['theirs']);

    // Bob dismisses his own banner. Nothing of his is in the plan any more, and
    // the restore is running under a different name than his.
    rebootRestoreRegistry.clear((owner) => owner === 'bob');
    expect(flight.current('theirs')).toBe(false);
    flight.finish();

    expect(rebootRestoreRegistry.list(() => true)).toEqual([]);
  });

  it('wins when an admin dismisses everything mid-restore', async () => {
    rebootRestoreRegistry.set([offerEntry('theirs', 'bob')]);
    const flight = rebootRestoreRegistry.begin('admin')!;
    expect(flight.take(() => true)).toHaveLength(1);

    rebootRestoreRegistry.clear(() => true);
    flight.finish();

    expect(rebootRestoreRegistry.list(() => true)).toEqual([]);
  });

  it('wins, rather than being undone when the route hands its entries back', async () => {
    rebootRestoreRegistry.set([offerEntry('a')]);
    const ctx = createMockRebootRestoreContext({ workspaceHooksEnabled: false });
    // The user clicks Dismiss while the restore is between its take and its
    // return. Driven through the ROUTE, so removing the generation argument from
    // the route would make this fail.
    (ctx.getWorkspaceHooksEnabled as ReturnType<typeof vi.fn>).mockImplementation(async () => {
      rebootRestoreRegistry.clear(() => true);
      throw new Error('settings unreadable');
    });
    const app = await createHarness(ctx);

    await app.inject({ method: 'POST', url: '/api/reboot-restore/restore', payload: {} });

    const left = (await app.inject({ method: 'GET', url: '/api/reboot-restore' })).json().data;
    expect(left.sessions).toEqual([]);
    await app.close();
  });

  it('withdraws launch authority if an entry is dismissed during listener setup', async () => {
    rebootRestoreRegistry.set([offerEntry('a')]);
    const ctx = createMockRebootRestoreContext({ workspaceHooksEnabled: false });
    ctx.setupSessionListeners.mockImplementationOnce(async () => {
      expect(rebootRestoreRegistry.clear(() => true)).toBe(1);
    });
    const app = await createHarness(ctx);
    try {
      const response = await app.inject({ method: 'POST', url: '/api/reboot-restore/restore', payload: {} });
      expect(response.json().data.restored).toEqual([]);
      expect(callOrder).not.toContain('startInteractive');
      expect(ctx.discardPartiallyBuiltSession).toHaveBeenCalledWith('a');
      expect(rebootRestoreRegistry.list(() => true)).toEqual([]);
    } finally {
      await app.close();
    }
  });

  it('reaches an in-flight restore the dismisser can see, even once its entries are taken', async () => {
    const mine = offerEntry('mine', 'alice');
    rebootRestoreRegistry.set([mine]);
    const flight = rebootRestoreRegistry.begin('alice')!;
    const taken = flight.take((owner) => owner === 'alice');
    expect(taken).toHaveLength(1);

    // The plan is empty now, so the dismiss has nothing of Alice's left in the
    // plan; it has to reach the entry the restore is holding.
    rebootRestoreRegistry.clear((owner) => owner === 'alice');
    flight.finish();

    expect(rebootRestoreRegistry.list(() => true)).toEqual([]);
  });

  it('does not reach another owner, whose unspent entries still come back', async () => {
    const mine = offerEntry('mine', 'alice');
    const theirs = offerEntry('theirs', 'bob');
    rebootRestoreRegistry.set([mine, theirs]);

    // Bob is mid-restore, holding his own entry.
    const flight = rebootRestoreRegistry.begin('bob')!;
    const bobsTaken = flight.take((owner) => owner === 'bob');
    expect(bobsTaken.map((e) => e.sessionId)).toEqual(['theirs']);

    // Alice dismisses her own banner meanwhile.
    rebootRestoreRegistry.clear((owner) => owner === 'alice');

    // Bob's restore finishes and hands his entry back. Alice's dismiss covered
    // her entries, not his, so his offer survives.
    flight.finish();
    expect(rebootRestoreRegistry.list(() => true).map((e) => e.sessionId)).toEqual(['theirs']);
  });
});
