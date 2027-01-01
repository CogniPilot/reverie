import type { NativePaneActivity, NativeSessionTerminal } from '../../src/owner-auth/native-module.js';
import type { Session } from '../../src/session.js';

/** Finish PTY and mux callbacks before removing the fixture home or closing the test worker. */
export async function stopTestSessions(sessions: Pick<Session, 'stop'>[]): Promise<void> {
  const failures: unknown[] = [];
  for (const session of sessions.splice(0)) {
    try {
      await session.stop();
    } catch (error) {
      failures.push(error);
    }
  }
  if (failures.length) throw new AggregateError(failures, 'Failed to stop test sessions');
}

/** Drive native lifecycle transitions while the fixture controls physical I/O. */
export function sessionTerminal(session: Session): NativeSessionTerminal {
  return (session as unknown as { terminalState: NativeSessionTerminal }).terminalState;
}

/** Report a synthetic client exit for a fixture with a registered pane. */
export function exitInteractiveClient(session: Session, exitCode: number, monotonic: number): void {
  const terminal = sessionTerminal(session);
  const claim = terminal.bindClient('interactive', terminal.stageClient());
  if (!terminal.beginClientExit(claim) ||
      !terminal.finishClientExit(claim, !!session.docker?.continuation, true, exitCode, monotonic)) {
    throw new Error('Fixture failed to settle its interactive exit');
  }
}

/** Set the turn state for a fixture that drives the terminal and observes input admission. */
export function setPaneWorking(session: Session, working: boolean, status?: 'busy' | 'idle'): void {
  const fixture = session as unknown as { _paneActivity: NativePaneActivity; _status: 'busy' | 'idle' };
  if (working) fixture._paneActivity.noteWorking();
  else fixture._paneActivity.noteIdle();
  if (status) fixture._status = status;
}
