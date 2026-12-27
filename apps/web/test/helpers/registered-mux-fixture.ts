import { captureMuxStopIdentity, type MuxSession, type TerminalMultiplexer } from '../../src/mux-interface.js';

/** Give test transports the same record-bound handoff as the Office mux. */
export function registeredMuxAccess(sessions: Map<string, MuxSession>): Pick<TerminalMultiplexer, 'getSession' | 'captureSessionEnd'> {
  const getSession = (id: string) => sessions.get(id);
  return {
    getSession,
    captureSessionEnd(id, original) {
      const same = captureMuxStopIdentity({ getSession }, id, original);
      return {
        current: () => !getSession(id) || same(),
        end: async admitted => admitted() && same() && sessions.delete(id),
      };
    },
  };
}

/** A fixture registry owns actual objects; replacing a row never updates its predecessor. */
export function registeredMuxFixture(
  options: Pick<MuxSession, 'sessionId' | 'muxName' | 'pid' | 'mode'> & Partial<MuxSession>,
) {
  const subject: MuxSession = {
    createdAt: 0,
    workingDir: '/owned/fixture',
    attached: true,
    ...options,
  };
  const sessions = new Map<string, MuxSession>([[subject.sessionId, subject]]);
  return { subject, sessions, ...registeredMuxAccess(sessions) };
}
