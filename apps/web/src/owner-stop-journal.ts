import { join, resolve } from 'node:path';
import { getDataDir } from './config/instance.js';
import { nativeOffice, type NativeOwnerStops } from './owner-auth/native-module.js';

export interface PendingOwnerStop { fence: string; notAfter: number }

let configured: string | undefined;
let binding: { path: string; journal: NativeOwnerStops } | undefined;

function journal(): NativeOwnerStops {
  const path = configured ?? join(getDataDir(), 'owner-stops');
  if (binding?.path !== path) {
    const { OfficeOwnerStops } = nativeOffice();
    binding = { path, journal: new OfficeOwnerStops(resolve(path)) };
  }
  return binding.journal;
}

/** Tests can reopen the same journal as a restarted Office would. */
export function useOwnerStopJournal(path?: string): void {
  configured = path;
  binding = undefined;
}

export function ownerStopPending(sessionId: string): boolean {
  return journal().pending(sessionId);
}

export function settleOwnerStopRecord(
  sessionId: string,
  fence: string,
  retryMs: number,
  observe: () => Promise<string>
): Promise<void> {
  return journal().settle(sessionId, fence, retryMs, observe);
}

export function pendingOwnerStops(): Array<[string, PendingOwnerStop]> {
  try {
    return journal().records().map(({ sessionId, fence, notAfter }) => [sessionId, { fence, notAfter }]);
  } catch (error) {
    console.error('[owner-stop] stop records unreadable; holding input:', error);
    return [];
  }
}

/** Publish the input hold before sending the owner's stop to the laptop. */
export function recordOwnerStop(sessionId: string, { fence, notAfter }: PendingOwnerStop): void {
  journal().record(sessionId, fence, notAfter);
}

/** A definitive outcome permits the journal to retry only this hold's removal. */
export async function finishConfirmedOwnerStop(sessionId: string, fence: string, retryMs: number): Promise<void> {
  await journal().finishConfirmed(sessionId, fence, retryMs);
}

export function clearOwnerStop(sessionId: string, fence: string): boolean {
  try {
    return journal().clear(sessionId, fence);
  } catch (error) {
    console.error('[owner-stop] could not clear a settled stop record:', error);
    return false;
  }
}
