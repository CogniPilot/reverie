import { readFileSync } from 'node:fs';
import { runInNewContext } from 'node:vm';
import { expect, it, vi } from 'vitest';
import { checkTimings, summarize } from './helpers/action-timings.js';

const source = readFileSync(new URL('../src/web/public/action-timing.js', import.meta.url), 'utf8');

function fixture() {
  let time = 0;
  const listeners = new Map<string, (event?: object) => void>();
  const frames: Array<() => void> = [];
  const saved = new Map<string, string>();
  const doc = {
    hidden: false,
    addEventListener(name: string, handler: (event?: object) => void) {
      listeners.set(name, handler);
    },
  };
  let resources: (items: object[]) => void;
  const win = {
    performance: { now: () => time, timeOrigin: 5000 },
    location: { origin: 'https://office.test' },
    addEventListener: doc.addEventListener,
    requestAnimationFrame: (handler: () => void) => frames.push(handler),
    setTimeout: (handler: () => void) => handler(),
    sessionStorage: {
      getItem: (key: string) => saved.get(key),
      setItem: (key: string, value: string) => saved.set(key, value),
      removeItem: (key: string) => saved.delete(key),
    },
    PerformanceObserver: class {
      constructor(accept: (entries: { getEntries(): object[] }) => void) {
        resources = (items) => accept({ getEntries: () => items });
      }
      observe() {}
    },
  };
  const load = () => {
    const window = { ...win };
    runInNewContext(source, { window, document: doc });
    return (window as typeof window & { ReverieTimings: {
      begin(name: string): () => void;
      dispatched(at: number): void;
      baseline(save: boolean): void;
      reset(): void;
      snapshot(): { name: string; count: number; baseline: number | null }[];
    }}).ReverieTimings;
  };
  return {
    api: load(),
    load,
    listeners,
    frames,
    saved,
    advance: (ms: number) => {
      time += ms;
    },
    resource: (name: string) => resources([{ name, duration: 13, initiatorType: 'fetch', startTime: time }]),
  };
}

it('fails a single slow action even if the median and P95 pass', async () => {
  const values = [...Array<number>(99).fill(4), 1001];
  expect(summarize(values)).toEqual({ count: 100, median: 4, p95: 4, max: 1001, misses: 1 });
  expect(summarize([1000]).misses).toBe(0);
  expect(() => summarize([])).toThrow();
  expect(() => summarize([NaN])).toThrow();
  expect(() => summarize(Array<number>(3))).toThrow('Missing or invalid action duration');
  vi.stubEnv('TEST_ACTION_TIMING_DIR', undefined);
  try {
    await expect(checkTimings('terminal-split', { connectToSize: [40] })).rejects.toThrow('commandToEcho');
    await expect(checkTimings('terminal-split', { commandToEcho: [10] })).rejects.toThrow('connectToSize');
    await expect(checkTimings('terminal-split', {
      connectToSize: [1001], commandToEcho: [30],
    })).rejects.toThrow('connectToSize');
    await expect(checkTimings('chat-desktop', {})).rejects.toThrow('Empty timing report');
    await expect(checkTimings('terminal-startup', {
      navigationToEcho: [130], typingDuringStall: values, pasteDuringStall: [20], typingAfterLoad: [30],
    })).rejects.toThrow('exceeded 1000 ms');
    await expect(checkTimings('terminal-startup', {
      navigationToEcho: [130], typingAfterLoad: [30],
    })).rejects.toThrow('typingDuringStall');
    const terminal = {
      keyToFrame: Array<number>(16).fill(1), storageAcceptance: Array<number>(8).fill(2),
      dispatchWait: Array<number>(8).fill(3), settlement: Array<number>(8).fill(4),
      controlKeyThroughSettlement: [5, 6], keyThroughSettlement: [1, 2, 3, 4],
      burstThroughSettlement: [20], pasteThroughSettlement: [25],
    };
    await expect(checkTimings('terminal-http', { ...terminal, settlement: [1] })).rejects.toThrow('settlement');
    await expect(checkTimings('terminal-http', { ...terminal, burstThroughSettlement: [] })).rejects.toThrow('burstThroughSettlement');
    await expect(checkTimings('terminal-http', { ...terminal, pasteThroughSettlement: [1001] })).rejects.toThrow('exceeded 1000 ms');
    await expect(checkTimings('terminal-http', {
      ...terminal, arbitraryLabel: [3],
    })).rejects.toThrow('Unexpected action');
  } finally {
    vi.unstubAllEnvs();
  }
});

it('requires four complete input samples under output pressure and rejects one slow visible echo', async () => {
  const four = [1, 2, 3, 4];
  const report = {
    keyToFrame: four, storageAcceptance: four, dispatchWait: four, settlement: four,
    keyThroughEchoAndSettlement: four,
  };
  vi.stubEnv('TEST_ACTION_TIMING_DIR', undefined);
  try {
    for (const action of Object.keys(report)) {
      await expect(checkTimings('terminal-output', { ...report, [action]: four.slice(1) })).rejects.toThrow(action);
    }
    await expect(checkTimings('terminal-output', {
      ...report, keyThroughEchoAndSettlement: [1, 2, 3, 1001],
    })).rejects.toThrow('exceeded 1000 ms');
    await checkTimings('terminal-output', report);
  } finally {
    vi.unstubAllEnvs();
  }
});

it('rejects timings absent from the published measurements even when present on a prototype', async () => {
  const measurements = Object.assign(Object.create({ navigationToEcho: [1001] }) as Record<string, number[]>, {
    typingDuringStall: [5], pasteDuringStall: [6], typingAfterLoad: [7],
  });
  vi.stubEnv('TEST_ACTION_TIMING_DIR', undefined);
  try {
    await expect(checkTimings('terminal-startup', measurements)).rejects.toThrow('navigationToEcho');
  } finally {
    vi.unstubAllEnvs();
  }
});

it('separates outstanding waits from settled times and counts only durations over one second', () => {
  const { api, advance } = fixture();
  const first = api.begin('ack');
  advance(1000);
  first();
  first();
  const second = api.begin('ack');
  advance(1001);
  expect(api.snapshot()[0]).toMatchObject({ count: 1, slow: 0, waiting: 1 });
  second();
  expect(api.snapshot()[0]).toMatchObject({ count: 2, slow: 1, worst: 1001, waiting: 0 });
});

it('accounts for queued input only from this visible page and sampling window', () => {
  const { api, advance } = fixture();
  advance(2000);
  api.dispatched(4999);
  api.dispatched(8000);
  api.dispatched(5900);
  expect(api.snapshot()[0]).toMatchObject({ name: 'backlog', count: 1, worst: 1100 });
  api.reset();
  api.dispatched(5900);
  expect(api.snapshot()).toHaveLength(0);
});

it('bounds samples, compares P95 across reloads and stores only the reference durations', () => {
  const { api, advance, load, saved } = fixture();
  for (let i = 0; i < 140; i++) {
    const end = api.begin('room');
    advance(i < 12 ? 5000 : 200);
    end();
  }
  expect(api.snapshot()[0]).toMatchObject({ count: 128, median: 200, worst: 200, slow: 0 });
  const old = api.begin('queue');
  api.baseline(true);
  old();
  expect(api.snapshot()).toHaveLength(1);
  expect(api.snapshot()[0]).toMatchObject({ count: 0, baseline: 200 });
  expect([...saved.values()]).toEqual(['{"room":200}']);
  const next = load();
  const end = next.begin('room');
  advance(20);
  end();
  expect(next.snapshot()[0]).toMatchObject({ count: 1, speedup: 10 });
  next.baseline(false);
  expect(saved.size).toBe(0);
  expect(next.snapshot()[0].baseline).toBeNull();
});

it('batches paint observations, includes event queueing and discards hidden-tab delays', () => {
  const { api, advance, listeners, frames } = fixture();
  const key = listeners.get('keydown')!;
  advance(120);
  key({ type: 'keydown', isTrusted: false, timeStamp: 0 });
  key({ type: 'keydown', isTrusted: true, timeStamp: 3 });
  key({ type: 'keydown', isTrusted: true, timeStamp: 19 });
  expect(frames).toHaveLength(1);
  frames.shift()!();
  expect(api.snapshot()[0]).toMatchObject({ count: 2, worst: 117, median: 101 });
  const stale = api.begin('wake');
  key({ type: 'keydown', isTrusted: true, timeStamp: 120 });
  listeners.get('visibilitychange')!();
  advance(9000);
  stale();
  frames.shift()!();
  expect(api.snapshot()).toHaveLength(1);
  expect(api.snapshot()[0].count).toBe(2);
});

it('groups same-origin requests without retaining parameters, identities, stream waits or arbitrary labels', () => {
  const { api, resource, saved } = fixture();
  resource('https://office.test/api/sessions/private/input?secret=secret');
  resource('https://office.test/api/sessions/private/wait-output');
  resource('https://office.test/api/custom-private?q=secret');
  resource('https://other.test/api/company');
  expect(api.begin('private')).toBeUndefined();
  expect(api.snapshot().map((row: { name: string }) => row.name)).toEqual(['sessions', 'other']);
  api.baseline(true);
  expect(JSON.stringify([api.snapshot(), [...saved]])).not.toMatch(/secret|private/);
});
