import { vi } from 'vitest';
import { nativeOffice, type NativeSubmitCheck } from '../../src/owner-auth/native-module.js';

let restoreDeadline: (() => void) | undefined;

/** Deliver native submit tickets on the fixture clock, including callbacks queued before cancellation. */
export function useFakeSubmitTimers(options?: Parameters<typeof vi.useFakeTimers>[0]): void {
  vi.useFakeTimers(options);
  const office = nativeOffice();
  const prototype: NativeSubmitCheck = office.OfficeSubmitCheck.prototype;
  const next = prototype.nextDeadline;
  const spy = vi.spyOn(prototype, 'nextDeadline').mockImplementation(function (this: NativeSubmitCheck) {
    const deadline = next.call(this);
    if (!deadline) return deadline;
    const { id, delayMs } = deadline;
    return {
      id,
      delayMs,
      listen(onElapsed) {
        setTimeout(onElapsed, delayMs);
      },
    };
  });
  const delivery = vi.spyOn(office, 'officeTerminalDeliverySleep').mockImplementation(
    (delayMs) => new Promise((resolve) => setTimeout(resolve, delayMs))
  );
  restoreDeadline = () => {
    delivery.mockRestore();
    spy.mockRestore();
  };
}

export function useRealSubmitTimers(): void {
  restoreDeadline?.();
  restoreDeadline = undefined;
  vi.useRealTimers();
}
