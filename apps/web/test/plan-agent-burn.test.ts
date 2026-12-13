/** Cost telemetry sampling and persistence. */
import { mkdtempSync, readFileSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { afterEach, describe, expect, it } from 'vitest';
import {
  addCostSample,
  COST_HISTORY_MS,
  PlanCostTracker,
  type CostSample,
} from '../src/plan-agent-burn.js';

const M = 60 * 1000;
const NOW = Date.UTC(2026, 9, 31);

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
