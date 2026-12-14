import type { ChatRoom } from './chatroom-store.js';
import { observeRooms } from './owner-auth/relations.js';
import { nativeOffice } from './owner-auth/native-module.js';

/** The existing active owner-made membership relation, never an employee title. */
export function isBoardCoordinator(rooms: readonly ChatRoom[], sessionId: string): boolean {
  return nativeOffice().officeBoardCoordinator(sessionId, observeRooms(rooms, sessionId));
}

/** Owner-selected Board grants. Absence retains the existing owner-made membership policy. */
export interface BoardPermissionFlags {
  editBoardIssues?: boolean;
  manageBoard?: boolean;
  manageDecisions?: boolean;
}

export interface EffectiveBoardPermissions {
  editBoardIssues: boolean;
  manageBoard: boolean;
  manageDecisions: boolean;
}

export function effectiveBoardPermissions(
  employee: { permissions?: BoardPermissionFlags } | undefined,
  ownerMadeCoordinator: boolean
): EffectiveBoardPermissions {
  const flags = employee?.permissions;
  return nativeOffice().officeBoardPermissions(employee && {
    editBoardIssues: flags?.editBoardIssues ?? undefined,
    manageBoard: flags?.manageBoard ?? undefined,
    manageDecisions: flags?.manageDecisions ?? undefined,
  }, ownerMadeCoordinator);
}
