/**
 * A usage-history write that fails is reported, not dropped: the plan rows carry the reason until a later write succeeds.
 * Synthetic fixtures only.
 */
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { chmodSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { PlanService } from '../src/plan-accounts.js';

// The failure cases make the data directory read-only, which root ignores.
const asRoot = process.getuid?.() === 0;

describe('plan usage history write failures', () => {
  let dir: string;
  let history: string;

  const service = () =>
    new PlanService({
      reader: { read: async () => ({ id: '', label: '', provider: 'anthropic', status: 'ready', updatedAt: 0, usage: null }) as never },
      sessions: () => [],
      coordinatorIds: () => [],
      historyFile: history,
      home: dir,
    });

  beforeEach(() => {
    dir = mkdtempSync(join(tmpdir(), 'plan-history-errors-'));
    history = join(dir, 'plan-usage-history.json');
    writeFileSync(history, JSON.stringify({ 'acct-one': [{ at: 1000, weekly: 27 }] }));
    // A marks entry makes the load save the history once, through the normal write path.
    writeFileSync(join(dir, 'plan-usage-marks.json'), JSON.stringify([{ account: 'acct-one', at: 1000 }]));
  });
  afterEach(() => {
    chmodSync(dir, 0o700);
    rmSync(dir, { recursive: true, force: true });
  });

  it.skipIf(asRoot)('records a failed write with its error code and logs it once', async () => {
    const warn = vi.spyOn(console, 'warn').mockImplementation(() => {});
    chmodSync(dir, 0o500); // the temporary file beside the history cannot be created
    const plans = service();
    await plans.usageHistory();
    await plans.settled();
    expect(plans.historyError()).toMatch(/^Usage history could not be saved \(EACCES\); new samples live only until the server restarts\.$/);
    expect(warn).toHaveBeenCalledTimes(1);
    // A second write that fails the same way is not logged again.
    (plans as unknown as { saveHistory(): void }).saveHistory();
    await plans.settled();
    expect(plans.historyError()).not.toBeNull();
    expect(warn).toHaveBeenCalledTimes(1);
    warn.mockRestore();
  });

  it.skipIf(asRoot)('clears the failure once a later write succeeds', async () => {
    const warn = vi.spyOn(console, 'warn').mockImplementation(() => {});
    chmodSync(dir, 0o500);
    const plans = service();
    await plans.usageHistory();
    await plans.settled();
    expect(plans.historyError()).not.toBeNull();
    chmodSync(dir, 0o700);
    // rows() records a sample only for configured accounts; the marks path above is the write under test, so write again directly.
    (plans as unknown as { saveHistory(): void }).saveHistory();
    await plans.settled();
    expect(plans.historyError()).toBeNull();
    warn.mockRestore();
  });

  it('reports nothing when writes succeed, and records when the history was saved', async () => {
    const before = Date.now();
    const plans = service();
    expect(plans.historySavedAt()).toBeNull();
    await plans.usageHistory();
    await plans.settled();
    expect(plans.historyError()).toBeNull();
    expect(plans.historySavedAt()).toBeGreaterThanOrEqual(before);
  });

  it.skipIf(asRoot)('leaves the save time empty when the write fails', async () => {
    const warn = vi.spyOn(console, 'warn').mockImplementation(() => {});
    chmodSync(dir, 0o500);
    const plans = service();
    await plans.usageHistory();
    await plans.settled();
    expect(plans.historySavedAt()).toBeNull();
    warn.mockRestore();
  });
});
