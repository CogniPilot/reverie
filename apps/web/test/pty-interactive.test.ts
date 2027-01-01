/**
 * @fileoverview Unit tests for Session state management
 *
 * Tests Session object lifecycle, state transitions, and buffer management.
 * Exercises in-memory state and one local shell. No provider CLI is spawned.
 *
 * Port: N/A (no server or real processes needed)
 */

import { once } from 'node:events';
import { describe, it, expect } from 'vitest';
import { Session } from '../src/session.js';
import { sessionTerminal } from './helpers/session-terminal.js';

describe('Session State Management', () => {
  const testDir = '/tmp';

  it('should start in idle state', () => {
    const session = new Session({ workingDir: testDir });
    expect(session.status).toBe('idle');
    expect(session.isIdle()).toBe(true);
    expect(session.isBusy()).toBe(false);
  });

  it('should provide state snapshots', () => {
    const session = new Session({ workingDir: testDir });

    const state = session.toState();
    expect(state).toHaveProperty('id');
    expect(state).toHaveProperty('pid');
    expect(state).toHaveProperty('status');
    expect(state).toHaveProperty('workingDir');
    expect(state).toHaveProperty('createdAt');
    expect(state).toHaveProperty('lastActivityAt');

    const detailedState = session.toDetailedState();
    expect(detailedState).toHaveProperty('totalCost');
    expect(detailedState).toHaveProperty('textOutput');
    expect(detailedState).toHaveProperty('terminalBuffer');
    expect(detailedState).toHaveProperty('messageCount');
  });

  it('should have empty buffers initially', () => {
    const session = new Session({ workingDir: testDir });
    expect(session.terminalBuffer).toBe('');
    expect(session.textOutput).toBe('');
    expect(session.errorBuffer).toBe('');
  });

  it('should clear buffers', () => {
    const session = new Session({ workingDir: testDir });
    session.clearBuffers();
    expect(session.terminalBuffer).toBe('');
    expect(session.textOutput).toBe('');
    expect(session.errorBuffer).toBe('');
  });

  it('should track working directory', () => {
    const session = new Session({ workingDir: '/home/test/project' });
    expect(session.workingDir).toBe('/home/test/project');
  });

  it('should generate unique session IDs', () => {
    const session1 = new Session({ workingDir: testDir });
    const session2 = new Session({ workingDir: testDir });
    expect(session1.id).not.toBe(session2.id);
  });

  it('should accept custom session names', () => {
    const session = new Session({ workingDir: testDir, name: 'My Session' });
    expect(session.name).toBe('My Session');
  });

  it('should use specified mode', () => {
    const claudeSession = new Session({ workingDir: testDir, mode: 'claude' });
    expect(claudeSession.mode).toBe('claude');

    const shellSession = new Session({ workingDir: testDir, mode: 'shell' });
    expect(shellSession.mode).toBe('shell');
  });

  it.each(['withdrawn', 'exited', 'replaced'] as const)(
    'stops returning the transport when the native client is %s', change => {
      const session = new Session({ workingDir: testDir, mode: 'shell' });
      const adapter = session as unknown as { ptyProcess: object | null };
      const terminal = sessionTerminal(session);
      const client = { pid: 52 };
      adapter.ptyProcess = client;
      expect(adapter.ptyProcess).toBe(client);
      const slot = terminal.clientSlot!;
      if (change === 'withdrawn') terminal.clearClient(slot);
      if (change === 'exited') {
        const claim = terminal.bindClient('shell', slot);
        expect(terminal.beginClientExit(claim)).toBeTruthy();
        expect(adapter.ptyProcess).toBe(client);
        expect(terminal.finishClientExit(claim, false, false, 0, performance.now())).toBeTruthy();
      }
      if (change === 'replaced') terminal.stageClient();
      expect(adapter.ptyProcess).toBeNull();
    },
  );

  it('refuses late observation and withdrawal even when the same client is installed again', () => {
    const session = new Session({ workingDir: testDir });
    const terminal = sessionTerminal(session);
    const adapter = session as unknown as { ptyProcess: object | null };
    const client = { pid: 41 };
    adapter.ptyProcess = client;
    const original = terminal.clientSlot!;
    const claim = terminal.bindClient('interactive', original);
    expect(terminal.beginClientExit(claim)).toBeTruthy();
    adapter.ptyProcess = null;
    adapter.ptyProcess = client;
    const current = terminal.clientSlot!;
    expect(current).not.toBe(original);
    expect(() => terminal.reconnectClient(original)).toThrow(/changed/);
    expect(terminal.reconnectClient(current)).toBe(current);
    expect(() => terminal.bindClient('shell', original)).toThrow(/changed/);
    const replacement = terminal.bindClient('shell', current);
    expect(terminal.reconnectClient(current)).toBe(current);
    expect(() => terminal.bindClient('shell', current)).toThrow(/expired/);
    expect(() => terminal.clearClient(original)).toThrow(/changed/);
    expect(terminal.finishClientExit(claim, false, true, 1, performance.now())).toBeFalsy();
    expect(terminal.clientOutputCurrent(replacement)).toBe(true);
    expect(adapter.ptyProcess).toBe(client);
    terminal.clearClient(current);
  });

  it('retires a queued raw write when the same direct handle returns', () => {
    const session = new Session({ workingDir: testDir, mode: 'shell', useMux: false });
    const adapter = session as unknown as { ptyProcess: object | null };
    const writes: string[] = [];
    const client = { pid: 42, write: (text: string) => writes.push(text) };
    adapter.ptyProcess = client;
    const admitted = session.captureInputAdmission();
    expect(admitted()).toBe(true);
    adapter.ptyProcess = null;
    adapter.ptyProcess = client;
    expect(session.write('held', { admitted })).toBe(false);
    expect(writes).toEqual([]);
    expect(session.captureInputAdmission()()).toBe(true);
    expect(admitted()).toBe(false);
    adapter.ptyProcess = null;
  });

  it('checks the selected client again after the last input guard', () => {
    const session = new Session({ workingDir: testDir, mode: 'shell', useMux: false });
    const adapter = session as unknown as { ptyProcess: object | null };
    const writes: string[] = [];
    const client = { pid: 42, write: (text: string) => writes.push(text) };
    adapter.ptyProcess = client;
    const effectAdmitted = () => { adapter.ptyProcess = { ...client }; return true; };
    expect(session.write('queued', { effectAdmitted })).toBe(false);
    expect(writes).toEqual([]);
    expect(session.terminalInputHeld).toBe(false);
    adapter.ptyProcess = null;
  });

  it.each(['client', 'pane', 'manager'] as const)('retires a pending publication and rollback when the same %s returns', kind => {
    const session = new Session({ workingDir: testDir, mode: 'shell', useMux: false });
    const adapter = session as unknown as { ptyProcess: object | null; _mux: object | null; _muxSession: object | null };
    const client = { pid: 42 };
    adapter.ptyProcess = client;
    const publication = session.captureRuntimePublicationCurrent();
    const rollback = session.captureRollbackTransport();
    expect(publication()).toBe(true);
    expect(rollback()).toBe(true);
    if (kind === 'client') {
      adapter.ptyProcess = null;
      adapter.ptyProcess = client;
    } else if (kind === 'pane') {
      adapter._muxSession = { pid: 42 };
      adapter._muxSession = null;
    } else {
      adapter._mux = {};
      adapter._mux = null;
    }
    expect.soft(rollback()).toBe(false);
    expect.soft(publication()).toBe(false);
    expect(session.captureRollbackTransport()()).toBe(true);
    adapter.ptyProcess = null;
  });

  it('rejects a stale or foreign mux key even when returning to an empty binding', () => {
    const terminal = sessionTerminal(new Session({ workingDir: testDir }));
    const other = sessionTerminal(new Session({ workingDir: testDir }));
    const empty = terminal.captureBinding();
    const original = terminal.replaceMuxSlot(terminal.muxSlot);
    const next = terminal.replaceMuxSlot(original);
    expect(terminal.bindingCurrent(empty)).toBe(false);
    expect(() => other.replaceMuxSlot(next)).toThrow(/changed/);
    expect(() => terminal.replaceMuxSlot(original)).toThrow(/changed/);
    expect(() => terminal.replaceMuxSlot(undefined)).toThrow(/changed/);
    expect(terminal.muxSlot).toBe(next);
  });

  it('uses the native stream filter for platform PTY chunks', () => {
    const state = sessionTerminal(new Session({ workingDir: testDir }));
    const interactive = state.bindClient('interactive', state.stageClient());
    expect(state.platformOutput(interactive, '\x0c\x1b[?100')).toBe('');
    expect(state.platformOutput(interactive, '4h\x1b[?1049h')).toBe('\x1b[?1049h');
    const shell = state.bindClient('shell', state.stageClient());
    expect(state.platformOutput(interactive, 'late')).toBeFalsy();
    expect(state.platformOutput(shell, '\x0c\x1b[')).toBe('\x0c');
    expect(state.platformOutput(shell, 'O\x1b')).toBe('');
    expect(state.beginClientExit(shell)?.tail).toBe('\x1b');
    expect(state.clientExitCurrent(shell)).toBe(true);
    expect(state.beginClientExit(shell)).toBeFalsy();
    expect(state.finishClientExit(shell, false, false, 0, performance.now())).toBeTruthy();
    expect(state.clientExitCurrent(shell)).toBe(false);
  });

  it.skipIf(process.platform !== 'linux')('delivers the direct shell output before its exit', async () => {
    const session = new Session({ workingDir: testDir, mode: 'shell' });
    try {
      await session.startShell();
      const exited = once(session, 'exit', { signal: AbortSignal.timeout(12_000) })
        .then(([code]) => ({ code, output: session.terminalBuffer }));
      const written = session.write("printf '%s%s\\n' 'direct-pty-' 'tail'; exit 23\r");
      expect(await exited).toMatchObject({ code: 23, output: expect.stringContaining('direct-pty-tail') });
      expect(written).toBe(true);
    } finally {
      await session.stop();
    }
  }, 20_000);
});
