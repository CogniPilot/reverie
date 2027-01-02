import { beforeEach, expect, it, vi } from 'vitest';
import { FrontPaneActivity } from '../../src/rust-front/session-pane.js';
import type { ProbeResult } from '../../src/rust-front/terminals.js';
import { terminalReads } from '../../src/rust-front/terminal-reads.js';

const wire = vi.hoisted(() => ({ requests: [] as unknown[], reply: (_kind: string): unknown => ({ kind: 'done' }) }));
vi.mock('../../src/rust-front/document-transfer.js', async (original) => ({
  ...await original<typeof import('../../src/rust-front/document-transfer.js')>(),
  documentCall: <T>(channel: unknown, request: unknown, validate?: (reply: unknown) => T): T => {
    expect(channel).toBe('sessionPane'); wire.requests.push(request);
    const reply = wire.reply((request as { action: { kind: string } }).action.kind);
    return validate ? validate(reply) : reply as T;
  },
}));
beforeEach(() => { wire.requests = []; wire.reply = () => ({ kind: 'done' }); });
function deferred() {
  let send!: (result: ProbeResult) => void;
  const promise = new Promise<ProbeResult>((resolve) => { send = resolve; });
  return { promise, send };
}

it('shares one original verdict with separate caller promises and the first exact rejection cause', async () => {
  const result = deferred();
  const probe = vi.fn(() => result.promise);
  let rejected = false;
  wire.reply = (kind) => {
    if (kind === 'shareProbe' || kind === 'joinProbe') return { kind: 'shared', id: 7 };
    if (kind === 'rejectProbe') { const value = !rejected; rejected = true; return { kind: 'settled', value }; }
    return { kind: 'done' };
  };
  const pane = new FrontPaneActivity(() => 23, { probe, deadline: async () => false });
  const first = pane.shareProbe(7)!;
  const joined = pane.joinProbe()!;
  expect(first).not.toBe(joined);
  expect(probe).toHaveBeenCalledExactlyOnceWith(23, 7);
  const failures = Promise.all([first.catch((error: unknown) => error), joined.catch((error: unknown) => error)]);
  const original = new Error('Synthetic original local cause');
  pane.rejectProbe(7, original);
  pane.rejectProbe(7, new Error('Synthetic late replacement cause'));
  result.send({ kind: 'rejected' });
  const observed = await failures;
  expect(observed[0]).toBe(original);
  expect(observed[1]).toBe(original);
  expect(JSON.stringify(wire.requests)).not.toContain(original.message);
  expect(wire.requests.at(-1)).toEqual({ handle: 23, action: { kind: 'releaseProbeResult', id: 7 } });
});

it('keeps false, unreadable and superseded observations distinct', async () => {
  const result = deferred();
  wire.reply = (kind) => kind === 'shareProbe' ? { kind: 'shared', id: 7 } : kind === 'completeProbe' ? { kind: 'changed', value: null } : { kind: 'done' };
  const pane = new FrontPaneActivity(() => 23, { probe: () => result.promise, deadline: async () => false });
  expect(pane.completeProbe(7, undefined, 'watch\ud800')).toBeNull();
  expect(wire.requests.at(-1)).toEqual({ handle: 23, action: { kind: 'completeProbe', id: 7, working: null, watching: [119, 97, 116, 99, 104, 0xd800] } });
  const shared = pane.shareProbe(7)!;
  result.send({ kind: 'observed', working: false });
  expect(await shared).toBe(false);
});

it('reads current flags from the owner rather than retaining a local snapshot', () => {
  let working = false;
  const read = vi.spyOn(terminalReads(), 'request').mockImplementation(() => ({ sessionActivity: { outcome: { kind: 'paneState', working, probeWorking: null, probeInFlight: false } } }));
  const pane = new FrontPaneActivity(() => 23);
  expect(pane.working).toBe(false); working = true;
  expect(pane.working).toBe(true);
  expect(pane.probeWorking).toBeNull();
  expect(read).toHaveBeenCalledTimes(3);
  read.mockRestore();
});

it('retains an unconfirmed probe so later readers can receive its original verdict', async () => {
  const result = deferred();
  const transportFailure = new Error('Synthetic interrupted wait');
  let fail!: (error: unknown) => void;
  const interrupted = new Promise<ProbeResult>((_resolve, reject) => { fail = reject; });
  const probe = vi.fn().mockReturnValueOnce(interrupted).mockReturnValueOnce(result.promise);
  wire.reply = (kind) => {
    if (kind === 'shareProbe' || kind === 'joinProbe') return { kind: 'shared', id: 7 };
    if (kind === 'rejectProbe') return { kind: 'settled', value: true };
    return { kind: 'done' };
  };
  const pane = new FrontPaneActivity(() => 23, { probe, deadline: async () => false });
  const first = pane.shareProbe(7)!;
  const joined = pane.joinProbe()!;
  const failures = Promise.all([first.catch((error: unknown) => error), joined.catch((error: unknown) => error)]);
  const original = new Error('Synthetic original local cause');
  fail(transportFailure);
  expect(await failures).toEqual([transportFailure, transportFailure]);
  expect(wire.requests).not.toContainEqual({ handle: 23, action: { kind: 'releaseProbeResult', id: 7 } });
  expect(wire.requests).not.toContainEqual({ handle: 23, action: { kind: 'cancelProbe', id: 7 } });
  const recovered = pane.joinProbe()!;
  const rejection = recovered.catch((error: unknown) => error);
  pane.rejectProbe(7, original);
  result.send({ kind: 'rejected' });
  expect(await rejection).toBe(original);
  expect(probe.mock.calls).toEqual([[23, 7], [23, 7]]);
  expect(wire.requests.filter((request) => (request as { action: { kind: string } }).action.kind === 'releaseProbeResult'))
    .toEqual([{ handle: 23, action: { kind: 'releaseProbeResult', id: 7 } }]);
});
