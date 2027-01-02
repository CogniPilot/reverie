import { afterEach, expect, it, vi } from 'vitest';
import { TerminalLane } from '../../src/rust-front/terminals.js';
import { TerminalLaneFault } from '../../src/rust-front/terminal-lane-fault.js';
import { FRAME_DEADLINE } from '../../src/rust-front/terminal-lane-framing.js';

afterEach(() => { vi.restoreAllMocks(); vi.useRealTimers(); });

it('retries a recoverable deadline read with the same subject and timer identity', async () => {
  vi.useFakeTimers();
  const lane = new TerminalLane();
  const request = vi.spyOn(lane as unknown as { request: (op: unknown, waitMs: number) => Promise<unknown> }, 'request');
  request.mockRejectedValueOnce(new TerminalLaneFault(503, 'Synthetic frame recovery'));
  request.mockResolvedValue({ sessionDialogElapsed: { elapsed: false } });
  const waiting = lane.awaitSessionDialog(23, 7, 1000);
  await vi.advanceTimersByTimeAsync(FRAME_DEADLINE);
  expect(await waiting).toBe(false);
  expect(request.mock.calls).toEqual([
    [{ awaitSessionDialog: { handle: 23, deadline: 7 } }, 1000],
    [{ awaitSessionDialog: { handle: 23, deadline: 7 } }, 1000],
  ]);
  lane.close();
});

it('ends a deadline wait when its original lane has permanently closed', async () => {
  const lane = new TerminalLane();
  lane.close();
  await expect(lane.awaitSessionDialog(23, 7, 1000)).rejects.toBeInstanceOf(TerminalLaneFault);
});
