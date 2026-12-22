import type { NativeSessionTerminal } from '../../src/owner-auth/native-module.js';
import type { Session } from '../../src/session.js';

/** Drive native lifecycle transitions while the fixture controls physical I/O. */
export function sessionTerminal(session: Session): NativeSessionTerminal {
  return (session as unknown as { terminalState: NativeSessionTerminal }).terminalState;
}
