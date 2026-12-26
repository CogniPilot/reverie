import { vi } from 'vitest';
import { nativeOffice, type NativeSessionTerminal } from '../../src/owner-auth/native-module.js';

/** Advance the delivery clock in tests while keeping the native retry admission. */
export function useFirstRunTestClock(): void {
  vi.useFakeTimers();
  const prototype: NativeSessionTerminal = nativeOffice().OfficeSessionTerminal.prototype;
  const nextRetry = prototype.nextFirstRunRetry;
  vi.spyOn(prototype, 'nextFirstRunRetry').mockImplementation(function (this: NativeSessionTerminal) {
    const retry = nextRetry.call(this);
    if (!retry) return;
    return {
      id: retry.id,
      delayMs: retry.delayMs,
      listen: (onElapsed) => { setTimeout(onElapsed, retry.delayMs); },
    };
  });
}
