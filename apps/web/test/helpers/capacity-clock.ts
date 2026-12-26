import { vi } from 'vitest';
import { nativeOffice, type NativeCapacityRetry, type NativePaneDeadline } from '../../src/owner-auth/native-module.js';

/** Advance JavaScript's test clock while retaining the Rust deadline identity. */
export function bindCapacityTestClock(): () => void {
  const prototype: NativeCapacityRetry = nativeOffice().OfficeCapacityRetry.prototype;
  const note = prototype.noteOutput;
  const check = prototype.check;
  const noteSpy = vi.spyOn(prototype, 'noteOutput').mockImplementation(function (this: NativeCapacityRetry, text) {
    const deadline = note.call(this, text);
    return deadline && fakeDeadline(deadline);
  });
  const checkSpy = vi.spyOn(prototype, 'check').mockImplementation(function (this: NativeCapacityRetry, observation, timer) {
    const schedule = check.call(this, observation, timer);
    if (!schedule?.deadline) return schedule;
    return { line: schedule.line, attempt: schedule.attempt, deadline: fakeDeadline(schedule.deadline) };
  });
  return () => {
    noteSpy.mockRestore();
    checkSpy.mockRestore();
  };
}

function fakeDeadline({ id, delayMs }: NativePaneDeadline): NativePaneDeadline {
  return { id, delayMs, listen: (onElapsed) => { setTimeout(onElapsed, delayMs); } };
}
