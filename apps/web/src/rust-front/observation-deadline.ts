/** A callback listens once to the native owner's original cancellable observation timer. */
import type { NativePaneDeadline } from '../owner-auth/native-module.js';
import { TerminalLaneFault } from './terminal-lane-fault.js';

export type ObservationWait = (handle: number, deadline: number, delayMs: number) => Promise<boolean>;
export function observationDeadline(value: unknown, handle: () => number, wait?: ObservationWait): NativePaneDeadline | null {
  if (value === null) return null;
  if (value === undefined || typeof value !== 'object' || Array.isArray(value)) throw new Error('Invalid observation deadline');
  const { id, delayMs } = value as Record<string, unknown>;
  if (typeof id !== 'number' || !Number.isSafeInteger(id) || id < 1 || typeof delayMs !== 'number' || !Number.isSafeInteger(delayMs) || delayMs < 1)
    throw new Error('Invalid observation deadline');
  let listened = false;
  return { id, delayMs, listen(onElapsed) {
    if (listened) return;
    if (!wait) throw new TerminalLaneFault(503, 'Office observation deadlines are unavailable');
    listened = true;
    void wait(handle(), id, delayMs).then((elapsed) => { if (elapsed) onElapsed(); })
      .catch((error: unknown) => { console.warn('[terminal] Observation deadline could not be confirmed.', error); });
  } };
}
