import type { Session } from '../session.js';
import type { viewerHealth } from '../worker-provider-health.js';

/** Stripped from public requests and only set by the paired front on session reads. */
export const PAIRED_SESSION_READ = 'x-reverie-session-read';

export type SessionReadObservation = ReturnType<Session['lightReadSnapshot']> & {
  providerHealth?: object;
  viewerHealth: ReturnType<typeof viewerHealth>;
  retired?: true;
};

export interface PairedSessionReads {
  one(session: Session): SessionReadObservation;
}
