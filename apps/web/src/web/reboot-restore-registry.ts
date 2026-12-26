/** Connect console visibility and launch effects to the native reboot offer. */
import { nativeOffice } from '../owner-auth/native-module.js';
import type { RebootAdmission, RebootObservations, RebootRestoreEntry } from '../reboot-restore.js';

type SelectSession = (owner: string | undefined, sessionId: string) => boolean;
type RestoreRow = { id: string; owner?: string; entry: string };
declare const restoreFlight: unique symbol;
interface NativeRebootFlight {
  readonly [restoreFlight]: true;
}

export interface NativeRebootPlan {
  set(entries: string[], now: number): void;
  view(includeHeld: boolean, now: number, automaticOnly: boolean): { revision: string; rows: RestoreRow[] };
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

export class RebootRestoreRegistry {
  private binding?: NativeRebootPlan;

  private get plan(): NativeRebootPlan {
    return this.binding ??= new (nativeOffice().OfficeRebootPlan)();
  }

  set(entries: readonly RebootRestoreEntry[]): void {
    this.plan.set(entries.map((entry) => JSON.stringify(entry)), Date.now());
  }

  list(canAccess: SelectSession, automaticOnly = false): RebootRestoreEntry[] {
    const { rows } = this.plan.view(false, Date.now(), automaticOnly);
    return rows.filter(({ id, owner }) => canAccess(owner, id)).map(({ entry }) => decodeEntry(entry));
  }

  begin(owner?: string): RebootRestoreFlight | undefined {
    const plan = this.plan;
    const flight = plan.begin(owner);
    if (!flight) return undefined;
    return {
      take: (canAccess, sessionIds, automaticOnly = false) => {
        const { revision, rows } = plan.view(false, Date.now(), automaticOnly);
        const wanted = sessionIds ? new Set(sessionIds) : undefined;
        const selected = rows.filter(({ id, owner }) => (!wanted || wanted.has(id)) && canAccess(owner, id));
        return plan.take(flight, revision, selected.map(({ id }) => id), automaticOnly).map(decodeEntry);
      },
      current: (sessionId) => plan.current(flight, sessionId, Date.now()),
      admitRebuild: (sessionId, observations) => plan.admitRebuild(flight, sessionId, Date.now(), observations),
      consume: (sessionId) => plan.consume(flight, sessionId),
      finish: () => plan.finish(flight, Date.now()),
    };
  }

  clear(canAccess: SelectSession, includeHeld = true): number {
    const { rows, revision } = this.plan.view(includeHeld, Date.now(), false);
    const selected = rows.filter(({ id, owner }) => canAccess(owner, id));
    return this.plan.dismiss(revision, selected.map(({ id }) => id));
  }

  reset(): void {
    this.binding?.reset();
  }
}

function decodeEntry(wire: string): RebootRestoreEntry {
  return JSON.parse(wire) as RebootRestoreEntry;
}

export const rebootRestoreRegistry = new RebootRestoreRegistry();
