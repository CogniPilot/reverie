import { describe, expect, it } from 'vitest';
import {
  getLatestPlanUsage,
  setLatestAccountPlanUsage,
  setLatestCodexPlanUsage,
} from '../src/web/plan-usage-latest.js';

describe('per-subscription usage', () => {
  it('keeps other accounts and a newer successful reading when a stale polling failure arrives', () => {
    const base = {
      provider: 'anthropic' as const,
      label: '<unsafe>',
      status: 'ready' as const,
      usage: { fiveHour: { usedPercentage: 10, resetAt: 1000 } },
    };
    setLatestAccountPlanUsage({ ...base, id: 'first', updatedAt: 200 });
    setLatestAccountPlanUsage({
      ...base,
      id: 'second',
      updatedAt: 200,
      usage: { sevenDay: { usedPercentage: 80, resetAt: 1000 } },
    });
    setLatestAccountPlanUsage({ ...base, id: 'first', updatedAt: 100, status: 'unavailable', usage: null });
    setLatestCodexPlanUsage(null);
    expect(getLatestPlanUsage()?.accounts).toEqual(
      expect.arrayContaining([
        expect.objectContaining({ id: 'first', usage: base.usage }),
        expect.objectContaining({ id: 'second', usage: { sevenDay: { usedPercentage: 80, resetAt: 1000 } } }),
      ])
    );
  });
});
