import { afterEach, describe, expect, it, vi } from 'vitest';
import { readSubscriptionProfiles } from '../src/subscription-profiles.js';
import type { SubscriptionUsageReader } from '../src/subscription-usage.js';
import { WebServer } from '../src/web/server.js';

vi.mock('../src/subscription-profiles.js', async (original) => ({
  ...await original<typeof import('../src/subscription-profiles.js')>(),
  readSubscriptionProfiles: vi.fn(),
}));

const profiles = vi.mocked(readSubscriptionProfiles);
const complete = { readings: [], failed: 0, timedOut: false };

afterEach(() => {
  profiles.mockReset();
  vi.restoreAllMocks();
});

function scheduledRefresh() {
  const refresh = vi.fn<SubscriptionUsageReader['refresh']>().mockResolvedValue(complete);
  const rows = vi.fn(async () => {});
  const broadcast = vi.fn();
  const server = Object.assign(Object.create(WebServer.prototype), {
    subscriptionRefreshInFlight: false,
    subscriptionUsageReader: { refresh },
    planService: { rows },
    broadcast,
  }) as { refreshSubscriptionPlanUsage(): Promise<void> };
  vi.spyOn(console, 'warn').mockImplementation(() => {});
  return { run: () => server.refreshSubscriptionPlanUsage(), refresh, rows, broadcast };
}

describe('scheduled plan history sampling', () => {
  it('samples once after a partial native batch and accepts the next tick', async () => {
    profiles.mockResolvedValue([]);
    const { run, refresh, rows, broadcast } = scheduledRefresh();
    let release!: (batch: typeof complete) => void;
    refresh.mockReturnValueOnce(new Promise((resolve) => { release = resolve; }));
    const pending = run();
    await run();
    expect(rows).not.toHaveBeenCalled();
    release({ ...complete, timedOut: true });
    await pending;
    expect(rows).toHaveBeenCalledOnce();
    expect(broadcast).toHaveBeenCalledOnce();

    await run();
    expect(rows).toHaveBeenCalledTimes(2);
    expect(refresh).toHaveBeenCalledTimes(2);
  });

  it('attempts history sampling after catalogue or native refresh failures even if a write fails', async () => {
    profiles.mockRejectedValueOnce(new Error('catalogue unavailable')).mockResolvedValue([]);
    const { run, refresh, rows } = scheduledRefresh();
    refresh.mockRejectedValueOnce(new Error('provider refresh unavailable'));
    rows.mockRejectedValueOnce(new Error('history save unavailable'));
    await expect(run()).resolves.toBeUndefined();
    expect(rows).toHaveBeenCalledOnce();
    expect(refresh).not.toHaveBeenCalled();
    await expect(run()).resolves.toBeUndefined();
    expect(rows).toHaveBeenCalledTimes(2);
    expect(refresh).toHaveBeenCalledOnce();
  });
});
