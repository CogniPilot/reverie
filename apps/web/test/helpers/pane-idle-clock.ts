import { vi } from 'vitest';
import type { NativePaneDeadline } from '../../src/owner-auth/native-module.js';
import { Session } from '../../src/session.js';

interface PaneIdleEffects {
  _watchIdleDeadline(deadline: NativePaneDeadline | null | undefined): void;
  _confirmIdle(id: number): void;
}

const effects = Session.prototype as unknown as PaneIdleEffects;

/** Drive native timer receipts with Vitest's clock while exercising Rust's check. */
export function usePaneIdleTestClock(options?: Parameters<typeof vi.useFakeTimers>[0]): void {
  vi.useFakeTimers(options);
  vi.spyOn(effects, '_watchIdleDeadline').mockImplementation(function (this: PaneIdleEffects, deadline) {
    if (!deadline) return;
    const { id, delayMs } = deadline;
    setTimeout(() => this._confirmIdle(id), delayMs);
  });
}

export function restorePaneIdleTestClock(): void {
  vi.mocked(effects._watchIdleDeadline).mockRestore?.();
}
