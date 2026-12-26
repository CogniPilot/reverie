/** Deny-only continuation of one request's actual launch/environment semantics. */
import { nativeOffice } from './owner-auth/native-module.js';
import type { Session } from './session.js';
import { observedLaunchProtocol } from './utils/resolved-stock-protocol.js';

export function captureLaunchProtocolAdmission(mode: string): () => boolean {
  const protocol = new (nativeOffice().OfficeLaunchProtocolAdmission)(observedLaunchProtocol(mode));
  return () => protocol.check(observedLaunchProtocol(mode));
}

/** Bind the validated launch observation to the actual constructed session before publication. */
export function bindInitialLaunchAdmission(subject: Session, admitted: () => boolean): void {
  subject.bindInitialLaunchAdmission(admitted);
}

export function initialLaunchAdmitted(subject: Session): boolean {
  return subject.initialLaunchAdmitted();
}
