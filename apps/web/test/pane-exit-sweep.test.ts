/**
 * @fileoverview The clean-exit sweep (Ark0N/Codeman#446, part 2).
 *
 * A session whose agent the user ended with `/exit` is closed the way the X
 * button closes it, so finished sessions stop piling up on the board. A crashed
 * agent keeps its row, marked with the exit code.
 *
 * Each rule pinned here guards against a specific wrong close:
 *
 *  1. **Only an explicit numeric 0 is clean.** On tmux 3.2a a SIGKILLed pane
 *     reports neither a status nor a signal, so an absent status is the
 *     crashed-agent case, not the clean one.
 *  2. **Two agreeing reads, not one.** A single reading can describe a pane
 *     that is about to be revived.
 *  3. **Never while a start or attach is in flight.** The dead-pane respawn in
 *     `_setupOrAttachMuxSession()` revives an exited pane on purpose, and the
 *     pane reads as dead until it finishes.
 *  4. **Only local mux-backed sessions.** A remote session's local pane is its
 *     ssh client, whose death may be a transport drop.
 *
 * Port: ephemeral
 */
import { sessionTerminal } from './helpers/session-terminal.js';
import { registeredMuxFixture } from './helpers/registered-mux-fixture.js';
import { nativeOffice } from '../src/owner-auth/native-module.js';
import { randomUUID } from 'node:crypto';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { Session } from '../src/session.js';
import { WebServer } from '../src/web/server.js';
import type { PaneExit, SessionRemote } from '../src/types.js';
import type { MuxSession, TerminalMultiplexer } from '../src/mux-interface.js';
import {
  CLEAN_EXIT_CLOSE_REASON,
  isCleanPaneExit,
} from '../src/pane-exit-sweep.js';

const AT = 1_700_000_000_000;

describe('isCleanPaneExit', () => {
  it('accepts an explicit status of 0 with no signal', () => {
    expect(isCleanPaneExit({ status: 0, at: AT })).toBe(true);
  });

  it('refuses an absent status, which is how a SIGKILL presents on tmux 3.2a', () => {
    expect(isCleanPaneExit({ at: AT })).toBe(false);
  });

  it('refuses a non-zero status', () => {
    expect(isCleanPaneExit({ status: 1, at: AT })).toBe(false);
    expect(isCleanPaneExit({ status: 137, at: AT })).toBe(false);
  });

  it('refuses any reported signal, even beside a 0', () => {
    expect(isCleanPaneExit({ signal: 9, at: AT })).toBe(false);
    expect(isCleanPaneExit({ status: 0, signal: 15, at: AT })).toBe(false);
  });

  it('refuses an unknown exit', () => {
    expect(isCleanPaneExit(undefined)).toBe(false);
  });
});

describe('native session close admission', () => {
  const clean = {
    paneExit: { status: 0, at: AT } as PaneExit,
    confirmingReads: 2,
    paneLifecycleInFlight: false,
    closing: false,
    paneStartedAt: 0,
  };

  function shouldCloseCleanlyExitedSession(candidate: typeof clean): boolean {
    const terminal = new (nativeOffice().OfficeSessionTerminal)({
      docker: false,
      remote: false,
      workerSocket: false,
      discovered: false,
      dockerContinuation: false,
      restoredHold: false,
    });
    if (candidate.paneStartedAt) {
      terminal.finishLifecycle(terminal.beginLifecycle()!, candidate.paneStartedAt);
    }
    if (candidate.paneLifecycleInFlight) terminal.beginLifecycle();
    terminal.recordExit(true, candidate.paneExit);
    return terminal.takeCleanClose(candidate.confirmingReads, candidate.closing);
  }

  it('keeps a clean exit that lands within the startup window, as a startup failure', () => {
    const justStarted = AT - 10_000 + 1;
    expect(shouldCloseCleanlyExitedSession({ ...clean, paneStartedAt: justStarted, confirmingReads: 9 })).toBe(false);
    // An exit read during the start itself is earlier than the stamp.
    expect(shouldCloseCleanlyExitedSession({ ...clean, paneStartedAt: AT + 500, confirmingReads: 9 })).toBe(false);
  });

  it('closes a clean exit once the pane has outlived the startup window', () => {
    const settled = AT - 10_000;
    expect(shouldCloseCleanlyExitedSession({ ...clean, paneStartedAt: settled })).toBe(true);
  });

  it('closes a clean exit that enough reads agreed on', () => {
    expect(shouldCloseCleanlyExitedSession(clean)).toBe(true);
    expect(shouldCloseCleanlyExitedSession({ ...clean, confirmingReads: 5 })).toBe(true);
  });

  it('waits for the second read', () => {
    expect(shouldCloseCleanlyExitedSession({ ...clean, confirmingReads: 1 })).toBe(false);
    expect(shouldCloseCleanlyExitedSession({ ...clean, confirmingReads: 0 })).toBe(false);
  });

  it('leaves a session alone while its pane is being started or revived', () => {
    expect(shouldCloseCleanlyExitedSession({ ...clean, paneLifecycleInFlight: true })).toBe(false);
  });

  it('does not queue a second close for a session already closing', () => {
    expect(shouldCloseCleanlyExitedSession({ ...clean, closing: true })).toBe(false);
  });

  it('keeps a crashed agent however many reads saw it', () => {
    expect(shouldCloseCleanlyExitedSession({ ...clean, paneExit: { status: 137, at: AT }, confirmingReads: 9 })).toBe(
      false
    );
    expect(shouldCloseCleanlyExitedSession({ ...clean, paneExit: { at: AT }, confirmingReads: 9 })).toBe(false);
  });
});

describe('the sweep on a real server', () => {
  // Drives the real `paneExitsUpdated` wiring: the mux reports a reading, the
  // event fires, and the test checks whether the server closed the session.
  let server: WebServer | null = null;

  afterEach(async () => {
    vi.restoreAllMocks();
    await server?.stop?.();
    server = null;
  });

  const remote: SessionRemote = { hostId: 'h1', label: 'box', host: 'box', user: 'dev' } as SessionRemote;

  const addSession = (web: WebServer, extra: Record<string, unknown> = {}) => {
    const id = randomUUID();
    const muxName = `reverie-${id.slice(0, 8)}`;
    const registry = registeredMuxFixture({ sessionId: id, muxName, pid: 4241, mode: 'claude', workingDir: '/tmp' });
    const mux = {
      ...registry,
      isAvailable: () => true,
      killSession: async (sessionId: string) => registry.sessions.delete(sessionId),
    } as unknown as TerminalMultiplexer;
    const session = new Session({
      id,
      workingDir: '/tmp',
      mode: 'claude',
      useMux: true,
      mux,
      muxSession: registry.subject,
      ...extra,
    });
    (web as unknown as { sessions: Map<string, Session> }).sessions.set(session.id, session);
    return { session, muxName };
  };

  /** A server whose mux reports `exit` for every pane, seen by `reads` reads. */
  const build = (exit: PaneExit | undefined, reads: number) => {
    const web = new WebServer(0, false, true);
    server = web;
    const mux = (web as unknown as { mux: Record<string, unknown> }).mux;
    const state = { exit, reads };
    mux.getPaneExit = () => state.exit;
    mux.getPaneExitReadCount = () => (state.exit ? state.reads : 0);
    const tick = () => (mux as unknown as { emit: (e: string) => void }).emit('paneExitsUpdated');
    const cleanup = vi
      .spyOn(web as unknown as { cleanupSession: (...a: unknown[]) => Promise<void> }, 'cleanupSession')
      .mockResolvedValue(undefined);
    return { web, state, tick, cleanup };
  };

  it('closes a cleanly exited session on the second read, with a reason in the lifecycle log', () => {
    const { web, state, tick, cleanup } = build({ status: 0, at: AT }, 1);
    const { session } = addSession(web);

    tick();
    expect(cleanup).not.toHaveBeenCalled();
    // The exit is on the record already, so the tab says "exited (0)" meanwhile.
    expect(session.paneExit).toEqual({ status: 0, at: AT });

    state.reads = 2;
    tick();
    expect(cleanup).toHaveBeenCalledTimes(1);
    expect(cleanup).toHaveBeenCalledWith(session.id, true, CLEAN_EXIT_CLOSE_REASON);
  });

  it('keeps a session whose pane started moments before the clean exit', () => {
    const { web, tick, cleanup } = build({ status: 0, at: AT }, 2);
    const { session } = addSession(web);
    const terminal = sessionTerminal(session);
    terminal.finishLifecycle(terminal.beginLifecycle()!, AT - 2_000);

    tick();
    expect(cleanup).not.toHaveBeenCalled();
    expect(session.paneExit).toEqual({ status: 0, at: AT });
  });

  it('tries each exit once, so a failed close is not retried every tick', () => {
    const { web, tick, cleanup } = build({ status: 0, at: AT }, 2);
    const { session } = addSession(web);

    tick();
    tick();
    tick();
    expect(cleanup).toHaveBeenCalledTimes(1);
    // The spy resolved without removing the session, which is what a failed
    // close looks like from here: the row stays, with its exit badge.
    expect(session.paneExit).toEqual({ status: 0, at: AT });
  });

  it('gives a new exit in the same pane its own attempt', () => {
    const { web, state, tick, cleanup } = build({ status: 0, at: AT }, 2);
    addSession(web);

    tick();
    state.exit = { status: 0, at: AT + 60_000 };
    tick();
    expect(cleanup).toHaveBeenCalledTimes(2);
  });

  it('keeps a crashed agent on the board', () => {
    const { web, tick, cleanup } = build({ status: 137, at: AT }, 5);
    addSession(web);
    tick();
    expect(cleanup).not.toHaveBeenCalled();
  });

  it('keeps an agent whose exit status tmux did not report', () => {
    const { web, tick, cleanup } = build({ at: AT }, 5);
    addSession(web);
    tick();
    expect(cleanup).not.toHaveBeenCalled();
  });

  it('never closes a remote session, whose local pane is only the ssh client', () => {
    const { web, tick, cleanup } = build({ status: 0, at: AT }, 5);
    addSession(web, { remote });
    tick();
    expect(cleanup).not.toHaveBeenCalled();
  });

  it('leaves a session alone while its pane is being revived', () => {
    const { web, tick, cleanup } = build({ status: 0, at: AT }, 5);
    const { session } = addSession(web);
    const terminal = sessionTerminal(session);
    const operation = terminal.beginLifecycle()!;
    tick();
    expect(cleanup).not.toHaveBeenCalled();
    terminal.finishLifecycle(operation, Date.now());
  });

  it('closes nothing when the mux cannot count its reads', () => {
    const { web, tick, cleanup } = build({ status: 0, at: AT }, 5);
    delete (web as unknown as { mux: Record<string, unknown> }).mux.getPaneExitReadCount;
    addSession(web);
    tick();
    expect(cleanup).not.toHaveBeenCalled();
  });

  it('removes the session for real through cleanupSession', async () => {
    // No spy on cleanupSession here: the close runs the same path as the X
    // button, and the session leaves the server's map.
    const web = new WebServer(0, false, true);
    server = web;
    const mux = (web as unknown as { mux: Record<string, unknown> }).mux;
    mux.getPaneExit = () => ({ status: 0, at: AT });
    mux.getPaneExitReadCount = () => 2;
    const { session } = addSession(web);
    const sessions = (web as unknown as { sessions: Map<string, Session> }).sessions;

    (mux as unknown as { emit: (e: string) => void }).emit('paneExitsUpdated');
    await vi.waitFor(() => expect(sessions.has(session.id)).toBe(false));
  });
});

describe('a session the server is closing', () => {
  const session = () =>
    new Session({
      workingDir: '/tmp',
      mode: 'shell',
      useMux: true,
      mux: { getSession: () => undefined, isAvailable: () => true, createSession: vi.fn(), respawnPane: vi.fn() } as unknown as TerminalMultiplexer,
      muxSession: { muxName: 'reverie-aaaa', sessionId: 'aaaa' } as unknown as MuxSession,
    });

  it('refuses to start, so a racing start cannot orphan a tmux session', async () => {
    const s = session();
    s.markClosing(true);
    await expect(s.startInteractive()).rejects.toThrow('Session launch authorization changed');
    await expect(s.startShell()).rejects.toThrow('Session launch authorization changed');
    const mux = (s as unknown as {_mux: TerminalMultiplexer})._mux;
    expect(mux.createSession).not.toHaveBeenCalled();
    expect(mux.respawnPane).not.toHaveBeenCalled();
    expect(s.pid).toBeNull();
  });

  it('is cleared again when the server gives the close up', async () => {
    const web = new WebServer(0, false, true);
    try {
      const s = session();
      const sessions = (web as unknown as { sessions: Map<string, Session> }).sessions;
      sessions.set(s.id, s);
      const internals = web as unknown as {
        _doCleanupSession: (...a: unknown[]) => Promise<void>;
        cleanupSession: (id: string, kill: boolean, reason: string) => Promise<void>;
      };
      let closingDuring = false;
      vi.spyOn(internals, '_doCleanupSession').mockImplementation(async () => {
        closingDuring = sessionTerminal(s).closing;
        throw new Error('layout prune unavailable');
      });

      await expect(internals.cleanupSession(s.id, true, 'test')).rejects.toThrow('layout prune unavailable');
      expect(closingDuring).toBe(true);
      expect(sessionTerminal(s).closing).toBe(false);
    } finally {
      vi.restoreAllMocks();
      await web.stop();
    }
  });
});

describe('the pane lifecycle mark on Session', () => {
  it('is raised for the whole of restartCli and lowered afterwards, even on failure', async () => {
    let seenDuring: boolean | null = null;
    const registry = registeredMuxFixture({
      sessionId: 'aaaa', muxName: 'reverie-aaaa', pid: 4241, mode: 'claude', workingDir: '/tmp',
    });
    const mux = {
      ...registry,
      isAvailable: () => true,
      observeStartupPane: async () => 'live',
      respawnPane: async () => {
        seenDuring = session.paneLifecycleInFlight;
        throw new Error('respawn failed');
      },
      clearPaneExit: () => {},
    } as unknown as TerminalMultiplexer;
    const session = new Session({
      id: registry.subject.sessionId,
      workingDir: '/tmp',
      mode: 'claude',
      useMux: true,
      mux,
      muxSession: registry.subject,
    });

    expect(session.paneLifecycleInFlight).toBe(false);
    await expect(session.restartCli()).rejects.toThrow('respawn failed');
    expect(seenDuring).toBe(true);
    expect(session.paneLifecycleInFlight).toBe(false);
  });
});
