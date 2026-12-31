/** Compacting is shown only on the harness's own report and can never stick (Session + the tab dot). */
import { execFileSync } from 'node:child_process';
import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { afterEach, expect, it, vi } from 'vitest';
import { Session } from '../src/session.js';
import { officeModulePath } from '../src/owner-auth/native-module.js';
import { attachSessionListeners, createSessionListeners, detachSessionListeners } from '../src/web/session-listener-wiring.js';
import { sessionTerminal } from './helpers/session-terminal.js';

const COMPACTION_TIMEOUT_MS = 15 * 60_000;

afterEach(() => vi.useRealTimers());

function mockCompactionClock(session: Session): void {
  const terminal = sessionTerminal(session);
  const arm = terminal.armCompactionExpiry.bind(terminal);
  Object.defineProperty(terminal, 'armCompactionExpiry', {
    value: (monotonic: number) => {
      const expiry = arm(monotonic);
      if (expiry) Object.defineProperty(expiry, 'listen', {
        value: (onElapsed: () => void) => setTimeout(onElapsed, COMPACTION_TIMEOUT_MS),
      });
      return expiry;
    },
  });
}

it('records a compaction start and end, reports a change only once, and expires a lost end', () => {
  vi.useFakeTimers({ now: 1_000_000 });
  const session = new Session({ workingDir: '/tmp', mode: 'claude', name: 'compact-fixture' });
  mockCompactionClock(session);
  expect(session.compactingSince).toBeNull();
  expect(session.toState()).not.toHaveProperty('compactingSince');
  expect(session.noteCompaction('started')).toBe(true);
  expect(session.noteCompaction('started')).toBe(false); // a repeated start keeps its first time
  expect(session.toState().compactingSince).toBe(1_000_000);
  expect(session.noteCompaction('finished')).toBe(true);
  expect(session.noteCompaction('interrupted')).toBe(false);
  const changed = vi.fn();
  session.on('compactingChanged', changed);
  session.noteCompaction('started');
  vi.setSystemTime(1_000_000 + COMPACTION_TIMEOUT_MS * 2);
  vi.advanceTimersByTime(COMPACTION_TIMEOUT_MS - 1);
  expect(session.compactingSince).not.toBeNull();
  expect(changed).not.toHaveBeenCalled();
  vi.advanceTimersByTime(2); // the end hook was lost: cleared AND pushed, not only on the next read
  expect(session.compactingSince).toBeNull();
  expect(changed).toHaveBeenCalledTimes(1);
  expect(session.toState()).not.toHaveProperty('compactingSince');
  session.noteCompaction('started');
  session.noteCompaction('finished'); // an end report cancels the expiry: nothing fires later
  vi.advanceTimersByTime(COMPACTION_TIMEOUT_MS * 2);
  expect(changed).toHaveBeenCalledTimes(1);
});

it('pushes the expiry through the real session listener wiring (broadcast + persist), and detaches it', () => {
  vi.useFakeTimers({ now: 2_000_000 });
  const session = new Session({ workingDir: '/tmp', mode: 'claude', name: 'compact-wiring-fixture' });
  mockCompactionClock(session);
  const deps = { broadcastSessionStateDebounced: vi.fn(), persistSessionState: vi.fn() };
  const refs = createSessionListeners(session, deps as unknown as Parameters<typeof createSessionListeners>[1]);
  attachSessionListeners(session, refs);
  session.noteCompaction('started');
  vi.advanceTimersByTime(COMPACTION_TIMEOUT_MS + 1);
  expect(deps.broadcastSessionStateDebounced).toHaveBeenCalledWith(session.id);
  expect(deps.persistSessionState).toHaveBeenCalledWith(session);
  detachSessionListeners(session, refs);
  expect(session.listenerCount('compactingChanged')).toBe(0);
});

it('keeps a replacement compaction when the original expiry runs late', () => {
  vi.useFakeTimers({ now: 3_000_000 });
  const session = new Session({ workingDir: '/tmp', mode: 'claude' });
  mockCompactionClock(session);
  const changed = vi.fn();
  session.on('compactingChanged', changed);

  session.noteCompaction('started');
  vi.advanceTimersByTime(1000);
  session.noteCompaction('interrupted');
  session.noteCompaction('started');
  vi.advanceTimersByTime(COMPACTION_TIMEOUT_MS - 500);
  expect(session.compactingSince).toBe(3_001_000);
  expect(changed).not.toHaveBeenCalled();
  vi.advanceTimersByTime(500);
  expect(session.compactingSince).toBeNull();
  expect(changed).toHaveBeenCalledTimes(1);
});

it('lets a console process exit while the native compaction expiry is armed', () => {
  const script = `
    const { officeCreateSessionControls, OfficeSessionIdentity, OfficeSessionRuntime } = require(process.argv[1]);
    const identity = new OfficeSessionIdentity({
      id: 'fixture', remote: false, workerAttachOnly: false, historyLimit: 100, createdAt: 1,
    });
    const { terminal } = officeCreateSessionControls({
      useMux: false,
      docker: false, remote: false, resourceLaunch: false, remoteViewer: false,
      discovered: false, dockerContinuation: false, restoredHold: false,
    }, identity.source(), new OfficeSessionRuntime('shell', false));
    if (!terminal.noteCompaction('started', Date.now(), performance.now())) throw Error('Start refused');
    const expiry = terminal.armCompactionExpiry(performance.now());
    if (!expiry) throw Error('Expiry refused');
    expiry.listen(() => { process.exitCode = 2; });
    process.stdout.write('ready');
  `;
  const output = execFileSync(process.execPath, ['-e', script, officeModulePath()], {
    encoding: 'utf8', timeout: 10_000,
  });
  expect(output).toBe('ready');
}, 15_000);

it('draws the yellow compacting dot only while compacting and never for a stopped session', () => {
  const appJs = readFileSync(resolve(__dirname, '../src/web/public/app.js'), 'utf-8');
  const body = appJs.match(/\n  tabDotStatus\(session\) \{([\s\S]*?)\n  \}/)?.[1];
  expect(body).toBeTruthy();
  const tabDotStatus = new Function('session', body!) as (s: unknown) => string;
  expect(tabDotStatus({ status: 'busy', compactingSince: 5 })).toBe('compacting');
  expect(tabDotStatus({ status: 'idle', compactingSince: 5 })).toBe('compacting');
  expect(tabDotStatus({ status: 'stopped', compactingSince: 5 })).toBe('stopped');
  expect(tabDotStatus({ status: 'busy' })).toBe('busy');
  expect(tabDotStatus(undefined)).toBe('idle');
  const css = readFileSync(resolve(__dirname, '../src/web/public/styles.css'), 'utf-8');
  expect(css).toMatch(/\.session-tab \.tab-status\.compacting \{ background: var\(--yellow\); \}/);
});
