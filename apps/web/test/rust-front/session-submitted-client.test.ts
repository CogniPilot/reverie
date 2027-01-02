import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { FrontSubmittedPromptTracker } from '../../src/rust-front/session-submitted.js';
import { sessionActivity } from '../../src/rust-front/session-activity.js';
import { terminalReads } from '../../src/rust-front/terminal-reads.js';

const wire = vi.hoisted(() => ({ call: vi.fn() }));
vi.mock('../../src/rust-front/document-transfer.js', async (original) => ({
  ...await original<typeof import('../../src/rust-front/document-transfer.js')>(),
  documentCallAsync: wire.call,
}));
beforeEach(() => { wire.call.mockReset(); });
afterEach(() => { vi.restoreAllMocks(); vi.unstubAllEnvs(); });

it('queues whole input writes without blocking their caller or reordering submissions', async () => {
  let finish!: (value: unknown) => void;
  const pending = new Promise((resolve) => { finish = resolve; });
  wire.call.mockImplementationOnce(async (_channel, _request, _send, validate) => validate(await pending));
  wire.call.mockImplementationOnce(async (_channel, _request, _send, validate) => validate({ kind: 'submitted', prompts: [[0xd83d, 0xde00]] }));
  const tracker = new FrontSubmittedPromptTracker(() => 23, async () => undefined);
  const first = tracker.feed('draft\ud800');
  const second = tracker.feed('\r');
  expect(wire.call).not.toHaveBeenCalled();
  await Promise.resolve();
  expect(wire.call).toHaveBeenCalledTimes(1);
  finish({ kind: 'submitted', prompts: [[0x61, 0xd800]] });
  expect(await first).toEqual(['a\ud800']);
  expect(await second).toEqual(['😀']);
  expect(wire.call.mock.calls.map((call) => call[1])).toEqual([
    { handle: 23, action: { kind: 'feedSubmitted', input: [100, 114, 97, 102, 116, 0xd800], gap: false } },
    { handle: 23, action: { kind: 'feedSubmitted', input: [13], gap: false } },
  ]);
});

it('keeps optional observation failures out of input delivery and reports the gap to the owner', async () => {
  const warning = vi.spyOn(console, 'warn').mockImplementation(() => undefined);
  wire.call.mockRejectedValueOnce(new Error('Synthetic lost observation'));
  wire.call.mockImplementationOnce(async (_channel, _request, _send, validate) => validate({ kind: 'submitted', prompts: [[0x10000]] }));
  wire.call.mockImplementation(async (_channel, _request, _send, validate) => validate({ kind: 'submitted', prompts: [] }));
  const tracker = new FrontSubmittedPromptTracker(() => 23, async () => undefined);
  expect(await tracker.feed('lost')).toEqual([]);
  expect(await tracker.feed('unreadable')).toEqual([]);
  expect(await tracker.feed('recovered\r')).toEqual([]);
  expect(await tracker.feed('fresh')).toEqual([]);
  expect(wire.call.mock.calls.map((call) => call[1].action.gap)).toEqual([false, true, true, false]);
  expect(warning).toHaveBeenCalledTimes(1);
  expect(JSON.stringify(warning.mock.calls)).not.toContain('lost');
});

it('binds the paired prompt view to the original activity handle without synchronous prompt reads', async () => {
  vi.stubEnv('REVERIE_FRONT_CHILD', '1');
  vi.stubEnv('REVERIE_FRONT_TERMINAL_READS', '1');
  const read = vi.spyOn(terminalReads(), 'request').mockReturnValue({ sessionActivity: { outcome: { kind: 'created' } } });
  wire.call.mockImplementation(async (_channel, _request, _send, validate) => validate({ kind: 'submitted', prompts: [] }));
  const activity = sessionActivity(100, undefined, undefined, { deadline: async () => false, probe: async () => ({ kind: 'unknown' }), document: async () => undefined });
  expect(await activity.submitted.feed('draft')).toEqual([]);
  expect(read).toHaveBeenCalledTimes(1);
  const create = (read.mock.calls[0][0] as { sessionActivity: { request: { handle: number } } }).sessionActivity.request;
  expect(wire.call.mock.calls[0][1].handle).toBe(create.handle);
});
