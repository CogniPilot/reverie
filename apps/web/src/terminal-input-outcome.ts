import {
  nativeOffice,
  type NativeInputAttemptFault,
  type NativeInputObject,
  type NativeInputReceipts,
  type NativeInputReceiptState,
  type NativeInputReservation,
  type NativeInputSubject,
} from './owner-auth/native-module.js';

/** A failed terminal RPC can follow an issued key. No caller may replay it as a refusal. */
export class TerminalInputUnconfirmedError extends Error {
  constructor(cause?: unknown) {
    super('Terminal input outcome is unconfirmed. Do not replay this input. Further input is held until the original effect is reconciled.', {cause});
    this.name = 'TerminalInputUnconfirmedError';
  }
}

/** Native input found the original pane had changed before any key was issued. */
export class TerminalPaneRefusedError extends Error {
  constructor() {
    super('The registered terminal pane changed before input. Nothing was typed.');
    this.name = 'TerminalPaneRefusedError';
  }
}
/** One original sendInput owner, shared across its text/paste/Escape/Enter RPCs. */
export class TerminalInputAttempt {
  readonly #attempt = new (nativeOffice().OfficeInputAttempt)();
  #error?: TerminalInputUnconfirmedError;
  continuing(): boolean {return this.#attempt.continuing();}
  beforeEffect(): void {
    this.check(this.#attempt.beforeEffect());
  }
  fail(cause: unknown): TerminalInputUnconfirmedError | undefined {
    if (!this.#attempt.fail()) return undefined;
    return this.#error ??= cause instanceof TerminalInputUnconfirmedError ? cause : new TerminalInputUnconfirmedError(cause);
  }
  finish(accepted: boolean, admitted: boolean): boolean {
    this.check(this.#attempt.finish(accepted, admitted), 'Original terminal input authority or dispatch outcome changed');
    return accepted;
  }
  /** A successful original text RPC whose private composer gate withheld Enter. */
  finishTypedUnsent(admitted: boolean): false {
    this.check(this.#attempt.finishTypedUnsent(admitted), 'Original terminal input authority changed');
    return false;
  }

  private check(fault: NativeInputAttemptFault | null, cause?: string): void {
    switch (fault) {
      case 'unconfirmed': throw this.#error ??= new TerminalInputUnconfirmedError();
      case 'authority-changed': throw this.#error ??= new TerminalInputUnconfirmedError(new Error(cause));
      case 'repeated': throw new Error('Terminal input attempt was already settled');
      case 'unissued': throw new Error('No original issued text to leave unsent');
    }
  }
}

// Process-local capabilities: no SID, DTO, timestamp or restored JSON can mint a subject.
const inputObjects = new WeakMap<object, NativeInputObject>();
export function inputObjectIdentity(object: object): NativeInputObject {
  let identity = inputObjects.get(object);
  if (!identity) {
    identity = new (nativeOffice().OfficeInputObject)();
    inputObjects.set(object, identity);
  }
  return identity;
}

const inputSubjects = new WeakMap<() => boolean, NativeInputSubject>();
export function issueInputAdmission(subject: NativeInputSubject, current: () => boolean): () => boolean {
  inputSubjects.set(current, subject);
  return current;
}
export function inputAdmissionSubject(admission: () => boolean): NativeInputSubject {
  const subject = inputSubjects.get(admission);
  if (!subject) throw new Error('Missing original input subject');
  return subject;
}
export class TerminalInputReceipts {
  readonly #receipts: NativeInputReceipts;
  constructor(perOwner = 256, total = 4096) {
    this.#receipts = new (nativeOffice().OfficeInputReceipts)(perOwner, total);
  }
  lookup(owner: string | undefined, session: string, key: string, subject: NativeInputSubject, fingerprint: string):
    NativeInputReceiptState | 'held' | undefined {
    return this.#receipts.lookup({owner, session, key, fingerprint}, subject) ?? undefined;
  }
  replay(owner: string | undefined, session: string, key: string, subject: NativeInputSubject, fingerprint: string) {
    return this.#receipts.replay({owner, session, key, fingerprint}, subject) ?? undefined;
  }
  reserve(owner: string | undefined, session: string, key: string, subject: NativeInputSubject, fingerprint: string):
    NativeInputReservation | undefined {
    return this.#receipts.reserve({owner, session, key, fingerprint}, subject) ?? undefined;
  }
}
