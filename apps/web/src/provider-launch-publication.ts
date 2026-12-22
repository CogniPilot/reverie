/** Private continuation of one actual Session's acknowledged launch intent.
 * The persisted row is a denial after restart, never an execution permit.
 */
import { verifyProviderLaunchAcknowledgement } from './state-store.js';
import { nativeOffice, type ProviderWriterCheck } from './owner-auth/native-module.js';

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
  | { kind: 'launch'; next: ProviderLaunchIntent; snapshot: import('./types.js').SessionState }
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

  async prepare(subject: object | undefined, execution: ProviderLaunchExecution): Promise<void> {
    const wire = JSON.stringify({ ...execution, environment: { ...execution.environment } });
    this.#native.checkPrepare(this.owns(subject), wire);
    this.assertCurrent();
    const row = Object.freeze(JSON.parse(this.#native.prepare(this.owns(subject), wire)) as ProviderLaunchIntent);
    this.#row = row;
    try {
      const acknowledgement = await this.#write(this, row);
      this.assertCurrent();
      this.#native.acknowledge(
        verifyProviderLaunchAcknowledgement(acknowledgement, this, this.#source.subject, row, 'prepare')
      );
      this.#acknowledgement = acknowledgement;
    } catch (cause) {
      this.#native.failPreparation();
      throw cause;
    }
  }

  /** Synchronous one-use claim immediately followed by the original physical effect. */
  claim(): void {
    this.#native.checkArmed();
    this.assertCurrent();
    this.#native.claim(this.acknowledged(this.#source.subject, 'claim'));
  }

  assertClaimed(subject: object | undefined, execution: ProviderLaunchExecution): void {
    const wire = JSON.stringify(execution);
    this.#native.checkBinding(this.owns(subject), wire);
    this.assertCurrent();
    this.#native.requireClaimed(wire);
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
    return this.acknowledged(subject, 'unused');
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
    this.#native.retireUnused(this.acknowledged(subject, 'retire-unused'));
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

/** Existing receipts retain their original field order and cannot mint a launch. */
export function decodeProviderLaunchHistory(value: unknown): {
  version: 1;
  kind: 'observed' | 'unconfirmed';
  rows: Record<string, ProviderLaunchIntent>;
} {
  const history = JSON.parse(nativeOffice().officeProviderLaunchHistory(JSON.stringify(value))) as ReturnType<typeof decodeProviderLaunchHistory>;
  const rows: Record<string, ProviderLaunchIntent> = Object.create(null) as Record<string, ProviderLaunchIntent>;
  for (const [id, row] of Object.entries(history.rows)) rows[id] = Object.freeze(row);
  return { ...history, rows };
}
