import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { mkdirSync, mkdtempSync, readFileSync, rmdirSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { PlanUsageHistory } from '../src/plan-usage-history.js';

describe('plan usage history persistence', () => {
  let root: string;
  let file: string;
  let lock: string;
  const now = Date.UTC(2026, 11, 13, 14);
  const sample = { at: now, weekly: 27 };
  const observed = [{ account: 'acct-one', source: 'provider', weekly: 27 }] as const;

  beforeEach(() => {
    root = mkdtempSync(join(tmpdir(), 'plan-history-errors-'));
    file = join(root, 'plan-usage-history.json');
    lock = join(root, 'plan-usage-history.lock');
  });

  afterEach(() => {
    vi.restoreAllMocks();
    rmSync(root, { recursive: true, force: true });
  });

  it('keeps an observed sample through failed writes and retries its publication', async () => {
    const warn = vi.spyOn(console, 'warn').mockImplementation(() => {});
    const usage = new PlanUsageHistory(root);
    mkdirSync(lock);
    const failed = await usage.refresh(now, [...observed]);
    expect(failed.history).toEqual({ 'acct-one': [sample] });
    expect(failed.error).toMatch(/^Usage history could not be saved \([A-Z_]+\)/);
    expect(failed.savedAt).toBeNull();
    expect((await usage.refresh(now + 1, [])).error).toBe(failed.error);
    expect(warn).toHaveBeenCalledTimes(1);

    rmdirSync(lock);
    const saved = await usage.refresh(now + 2, []);
    expect(saved.error).toBeNull();
    expect(saved.savedAt).toBeGreaterThan(0);
    expect(JSON.parse(readFileSync(file, 'utf8'))).toEqual({ 'acct-one': [sample] });
  });

  it('settles all observations accepted before the shutdown barrier', async () => {
    const usage = new PlanUsageHistory(root);
    const first = usage.refresh(now, [...observed]);
    const secondAt = now + 600_000;
    const second = usage.refresh(secondAt, [{ ...observed[0], weekly: 31 }]);
    await usage.settled();
    expect(JSON.parse(readFileSync(file, 'utf8'))).toEqual({
      'acct-one': [sample, { at: secondAt, weekly: 31 }],
    });
    await Promise.all([first, second]);
  });

  it('keeps the stored bytes when a history file cannot be decoded', async () => {
    vi.spyOn(console, 'warn').mockImplementation(() => {});
    writeFileSync(file, 'corrupt history\n', { mode: 0o600 });
    const receipt = await new PlanUsageHistory(root).refresh(now, [...observed]);
    expect(receipt.error).toContain('HISTORY_INVALID');
    expect(receipt.savedAt).toBeNull();
    expect(readFileSync(file, 'utf8')).toBe('corrupt history\n');
  });
});
