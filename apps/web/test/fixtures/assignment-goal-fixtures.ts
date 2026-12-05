/**
 * Board items, a rules room and Claude Code panes for the assignment goal tests.
 *
 * The goal indicator is drawn as the one live capture in this repository shows it (claude-model-frames.ts IDLE,
 * `◎ /goal active (3h)` right-aligned on the row above the composer). Other ages, and the `Goal cleared:` reply, are
 * built from Claude Code's documentation (code.claude.com/docs/en/goal); no pane showing them was captured.
 */
import type { Issue } from '../../src/board-types.js';
import type { ChatRoom } from '../../src/chatroom-store.js';
import { NOW, RESEND_PLACEHOLDER_FAINT, frame } from './claude-model-frames.js';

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
/**
 * A goal the provider dropped because the sign-in was refused: the rows of Vale's pane on 2026-12-05, after a
 * rebuilt laptop started its agent with a copy of the plan sign-in from three days before (Claude Code 2.1.326).
 */
export const GOAL_LOST_ROWS = [
  '  ⎿  Goal set: Each of your open Reverie Board assignments is finished and moved to done (reverie board issue move <id>',
  '     done): i-1 "Task i-1" (doing). Or else you are blocked, or an item needs the owner, and you said so in the',
  '     office room (reverie agent chat say --room reverie).',
  '● Login expired · Please run /login',
  '● Goal cleared after an unrecoverable error (authentication failed): "Each of your open Reverie Board',
  '  assignments is finished and moved to done (reve…". Run /goal again to continue.',
  ' '.repeat(92) + 'Not logged in · Run /login',
];
export const GOAL_LOST_TO_SIGN_IN = frame(GOAL_LOST_ROWS, { composer: RESEND_PLACEHOLDER_FAINT });
/** What `/goal clear` leaves: Claude's confirmation and no indicator. */
export const goalCleared = (text: string) => frame(['● Done.', `  ⎿  Goal cleared: ${text.slice(0, 60)}`]);
