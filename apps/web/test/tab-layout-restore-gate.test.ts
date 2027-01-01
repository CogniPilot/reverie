/** @fileoverview Startup restoration must gate destructive tab-layout reconciliation. */
import { describe, expect, it, vi } from 'vitest';
import { mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { CompanyService } from '../src/company-service.js';
import { CompanyStore } from '../src/company-store.js';
import { EmployeeSchema } from '../src/company-types.js';
import { StateStore } from '../src/state-store.js';
import { TabLayoutService } from '../src/tab-layout-service.js';
import { LiveSessionMap } from '../src/rust-front/live-session-map.js';
import { ProviderDispatchUnconfirmedError, Session } from '../src/session.js';
import { WebServer } from '../src/web/server.js';
import { registerSystemRoutes } from '../src/web/routes/system-routes.js';
import { createRouteTestHarness } from './routes/_route-test-utils.js';

describe('tab layout restore gate', () => {
  it.each(['pane replacement', 'temporary slot reuse', 'identical saved row replacement'] as const)('refuses boot recovery after %s', async (change) => {
    const directory = mkdtempSync(join(tmpdir(), 'reverie-restore-pane-'));
    const original = {
      sessionId: 'original', muxName: 'reverie-original', workingDir: directory, mode: 'shell' as const,
      createdAt: 42, pid: 123, attached: false,
    };
    const store = new StateStore(join(directory, 'state.json'));
    const saved = new Session({ id: original.sessionId, workingDir: directory, mode: 'shell' }).toState();
    store.setSession(original.sessionId, saved);
    let pane = original;
    const sessions = new LiveSessionMap();
    const setupSessionListeners = vi.fn();
    const server = Object.assign(Object.create(WebServer.prototype) as { restoreMuxSessions(): Promise<boolean> }, {
      sessions,
      setupSessionListeners,
      mux: {
        reconcileSessions: async () => ({ alive: [original.sessionId], dead: [], discovered: [] }),
        getSessions: () => [original],
        getSession: () => pane,
      },
      store,
      planRebootRestoreOffer: vi.fn(),
      getClaudeModeConfig: async () => {
        if (change === 'pane replacement') {
          pane = { ...original, pid: 456 };
        } else if (change === 'temporary slot reuse') {
          sessions.set(original.sessionId, new Session({ id: original.sessionId, workingDir: directory, mode: 'shell' }));
          sessions.delete(original.sessionId);
        } else {
          store.setSession(original.sessionId, saved);
        }
        return { claudeMode: 'default', allowedTools: undefined };
      },
    });
    try {
      expect(await server.restoreMuxSessions()).toBe(false);
      expect(sessions.size).toBe(0);
      expect(setupSessionListeners).not.toHaveBeenCalled();
    } finally {
      store.flush();
      rmSync(directory, { recursive: true, force: true });
    }
  });

  it.each(['missing row', 'unexpected row', 'during offer', 'during listener setup', 'during attach', 'shutdown'] as const)(
    'keeps recovery closed after a change to the reconciled pane or Office (%s)', async change => {
      const directory = mkdtempSync(join(tmpdir(), 'restore-gate-'));
      const store = new StateStore(join(directory, 'state.json'));
      const sessions = new LiveSessionMap();
      const pane = {
        sessionId: 'original', muxName: 'reverie-original', workingDir: directory,
        mode: 'shell' as const, pid: 42, attached: false, createdAt: 1,
      };
      const setup = vi.fn(async () => {
        if (change === 'during listener setup') pane.pid++;
        if (change === 'shutdown') sessions.stopListenerSetup();
      });
      const persist = vi.fn();
      const authorized = vi.fn();
      const start = vi.spyOn(Session.prototype, 'startInteractive').mockImplementation(async admitted => {
        if (change === 'during attach') {
          pane.pid++;
          if (admitted?.()) authorized();
        }
      });
      const server = Object.assign(Object.create(WebServer.prototype) as { restoreMuxSessions(): Promise<boolean> }, {
        sessions, store,
        mux: {
          reconcileSessions: async () => ({
            alive: change === 'unexpected row' ? [] : [pane.sessionId], dead: [], discovered: [],
          }),
          getSessions: () => change === 'missing row' ? [] : [pane],
          getSession: () => pane,
          capturePaneRegistration: () => {
            const pid = pane.pid;
            return () => pane.pid === pid;
          },
        },
        planRebootRestoreOffer: async () => { if (change === 'during offer') pane.pid++; },
        getClaudeModeConfig: async () => ({ claudeMode: 'default' }),
        setupSessionListeners: setup,
        persistSessionState: persist,
        ensureHooksForRecoveredWorkspaces: vi.fn(),
        terminals: { statsStart: async () => {} },
      });
      try {
        expect(await server.restoreMuxSessions()).toBe(false);
        const published = ['during listener setup', 'during attach', 'shutdown'].includes(change);
        expect(setup).toHaveBeenCalledTimes(published ? 1 : 0);
        expect(start).toHaveBeenCalledTimes(change === 'during attach' ? 1 : 0);
        expect(authorized).not.toHaveBeenCalled();
        expect(persist).not.toHaveBeenCalled();
      } finally {
        start.mockRestore();
        await sessions.get(pane.sessionId)?.stop(false);
        store.flush();
        rmSync(directory, { recursive: true, force: true });
      }
    }
  );

  it.each(['different owner', 'uncertain launch', 'saved during offer', 'slot during offer', 'later replacement', 'late registration', 'success'] as const)(
    'restores independent panes and requires a complete original set before cleanup (%s)', async change => {
      const directory = mkdtempSync(join(tmpdir(), 'recovery-batch-'));
      const sessions = new LiveSessionMap();
      const store = new StateStore(join(directory, 'state.json'));
      const pane = (id: string) => ({
        sessionId: id, muxName: `reverie-${id}`, workingDir: directory, mode: 'shell' as const,
        pid: 42, attached: false, createdAt: 1, owner: 'current',
      });
      const first = pane('first');
      const second = pane('second');
      const rows = [first, second];
      const saved = new Session({
        id: 'first', mode: 'shell', workingDir: directory,
        owner: change === 'different owner' ? 'previous' : first.owner,
      });
      const snapshot = saved.toState();
      store.setSession('first', snapshot);
      const persist = vi.fn((session: Session) => session.id);
      const started: string[] = [];
      const start = vi.spyOn(Session.prototype, 'startInteractive').mockImplementation(async function (this: Session) {
        started.push(this.id);
        if (this.id === 'first' && change === 'uncertain launch') throw new ProviderDispatchUnconfirmedError();
        if (this.id === 'second' && change === 'later replacement') first.pid++;
        if (this.id === 'second' && change === 'late registration') rows.push(pane('extra'));
      });
      const watch = vi.fn();
      const hooks = vi.fn();
      const server = Object.assign(Object.create(WebServer.prototype) as { restoreMuxSessions(): Promise<boolean> }, {
        sessions, store,
        mux: {
          reconcileSessions: async () => ({ alive: ['first'], dead: [], discovered: ['second'] }),
          getSessions: () => rows.slice(),
          getSession: (id: string) => rows.find(row => row.sessionId === id),
          updateSessionName: vi.fn(),
          startPaneExitWatcher: watch,
        },
        planRebootRestoreOffer: async () => {
          if (change === 'saved during offer') store.setSession('first', snapshot);
          if (change === 'slot during offer') {
            sessions.set('first', saved);
            sessions.delete('first');
          }
        },
        getClaudeModeConfig: async () => ({ claudeMode: 'default' }),
        setupSessionListeners: vi.fn(),
        persistSessionState: persist,
        ensureHooksForRecoveredWorkspaces: hooks,
        terminals: { statsStart: async () => {} },
      });
      try {
        const completed = await server.restoreMuxSessions();
        expect(started).toContain('second');
        expect(persist).toHaveBeenCalledWith(sessions.get('second'));
        expect(watch).toHaveBeenCalledOnce();
        expect(hooks).toHaveBeenCalledTimes(change === 'success' ? 1 : 0);
        if (['different owner', 'saved during offer', 'slot during offer'].includes(change)) {
          expect(started).toEqual(['second']);
          expect(sessions.has('first')).toBe(false);
        }
        if (change === 'uncertain launch') expect(persist).not.toHaveBeenCalledWith(sessions.get('first'));
        expect(completed).toBe(change === 'success');
        expect(sessions.protectsSavedRecord('first')).toBe(sessions.has('first'));
      } finally {
        start.mockRestore();
        await saved.stop(false);
        for (const session of sessions.values()) await session.stop(false);
        store.flush();
        rmSync(directory, { recursive: true, force: true });
      }
    }
  );

  it('does not unlock pruning, cleanup stale state, or reconcile after a failed restore', async () => {
    const markRestorationComplete = vi.fn();
    const markRestorationFailed = vi.fn();
    const reconcileAfterRestoration = vi.fn(async () => {});
    const cleanupStaleSessions = vi.fn(async () => 0);
    const server = Object.create(WebServer.prototype) as {
      tabLayouts: {
        markRestorationComplete: typeof markRestorationComplete;
        markRestorationFailed: typeof markRestorationFailed;
        reconcileAfterRestoration: typeof reconcileAfterRestoration;
      };
      cleanupStaleSessions: typeof cleanupStaleSessions;
      mux: { reconcileSessions(): Promise<never> };
      restoreMuxSessions(): Promise<boolean>;
      finalizeRestoredState(restored: boolean): Promise<void>;
    };
    server.tabLayouts = { markRestorationComplete, markRestorationFailed, reconcileAfterRestoration };
    server.cleanupStaleSessions = cleanupStaleSessions;
    server.mux = { reconcileSessions: vi.fn(async () => Promise.reject(new Error('mux unavailable'))) };
    const errorLog = vi.spyOn(console, 'error').mockImplementation(() => {});

    const restored = await server.restoreMuxSessions();
    await server.finalizeRestoredState(restored);

    expect(restored).toBe(false);
    expect(markRestorationComplete).not.toHaveBeenCalled();
    expect(markRestorationFailed).toHaveBeenCalledTimes(1);
    expect(cleanupStaleSessions).not.toHaveBeenCalled();
    expect(reconcileAfterRestoration).not.toHaveBeenCalled();
    expect(errorLog).toHaveBeenCalledWith('[Server] Failed to restore mux sessions:', expect.any(Error));
  });

  it('unlocks cleanup and reconciliation only after successful restoration', async () => {
    const order: string[] = [];
    const server = Object.create(WebServer.prototype) as {
      tabLayouts: {
        markRestorationComplete(): void;
        markRestorationFailed(): void;
        reconcileAfterRestoration(): Promise<void>;
      };
      cleanupStaleSessions(): Promise<number>;
      finalizeRestoredState(restored: boolean): Promise<void>;
    };
    server.tabLayouts = {
      markRestorationComplete: () => order.push('complete'),
      markRestorationFailed: () => order.push('failed'),
      reconcileAfterRestoration: async () => {
        order.push('reconcile');
      },
    };
    server.cleanupStaleSessions = async () => (order.push('cleanup'), 0);

    await server.finalizeRestoredState(true);

    expect(order).toEqual(['complete', 'cleanup', 'reconcile']);
  });

  it.each([
    { trigger: 'boot', onVacation: false },
    { trigger: 'boot', onVacation: true },
    { trigger: 'API', onVacation: false },
  ])(
    'keeps unpinned OFF employees and in-flight restores during $trigger cleanup with vacation=$onVacation',
    async ({ trigger, onVacation }) => {
      const directory = mkdtempSync(join(tmpdir(), 'reverie-employee-stale-state-'));
      const file = join(directory, 'state.json');
      const store = new StateStore(file);
      try {
        const companyStore = new CompanyStore(join(directory, 'company.json'));
        await companyStore.init();
        const employees = Array.from({ length: 12 }, (_, index) =>
          EmployeeSchema.parse({
            id: `employee-${index}`,
            sessionId: `session-${index}`,
            name: `Employee ${index}`,
            icon: '🌱',
            position: 'Specialist',
            expertise: ['testing'],
            createdAt: index,
            desiredRunning: false,
            onVacation,
          })
        );
        await companyStore.update((state) => {
          state.employees = employees;
        });
        const retained = [...employees.map((employee) => employee.sessionId), 'rebuilding'];
        for (const id of [...retained, 'orphan']) {
          store.setSession(id, {
            id,
            workingDir: directory,
            status: 'idle',
            pid: 0,
            createdAt: 1,
            caseName: 'retained-native-state',
            mode: 'codex',
            pinned: false,
            codexConfig: { model: 'test-model', resumeSessionId: `thread-${id}` },
          });
        }
        const before = structuredClone(store.getSessions());
        const companyService = new CompanyService(companyStore, {
          getSession: vi.fn(),
          chatrooms: { rooms: () => [], room: () => undefined, addMember: vi.fn(), setStatus: vi.fn() },
          research: { start: vi.fn(), inspect: vi.fn(), stop: vi.fn() },
        });
        const sessions = new LiveSessionMap();
        expect(sessions.claimVacancy('rebuilding')).toBeDefined();
        const tabLayouts = new TabLayoutService({
          store,
          sessions,
          sessionProtectsSavedRecord: (id) => sessions.protectsSavedRecord(id),
          readWebviews: async () => [],
          broadcast: vi.fn(),
          broadcastSessionOrder: vi.fn(),
        });
        const server = Object.assign(Object.create(WebServer.prototype), {
          store,
          sessions,
          companyService,
          tabLayouts,
        }) as {
          finalizeRestoredState(restored: boolean): Promise<void>;
          cleanupStaleSessions(): Promise<number>;
        };

        if (trigger === 'boot') {
          await server.finalizeRestoredState(true);
        } else {
          tabLayouts.markRestorationComplete();
          const harness = await createRouteTestHarness((app, ctx) => registerSystemRoutes(app, {
            ...ctx,
            cleanupStaleSessions: server.cleanupStaleSessions.bind(server),
          }));
          try {
            const response = await harness.app.inject({ method: 'POST', url: '/api/cleanup-state' });
            expect(response.statusCode).toBe(200);
            expect(response.json()).toEqual({ cleanedSessions: 1 });
          } finally {
            await harness.app.close();
          }
        }
        store.flush();

        const reloaded = new StateStore(file);
        expect(Object.keys(reloaded.getSessions()).sort()).toEqual(retained.sort());
        for (const id of retained) expect(reloaded.getSession(id)).toEqual(before[id]);
        expect(reloaded.getSession('orphan')).toBeNull();
        expect(companyStore.snapshot().employees).toEqual(employees);
        expect(
          companyService
            .registeredEmployees()
            .every((employee) => employee.desiredRunning === false && employee.onVacation === onVacation)
        ).toBe(true);
      } finally {
        store.flush();
        rmSync(directory, { recursive: true, force: true });
      }
    }
  );
});
