import { describe, it, expect, vi } from 'vitest';
import { MockSession } from './mocks/index.js';
import {
  createSessionListeners,
  attachSessionListeners,
  detachSessionListeners,
  type SessionListenerRefs,
} from '../src/web/session-listener-wiring.js';
import { SseEvent } from '../src/web/sse-events.js';
import { Session } from '../src/session.js';
import { sessionTerminal } from './helpers/session-terminal.js';

function bindInteractiveClient(session: Session) {
  let exit!: (result: { exitCode: number }) => void;
  const client = {
    pid: 100,
    onData: vi.fn(),
    onExit(listener: typeof exit) { exit = listener; },
  };
  Object.assign(session, { ptyProcess: client });
  (session as unknown as { _bindInteractivePty(binding: 'reconnect'): void })._bindInteractivePty('reconnect');
  return (exitCode: number) => exit({ exitCode });
}

describe('interactive PTY recovery', () => {
  it('blocks after the fifth failure, reports one trip and accepts an explicit reset', async () => {
    const session = new Session({ workingDir: '/tmp' });
    const tripped = vi.fn();
    session.on('respawnBreakerTripped', tripped);

    for (let i = 0; i < 4; i++) bindInteractiveClient(session)(1);
    expect(session.respawnBlocked).toBe(false);
    expect(tripped).not.toHaveBeenCalled();

    bindInteractiveClient(session)(1);
    expect(session.respawnBlocked).toBe(true);
    expect(session.status).toBe('error');
    expect(session.toState().respawnBlocked).toBe(true);
    expect(tripped).toHaveBeenCalledExactlyOnceWith({ count: 5 });
    await expect(session.startInteractive()).rejects.toThrow('circuit breaker tripped');

    bindInteractiveClient(session)(0);
    expect(session.status).toBe('error');
    expect(tripped).toHaveBeenCalledTimes(1);
    session.resetRespawnBreaker();
    expect(session.respawnBlocked).toBe(false);
    bindInteractiveClient(session)(1);
    expect(session.respawnBlocked).toBe(false);
    expect(tripped).toHaveBeenCalledTimes(1);
  });

  it('ignores exits from a displaced client and clears the window on normal exit', () => {
    const session = new Session({ workingDir: '/tmp' });
    const old = bindInteractiveClient(session);
    const current = bindInteractiveClient(session);
    for (let i = 0; i < 5; i++) old(1);
    expect(session.respawnBlocked).toBe(false);
    expect(session.pid).toBe(100);
    current(0);
    expect(session.pid).toBeNull();

    for (let i = 0; i < 4; i++) bindInteractiveClient(session)(1);
    bindInteractiveClient(session)(0);
    bindInteractiveClient(session)(1);
    expect(session.respawnBlocked).toBe(false);
  });

  it.each(['attachmentRequested', 'terminal', 'output', 'tail'] as const)(
    'retires the old output when %s rebinds the same client', (step) => {
      const session = new Session({ workingDir: '/tmp', mode: 'shell', useMux: false });
      const output: ((text: string) => void)[] = [];
      const exits: ((result: { exitCode: number }) => void)[] = [];
      const client = {
        pid: 100,
        onData(listener: (typeof output)[number]) { output.push(listener); },
        onExit(listener: (typeof exits)[number]) { exits.push(listener); },
      };
      Object.assign(session, { ptyProcess: client });
      const transport = session as unknown as {
        _bindInteractivePty(binding: 'reconnect'): void;
        _answerFirstRunScreen(): void;
        _detectInteractiveActivity(text: string): void;
        _dispatchInteractiveParserData(text: string, client: unknown): void;
      };
      const bind = () => transport._bindInteractivePty('reconnect');
      const screen = vi.spyOn(transport, '_answerFirstRunScreen').mockImplementation(() => {});
      const activity = vi.spyOn(transport, '_detectInteractiveActivity').mockImplementation(() => {});
      const parser = vi.spyOn(transport, '_dispatchInteractiveParserData').mockImplementation(() => {});
      const published = vi.fn(), attached = vi.fn(), exit = vi.fn();
      session.on('output', published);
      session.on('attachmentRequested', attached);
      session.on('exit', exit);
      bind();
      session.once(step === 'tail' ? 'terminal' : step, bind);
      if (step === 'tail') {
        output[0]!('\x1b[');
        exits[0]!({ exitCode: 1 });
      } else {
        output[0]!(step === 'attachmentRequested'
          ? 'reverie://attach?path=/tmp/a.pdf\nreverie://attach?path=/tmp/b.pdf'
          : 'old');
      }
      expect(output).toHaveLength(2);
      expect(attached).toHaveBeenCalledTimes(step === 'attachmentRequested' ? 1 : 0);
      expect(published).toHaveBeenCalledTimes(step === 'output' ? 1 : 0);
      expect(screen).not.toHaveBeenCalled();
      expect(activity).not.toHaveBeenCalled();
      expect(parser).not.toHaveBeenCalled();
      output[0]!('late');
      exits[0]!({ exitCode: 1 });
      expect(exit).not.toHaveBeenCalled();
      output[1]!('current');
      expect(published).toHaveBeenLastCalledWith('current');
      expect(screen).toHaveBeenCalledOnce();
      expect(activity).toHaveBeenCalledExactlyOnceWith('current');
      expect(parser).toHaveBeenCalledOnce();
      exits[1]!({ exitCode: 0 });
      expect(exit).toHaveBeenCalledExactlyOnceWith(0);
    },
  );

  it('does not join a split control from a retired client to the next output', () => {
    const terminal = sessionTerminal(new Session({ workingDir: '/tmp' }));
    terminal.bindClient('interactive', terminal.stageClient());
    terminal.filterOutput('\x1b[?1000h', 'strip-full');
    expect(terminal.mouseTracking).toBe(true);
    expect(terminal.filterOutput('\x1b[?104', 'strip-full').deferred).toBe(true);
    terminal.bindClient('interactive', terminal.stageClient());
    const result = terminal.filterOutput('9hcurrent', 'strip-full');
    expect(result.text ?? '9hcurrent').toBe('9hcurrent');
    expect(terminal.mouseTracking).toBe(true);
  });

  it('publishes exit only from the latest subscription to the same client', () => {
    const session = new Session({ workingDir: '/tmp' });
    const exits: Array<(result: { exitCode: number }) => void> = [];
    const client = {
      pid: 100,
      onData: vi.fn(),
      onExit(listener: (typeof exits)[number]) { exits.push(listener); },
    };
    const published = vi.fn();
    session.on('exit', published);
    Object.assign(session, { ptyProcess: client });
    const transport = session as unknown as { _bindInteractivePty(binding: 'reconnect'): void };
    transport._bindInteractivePty('reconnect');
    transport._bindInteractivePty('reconnect');

    exits[0]!({ exitCode: 1 });
    expect(session.pid).toBe(100);
    expect(published).not.toHaveBeenCalled();
    exits[1]!({ exitCode: 0 });
    exits[1]!({ exitCode: 0 });
    expect(session.pid).toBeNull();
    expect(published).toHaveBeenCalledExactlyOnceWith(0);
  });

  it('rejects a retired shell readiness receipt and accepts the replacement once', async () => {
    const terminal = sessionTerminal(new Session({ workingDir: '/tmp', mode: 'shell' }));
    const retired = terminal.armShellSettle(performance.now())!;
    const current = terminal.armShellSettle(performance.now())!;
    await expect(retired.wait()).resolves.toBe(false);
    expect(terminal.finishLaunchSettle(retired, false, false, false, performance.now())).toBeFalsy();
    await expect(current.wait()).resolves.toBe(true);
    const finished = terminal.finishLaunchSettle(current, false, false, false, performance.now());
    expect(finished).toEqual({ announceIdle: true, refresh: false });
    expect(terminal.finishLaunchSettle(current, false, false, false, performance.now())).toBeFalsy();
  });
});

describe('trip observability through the REAL listener wiring (COD-118)', () => {
  // Mirrors the server: refs map + removeSessionListenerRefs (called by the wiring
  // exit handler on EVERY PTY exit) detaching all listeners, and an idempotent
  // setup() like WebServer.setupSessionListeners that the re-attach routes
  // (/interactive, /shell) now re-run.
  function makeHarness() {
    const session = new MockSession('wiring-breaker-session');
    const refsMap = new Map<string, SessionListenerRefs>();
    const deps = {
      broadcast: vi.fn(),
      batchTerminalData: vi.fn(),
      batchTaskUpdate: vi.fn(),
      broadcastSessionStateDebounced: vi.fn(),
      sendPushNotifications: vi.fn(),
      persistSessionState: vi.fn(),
      getSessionStateWithRespawn: vi.fn(() => ({ id: session.id })),
      getRunSummaryTracker: vi.fn(() => undefined),
      stopTranscriptWatcher: vi.fn(),
      cleanupSessionBatches: vi.fn(),
      cancelPersistDebounce: vi.fn(),
      removeRunSummaryTracker: vi.fn(),
      // Same as server.ts removeSessionListenerRefs: detach ALL wiring listeners.
      removeSessionListenerRefs: (id: string) => {
        const refs = refsMap.get(id);
        if (refs) detachSessionListeners(session as unknown as Session, refs);
        refsMap.delete(id);
      },
      cleanupRespawnOnExit: vi.fn(),
      getStore: vi.fn(),
      registerAttachment: vi.fn(async () => {}),
    };
    const setup = () => {
      if (refsMap.has(session.id)) return; // idempotence guard, as in server.ts
      const refs = createSessionListeners(
        session as unknown as Session,
        deps as unknown as Parameters<typeof createSessionListeners>[1]
      );
      refsMap.set(session.id, refs);
      attachSessionListeners(session as unknown as Session, refs);
    };
    return { session, deps, setup };
  }

  it('every PTY exit detaches ALL wiring listeners (the gap the re-attach routes must close)', () => {
    const { session, setup } = makeHarness();
    setup(); // session-create wiring
    expect(session.listenerCount('respawnBreakerTripped')).toBe(1);
    session.emit('exit', 1);
    // After exit #1 the trip listener is gone — a later trip would be unobserved.
    expect(session.listenerCount('respawnBreakerTripped')).toBe(0);
    expect(session.listenerCount('terminal')).toBe(0);
  });

  it('re-running setup() after each exit keeps the 5th-exit trip observable (SSE + push + persist)', () => {
    const { session, deps, setup } = makeHarness();
    setup(); // session-create wiring
    // Exits 1–4: each detaches the wiring; the /interactive re-attach re-wires it.
    for (let i = 1; i <= 4; i++) {
      session.emit('exit', 1);
      setup(); // what the fixed re-attach routes now do
    }
    // 5th rapid non-zero exit: the real Session emits respawnBreakerTripped
    // (inside its onExit handler) BEFORE emitting 'exit'.
    session.emit('respawnBreakerTripped', { count: 5 });
    session.emit('exit', 1);

    expect(deps.broadcast).toHaveBeenCalledWith(SseEvent.SessionRespawnBreakerTripped, {
      sessionId: session.id,
      count: 5,
    });
    expect(deps.sendPushNotifications).toHaveBeenCalledWith(
      SseEvent.SessionRespawnBreakerTripped,
      expect.objectContaining({ sessionId: session.id, count: 5 })
    );
    expect(deps.persistSessionState).toHaveBeenCalled();
  });

  it('setup() is idempotent — re-running while still wired must not double-attach', () => {
    const { session, setup } = makeHarness();
    setup();
    setup(); // e.g. POST /interactive on a freshly created session
    expect(session.listenerCount('respawnBreakerTripped')).toBe(1);
    expect(session.listenerCount('exit')).toBe(1);
  });
});

describe('push template registration (COD-118)', () => {
  it('SessionRespawnBreakerTripped has a PUSH_EVENT_MAP entry (sendPushNotifications silently no-ops without one)', async () => {
    const { WebServer } = await import('../src/web/server.js');
    const map = (WebServer as unknown as Record<string, Record<string, { title: string; urgency: string }>>)[
      'PUSH_EVENT_MAP'
    ];
    expect(map).toBeDefined();
    const entry = map[SseEvent.SessionRespawnBreakerTripped];
    expect(entry).toBeDefined();
    expect(entry.urgency).toBe('critical');
    expect(entry.title.length).toBeGreaterThan(0);
  });
});
