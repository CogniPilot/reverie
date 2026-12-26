import { isMultiUserMode } from './config/multiuser.js';
import { nativeOffice } from './owner-auth/native-module.js';
import type { Session } from './session.js';

export type SessionCapacityScope = 'owner' | 'global';

export interface OwnerCapacityObservation {
  count: number;
  configuredLimit: number;
}

export interface SessionCapacityState {
  atGlobalCap: boolean;
  atUserCap: boolean;
  globalLimit: number;
  userLimit?: number;
}

export function observeOwnerCapacity(
  sessions: ReadonlyMap<string, Session>, owner?: string
): OwnerCapacityObservation | undefined {
  if (!owner || !isMultiUserMode()) return;
  let count = 0;
  for (const session of sessions.values()) if (session.owner === owner) count++;
  return { count, configuredLimit: Number(process.env.REVERIE_MAX_SESSIONS_PER_USER) };
}

export function sessionCapacityState(sessions: ReadonlyMap<string, Session>, owner?: string): SessionCapacityState {
  return nativeOffice().officeSessionCapacity(sessions.size, observeOwnerCapacity(sessions, owner));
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
