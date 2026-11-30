/**
 * Board items, a rules room and Claude Code panes for the assignment goal tests.
 *
 * The goal indicator is drawn as the one live capture in this repository shows it (claude-model-frames.ts IDLE,
 * `◎ /goal active (3h)` right-aligned on the row above the composer). Other ages, and the `Goal cleared:` reply, are
 * built from Claude Code's documentation (code.claude.com/docs/en/goal); no pane showing them was captured.
 */
import type { Issue } from '../../src/board-types.js';
import type { ChatRoom } from '../../src/chatroom-store.js';
import { NOW, frame } from './claude-model-frames.js';

export const HOUR = 3_600_000;

export function issue(id: string, fields: Partial<Issue> = {}): Issue {
  return {
    id,
    title: `Task ${id}`,
    status: 'todo',
    owner: 'ada',
    tags: [],
    links: [],
    scale: 'day',
    createdAt: NOW - 10 * HOUR,
    updatedAt: NOW - 10 * HOUR,
    ...fields,
  };
}

export function room(fields: Partial<ChatRoom> = {}): ChatRoom {
  return {
    id: 'room-rules',
    name: 'rules',
    createdAt: NOW - 100 * HOUR,
    members: [],
    messages: [
      {
        id: 'm1',
        roomId: 'room-rules',
        at: NOW - 50 * HOUR,
        from: { kind: 'user', name: 'Owner' },
        to: 'all',
        text: 'Be kind.',
      },
    ],
    ...fields,
  };
}

/** A pane with a goal indicator of this age. */
export const withGoal = (age: string) => frame(['● Done.', ' '.repeat(99) + `◎ /goal active (${age})`]);
/** A pane with no goal set. */
export const NO_GOAL = frame(['● Done.', '✻ Brewed for 6s · done 12:00 AM']);
/** What `/goal clear` leaves: Claude's confirmation and no indicator. */
export const goalCleared = (text: string) => frame(['● Done.', `  ⎿  Goal cleared: ${text.slice(0, 60)}`]);
