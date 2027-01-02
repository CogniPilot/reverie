/** Stable pane view: flags and probe authority remain in the front's session subject. */
import type { NativePaneActivity, NativePaneDeadline } from '../owner-auth/native-module.js';
import { documentCall, units, type AsyncDocumentWire } from './document-transfer.js';
import { scalar } from './wire-number.js';
import { observationDeadline, type ObservationWait } from './observation-deadline.js';
import { TerminalLaneFault } from './terminal-lane-fault.js';
import type { ProbeResult } from './terminals.js';
import { terminalReads } from './terminal-reads.js';

export interface PaneWaiters { deadline: ObservationWait; probe: (handle: number, probe: number) => Promise<ProbeResult>; document?: AsyncDocumentWire }
type ProbeValue = boolean | null | undefined;
type NativePaneIdleStep = NonNullable<ReturnType<NativePaneActivity['elapsed']>>;
interface Pending { promise?: Promise<ProbeValue>; cause: { set: boolean; value: unknown } }
function object(value: unknown): Record<string, unknown> {
  if (value === null || typeof value !== 'object' || Array.isArray(value)) throw new Error('Invalid pane observation');
  return value as Record<string, unknown>;
}
function id(value: unknown): number | null {
  if (value === null) return null;
  if (typeof value !== 'number' || !Number.isInteger(value) || value < 1 || value > 0xffffffff) throw new Error('Invalid pane probe identity');
  return value;
}
function idleAction(value: unknown): NativePaneIdleStep['action'] {
  switch (value) {
    case 'read': case 'recheck': case 'working': case 'announce-idle': case 'already-idle': return value;
    default: throw new Error('Invalid pane idle step');
  }
}

export class FrontPaneActivity implements NativePaneActivity {
  private readonly pending = new Map<number, Pending>();
  constructor(private readonly handle: () => number, private readonly waiters?: PaneWaiters) {}
  private call<T>(kind: string, fields: Record<string, unknown>, validate: (reply: Record<string, unknown>) => T): T {
    return documentCall('sessionPane', { handle: this.handle(), action: { kind, ...fields } }, (reply) => validate(object(reply)));
  }
  private snapshot() {
    const reply = object(terminalReads().request({ sessionActivity: { request: { kind: 'paneState', handle: this.handle() } } }));
    const row = object(object(reply.sessionActivity).outcome);
    if (row.kind !== 'paneState' || typeof row.working !== 'boolean' || typeof row.probeInFlight !== 'boolean' ||
      !(row.probeWorking === null || typeof row.probeWorking === 'boolean')) throw new Error('Invalid pane snapshot');
    return { working: row.working, probeInFlight: row.probeInFlight, probeWorking: row.probeWorking };
  }
  get working(): boolean { return this.snapshot().working; }
  get watching(): string | null {
    return this.call('snapshot', {}, (row) => {
      if (row.kind !== 'snapshot' || !(row.watching === null || typeof row.watching === 'string')) throw new Error('Invalid pane watching label');
      return row.watching;
    });
  }
  get probeWorking(): boolean | null { return this.snapshot().probeWorking; }
  get probeInFlight(): boolean { return this.snapshot().probeInFlight; }
  private done(kind: string, fields: Record<string, unknown> = {}): void {
    this.call(kind, fields, (row) => { if (row.kind !== 'done') throw new Error('Invalid pane acknowledgement'); });
  }
  private settled(kind: string, probe: number, fields: Record<string, unknown> = {}): boolean {
    return this.call(kind, { id: probe, ...fields }, (row) => {
      if (row.kind !== 'settled' || typeof row.value !== 'boolean') throw new Error('Invalid pane settlement');
      return row.value;
    });
  }
  noteWorking(): boolean {
    return this.call('noteWorking', {}, (row) => {
      if (row.kind !== 'changed' || typeof row.value !== 'boolean') throw new Error('Invalid pane transition');
      return row.value;
    });
  }
  noteIdle(): void { this.done('noteIdle'); }
  clearWatching(): void { this.done('clearWatching'); }
  beginProbe(now: number): number | null {
    return this.call('beginProbe', { now: scalar(now) }, (row) => {
      if (row.kind !== 'probe') throw new Error('Invalid pane probe');
      return id(row.id);
    });
  }
  private shared(kind: string, fields: Record<string, unknown> = {}): number | null {
    return this.call(kind, fields, (row) => {
      if (row.kind !== 'shared') throw new Error('Invalid shared pane probe');
      return id(row.id);
    });
  }
  private waiting(probe: number): Promise<ProbeValue> {
    const entry: Pending = this.pending.get(probe) ?? { cause: { set: false, value: undefined as unknown } };
    if (!entry.promise) {
      if (!this.waiters) throw new TerminalLaneFault(503, 'Office pane replies are unavailable');
      const { cause } = entry;
      let confirmed = false;
      const promise: Promise<ProbeValue> = this.waiters.probe(this.handle(), probe).then((result) => {
        confirmed = true;
        if (result.kind === 'unknown') return undefined;
        if (result.kind === 'observed') return result.working;
        throw cause.set ? cause.value : new Error('Original pane probe was rejected');
      }).finally(() => {
        if (entry.promise !== promise) return;
        if (!confirmed) {
          // A later reader can await the same original verdict and local rejection cause.
          entry.promise = undefined;
          return;
        }
        this.pending.delete(probe);
        try { this.done('releaseProbeResult', { id: probe }); } catch { /* Keep an uncertain original result with its owner. */ }
      });
      entry.promise = promise;
      this.pending.set(probe, entry);
    }
    // Separate callers receive separate promises carrying the same original verdict and cause.
    return entry.promise.then((value) => value);
  }
  shareProbe(probe: number): Promise<ProbeValue> | null {
    const shared = this.shared('shareProbe', { id: probe });
    if (shared === null) return null;
    try { return this.waiting(shared); }
    catch (error) {
      try { this.settled('cancelProbe', shared); this.done('releaseProbeResult', { id: shared }); } catch { /* No reassignment of an uncertain probe. */ }
      throw error;
    }
  }
  joinProbe(): Promise<ProbeValue> | null {
    const probe = this.shared('joinProbe');
    return probe === null ? null : this.waiting(probe);
  }
  completeProbe(probe: number, working?: boolean, watching?: string): boolean | null {
    return this.call('completeProbe', { id: probe, working: working ?? null, watching: watching === undefined ? null : units(watching) }, (row) => {
      if (row.kind !== 'changed' || !(row.value === null || typeof row.value === 'boolean')) throw new Error('Invalid pane capture');
      return row.value;
    });
  }
  cancelProbe(probe: number): void { this.settled('cancelProbe', probe); }
  resolveProbe(probe: number, current: boolean, working?: boolean): void { this.settled('resolveProbe', probe, { current, working: working ?? null }); }
  rejectProbe(probe: number, error: unknown): void {
    const cause = this.pending.get(probe)?.cause;
    const staged = cause !== undefined && !cause.set;
    if (staged) { cause.set = true; cause.value = error; }
    try {
      if (!this.settled('rejectProbe', probe) && staged) { cause.set = false; cause.value = undefined; }
    } catch (failure) {
      if (staged && failure instanceof TerminalLaneFault && !failure.outcomeUnknown) { cause.set = false; cause.value = undefined; }
      throw failure;
    }
  }
  private step(value: unknown): NativePaneIdleStep | null {
    if (value === null) return null;
    const row = object(value);
    return { action: idleAction(row.action), next: observationDeadline(row.next, this.handle, this.waiters?.deadline) ?? undefined };
  }
  composerSeen(): NativePaneDeadline | null {
    return this.call('composerSeen', {}, (row) => {
      if (row.kind !== 'deadline') throw new Error('Invalid pane idle deadline');
      return observationDeadline(row.next, this.handle, this.waiters?.deadline);
    });
  }
  elapsed(probe: number, lastActivityAt: number, now: number): NativePaneIdleStep | null {
    return this.call('elapsed', { id: probe, lastActivityAt: scalar(lastActivityAt), now: scalar(now) }, (row) => {
      if (row.kind !== 'step') throw new Error('Invalid pane idle reply');
      return this.step(row.step);
    });
  }
  observed(probe: number, current: boolean, working: boolean | undefined, lastActivityAt: number, now: number, starting: boolean): NativePaneIdleStep | null {
    return this.call('observed', { id: probe, current, working: working ?? null, lastActivityAt: scalar(lastActivityAt), now: scalar(now), starting }, (row) => {
      if (row.kind !== 'step') throw new Error('Invalid pane observation reply');
      return this.step(row.step);
    });
  }
  discardReads(): void { this.done('discardReads'); }
}
