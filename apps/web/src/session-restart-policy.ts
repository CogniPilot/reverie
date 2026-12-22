import type { Session } from './session.js';
import { nativeOffice } from './owner-auth/native-module.js';

export interface RestartEvidence {
  busy: boolean;
  working: boolean;
  runningTasks: boolean;
  openDialog: boolean;
  lastSubmitAt: number;
  lastActivityAt: number;
}

export interface NativeRuntimeFlights {
  current(id: string): number | null | undefined;
  claim(id: string): number | null | undefined;
  release(id: string, generation: number): boolean;
}

let flights: NativeRuntimeFlights | undefined;

function registry(): NativeRuntimeFlights {
  return flights ??= new (nativeOffice().OfficeRuntimeFlights)();
}

export const runtimeSwitches = {
  has(id: string): boolean {
    return registry().current(id) != null;
  },
  claim(id: string): (() => void) | undefined {
    const owner = registry();
    const generation = owner.claim(id);
    if (generation == null) return undefined;
    return () => { owner.release(id, generation); };
  },
  delete(id: string): boolean {
    const owner = registry();
    const generation = owner.current(id);
    return generation != null && owner.release(id, generation);
  },
};

/** Work evidence, rather than the display status, protects a runtime transaction. */
export function restartEligibility(
  session: Pick<
    Session,
    'isBusy' | 'isWorking' | 'runningTaskCount' | 'lastSubmitAt' | 'lastActivityAt' | 'paneDialog'
  >,
  now = Date.now()
): { blocked: boolean; recoverable: boolean } {
  return nativeOffice().officeRestartEligibility({
    busy: Boolean(session.isBusy()),
    working: Boolean(session.isWorking),
    runningTasks: session.runningTaskCount > 0,
    openDialog: Boolean(session.paneDialog),
    lastSubmitAt: session.lastSubmitAt ?? Number.NaN,
    lastActivityAt: session.lastActivityAt ?? Number.NaN,
  }, now);
}
