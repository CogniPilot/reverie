/**
 * `WebServer.discardPartiallyBuiltSession()` against the real server object.
 *
 * The reboot-restore route calls this when a rebuild registers a session and
 * then fails to start its pane. It has to be the exact inverse of
 * `registerSessionWithLayout()` plus `setupSessionListeners()`, and it must NOT
 * be the user-initiated delete: banking the session's token totals, demoting a
 * pinned record or deleting the workspace's files would all be wrong for a
 * session that never ran.
 *
 * These tests drive the real method rather than the route, because the route
 * tests run against a mock context whose `discardPartiallyBuiltSession` is a
 * one-line stub — an earlier version of this function left four registrations
 * behind and every route test still passed.
 *
 * The retry assertions verify that the original listener receipt is retired
 * and the next registration at the same session ID wires its observers.
 */
import { mkdirSync } from 'node:fs';
import { randomUUID } from 'node:crypto';
import { homedir } from 'node:os';
import { join } from 'node:path';
import { afterAll, afterEach, beforeAll, describe, expect, it, vi } from 'vitest';
import { safeRmHomeTree } from './mocks/test-helpers.js';

import { WebServer } from '../src/web/server.js';
import { Session } from '../src/session.js';
import { TmuxManager } from '../src/tmux-manager.js';
import { SINGLE_USER_LAYOUT_OWNER, type TabLayoutWebviewRecord } from '../src/tab-layout-persistence.js';
import { StateStore } from '../src/state-store.js';
import { DirectConsolePty } from '../src/rust-front/direct-pty.js';
import { nativeOffice } from '../src/owner-auth/native-module.js';
import type { LiveSessionMap } from '../src/rust-front/live-session-map.js';
import type { RunSummaries } from '../src/run-summary.js';

/** Reach the private collections the discard is responsible for emptying. */
interface ServerInternals {
  sessions: LiveSessionMap;
  tabLayouts: {
    markRestorationComplete(): void;
    withOwner<T>(owner: string, action: () => Promise<T>): Promise<T>;
    deps: { readWebviews(): Promise<readonly TabLayoutWebviewRecord[]> };
  };
  store: Pick<StateStore, 'getSession' | 'removeSession' | 'setSessionFromOwner' | 'getTabLayout' | 'commitTabLayoutProjection'>;
  sessionListenerRefs: Map<string, unknown>;
  runSummaryTrackers: RunSummaries;
  registerSessionWithLayout(session: Session): Promise<void>;
  setupSessionListeners(session: Session): Promise<void>;
  persistSessionState(session: Session): void;
  _persistSessionStateNow(session: Session): boolean;
  flushPendingSnapshots(): void;
  stopCompanySession(sessionId: string): Promise<void>;
  discardPartiallyBuiltSession(sessionId: string, snapshot?: 'current' | 'stopped'): Promise<void>;
  cleanupSession(sessionId: string, killMux: boolean): Promise<void>;
  isImageWatcherEnabled(): Promise<boolean>;
}

const WORKSPACE = join(homedir(), '.reverie-test-discard');
const SESSION_ID = 'a1b2c3d4e5f60718';

let server: WebServer;
let internals: ServerInternals;
let mux: TmuxManager;

function buildSession(id = SESSION_ID): Session {
  return new Session({
    id,
    workingDir: WORKSPACE,
    mode: 'claude',
    name: 'rebuilt session',
    mux,
    useMux: true,
  });
}

beforeAll(() => {
  mkdirSync(WORKSPACE, { recursive: true });
  // Test mode: no port is opened and no CLI is launched. One server for the file,
  // stopped at the end: the constructor registers handlers on the module-level
  // image, subagent, team and workflow watchers, and only stop() removes them.
  server = new WebServer(0, false, true);
  internals = server as unknown as ServerInternals;
  mux = new TmuxManager();
});

afterEach(async () => {
  await internals.discardPartiallyBuiltSession(SESSION_ID).catch(() => {});
});

afterAll(async () => {
  await server.stop().catch(() => {});
  safeRmHomeTree(WORKSPACE);
});

describe('discarding a session whose pane never started', () => {
  it('takes the session back out of the server', async () => {
    const session = buildSession();
    await internals.registerSessionWithLayout(session);
    await internals.setupSessionListeners(session);
    expect(internals.sessions.has(SESSION_ID)).toBe(true);

    await internals.discardPartiallyBuiltSession(SESSION_ID);
    expect(internals.sessions.has(SESSION_ID)).toBe(false);
  });

  it('releases the listener registration, so a retry can wire itself again', async () => {
    const first = buildSession();
    await internals.registerSessionWithLayout(first);
    await internals.setupSessionListeners(first);
    expect(internals.sessionListenerRefs.has(SESSION_ID)).toBe(true);

    const firstRefs = internals.sessionListenerRefs.get(SESSION_ID);
    await internals.discardPartiallyBuiltSession(SESSION_ID);
    expect(internals.sessionListenerRefs.has(SESSION_ID)).toBe(false);

    // The retry reuses the id by design. `setupSessionListeners()` returns early
    // while the refs are still there, so a session built now would run blind: no
    // terminal output, no status updates, no exit broadcast. Asserting a DIFFERENT
    // refs object is what distinguishes wiring the retry from finding the corpse
    // of the first attempt still in place.
    const retry = buildSession();
    await internals.registerSessionWithLayout(retry);
    await internals.setupSessionListeners(retry);
    const retryRefs = internals.sessionListenerRefs.get(SESSION_ID);
    expect(retryRefs).toBeDefined();
    expect(retryRefs).not.toBe(firstRefs);
  });

  it('forgets the run-summary tracker', async () => {
    const session = buildSession();
    await internals.registerSessionWithLayout(session);
    await internals.setupSessionListeners(session);
    // The tracker holds no timer of its own, so dropping the map entry releases it.
    expect(internals.runSummaryTrackers.get(SESSION_ID)).toBeDefined();

    await internals.discardPartiallyBuiltSession(SESSION_ID);
    expect(internals.runSummaryTrackers.has(SESSION_ID)).toBe(false);
  });

  it('does nothing at all for a session it never registered', async () => {
    await expect(internals.discardPartiallyBuiltSession('never-existed')).resolves.toBeUndefined();
  });

  it('persists the stopped company session before releasing its registration', async () => {
    const session = buildSession();
    await internals.registerSessionWithLayout(session);
    try {
      await internals.stopCompanySession(SESSION_ID);
      expect(internals.sessions.has(SESSION_ID)).toBe(false);
      expect(internals.store.getSession(SESSION_ID)).toMatchObject({
        id: SESSION_ID, name: session.name, status: 'stopped', pid: null,
      });
    } finally {
      internals.store.removeSession(SESSION_ID);
    }
  });

  it('retains the original session and observers if Rust refuses its cleanup snapshot', async () => {
    const session = buildSession();
    await internals.registerSessionWithLayout(session);
    await internals.setupSessionListeners(session);
    const refs = internals.sessionListenerRefs.get(SESSION_ID);
    const original = session.toPersistedState();
    internals.store.setSessionFromOwner(session, original);
    const snapshot = vi.spyOn(session, 'toPersistedState')
      .mockReturnValueOnce({ ...original, id: 'different-session' });
    try {
      await expect(internals.stopCompanySession(SESSION_ID)).rejects.toThrow(/Original persisted Session changed/);
      expect(internals.sessions.get(SESSION_ID)).toBe(session);
      expect(internals.sessionListenerRefs.get(SESSION_ID)).toBe(refs);
      expect(internals.store.getSession(SESSION_ID)).toEqual(JSON.parse(JSON.stringify(original)));
      await internals.stopCompanySession(SESSION_ID);
      expect(internals.sessions.has(SESSION_ID)).toBe(false);
    } finally {
      snapshot.mockRestore();
      internals.store.removeSession(SESSION_ID);
    }
  });

  it.each(['timer', 'shutdown flush'])('publishes a deferred snapshot only for the original registration through %s', async (trigger) => {
    const session = buildSession();
    await internals.registerSessionWithLayout(session);
    const snapshot = vi.spyOn(session, 'toPersistedState');
    // The scheduler runs on a native clock. Observe a later deadline on a
    // different registration so the test never guesses how long to sleep.
    const marker = buildSession('77aabbccddee1122');
    internals.sessions.set(marker.id, marker);
    try {
      internals.persistSessionState(session);
      internals.sessions.delete(SESSION_ID);
      internals.sessions.set(SESSION_ID, session);
      if (trigger === 'timer') {
        const elapsed = vi.fn();
        internals.sessions.scheduleSnapshot(marker, elapsed);
        await vi.waitFor(() => expect(elapsed).toHaveBeenCalledOnce(), { timeout: 3000 });
      }
      internals.flushPendingSnapshots();
      expect(snapshot).not.toHaveBeenCalled();

      internals.persistSessionState(session);
      internals.persistSessionState(session);
      if (trigger === 'timer') {
        await vi.waitFor(() => expect(snapshot).toHaveBeenCalledOnce(), { timeout: 3000 });
      }
      internals.flushPendingSnapshots();
      internals.flushPendingSnapshots();
      expect(snapshot).toHaveBeenCalledOnce();
      expect(internals.store.getSession(SESSION_ID)).toMatchObject({ id: SESSION_ID, name: session.name });
    } finally {
      internals.sessions.cancelSnapshot(marker.id);
      internals.sessions.delete(marker.id);
      snapshot.mockRestore();
      internals.store.removeSession(SESSION_ID);
    }
  });

  it('cancels a pending snapshot without losing a later save at the same id', async () => {
    const session = buildSession();
    await internals.registerSessionWithLayout(session);
    const canceled = vi.fn();
    const latest = vi.fn();
    internals.sessions.scheduleSnapshot(session, canceled);
    internals.sessions.cancelSnapshot(session.id);
    internals.sessions.flushSnapshots(canceled);
    internals.sessions.scheduleSnapshot(session, latest);
    await vi.waitFor(() => expect(latest).toHaveBeenCalledOnce(), { timeout: 3000 });
    expect(canceled).not.toHaveBeenCalled();
  });

  it('preserves the saved row when registration changes while a live snapshot is assembled', async () => {
    const session = buildSession();
    await internals.registerSessionWithLayout(session);
    const original = session.toPersistedState();
    internals.store.setSessionFromOwner(session, original);
    const snapshot = vi.spyOn(session, 'toPersistedState').mockImplementationOnce(() => {
      internals.sessions.delete(SESSION_ID);
      internals.sessions.set(SESSION_ID, session);
      return { ...original, name: 'stale name' };
    });
    try {
      expect(internals._persistSessionStateNow(session)).toBe(false);
      expect(internals.store.getSession(SESSION_ID)?.name).toBe(original.name);
      expect(internals._persistSessionStateNow(session)).toBe(true);
    } finally {
      snapshot.mockRestore();
      internals.store.removeSession(SESSION_ID);
    }
  });

  it.each(['provider', 'container', 'registration'] as const)(
    'keeps a replacement laptop viewer when the %s changes during the Engine lookup',
    async change => {
      const containerName = 'a'.repeat(64);
      const viewer = new Session({
        id: SESSION_ID, workingDir: WORKSPACE, mode: 'shell', useMux: false,
        docker: {
          hostId: 'boxed-runtime', label: 'Fixture', engine: 'docker', image: 'fixture', containerName,
          hostWorkspacePath: WORKSPACE, containerWorkdir: '/workspace', network: 'none', owned: false,
          mountCredentials: false, hooksEnabled: false, resumeOnStart: false,
          continuation: {
            employeeId: 'employee', operationId: 'original', sessionGeneration: 1,
            clientManifestDigest: 'c'.repeat(64), apiUrl: 'https://office.invalid',
          },
        },
      });
      await internals.registerSessionWithLayout(viewer);
      await internals.setupSessionListeners(viewer);
      const refs = internals.sessionListenerRefs.get(SESSION_ID);
      const stop = vi.spyOn(viewer, 'stop');
      const absent = async (id: string) => {
        expect(id).toBe(containerName);
        if (change === 'provider') viewer['_invalidateWorkspaceHooks']();
        if (change === 'container') viewer.docker!.containerName = 'b'.repeat(64);
        if (change === 'registration') {
          internals.sessions.delete(SESSION_ID);
          internals.sessions.set(SESSION_ID, viewer);
        }
        return true;
      };
      try {
        await expect(server.discardAbsentLaptopView(SESSION_ID, absent)).rejects.toThrow(/session changed/);
        expect(stop).not.toHaveBeenCalled();
        expect(internals.sessions.get(SESSION_ID)).toBe(viewer);
        expect(internals.sessionListenerRefs.get(SESSION_ID)).toBe(refs);
        viewer.docker!.containerName = containerName;
        await server.discardAbsentLaptopView(SESSION_ID, async id => id === containerName);
        expect(internals.sessions.has(SESSION_ID)).toBe(false);
      } finally {
        stop.mockRestore();
        if (internals.sessions.get(SESSION_ID) === viewer) await internals.cleanupSession(SESSION_ID, false);
      }
    }
  );

  it('retains a native attempt and its observers when generic cleanup has no original stop authority', async () => {
    vi.stubEnv('REVERIE_WORKER_SOCKET', '/run/synthetic-discard-worker.sock');
    const session = buildSession();
    await internals.registerSessionWithLayout(session);
    await internals.setupSessionListeners(session);
    const refs = internals.sessionListenerRefs.get(SESSION_ID);
    const started = internals.runSummaryTrackers.get(SESSION_ID)!.getRecentEvents(1)[0]!.id;
    const stop = vi.spyOn(session, 'stop');
    const kill = vi.spyOn(mux, 'killSession');
    try {
      await expect(internals.discardPartiallyBuiltSession(SESSION_ID)).rejects.toThrow(
        /original provider stop authority/
      );
      expect(stop).not.toHaveBeenCalled();
      expect(kill).not.toHaveBeenCalled();
      expect(internals.sessions.get(SESSION_ID)).toBe(session);
      expect(internals.sessionListenerRefs.get(SESSION_ID)).toBe(refs);
      expect(internals.runSummaryTrackers.get(SESSION_ID)?.getRecentEvents(1)[0]?.id).toBe(started);
    } finally {
      vi.unstubAllEnvs();
      vi.restoreAllMocks();
      await internals.cleanupSession(SESSION_ID, false);
      await session.stop(false);
    }
  });

  it('does not fall back to a SID kill or discard observers after an uncertain original stop', async () => {
    const session = buildSession();
    await internals.registerSessionWithLayout(session);
    await internals.setupSessionListeners(session);
    const refs = internals.sessionListenerRefs.get(SESSION_ID);
    const started = internals.runSummaryTrackers.get(SESSION_ID)!.getRecentEvents(1)[0]!.id;
    const stop = vi.spyOn(session, 'stop').mockRejectedValueOnce(new Error('Synthetic original stop outcome unknown'));
    const kill = vi.spyOn(mux, 'killSession');
    try {
      await expect(internals.discardPartiallyBuiltSession(SESSION_ID)).rejects.toThrow(/stop outcome unknown/);
      expect(stop).toHaveBeenCalledOnce();
      expect(kill).not.toHaveBeenCalled();
      expect(internals.sessions.get(SESSION_ID)).toBe(session);
      expect(internals.sessionListenerRefs.get(SESSION_ID)).toBe(refs);
      expect(internals.runSummaryTrackers.get(SESSION_ID)?.getRecentEvents(1)[0]?.id).toBe(started);
    } finally {
      vi.restoreAllMocks();
      await internals.cleanupSession(SESSION_ID, false);
      await session.stop(false);
    }
  });

  it('blocks replacement registration until the original cleanup finishes', async () => {
    const original = buildSession();
    const replacement = buildSession();
    await internals.registerSessionWithLayout(original);
    await internals.setupSessionListeners(original);
    let release!: () => void;
    let started!: () => void;
    const entered = new Promise<void>((resolve) => {
      started = resolve;
    });
    const gate = new Promise<void>((resolve) => {
      release = resolve;
    });
    const actualStop = original.stop.bind(original);
    const stopped = vi.spyOn(original, 'stop').mockImplementationOnce(async (...args) => {
      started();
      await gate;
      await actualStop(...args);
    });
    const cleanup = internals.discardPartiallyBuiltSession(SESSION_ID);
    try {
      await entered;
      await expect(internals.registerSessionWithLayout(replacement)).rejects.toThrow(/cleanup is in progress/);
      expect(internals.sessions.get(SESSION_ID)).toBe(original);
      release();
      await cleanup;
      await internals.registerSessionWithLayout(replacement);
      await internals.setupSessionListeners(replacement);
      expect(internals.sessions.get(SESSION_ID)).toBe(replacement);
      expect(internals.sessionListenerRefs.has(SESSION_ID)).toBe(true);
      expect(stopped).toHaveBeenCalledOnce();
    } finally {
      release();
      await cleanup.catch(() => {});
      stopped.mockRestore();
    }
  });

  it('retains a same-ID successor if it appears while the original transport stop is pending', async () => {
    const original = buildSession();
    const replacement = buildSession();
    await internals.registerSessionWithLayout(original);
    await internals.setupSessionListeners(original);
    const refs = internals.sessionListenerRefs.get(SESSION_ID);
    const started = internals.runSummaryTrackers.get(SESSION_ID)!.getRecentEvents(1)[0]!.id;
    const stop = vi.spyOn(original, 'stop').mockImplementationOnce(async () => {
      // Simulate another producer publishing while the original I/O is pending.
      internals.sessions.set(SESSION_ID, replacement);
    });
    const replacementStop = vi.spyOn(replacement, 'stop');
    const kill = vi.spyOn(mux, 'killSession');
    try {
      await expect(internals.discardPartiallyBuiltSession(SESSION_ID, 'current')).rejects.toThrow(/original session changed/);
      expect(stop).toHaveBeenCalledOnce();
      expect(replacementStop).not.toHaveBeenCalled();
      expect(kill).not.toHaveBeenCalled();
      expect(internals.sessions.get(SESSION_ID)).toBe(replacement);
      expect(internals.sessionListenerRefs.get(SESSION_ID)).toBe(refs);
      expect(internals.runSummaryTrackers.get(SESSION_ID)?.getRecentEvents(1)[0]?.id).toBe(started);
    } finally {
      vi.restoreAllMocks();
      // Only the fixture restores its original object to detach its observers.
      internals.sessions.set(SESSION_ID, original);
      await internals.discardPartiallyBuiltSession(SESSION_ID);
      await replacement.stop(false);
    }
  });

  it('does not install stale observers after an asynchronous setting read', async () => {
    const original = buildSession();
    const replacement = buildSession();
    await internals.registerSessionWithLayout(original);
    let release!: (enabled: boolean) => void;
    const gate = new Promise<boolean>((resolve) => {
      release = resolve;
    });
    const setting = vi.spyOn(internals, 'isImageWatcherEnabled').mockReturnValueOnce(gate);
    const wiring = internals.setupSessionListeners(original);
    try {
      await Promise.resolve();
      expect(setting).toHaveBeenCalledTimes(1);
      internals.sessions.set(SESSION_ID, replacement);
      release(false);
      await wiring;
      expect(internals.sessionListenerRefs.has(SESSION_ID)).toBe(false);
      expect(internals.runSummaryTrackers.has(SESSION_ID)).toBe(false);
      expect(original.listenerCount('data')).toBe(0);
      await internals.setupSessionListeners(replacement);
      expect(internals.sessionListenerRefs.has(SESSION_ID)).toBe(true);
    } finally {
      release(false);
      await wiring;
      setting.mockRestore();
      await original.stop(false);
    }
  });

  it('leaves the replacement observers intact when an old exit callback arrives', async () => {
    const original = buildSession();
    const replacement = buildSession();
    await internals.registerSessionWithLayout(original);
    await internals.setupSessionListeners(original);
    const staleExit = original.listeners('exit')[0]!;
    try {
      internals.sessions.set(SESSION_ID, replacement);
      await internals.setupSessionListeners(replacement);
      const replacementRefs = internals.sessionListenerRefs.get(SESSION_ID);
      const replacementStarted = internals.runSummaryTrackers.get(SESSION_ID)!.getRecentEvents(1)[0]!.id;
      expect(replacement.listenerCount('exit')).toBe(1);
      expect(original.listenerCount('exit')).toBe(0);

      staleExit(42);
      expect(replacement.listenerCount('exit')).toBe(1);
      expect(internals.sessionListenerRefs.get(SESSION_ID)).toBe(replacementRefs);
      expect(internals.runSummaryTrackers.get(SESSION_ID)?.getRecentEvents(1)[0]?.id).toBe(replacementStarted);
    } finally {
      await original.stop(false);
    }
  });

  it('joins the pending listener setup instead of returning before listeners attach', async () => {
    const session = buildSession();
    await internals.registerSessionWithLayout(session);
    let release!: (enabled: boolean) => void;
    const gate = new Promise<boolean>((resolve) => { release = resolve; });
    const setting = vi.spyOn(internals, 'isImageWatcherEnabled').mockReturnValue(gate);
    const first = internals.setupSessionListeners(session);
    const ready = vi.fn(() => session.listenerCount('exit'));
    const second = internals.setupSessionListeners(session).then(ready);
    try {
      await Promise.resolve();
      expect(ready).not.toHaveBeenCalled();
      expect(setting).toHaveBeenCalledTimes(1);
      release(false);
      await first;
      expect(await second).toBe(1);
    } finally {
      release(false);
      await Promise.allSettled([first, second]);
      setting.mockRestore();
    }
  });

  it('also removes the original session after startup layout reconciliation has completed', async () => {
    internals.tabLayouts.markRestorationComplete();
    const session = buildSession();
    await internals.registerSessionWithLayout(session);
    await internals.setupSessionListeners(session);

    await internals.discardPartiallyBuiltSession(SESSION_ID);

    expect(internals.sessions.has(SESSION_ID)).toBe(false);
    expect(internals.sessionListenerRefs.has(SESSION_ID)).toBe(false);
    expect(internals.runSummaryTrackers.has(SESSION_ID)).toBe(false);
  });

  it('removes the tab when startup completes while rollback is waiting for the owner lock', async () => {
    const pendingServer = new WebServer(0, false, true);
    const pending = pendingServer as unknown as ServerInternals;
    const session = buildSession();
    await pending.registerSessionWithLayout(session);
    let entered!: () => void;
    let release!: () => void;
    const acquired = new Promise<void>((resolve) => {
      entered = resolve;
    });
    const gate = new Promise<void>((resolve) => {
      release = resolve;
    });
    const lock = pending.tabLayouts.withOwner(SINGLE_USER_LAYOUT_OWNER, async () => {
      entered();
      await gate;
    });
    let cleanup: Promise<void> | undefined;
    try {
      await acquired;
      cleanup = pending.discardPartiallyBuiltSession(SESSION_ID);
      pending.tabLayouts.markRestorationComplete();
      release();
      await lock;
      await cleanup;
      expect(pending.sessions.has(SESSION_ID)).toBe(false);
      const layout = pending.store.getTabLayout(SINGLE_USER_LAYOUT_OWNER);
      expect(layout?.ungrouped.some((ref) => ref.id === SESSION_ID)).toBe(false);
    } finally {
      release();
      await lock;
      await cleanup?.catch(() => {});
      await pendingServer.stop();
    }
  });

  it.each(['replacement', 'reinserted original'])('refuses stale tab publication after %s', async (change) => {
    const original = buildSession();
    const successor = buildSession();
    let entered!: () => void;
    let release!: () => void;
    const reading = new Promise<void>((resolve) => {
      entered = resolve;
    });
    const gate = new Promise<void>((resolve) => {
      release = resolve;
    });
    const readWebviews = internals.tabLayouts.deps.readWebviews.bind(internals.tabLayouts.deps);
    const read = vi.spyOn(internals.tabLayouts.deps, 'readWebviews').mockImplementationOnce(async () => {
      entered();
      await gate;
      return readWebviews();
    });
    const publication = vi.spyOn(internals.store, 'commitTabLayoutProjection');
    const registration = internals.registerSessionWithLayout(original);
    try {
      await reading;
      expect(internals.sessions.get(SESSION_ID)).toBe(original);
      internals.sessions.set(SESSION_ID, successor);
      const current = change === 'replacement' ? successor : original;
      if (current === original) internals.sessions.set(SESSION_ID, original);
      release();
      await expect(registration).rejects.toThrow(/registration changed/);
      expect(internals.sessions.get(SESSION_ID)).toBe(current);
      expect(publication).not.toHaveBeenCalled();
    } finally {
      release();
      await registration.catch(() => {});
      read.mockRestore();
      publication.mockRestore();
      await original.stop(false);
    }
  });

  it.skipIf(process.platform !== 'linux').each([
    'candidate', 'ordinary', 'missing receipt', 'same PID', 'false acknowledgement',
  ])(
    'joins the real exit callback and verifies reaping of the original direct PTY for %s stops',
    async scenario => {
      vi.stubEnv('REVERIE_WORKER_SOCKET', '');
      // Node's REPL is the disposable shell: no user shell startup files or model
      // provider is run. The actual Session/Store/PTY and exit callback are used.
      vi.stubEnv('SHELL', process.execPath);
      const publicationStore = new StateStore(join(WORKSPACE, `original-pty-${randomUUID()}.json`));
      const session = new Session({
        id: 'original-local-cleanup',
        mode: 'shell',
        workingDir: WORKSPACE,
        useMux: false,
        publicationStore,
      });
      const exited = vi.fn();
      session.on('exit', exited);
      let dispose: (() => Promise<void>) | undefined;
      try {
        await session.startShell();
        const pid = session.pid;
        expect(pid).not.toBeNull();
        const original = nativeOffice().officeCaptureConsolePty(pid!);
        expect(original?.current()).toBe(true);

        const client = session['ptyProcess'];
        if (!(client instanceof DirectConsolePty) || !client.stopAuthority) throw Error('Missing original shell');
        const child = client.stopAuthority;
        dispose = async () => {
          if (child.current()) await child.stop(() => true, true);
        };
        if (scenario !== 'candidate' && scenario !== 'ordinary') {
          session.addChildAgentId('retained');
          const intercept = scenario === 'false acknowledgement';
          const subject = intercept ? child : client;
          const key = intercept ? 'stop' : 'stopAuthority';
          const originalDescriptor = Object.getOwnPropertyDescriptor(subject, key);
          // A second capture can point to the same live PID but owns no exit callback.
          const value = intercept ? async () => true : scenario === 'same PID' ? original : undefined;
          try {
            Object.defineProperty(subject, key, { value, configurable: true });
            await expect(session.stop()).rejects.toThrow(/original PTY/);
            expect(original?.current()).toBe(true);
            expect(session['ptyProcess']).toBe(client);
            expect(session.childAgentIds).toEqual(['retained']);
            expect(exited).not.toHaveBeenCalled();
          } finally {
            if (originalDescriptor) Object.defineProperty(subject, key, originalDescriptor);
            else Reflect.deleteProperty(subject, key);
          }
        }
        const stop = scenario === 'candidate' ? session.captureCleanupStop(() => true).stop : () => session.stop();
        await expect(stop()).resolves.toBeUndefined();

        expect(original?.reaped()).toBe(true);
        expect(exited).toHaveBeenCalledOnce();
        expect(session.pid).toBeNull();
      } finally {
        try {
          await dispose?.();
          await session.stop(true);
          await publicationStore.saveNowAsync();
        } finally {
          vi.unstubAllEnvs();
        }
      }
    }
  );
});
