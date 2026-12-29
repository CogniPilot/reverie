/** Private continuation of one actual Session's acknowledged launch intent.
 * The persisted row is a denial after restart, never an execution permit.
 */
import { verifyProviderLaunchAcknowledgement, type NativeSavedSessions, type NativeTabLayouts, type NativeUsageHistory, type ProviderWriterCheck } from './state-store.js';
import { nativeOffice, type NativeDirectPtyDispatch, type NativeHookAuthority, type NativeHookDispatch, type NativeWorkspaceCompletionTurn, type NativeWorkspaceStart, type NativeMainStatePublication, type NativeProviderWrite } from './owner-auth/native-module.js';

export const PROVIDER_LAUNCH_DISK_KEY = '__providerLaunchIntentsV1';
export type ProviderLaunchTransport =
  | 'local-pty'
  | 'local-mux'
  | 'native-ordinary'
  | 'protected-resource'
  | 'remote'
  | 'docker';
export interface ProviderLaunchIntent {
  readonly version: 1;
  readonly phase: 'dispatch-intent';
  readonly attemptId: string;
  readonly sessionId: string;
  readonly owner: string | null;
  readonly mode: string;
  readonly transport: ProviderLaunchTransport;
  readonly configurationDigest: string;
}

type ProviderStateEdit = {
  sessionId: string;
  previous?: ProviderLaunchIntent;
} & (
  | { kind: 'retire-unused'; next?: ProviderLaunchIntent; snapshot?: undefined }
  | { kind: 'retire-stopped'; next?: undefined; snapshot: import('./types.js').SessionState }
);

export function projectProviderState(base: string, edit: ProviderStateEdit): string {
  return nativeOffice().officeProjectProviderState(base, {
    sessionId: edit.sessionId,
    kind: edit.kind,
    previous: JSON.stringify(edit.previous),
    next: JSON.stringify(edit.next),
    snapshot: JSON.stringify(edit.snapshot),
  });
}
export interface ProviderLaunchSource {
  readonly subject: object;
  readonly sessionId: string;
  readonly owner: string | null;
  readonly mode: string;
  readonly workingDir: string;
  readonly transport: ProviderLaunchTransport;
  readonly brokerSocket?: string;
  current(): boolean;
  admitWrite?(): boolean;
  snapshot(): import('./types.js').SessionState;
}
export type ProviderLaunchExecution = Readonly<{
  kind: 'mux' | 'pty';
  sessionId: string;
  owner: string | null;
  mode: string;
  command: string;
  cwd: string;
  environment: Readonly<Record<string, string | undefined>>;
}>;

declare const directPtyExecution: unique symbol;
export type DirectPtyExecution = string & { readonly [directPtyExecution]: never };

function executionWire(execution: ProviderLaunchExecution | DirectPtyExecution): string {
  return typeof execution === 'string' ? execution : JSON.stringify({ ...execution, environment: { ...execution.environment } });
}

const MINT = Symbol('original-provider-launch');
const operations = new WeakSet<object>();

/** Binds the Rust publication to the original Session and canonical writer. */
export class ProviderLaunchPublication {
  readonly #source: ProviderLaunchSource;
  readonly #write: (operation: ProviderLaunchPublication, row: ProviderLaunchIntent) => Promise<unknown>;
  readonly #native: InstanceType<ReturnType<typeof nativeOffice>['OfficeProviderLaunch']>;
  #row?: ProviderLaunchIntent;
  #acknowledgement?: unknown;

  constructor(
    token: symbol,
    source: ProviderLaunchSource,
    write: (operation: ProviderLaunchPublication, row: ProviderLaunchIntent) => Promise<unknown>
  ) {
    if (token !== MINT) throw new Error('Original provider launch publication required');
    this.#source = Object.freeze({ ...source });
    this.#write = write;
    const { sessionId, owner, mode, workingDir, transport, brokerSocket } = this.#source;
    this.#native = new (nativeOffice().OfficeProviderLaunch)(
      JSON.stringify({ sessionId, owner, mode, workingDir, transport, brokerSocket })
    );
    operations.add(this);
  }

  /** Command construction only. The actual effect still requires prepare+claim. */
  nativeSelection(): Readonly<{ attemptId: string; socket: string }> | undefined {
    this.assertCurrent();
    const endpoint = this.#native.nativeEndpoint();
    return endpoint ? Object.freeze(endpoint) : undefined;
  }

  directPtyExecution(binary: string, args: string[], environment: string,
    overrides: Readonly<Record<string, string | undefined>>): DirectPtyExecution {
    this.assertCurrent();
    return this.#native.directPtyExecution({ broker: process.env.REVERIE_WORKER_SOCKET }, {
      binary, args, environment,
      overrides: Object.entries(overrides).map(([key, value]) => ({ key, value })),
    }) as DirectPtyExecution;
  }

  async prepare(subject: object | undefined, execution: ProviderLaunchExecution | DirectPtyExecution): Promise<void> {
    const wire = executionWire(execution);
    this.#native.checkPrepare(this.owns(subject), wire);
    this.assertCurrent();
    const row = Object.freeze(JSON.parse(this.#native.prepare(this.owns(subject), wire)) as ProviderLaunchIntent);
    this.#row = row;
    try {
      const acknowledgement = await this.#write(this, row);
      this.assertCurrent();
      this.#native.acknowledge(
        verifyProviderLaunchAcknowledgement(acknowledgement, this, this.#source.subject, row, 'current')
      );
      this.#acknowledgement = acknowledgement;
    } catch (cause) {
      this.#native.failPreparation();
      throw cause;
    }
  }

  /** The canonical writer calls this at the head of its queue, before publishing. */
  admitWriter(subject: object, row: ProviderLaunchIntent, writer: NativeMainStatePublication): NativeProviderWrite {
    const bound = this.owns(subject) && this.#row === row;
    const current = bound && operations.has(this) && this.#source.current();
    return this.#native.admitWriter(bound, current && (!this.#source.admitWrite || this.#source.admitWrite()), writer);
  }

  /** Synchronous one-use claim immediately followed by the original physical effect. */
  claim(): void {
    this.#native.checkArmed();
    this.assertCurrent();
    this.#native.claim(this.acknowledged(this.#source.subject, 'current'));
  }

  assertClaimed(subject: object | undefined, execution: ProviderLaunchExecution | DirectPtyExecution): void {
    const wire = executionWire(execution);
    this.#native.checkBinding(this.owns(subject), wire);
    this.assertCurrent();
    this.#native.requireClaimed(wire);
  }

  takeMuxDispatch(subject: object | undefined, execution: ProviderLaunchExecution): void {
    this.assertCurrent();
    this.#native.takeMuxDispatch(this.owns(subject), executionWire(execution));
  }

  reserveDirectPty(subject: object | undefined, execution: DirectPtyExecution): NativeDirectPtyDispatch {
    this.assertCurrent();
    return this.#native.reserveDirectPty(this.owns(subject), execution);
  }

  consumeConsoleDirectPty(execution: DirectPtyExecution, dispatch: NativeDirectPtyDispatch): void {
    this.assertCurrent();
    this.#native.consumeConsoleDirectPty(execution, dispatch);
  }

  spawnDirectPty(execution: DirectPtyExecution, dispatch: NativeDirectPtyDispatch): import('./rust-front/direct-pty.js').NativeDirectPty {
    this.assertCurrent();
    return nativeOffice().officeSpawnDirectPty(execution, this.#native, dispatch);
  }

  bindHooks(authority: NativeHookAuthority, ticket: NativeHookDispatch) {
    if (!ticket.bindPublication(this.#native))
      throw new Error('Original launch publication could not be bound to its hooks');
    return {
      begin: () => authority.begin(ticket, this.#native),
      settle: (success: boolean, current: boolean, pid?: number) =>
        authority.settle(ticket, success, current, this.#native, pid),
      reserveCompletion: (start: NativeWorkspaceStart) =>
        authority.reserveWorkspaceCompletion(start, ticket, this.#native),
      authorizeCompletion: (start: NativeWorkspaceStart, turn: NativeWorkspaceCompletionTurn) =>
        authority.authorizeWorkspaceCompletion(start, ticket, turn, this.#native),
      abortCompletion: (start: NativeWorkspaceStart) =>
        authority.abortWorkspaceCompletion(start, ticket, this.#native),
    };
  }

  get fenced(): boolean {
    return this.#native.fenced;
  }
  assertCurrent(): void {
    this.#native.checkOpen();
    this.#native.checkCurrent(operations.has(this) && this.#source.current());
  }
  /** Adapter return is not native/provider readiness and never clears its disk fence. */
  settle(returned: boolean): void {
    if (this.#native.claimed) {
      try {
        this.assertCurrent();
      } catch {
        returned = false;
      }
    }
    this.#native.settle(returned);
  }

  owns(subject: object | undefined): boolean {
    return operations.has(this) && this.#source.subject === subject;
  }
  private acknowledged(subject: object, stage: ProviderWriterCheck): boolean {
    return (
      this.owns(subject) &&
      !!this.#row &&
      verifyProviderLaunchAcknowledgement(this.#acknowledgement, this, subject, this.#row, stage)
    );
  }
  /** Original writer fact only; expired execution authority is intentionally irrelevant. */
  acknowledgedNeverClaimed(subject: object): boolean {
    return this.acknowledged(subject, 'retained') && this.#native.acknowledgedUnused;
  }
  /** Denial join only: equality does not attest socket/process identity or grant execution. */
  matchesRetainedNativeEndpoint(subject: object, configuredSocket: string | undefined): boolean {
    return (
      this.owns(subject) &&
      !!this.#acknowledgement &&
      !!this.#row &&
      typeof configuredSocket === 'string' &&
      this.#native.matchesRetainedSocket(configuredSocket)
    );
  }
  retainedDenial(subject: object): ProviderLaunchIntent {
    if (!this.owns(subject) || !this.#row || !this.#acknowledgement)
      throw new Error('Original acknowledged launch denial is unavailable');
    return this.#row;
  }
  consumeUnusedRetirement(subject: object): void {
    this.#native.retireUnused(this.acknowledged(subject, 'retained'));
  }
  /** Invalidates only this original launch after the actual writer acknowledges
   * its exact retirement. No new launch/readiness authority is returned. */
  consumeStoppedRetirement(
    subject: import('./session.js').Session,
    attempt: import('./employee-recovery-attempt.js').EmployeeRecoveryAttempt
  ): void {
    this.#native.retireStopped(this.owns(subject) && subject.stoppedEmployeeRetirementKnown(attempt));
  }
  retiredStoppedFor(subject: object): boolean {
    return this.owns(subject) && this.#native.retiredStopped;
  }
  snapshot(): import('./types.js').SessionState {
    this.assertCurrent();
    return this.#source.snapshot();
  }
  /** Only a known-returned local continuation may begin a later explicit local operation. */
  permitsNextLocal(subject: object): boolean {
    return this.owns(subject) && this.#native.permitsNextLocal;
  }
}

/** Used only by the canonical StateStore, with the actual Session object. */
export function stageProviderLaunch(
  source: ProviderLaunchSource,
  write: (operation: ProviderLaunchPublication, row: ProviderLaunchIntent) => Promise<unknown>
): ProviderLaunchPublication {
  return new ProviderLaunchPublication(MINT, source, write);
}

/** Retains the original row objects for the console's live Session identity checks. */
export class ProviderLaunchHistory {
  readonly #native = new (nativeOffice().OfficeProviderLaunchHistory)();
  readonly #projections = new Map<string, ProviderLaunchIntent>();

  get observed(): boolean {
    return this.#native.observed;
  }

  hold(): void {
    this.#native.hold();
  }

  get(id: string): ProviderLaunchIntent | undefined {
    if (!this.#native.contains(id)) return;
    const row = this.#projections.get(id);
    if (!row) throw new Error('Native provider launch intent has no console projection');
    return row;
  }

  set(id: string, row: ProviderLaunchIntent): void {
    this.#native.setRow(id, JSON.stringify(row));
    this.#projections.set(id, row);
  }

  remove(id: string): void {
    this.#native.removeRow(id);
    this.#projections.delete(id);
  }

  observeSaved(history: string | undefined, backup: boolean): void {
    for (const { id, wire } of this.#native.observeSaved(history, backup)) {
      this.#projections.set(id, Object.freeze(JSON.parse(wire) as ProviderLaunchIntent));
    }
  }

  assembleMainState(sessions: NativeSavedSessions, usage: NativeUsageHistory, layouts: NativeTabLayouts): string {
    return sessions.snapshot(this.#native, usage, layouts);
  }
}
