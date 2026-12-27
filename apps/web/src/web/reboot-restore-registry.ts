/** Connect console visibility and launch effects to the native reboot offer. */
import { nativeOffice } from '../owner-auth/native-module.js';
import type { RebootAdmission, RebootObservations, RebootRestoreEntry } from '../reboot-restore.js';

type SelectSession = (owner: string | undefined, sessionId: string) => boolean;
type RestoreRow = { id: string; owner?: string };
declare const automaticPass: unique symbol;
interface NativeAutomaticPass {
  readonly [automaticPass]: true;
}

declare const restoreFlight: unique symbol;
interface NativeRebootFlight {
  readonly [restoreFlight]: true;
  readonly owner?: string | null;
}

export interface NativeRebootPlan {
  set(entries: string[], now: number): void;
  view(includeHeld: boolean, now: number, automaticOnly: boolean, flight?: NativeRebootFlight): {
    revision: string;
    rows: RestoreRow[];
  };
  selected(revision: string, ids: string[]): string[];
  automaticPass(revision: string, ids: string[]): NativeAutomaticPass;
  nextAutomatic(pass: NativeAutomaticPass, now: number): NativeRebootFlight | null | undefined;
  take(flight: NativeRebootFlight, revision: string, ids: string[], automaticOnly: boolean): string[];
  dismiss(revision: string, ids: string[]): number;
  begin(owner?: string): NativeRebootFlight | null | undefined;
  current(flight: NativeRebootFlight, id: string, now: number): boolean;
  admitRebuild(flight: NativeRebootFlight, id: string, now: number, observations: RebootObservations): RebootAdmission;
  consume(flight: NativeRebootFlight, id: string): void;
  finish(flight: NativeRebootFlight, now: number): void;
  reset(): void;
}

export interface RebootRestoreFlight {
  take(canAccess: SelectSession, sessionIds?: readonly string[], automaticOnly?: boolean): RebootRestoreEntry[];
  current(sessionId: string): boolean;
  admitRebuild(sessionId: string, observations: RebootObservations): RebootAdmission;
  consume(sessionId: string): void;
  finish(): void;
}

/** Only the owner and id cross the visibility check. The native plan checks
 * the same revision again before returning records or acting on the ids. */
function select(
  plan: NativeRebootPlan,
  canAccess: SelectSession,
  options: {
    sessionIds?: readonly string[];
    automaticOnly?: boolean;
    includeHeld?: boolean;
    flight?: NativeRebootFlight;
  }
): [revision: string, ids: string[]] {
  const { sessionIds, automaticOnly = false, includeHeld = false, flight } = options;
  const { revision, rows } = plan.view(includeHeld, Date.now(), automaticOnly, flight);
  const wanted = sessionIds ? new Set(sessionIds) : undefined;
  const ids = rows.filter(({ id, owner }) => (!wanted || wanted.has(id)) && canAccess(owner, id)).map(row => row.id);
  return [revision, ids];
}

function wrapFlight(plan: NativeRebootPlan, flight: NativeRebootFlight): RebootRestoreFlight {
  return {
    take: (canAccess, sessionIds, automaticOnly = false) => {
      const [revision, ids] = select(plan, canAccess, { sessionIds, automaticOnly, flight });
      return plan.take(flight, revision, ids, automaticOnly).map(decodeEntry);
    },
    current: sessionId => plan.current(flight, sessionId, Date.now()),
    admitRebuild: (sessionId, observations) => plan.admitRebuild(flight, sessionId, Date.now(), observations),
    consume: sessionId => plan.consume(flight, sessionId),
    finish: () => plan.finish(flight, Date.now()),
  };
}

export class RebootRestoreRegistry {
  private binding?: NativeRebootPlan;

  private get plan(): NativeRebootPlan {
    return this.binding ??= new (nativeOffice().OfficeRebootPlan)();
  }

  set(entries: readonly RebootRestoreEntry[]): void {
    this.plan.set(entries.map((entry) => JSON.stringify(entry)), Date.now());
  }

  list(canAccess: SelectSession, automaticOnly = false): RebootRestoreEntry[] {
    return this.plan.selected(...select(this.plan, canAccess, { automaticOnly })).map(decodeEntry);
  }

  begin(owner?: string): RebootRestoreFlight | undefined {
    const flight = this.plan.begin(owner);
    return flight ? wrapFlight(this.plan, flight) : undefined;
  }

  *automatic(canAccess: SelectSession): Generator<{ owner?: string; flight: RebootRestoreFlight }> {
    const plan = this.plan;
    const pass = plan.automaticPass(...select(plan, canAccess, { automaticOnly: true }));
    for (;;) {
      const native = plan.nextAutomatic(pass, Date.now());
      if (!native) return;
      const flight = wrapFlight(plan, native);
      try {
        yield { owner: native.owner ?? undefined, flight };
      } finally {
        flight.finish();
      }
    }
  }

  clear(canAccess: SelectSession, includeHeld = true): number {
    return this.plan.dismiss(...select(this.plan, canAccess, { includeHeld }));
  }

  reset(): void {
    this.binding?.reset();
  }
}

function decodeEntry(wire: string): RebootRestoreEntry {
  return JSON.parse(wire) as RebootRestoreEntry;
}

export const rebootRestoreRegistry = new RebootRestoreRegistry();
