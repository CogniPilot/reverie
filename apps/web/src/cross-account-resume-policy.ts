/**
 * @fileoverview The owner's standing answer to Claude's question about a conversation that was started under
 * another account (`session-first-run-screens.ts`, `CROSS_ACCOUNT_SCREEN_IDS`), found for one session.
 *
 * `copy` is the default: the owner chose to move the employee to that account, which is his consent to continue
 * the conversation there, and the office never waits for him at a terminal screen (SPEC_0012). `ask` is an
 * explicit opt-in, office-wide (`crossAccountResume`) or for one employee (`crossAccountResumeByEmployee`, which
 * wins). The server binds how a session is matched to its employee; until it does, and whenever the lookup fails,
 * the answer is the default.
 */
import type { CrossAccountResumePolicy } from './session-first-run-screens.js';

export interface CrossAccountResumeSettings {
  readonly crossAccountResume?: CrossAccountResumePolicy;
  readonly crossAccountResumeByEmployee?: Readonly<Record<string, CrossAccountResumePolicy>>;
}

/** The answer the settings give one employee, or the office's when the employee is not known. */
export function crossAccountResumeOf(
  settings: CrossAccountResumeSettings | undefined,
  employeeId: string | undefined
): CrossAccountResumePolicy {
  const own = employeeId === undefined ? undefined : settings?.crossAccountResumeByEmployee?.[employeeId];
  return (own ?? settings?.crossAccountResume) === 'ask' ? 'ask' : 'copy';
}

type Resolver = (sessionId: string, owner: string | undefined) => CrossAccountResumePolicy;
let resolver: Resolver | undefined;

/** Bound once by the server's composition. */
export function setCrossAccountResumeResolver(next: Resolver | undefined): void {
  resolver = next;
}

/** The answer for one session. Anything but a definite `ask` is `copy`. */
export function crossAccountResumeFor(sessionId: string, owner: string | undefined): CrossAccountResumePolicy {
  try {
    return resolver?.(sessionId, owner) === 'ask' ? 'ask' : 'copy';
  } catch {
    return 'copy';
  }
}
