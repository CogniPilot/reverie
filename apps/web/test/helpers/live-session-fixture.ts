import { LiveSessionMap, type LiveSessionVacancy } from '../../src/rust-front/live-session-map.js';
import type { Session } from '../../src/session.js';

export function liveSessionFixture(...initial: Session[]) {
  const sessions = new LiveSessionMap();
  for (const session of initial) sessions.set(session.id, session);
  return {
    sessions,
    sessionReads: { access: sessions.captureRead.bind(sessions) },
    captureSessionRegistration: (session: Session) => sessions.captureRegistration(session),
    claimSessionVacancy: (id: string) => sessions.claimVacancy(id),
    addSession: async (session: Session, _placement?: unknown, admitted?: () => boolean, vacancy?: LiveSessionVacancy) => {
      if ((admitted && !admitted()) || (vacancy && !vacancy.publish(session))) throw new Error('Session registration changed');
      if (!vacancy) sessions.set(session.id, session);
      return {
        layout: { version: 0, groups: [], ungrouped: [], updatedAt: '' },
        current: sessions.captureRegistration(session),
      };
    },
  };
}
