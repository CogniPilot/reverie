/** Check the actual synchronous client, including uncertain outcomes and uncached reads. */
import { afterEach, expect, it, vi } from 'vitest';
import { FrontSessionActivity } from '../../src/rust-front/session-activity.js';
import { terminalReads } from '../../src/rust-front/terminal-reads.js';
import { TerminalLaneFault } from '../../src/rust-front/terminal-lane-fault.js';
import { scalar } from '../../src/rust-front/wire-number.js';

afterEach(() => vi.restoreAllMocks());
type Request = { kind: string; handle: number; now?: number[] };

it('releases the original known identity when its creation answer is uncertain', () => {
  const seen: Request[] = [];
  const failure = new TerminalLaneFault(503, 'Synthetic lost creation reply', true);
  vi.spyOn(terminalReads(), 'request').mockImplementation((op) => {
    const request = (op as { sessionActivity: { request: Request } }).sessionActivity.request;
    seen.push(request);
    if (request.kind === 'create') throw failure;
    return { sessionActivity: { outcome: { kind: 'done' } } };
  });
  expect(() => new FrontSessionActivity(1)).toThrow(failure);
  expect(seen.map((row) => row.kind)).toEqual(['create', 'release']);
  expect(seen[0].handle).toBe(seen[1].handle);
});

it('reads every snapshot from the owner and does not replay uncertain mutations', () => {
  const seen: Request[] = [];
  let observed = -0;
  const failure = new TerminalLaneFault(503, 'Synthetic lost mutation reply', true);
  vi.spyOn(terminalReads(), 'request').mockImplementation((op) => {
    const request = (op as { sessionActivity: { request: Request } }).sessionActivity.request;
    seen.push(request);
    if (request.kind === 'output') throw failure;
    return { sessionActivity: { outcome: request.kind === 'create' ? { kind: 'created' } : {
      kind: 'snapshot', observedAt: scalar(observed), publishedAt: scalar(Infinity), outputAt: null,
    } } };
  });
  const owner = new FrontSessionActivity(0);
  expect(Object.is(owner.observedAt, -0)).toBe(true);
  observed = 42;
  expect(owner.observedAt).toBe(42);
  expect(owner.publishedAt).toBe(Infinity);
  expect(owner.outputAt).toBeNull();
  expect(() => owner.recordOutput(NaN)).toThrow(failure);
  expect(seen.filter((row) => row.kind === 'output')).toHaveLength(1);
  expect(seen.at(-1)?.now).toEqual(scalar(NaN));
});

it('rejects a malformed number instead of inventing an activity timestamp', () => {
  vi.spyOn(terminalReads(), 'request').mockImplementation((op) => ({ sessionActivity: { outcome:
    (op as { sessionActivity: { request: Request } }).sessionActivity.request.kind === 'create'
      ? { kind: 'created' } : { kind: 'snapshot', observedAt: [1, 2], publishedAt: [], outputAt: null },
  } }));
  const owner = new FrontSessionActivity(0);
  expect(() => owner.observedAt).toThrow('Invalid terminal number');
});
