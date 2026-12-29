import type { Session } from '../session.js';
import type { viewerHealth } from '../worker-provider-health.js';
import type { AuthUser } from '../types/user.js';
import { isMultiUserMode } from '../config/multiuser.js';

/** Stripped from public requests and only set by the paired front on session reads. */
export const PAIRED_SESSION_READ = 'x-reverie-session-read';

export type SessionReadObservation = ReturnType<Session['lightReadSnapshot']> & {
  providerHealth?: object;
  viewerHealth: ReturnType<typeof viewerHealth>;
  retired?: true;
};

export interface SessionReads {
  list(user: AuthUser): string;
  detail(id: string, user: AuthUser, paired: boolean): SessionReadObservation | ReturnType<Session['toState']> | undefined;
  response(id: string, user: AuthUser): SessionResponseRead | undefined;
}

export interface CodexPane {
  workingDir: string;
  lastSubmitAt: number;
  resumeId?: string;
  siblingSubmits: number[];
}

export interface SessionResponseRead {
  readonly session: Session;
  current(): boolean;
  known(projects: string, submitted: number): string | null | undefined;
  remember(projects: string, submitted: number, conversation: string): boolean;
  codex(home: string, pane: CodexPane, full: boolean): Promise<string | null | undefined>;
}

export function sessionCaller(user: AuthUser) {
  return { username: user.username, admin: user.role === 'admin', multiUser: isMultiUserMode() };
}
