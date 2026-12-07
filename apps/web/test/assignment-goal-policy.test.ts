/**
 * The pure rules of the assignment goal and the rules reminder: the goal line, the indicator Claude Code shows, which goal
 * is the office's, and the reminder line. Frames: test/fixtures/claude-model-frames.ts (IDLE carries the indicator as a
 * live pane showed it, `◎ /goal active (3h)`); the other indicator states are built from Claude Code's documentation.
 */
import { describe, expect, it } from 'vitest';
import {
  GOAL_RESUME_BACKOFF_MS,
  GOAL_RESUME_FORGET_MS,
  GOAL_RESUME_LINE,
  GOAL_STALL_BACKGROUND_MS,
  GOAL_STALL_MS,
  GOAL_STOP_CLAUSE,
  GOAL_TEXT_MAX,
  assignmentGoalText,
  goalResumeDueAt,
  openAssignments,
  planAssignmentGoal,
  readGoalIndicator,
  readGoalLostToSignIn,
  rulesReminderLine,
  rulesRoom,
  type AssignmentGoalRecord,
  type GoalPlanInput,
} from '../src/assignment-goal-policy.js';
import {
  GOAL_LOST_ROWS,
  GOAL_LOST_TO_SIGN_IN,
  HOUR,
  NO_GOAL,
  interrupted,
  issue,
  room,
  withGoal,
} from './fixtures/assignment-goal-fixtures.js';
import { IDLE, NOW, WORKING, frame } from './fixtures/claude-model-frames.js';

describe('the goal line', () => {
  it('names every open item the employee owns: in progress first, then by due time, then oldest first', () => {
    const open = openAssignments(
      [
        issue('i-old', { createdAt: NOW - 30 * HOUR }),
        issue('i-new', { createdAt: NOW - HOUR }),
        issue('i-due', { end: NOW + 5 * HOUR }),
        issue('i-doing', { status: 'doing' }),
        issue('i-done', { status: 'done' }),
        issue('i-wontdo', { status: 'wontdo', reason: 'no' }),
        issue('i-blocked', { status: 'blocked', reason: 'waits' }),
        issue('i-other', { owner: 'burt' }),
        issue('i-triage', { status: 'triage', owner: undefined }),
      ],
      'ada'
    );
    expect(open.map((i) => i.id)).toEqual(['i-doing', 'i-due', 'i-old', 'i-new']);
    const goal = assignmentGoalText(open)!;
    expect(goal.items).toEqual(['i-doing', 'i-due', 'i-old', 'i-new']);
    expect(goal.text).toBe(
      'Each of your open Reverie Board assignments is finished and moved to done (reverie board issue move <id> done): ' +
        'i-doing "Task i-doing" (doing); i-due "Task i-due"; i-old "Task i-old"; i-new "Task i-new".' +
        GOAL_STOP_CLAUSE
    );
  });

  it('is one bounded line: titles shortened, quotes, line breaks and secrets taken out, the rest counted', () => {
    const many = Array.from({ length: 30 }, (_, n) =>
      issue(`i-${String(n).padStart(2, '0')}`, {
        title: `Fix "the" thing\nnumber ${n} token=abc123secret ${'x'.repeat(90)}`,
        createdAt: NOW - (30 - n) * HOUR,
      })
    );
    const goal = assignmentGoalText(many)!;
    expect(goal.text.length).toBeLessThanOrEqual(GOAL_TEXT_MAX);
    expect(goal.text).not.toMatch(/[\n\r]/);
    expect(goal.text).not.toContain('abc123secret');
    expect(goal.text).not.toContain('"the"');
    expect(goal.total).toBe(30);
    expect(goal.items.length).toBeLessThan(30);
    expect(goal.text.endsWith(GOAL_STOP_CLAUSE)).toBe(true);
    expect(goal.text.slice(0, -GOAL_STOP_CLAUSE.length)).toMatch(
      new RegExp(`; and ${30 - goal.items.length} more \\(reverie board show --mine\\)\\.$`)
    );
  });

  it('always ends with the way to stop when blocked, even when one title alone is too long', () => {
    const goal = assignmentGoalText([issue('i-long', { title: 'y '.repeat(400) })])!;
    expect(goal.text.length).toBeLessThanOrEqual(GOAL_TEXT_MAX);
    expect(goal.text.endsWith(GOAL_STOP_CLAUSE)).toBe(true);
    expect(GOAL_STOP_CLAUSE).toContain('blocked');
    expect(GOAL_STOP_CLAUSE).toContain('needs the owner');
  });

  it('is nothing when nothing is open', () => {
    expect(assignmentGoalText(openAssignments([issue('i-1', { status: 'done' })], 'ada'))).toBeNull();
  });
});

describe('the goal indicator', () => {
  it('reads the indicator a live pane showed, and how old its goal can be at most', () => {
    expect(readGoalIndicator(IDLE)).toEqual({ state: 'set', maxAgeMs: 4 * HOUR });
    expect(readGoalIndicator(withGoal('1d'))).toEqual({ state: 'set', maxAgeMs: 2 * 24 * HOUR });
    expect(readGoalIndicator(withGoal('12s'))).toEqual({ state: 'set', maxAgeMs: 13_000 });
  });

  it('reads no goal on a pane without one, and nothing from an unreadable pane', () => {
    expect(readGoalIndicator(NO_GOAL)).toEqual({ state: 'none' });
    expect(readGoalIndicator(WORKING)).toEqual({ state: 'none' });
    expect(readGoalIndicator(null)).toBeNull();
  });

  it('does not take the words in the transcript for the indicator', () => {
    expect(readGoalIndicator(frame(['● I will run /goal active later.']))).toEqual({ state: 'none' });
  });
});

describe('a goal the provider dropped at a refused sign-in', () => {
  it('is read from the pane of 2026-12-05, which shows no goal', () => {
    expect(readGoalIndicator(GOAL_LOST_TO_SIGN_IN)).toEqual({ state: 'none' });
    expect(readGoalLostToSignIn(GOAL_LOST_TO_SIGN_IN)).toBe(true);
  });

  it('is read wherever the pane wrapped the line', () => {
    const narrow = [
      '● Goal cleared after an unrecoverable',
      '  error (authentication',
      '  failed): "Each of your open". Run /goal again to continue.',
    ];
    expect(readGoalLostToSignIn(frame(narrow))).toBe(true);
  });

  it('is over once a goal was set after it, and is not any other way a goal went', () => {
    const again = [...GOAL_LOST_ROWS, '  ⎿  Goal set: Each of your open Reverie Board assignments is finished'];
    expect(readGoalLostToSignIn(frame(again))).toBe(false);
    expect(readGoalLostToSignIn(NO_GOAL)).toBe(false);
    expect(readGoalLostToSignIn(frame(['● Goal cleared after an unrecoverable error (rate limited): "Each".']))).toBe(
      false
    );
    expect(readGoalLostToSignIn(null)).toBe(false);
  });
});

describe('which step the goal takes', () => {
  const goal = assignmentGoalText([issue('i-1', { status: 'doing' })])!;
  const other = assignmentGoalText([issue('i-1', { status: 'doing' }), issue('i-2')])!;
  const record = (
    state: AssignmentGoalRecord['state'],
    text = goal.text,
    at = NOW - 3 * HOUR
  ): AssignmentGoalRecord => ({
    text,
    items: ['i-1'],
    state,
    at,
  });
  const plan = (input: Partial<GoalPlanInput>) =>
    planAssignmentGoal({
      desired: goal,
      record: undefined,
      indicator: { state: 'none' },
      now: NOW,
      newConversationAt: 0,
      ...input,
    });
  const shown = (hours: number) => ({ state: 'set' as const, maxAgeMs: (hours + 1) * HOUR });

  it('sets the goal when none is set', () => {
    expect(plan({})).toEqual({ kind: 'set', goal, replaces: false });
  });

  it('never touches a goal it did not set, and gives up its own once someone else set one', () => {
    expect(plan({ indicator: shown(1) })).toMatchObject({ kind: 'leave' });
    expect(plan({ indicator: shown(1), desired: null })).toMatchObject({ kind: 'leave' });
    // Its own goal was typed three hours ago; the one on screen is under an hour old.
    expect(plan({ record: record('set'), indicator: shown(0), desired: other })).toMatchObject({
      kind: 'leave',
      record: { state: 'superseded' },
    });
    expect(plan({ record: record('superseded'), indicator: shown(3) })).toMatchObject({ kind: 'leave' });
  });

  it('takes over once the goal set by hand is gone', () => {
    expect(plan({ record: record('superseded') })).toEqual({ kind: 'set', goal, replaces: false });
  });

  it('replaces its own goal only when the line changed, and clears it when nothing is open', () => {
    expect(plan({ record: record('set'), indicator: shown(3) })).toMatchObject({ kind: 'none' });
    expect(plan({ record: record('set'), indicator: shown(3), desired: other })).toEqual({
      kind: 'set',
      goal: other,
      replaces: true,
      shown: { text: goal.text, items: ['i-1'], at: NOW - 3 * HOUR },
    });
    expect(plan({ record: record('set'), indicator: shown(3), desired: null })).toEqual({ kind: 'clear' });
    expect(plan({ record: record('typed'), indicator: shown(3) })).toMatchObject({
      kind: 'none',
      record: { state: 'set' },
    });
  });

  it('does not type the same goal again after it ended by itself, unless a new conversation removed it', () => {
    expect(plan({ record: record('set') })).toMatchObject({ kind: 'none', record: { state: 'ended' } });
    expect(plan({ record: record('ended') })).toMatchObject({ kind: 'none' });
    expect(plan({ record: record('ended'), desired: other })).toEqual({ kind: 'set', goal: other, replaces: false });
    expect(plan({ record: record('ended'), newConversationAt: NOW - HOUR })).toEqual({
      kind: 'set',
      goal,
      replaces: false,
    });
    expect(plan({ record: record('cleared') })).toEqual({ kind: 'set', goal, replaces: false });
  });

  it('gives the same goal again when the provider dropped it at a refused sign-in: it was never pursued', () => {
    const again = { kind: 'set', goal, replaces: false, again: 'sign-in' };
    expect(plan({ record: record('set'), lostToSignIn: true })).toEqual(again);
    expect(plan({ record: record('ended'), lostToSignIn: true })).toEqual(again);
    // New assignments are a new goal, set as any other.
    expect(plan({ record: record('ended'), desired: other, lostToSignIn: true })).toEqual({
      kind: 'set',
      goal: other,
      replaces: false,
    });
    expect(plan({ record: record('ended'), desired: null, lostToSignIn: true })).toMatchObject({ kind: 'none' });
  });

  it('keeps its earlier goal until a replacement it typed shows on screen', () => {
    const earlier = { text: goal.text, items: ['i-1'], at: NOW - 3 * HOUR };
    const replacement: AssignmentGoalRecord = {
      text: other.text,
      items: ['i-1', 'i-2'],
      state: 'typed',
      at: NOW - 60_000,
      previous: earlier,
    };
    // Three hours old: still the earlier goal. The replacement is typed again, never recorded as set.
    expect(plan({ record: replacement, indicator: shown(3), desired: other })).toEqual({
      kind: 'set',
      goal: other,
      replaces: true,
      shown: earlier,
    });
    // The open items went back to what the earlier goal names: it is current again.
    expect(plan({ record: replacement, indicator: shown(3), desired: goal })).toEqual({
      kind: 'none',
      why: 'the earlier goal is still on screen and current again',
      record: { text: goal.text, items: ['i-1'], state: 'set', at: earlier.at },
    });
    // Under a minute old: the replacement showed.
    expect(plan({ record: replacement, indicator: { state: 'set', maxAgeMs: 60_000 }, desired: other })).toEqual({
      kind: 'none',
      why: 'the goal is current',
      record: { text: other.text, items: ['i-1', 'i-2'], state: 'set', at: replacement.at },
    });
    // A replacement of a replacement still names what is on screen.
    const newest = assignmentGoalText([issue('i-1', { status: 'doing' }), issue('i-3')])!;
    expect(plan({ record: replacement, indicator: shown(3), desired: newest })).toMatchObject({ shown: earlier });
    expect(plan({ record: record('set'), indicator: shown(3), desired: other })).toMatchObject({
      shown: { text: goal.text, items: ['i-1'], at: NOW - 3 * HOUR },
    });
  });

  it('knows an ended goal by its items and their statuses, never by its words', () => {
    // A record from before the stop clause was added: the same item, other words.
    const old = { ...record('ended'), text: goal.text.slice(0, -GOAL_STOP_CLAUSE.length) };
    expect(plan({ record: old })).toMatchObject({ kind: 'none' });
    // A title edit changes the words, not the assignments.
    const keyed = { ...record('ended', 'other words'), key: goal.key };
    expect(plan({ record: keyed })).toMatchObject({ kind: 'none' });
    // A status change is a new assignment.
    const todo = assignmentGoalText([issue('i-1')])!;
    expect(plan({ record: keyed, desired: todo })).toEqual({ kind: 'set', goal: todo, replaces: false });
  });

  it('lets go of a typed goal it never saw once nothing is open', () => {
    expect(plan({ record: record('typed'), desired: null })).toMatchObject({
      kind: 'none',
      record: { state: 'ended' },
    });
  });
});

describe('a goal loop that stopped', () => {
  const MINUTE = 60_000;
  const idle = { idleSince: NOW, background: false };

  it('still shows its goal on a pane left at an interrupted tool call', () => {
    expect(readGoalIndicator(interrupted('3h'))).toEqual({ state: 'set', maxAgeMs: 4 * HOUR });
  });

  it('is due a resume line after ten minutes idle, and two and a half hours beside work left running', () => {
    expect(goalResumeDueAt({ ...idle, now: NOW })).toBe(NOW + GOAL_STALL_MS);
    expect(goalResumeDueAt({ ...idle, background: true, now: NOW })).toBe(NOW + GOAL_STALL_BACKGROUND_MS);
    expect([GOAL_STALL_MS, GOAL_STALL_BACKGROUND_MS]).toEqual([10 * MINUTE, 150 * MINUTE]);
    // Without a time since when the pane is idle, nothing is due.
    expect(goalResumeDueAt({ ...idle, idleSince: 0, now: NOW })).toBeUndefined();
  });

  it('waits longer after each line, up to six hours, and counts from none after twelve hours without one', () => {
    const after = (count: number, ago: number) =>
      goalResumeDueAt({ idleSince: NOW - ago, background: false, now: NOW, resumed: { count, lastAt: NOW - ago } });
    expect(GOAL_RESUME_BACKOFF_MS).toEqual([30 * MINUTE, HOUR, 2 * HOUR, 6 * HOUR]);
    expect([1, 2, 3, 4, 9].map((count) => after(count, MINUTE)! - (NOW - MINUTE))).toEqual([
      30 * MINUTE,
      HOUR,
      2 * HOUR,
      6 * HOUR,
      6 * HOUR,
    ]);
    // A loop that ran for hours after the last line and stopped again is resumed as soon as it has stalled.
    expect(
      goalResumeDueAt({ idleSince: NOW, background: false, now: NOW, resumed: { count: 2, lastAt: NOW - 3 * HOUR } })
    ).toBe(NOW + GOAL_STALL_MS);
    expect(after(4, GOAL_RESUME_FORGET_MS)).toBe(NOW - GOAL_RESUME_FORGET_MS + GOAL_STALL_MS);
  });

  it('is resumed with one line that names the Board and the office room and sets no goal', () => {
    expect(GOAL_RESUME_LINE).toBe(
      'Reverie: your goal is still set and you have open Board assignments (reverie board show --mine), but no turn ' +
        'is running. Carry on with them. If you are blocked, or an item needs the owner, say so in the office room ' +
        '(reverie agent chat say --room reverie).'
    );
    expect(GOAL_RESUME_LINE).not.toMatch(/[\r\n]|^\//);
  });
});

describe('the rules reminder', () => {
  it('finds the live rules room of the owner by name, only when it has something in it', () => {
    expect(rulesRoom([room({ name: 'Rules' })], undefined)?.id).toBe('room-rules');
    expect(rulesRoom([room({ archivedAt: NOW })], undefined)).toBeUndefined();
    expect(rulesRoom([room({ owner: 'someone-else' })], undefined)).toBeUndefined();
    expect(rulesRoom([room({ name: 'general' })], undefined)).toBeUndefined();
    expect(rulesRoom([room({ messages: [] })], undefined)).toBeUndefined();
    const system = room().messages[0];
    expect(
      rulesRoom([room({ messages: [{ ...system, from: { kind: 'system', name: 'Office' } }] })], undefined)
    ).toBeUndefined();
    expect(
      rulesRoom([room({ messages: [{ ...system, deleted: { at: NOW, by: 'user' } }] })], undefined)
    ).toBeUndefined();
  });

  it('names the agents’ own read command, with a limit only when the room holds more than it reads by default', () => {
    expect(rulesReminderLine('compaction', room())).toBe(
      'Reverie: your context was compacted. Reread the rules channel first with reverie agent chat read --room rules, then carry on.'
    );
    const many = room({ messages: Array.from({ length: 45 }, (_, n) => ({ ...room().messages[0], id: `m${n}` })) });
    expect(rulesReminderLine('new-conversation', many)).toBe(
      'Reverie: you are starting from a new context. Reread the rules channel first with reverie agent chat read --room rules --limit 45, then carry on.'
    );
  });
});
