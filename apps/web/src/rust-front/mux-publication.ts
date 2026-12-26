/**
 * The publication of `mux-sessions.json` as the Rust terminal owner runs it
 * (`reverie_application::office_terminals::metadata`).
 *
 * The owner is the file's only writer. It writes after every registry change it accepts, tries a failed write again
 * and opens an incident for a write of unknown outcome. This module is the console's handle on that publication:
 * its status, a wait for it to settle, and the request to repair an incident.
 */
import type { MuxSession } from '../mux-interface.js';
import type { LaneRegistry } from './mux-registry.js';
import type { TerminalLane } from './terminals.js';

export type MuxMetadataReconciliation = Readonly<{
  version: 1;
  writerId: string;
  kind: 'reconciled';
  repairedIncidentId: string;
  repairedThrough: string;
}>;

export type MuxMetadataIncidentSelector = Readonly<{ writerId: string; expectedIncidentId: string }>;
export type MuxMetadataPublicationStatus = Readonly<
  | { version: 1; writerId: string; kind: 'no-hold-observed' }
  | { version: 1; writerId: string; kind: 'retrying'; retryInMs: number }
  | { version: 1; writerId: string; kind: 'unconfirmed'; incidentId: string; incidentOrdinal: string }
  | MuxMetadataReconciliation
>;

export class MuxMetadataPublicationUnconfirmedError extends Error {
  constructor(cause: unknown) {
    super('Mux metadata publication is unconfirmed; explicit reconciliation is required.', { cause });
    this.name = 'MuxMetadataPublicationUnconfirmedError';
  }
}

export class MuxMetadataPublicationDeferredError extends Error {
  constructor(cause: unknown) {
    super('Mux metadata publication failed before it replaced the saved file; it is tried again automatically.', { cause });
    this.name = 'MuxMetadataPublicationDeferredError';
  }
}

export class MuxMetadataReconciliationRefusedError extends Error {
  constructor(readonly reason: 'changed' | 'busy') {
    super(
      reason === 'busy'
        ? 'Another metadata reconciliation is still pending.'
        : 'The original metadata incident or its authorization changed. Refresh status before retrying.'
    );
    this.name = 'MuxMetadataReconciliationRefusedError';
  }
}

type Listener = (status: MuxMetadataPublicationStatus) => void | Promise<void>;

/** The publication of `mux-sessions.json` as the mux manager reaches it. */
export interface MuxPublication {
  /** The grant selector of the saved file. */
  resourceId(): string;
  getStatus(): MuxMetadataPublicationStatus;
  onStatus(listener: Listener): () => void;
  /** Hand the rows that changed in place to the writer. Never waits for the file. */
  request(rows: readonly MuxSession[]): void;
  /** Wait until no write is in flight, and fail when the file may not hold the registry. */
  flush(): Promise<void>;
  /** Repair the incident `selector` names, while `admitted` holds. */
  reconcile(
    selector: MuxMetadataIncidentSelector,
    read: () => readonly MuxSession[],
    admitted: () => boolean
  ): Promise<MuxMetadataReconciliation>;
}

function isAdmitted(check: () => boolean): boolean {
  try {
    return check() === true;
  } catch {
    return false;
  }
}

export class LanePublication implements MuxPublication {
  constructor(
    private readonly registry: LaneRegistry,
    private readonly lane: TerminalLane
  ) {}

  resourceId(): string {
    return this.registry.metadata().resourceId;
  }

  getStatus(): MuxMetadataPublicationStatus {
    return Object.freeze(structuredClone(this.registry.metadata().status)) as MuxMetadataPublicationStatus;
  }

  /** Each status notice. One the console had no room for is not repeated: `getStatus()` is always current. */
  onStatus(listener: Listener): () => void {
    return this.lane.onMuxMetadata((status) => {
      void Promise.resolve()
        .then(() => listener(Object.freeze(status) as MuxMetadataPublicationStatus))
        .catch(() => undefined);
    });
  }

  /** Hand the rows that changed in place to the owner, which queues the write. Never waits for the file. */
  request(_rows: readonly MuxSession[]): void {
    this.registry.save();
  }

  /** Wait until no write is in flight, and fail when the file may not hold the registry. */
  async flush(): Promise<void> {
    const outcome = await this.lane.muxFlush();
    if (outcome === 'unconfirmed') throw new MuxMetadataPublicationUnconfirmedError(undefined);
    if (outcome === 'deferred') throw new MuxMetadataPublicationDeferredError(undefined);
  }

  /**
   * Repair the incident `selector` names. The owner writes its registry and closes the incident only if the registry
   * did not change during the write. `admitted` is the caller's own authority, which the owner cannot ask: it is
   * checked before the request is sent and again before the receipt is handed out.
   */
  async reconcile(
    selector: MuxMetadataIncidentSelector,
    _read: () => readonly MuxSession[],
    admitted: () => boolean
  ): Promise<MuxMetadataReconciliation> {
    if (!isAdmitted(admitted)) throw new MuxMetadataReconciliationRefusedError('changed');
    const repaired = await this.lane.muxRepair(selector.writerId, selector.expectedIncidentId);
    if (repaired.kind === 'unconfirmed') throw new MuxMetadataPublicationUnconfirmedError(undefined);
    if (repaired.kind !== 'reconciled') throw new MuxMetadataReconciliationRefusedError(repaired.kind);
    if (!isAdmitted(admitted)) throw new MuxMetadataReconciliationRefusedError('changed');
    return Object.freeze(repaired.receipt) as MuxMetadataReconciliation;
  }
}
