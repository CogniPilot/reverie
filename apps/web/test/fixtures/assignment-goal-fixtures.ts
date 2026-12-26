/**
 * Board items, a rules room and Claude Code panes for the assignment goal tests.
 *
 * The goal indicator is drawn as the one live capture in this repository shows it (claude-model-frames.ts IDLE,
 * `◎ /goal active (3h)` right-aligned on the row above the composer). Other ages, and the `Goal cleared:` reply, are
 * built from Claude Code's documentation (code.claude.com/docs/en/goal); no pane showing them was captured.
 */
import type { AssignmentCard, Issue } from '../../src/board-types.js';
import { nativeOffice } from '../../src/owner-auth/native-module.js';

export function openAssignments(issues: readonly Issue[], employee: string): AssignmentCard[] {
  const snapshot = nativeOffice().OfficeBoardIssues.open(JSON.stringify({ rev: 0, issues }));
  return JSON.parse(snapshot.openAssignments(employee)) as AssignmentCard[];
}
import type { ChatRoom } from '../../src/chatroom-store.js';
import { NOW, RESEND_PLACEHOLDER_FAINT, frame } from './claude-model-frames.js';

export const HOUR = 3_600_000;
export const GOAL_STOP_CLAUSE =
  ' Follow coordinator order. Skip wait:* cards. If a card is blocked, needs the owner or awaits review, merge or capacity, leave it open and continue the next permitted independent task. Stop if none remains. Report the dependency once (reverie agent chat say --room reverie).';
export const GOAL_RESUME_LINE =
  'Reverie: your goal is still set. Check your Board (reverie board show --mine --status doing,todo).' + GOAL_STOP_CLAUSE;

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
/**
 * A goal loop that stopped: the rows of Vale's pane on 2026-12-07 (Claude Code 2.1.326). Its agent had ended in the
 * middle of a tool call; the rebuilt laptop continued the conversation, which showed that call as interrupted, brought
 * the goal back with its elapsed time started over, and started no turn. The pane stayed like this for four hours.
 */
export const interrupted = (age: string) =>
  frame(
    [
      '● Four stale servers from hours ago are mine. Killing them by PID and retrying.',
      '',
      '  No result recorded for 1 call',
      '  ⎿  $ kill 171039 188317 193032 254442; sleep 1; cat /sys/fs/cgroup/pids.current',
      '  ⎿  Interrupted · What should Claude do instead?',
      '',
      ' '.repeat(99) + `◎ /goal active (${age})`,
    ],
    { model: 'Opus 5.5', footer: '  ⏵⏵ bypass permissions on (shift+tab to cycle)' }
  );
/** What `/goal clear` leaves: Claude's confirmation and no indicator. */
export const goalCleared = (text: string) => frame(['● Done.', `  ⎿  Goal cleared: ${text.slice(0, 60)}`]);
