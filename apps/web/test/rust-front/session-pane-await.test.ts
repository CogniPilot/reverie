import { afterEach, expect, it, vi } from 'vitest';
import { TerminalLane } from '../../src/rust-front/terminals.js';
import { TerminalLaneFault } from '../../src/rust-front/terminal-lane-fault.js';
import { FRAME_DEADLINE } from '../../src/rust-front/terminal-lane-framing.js';
afterEach(() => { vi.restoreAllMocks(); vi.useRealTimers(); });

it('polls the original pending probe without sharing or creating another one', async () => {
  const lane = new TerminalLane();
  const request = vi.spyOn(lane as unknown as { request: (op: unknown, waitMs: number) => Promise<unknown> }, 'request');
  request.mockResolvedValueOnce({ sessionProbe: { outcome: { kind: 'pending' } } });
  request.mockResolvedValue({ sessionProbe: { outcome: { kind: 'complete', result: { kind: 'observed', working: null } } } });
  expect(await lane.awaitSessionProbe(23, 7)).toEqual({ kind: 'observed', working: null });
  expect(request.mock.calls).toEqual([[{ awaitSessionProbe: { handle: 23, probe: 7 } }, 0], [{ awaitSessionProbe: { handle: 23, probe: 7 } }, 0]]);
  lane.close();
});

it('retries only the same probe read while the existing lane recovers', async () => {
  vi.useFakeTimers();
  const lane = new TerminalLane();
  const request = vi.spyOn(lane as unknown as { request: (op: unknown, waitMs: number) => Promise<unknown> }, 'request');
  request.mockRejectedValueOnce(new TerminalLaneFault(429, 'Synthetic congestion'));
  request.mockResolvedValue({ sessionProbe: { outcome: { kind: 'complete', result: { kind: 'unknown' } } } });
  const pending = lane.awaitSessionProbe(23, 7);
  await vi.advanceTimersByTimeAsync(FRAME_DEADLINE);
  expect(await pending).toEqual({ kind: 'unknown' });
  expect(request.mock.calls).toEqual([[{ awaitSessionProbe: { handle: 23, probe: 7 } }, 0], [{ awaitSessionProbe: { handle: 23, probe: 7 } }, 0]]);
  lane.close();
});
