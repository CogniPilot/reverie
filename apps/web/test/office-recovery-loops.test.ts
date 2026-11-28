/**
 * The crash wake, the supervisor and the escalation each on its own timer (office-recovery-loops.ts). They used to ride
 * one pass behind the crash wake, so a wake that hung held up every repair of the office.
 */
import { describe, expect, it, vi } from 'vitest';
import { startOfficeRecoveryLoops } from '../src/office-recovery-loops.js';

describe('office recovery loops', () => {
  it('keeps the supervisor and the escalation running while the crash wake hangs', async () => {
    vi.useFakeTimers();
    try {
      const timers: Array<() => unknown> = [];
      const order: string[] = [];
      // A wake that never returns, joined by every later firing as CompanyWake.tick does.
      const hung = new Promise<never>(() => {});
      const wake = vi.fn(() => hung);
      const selfRestart = vi.fn(async () => {
        order.push('self-restart');
      });
      const supervisor = vi.fn(async () => {
        order.push('supervisor');
      });
      const escalation = vi.fn(async () => {
        order.push('escalation');
      });
      startOfficeRecoveryLoops(
        { wake, supervise: [selfRestart, () => undefined, supervisor], escalate: escalation },
        (_description, run) => {
          timers.push(run);
          setInterval(run, 30_000);
        }
      );
      expect(timers).toHaveLength(3);
      await vi.advanceTimersByTimeAsync(90_000);
      expect(supervisor).toHaveBeenCalledTimes(4);
      expect(escalation).toHaveBeenCalledTimes(4);
      // The office's restart check still goes first on the supervisor's timer.
      expect(order.filter((step) => step !== 'escalation').slice(0, 2)).toEqual(['self-restart', 'supervisor']);
    } finally {
      vi.useRealTimers();
    }
  });
});
