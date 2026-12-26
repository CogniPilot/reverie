import { isMultiUserMode } from './config/multiuser.js';
import { nativeOffice, type NativeSessionSource } from './owner-auth/native-module.js';
import type { Session } from './session.js';

export type SessionCapacityScope = 'owner' | 'global';

export interface SessionCapacityState {
  atGlobalCap: boolean;
  atUserCap: boolean;
  globalLimit: number;
  userLimit?: number;
}

export function sessionOwnerLimit(): number | undefined {
  return isMultiUserMode() ? Number(process.env.REVERIE_MAX_SESSIONS_PER_USER) : undefined;
}

/** Lightweight adapters can supply plain session records. Real sessions always
 * share their live native identity with the registry. */
export function registrationSource(id: string, session: Session): NativeSessionSource {
  return session.registrationSource ?? new (nativeOffice().OfficeSessionIdentity)({
    id,
    workingDir: session.workingDir,
    remote: !!session.remote,
    owner: session.owner,
    parentSessionId: session.parentSessionId,
    createdAt: session.createdAt ?? 0,
    workerAttachOnly: false,
    historyLimit: 0,
  }).source();
}

export function sessionCapacityState(
  sessions: ReadonlyMap<string, Session> & { capacity?(owner?: string): SessionCapacityState }, owner?: string,
): SessionCapacityState {
  if (sessions.capacity) return sessions.capacity(owner);
  // Plain maps have no native registry. Use the same admission policy for them.
  const records = new (nativeOffice().OfficeLiveSessions)();
  for (const [id, session] of sessions) records.register(id, false, registrationSource(id, session));
  return records.capacity(owner, sessionOwnerLimit());
}

export function capacityMessage(capacity: SessionCapacityState): string | null {
  if (capacity.atGlobalCap) {
    return `Maximum concurrent sessions (${capacity.globalLimit}) reached. Delete some sessions first.`;
  }
  if (capacity.atUserCap) {
    return `Your session limit (${capacity.userLimit}) reached. Delete some of your sessions first.`;
  }
  return null;
}

export class SessionCapacityError extends Error {
  constructor(capacity: SessionCapacityState) {
    super(capacityMessage(capacity) ?? 'Session capacity reached');
  }
}
