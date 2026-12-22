/**
 * The publication of a fake terminal owner: the Rust publication coordinator in this process, writing
 * `mux-sessions.json` through the native module. The console's own store until the Rust owner took the file; tests
 * that lose a write's receipt on purpose still use it, since the owner behind a front cannot be made to.
 */
import { dirname, resolve } from 'node:path';
import type { MuxSession } from '../../src/mux-interface.js';
import { nativeOffice, type MainStateProblem, type NativeMuxPublication, type NativeMuxTransition } from '../../src/owner-auth/native-module.js';
import {
  MuxMetadataPublicationDeferredError,
  MuxMetadataPublicationUnconfirmedError,
  MuxMetadataReconciliationRefusedError,
  type MuxMetadataIncidentSelector,
  type MuxMetadataPublicationStatus,
  type MuxMetadataReconciliation,
  type MuxPublication,
} from '../../src/rust-front/mux-publication.js';

type Listener = (status: MuxMetadataPublicationStatus) => void | Promise<void>;
type Write = NonNullable<ReturnType<NativeMuxPublication['nextWrite']>>;
type RepairAdmission =
  | { kind: 'reserved'; ticket: string }
  | { kind: 'replayed'; receipt: MuxMetadataReconciliation }
  | { kind: 'changed' | 'busy' };

function snapshot(rows: readonly MuxSession[]): string {
  return JSON.stringify(rows, null, 2);
}

function isAdmitted(check: () => boolean): boolean {
  try {
    return check() === true;
  } catch {
    return false;
  }
}

function lostPublication(code: string): MainStateProblem {
  return { code, uncertain: true, cleanup: [] };
}

export class MuxSessionMetadataStore implements MuxPublication {
  readonly #root: string;
  readonly #writer: NativeMuxPublication;
  readonly #listeners = new Set<Listener>();
  #running?: Promise<void>;
  #completion?: Promise<void | MuxMetadataReconciliation>;

  constructor(filePath: string) {
    this.#root = resolve(dirname(filePath));
    this.#writer = new (nativeOffice().OfficeMuxPublication)(filePath);
  }

  resourceId(): string {
    return this.#writer.resourceId;
  }

  getStatus(): MuxMetadataPublicationStatus {
    return Object.freeze(JSON.parse(this.#writer.status()));
  }

  onStatus(listener: Listener): () => void {
    this.#listeners.add(listener);
    return () => { this.#listeners.delete(listener); };
  }

  request(rows: readonly MuxSession[]): void {
    let json: string | undefined;
    try {
      json = snapshot(rows);
    } catch {
      // Rust records the failed observation and fences any active repair.
    }
    this.#dispatch(this.#writer.request(json));
    this.#start();
  }

  async flush(): Promise<void> {
    try {
      await this.#completion;
    } catch (cause) {
      if (!this.#writer.failure()) throw cause;
    }
    const status = this.getStatus();
    const failure = this.#writer.failure();
    if (status.kind === 'unconfirmed') throw new MuxMetadataPublicationUnconfirmedError(failure);
    if (status.kind === 'retrying') throw new MuxMetadataPublicationDeferredError(failure);
  }

  async reconcile(
    selector: MuxMetadataIncidentSelector,
    read: () => readonly MuxSession[],
    admitted: () => boolean
  ): Promise<MuxMetadataReconciliation> {
    const admission: RepairAdmission = JSON.parse(this.#writer.beginRepair(
      selector.writerId, selector.expectedIncidentId, isAdmitted(admitted)
    ));
    if (admission.kind === 'replayed') return Object.freeze(admission.receipt);
    if (admission.kind !== 'reserved') throw new MuxMetadataReconciliationRefusedError(admission.kind);
    const operation = this.#repairOnce(admission.ticket, read, admitted);
    this.#completion = operation;
    return operation;
  }

  async #repairOnce(
    ticket: string,
    read: () => readonly MuxSession[],
    admitted: () => boolean
  ): Promise<MuxMetadataReconciliation> {
    let refused = false;
    let confirmed = false;
    let problem: MainStateProblem | undefined;
    const current = () => {
      const allowed = isAdmitted(admitted);
      try {
        const fresh = allowed && this.#writer.repairCurrent(ticket, snapshot(read()), allowed);
        refused ||= !fresh;
        return fresh;
      } catch {
        return false;
      }
    };
    try {
      // A reserved repair joins the already-issued write before observing rows.
      await this.#running;
      if (this.#writer.captureRepair(ticket, isAdmitted(admitted))) {
        const json = snapshot(read());
        if (this.#writer.prepareRepair(ticket, json, isAdmitted(admitted))) {
          problem = await this.#publish(json, current);
          confirmed = !problem && current();
        }
      }
    } catch {
      problem = lostPublication('MUX_METADATA_REPAIR_OBSERVATION');
    }
    const result = this.#writer.settleRepair(ticket, confirmed, refused, problem);
    if (result.problem) {
      diagnostic('MUX_METADATA_RECONCILIATION_UNCONFIRMED');
      throw new MuxMetadataPublicationUnconfirmedError(result.problem);
    }
    if (!result.receipt) throw new MuxMetadataReconciliationRefusedError('changed');
    const receipt: MuxMetadataReconciliation = Object.freeze(JSON.parse(result.receipt));
    this.#notify(receipt);
    return receipt;
  }

  #start(): void {
    if (this.#running) return;
    const write = this.#writer.nextWrite();
    if (!write) return;
    const operation = Promise.resolve().then(() => this.#drain(write));
    this.#running = operation;
    this.#completion = operation;
    const release = () => {
      if (this.#running === operation) this.#running = undefined;
      this.#start();
    };
    void operation.then(release, release);
  }

  async #drain(first: Write): Promise<void> {
    for (let write: Write | null | undefined = first; write; write = this.#writer.nextWrite()) {
      this.#dispatch(this.#writer.settle(write.ticket, await this.#publish(write.json)));
    }
  }

  async #publish(json: string, current?: () => boolean): Promise<MainStateProblem | undefined> {
    try {
      return await nativeOffice().officePublishMuxMetadata(this.#root, json, current) ?? undefined;
    } catch {
      return lostPublication('MUX_METADATA_NATIVE_RESULT_LOST');
    }
  }

  #dispatch(transition: NativeMuxTransition): void {
    if (transition.retry) {
      const { ticket, delayMs } = transition.retry;
      setTimeout(() => {
        if (this.#writer.wake(ticket)) this.#start();
      }, delayMs).unref?.();
    }
    if (transition.diagnostic) diagnostic(transition.diagnostic);
    if (transition.notice) this.#notify(Object.freeze(JSON.parse(transition.notice)));
  }

  #notify(status: MuxMetadataPublicationStatus): void {
    const failed = () => diagnostic('Mux metadata publication observer failed');
    for (const listener of [...this.#listeners]) {
      try {
        void Promise.resolve(listener(status)).catch(failed);
      } catch {
        failed();
      }
    }
  }
}

function diagnostic(message: string): void {
  try {
    console.error(`[TmuxManager] ${message}`);
  } catch {
    /* An observer or logger failure cannot acknowledge a write. */
  }
}
