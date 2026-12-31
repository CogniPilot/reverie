import type { StateStore } from '../../src/state-store.js';
import { Session } from '../../src/session.js';
import { RunSummaries } from '../../src/run-summary.js';
import { LiveSessionMap, type LiveSessionVacancy } from '../../src/rust-front/live-session-map.js';
import { nativeOffice } from '../../src/owner-auth/native-module.js';
import type { PublishedSession, SessionPort } from '../../src/web/ports/session-port.js';
import type { Effected } from '../../src/rust-front/tmux-effects.js';
import {TerminalInputService} from '../../src/web/terminal-input-service.js';
/**
 * Mock context for route handler testing.
 *
 * Satisfies ALL port interfaces (SessionPort, EventPort,
 * ConfigPort, InfraPort, AuthPort) so any route module can be tested.
 * Override specific methods in individual tests as needed.
 *
 * Uses app.inject() — no real HTTP ports needed.
 */
import { vi } from 'vitest';
import { MockSession, createMockSession } from './mock-session.js';
import { resolveTerminalHistoryConfig } from '../../src/config/terminal-history.js';

/**
 * Creates a mock context that satisfies all port interfaces.
 * Pre-populated with one session for convenience.
 */
interface MockRouteOptions {
  sessionId?: string;
  agentSkillEnabled?: boolean;
  workspaceHooksEnabled?: boolean;
}

export function createMockRouteContext(options?: MockRouteOptions, nativeSessions?: LiveSessionMap) {
  const sessionId = options?.sessionId ?? 'test-session-1';
  const session = createMockSession(sessionId);
  const sessions = nativeSessions ? nativeSessions as unknown as Map<string, MockSession> : new Map<string, MockSession>();
  sessions.set(sessionId, session);
  const captureSessionRegistration = (session: MockSession) => nativeSessions
    ? nativeSessions.captureRegistration(session as unknown as Session)
    : () => sessions.get(session.id) === session;
  const cleanupSession = vi.fn<SessionPort['cleanupSession']>(async () => {});
  let retirement: LiveSessionMap | undefined;
  let retire: SessionPort['retireDetachedSession'] = () => 'changed';
  const registrations = () => {
    if (nativeSessions) return nativeSessions;
    const registry = new LiveSessionMap();
    for (const [id, session] of sessions) registry.set(id, session as unknown as Session);
    return registry;
  };
  const sessionReads: SessionPort['sessionReads'] = {
    list(user) {
      const registry = registrations();
      const rows = Array.from(sessions.keys(), id => registry.readSession(id, user, row => row.toState()));
      return JSON.stringify(rows.filter(row => row !== undefined));
    },
    detail: (id, user) => registrations().readSession(id, user, row => row.toState()),
    access(id, user) {
      const read = registrations().captureRead(id, user);
      if (!read || nativeSessions) return read;
      // Plain Maps use a snapshot for selection. Also track removal from the original Map.
      const same = () => sessions.get(id) === (read.session as unknown as MockSession);
      return {
        session: read.session,
        current: () => same() && read.current(),
        writable: () => same() && read.writable(),
        waitRegistration: () => same() ? read.waitRegistration() : undefined,
      };
    },
    response: (id, user) => registrations().readResponse(id, user),
  };

  // Stateful backing for the global tab order (COD-131) so route tests can
  // assert that setSessionOrder() actually persists what the handler computed.
  let sessionOrder: string[] = [];

  return {
    // -- SessionPort --
    terminalInput: new TerminalInputService(),
    sessions,
    sessionReads,
    selectSessionSetting: (...args: Parameters<LiveSessionMap['selectSetting']>) => registrations().selectSetting(...args),
    captureSessionRegistration,
    claimSessionVacancy: (id: string) => nativeSessions?.claimVacancy(id),
    addSession: vi.fn(async (s: MockSession, _placement?: unknown, admitted?: () => boolean, vacancy?: LiveSessionVacancy): Promise<PublishedSession> => {
      if (!vacancy) {
        sessions.set(s.id, s);
      } else if ((admitted && !admitted()) || !vacancy.publish(s as unknown as Session)) {
        throw new Error('Original session vacancy changed before registration');
      }
      return {
        layout: { version: 0, groups: [], ungrouped: [], updatedAt: '' },
        current: captureSessionRegistration(s),
      };
    }),
    tabLayouts: {
      get: vi.fn(),
      put: vi.fn(),
      putLegacyOrder: vi.fn(async (_actor: unknown, order: readonly string[]) => ({
        order: [...order],
        changedOwnerOrders: {},
        globalOrder: [...order],
        globalChanged: false,
      })),
      sessionCreated: vi.fn(),
      webviewCreated: vi.fn(),
      sessionsRemoved: vi.fn(async () => {}),
      webviewDeleted: vi.fn(async () => {}),
      markRestorationComplete: vi.fn(),
      markRestorationFailed: vi.fn(),
      markRestorationSkipped: vi.fn(),
      assertDeletionReady: vi.fn(),
      runSessionDeletion: vi.fn(async (_removed, action) => action()),
      runStaleSessionCleanup: vi.fn(async () => []),
      reconcileAfterRestoration: vi.fn(async () => {}),
    },
    cleanupSession,
    reviewSessionDeletion: (...args: Parameters<SessionPort['reviewSessionDeletion']>) => {
      const saved = new (nativeOffice().OfficeStateSessions)();
      // Give each simulated host stop a real native registration and publication.
      const live = new LiveSessionMap();
      for (const [id, row] of sessions) {
        live.set(id, new Session({ id, workingDir: row.workingDir, owner: row.owner }));
      }
      retirement = live;
      retire = ticket => live.retireDetached(ticket, saved);
      return live.reviewDeletion(...args, saved);
    },
    captureSessionDeletion: vi.fn<SessionPort['captureSessionDeletion']>((selected, intent) => {
      const current = captureSessionRegistration(selected as unknown as MockSession);
      const id = selected.id;
      const owner = selected.owner;
      const session = retirement?.get(id);
      const select = session && retirement && intent !== 'replace-employee'
        ? retirement.selectDeletion(session, intent) : undefined;
      return async admitted => {
        if (!current() || selected.id !== id || selected.owner !== owner || (admitted && !admitted())) return false;
        if (intent === 'replace-employee') {
          await cleanupSession(id, true, 'employee_replaced');
          return true;
        }
        const cleanup = select?.(true);
        if (!cleanup) return false;
        try {
          await cleanupSession(id, cleanup.killMux, cleanup.reason);
          return cleanup.claim.publish();
        } finally {
          cleanup.claim.release();
        }
      };
    }),
    retireDetachedSession: vi.fn<SessionPort['retireDetachedSession']>(ticket => retire(ticket)),
    cleanupStaleSessions: vi.fn(async () => 0),
    setupSessionListeners: vi.fn(async () => {}),
    persistSessionState: vi.fn(),
    persistSessionStateNow: vi.fn(),
    preparePersistedSessionRestore: vi.fn(() => ({
      beforeSpawn: vi.fn(async () => {}),
      afterSpawn: vi.fn(),
    })),
    discardPartiallyBuiltSession: vi.fn(async (id: string) => {
      sessions.delete(id);
    }),
    // Native cleanup is unavailable unless a fixture supplies its genuine adapter.
    retireDockerPlanSource: undefined,
    // The laptop rebuild forgets an absent laptop's viewer; unavailable unless a fixture supplies it.
    discardAbsentLaptopView: undefined,
    getSessionStateWithRespawn: vi.fn((s: MockSession) => s.toState()),

    // -- EventPort --
    broadcast: vi.fn(),
    sendPushNotifications: vi.fn(),
    batchTerminalData: vi.fn(),
    broadcastSessionStateDebounced: vi.fn(),
    batchTaskUpdate: vi.fn(),
    getSseClientCount: vi.fn(() => 0),

    // -- ConfigPort --
    store: {
      getConfig: vi.fn(() => ({ maxConcurrentSessions: 5 })),
      getSessions: vi.fn(() => ({})),
      getSession: vi.fn(),
      setSession: vi.fn(),
      setSavedSessionPin: vi.fn<StateStore['setSavedSessionPin']>(() => null),
      removeSession: vi.fn(),
      getSettings: vi.fn(() => ({})),
      setSettings: vi.fn(),
      save: vi.fn(),
      load: vi.fn(),
      incrementSessionsCreated: vi.fn(),
      setConfig: vi.fn(),
      // Route-port wiring only; actual disk acknowledgement has isolated API controls.
      commitConfig: vi.fn(async (config: Parameters<StateStore['commitConfig']>[0]) => ({
        maxConcurrentSessions: 5, ...config,
      })),
      getSessionOrder: vi.fn(() => sessionOrder),
      setSessionOrder: vi.fn((order: string[]) => {
        sessionOrder = order;
      }),
      getAggregateStats: vi.fn<StateStore['getAggregateStats']>(() => ({
        totalInputTokens: 0, totalOutputTokens: 0, totalCost: 0, totalSessionsCreated: 0, activeSessionsCount: 0,
      })),
      getGlobalStats: vi.fn(() => ({ sessionsCreated: 0 })),
      getDailyStats: vi.fn(() => []),
    },
    port: 3000,
    https: false,
    testMode: true,
    serverStartTime: Date.now(),
    getGlobalNiceConfig: vi.fn(async () => undefined),
    getModelConfig: vi.fn(async () => null),
    getClaudeModeConfig: vi.fn(async () => ({})),
    getTerminalHistoryConfig: vi.fn(async () => resolveTerminalHistoryConfig({})),
    // Default OFF mirrors the shipped setting, so existing tests never touch a
    // case's .claude/skills. Overridable per test because the create-time
    // injection call sites are otherwise unreachable from a route test.
    getAgentSkillEnabled: vi.fn(async () => options?.agentSkillEnabled ?? false),
    // Default ON mirrors the shipped setting, so a route test sees what a user sees.
    // Writes land in the test's temp working dir, never in a real repo.
    getWorkspaceHooksEnabled: vi.fn(async () => options?.workspaceHooksEnabled ?? true),
    getDefaultClaudeMdPath: vi.fn(async () => undefined),
    getLightState: vi.fn(() => ({ sessions: [], status: 'ok' })),
    startTranscriptWatcher: vi.fn(),
    stopTranscriptWatcher: vi.fn(),
    getTranscriptPath: vi.fn(() => null),
    getReadMyMindModel: vi.fn(async () => 'claude-opus-4-5-20251101'),

    // -- InfraPort --
    mux: {
      muxSocket: 'reverie',
      createSession: vi.fn(),
      killSession: vi.fn(),
      listSessions: vi.fn(() => []),
      getStats: vi.fn(() => ({})),
      updateSessionName: vi.fn(() => true),
      updateSessionMode: vi.fn(() => true),
      getSession: vi.fn(() => null),
      sendNewline: vi.fn(async (_session: string, _chord: string, admitted: () => boolean): Promise<Effected> =>
        admitted() ? 'applied' : 'refused'),
      paneTree: vi.fn(async () => []),
      survivors: vi.fn(async () => []),
      setHistoryLimit: vi.fn(async () => {}),
      getSessions: vi.fn(() => []),
    },
    terminals: {
      statsStart: vi.fn(async () => {}),
      statsStop: vi.fn(async () => {}),
      statsRead: vi.fn(async () => []),
    },
    runSummaryTrackers: new RunSummaries(),
    activePlanOrchestrators: new Map(),
    scheduledRuns: new Map(),
    teamWatcher: { getTeams: vi.fn(() => []), getTeamTasks: vi.fn(() => []), hasActiveTeammates: vi.fn(() => false) },
    tunnelManager: null,
    pushStore: null,
    startScheduledRun: vi.fn(),
    stopScheduledRun: vi.fn(),

    // -- AuthPort --
    authSessions: null,
    qrAuthFailures: null,
    // https already declared above in ConfigPort (shared property)

    // Convenience accessors (not part of any port interface)
    _session: session,
    _sessionId: sessionId,
  };
}

export type MockRouteContext = ReturnType<typeof createMockRouteContext>;

export function createMockRebootRestoreContext(options?: MockRouteOptions) {
  const sessions = new LiveSessionMap();
  const context = createMockRouteContext(options, sessions);
  const captureRebootPanes: StateStore['captureRebootPanes'] = panes => {
    const saved = new (nativeOffice().OfficeStateSessions)();
    for (const { id } of panes) {
      const record: unknown = context.store.getSession(id);
      if (record != null) saved.set(id, JSON.stringify(record));
    }
    return saved.captureRebootPanes(panes);
  };
  return {
    ...context,
    store: { ...context.store, captureRebootPanes },
    claimSessionVacancy: sessions.claimVacancy.bind(sessions),
  };
}
