/**
 * The five-minute plan usage refresh records one usage sample per plan every time, so the Plans history fills while
 * nobody has the page open. A read that never returns or a profile file that cannot be read must not skip the sample,
 * and must not leave the refresh stuck so that no later refresh runs.
 */
import { afterEach, describe, expect, it, vi } from 'vitest';
import { refreshPlanUsage } from '../src/plan-usage-refresh.js';

afterEach(() => vi.useRealTimers());

describe('plan usage refresh', () => {
  it('keeps every reading and then samples', async () => {
    const kept: string[] = [];
    const sample = vi.fn(async () => {});
    await refreshPlanUsage({
      profiles: async () => ['a', 'b', 'c', 'd'],
      read: async (p) => `reading-${p}`,
      keep: (r) => kept.push(r),
      sample,
    });
    expect(kept).toEqual(['reading-a', 'reading-b', 'reading-c', 'reading-d']);
    expect(sample).toHaveBeenCalledTimes(1);
  });

  it('samples once the deadline passes when a provider read never returns, and resolves', async () => {
    vi.useFakeTimers();
    const sample = vi.fn(async () => {});
    const log = vi.fn();
    const done = refreshPlanUsage({
      profiles: async () => ['fast', 'stuck'],
      read: (p) => (p === 'stuck' ? new Promise<string>(() => {}) : Promise.resolve(p)),
      keep: () => {},
      sample,
      log,
      deadlineMs: 1000,
    });
    await vi.advanceTimersByTimeAsync(999);
    expect(sample).not.toHaveBeenCalled();
    await vi.advanceTimersByTimeAsync(1);
    await done;
    expect(sample).toHaveBeenCalledTimes(1);
    expect(log.mock.calls[0]![0]).toContain('did not all arrive');
  });

  it('samples when the profiles cannot be read or a read throws, and never rejects', async () => {
    for (const ports of [
      {
        profiles: async () => {
          throw new Error('profile file unreadable');
        },
        read: async (p: string) => p,
      },
      {
        profiles: async () => ['x'],
        read: async () => {
          throw new Error('provider failed');
        },
      },
    ]) {
      const sample = vi.fn(async () => {});
      const log = vi.fn();
      await expect(refreshPlanUsage({ ...ports, keep: () => {}, sample, log })).resolves.toBeUndefined();
      expect(sample).toHaveBeenCalledTimes(1);
      expect(log.mock.calls[0]![0]).toContain('failed');
    }
  });

  it('never rejects when the sample itself fails', async () => {
    await expect(
      refreshPlanUsage({
        profiles: async () => [],
        read: async () => 0,
        keep: () => {},
        sample: async () => {
          throw new Error('x');
        },
      })
    ).resolves.toBeUndefined();
  });
});
