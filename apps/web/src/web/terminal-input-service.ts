/** Shared process-local HTTP/WS input admission. Durable effect reconciliation remains separate. */
import { randomUUID } from 'node:crypto';
import type { Session } from '../session.js';
import type { SessionWriteOptions } from '../types.js';
import {
  inputAdmissionSubject,
  TerminalInputReceipts,
  TerminalInputUnconfirmedError, TerminalPaneRefusedError,
} from '../terminal-input-outcome.js';
import { SseEvent } from './sse-events.js';
import { isPlainPromptInput } from './route-helpers.js';
import { nativeOffice } from '../owner-auth/native-module.js';
import type { RawInputOutcome } from '../rust-front/terminal-attachments.js';

export interface TerminalInputIntent {
  input: string;
  /** Trusted route's derived raw form, e.g. the existing agent shell-key guard. */
  rawInput?: string;
  clientId?: string;
  seq?: number;
  useMux?: boolean;
  ifIdle?: boolean;
  agentInput?: boolean;
}
interface InputReportPort {
  sessions: ReadonlyMap<string, Session>;
  persistSessionStateNow(session: Session): void;
  getSessionStateWithRespawn(session: Session): unknown;
  broadcast(event: string, data: unknown): void;
}
export type TerminalInputDisposition = 'confirmed' | 'refused' | 'held' | 'unconfirmed' | 'typed-unsent';
export interface TerminalInputOperation {
  readonly admitted: () => boolean;
  readonly useMux: boolean;
  readonly rawHasNativeOutcome: boolean;
  readonly held: boolean;
  readonly pending: boolean;
  readonly notIssued: boolean;
  readonly typedUnsent: boolean;
  dispatch(report: InputReportPort): TerminalInputDisposition | Promise<TerminalInputDisposition>;
  writeRaw(options?: SessionWriteOptions): boolean | Promise<boolean>;
  writeMux(options?: SessionWriteOptions): Promise<boolean>;
  refuse(): void;
  unconfirmed(
    cause: unknown,
    report: InputReportPort
  ): { error: TerminalInputUnconfirmedError; persistenceUnconfirmed: boolean };
}
export type TerminalInputAdmission =
  | { state: 'held' | 'capacity' | 'typed-unsent' | 'duplicate' | 'pending' }
  | { state: 'admitted'; operation: TerminalInputOperation };
/** Exact original intent encoding shared by dispatch and non-effecting receipt inspection. */
export function terminalInputFingerprint(intent: TerminalInputIntent): string {
  return nativeOffice().officeTerminalInputFingerprint(
    intent.input, intent.rawInput, intent.useMux, intent.ifIdle === true, intent.agentInput === true
  );
}
export type TerminalInputReceiptState = 'pending' | 'confirmed' | 'typed-unsent' | 'held' | 'unknown';

export class TerminalInputService {
  readonly #receipts: TerminalInputReceipts;
  constructor(receipts = new TerminalInputReceipts()) {
    this.#receipts = receipts;
  }
  /** Lookup only. Missing evidence never authorizes replay, including after a restart or eviction. */
  inspect(
    session: Session,
    tag: { clientId: string; seq: number; fingerprint: string },
    current: () => boolean
  ): TerminalInputReceiptState | Promise<TerminalInputReceiptState> {
    if (!current() || session.terminalInputHeld || session.providerInputHeld !== false) return 'held';
    const admission = session.captureInputAdmission(current);
    if (!admission()) return 'held';
    const state = this.#receipts.lookup(
      session.owner,
      session.id,
      JSON.stringify([tag.clientId, tag.seq]),
      inputAdmissionSubject(admission),
      tag.fingerprint
    );
    if (state !== undefined) return state === 'unconfirmed' ? 'held' : state;
    if (!session.rawInputHasNativeOutcome) return 'unknown';
    return session.attachedInputHeld(tag).then((held) => held || !admission() ? 'held' : 'unknown');
  }
  begin(
    session: Session,
    intent: TerminalInputIntent,
    current: () => boolean,
    capacityAvailable: () => boolean = () => true,
    subjectCurrent: () => boolean = current
  ): TerminalInputAdmission {
    const original = session.captureInputAdmission(current);
    const identity = session.captureInputAdmission(subjectCurrent);
    const subject = inputAdmissionSubject(original),
      owner = session.owner,
      sid = session.id;
    if (!current() || session.terminalInputHeld || session.providerInputHeld !== false) return { state: 'held' };
    const terminalScope = session.runtimeHealthScope === 'terminal';
    const { clientId, seq, input, useMux } = intent;
    const rawInput = intent.rawInput ?? input;
    const selectedMux = useMux ?? isPlainPromptInput(input);
    const tagged = typeof clientId === 'string' && typeof seq === 'number';
    const key = tagged ? JSON.stringify([clientId, seq]) : randomUUID();
    const fingerprint = terminalInputFingerprint(intent);
    const durableTag = tagged ? { clientId, seq, fingerprint } : undefined;
    const known = this.#receipts.replay(owner, sid, key, subject, fingerprint);
    if (known) return { state: known };
    if (tagged && session.inputSeqSpent(clientId!, seq!)) return { state: 'held' };
    if (!capacityAvailable()) return { state: 'capacity' };
    const receipt = this.#receipts.reserve(owner, sid, key, subject, fingerprint);
    if (!receipt) return { state: 'capacity' };

    let claimed = false,
      uncertainty: TerminalInputUnconfirmedError | undefined;
    const eligible = () => session.id === sid && original();
    const stable = () => session.id === sid && identity();
    const admitted = () => receipt.admitted() && stable();
    const claim = () => {
      if (!claimed && tagged) {
        // The private reservation was fresh before queuing. Another distinct tag
        // may advance the watermark; never regress it or spend queued tags early.
        session.shouldApplyInput(clientId!, seq!);
        claimed = true;
      }
    };
    const start = (viaMux: boolean) => eligible() && receipt.start(viaMux);
    const uncertain = (cause: unknown) => {
      if (!uncertainty) {
        receipt.unconfirmed();
        try {
          uncertainty = session.holdUnconfirmedInput(cause);
        } catch {
          // Session latches before notifying viewers; notification failure cannot
          // erase the physical outcome or authorize another dispatch.
          uncertainty =
            cause instanceof TerminalInputUnconfirmedError ? cause : new TerminalInputUnconfirmedError(cause);
        }
      }
      return uncertainty;
    };
    const settle = (viaMux: boolean, delivered: boolean, typedUnsent = false) => {
      const authorized = receipt.needsConfirmation(viaMux, delivered, typedUnsent) && stable();
      switch (receipt.settle(viaMux, delivered, typedUnsent, authorized)) {
        case 'confirmed': return true;
        case 'refused': return false;
        case 'unconfirmed': throw uncertainty!;
        case 'dispatch-changed': throw uncertain(new Error('Original input dispatch ownership changed'));
        case 'authority-changed': throw uncertain(new Error('Original input subject changed after dispatch'));
      }
    };
    // A definitive attachment refusal returned no effect. Close the original
    // reservation before HTTP can mistake it for an ambiguous viewer failure.
    const nativeRefusal = (viaMux: boolean): false => {
      settle(viaMux, false);
      operation.refuse();
      return false;
    };
    const settleNativeHold = (viaMux: boolean): false => {
      receipt.attachmentHeld(viaMux, stable());
      return false;
    };
    const writeMux = async (options: SessionWriteOptions = {}) => {
      // Reserve this path before opening the ticket. Spend the sequence only
      // after the front accepts and the original subject is still current.
      if (!start(true)) return false;
      const native = session.rawInputHasNativeOutcome
        ? await session.beginPairedMuxInput(input, durableTag).catch(() => 'held' as const)
        : undefined;
      if (native === 'held') return settleNativeHold(true);
      if (native === 'refused' || (native && !eligible())) {
        if (native !== 'refused' && await native.finish('refused').catch(() => 'unconfirmed') !== 'refused')
          return settleNativeHold(true);
        return nativeRefusal(true);
      }
      claim();
      const authorized = {
        ...options,
        admitted: () => admitted() && (!options.admitted || options.admitted()),
      };
      if (native) {
        const { outcome, paneRefused } = await session.writeViaMuxWithReceipt(input, authorized, native, stable);
        // Native recovery owns this hold, including when the reply is lost.
        if (outcome === 'unconfirmed' || (!stable() && outcome !== 'refused')) {
          return settleNativeHold(true);
        }
        if (outcome === 'refused' && (terminalScope || paneRefused)) return nativeRefusal(true);
        const delivered = settle(true, outcome === 'written', outcome === 'typedUnsent');
        if (outcome === 'typedUnsent') {
          try { options.onTypedUnsent?.(); } catch { /* the original effect is already settled */ }
        }
        return delivered;
      }
      let typedUnsent = false;
      try {
        const delivered = await session.writeViaMux(input, {
          ...authorized,
          onTypedUnsent: () => {
            typedUnsent = true;
            options.onTypedUnsent?.();
          },
        });
        return settle(true, delivered, typedUnsent);
      } catch (cause) {
        if (!(cause instanceof TerminalPaneRefusedError)) throw uncertain(cause);
        return nativeRefusal(true);
      }
    };
    const operation: TerminalInputOperation = {
      admitted,
      useMux: selectedMux,
      get rawHasNativeOutcome() {
        return session.rawInputHasNativeOutcome;
      },
      get held() {
        return receipt.deliveryState() === 'held';
      },
      get pending() {
        return receipt.pending();
      },
      get typedUnsent() {
        return receipt.deliveryState() === 'typed-unsent';
      },
      get notIssued() {
        return receipt.deliveryState() === 'released';
      },
      writeRaw: (options = {}) => {
        if (!start(false)) return false;
        try {
          claim();
          const guarded = {
            ...options,
            admitted: () => admitted() && (!options.admitted || options.admitted()),
          };
          const attached = session.rawInputHasNativeOutcome;
          const written = attached
            ? session.writeWithOutcome(rawInput, guarded, durableTag)
            : session.write(rawInput, guarded);
          const complete = (accepted: RawInputOutcome) => {
            // The front owns the pending ledger and the fence for the tag.
            // A second session-wide hold here would outlive native recovery.
            if (accepted === 'held' || accepted === 'unconfirmed') return settleNativeHold(false);
            if (attached && accepted === false) return nativeRefusal(false);
            return settle(false, accepted === true);
          };
          return typeof written === 'boolean' ? complete(written) : written.then(complete).catch((cause) => {
            throw uncertain(cause);
          });
        } catch (cause) {
          throw uncertain(cause);
        }
      },
      writeMux,
      dispatch: (report) => {
        const state = receipt.deliveryState();
        if (state === 'confirmed' && stable()) return 'confirmed';
        if (state !== 'reserved') return 'held';
        const complete = (delivered: boolean): TerminalInputDisposition => {
          if (delivered) return 'confirmed';
          if (operation.typedUnsent) return 'typed-unsent';
          operation.refuse();
          return operation.held ? 'held' : 'refused';
        };
        const failed = (cause: unknown): TerminalInputDisposition => {
          operation.unconfirmed(cause, report);
          return 'unconfirmed';
        };
        try {
          if (selectedMux) return operation.writeMux({ fromUser: true }).then(complete).catch(failed);
          const written = operation.writeRaw({ fromUser: true });
          return typeof written === 'boolean' ? complete(written) : written.then(complete).catch(failed);
        } catch (cause) {
          return failed(cause);
        }
      },
      refuse: () => {
        if (!receipt.canRefuse()) return;
        if (receipt.refuse(session.id === sid && identity()) && claimed && tagged) session.forgetInputSeq(clientId!, seq!);
      },
      unconfirmed: (cause, report) => {
        const error = uncertain(cause);
        let persistenceUnconfirmed = false;
        if (report.sessions.get(sid) === session && session.id === sid && session.owner === owner) {
          try {
            report.persistSessionStateNow(session);
          } catch {
            persistenceUnconfirmed = true;
          }
          try {
            report.broadcast(SseEvent.SessionUpdated, { session: report.getSessionStateWithRespawn(session) });
          } catch {
            /* response still reports unknown */
          }
          try {
            report.broadcast(SseEvent.SessionError, { id: sid, error: error.message });
          } catch {
            /* response still reports unknown */
          }
        }
        return { error, persistenceUnconfirmed };
      },
    };
    return { state: 'admitted', operation: Object.freeze(operation) };
  }
}
