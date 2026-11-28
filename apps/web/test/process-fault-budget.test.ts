/**
 * When an uncaught error ends the web server (process-fault-budget.ts): only one source repeating at a broken rate.
 * Before 2026-11 any five uncaught errors within a minute ended the office.
 */
import { mkdtempSync, readFileSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { describe, expect, it } from 'vitest';
import { PROCESS_FAULT_LIMITS, ProcessFaultBudget, faultSource, recordFaultExit } from '../src/process-fault-budget.js';

function raisedAt(line: number, message: string): Error {
  const error = new Error(message);
  error.stack = `Error: ${message}\n    at feature (/app/dist/feature-${line}.js:${line}:7)\n    at listOnTimeout (node:internal/timers:581:17)`;
  return error;
}

describe('process fault budget', () => {
  it('never ends the process for errors from different sources, however close together', () => {
    const budget = new ProcessFaultBudget();
    for (let i = 0; i < 500; i++) expect(budget.note(raisedAt(i, 'boom'), 1_000 + i).exit).toBe(false);
  });

  it('does not end the process for five unrelated errors within a minute, which the old rule did', () => {
    const budget = new ProcessFaultBudget();
    const verdicts = [1, 2, 3, 4, 5].map((i) => budget.note(raisedAt(i, `fault ${i}`), i * 1000));
    expect(verdicts.every((verdict) => !verdict.exit)).toBe(true);
  });

  it('ends the process when one source repeats once a second for a minute, and says why', () => {
    const budget = new ProcessFaultBudget();
    let verdict = budget.note(raisedAt(7, 'id 0'), 0);
    for (let i = 1; i < PROCESS_FAULT_LIMITS.repeats; i++) {
      expect(verdict.exit).toBe(false);
      // Only the message differs between repeats: the source is the frame that raised it.
      verdict = budget.note(raisedAt(7, `id ${i}`), i * 990);
    }
    expect(verdict).toMatchObject({ exit: true, count: PROCESS_FAULT_LIMITS.repeats });
    expect(verdict.exit && verdict.reason).toContain('feature-7.js:7:7');
  });

  it('forgives a source that repeats more slowly than the limit', () => {
    const budget = new ProcessFaultBudget();
    for (let i = 0; i < 10 * PROCESS_FAULT_LIMITS.repeats; i++)
      expect(budget.note(raisedAt(9, 'slow'), i * 1_500).exit).toBe(false);
  });

  it('names a rejection that is not an Error by its type and text', () => {
    expect(faultSource('socket closed')).toBe('string: socket closed');
    expect(faultSource(undefined)).toBe('undefined: undefined');
  });

  it('records the reason in a file before the exit', () => {
    const dir = mkdtempSync(join(tmpdir(), 'fault-budget-'));
    try {
      const budget = new ProcessFaultBudget({ repeats: 2, windowMs: 1000 });
      budget.note(raisedAt(3, 'a'), 0);
      const verdict = budget.note(raisedAt(3, 'b'), 10);
      if (!verdict.exit) throw new Error('expected an exit');
      const file = join(dir, 'process-fault-exit.json');
      recordFaultExit(file, verdict, raisedAt(3, 'b'), 10);
      const record = JSON.parse(readFileSync(file, 'utf8')) as Record<string, unknown>;
      expect(record).toMatchObject({ count: 2, reason: verdict.reason, source: verdict.source });
      expect(record.error).toContain('feature-3.js');
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });
});
