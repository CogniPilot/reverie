/**
 * @fileoverview A (re)connect reads the page's state four requests at a time, and a newer one aborts the older wave.
 *
 * Every SSE (re)connect re-runs handleInit, which used to start all of its state reads at once (approvals, the reboot
 * banner, the tab layout, subagent parents, the terminal buffer). A browser that kept dropping its own connections
 * started another full set at every retry, most of them cancelled by the next one.
 *
 * Real code: the shared vm harness (test/mocks/tile-grid-vm.ts). Port: N/A.
 */
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { makeGridApp, resetGridHarness, type GridApp } from './mocks/tile-grid-vm.js';

const READS = [
  'refreshRebootRestoreBanner',
  '_loadTabLayout',
  'seedApprovals',
  'loadSubagentParentMap',
  '_onSessionNeedsRefresh',
] as const;

/** A reconnecting page whose state reads stay open until a test settles them. */
function page() {
  const app: GridApp = makeGridApp(['s-a']);
  app._initGeneration = 1; // the next handleInit is a reconnect onto the same session
  app._wsSessionId = 's-a';
  app._resetAllAppState = vi.fn();
  for (const name of [
    '_clearTimer',
    '_updateCjkInputState',
    'syncSessionOrder',
    'cleanupAllFloatingWindows',
    'startSystemStatsPolling',
    'stopSystemStatsPolling',
    'updateCost',
    'renderSubagentPanel',
    'restoreSubagentWindowStates',
    'findParentSessionForSubagent',
  ])
    app[name] = vi.fn();
  app.$ = () => null;
  app.subagents = new Map();
  app.subagentActivity = new Map();
  app.subagentToolResults = new Map();
  app.subagentParentMap = new Map();
  const running: Array<{ name: string; signal?: AbortSignal; settle: () => void }> = [];
  for (const name of READS)
    app[name] = vi.fn(
      (signal?: AbortSignal) =>
        new Promise<void>((resolve) => running.push({ name, ...(signal ? { signal } : {}), settle: resolve }))
    );
  const init = () =>
    app.handleInit({
      sessions: [{ id: 's-a', name: 's-a', mode: 'claude', pid: 1 }],
      scheduledRuns: [],
      subagents: [],
    });
  return { app, running, init };
}

const tick = () => new Promise((resolve) => setTimeout(resolve, 0));

beforeEach(() => resetGridHarness());

describe('the state reads of a (re)connect', () => {
  it('never opens a different terminal on a fresh page with an unresolved link', () => {
    const p = page();
    p.app._initGeneration = 0;
    p.app.activeSessionId = null;
    p.app._wsSessionId = null;
    p.app._urlSessionId = 'not-listed';
    p.app.selectSession = vi.fn();
    p.app._disconnectWs = vi.fn();
    p.app.terminal.write = vi.fn();
    try {
      p.init();
      expect(p.app.selectSession).not.toHaveBeenCalled();
      expect(p.app.terminal.write).toHaveBeenCalledWith(expect.stringContaining('Waiting'));
      p.init();
      expect(p.app.selectSession).not.toHaveBeenCalled();
      expect(p.app._connectWs).not.toHaveBeenCalled();
    } finally {
      p.app._retireUrlSession();
    }
    // Even after the link expires, an unrelated snapshot cannot choose for the user.
    p.init();
    expect(p.app.selectSession).not.toHaveBeenCalled();
    expect(p.app.activeSessionId).toBeNull();
  });

  it('keeps the active linked terminal and its socket across another snapshot', () => {
    const p = page();
    p.app._debugSessionPin = 's-a';
    p.app.selectSession = vi.fn();
    p.init();
    expect(p.app.activeSessionId).toBe('s-a');
    expect(p.app.selectSession).not.toHaveBeenCalled();
    expect(p.app._connectWs).not.toHaveBeenCalled();
  });

  it('run four at a time; the next starts when one ends', async () => {
    const p = page();
    p.init();
    expect(p.running.map((read) => read.name)).toEqual(READS.slice(0, 4));
    p.running[0]!.settle();
    await tick();
    expect(p.running.map((read) => read.name)).toEqual([...READS]);
  });

  it('a newer reconnect aborts the older wave: what had not started never starts', async () => {
    const p = page();
    p.init();
    const first = [...p.running];
    p.init();
    // The running reads of the first wave see its signal abort; its fifth read was dropped.
    expect(first.find((read) => read.name === 'seedApprovals')?.signal?.aborted).toBe(true);
    expect(p.running.slice(4).map((read) => read.name)).toEqual(READS.slice(0, 4));
    expect(p.running.find((read) => read.name === 'seedApprovals' && !read.signal?.aborted)).toBeDefined();
    for (const read of first) read.settle();
    p.running[4]!.settle();
    await tick();
    expect(p.running.filter((read) => read.name === '_onSessionNeedsRefresh')).toHaveLength(1);
    expect(p.app._onSessionNeedsRefresh).toHaveBeenCalledTimes(1);
  });
});
