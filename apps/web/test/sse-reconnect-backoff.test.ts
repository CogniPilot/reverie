/**
 * @fileoverview The SSE reconnect backoff restarts only after a stream has
 * stayed open.
 *
 * `onopen` used to zero `reconnectAttempts`, so a stream that opened and was
 * cut again at once retried every 200ms for as long as that lasted. Every
 * retry re-runs handleInit (approvals, tab layout, teams, a terminal capture),
 * and one tab in that state kept an office's main thread busy for hours.
 *
 * Each wait is drawn at random between half its nominal value and all of it, so
 * the tabs of one office do not come back in step, and the backoff starts over
 * only after a stream has stayed open for 30 s.
 *
 * Real code: the shared vm harness (test/mocks/tile-grid-vm.ts). Port: N/A.
 */
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { connectGridStream, fetchSpy, makeGridApp, resetGridHarness, type GridApp } from './mocks/tile-grid-vm.js';

interface FakeSource {
  readyState: number;
  onopen: (() => void) | null;
  onerror: (() => void) | null;
}

function makeApp(): GridApp {
  const app = makeGridApp(['s-a']);
  app._clientId = 'client-1';
  app.maxReconnectAttempts = 10;
  app._updateConnectionLossUi = vi.fn();
  return app;
}

/** Fail the current stream, run its retry timer, and open the replacement. Returns the delay it waited. */
function dropAndReopen(app: GridApp): number {
  const before: FakeSource = app.eventSource;
  // The page code runs in its own realm (its Date is not the faked one), so the delay is read from the timer it set.
  const timers = vi.spyOn(globalThis, 'setTimeout');
  before.onerror?.();
  const delay = timers.mock.calls.at(-1)?.[1] as number;
  timers.mockRestore();
  vi.advanceTimersByTime(delay);
  const next: FakeSource = app.eventSource;
  expect(next).not.toBe(before);
  next.readyState = 1;
  next.onopen?.();
  return delay;
}

beforeEach(() => {
  resetGridHarness();
  vi.useFakeTimers();
});
afterEach(() => {
  vi.useRealTimers();
});

describe('SSE reconnect backoff', () => {
  it('keeps backing off while each new stream is cut right after it opens', () => {
    const app = makeApp();
    connectGridStream(app);
    const delays = Array.from({ length: 9 }, () => dropAndReopen(app));
    const nominal = [200, 500, 1000, 2000, 4000, 8000, 16000, 30000, 30000];
    delays.forEach((delay, i) => {
      expect(delay).toBeGreaterThanOrEqual(nominal[i]! / 2);
      expect(delay).toBeLessThanOrEqual(nominal[i]!);
    });
  });

  it('draws each wait at random, so tabs do not reconnect in step', () => {
    const waits = Array.from({ length: 6 }, () => {
      const app = makeApp();
      connectGridStream(app);
      for (let i = 0; i < 6; i++) dropAndReopen(app);
      return dropAndReopen(app);
    });
    for (const wait of waits) {
      expect(wait).toBeGreaterThanOrEqual(8000);
      expect(wait).toBeLessThanOrEqual(16000);
    }
    expect(new Set(waits).size).toBeGreaterThan(1);
  });

  it('starts over once a stream has stayed open', () => {
    const app = makeApp();
    connectGridStream(app);
    dropAndReopen(app);
    dropAndReopen(app);
    expect(app.reconnectAttempts).toBe(2);
    // Ten seconds up is not enough: a stream cut after its first few events keeps backing off.
    vi.advanceTimersByTime(29_999);
    expect(app.reconnectAttempts).toBe(2);
    vi.advanceTimersByTime(1);
    expect(app.reconnectAttempts).toBe(0);
    expect(dropAndReopen(app)).toBeLessThanOrEqual(200);
  });

  it('does not let a replaced stream restart the backoff', () => {
    const app = makeApp();
    connectGridStream(app);
    dropAndReopen(app);
    dropAndReopen(app);
    // The stream fails again before it has stayed open: its pending "stable" timer must not fire later.
    (app.eventSource as FakeSource).onerror?.();
    vi.advanceTimersByTime(500);
    vi.advanceTimersByTime(30_000);
    expect(app.reconnectAttempts).toBeGreaterThanOrEqual(3);
  });
});

describe('a failed live-subscription update', () => {
  it('replaces the stream on the backoff, not at once, and keeps backing off while updates keep failing', async () => {
    const app = makeApp();
    delete app._updateSseSubscription;
    app.activeSessionId = 's-a';
    connectGridStream(app);
    fetchSpy.mockImplementation(async () => ({ status: 503, ok: false }));
    const waits: number[] = [];
    for (let i = 0; i < 4; i++) {
      const before: FakeSource = app.eventSource;
      const timers = vi.spyOn(globalThis, 'setTimeout');
      await app._updateSseSubscription('s-b');
      const wait = timers.mock.calls.filter(([, ms]) => ms !== 5000).at(-1)?.[1] as number;
      timers.mockRestore();
      // The stream in place stays until the wait is over.
      expect(app.eventSource).toBe(before);
      vi.advanceTimersByTime(wait);
      expect(app.eventSource).not.toBe(before);
      (app.eventSource as FakeSource).readyState = 1;
      (app.eventSource as FakeSource).onopen?.();
      waits.push(wait);
    }
    const nominal = [200, 500, 1000, 2000];
    waits.forEach((wait, i) => {
      expect(wait).toBeGreaterThanOrEqual(nominal[i]! / 2);
      expect(wait).toBeLessThanOrEqual(nominal[i]!);
    });
    fetchSpy.mockReset();
  });
});
