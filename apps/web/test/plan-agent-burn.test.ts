/**
 * Per-agent plan burn: session cost rates, the work-unit to plan-percent conversion (prior by provider and tier, learned
 * from the plan's own readings), the realtime plan rate and the plan-move impact, with time as a parameter.
 */
import { mkdtempSync, readFileSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { afterEach, describe, expect, it } from 'vitest';
import {
  addCostSample,
  COST_HISTORY_MS,
  moveImpact,
  PlanCostTracker,
  type CostSample,
} from '../src/plan-agent-burn.js';

const M = 60 * 1000;
const H = 60 * M;
const RESET = Date.UTC(2026, 10, 3, 0, 0, 0);
const NOW = RESET - 3 * 24 * H;

describe('cost samples', () => {
  it('keeps one reading a minute and drops readings past the retention', () => {
    let s: CostSample[] = [];
    s = addCostSample(s, { at: NOW, cost: 1 });
    s = addCostSample(s, { at: NOW + 20 * 1000, cost: 1.2 });
    expect(s).toEqual([{ at: NOW + 20 * 1000, cost: 1.2 }]);
    s = addCostSample(s, { at: NOW + 2 * M, cost: 1.5 });
    expect(s).toHaveLength(2);
    s = addCostSample(s, { at: NOW + COST_HISTORY_MS + 3 * M, cost: 9 });
    expect(s).toEqual([{ at: NOW + COST_HISTORY_MS + 3 * M, cost: 9 }]);
  });
});

describe('plan-move impact', () => {
  const conv = (pctPerUsd: number, spread = 1.5) => ({ pctPerUsd, low: pctPerUsd / spread, high: pctPerUsd * spread, basis: 'prior' as const, tier: null });

  it('converts the moved work with the leaving and the joining plan factors', () => {
    const impact = moveImpact({
      usdPerHour: 4,
      from: { used: 60, rate: 3, conversion: conv(0.5), budgetStop: NOW + 10 * H },
      to: { used: 20, rate: 0.5, conversion: conv(0.125), budgetStop: NOW + 10 * H },
      now: NOW,
    });
    // Leaving: 3 - 4×0.5 = 1 %/h for 10 h → 70 instead of 90. Joining: 0.5 + 4×0.125 = 1 %/h → 30 instead of 25.
    expect(impact.left.rateAfter).toBeCloseTo(1, 6);
    expect(impact.left.endNow).toBe(90);
    expect(impact.left.endAfter).toBe(70);
    expect(impact.joined.rateAfter).toBeCloseTo(1, 6);
    expect(impact.joined.endNow).toBe(25);
    expect(impact.joined.endAfter).toBe(30);
    expect(impact.joined.endAfterLow!).toBeLessThan(30);
    expect(impact.joined.endAfterHigh!).toBeGreaterThan(30);
    expect(impact.left.endAfterLow!).toBeLessThan(70);
    expect(impact.left.endAfterHigh!).toBeGreaterThan(70);
  });

  it('caps at 100, reports the run-out time and never lets the plan left go below zero burn', () => {
    const impact = moveImpact({
      usdPerHour: 10,
      from: { used: 50, rate: 1, conversion: conv(0.5), budgetStop: NOW + 10 * H },
      to: { used: 90, rate: 1, conversion: conv(0.5), budgetStop: NOW + 10 * H },
      now: NOW,
    });
    expect(impact.left.rateAfter).toBe(0);
    expect(impact.joined.endAfter).toBe(100);
    expect(impact.joined.runsOutAfter).toBe(NOW + (10 / 6) * H);
  });
});

describe('PlanCostTracker', () => {
  const dirs: string[] = [];
  afterEach(() => {
    for (const d of dirs.splice(0)) rmSync(d, { recursive: true, force: true });
  });

  it('records valid cost reports, persists them, and ignores the rest', async () => {
    const dir = mkdtempSync(join(tmpdir(), 'plan-cost-'));
    dirs.push(dir);
    let now = NOW;
    const file = join(dir, 'plan-agent-cost-history.json');
    const tracker = new PlanCostTracker(file, () => now);
    await tracker.record('s1', 1.25);
    await tracker.record('s1', 'x');
    await tracker.record('s1', -1);
    await tracker.record('s1', Number.NaN);
    await tracker.record('', 2);
    now += 2 * M;
    await tracker.record('s1', 1.5);
    await tracker.flushed();
    expect(await tracker.costs('s1')).toEqual([{ at: NOW, cost: 1.25 }, { at: NOW + 2 * M, cost: 1.5 }]);
    expect(await tracker.costs('none')).toEqual([]);
    const saved = JSON.parse(readFileSync(file, 'utf8'));
    expect(saved.s1.length).toBeGreaterThanOrEqual(1);
    const reloaded = new PlanCostTracker(file, () => now);
    expect((await reloaded.snapshot()).s1.length).toBe(saved.s1.length);
  });
});
