/** Connect console visibility and launch effects to the native reboot offer. */
import { nativeOffice } from '../owner-auth/native-module.js';
import type { RebootRestoreEntry } from '../reboot-restore.js';

type SelectSession = (owner: string | undefined, sessionId: string) => boolean;
type RestoreRow = { id: string; entry: RebootRestoreEntry };

export interface NativeRebootPlan {
  set(entries: readonly RebootRestoreEntry[], now: number): void;
  view(includeHeld: boolean, now?: number): { revision: string; rows: RestoreRow[] };
  take(revision: string, ids: string[], spender?: string): RebootRestoreEntry[];
  dismiss(revision: string, ids: string[]): number;
  release(spender: string | undefined, keep: string[], now: number): void;
  begin(owner?: string): boolean;
  end(owner?: string): void;
  reset(): void;
}

export class RebootRestoreRegistry {
  private binding?: NativeRebootPlan;

  private get plan(): NativeRebootPlan {
    return this.binding ??= new (nativeOffice().OfficeRebootPlan)();
  }

  set(entries: readonly RebootRestoreEntry[]): void {
    this.plan.set(entries, Date.now());
  }

  list(canAccess: SelectSession): RebootRestoreEntry[] {
    const { rows } = this.plan.view(false, Date.now());
    return rows.filter(({ id, entry }) => canAccess(entry.owner, id)).map(({ entry }) => entry);
  }

  take(
    canAccess: SelectSession,
    sessionIds: readonly string[] | undefined,
    spender: string | undefined,
  ): RebootRestoreEntry[] {
    const { revision, rows } = this.plan.view(false, Date.now());
    const wanted = sessionIds ? new Set(sessionIds) : undefined;
    const selected = rows.filter(({ id, entry }) => (!wanted || wanted.has(id)) && canAccess(entry.owner, id));
    return this.plan.take(revision, selected.map(({ id }) => id), spender);
  }

  releaseFlight(spender: string | undefined, keep: readonly RebootRestoreEntry[]): void {
    this.plan.release(spender, keep.map(({ sessionId }) => sessionId), Date.now());
  }

  clear(canAccess: SelectSession): number {
    const { rows, revision } = this.plan.view(true);
    const selected = rows.filter(({ id, entry }) => canAccess(entry.owner, id));
    return this.plan.dismiss(revision, selected.map(({ id }) => id));
  }

  beginSpending(owner?: string): boolean {
    return this.plan.begin(owner);
  }

  endSpending(owner?: string): void {
    this.plan.end(owner);
  }

  reset(): void {
    this.binding?.reset();
  }
}

export const rebootRestoreRegistry = new RebootRestoreRegistry();
