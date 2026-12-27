import { trustedFixtureOwner } from '../helpers/trusted-owner-fixture.js';
/**
 * @fileoverview Tests for system route handlers.
 *
 * Uses app.inject() — no real HTTP ports needed.
 * Port: N/A (app.inject doesn't open ports)
 *
 * Mocks: fs (promises + sync), subagentWatcher, imageWatcher,
 * session-lifecycle-log, and opencode-cli-resolver singletons.
 */

import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest';
import { createRouteTestHarness, type RouteTestHarness } from './_route-test-utils.js';
import { createMockSession } from '../mocks/index.js';
import { registerSystemRoutes } from '../../src/web/routes/system-routes.js';

// ── Mocks ──────────────────────────────────────────────────────────

vi.mock('../../src/disk-stats.js', () => ({
  getDiskStats: vi.fn(async () => ({ available: true, filesystems: [
    { labels: ['Company data', 'Workspace'], totalBytes: 1000, usedBytes: 800, availableBytes: 200, percentUsed: 80 },
  ] })),
}));

vi.mock('../../src/web/office-settings-file.js', () => import('../helpers/mock-office-settings-file.js'));

vi.mock('node:fs/promises', () => ({
  default: {
    readFile: vi.fn(async () => '{}'),
    writeFile: vi.fn(async () => undefined),
  },
}));

vi.mock('node:fs', async (importOriginal) => {
  const actual = await importOriginal<typeof import('node:fs')>();
  return {
    ...actual,
    existsSync: vi.fn(() => true),
    mkdirSync: vi.fn(),
    readdirSync: vi.fn(() => []),
  };
});

vi.mock('../../src/subagent-watcher.js', () => ({
  subagentWatcher: {
    getSubagents: vi.fn(() => []),
    getRecentSubagents: vi.fn(() => []),
    getSubagentsForSession: vi.fn(() => []),
    getSubagent: vi.fn(() => null),
    getTranscript: vi.fn(async () => []),
    formatTranscript: vi.fn(() => ''),
    killSubagent: vi.fn(async () => false),
    cleanupNow: vi.fn(() => 0),
    clearAll: vi.fn(() => 0),
    getStats: vi.fn(() => ({
      totalAgents: 0,
      activeAgents: 0,
      fileDebouncerCount: 0,
      dirWatcherCount: 0,
      idleTimerCount: 0,
    })),
    isRunning: vi.fn(() => true),
    start: vi.fn(),
    stop: vi.fn(),
  },
}));

vi.mock('../../src/image-watcher.js', () => ({
  imageWatcher: {
    isRunning: vi.fn(() => false),
    start: vi.fn(),
    stop: vi.fn(),
    watchSession: vi.fn(),
  },
}));

vi.mock('../../src/session-lifecycle-log.js', () => ({
  flushLifecycleLog: vi.fn(async () => {}),
  getLifecycleLog: vi.fn(() => ({
    log: vi.fn(),
    query: vi.fn(async () => []),
  })),
}));

vi.mock('../../src/utils/opencode-cli-resolver.js', () => ({
  isOpenCodeAvailable: vi.fn(() => false),
  resolveOpenCodeDir: vi.fn(() => null),
}));

vi.mock('../../src/utils/gemini-cli-resolver.js', () => ({
  isGeminiAvailable: vi.fn(() => false),
  resolveGeminiDir: vi.fn(() => null),
}));

vi.mock('../../src/utils/antigravity-cli-resolver.js', () => ({
  isAntigravityAvailable: vi.fn(() => false),
  resolveAntigravityDir: vi.fn(() => null),
}));

vi.mock('../../src/utils/pi-cli-resolver.js', () => ({
  isPiAvailable: vi.fn(() => false),
  resolvePiDir: vi.fn(() => null),
  getPiCliVersion: vi.fn(() => null),
}));

vi.mock('../../src/utils/grok-cli-resolver.js', () => ({
  isGrokAvailable: vi.fn(() => false),
  resolveGrokDir: vi.fn(() => null),
  getGrokCliVersion: vi.fn(() => null),
}));

import fs from 'node:fs/promises';
import { existsSync, readdirSync } from 'node:fs';
import { subagentWatcher } from '../../src/subagent-watcher.js';
import { getLifecycleLog } from '../../src/session-lifecycle-log.js';
import { isOpenCodeAvailable, resolveOpenCodeDir } from '../../src/utils/opencode-cli-resolver.js';
import { isGeminiAvailable, resolveGeminiDir } from '../../src/utils/gemini-cli-resolver.js';
import { isAntigravityAvailable, resolveAntigravityDir } from '../../src/utils/antigravity-cli-resolver.js';
import { isPiAvailable, resolvePiDir, getPiCliVersion } from '../../src/utils/pi-cli-resolver.js';
import { isGrokAvailable, resolveGrokDir, getGrokCliVersion } from '../../src/utils/grok-cli-resolver.js';

const mockedReadFile = vi.mocked(fs.readFile);
const mockedWriteFile = vi.mocked(fs.writeFile);
const mockedExistsSync = vi.mocked(existsSync);
const mockedReaddirSync = vi.mocked(readdirSync);
const mockedSubagentWatcher = vi.mocked(subagentWatcher);
const mockedGetLifecycleLog = vi.mocked(getLifecycleLog);
const mockedIsOpenCodeAvailable = vi.mocked(isOpenCodeAvailable);
const mockedResolveOpenCodeDir = vi.mocked(resolveOpenCodeDir);
const mockedIsGeminiAvailable = vi.mocked(isGeminiAvailable);
const mockedResolveGeminiDir = vi.mocked(resolveGeminiDir);
const mockedIsAntigravityAvailable = vi.mocked(isAntigravityAvailable);
const mockedResolveAntigravityDir = vi.mocked(resolveAntigravityDir);
const mockedIsPiAvailable = vi.mocked(isPiAvailable);
const mockedResolvePiDir = vi.mocked(resolvePiDir);
const mockedGetPiCliVersion = vi.mocked(getPiCliVersion);
const mockedIsGrokAvailable = vi.mocked(isGrokAvailable);
const mockedResolveGrokDir = vi.mocked(resolveGrokDir);
const mockedGetGrokCliVersion = vi.mocked(getGrokCliVersion);

describe('system-routes', () => {
  let harness: RouteTestHarness;

  beforeEach(async () => {
    harness = await createRouteTestHarness((app, ctx) => registerSystemRoutes(app, ctx, trustedFixtureOwner));
    vi.clearAllMocks();

    // Re-apply defaults after clearAllMocks
    mockedReadFile.mockRejectedValue(Object.assign(new Error('ENOENT'), { code: 'ENOENT' }));
    mockedWriteFile.mockResolvedValue(undefined);
    mockedExistsSync.mockReturnValue(true);
    mockedReaddirSync.mockReturnValue([]);
    mockedSubagentWatcher.getSubagents.mockReturnValue([]);
    mockedSubagentWatcher.getStats.mockReturnValue({
      totalAgents: 0,
      activeAgents: 0,
      fileDebouncerCount: 0,
      dirWatcherCount: 0,
      idleTimerCount: 0,
    } as never);
    mockedGetLifecycleLog.mockReturnValue({
      log: vi.fn(),
      query: vi.fn(async () => []),
    } as never);
    mockedIsOpenCodeAvailable.mockReturnValue(false);
    mockedResolveOpenCodeDir.mockReturnValue(null);
    mockedIsGeminiAvailable.mockReturnValue(false);
    mockedResolveGeminiDir.mockReturnValue(null);
  });

  afterEach(async () => {
    await harness.app.close();
  });

  // ========== GET /api/status ==========

  describe('GET /api/status', () => {
    it('returns server status', async () => {
      const res = await harness.app.inject({ method: 'GET', url: '/api/status' });
      expect(res.statusCode).toBe(200);
      expect(harness.ctx.getLightState).toHaveBeenCalled();
    });
  });

  // ========== GET /api/config ==========

  describe('GET /api/config', () => {
    it('returns config', async () => {
      const res = await harness.app.inject({ method: 'GET', url: '/api/config' });
      expect(res.statusCode).toBe(200);
      const body = JSON.parse(res.body);
      expect(body.config).toBeDefined();
    });
  });

  // ========== PUT /api/config ==========

  describe('PUT /api/config', () => {
    it('updates config with valid payload', async () => {
      const res = await harness.app.inject({
        method: 'PUT',
        url: '/api/config',
        payload: { maxConcurrentSessions: 10 },
      });
      expect(res.statusCode).toBe(200);
      const body = JSON.parse(res.body);
      expect(body.config).toBeDefined();
      expect(harness.ctx.store.commitConfig).toHaveBeenCalledWith({ maxConcurrentSessions: 10 });
      expect(harness.ctx.store.setConfig).not.toHaveBeenCalled();
    });

    it('rejects unknown config fields (strict schema)', async () => {
      const res = await harness.app.inject({
        method: 'PUT',
        url: '/api/config',
        payload: { unknownField: 'invalid' },
      });
      expect(res.statusCode).toBe(400);
      const body = JSON.parse(res.body);
      expect(body.success).toBe(false);
    });
  });

  it.each(['/api/stats', '/api/token-stats'])('restricts machine-wide totals on %s to admins', async (url) => {
    vi.stubEnv('REVERIE_MULTIUSER', '1');
    const ordinary = await createRouteTestHarness((app, ctx) => registerSystemRoutes(app, ctx, trustedFixtureOwner), {
      authUser: { username: 'ordinary', role: 'user' },
    });
    try {
      const res = await ordinary.app.inject({ method: 'GET', url });
      expect(res.statusCode).toBe(403);
      expect(ordinary.ctx.store.getAggregateStats).not.toHaveBeenCalled();
    } finally {
      await ordinary.app.close();
      vi.unstubAllEnvs();
    }
  });

  it('includes session IDs that coincide with inherited object properties', async () => {
    const current = harness.ctx.sessions.values().next().value!;
    harness.ctx.sessions.set('__proto__', current);
    const response = await harness.app.inject({ method: 'GET', url: '/api/stats' });
    expect(response.statusCode).toBe(200);
    const [tokens] = vi.mocked(harness.ctx.store.getAggregateStats).mock.calls[0]!;
    expect(Object.hasOwn(tokens, '__proto__')).toBe(true);
  });

  // ========== GET /api/stats ==========

  describe('GET /api/stats', () => {
    it('returns aggregate stats', async () => {
      const res = await harness.app.inject({ method: 'GET', url: '/api/stats' });
      expect(res.statusCode).toBe(200);
      const body = JSON.parse(res.body);
      expect(body.stats).toBeDefined();
    });
  });

  // ========== GET /api/token-stats ==========

  describe('GET /api/token-stats', () => {
    it('returns daily and aggregate token stats', async () => {
      const res = await harness.app.inject({ method: 'GET', url: '/api/token-stats' });
      expect(res.statusCode).toBe(200);
      const body = JSON.parse(res.body);
      expect(body.daily).toBeDefined();
      expect(body.totals).toBeDefined();
    });
  });

  describe('attribution of session activity', () => {
    let reader: RouteTestHarness;

    beforeEach(async () => {
      vi.stubEnv('REVERIE_MULTIUSER', '1');
      reader = await createRouteTestHarness((app, ctx) => registerSystemRoutes(app, ctx, trustedFixtureOwner), {
        authUser: { username: 'ordinary', role: 'user' },
      });
      reader.ctx._session.owner = 'ordinary';
      reader.ctx._session.claudeSessionId = 'thread';
    });

    afterEach(async () => {
      await reader.app.close();
      vi.unstubAllEnvs();
    });

    const agent = (sessionId: string) => ({
      sessionId, projectHash: 'project', agentId: 'agent', status: 'completed', lastActivityAt: Date.now() - 1000,
    });
    const read = async (url: string) => {
      const result = await reader.app.inject({ method: 'GET', url });
      expect(result.statusCode).toBe(200);
      return result.json();
    };

    it('uses the Office session for the digest link, withholding disputed conversation IDs', async () => {
      const digest = async () => (await read('/api/away-digest?range=1h')).digest.sections.informational;
      mockedSubagentWatcher.getRecentSubagents.mockReturnValue([agent('thread')] as never);
      const second = createMockSession('second');
      second.owner = 'other';
      second.claudeSessionId = 'thread';
      reader.ctx.sessions.set(second.id, second);
      expect(await digest()).toEqual([]);
      reader.ctx.sessions.delete(reader.ctx._sessionId);
      reader.ctx.sessions.set(reader.ctx._sessionId, reader.ctx._session);
      expect(await digest()).toEqual([]);
      reader.ctx.sessions.delete(second.id);
      expect(await digest()).toMatchObject([{
        sessionId: reader.ctx._sessionId,
        link: { type: 'session', sessionId: reader.ctx._sessionId },
      }]);
    });

    it('does not attribute an entire shared project to the selected session', async () => {
      const own = agent('thread');
      const path = '/api/sessions/' + reader.ctx._sessionId + '/subagents';
      mockedSubagentWatcher.getSubagentsForSession.mockReturnValue([own, agent('foreign')] as never);
      expect((await read(path)).data).toEqual([own]);
      reader.ctx._session.claudeSessionId = null;
      expect((await read(path)).data).toEqual([]);
    });

    it.each(['saved conflict', 'transfer', 'replacement'] as const)(
      'keeps a disputed session out of every digest section after a %s',
      async (change) => {
        const { ctx } = reader;
        const id = ctx._sessionId;
        const session = ctx._session;
        session.name = 'Disputed session';
        session.status = 'working';
        ctx.runSummaryTrackers.open(id, session.name).recordError('Disputed event');
        mockedSubagentWatcher.getRecentSubagents.mockReturnValue([agent('thread')] as never);
        if (change === 'saved conflict') ctx.store.getSessions.mockReturnValue({ [id]: { id, owner: 'other' } });
        if (change === 'transfer') session.owner = 'other';
        mockedGetLifecycleLog.mockReturnValue({
          query: vi.fn(async () => {
            if (change === 'transfer') session.owner = 'ordinary';
            if (change === 'replacement') {
              const replacement = createMockSession(id);
              replacement.owner = 'ordinary';
              replacement.claudeSessionId = 'thread';
              ctx.sessions.set(id, replacement);
            }
            return [{ sessionId: id, event: 'exit', ts: Date.now() - 1000 }];
          }),
        } as never);

        const { digest } = await read('/api/away-digest?range=1h');
        expect(digest.totals.activeSessions).toBe(0);
        expect(Object.values(digest.sections).flat()).toEqual([]);
      }
    );

    it('keeps a stable tab but drops a conversation newly associated while reading the log', async () => {
      const { ctx } = reader;
      ctx._session.status = 'working';
      mockedSubagentWatcher.getRecentSubagents.mockReturnValue([agent('new-thread')] as never);
      mockedGetLifecycleLog.mockReturnValue({
        query: vi.fn(async () => {
          ctx._session.claudeSessionId = 'new-thread';
          return [];
        }),
      } as never);
      const { digest } = await read('/api/away-digest?range=1h');
      expect(digest.totals.activeSessions).toBe(1);
      expect(digest.sections.stillRunning).toMatchObject([{ sessionId: ctx._sessionId }]);
      expect(digest.sections.informational).toEqual([]);
    });

    it('holds back lifecycle entries across a transfer or disputed saved owner', async () => {
      const { ctx } = reader;
      const entry = { sessionId: ctx._sessionId, event: 'exit', ts: 123 };
      const path = '/api/session-lifecycle';
      ctx._session.owner = 'other';
      mockedGetLifecycleLog.mockReturnValue({
        query: vi.fn(async () => {
          ctx._session.owner = 'ordinary';
          return [entry];
        }),
      } as never);
      expect((await read(path)).entries).toEqual([]);
      ctx.store.getSessions.mockReturnValue({ [ctx._sessionId]: { id: ctx._sessionId, owner: 'other' } });
      expect((await read(path)).entries).toEqual([]);
      ctx.store.getSessions.mockReturnValue({});
      expect((await read(path)).entries).toEqual([entry]);
      const replacement = createMockSession(ctx._sessionId);
      replacement.owner = 'ordinary';
      mockedGetLifecycleLog.mockReturnValue({
        query: vi.fn(async () => {
          ctx.sessions.set(ctx._sessionId, replacement);
          return [entry];
        }),
      } as never);
      expect((await read(path)).entries).toEqual([]);
    });
  });

  // ========== GET /api/away-digest ==========

  describe('GET /api/away-digest', () => {
    it('returns a classified digest from lifecycle, active sessions, and token stats', async () => {
      const lifecycleQuery = vi.fn(async () => [
        {
          ts: Date.now() - 1000,
          event: 'exit',
          sessionId: harness.ctx._sessionId,
          name: 'Route Session',
          exitCode: 7,
        },
      ]);
      mockedGetLifecycleLog.mockReturnValue({
        log: vi.fn(),
        query: lifecycleQuery,
      } as never);
      harness.ctx._session.name = 'Route Session';
      harness.ctx._session.status = 'working';
      harness.ctx.store.getDailyStats.mockReturnValue([
        {
          date: new Date().toISOString().slice(0, 10),
          inputTokens: 100,
          outputTokens: 200,
          estimatedCost: 0.02,
          sessions: 1,
        },
      ]);

      const res = await harness.app.inject({ method: 'GET', url: '/api/away-digest?range=1h' });

      expect(res.statusCode).toBe(200);
      const body = JSON.parse(res.body);
      expect(body.success).toBe(true);
      expect(body.digest.sections.needsAttention[0]).toMatchObject({
        sessionId: harness.ctx._sessionId,
        source: 'lifecycle',
      });
      expect(body.digest.sections.stillRunning[0]).toMatchObject({
        sessionId: harness.ctx._sessionId,
        source: 'status',
      });
      expect(body.digest.totals).toMatchObject({
        activeSessions: 1,
        needsAttention: 1,
        inputTokens: 100,
        outputTokens: 200,
        tokenWindowPrecision: 'day',
      });
      expect(lifecycleQuery).toHaveBeenCalledWith(
        expect.objectContaining({
          limit: 1000,
        })
      );
    });

    it('rejects invalid ranges', async () => {
      const res = await harness.app.inject({ method: 'GET', url: '/api/away-digest?range=forever' });

      expect(res.statusCode).toBe(400);
      const body = JSON.parse(res.body);
      expect(body.success).toBe(false);
      expect(body.message ?? body.error).toMatch(/range/i);
    });
  });

  // ========== GET /api/debug/memory ==========

  describe('GET /api/debug/memory', () => {
    it('returns memory and map usage info', async () => {
      const res = await harness.app.inject({ method: 'GET', url: '/api/debug/memory' });
      expect(res.statusCode).toBe(200);
      const body = JSON.parse(res.body);
      expect(body.memory).toBeDefined();
      expect(body.memory.rssMB).toBeGreaterThan(0);
      expect(body.mapSizes).toBeDefined();
      expect(body.uptime).toBeDefined();
    });
  });

  // ========== GET /api/system/stats ==========

  describe('GET /api/system/stats', () => {
    it('returns CPU and memory stats', async () => {
      const res = await harness.app.inject({ method: 'GET', url: '/api/system/stats' });
      expect(res.statusCode).toBe(200);
      const body = JSON.parse(res.body);
      expect(body).toHaveProperty('cpu');
      expect(body).toHaveProperty('memory');
      expect(body.disks).toMatchObject({ available: expect.any(Boolean), filesystems: expect.any(Array) });
    });
  });

  // ========== POST /api/cleanup-state ==========

  describe('POST /api/cleanup-state', () => {
    it('cleans up stale session state', async () => {
      vi.mocked(harness.ctx.cleanupStaleSessions).mockResolvedValue(2);
      const res = await harness.app.inject({ method: 'POST', url: '/api/cleanup-state' });
      expect(res.statusCode).toBe(200);
      const body = JSON.parse(res.body);
      expect(body.cleanedSessions).toBe(2);
      expect(harness.ctx.cleanupStaleSessions).toHaveBeenCalledOnce();
    });
  });

  // ========== GET /api/subagents ==========

  describe('GET /api/subagents', () => {
    it('returns subagent list', async () => {
      const res = await harness.app.inject({ method: 'GET', url: '/api/subagents' });
      expect(res.statusCode).toBe(200);
      const body = JSON.parse(res.body);
      expect(body.success).toBe(true);
      expect(body.data).toBeDefined();
    });

    it('filters by minutes when query param provided', async () => {
      mockedSubagentWatcher.getRecentSubagents.mockReturnValue([]);
      const res = await harness.app.inject({ method: 'GET', url: '/api/subagents?minutes=30' });
      expect(res.statusCode).toBe(200);
      expect(mockedSubagentWatcher.getRecentSubagents).toHaveBeenCalledWith(30);
    });
  });

  // ========== POST /api/auth/revoke ==========

  describe('POST /api/auth/revoke', () => {
    it('returns success even without auth sessions', async () => {
      const res = await harness.app.inject({
        method: 'POST',
        url: '/api/auth/revoke',
        payload: {},
      });
      expect(res.statusCode).toBe(200);
      const body = JSON.parse(res.body);
      expect(body).toEqual({});
    });

    it('revokes a specific session token', async () => {
      const authSessions = new Map();
      authSessions.set('tok-123', { ip: '1.2.3.4', ua: 'test', createdAt: Date.now(), method: 'basic' });
      harness.ctx.authSessions = authSessions;

      const res = await harness.app.inject({
        method: 'POST',
        url: '/api/auth/revoke',
        payload: { sessionToken: 'tok-123' },
      });
      expect(res.statusCode).toBe(200);
      expect(authSessions.has('tok-123')).toBe(false);
    });

    it('clears all sessions when no token specified', async () => {
      const authSessions = new Map();
      authSessions.set('a', { ip: '1', ua: '', createdAt: 0, method: 'basic' });
      authSessions.set('b', { ip: '2', ua: '', createdAt: 0, method: 'qr' });
      harness.ctx.authSessions = authSessions;

      const res = await harness.app.inject({
        method: 'POST',
        url: '/api/auth/revoke',
        payload: {},
      });
      expect(res.statusCode).toBe(200);
      expect(authSessions.size).toBe(0);
    });
  });

  // ========== PUT /api/settings ==========

  describe('PUT /api/settings', () => {
    it('persists the canonical workspace name without replacing unrelated settings', async () => {
      mockedReadFile.mockResolvedValue(JSON.stringify({ language: 'fr', showCost: true, displayName: 'Reverie' }));
      const saved = await harness.app.inject({ method: 'PUT', url: '/api/settings', payload: { displayName: '  Flight Lab  ' } });
      expect(saved.statusCode).toBe(200);
      expect(mockedWriteFile).toHaveBeenCalledOnce();
      expect(JSON.parse(String(mockedWriteFile.mock.calls[0][1]))).toEqual({ language: 'fr', showCost: true, displayName: 'Flight Lab' });
    });

    it('rejects an agent renaming the server-wide workspace before writing settings', async () => {
      const res = await harness.app.inject({ method: 'PUT', url: '/api/settings', headers: { 'x-reverie-parent-session': 'agent' }, payload: { displayName: 'Changed' } });
      expect(res.statusCode).toBe(403); expect(mockedWriteFile).not.toHaveBeenCalled();
    });

    it('rejects a regular multi-user account renaming the server-wide workspace', async () => {
      vi.stubEnv('REVERIE_MULTIUSER', '1');
      const ordinary = await createRouteTestHarness((app, ctx) => registerSystemRoutes(app, ctx, trustedFixtureOwner), { authUser: { username: 'ordinary', role: 'user' } });
      try {
        const res = await ordinary.app.inject({ method: 'PUT', url: '/api/settings', payload: { displayName: 'Changed' } });
        expect(res.statusCode).toBe(403); expect(mockedWriteFile).not.toHaveBeenCalled();
      } finally { await ordinary.app.close(); vi.unstubAllEnvs(); }
    });

    it.each(['{', 'null', '[]', '"legacy"'])('preserves an invalid settings file (%s)', async (raw) => {
      mockedReadFile.mockResolvedValue(raw);
      const reply = await harness.app.inject({ method: 'PUT', url: '/api/settings', payload: { showCost: true } });
      expect(reply.json()).toMatchObject({ success: false, errorCode: 'OPERATION_FAILED' });
      expect(mockedWriteFile).not.toHaveBeenCalled();
    });

    it('preserves unreadable settings and accepts a later update after recovery', async () => {
      mockedReadFile.mockRejectedValueOnce(Object.assign(new Error('read failed'), { code: 'EIO' }));
      const request = () => harness.app.inject({ method: 'PUT', url: '/api/settings', payload: { showCost: true } });
      expect((await request()).json()).toMatchObject({ success: false });
      expect(mockedWriteFile).not.toHaveBeenCalled();
      mockedReadFile.mockResolvedValue('{"language":"fr"}');
      expect((await request()).json()).toEqual({});
      expect(JSON.parse(String(mockedWriteFile.mock.calls[0][1]))).toEqual({ language: 'fr', showCost: true });
    });

    it('merges simultaneous model and office updates against the last completed write', async () => {
      let persisted = '{"language":"fr"}';
      mockedReadFile.mockImplementation(async () => persisted);
      mockedWriteFile.mockImplementation(async (_path, data) => {
        await new Promise<void>((resolve) => setImmediate(resolve));
        persisted = String(data);
      });
      const replies = await Promise.all([
        harness.app.inject({ method: 'PUT', url: '/api/settings', payload: { showCost: true } }),
        harness.app.inject({ method: 'PUT', url: '/api/execution/model-config', payload: { model: 'selected' } }),
      ]);
      expect(replies.map((reply) => reply.json())).toEqual([{}, {}]);
      expect(JSON.parse(persisted)).toEqual({ language: 'fr', showCost: true, modelConfig: { model: 'selected' } });
    });

    it('saves valid settings', async () => {
      mockedReadFile.mockRejectedValue(Object.assign(new Error('ENOENT'), { code: 'ENOENT' }));

      const res = await harness.app.inject({
        method: 'PUT',
        url: '/api/settings',
        payload: { showSystemStats: true, subagentTrackingEnabled: false },
      });
      expect(res.statusCode).toBe(200);
      expect(mockedWriteFile).toHaveBeenCalled();
    });

    it('merges with existing settings', async () => {
      mockedReadFile.mockResolvedValue(JSON.stringify({ showCost: true }) as never);

      const res = await harness.app.inject({
        method: 'PUT',
        url: '/api/settings',
        payload: { showTokenCount: false },
      });
      expect(res.statusCode).toBe(200);
      expect(JSON.parse(res.body)).toEqual({});

      // Verify writeFile was called with merged content
      const writtenContent = JSON.parse(mockedWriteFile.mock.calls[0][1] as string);
      expect(writtenContent.showCost).toBe(true);
      expect(writtenContent.showTokenCount).toBe(false);
    });

    it('rejects unknown settings fields (strict schema)', async () => {
      const res = await harness.app.inject({
        method: 'PUT',
        url: '/api/settings',
        payload: { unknownField: 'bad' },
      });
      expect(res.statusCode).toBe(400);
      const body = JSON.parse(res.body);
      expect(body.success).toBe(false);
    });

    it('saves lastUsedCase as partial update without overwriting other settings', async () => {
      mockedReadFile.mockResolvedValue(
        JSON.stringify({ showCost: true, showTokenCount: false, subagentTrackingEnabled: true }) as never
      );

      const res = await harness.app.inject({
        method: 'PUT',
        url: '/api/settings',
        payload: { lastUsedCase: 'my-test-case' },
      });
      expect(res.statusCode).toBe(200);
      expect(JSON.parse(res.body)).toEqual({});

      const writtenContent = JSON.parse(mockedWriteFile.mock.calls[0][1] as string);
      expect(writtenContent.lastUsedCase).toBe('my-test-case');
      expect(writtenContent.showCost).toBe(true);
      expect(writtenContent.showTokenCount).toBe(false);
      expect(writtenContent.subagentTrackingEnabled).toBe(true);
    });

    it('rejects settings with modelConfig (strict schema prevents full-object PUT)', async () => {
      const res = await harness.app.inject({
        method: 'PUT',
        url: '/api/settings',
        payload: { lastUsedCase: 'test', modelConfig: { model: 'something' } },
      });
      // Fastify rejects unknown fields at schema validation level (400) before handler runs
      expect(res.statusCode).toBe(400);
    });

    it('rejects non-object body', async () => {
      const res = await harness.app.inject({
        method: 'PUT',
        url: '/api/settings',
        payload: 'not-an-object',
        headers: { 'content-type': 'application/json' },
      });
      // Fastify will reject non-object JSON before it reaches the handler
      expect(res.statusCode).not.toBe(200);
    });
  });

  // ========== GET /api/subagent-window-states ==========

  describe('GET /api/subagent-window-states', () => {
    it('returns default when file does not exist', async () => {
      mockedReadFile.mockRejectedValue(Object.assign(new Error('ENOENT'), { code: 'ENOENT' }));

      const res = await harness.app.inject({ method: 'GET', url: '/api/subagent-window-states' });
      expect(res.statusCode).toBe(200);
      expect(JSON.parse(res.body)).toEqual({ minimized: {}, open: [] });
    });

    it('returns persisted window states', async () => {
      const states = { minimized: { 'agent-1': true }, open: ['agent-2'] };
      mockedReadFile.mockResolvedValue(JSON.stringify(states) as never);

      const res = await harness.app.inject({ method: 'GET', url: '/api/subagent-window-states' });
      expect(res.statusCode).toBe(200);
      expect(JSON.parse(res.body)).toEqual(states);
    });
  });

  // ========== PUT /api/subagent-window-states ==========

  describe('PUT /api/subagent-window-states', () => {
    it('saves valid window states', async () => {
      const res = await harness.app.inject({
        method: 'PUT',
        url: '/api/subagent-window-states',
        payload: { minimized: { 'agent-1': true }, open: ['agent-2'] },
      });
      expect(res.statusCode).toBe(200);
      expect(JSON.parse(res.body)).toEqual({});
      expect(mockedWriteFile).toHaveBeenCalled();
    });

    it('accepts empty state', async () => {
      const res = await harness.app.inject({
        method: 'PUT',
        url: '/api/subagent-window-states',
        payload: { minimized: {}, open: [] },
      });
      expect(res.statusCode).toBe(200);
      expect(JSON.parse(res.body)).toEqual({});
    });

    it('rejects invalid minimized values', async () => {
      const res = await harness.app.inject({
        method: 'PUT',
        url: '/api/subagent-window-states',
        payload: { minimized: { 'agent-1': 'not-a-boolean' } },
      });
      expect(res.statusCode).toBe(400);
      const body = JSON.parse(res.body);
      expect(body.success).toBe(false);
    });
  });

  // ========== GET /api/subagent-parents ==========

  describe('GET /api/subagent-parents', () => {
    it('returns empty object when file does not exist', async () => {
      mockedReadFile.mockRejectedValue(Object.assign(new Error('ENOENT'), { code: 'ENOENT' }));

      const res = await harness.app.inject({ method: 'GET', url: '/api/subagent-parents' });
      expect(res.statusCode).toBe(200);
      expect(JSON.parse(res.body)).toEqual({});
    });

    it('returns persisted parent map', async () => {
      const parents = { 'agent-1': 'session-abc', 'agent-2': 'session-xyz' };
      mockedReadFile.mockResolvedValue(JSON.stringify(parents) as never);

      const res = await harness.app.inject({ method: 'GET', url: '/api/subagent-parents' });
      expect(res.statusCode).toBe(200);
      expect(JSON.parse(res.body)).toEqual(parents);
    });
  });

  // ========== PUT /api/subagent-parents ==========

  describe('PUT /api/subagent-parents', () => {
    it('saves valid parent map', async () => {
      const res = await harness.app.inject({
        method: 'PUT',
        url: '/api/subagent-parents',
        payload: { 'agent-1': 'session-abc' },
      });
      expect(res.statusCode).toBe(200);
      expect(JSON.parse(res.body)).toEqual({});
      expect(mockedWriteFile).toHaveBeenCalled();
    });

    it('accepts empty parent map', async () => {
      const res = await harness.app.inject({
        method: 'PUT',
        url: '/api/subagent-parents',
        payload: {},
      });
      expect(res.statusCode).toBe(200);
      expect(JSON.parse(res.body)).toEqual({});
    });

    it('rejects non-string values in parent map', async () => {
      const res = await harness.app.inject({
        method: 'PUT',
        url: '/api/subagent-parents',
        payload: { 'agent-1': 123 },
      });
      expect(res.statusCode).toBe(400);
      const body = JSON.parse(res.body);
      expect(body.success).toBe(false);
    });
  });

  // ========== Removed screenshot routes ==========

  describe('removed screenshot endpoints', () => {
    it.each([
      { label: 'GET /api/screenshots', method: 'GET' as const },
      { label: 'POST /api/screenshots', method: 'POST' as const },
    ])('$label is no longer served and writes nothing', async ({ method }) => {
      mockedExistsSync.mockReturnValue(true);
      mockedReaddirSync.mockReturnValue(['screenshot_2026-01-01_00-00-00.png'] as never);
      const res = await harness.app.inject({
        method,
        url: '/api/screenshots',
        payload:
          method === 'POST'
            ? '--b\r\nContent-Disposition: form-data; name="file"; filename="a.png"\r\n\r\nx\r\n--b--'
            : undefined,
        headers: method === 'POST' ? { 'content-type': 'multipart/form-data; boundary=b' } : undefined,
      });
      expect(res.statusCode).toBe(404);
      expect(mockedWriteFile).not.toHaveBeenCalled();
    });
    it.each(['test-image.png', 'photo.jpg', '..%2F..%2Fetc%2Fpasswd'])(
      'does not read a file for GET /api/screenshots/%s',
      async (name) => {
        mockedExistsSync.mockReturnValue(true);
        mockedReadFile.mockClear();
        const res = await harness.app.inject({ method: 'GET', url: `/api/screenshots/${name}` });
        expect(res.statusCode).toBe(404);
        expect(mockedReadFile).not.toHaveBeenCalled();
      }
    );
  });

  // ========== GET /api/session-lifecycle ==========

  describe('GET /api/session-lifecycle', () => {
    it('limits multi-user history to entries for currently owned sessions', async () => {
      vi.stubEnv('REVERIE_MULTIUSER', '1');
      const ordinary = await createRouteTestHarness((app, ctx) => registerSystemRoutes(app, ctx, trustedFixtureOwner), {
        authUser: { username: 'ordinary', role: 'user' },
      });
      try {
        ordinary.ctx._session.owner = 'ordinary';
        const own = { sessionId: ordinary.ctx._sessionId, event: 'exit', ts: 123 };
        mockedGetLifecycleLog.mockReturnValue({
          query: vi.fn(async () => [own, { ...own, sessionId: 'unattributed' }]),
        } as never);
        const read = () => ordinary.app.inject({ method: 'GET', url: '/api/session-lifecycle' });
        expect((await read()).json().entries).toEqual([own]);
        ordinary.ctx._session.owner = 'another';
        expect((await read()).json().entries).toEqual([]);
      } finally {
        await ordinary.app.close();
        vi.unstubAllEnvs();
      }
    });

    it('returns lifecycle entries', async () => {
      const mockEntries = [{ event: 'session_created', sessionId: 'test-1', timestamp: Date.now() }];
      mockedGetLifecycleLog.mockReturnValue({
        log: vi.fn(),
        query: vi.fn(async () => mockEntries),
      } as never);

      const res = await harness.app.inject({ method: 'GET', url: '/api/session-lifecycle' });
      expect(res.statusCode).toBe(200);
      const body = JSON.parse(res.body);
      expect(body.entries).toEqual(mockEntries);
    });

    it('passes filter query params to lifecycle log', async () => {
      const queryFn = vi.fn(async () => []);
      mockedGetLifecycleLog.mockReturnValue({
        log: vi.fn(),
        query: queryFn,
      } as never);

      await harness.app.inject({
        method: 'GET',
        url: '/api/session-lifecycle?sessionId=s1&event=session_created&since=1000&limit=50',
      });

      expect(queryFn).toHaveBeenCalledWith({
        sessionId: 's1',
        event: 'session_created',
        since: 1000,
        limit: 50,
      });
    });

    it('caps limit at 1000', async () => {
      const queryFn = vi.fn(async () => []);
      mockedGetLifecycleLog.mockReturnValue({
        log: vi.fn(),
        query: queryFn,
      } as never);

      await harness.app.inject({
        method: 'GET',
        url: '/api/session-lifecycle?limit=5000',
      });

      expect(queryFn).toHaveBeenCalledWith(expect.objectContaining({ limit: 1000 }));
    });

    it('defaults limit to 200 when not specified', async () => {
      const queryFn = vi.fn(async () => []);
      mockedGetLifecycleLog.mockReturnValue({
        log: vi.fn(),
        query: queryFn,
      } as never);

      await harness.app.inject({ method: 'GET', url: '/api/session-lifecycle' });

      expect(queryFn).toHaveBeenCalledWith(expect.objectContaining({ limit: 200 }));
    });
  });

  // ========== GET /api/opencode/status ==========

  describe('GET /api/opencode/status', () => {
    it('returns unavailable when opencode is not installed', async () => {
      mockedIsOpenCodeAvailable.mockReturnValue(false);
      mockedResolveOpenCodeDir.mockReturnValue(null);

      const res = await harness.app.inject({ method: 'GET', url: '/api/opencode/status' });
      expect(res.statusCode).toBe(200);
      const body = JSON.parse(res.body);
      expect(body.available).toBe(false);
      expect(body.path).toBeNull();
    });

    it('returns available with path when opencode is installed', async () => {
      mockedIsOpenCodeAvailable.mockReturnValue(true);
      mockedResolveOpenCodeDir.mockReturnValue('/usr/local/bin');

      const res = await harness.app.inject({ method: 'GET', url: '/api/opencode/status' });
      expect(res.statusCode).toBe(200);
      const body = JSON.parse(res.body);
      expect(body.available).toBe(true);
      expect(body.path).toBe('/usr/local/bin');
    });
  });

  // ========== GET /api/gemini/status ==========

  describe('GET /api/gemini/status', () => {
    it('returns unavailable when gemini is not installed', async () => {
      mockedIsGeminiAvailable.mockReturnValue(false);
      mockedResolveGeminiDir.mockReturnValue(null);

      const res = await harness.app.inject({ method: 'GET', url: '/api/gemini/status' });
      expect(res.statusCode).toBe(200);
      const body = JSON.parse(res.body);
      expect(body.available).toBe(false);
      expect(body.path).toBeNull();
    });

    it('returns available with path when gemini is installed', async () => {
      mockedIsGeminiAvailable.mockReturnValue(true);
      mockedResolveGeminiDir.mockReturnValue('/usr/local/bin');

      const res = await harness.app.inject({ method: 'GET', url: '/api/gemini/status' });
      expect(res.statusCode).toBe(200);
      const body = JSON.parse(res.body);
      expect(body.available).toBe(true);
      expect(body.path).toBe('/usr/local/bin');
    });
  });

  // ========== GET /api/antigravity/status ==========

  describe('GET /api/antigravity/status', () => {
    it('returns unavailable when agy is not installed', async () => {
      mockedIsAntigravityAvailable.mockReturnValue(false);
      mockedResolveAntigravityDir.mockReturnValue(null);

      const res = await harness.app.inject({ method: 'GET', url: '/api/antigravity/status' });
      expect(res.statusCode).toBe(200);
      const body = JSON.parse(res.body);
      expect(body.available).toBe(false);
      expect(body.path).toBeNull();
    });

    it('returns available with path when agy is installed', async () => {
      mockedIsAntigravityAvailable.mockReturnValue(true);
      mockedResolveAntigravityDir.mockReturnValue('/home/user/.local/bin');

      const res = await harness.app.inject({ method: 'GET', url: '/api/antigravity/status' });
      expect(res.statusCode).toBe(200);
      const body = JSON.parse(res.body);
      expect(body.available).toBe(true);
      expect(body.path).toBe('/home/user/.local/bin');
    });
  });

  // ========== GET /api/pi/status ==========

  describe('GET /api/pi/status', () => {
    it('returns unavailable when pi is not installed', async () => {
      mockedIsPiAvailable.mockReturnValue(false);
      mockedResolvePiDir.mockReturnValue(null);
      mockedGetPiCliVersion.mockReturnValue(null);

      const res = await harness.app.inject({ method: 'GET', url: '/api/pi/status' });
      expect(res.statusCode).toBe(200);
      const body = JSON.parse(res.body);
      expect(body.available).toBe(false);
      expect(body.path).toBeNull();
      expect(body.version).toBeNull();
    });

    it('returns available with path AND version when pi is installed', async () => {
      // `version` is pi-specific: `pi` is a generic binary name, so the resolver
      // version-probes it and this endpoint is where a misresolution shows up.
      mockedIsPiAvailable.mockReturnValue(true);
      mockedResolvePiDir.mockReturnValue('/home/user/.local/bin');
      mockedGetPiCliVersion.mockReturnValue('0.84.1');

      const res = await harness.app.inject({ method: 'GET', url: '/api/pi/status' });
      expect(res.statusCode).toBe(200);
      const body = JSON.parse(res.body);
      expect(body.available).toBe(true);
      expect(body.path).toBe('/home/user/.local/bin');
      expect(body.version).toBe('0.84.1');
    });
  });

  // ========== GET /api/grok/status ==========

  describe('GET /api/grok/status', () => {
    it('returns unavailable when grok is not installed', async () => {
      mockedIsGrokAvailable.mockReturnValue(false);
      mockedResolveGrokDir.mockReturnValue(null);
      mockedGetGrokCliVersion.mockReturnValue(null);

      const res = await harness.app.inject({ method: 'GET', url: '/api/grok/status' });
      expect(res.statusCode).toBe(200);
      const body = JSON.parse(res.body);
      expect(body.available).toBe(false);
      expect(body.path).toBeNull();
      expect(body.version).toBeNull();
    });

    it('returns available with path AND version when grok is installed', async () => {
      // `version` matters for the same reason as pi: `grok` has known squatters,
      // so this endpoint is where a misresolution shows up.
      mockedIsGrokAvailable.mockReturnValue(true);
      mockedResolveGrokDir.mockReturnValue('/home/user/.grok/bin');
      mockedGetGrokCliVersion.mockReturnValue('1.0.5');

      const res = await harness.app.inject({ method: 'GET', url: '/api/grok/status' });
      expect(res.statusCode).toBe(200);
      const body = JSON.parse(res.body);
      expect(body.available).toBe(true);
      expect(body.path).toBe('/home/user/.grok/bin');
      expect(body.version).toBe('1.0.5');
    });
  });

  // ========== GET /api/execution/model-config ==========

  describe('GET /api/execution/model-config', () => {
    it('returns empty data when settings file does not exist', async () => {
      mockedReadFile.mockRejectedValue(Object.assign(new Error('ENOENT'), { code: 'ENOENT' }));

      const res = await harness.app.inject({ method: 'GET', url: '/api/execution/model-config' });
      expect(res.statusCode).toBe(200);
      const body = JSON.parse(res.body);
      expect(body.success).toBe(true);
      expect(body.data).toEqual({});
    });

    it('returns model config from settings', async () => {
      const settings = { modelConfig: { model: 'claude-3', temperature: 0.7 } };
      mockedReadFile.mockResolvedValue(JSON.stringify(settings) as never);

      const res = await harness.app.inject({ method: 'GET', url: '/api/execution/model-config' });
      expect(res.statusCode).toBe(200);
      const body = JSON.parse(res.body);
      expect(body.success).toBe(true);
      expect(body.data).toEqual(settings.modelConfig);
    });

    it('returns empty data when settings has no modelConfig', async () => {
      mockedReadFile.mockResolvedValue(JSON.stringify({ showCost: true }) as never);

      const res = await harness.app.inject({ method: 'GET', url: '/api/execution/model-config' });
      expect(res.statusCode).toBe(200);
      const body = JSON.parse(res.body);
      expect(body.success).toBe(true);
      expect(body.data).toEqual({});
    });
  });

  // ========== PUT /api/execution/model-config ==========

  describe('PUT /api/execution/model-config', () => {
    it('saves valid model config', async () => {
      mockedReadFile.mockRejectedValue(Object.assign(new Error('ENOENT'), { code: 'ENOENT' }));

      const res = await harness.app.inject({
        method: 'PUT',
        url: '/api/execution/model-config',
        payload: { model: 'claude-3', temperature: 0.5 },
      });
      expect(res.statusCode).toBe(200);
      expect(JSON.parse(res.body)).toEqual({});
      expect(mockedWriteFile).toHaveBeenCalled();

      // Verify the written content contains modelConfig
      const writtenContent = JSON.parse(mockedWriteFile.mock.calls[0][1] as string);
      expect(writtenContent.modelConfig).toEqual({ model: 'claude-3', temperature: 0.5 });
    });

    it('preserves existing settings when updating model config', async () => {
      mockedReadFile.mockResolvedValue(JSON.stringify({ showCost: true, other: 'value' }) as never);

      const res = await harness.app.inject({
        method: 'PUT',
        url: '/api/execution/model-config',
        payload: { model: 'new-model' },
      });
      expect(res.statusCode).toBe(200);
      expect(JSON.parse(res.body)).toEqual({});

      const writtenContent = JSON.parse(mockedWriteFile.mock.calls[0][1] as string);
      expect(writtenContent.showCost).toBe(true);
      expect(writtenContent.other).toBe('value');
      expect(writtenContent.modelConfig).toEqual({ model: 'new-model' });
    });
  });

  // ========== GET /api/subagents/:agentId ==========

  describe('GET /api/subagents/:agentId', () => {
    it('returns 200 with error for unknown agent', async () => {
      mockedSubagentWatcher.getSubagent.mockReturnValue(null);

      const res = await harness.app.inject({ method: 'GET', url: '/api/subagents/unknown-agent' });
      expect(res.statusCode).toBe(200);
      const body = JSON.parse(res.body);
      expect(body.success).toBe(false);
      expect(body.error).toContain('not found');
    });

    it('returns agent info for known agent', async () => {
      const agentInfo = { agentId: 'agent-1', status: 'active', pid: 1234 };
      mockedSubagentWatcher.getSubagent.mockReturnValue(agentInfo as never);

      const res = await harness.app.inject({ method: 'GET', url: '/api/subagents/agent-1' });
      expect(res.statusCode).toBe(200);
      const body = JSON.parse(res.body);
      expect(body.success).toBe(true);
      expect(body.data).toEqual(agentInfo);
    });
  });

  // ========== GET /api/subagents/:agentId/transcript ==========

  describe('GET /api/subagents/:agentId/transcript', () => {
    it('returns raw transcript by default', async () => {
      const transcript = [{ role: 'assistant', content: 'hello' }];
      mockedSubagentWatcher.getTranscript.mockResolvedValue(transcript as never);

      const res = await harness.app.inject({
        method: 'GET',
        url: '/api/subagents/agent-1/transcript',
      });
      expect(res.statusCode).toBe(200);
      const body = JSON.parse(res.body);
      expect(body.success).toBe(true);
      expect(body.data).toEqual(transcript);
    });

    it('returns formatted transcript when format=formatted', async () => {
      const transcript = [{ role: 'assistant', content: 'hello' }];
      mockedSubagentWatcher.getTranscript.mockResolvedValue(transcript as never);
      mockedSubagentWatcher.formatTranscript.mockReturnValue('## Formatted\nhello');

      const res = await harness.app.inject({
        method: 'GET',
        url: '/api/subagents/agent-1/transcript?format=formatted',
      });
      expect(res.statusCode).toBe(200);
      const body = JSON.parse(res.body);
      expect(body.success).toBe(true);
      expect(body.data.formatted).toBe('## Formatted\nhello');
      expect(body.data.entryCount).toBe(1);
    });

    it('passes limit parameter', async () => {
      mockedSubagentWatcher.getTranscript.mockResolvedValue([] as never);

      await harness.app.inject({
        method: 'GET',
        url: '/api/subagents/agent-1/transcript?limit=10',
      });
      expect(mockedSubagentWatcher.getTranscript).toHaveBeenCalledWith('agent-1', 10);
    });
  });

  // ========== DELETE /api/subagents/:agentId ==========

  describe('DELETE /api/subagents/:agentId', () => {
    it('returns error for unknown agent', async () => {
      mockedSubagentWatcher.getSubagent.mockReturnValue(null);

      const res = await harness.app.inject({ method: 'DELETE', url: '/api/subagents/unknown' });
      expect(res.statusCode).toBe(200);
      const body = JSON.parse(res.body);
      expect(body.success).toBe(false);
      expect(body.error).toContain('not found');
    });

    it('kills a known agent successfully', async () => {
      mockedSubagentWatcher.getSubagent.mockReturnValue({ agentId: 'agent-1' } as never);
      mockedSubagentWatcher.killSubagent.mockResolvedValue(true);

      const res = await harness.app.inject({ method: 'DELETE', url: '/api/subagents/agent-1' });
      expect(res.statusCode).toBe(200);
      const body = JSON.parse(res.body);
      expect(body.success).toBe(true);
      expect(body.data.status).toBe('killed');
    });

    it('returns error when kill fails', async () => {
      mockedSubagentWatcher.getSubagent.mockReturnValue({ agentId: 'agent-1' } as never);
      mockedSubagentWatcher.killSubagent.mockResolvedValue(false);

      const res = await harness.app.inject({ method: 'DELETE', url: '/api/subagents/agent-1' });
      expect(res.statusCode).toBe(200);
      const body = JSON.parse(res.body);
      expect(body.success).toBe(false);
      expect(body.error).toContain('Stop unconfirmed');
      expect(body.error).toContain('already completed');
      expect(body.data).toBeUndefined();
    });
  });

  // ========== POST /api/subagents/cleanup ==========

  describe('POST /api/subagents/cleanup', () => {
    it('triggers cleanup and returns count', async () => {
      mockedSubagentWatcher.cleanupNow.mockReturnValue(3);
      mockedSubagentWatcher.getSubagents.mockReturnValue([{ agentId: 'a' }, { agentId: 'b' }] as never);

      const res = await harness.app.inject({ method: 'POST', url: '/api/subagents/cleanup' });
      expect(res.statusCode).toBe(200);
      const body = JSON.parse(res.body);
      expect(body.success).toBe(true);
      expect(body.data.removed).toBe(3);
      expect(body.data.remaining).toBe(2);
    });
  });

  // ========== DELETE /api/subagents ==========

  describe('DELETE /api/subagents', () => {
    it('clears all subagents', async () => {
      mockedSubagentWatcher.clearAll.mockReturnValue(5);

      const res = await harness.app.inject({ method: 'DELETE', url: '/api/subagents' });
      expect(res.statusCode).toBe(200);
      const body = JSON.parse(res.body);
      expect(body.success).toBe(true);
      expect(body.data.cleared).toBe(5);
    });
  });

  // ========== GET /api/sessions/:id/subagents ==========

  describe('GET /api/sessions/:id/subagents', () => {
    it('returns 404 for unknown session', async () => {
      const res = await harness.app.inject({
        method: 'GET',
        url: '/api/sessions/nonexistent/subagents',
      });
      expect(res.statusCode).toBe(404);
    });

    it('returns subagents for valid session', async () => {
      mockedSubagentWatcher.getSubagentsForSession.mockReturnValue([{ agentId: 'sub-1', status: 'active' }] as never);

      const res = await harness.app.inject({
        method: 'GET',
        url: `/api/sessions/${harness.ctx._sessionId}/subagents`,
      });
      expect(res.statusCode).toBe(200);
      const body = JSON.parse(res.body);
      expect(body.success).toBe(true);
      expect(body.data).toHaveLength(1);
    });
  });

  // ========== POST /api/tunnel/qr/regenerate ==========

  describe('POST /api/tunnel/qr/regenerate', () => {
    it('calls regenerateQrToken on tunnel manager', async () => {
      // Set up a mock tunnel manager
      harness.ctx.tunnelManager = {
        regenerateQrToken: vi.fn(),
        getStatus: vi.fn(() => ({ running: false })),
        getUrl: vi.fn(() => null),
        getQrSvg: vi.fn(),
        consumeToken: vi.fn(),
        isRunning: vi.fn(() => false),
        start: vi.fn(),
        stop: vi.fn(),
      } as never;

      // Re-create the harness since tunnelManager was null originally
      await harness.app.close();
      harness = await createRouteTestHarness((app, ctx) => registerSystemRoutes(app, ctx, trustedFixtureOwner));
      harness.ctx.tunnelManager = {
        regenerateQrToken: vi.fn(),
        getStatus: vi.fn(() => ({ running: false })),
        getUrl: vi.fn(() => null),
        getQrSvg: vi.fn(),
        consumeToken: vi.fn(),
        isRunning: vi.fn(() => false),
        start: vi.fn(),
        stop: vi.fn(),
      } as never;

      const res = await harness.app.inject({ method: 'POST', url: '/api/tunnel/qr/regenerate' });
      expect(res.statusCode).toBe(200);
      expect(JSON.parse(res.body)).toEqual({});
    });
  });
});
