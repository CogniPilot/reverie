import type { BoardState } from './board-types.js';
import type { ChatRoom } from './chatroom-store.js';
import { nativeOffice } from './owner-auth/native-module.js';

export interface WaitingItem {
  kind: 'decision' | 'poll';
  /** `d-…` for a decision, `<roomId>:<messageId>` for a poll. */
  key: string;
  text: string;
  at: number;
  roomId?: string;
  messageId?: string;
}

export interface Waiting {
  count: number;
  decisions: number;
  polls: number;
  items: WaitingItem[];
}

function roomMetadata(rooms: readonly ChatRoom[]) {
  return rooms.map(({ id, name, archivedAt, members }) => ({
    id, name, archivedAt, members: members?.map(({ sessionId, role, addedBy }) => ({ sessionId, role, addedBy })),
  }));
}

// Rust requests messages only after checking the indexed room's current membership.
function messageObservations({ id, messages }: ChatRoom, notes?: BoardState['pollNotes']): string {
  return JSON.stringify(messages.flatMap(({ id: messageId, at, text, deleted, poll, pinned }) => {
    if (!poll && !(notes && (pinned || Object.hasOwn(notes, `${id}:${messageId}`)))) return [];
    return [{ id: messageId, at, deleted: Boolean(deleted), poll, pinned, text: notes && pinned ? text : undefined }];
  }));
}

export function waitingForOwner(
  state: Pick<BoardState, 'decisions'>,
  rooms: readonly ChatRoom[],
  now: number,
  session?: string,
): Waiting {
  const { decisions } = state;
  return JSON.parse(nativeOffice().officeBoardWaiting(
    JSON.stringify(roomMetadata(rooms)), JSON.stringify(decisions), session, now,
    (index) => messageObservations(rooms[index]!),
  )) as Waiting;
}

export function boardRoomObservation(
  rooms: readonly ChatRoom[],
  notes: BoardState['pollNotes'],
) {
  return {
    wire: JSON.stringify({ rooms: roomMetadata(rooms), notes }),
    messages: (index: number) => messageObservations(rooms[index]!, notes),
  };
}
