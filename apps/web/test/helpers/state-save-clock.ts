import { vi } from 'vitest';
import { nativeOffice, type NativeSaveWake } from '../../src/owner-auth/native-module.js';

/** Advance delivery with fake time. Rust still owns cancellation and admission. */
export function useStateSaveTestClock(): () => void {
  vi.useFakeTimers();
  const listener = vi.spyOn(nativeOffice().OfficeSaveWake.prototype, 'listen')
    .mockImplementation(function (this: NativeSaveWake, onElapsed) {
      setTimeout(onElapsed, this.delayMs);
    });
  return () => listener.mockRestore();
}
