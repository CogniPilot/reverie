import { readFileSync, statSync } from 'node:fs';

import { z } from 'zod';
import { nativeOffice, type OfficeRoomObservation, type SessionObservation } from './native-module.js';

export interface RoomMember {
  sessionId: string;
  role?: string;
  /** The agent session that added this member; absent when the owner, the host or a service did. */
  addedBy?: string;
}

export interface RelationSources {
  /** The recorded parent of a live session or of a persisted (stopped) record. */
  recordedParent(id: string): string | undefined;
  /** A live session or a persisted record with this id exists. */
  known(id: string): boolean;
  rooms(): Iterable<{ members: RoomMember[]; archivedAt?: number }>;
  /** The session this one replaced, per the runtime watcher's record (used for `upward` only). */
  predecessor(id: string): string | undefined;
  /** The company employee bound to a session. */
  employeeOf(sessionId: string): string | undefined;
  /** Owner-set keeper entries: exact employee ids. */
  keepers(): readonly string[];
  /** Owner-set admin entries: exact employee ids. */
  admins(): readonly string[];
}

export interface Relations {
  known(id: string): boolean;
  /** Full control: itself or a recorded descendant. */
  related(caller: string, target: string): boolean;
  /** Input only: a member of a room the caller coordinates, both seats made by the owner. */
  coordinated(caller: string, target: string): boolean;
  /** Input only: an ancestor (watcher lineage included) or the coordinator of a room the caller is in. */
  upward(caller: string, target: string): boolean;
  /** Input only, any session: an owner-set keeper. */
  keeper(caller: string): boolean;
  /** Whether the owner granted the caller access to the native admin routes. */
  admin(caller: string): boolean;
}

/** Project the relevant seats without copying other room data into native code. */
export function observeRooms(
  rooms: Iterable<{ members: RoomMember[]; archivedAt?: number }>,
  caller: string,
  target?: string
): OfficeRoomObservation[] {
  const observations: OfficeRoomObservation[] = [];
  for (const room of rooms) {
    const members = room.members
      .filter(seat => seat.sessionId === caller || seat.sessionId === target)
      .map(seat => ({
        sessionId: seat.sessionId, role: typeof seat.role === 'string' ? seat.role : '', agentAdded: Boolean(seat.addedBy),
      }));
    if (members.length) observations.push({ members, archived: Boolean(room.archivedAt) });
  }
  return observations;
}

export function relations(src: RelationSources): Relations {
  const rooms = (caller: string, target: string) => observeRooms(src.rooms(), caller, target);
  const recorded = (id: string) => src.recordedParent(id);
  const predecessor = (id: string) => src.predecessor(id);
  const listed = (caller: string, eligible: readonly string[]) =>
    nativeOffice().officeEmployeeListed(src.employeeOf(caller), eligible);
  return {
    known: id => src.known(id),
    related: (caller, target) => nativeOffice().officeRelated(caller, target, recorded),
    coordinated: (caller, target) => nativeOffice().officeCoordinated(caller, target, rooms(caller, target)),
    upward: (caller, target) => nativeOffice().officeUpward(caller, target, recorded, predecessor, () => rooms(caller, target)),
    keeper: caller => listed(caller, src.keepers()),
    admin: caller => listed(caller, src.admins()),
  };
}

const access = z.enum(['unscoped', 'related', 'coordinated', 'keeper', 'upward', 'denied']);

export function sessionAccess(
  relations: Relations,
  caller: string,
  target: string | undefined,
  input: boolean
) {
  const observe = (fact: SessionObservation, id: string) => {
    switch (fact) {
      case 'known': return relations.known(id);
      case 'keeper': return relations.keeper(caller);
      case 'related':
      case 'coordinated':
      case 'upward': return relations[fact](caller, id);
    }
  };
  return access.parse(nativeOffice().officeSessionAccess(caller, target, input, observe));
}

/**
 * The runtime watcher's lineage: `restore_source.to` replaced `restore_source.from`. Read-only,
 * re-read when the file changes; a missing or unreadable file means no lineage.
 */
export function runtimeLineage(file: string): (id: string) => string | undefined {
  let cached: { mtimeMs: number; map: Map<string, string> } | undefined;
  const load = (): Map<string, string> => {
    let mtimeMs: number;
    try {
      mtimeMs = statSync(file).mtimeMs;
    } catch {
      cached = undefined;
      return new Map();
    }
    if (cached?.mtimeMs === mtimeMs) return cached.map;
    const map = new Map<string, string>();
    try {
      const state = JSON.parse(readFileSync(file, 'utf8')) as { restore_source?: { from?: unknown; to?: unknown } };
      const { from, to } = state.restore_source ?? {};
      if (typeof from === 'string' && typeof to === 'string' && from !== to) map.set(to, from);
    } catch {
      /* unreadable: no lineage */
    }
    cached = { mtimeMs, map };
    return map;
  };
  return (id) => load().get(id);
}
