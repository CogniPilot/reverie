/**
 * Live-server tests for the stable HTTP contract (docs/api-reference.md):
 * the uniform {success,data} envelope, error envelopes with conventional
 * HTTP statuses, the /api/v1 alias, and the /api not-found handler.
 *
 * These behaviors live in server.ts (preSerialization hook, setNotFoundHandler),
 * which the route-test harness does not install — so they need a real WebServer.
 */
import { describe, it, expect, beforeAll, afterAll, vi } from 'vitest';
import { flattenOwnerSessionOrder, type TabLayout } from '../src/tab-layout.js';
import { WebServer } from '../src/web/server.js';
import { SseEvent } from '../src/web/sse-events.js';
import { Session } from '../src/session.js';
import type { StateStore } from '../src/state-store.js';
import { StoreHold } from '../src/held-store.js';

import { startBehindFront } from './helpers/front.js';
describe('Stable HTTP contract (live server)', () => {
  let server: WebServer;
  let base: string;

  beforeAll(async () => {
    server = new WebServer(0, false, true);
    await startBehindFront(server);
    base = `http://localhost:${server.boundPort}`;
  });

  afterAll(async () => {
    await server.stop();
  });

  it('wraps bare payloads as { success: true, data }', async () => {
    const res = await fetch(`${base}/api/status`);
    expect(res.status).toBe(200);
    const body = await res.json();
    expect(body.success).toBe(true);
    expect(body.data).toBeDefined();
    expect(body.data.version).toBeDefined();
  });

  it('preserves the legacy global session order in single-user light state without exposing layouts', async () => {
    const res = await fetch(`${base}/api/status`);
    const body = await res.json();
    expect(body.data.sessionOrder).toEqual([]);
    expect(body.data).not.toHaveProperty('tabLayouts');
  });

  it('updates a stopped session pin without rewriting its other saved fields', async () => {
    const { store } = server as unknown as { store: StateStore };
    const session = new Session({ workingDir: process.cwd(), mode: 'shell', name: 'Stopped fixture' });
    const id = session.id;
    const saved = {
      ...session.toState(), status: 'stopped' as const, pinned: true, pinnedAt: 123,
      legacyNote: { title: '\ud800', choices: [1, null] },
    };
    store.setSession(id, saved);
    try {
      const update = (pinned: boolean) => fetch(`${base}/api/v1/sessions/${id}/pin`, {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ pinned }),
      });
      const unpinned = await update(false);
      expect(unpinned.status).toBe(200);
      expect(await unpinned.json()).toEqual({ success: true, data: { pinned: false } });
      const { pinned: _oldPin, pinnedAt: _oldPinTime, ...otherFields } = saved;
      expect(store.getSession(id)).toEqual(JSON.parse(JSON.stringify(otherFields)));

      const pinned = await update(true);
      expect(pinned.status).toBe(200);
      const { data } = await pinned.json();
      expect(data).toEqual({ pinned: true, pinnedAt: expect.any(Number) });
      expect(store.getSession(id)).toEqual({
        ...JSON.parse(JSON.stringify(otherFields)), pinned: true, pinnedAt: data.pinnedAt,
      });
    } finally {
      store.removeSession(id);
    }
  });

  it('serves live settings changes and their old error codes through the paired front', async () => {
    const session = new Session({ workingDir: process.cwd(), mode: 'shell', name: 'Settings fixture' });
    const { store, sessions } = server as unknown as { store: StateStore; sessions: Map<string, Session> };
    sessions.set(session.id, session);
    const change = async (setting: string, method: 'PUT' | 'POST', body: object) => {
      const response = await fetch(`${base}/api/v1/sessions/${session.id}/${setting}`, {
        method,
        headers: { 'Content-Type': 'application/json', 'x-reverie-session-settings': 'unrecognized' },
        body: JSON.stringify(body),
      });
      expect(response.headers.has('x-reverie-session-settings')).toBe(false);
      return { status: response.status, body: await response.json() };
    };
    try {
      expect(await change('name', 'PUT', { name: 'Renamed \ud800' })).toEqual({
        status: 200, body: { success: true, data: { name: 'Renamed \ud800' } },
      });
      expect(await change('color', 'PUT', { color: 'invalid-color' })).toEqual({
        status: 400, body: { success: false, error: 'Invalid color', errorCode: 'INVALID_INPUT' },
      });
      expect(await change('auto-compact', 'POST', { enabled: true, threshold: 5500, prompt: 'Keep decisions' })).toEqual({
        status: 200, body: { success: true, data: { autoCompact: {
          enabled: true, threshold: 5500, prompt: 'Keep decisions',
        } } },
      });
      await vi.waitFor(() => expect(store.getSession(session.id)).toMatchObject({
        name: 'Renamed \ud800', autoCompactEnabled: true, autoCompactThreshold: 5500, autoCompactPrompt: 'Keep decisions',
      }));
    } finally {
      sessions.delete(session.id);
      store.removeSession(session.id);
      await session.stop();
    }
  });

  it('serves the native light session view on list, detail, and status reads', async () => {
    const session = new Session({ workingDir: process.cwd(), mode: 'shell', name: 'Read fixture',
      envOverrides: { OPENCODE_TEST_SECRET: 'private fixture value' } });
    const restore = server.preparePersistedSessionRestore(session, {
      ...session.toState(), inputTokens: 17, outputTokens: 5, totalCost: 0.125,
    }, { target: 'surviving-pane' });
    await restore.beforeSpawn();
    restore.afterSpawn();
    session.setAutoClear(true, 12_000);
    session.setNice({ enabled: true, niceValue: -7 });
    const sessions = server['sessions'];
    sessions.set(session.id, session);
    try {
      const detail = await fetch(`${base}/api/v1/sessions/${session.id}`, {
        headers: { 'x-reverie-session-read': 'unrecognized' },
      });
      expect(detail.status).toBe(200);
      expect(detail.headers.has('x-reverie-session-read')).toBe(false);
      const { data: row } = await detail.json();
      expect(row).toMatchObject({
        id: session.id, name: 'Read fixture', claudeSessionId: session.claudeSessionId,
        watching: null, paneDialog: null, totalCost: 0.125, messageCount: 0,
        bufferStats: { terminalBufferSize: 0, textOutputSize: 0, messageCount: 0 },
        tokens: { input: 17, output: 5, total: 22 },
        autoClear: { enabled: true, threshold: 12_000 },
        nice: { enabled: true, niceValue: -7 },
        taskStats: { total: 0, running: 0, completed: 0, failed: 0 }, taskTree: [],
      });
      for (const key of ['envOverrides', '__envOverrides', 'textOutput', 'terminalBuffer', 'state', 'observation', 'buffers'])
        expect(row).not.toHaveProperty(key);
      expect(JSON.stringify(row)).not.toContain('private fixture value');
      const listed = await fetch(`${base}/api/sessions`);
      expect(listed.headers.has('x-reverie-session-read')).toBe(false);
      expect((await listed.json()).data).toContainEqual(row);
      const status = await fetch(`${base}/api/status`);
      expect((await status.json()).data.sessions).toContainEqual(row);
      const absent = await fetch(`${base}/api/sessions/not-a-live-session`);
      expect(absent.status).toBe(404);
      expect(absent.headers.has('x-reverie-session-read')).toBe(false);
    } finally {
      sessions.delete(session.id);
      await session.stop();
    }
  });

  it('keeps the Office available and retries the next snapshot after a damaged usage projection', async () => {
    const internals = server as unknown as { store: StateStore; cachedLightState: unknown };
    const stats = vi.spyOn(internals.store, 'getAggregateStats').mockImplementationOnce(() => {
      throw new Error('invalid saved usage counters');
    });
    try {
      internals.cachedLightState = null;
      const unavailable = await fetch(`${base}/api/status`);
      expect(unavailable.status).toBe(200);
      const { data } = await unavailable.json();
      expect(data.sessions).toBeInstanceOf(Array);
      expect(data).not.toHaveProperty('globalStats');
      internals.cachedLightState = null;
      const recovered = await fetch(`${base}/api/status`);
      expect((await recovered.json()).data.globalStats).toHaveProperty('totalInputTokens');
    } finally {
      stats.mockRestore();
      internals.cachedLightState = null;
    }
  });

  it('refreshes cached list and status rows on owner round trips and same-ID replacements', async () => {
    const sessions = server['sessions'];
    const first = new Session({ owner: 'alice', name: 'Original', mode: 'shell', workingDir: process.cwd() });
    const replacement = new Session({
      id: first.id, owner: 'alice', name: 'Replacement', mode: 'shell', workingDir: process.cwd(),
    });
    const name = async () => {
      const response = await fetch(`${base}/api/sessions`);
      expect(response.status).toBe(200);
      const list: Array<{ id: string; name: string }> = (await response.json()).data;
      return list.find(row => row.id === first.id)?.name;
    };
    try {
      sessions.set(first.id, first);
      expect(await name()).toBe('Original');
      first.owner = 'bob';
      first.name = 'Reassigned';
      first.owner = 'alice';
      expect(await name()).toBe('Reassigned');
      sessions.set(first.id, replacement);
      const status = await fetch(`${base}/api/status`);
      expect((await status.json()).data.sessions).toContainEqual(
        expect.objectContaining({ id: first.id, name: 'Replacement' }),
      );
      expect(await name()).toBe('Replacement');
      sessions.delete(first.id);
      expect(await name()).toBeUndefined();
    } finally {
      sessions.delete(first.id);
      await Promise.all([first.stop(), replacement.stop()]);
    }
  });

  it('filters status order for regular users while admins and single-user mode retain the global projection', () => {
    type StatusInternals = {
      sessions: Map<string, Session>;
      store: { getSessionOrder(): string[]; setSessionOrder(order: string[]): void };
      cachedLightState: unknown;
      getLightState(identity?: { username: string; role: 'admin' | 'user' }): Record<string, unknown>;
    };
    const internals = server as unknown as StatusInternals;
    const previousOrder = internals.store.getSessionOrder();
    const previousSessions = new Map(internals.sessions);
    const fakeSession = (id: string, owner: string): Session =>
      new Session({ id, owner, mode: 'shell', workingDir: process.cwd(), useMux: false });

    try {
      internals.sessions.clear();
      internals.sessions.set('a1', fakeSession('a1', 'alice'));
      internals.sessions.set('b1', fakeSession('b1', 'bob'));
      internals.sessions.set('a2', fakeSession('a2', 'alice'));
      internals.store.setSessionOrder(['b1', 'a1', 'a2']);
      internals.cachedLightState = null;

      vi.stubEnv('REVERIE_MULTIUSER', '1');
      const alice = { username: 'alice', role: 'user' as const };
      const visible = internals.getLightState(alice);
      expect(visible.sessionOrder).toEqual(['a1', 'a2']);
      expect(visible).not.toHaveProperty('globalStats');
      expect((visible.sessions as Session[]).map(({ id }) => id)).toEqual(['a1', 'a2']);
      internals.sessions.get('a1')!.owner = 'bob';
      const afterTransfer = internals.getLightState(alice);
      expect((afterTransfer.sessions as Session[]).map(({ id }) => id)).toEqual(['a2']);
      internals.sessions.get('a1')!.owner = 'alice';
      expect(internals.getLightState({ username: 'root', role: 'admin' }).sessionOrder).toEqual(['b1', 'a1', 'a2']);

      vi.stubEnv('REVERIE_MULTIUSER', '0');
      expect(internals.getLightState().sessionOrder).toEqual(['b1', 'a1', 'a2']);
    } finally {
      vi.unstubAllEnvs();
      internals.sessions.clear();
      for (const [id, session] of previousSessions) internals.sessions.set(id, session);
      internals.store.setSessionOrder(previousOrder);
      internals.cachedLightState = null;
    }
  });

  it('withholds shared conversation IDs from user status even when either live owner matches', () => {
    const internals = server as unknown as {
      sessions: Map<string, Session>;
      filterLightStateForUser(base: Record<string, unknown>, username: string): Record<string, unknown>;
    };
    const previous = new Map(internals.sessions);
    try {
      vi.stubEnv('REVERIE_MULTIUSER', '1');
      internals.sessions.clear();
      for (const id of ['one', 'two']) {
        const session = new Session({ id, owner: id, mode: 'shell', workingDir: process.cwd(), useMux: false });
        Object.defineProperty(session, 'claudeSessionId', { value: 'shared' });
        internals.sessions.set(id, session);
      }
      const base = { subagents: [{ sessionId: 'shared' }], workflowRuns: [{ sessionUuid: 'shared' }] };
      for (const user of ['one', 'two']) {
        expect(internals.filterLightStateForUser(base, user)).toMatchObject({ subagents: [], workflowRuns: [] });
      }
      internals.sessions.delete('two');
      expect(internals.filterLightStateForUser(base, 'one')).toMatchObject(base);
      expect(internals.filterLightStateForUser({ subagents: [{ sessionId: ['shared'] }] }, 'one').subagents).toEqual([]);
    } finally {
      vi.unstubAllEnvs();
      internals.sessions.clear();
      for (const [id, session] of previous) internals.sessions.set(id, session);
    }
  });

  it('shows a regular user only which features are held, never the file or the reason', async () => {
    const internals = server as unknown as {
      getLightState(identity?: { username: string; role: 'admin' | 'user' }): Record<string, unknown>;
    };
    const hold = new StoreHold('board.json', 'the Board', () => {
      throw new Error('EIO: i/o error, open /srv/private/data/board.json');
    }, { log: () => undefined });
    try {
      await hold.attempt();
      vi.stubEnv('REVERIE_MULTIUSER', '1');
      const user = JSON.stringify(internals.getLightState({ username: 'alice', role: 'user' }).heldStores);
      expect(JSON.parse(user)).toEqual([{ feature: 'the Board' }]);
      expect(user).not.toContain('/srv/private');
      expect(internals.getLightState({ username: 'root', role: 'admin' }).heldStores).toEqual([
        expect.objectContaining({ store: 'board.json', reason: expect.stringContaining('/srv/private') }),
      ]);
    } finally {
      vi.unstubAllEnvs();
      hold.stop();
    }
  });

  it('keeps the tab layout foundation smoke contract atomic and writable', async () => {
    type TabLayoutInternals = {
      sessions: Map<string, { id: string; createdAt: number; owner?: string }>;
      store: {
        getState(): { sessionOrder?: string[]; tabLayouts?: Record<string, TabLayout> };
        getSessionOrder(): string[];
        getTabLayout(owner: string): TabLayout | null;
        getTabLayouts(): Record<string, TabLayout>;
        commitTabLayoutProjection: (...args: unknown[]) => unknown;
        save(): void;
      };
      sse: {
        addClient(reply: unknown, sessionFilter: Set<string> | null, isRemote: boolean): void;
        removeClient(reply: unknown): void;
        broadcast: (...args: unknown[]) => void;
        broadcastSessionOrder: (...args: unknown[]) => void;
      };
    };
    const internals = server as unknown as TabLayoutInternals;
    const commit = vi.spyOn(internals.store, 'commitTabLayoutProjection');
    const layoutEvent = vi.spyOn(internals.sse, 'broadcast');
    const orderEvent = vi.spyOn(internals.sse, 'broadcastSessionOrder');
    const previousSessions = new Map(internals.sessions);
    const storeState = internals.store.getState();
    const previousSessionOrder = storeState.sessionOrder ? [...storeState.sessionOrder] : undefined;
    const previousTabLayouts = storeState.tabLayouts ? structuredClone(storeState.tabLayouts) : undefined;
    const recipientWrites: string[] = [];
    const recipient = { raw: { write: (chunk: string) => (recipientWrites.push(chunk), true) } };
    internals.sse.addClient(recipient, null, false);
    const requested = {
      version: 0,
      groups: [],
      ungrouped: [],
      updatedAt: '2026-08-23T00:00:00.000Z',
    };

    try {
      expect(internals.store.getTabLayout('@single')).toBeNull();

      const malformed = await fetch(`${base}/api/v1/tab-layout`, {
        method: 'PUT',
        headers: { 'Content-Type': 'application/json', 'x-reverie-tab-layout': 'project' },
        body: JSON.stringify({ baseVersion: 0, layout: requested, owner: 'foreign' }),
      });
      expect(malformed.status).toBe(400);
      expect(malformed.headers.has('x-reverie-tab-layout')).toBe(false);
      expect(await malformed.json()).toEqual({
        success: false,
        error: 'body must contain exactly baseVersion and layout',
        errorCode: 'INVALID_INPUT',
      });
      expect(commit).not.toHaveBeenCalled();

      const direct = await fetch(`${base}/api/tab-layout`, {
        method: 'PUT',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ baseVersion: 0, layout: requested }),
      });
      expect(direct.status).toBe(200);
      expect(direct.headers.has('x-reverie-tab-layout')).toBe(false);
      expect((await direct.json()).data.layout.version).toBe(1);
      expect(commit).toHaveBeenCalledTimes(1);
      expect(layoutEvent).toHaveBeenCalledTimes(1);
      expect(layoutEvent).toHaveBeenCalledWith(SseEvent.TabLayoutChanged, { owner: '@single', version: 1 }, undefined);
      expect(orderEvent).not.toHaveBeenCalled();
      expect(recipientWrites).toEqual(['event: tab:layoutChanged\ndata: {"owner":"@single","version":1}\n\n']);
      recipientWrites.length = 0;

      const layoutBeforeConflict = internals.store.getTabLayout('@single');
      const orderBeforeConflict = internals.store.getSessionOrder();
      const writesBeforeConflict = commit.mock.calls.length;
      const layoutEventsBeforeConflict = layoutEvent.mock.calls.length;
      const orderEventsBeforeConflict = orderEvent.mock.calls.length;
      const stale = await fetch(`${base}/api/tab-layout`, {
        method: 'PUT',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ baseVersion: 0, layout: requested }),
      });
      expect(stale.status).toBe(409);
      expect(stale.headers.has('x-reverie-tab-layout')).toBe(false);
      expect(await stale.json()).toEqual({
        success: false,
        error: 'Tab layout version conflict',
        errorCode: 'CONFLICT',
        data: { layout: layoutBeforeConflict },
      });
      expect(internals.store.getTabLayout('@single')).toEqual(layoutBeforeConflict);
      expect(internals.store.getSessionOrder()).toEqual(orderBeforeConflict);
      expect(commit).toHaveBeenCalledTimes(writesBeforeConflict);
      expect(layoutEvent).toHaveBeenCalledTimes(layoutEventsBeforeConflict);
      expect(orderEvent).toHaveBeenCalledTimes(orderEventsBeforeConflict);
      expect(recipientWrites).toEqual([]);

      const ownerGet = await fetch(`${base}/api/tab-layout`);
      expect(ownerGet.status).toBe(200);
      expect(ownerGet.headers.has('x-reverie-tab-layout')).toBe(false);
      expect((await ownerGet.json()).data.layout.version).toBe(1);

      const firstId = 'tab-layout-smoke-a';
      const secondId = 'tab-layout-smoke-b';
      internals.sessions.set(firstId, { id: firstId, createdAt: 1 });
      internals.sessions.set(secondId, { id: secondId, createdAt: 2 });
      const orderEventsBeforeLegacy = orderEvent.mock.calls.length;
      const legacyPut = await fetch(`${base}/api/session-order`, {
        method: 'PUT',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ order: [secondId, firstId] }),
      });
      expect(legacyPut.status).toBe(200);
      expect((await legacyPut.json()).data.order).toEqual([secondId, firstId]);
      expect(internals.store.getSessionOrder()).toEqual([secondId, firstId]);
      expect(flattenOwnerSessionOrder(internals.store.getTabLayout('@single')!)).toEqual([secondId, firstId]);
      expect(orderEvent).toHaveBeenCalledTimes(orderEventsBeforeLegacy + 1);
      expect(orderEvent).toHaveBeenLastCalledWith({
        changedOwnerOrders: { '@single': [secondId, firstId] },
        globalOrder: [secondId, firstId],
        globalChanged: true,
      });
      expect(recipientWrites.at(-1)).toBe(
        `event: session:orderChanged\ndata: {"order":["${secondId}","${firstId}"]}\n\n`
      );
    } finally {
      internals.sse.removeClient(recipient);
      internals.sessions.clear();
      for (const [id, session] of previousSessions) internals.sessions.set(id, session);
      // Restore through the native setters even when the original fields were
      // absent. Deleting an accessor leaves the owner's layout behind.
      storeState.sessionOrder = previousSessionOrder;
      storeState.tabLayouts = previousTabLayouts;
      internals.store.save();
      commit.mockRestore();
      layoutEvent.mockRestore();
      orderEvent.mockRestore();
    }

    expect(internals.store.getSessionOrder()).toEqual(previousSessionOrder ?? []);
    expect(internals.store.getTabLayouts()).toEqual(previousTabLayouts ?? {});
    expect(internals.store.getTabLayout('@single')).toEqual(previousTabLayouts?.['@single'] ?? null);
  });

  it('serves the same envelope on the /api/v1 alias', async () => {
    const res = await fetch(`${base}/api/v1/status`);
    expect(res.status).toBe(200);
    const body = await res.json();
    expect(body.success).toBe(true);
    expect(body.data.version).toBeDefined();
  });

  it('maps error envelopes to conventional HTTP statuses', async () => {
    const res = await fetch(`${base}/api/sessions/nonexistent/terminal`);
    expect(res.status).toBe(404);
    const body = await res.json();
    expect(body.success).toBe(false);
    expect(typeof body.error).toBe('string');
    expect(body.errorCode).toBe('NOT_FOUND');
  });

  it('returns a contract-shaped 404 for unknown /api routes', async () => {
    const res = await fetch(`${base}/api/this-route-does-not-exist`);
    expect(res.status).toBe(404);
    const body = await res.json();
    expect(body.success).toBe(false);
    expect(body.errorCode).toBe('NOT_FOUND');
  });

  it('returns a contract-shaped 404 for unknown /api/v1 routes', async () => {
    const res = await fetch(`${base}/api/v1/this-route-does-not-exist`);
    expect(res.status).toBe(404);
    const body = await res.json();
    expect(body.success).toBe(false);
    expect(body.errorCode).toBe('NOT_FOUND');
  });

  it('rejects a bad /api/events/subscribe body with an error envelope', async () => {
    const res = await fetch(`${base}/api/events/subscribe`, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({}),
    });
    expect(res.status).toBe(400);
    const body = await res.json();
    expect(body.success).toBe(false);
    expect(body.errorCode).toBe('INVALID_INPUT');
  });

  it('keeps validation errors on the envelope with HTTP 400', async () => {
    const res = await fetch(`${base}/api/clipboard`, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ text: '' }),
    });
    expect(res.status).toBe(400);
    const body = await res.json();
    expect(body.success).toBe(false);
    expect(body.errorCode).toBe('INVALID_INPUT');
  });

  /**
   * The agent wait primitives, through the REAL pipeline.
   *
   * Their own route tests hand-roll a partial copy of the preSerialization hook that
   * maps errorCode to status but does NOT wrap bare payloads — so nothing there
   * proves these routes emit a correct envelope, a correct status, or work through
   * the /api/v1 alias, and one assertion in them pins `{}` for a response no client
   * will ever receive. This is the file whose docstring already claims that scope.
   */
  describe('agent wait primitives', () => {
    let sessionId: string;

    beforeAll(async () => {
      const res = await fetch(`${base}/api/sessions`, {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({}),
      });
      sessionId = (await res.json()).data.session.id;
      expect(sessionId).toBeDefined();
    });

    afterAll(async () => {
      await fetch(`${base}/api/sessions/${sessionId}`, { method: 'DELETE' });
    });

    it('answers a wait timeout as a 200 inside the envelope, on the /api/v1 alias', async () => {
      // A timeout is the long-poll SUCCEEDING at "did this happen within N ms?"; a
      // 4xx/5xx here would make every poll boundary indistinguishable from a failure.
      const res = await fetch(`${base}/api/v1/sessions/${sessionId}/wait?until=working&timeout=1000`);
      expect(res.status).toBe(200);
      expect(res.headers.get('cache-control')).toBe('no-store');

      const body = await res.json();
      expect(body.success).toBe(true);
      expect(body.data.sessionId).toBe(sessionId);
      // The one shape all three wait endpoints share.
      expect(body.data.wait.timedOut).toBe(true);
      expect(body.data.wait.signal).toBeNull();
      expect(body.data.wait.timeoutMs).toBe(1000);
      expect(body.data.wait.until).toEqual(['working']);
    });

    it('returns a contract-shaped 400 for an unknown until token', async () => {
      const res = await fetch(`${base}/api/v1/sessions/${sessionId}/wait?until=stpo`);
      expect(res.status).toBe(400);
      const body = await res.json();
      expect(body.success).toBe(false);
      expect(body.errorCode).toBe('INVALID_INPUT');
      expect(body.error).toContain('stpo');
    });

    it('returns a contract-shaped 400 naming the bad query parameter', async () => {
      const res = await fetch(`${base}/api/v1/sessions/${sessionId}/wait?timeout=30s`);
      expect(res.status).toBe(400);
      const body = await res.json();
      expect(body.errorCode).toBe('INVALID_INPUT');
      expect(body.error).toContain('timeout');
    });

    it('wraps the non-wait input response as { success: true, data: {} }', async () => {
      // What a client actually receives on the fire-and-forget path — NOT the bare
      // `{}` the handler returns and the route tests assert.
      const session = (server as unknown as {sessions: Map<string, Session>}).sessions.get(sessionId)!;
      const write = vi.fn();
      // Test mode starts no provider. Supply only this owned physical sink;
      // real Session admission/write and WebServer envelope still execute.
      Object.assign(session, {ptyProcess: {write}});
      const res = await fetch(`${base}/api/v1/sessions/${sessionId}/input`, {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ input: 'hello', useMux: false }),
      });
      Object.assign(session, {ptyProcess: null});
      const result = await res.json();
      expect(res.status, JSON.stringify(result)).toBe(200);
      expect(result).toEqual({ success: true, data: {} });
      expect(write).toHaveBeenCalledExactlyOnceWith('hello');
    });

    it('serves wait-output through the same envelope', async () => {
      const res = await fetch(`${base}/api/v1/sessions/${sessionId}/wait-output?match=NEVER_APPEARS&timeout=1000`);
      expect(res.status).toBe(200);
      const body = await res.json();
      expect(body.success).toBe(true);
      expect(body.data.wait.matched).toBe(false);
      expect(body.data.wait.timedOut).toBe(true);
      expect(body.data.wait.match).toBe('NEVER_APPEARS');
    });

    it('404s an unknown session on both new routes, with the error envelope', async () => {
      for (const path of ['wait?until=idle', 'wait-output?match=x']) {
        const res = await fetch(`${base}/api/v1/sessions/nonexistent/${path}`);
        expect(res.status).toBe(404);
        const body = await res.json();
        expect(body.success).toBe(false);
        expect(body.errorCode).toBe('NOT_FOUND');
      }
    });
  });
});
