/**
 * The assignment goal service against a scripted Claude Code session: when it types `/goal`, when it waits, which goals
 * it leaves alone, and the rules-room reminder after a new context. Frames: test/fixtures/claude-model-frames.ts and
 * test/fixtures/assignment-goal-fixtures.ts.
 */
import { describe, expect, it } from 'vitest';
import { mkdtemp, readFile, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import {
  AssignmentGoalService,
  GOAL_MIN_INTERVAL_MS,
  GOAL_OFFICE_SPACING_MS,
  GOAL_RETRY_BACKOFF_MS,
  GOAL_SIGN_IN_RESETS,
  type AssignmentGoalAuditEntry,
  type AssignmentGoalDeps,
  type GoalSession,
} from '../src/assignment-goal-service.js';
import { AssignmentGoalStore } from '../src/assignment-goal-store.js';
import type { GoalBilling } from '../src/assignment-goal-policy.js';
import type { Issue } from '../src/board-types.js';
import type { ChatRoom } from '../src/chatroom-store.js';
import type { ModelEmployee } from '../src/employee-model-service.js';
import type { SessionContextReset } from '../src/session.js';
import {
  GOAL_LOST_TO_SIGN_IN,
  GOAL_RESUME_LINE,
  GOAL_STOP_CLAUSE,
  HOUR,
  NO_GOAL,
  goalCleared,
  interrupted,
  issue,
  openAssignments,
  room,
  withGoal,
} from './fixtures/assignment-goal-fixtures.js';
import { DRAFT, IDLE, MENU, NOW, WORKING, frame } from './fixtures/claude-model-frames.js';

const RULES_REMINDER_MIN_INTERVAL_MS = 30 * 60_000;

it('reopens installed goal ownership after a restart without changing the format', async () => {
  const root = await mkdtemp(join(tmpdir(), 'reverie-goals-'));
  try {
    const file = join(root, 'assignment-goals.json');
    const saved = { text: 'Set before restart \uD83D', items: ['i-before'], at: NOW, state: 'set' };
    await writeFile(file, JSON.stringify({ version: 1, purpose: 'assignment-goals-v1', employees: { ada: saved } }));
    const store = new AssignmentGoalStore(root);
    expect(store.get('ada')).toEqual(saved);
    await store.set('rex', { text: 'New goal', items: ['i-next'], at: NOW, state: 'typed' });
    const restarted = new AssignmentGoalStore(root);
    await restarted.delete('rex');
    expect(restarted.get('ada')).toEqual(saved);
    expect(JSON.parse(await readFile(file, 'utf8'))).toEqual({
      version: 1,
      purpose: 'assignment-goals-v1',
      employees: { ada: saved },
    });
  } finally {
    await rm(root, { recursive: true, force: true });
  }
});

class FakeSession implements GoalSession {
  constructor(readonly id = 'session-1') {}
  mode = 'claude';
  pid: number | null = 42;
  isWorking = false;
  providerInputHeld = false;
  terminalInputHeld = false;
  contextReset: SessionContextReset = { count: 0, at: 0, cause: 'none', conversationAt: 0 };
  /** When the pane was last found idle; 0 while the office has not seen it end a turn or start. */
  lastPromptTime = 0;
  watching: string | null = null;
  screen: string = NO_GOAL;
  writes: Array<{ data: string; options?: { requireIdle?: boolean; requireEmptyComposer?: boolean } }> = [];
  /** Does this CLI know `/goal`? An older one shows nothing for it. */
  knowsGoal = true;
  readScreen() {
    return this.screen;
  }
  async readScreenAsync() {
    return this.screen;
  }
  startupScreen() {
    return null;
  }
  async writeViaMux(data: string, options?: { requireIdle?: boolean; requireEmptyComposer?: boolean }) {
    this.writes.push({ data, ...(options ? { options } : {}) });
    const goal = /^\/goal (.+)\r$/.exec(data)?.[1];
    if (goal === 'clear') this.screen = goalCleared('Each of your open');
    else if (goal && this.knowsGoal) this.screen = withGoal('0s');
    return true;
  }
  prompts: Array<(prompt: string) => void> = [];
  on(_event: 'promptSubmitted', listener: (prompt: string) => void) {
    this.prompts.push(listener);
  }
  submit(prompt: string) {
    for (const listener of this.prompts) listener(prompt);
  }
  reset(cause: SessionContextReset['cause'], at: number) {
    const conversationAt = cause === 'compaction' ? this.contextReset.conversationAt : at;
    this.contextReset = { count: this.contextReset.count + 1, at, cause, conversationAt };
  }
}

function harness(
  options: {
    settings?: { assignmentGoals?: boolean; rulesReminder?: boolean; assignmentGoalsOnExtraUsage?: boolean };
    rooms?: ChatRoom[];
    // More employees beside Ada, each with a session of their own and one open item.
    team?: readonly string[];
    deps?: Partial<AssignmentGoalDeps>;
  } = {}
) {
  let now = NOW;
  const session = new FakeSession();
  const store = new AssignmentGoalStore(undefined);
  const audits: AssignmentGoalAuditEntry[] = [];
  const issues: Issue[] = [issue('i-1', { status: 'doing' })];
  const employee: ModelEmployee = {
    id: 'ada',
    name: 'Ada',
    sessionId: session.id,
    onVacation: false,
    desiredRunning: true,
  };
  const rooms = options.rooms ?? [room()];
  const sessions = new Map([[session.id, session]]);
  const team: ModelEmployee[] = [employee];
  for (const id of options.team ?? []) {
    const own = new FakeSession(`session-${id}`);
    sessions.set(own.id, own);
    team.push({ id, name: id, sessionId: own.id, onVacation: false, desiredRunning: true });
    issues.push(issue(`i-${id}`, { owner: id }));
  }
  const service = new AssignmentGoalService({
    store,
    employees: () => team,
    session: (id) => sessions.get(id),
    assignments: employeeId => openAssignments(issues, employeeId),
    rooms: () => rooms,
    settings: () => options.settings ?? {},
    takesGoal: (mode) => mode === 'claude',
    takesTypedLine: () => true,
    glyph: () => '❯',
    billing: () => ({ subscription: true, payPerUse: false, extraUsageAt: undefined, readable: true }),
    audit: (entry) => {
      audits.push(entry);
    },
    now: () => now,
    sleep: async (ms) => {
      now += ms;
    },
    log: () => undefined,
    ...options.deps,
  });
  return { service, session, sessions, store, audits, issues, employee, advance: (ms: number) => (now += ms) };
}

const typed = (session: FakeSession) => session.writes.map((write) => write.data);
const GOAL_1 =
  '/goal Continue your Board work. Close only verified completions (reverie board issue move <id> done). ' +
  'i-1 "Task i-1" (doing).' +
  GOAL_STOP_CLAUSE +
  '\r';

describe('setting the goal of an employee with open assignments', () => {
  it('leaves the composer for the active move handoff and resumes its assignment afterwards', async () => {
    let held = true;
    const h = harness({ deps: { handoffPending: async () => held } });
    await h.service.tick();
    expect(h.session.writes).toEqual([]);
    expect(h.audits).toEqual([]);
    held = false;
    await h.service.tick();
    expect(typed(h.session)).toContain(GOAL_1);
  });

  it('skips explicit waits, keeps the order of independent work and reconsiders a released card', async () => {
    const h = harness();
    h.issues[0].tags = ['wait:review'];
    for (const why of ['merge', 'ci', 'capacity', 'owner', 'queue'])
      h.issues.push(issue('i-' + why, { tags: ['wait:' + why] }));
    await h.service.tick();
    expect(typed(h.session)).toEqual([]);
    h.issues.push(issue('i-next', { tags: ['review'] }));
    await h.service.tick();
    expect(h.service.status('ada').items).toEqual(['i-next']);
    expect(typed(h.session)[0]).toContain('Follow coordinator order');
    await h.service.tick();
    h.issues[0].tags = [];
    h.advance(HOUR);
    h.session.screen = withGoal('1h');
    await h.service.tick();
    expect(h.service.status('ada').items).toEqual(['i-1', 'i-next']);
    expect(typed(h.session)).toHaveLength(2);
  });

  it('types /goal into an idle empty composer through the gated write, records it and audits it', async () => {
    const h = harness();
    await h.service.tick();
    expect(h.session.writes).toEqual([
      { data: GOAL_1, options: expect.objectContaining({ requireIdle: true, requireEmptyComposer: true }) },
    ]);
    expect(h.service.status('ada')).toMatchObject({ state: 'set', items: ['i-1'], text: GOAL_1.slice(6, -1) });
    expect(h.audits).toEqual([
      expect.objectContaining({ admin: 'office assignment goals', action: 'assignment_goal_set', target: 'ada' }),
    ]);
    await h.service.tick();
    expect(typed(h.session)).toEqual([GOAL_1]);
  });

  for (const [name, setup, reason] of [
    ['mid-turn', (s: FakeSession) => ((s.isWorking = true), (s.screen = WORKING)), 'the goal waits'],
    ['with a draft in the composer', (s: FakeSession) => (s.screen = DRAFT), 'something is typed in its composer'],
    ['with a menu open', (s: FakeSession) => (s.screen = MENU), 'its plan is at a usage limit'],
    ['while its input is held', (s: FakeSession) => (s.providerInputHeld = true), 'its terminal input is held'],
  ] as const) {
    it(`waits, without typing, while the pane is ${name}, and types at the next idle moment`, async () => {
      const h = harness();
      setup(h.session);
      await h.service.tick();
      expect(h.session.writes).toEqual([]);
      if (!h.session.isWorking) expect(h.service.status('ada').waiting).toContain(reason);
      Object.assign(h.session, { isWorking: false, providerInputHeld: false, screen: NO_GOAL });
      await h.service.tick();
      expect(typed(h.session)).toEqual([GOAL_1]);
    });
  }

  it('leaves a goal it did not set alone while it stands, and sets its own once that one is gone', async () => {
    const h = harness();
    h.session.screen = IDLE; // ◎ /goal active (3h), set by hand
    await h.service.tick();
    h.issues.push(issue('i-2'));
    await h.service.tick();
    expect(h.session.writes).toEqual([]);
    h.session.screen = NO_GOAL; // met, or cleared by the owner
    await h.service.tick();
    expect(typed(h.session)).toEqual([expect.stringContaining('i-1 "Task i-1" (doing); i-2 "Task i-2"')]);
  });

  it('keeps no record of a goal whose typing was refused, so a goal the owner types then is never taken for its own', async () => {
    const h = harness();
    h.session.writeViaMux = async (data, options) => {
      h.session.writes.push({ data, ...(options ? { options } : {}) });
      return false; // the owner started typing between the screen read and the write
    };
    await h.service.tick();
    expect(h.store.get('ada')).toBeUndefined();
    expect(h.service.status('ada').state).toBe('none');
    h.session.screen = withGoal('0s'); // the owner's own goal
    h.issues[0] = { ...h.issues[0], status: 'done' };
    h.advance(GOAL_MIN_INTERVAL_MS);
    await h.service.tick();
    expect(h.session.writes.map((write) => write.data)).toEqual([GOAL_1]);
    expect(h.audits).toEqual([]);
  });

  it('gives its goal up when someone sets another over it, and never clears that one', async () => {
    const h = harness();
    await h.service.tick();
    h.advance(3 * HOUR);
    h.session.screen = withGoal('10m'); // newer than the office's three-hour-old goal
    h.issues[0] = { ...h.issues[0], status: 'done' };
    await h.service.tick();
    expect(typed(h.session)).toEqual([GOAL_1]);
    expect(h.service.status('ada').state).toBe('superseded');
    expect(h.audits.map((a) => a.action)).toEqual(['assignment_goal_set', 'assignment_goal_superseded']);
  });

  it('replaces its own goal when the set of open items changed, not sooner than five minutes after the last', async () => {
    const h = harness();
    await h.service.tick();
    h.issues.push(issue('i-2', { end: NOW + HOUR }));
    await h.service.tick();
    expect(typed(h.session)).toEqual([GOAL_1]);
    expect(h.service.status('ada').waiting).toContain('less than five minutes');
    h.advance(GOAL_MIN_INTERVAL_MS);
    h.session.screen = withGoal('5m');
    await h.service.tick();
    expect(typed(h.session)[1]).toContain('i-1 "Task i-1" (doing); i-2 "Task i-2".');
    expect(h.service.status('ada')).toMatchObject({ state: 'set', items: ['i-1', 'i-2'] });
    expect(h.audits.at(-1)).toMatchObject({
      action: 'assignment_goal_replaced',
      detail: { previous: GOAL_1.slice(6, -1) },
    });
    // Unchanged: nothing more is typed.
    h.advance(GOAL_MIN_INTERVAL_MS);
    await h.service.tick();
    expect(h.session.writes).toHaveLength(2);
  });

  it('does not take its earlier goal, still on screen, for a replacement that never showed, and types it again', async () => {
    const h = harness();
    await h.service.tick();
    h.advance(GOAL_MIN_INTERVAL_MS);
    h.session.screen = withGoal('5m'); // the first goal
    h.session.knowsGoal = false; // the replacement does not take
    h.issues.push(issue('i-2'));
    await h.service.tick();
    expect(h.session.writes).toHaveLength(2);
    await h.service.tick();
    expect(h.service.status('ada').state).toBe('typed');
    expect(h.audits.map((a) => a.action)).toEqual(['assignment_goal_set']);
    h.advance(GOAL_MIN_INTERVAL_MS);
    h.session.screen = withGoal('10m');
    h.session.knowsGoal = true;
    await h.service.tick();
    expect(typed(h.session)).toHaveLength(3);
    expect(typed(h.session)[2]).toBe(typed(h.session)[1]);
    expect(h.service.status('ada')).toMatchObject({ state: 'set', items: ['i-1', 'i-2'] });
    expect(h.audits.map((a) => a.action)).toEqual(['assignment_goal_set', 'assignment_goal_replaced']);
  });

  it('clears its own goal when nothing is open any more, and sets one again when something is', async () => {
    const h = harness();
    await h.service.tick();
    h.issues[0] = { ...h.issues[0], status: 'done' };
    await h.service.tick();
    expect(typed(h.session)).toEqual([GOAL_1, '/goal clear\r']);
    expect(h.service.status('ada').state).toBe('cleared');
    expect(h.audits.at(-1)).toMatchObject({ action: 'assignment_goal_cleared' });
    h.issues.push(issue('i-3'));
    h.advance(GOAL_MIN_INTERVAL_MS);
    h.session.screen = NO_GOAL;
    await h.service.tick();
    expect(typed(h.session)[2]).toContain('i-3 "Task i-3"');
  });

  describe('a goal the provider dropped at a refused sign-in', () => {
    const later = GOAL_OFFICE_SPACING_MS;
    it('is given again once a read made after the loss found a usable sign-in in the laptop', async () => {
      let read: { usable: boolean; checkedAt: number } | undefined;
      const h = harness({ rooms: [], deps: { signIn: () => read } });
      await h.service.tick();
      h.advance(later);
      h.session.screen = GOAL_LOST_TO_SIGN_IN;
      // No read of the laptop's sign-in yet, then one from before the loss, then one that found it emptied.
      await h.service.tick();
      read = { usable: true, checkedAt: NOW };
      await h.service.tick();
      read = { usable: false, checkedAt: NOW + later + 1 };
      await h.service.tick();
      expect(typed(h.session)).toEqual([GOAL_1]);
      // The office put the sign-in back: the goal is given again, well within the usual time between two goals.
      read = { usable: true, checkedAt: NOW + later + 2 };
      await h.service.tick();
      expect(later).toBeLessThan(GOAL_MIN_INTERVAL_MS);
      expect(typed(h.session)).toEqual([GOAL_1, GOAL_1]);
      expect(h.service.status('ada').state).toBe('set');
    });

    it('is still given again after the line scrolled away while the sign-in was put right', async () => {
      let read: { usable: boolean; checkedAt: number } | undefined = undefined;
      const h = harness({ rooms: [], deps: { signIn: () => read } });
      await h.service.tick();
      h.advance(later);
      h.session.screen = GOAL_LOST_TO_SIGN_IN;
      await h.service.tick();
      h.session.screen = NO_GOAL;
      await h.service.tick();
      expect(typed(h.session)).toEqual([GOAL_1]);
      read = { usable: true, checkedAt: NOW + later + 1 };
      await h.service.tick();
      expect(typed(h.session)).toEqual([GOAL_1, GOAL_1]);
    });

    it(`is given again ${GOAL_SIGN_IN_RESETS} times at most, then stays ended like any goal that went by itself`, async () => {
      let at = NOW;
      const h = harness({ rooms: [], deps: { signIn: () => ({ usable: true, checkedAt: at }) } });
      await h.service.tick();
      for (let round = 0; round < GOAL_SIGN_IN_RESETS + 2; round++) {
        at = h.advance(later);
        h.session.screen = GOAL_LOST_TO_SIGN_IN;
        await h.service.tick();
        await h.service.tick();
      }
      expect(typed(h.session)).toHaveLength(1 + GOAL_SIGN_IN_RESETS);
      expect(h.service.status('ada').state).toBe('ended');
    });

    it('waits the usual time between two goals where nothing reads the sign-in', async () => {
      const h = harness({ rooms: [] });
      await h.service.tick();
      h.advance(later);
      h.session.screen = GOAL_LOST_TO_SIGN_IN;
      await h.service.tick();
      expect(typed(h.session)).toEqual([GOAL_1]);
      h.advance(GOAL_MIN_INTERVAL_MS);
      await h.service.tick();
      expect(typed(h.session)).toEqual([GOAL_1, GOAL_1]);
    });
  });

  it('does not type the same goal again after it ended by itself, until a new conversation removed it', async () => {
    const h = harness({ rooms: [] });
    await h.service.tick();
    h.advance(HOUR);
    h.session.screen = NO_GOAL; // the goal loop decided it was met
    await h.service.tick();
    await h.service.tick();
    expect(typed(h.session)).toEqual([GOAL_1]);
    expect(h.service.status('ada').state).toBe('ended');
    h.session.reset('new-conversation', NOW + 2 * HOUR); // /clear, which also removes any goal
    h.advance(HOUR);
    await h.service.tick();
    expect(typed(h.session)).toEqual([GOAL_1, GOAL_1]);
  });

  it('still sees the new conversation when a compaction followed it before the next look', async () => {
    const h = harness({ rooms: [] });
    await h.service.tick();
    h.advance(HOUR);
    h.session.screen = NO_GOAL;
    await h.service.tick();
    h.session.reset('new-conversation', NOW + 2 * HOUR);
    h.session.reset('compaction', NOW + 2 * HOUR + 1);
    h.advance(HOUR);
    await h.service.tick();
    expect(typed(h.session)).toEqual([GOAL_1, GOAL_1]);
  });

  it('types a goal that never shows at most three times, then again after six hours', async () => {
    const h = harness();
    h.session.knowsGoal = false;
    for (let n = 0; n < 5; n++) {
      await h.service.tick();
      h.advance(GOAL_MIN_INTERVAL_MS);
    }
    expect(h.session.writes).toHaveLength(3);
    expect(h.service.status('ada').waiting).toContain('tried again in six hours');
    expect(h.audits.map((a) => a.action)).toEqual(['assignment_goal_unconfirmed']);
    h.advance(GOAL_RETRY_BACKOFF_MS);
    await h.service.tick();
    expect(h.session.writes).toHaveLength(4);
  });

  it('types nothing when the owner switched it off, or for a CLI without a goal loop', async () => {
    const off = harness({ settings: { assignmentGoals: false } });
    await off.service.tick();
    expect(off.session.writes).toEqual([]);
    const codex = harness();
    codex.session.mode = 'codex';
    await codex.service.tick();
    expect(codex.session.writes).toEqual([]);
  });
});

describe('a goal loop that stopped', () => {
  const MINUTE = 60_000;
  const GOAL_STALL_MS = 10 * MINUTE;
  const GOAL_STALL_BACKGROUND_MS = 150 * MINUTE;
  const GOAL_RESUME_BACKOFF_MS = [30, 60, 120, 360].map((minutes) => minutes * MINUTE);
  const RESUME = GOAL_RESUME_LINE + '\r';
  /** The office's goal is set and its loop runs; `after` later the pane is found idle with the goal still shown. */
  async function stopped(after: number, age: string, options: Parameters<typeof harness>[0] = {}) {
    const h = harness(options);
    await h.service.tick();
    const at = h.advance(after);
    h.session.screen = interrupted(age);
    h.session.lastPromptTime = at;
    return { ...h, at };
  }
  const resumes = (h: { session: FakeSession }) => typed(h.session).filter((line) => line === RESUME);

  it('types one resume line once the agent has sat idle for ten minutes at its prompt after an interrupt', async () => {
    const h = await stopped(3 * HOUR, '3h');
    await h.service.tick();
    h.advance(GOAL_STALL_MS - MINUTE);
    await h.service.tick();
    expect(typed(h.session)).toEqual([GOAL_1]);
    h.advance(MINUTE);
    await h.service.tick();
    expect(h.session.writes[1]).toEqual({
      data: RESUME,
      options: expect.objectContaining({ requireIdle: true, requireEmptyComposer: true }),
    });
    // The goal is neither set again nor cleared, and stays the office's own.
    expect(h.service.status('ada').state).toBe('set');
    expect(h.audits.at(-1)).toMatchObject({
      action: 'assignment_goal_resumed',
      target: 'ada',
      detail: { idleMinutes: 10, count: 1, background: false },
    });
    await h.service.tick();
    expect(resumes(h)).toHaveLength(1);
  });

  it('does so for a goal it no longer counts as its own: one that a rebuilt laptop brought back', async () => {
    // The conversation is continued by a new process eight hours on: the goal is shown again, twelve seconds old.
    const h = await stopped(8 * HOUR, '12s');
    await h.service.tick();
    expect(h.service.status('ada').state).toBe('superseded');
    h.advance(GOAL_STALL_MS);
    h.session.screen = interrupted('10m');
    await h.service.tick();
    expect(typed(h.session)).toEqual([GOAL_1, RESUME]);
    expect(h.service.status('ada').state).toBe('superseded');
  });

  it('waits for the pane to allow it, and never types over a draft or into a turn', async () => {
    const h = await stopped(3 * HOUR, '3h');
    h.advance(GOAL_STALL_MS);
    h.session.screen = frame([' '.repeat(99) + '◎ /goal active (3h)'], { composer: 'half a sentence' });
    await h.service.tick();
    expect(resumes(h)).toHaveLength(0);
    expect(h.service.status('ada').waiting).toContain('the resume line for its stopped goal waits');
    h.session.isWorking = true;
    h.session.screen = WORKING;
    await h.service.tick();
    expect(resumes(h)).toHaveLength(0);
    // The turn someone started ends: the pane has to be idle for ten minutes again.
    h.session.isWorking = false;
    h.session.screen = interrupted('3h');
    h.session.lastPromptTime = h.advance(MINUTE);
    await h.service.tick();
    expect(resumes(h)).toHaveLength(0);
    h.advance(GOAL_STALL_MS);
    await h.service.tick();
    expect(resumes(h)).toHaveLength(1);
  });

  it('gives work the agent left running the time of the provider’s own check-ins first', async () => {
    const h = await stopped(3 * HOUR, '3h');
    h.session.watching = '1 shell';
    h.advance(GOAL_STALL_BACKGROUND_MS - MINUTE);
    h.session.screen = interrupted('5h');
    await h.service.tick();
    expect(resumes(h)).toHaveLength(0);
    h.advance(MINUTE);
    await h.service.tick();
    expect(resumes(h)).toHaveLength(1);
    expect(h.audits.at(-1)).toMatchObject({ detail: { background: true } });
  });

  it('spaces the lines out when the loop stops again each time: 30 minutes, an hour, two, then six', async () => {
    const h = await stopped(3 * HOUR, '3h');
    h.advance(GOAL_STALL_MS);
    await h.service.tick();
    const waits: number[] = [];
    for (let line = 2; line <= 6; line++) {
      // Each line starts a short turn that ends a minute later with the goal still set.
      h.session.lastPromptTime = h.advance(MINUTE);
      let waited = MINUTE;
      while (resumes(h).length < line && waited < 12 * HOUR) {
        h.advance(MINUTE);
        waited += MINUTE;
        await h.service.tick();
      }
      waits.push(waited);
    }
    expect(waits).toEqual([...GOAL_RESUME_BACKOFF_MS, GOAL_RESUME_BACKOFF_MS.at(-1)]);
    expect(h.audits.at(-1)).toMatchObject({ action: 'assignment_goal_resumed', detail: { count: 6 } });
  });

  it('counts from its own looks when the terminal has not found the pane idle itself, as after an office restart', async () => {
    // The terminal was attached to an agent that was idle already: it has no time of its own for that.
    const h = await stopped(3 * HOUR, '3h');
    h.session.lastPromptTime = 0;
    h.advance(6 * HOUR);
    h.session.screen = interrupted('9h');
    await h.service.tick();
    expect(resumes(h)).toHaveLength(0);
    // A look that finds a turn ends the run of idle looks.
    h.advance(GOAL_STALL_MS - MINUTE);
    h.session.isWorking = true;
    await h.service.tick();
    h.session.isWorking = false;
    h.advance(MINUTE);
    await h.service.tick();
    expect(resumes(h)).toHaveLength(0);
    h.advance(GOAL_STALL_MS - MINUTE);
    await h.service.tick();
    expect(resumes(h)).toHaveLength(0);
    h.advance(MINUTE);
    await h.service.tick();
    expect(resumes(h)).toHaveLength(1);
    expect(h.audits.at(-1)).toMatchObject({ detail: { idleMinutes: 10 } });
  });

  it('leaves an idle agent alone when nothing is open, when its goal ended, and when the owner switched goals off', async () => {
    // A goal someone else set, and nothing of this employee's is open.
    const hand = harness();
    hand.issues[0] = { ...hand.issues[0], status: 'done' };
    hand.session.screen = interrupted('3h');
    hand.session.lastPromptTime = NOW;
    hand.advance(HOUR);
    await hand.service.tick();
    expect(hand.session.writes).toEqual([]);
    // The office's goal ended by itself: the agent said it is blocked. That is not a stopped loop.
    const ended = await stopped(3 * HOUR, '3h');
    ended.session.screen = NO_GOAL;
    ended.advance(HOUR);
    await ended.service.tick();
    expect(typed(ended.session)).toEqual([GOAL_1]);
    const off = await stopped(3 * HOUR, '3h', { settings: { assignmentGoals: false } });
    off.advance(HOUR);
    await off.service.tick();
    expect(off.session.writes).toEqual([]);
  });

  it('types no resume line where the turns it starts could cost money', async () => {
    const room: GoalBilling = { subscription: true, payPerUse: false, extraUsageAt: undefined, readable: true };
    let facts: GoalBilling = { ...room, limitAt: NOW };
    // A goal the office did not set stays; only the line that would start its turns is withheld.
    const h = harness({ deps: { billing: () => facts } });
    h.session.screen = interrupted('3h');
    h.session.lastPromptTime = NOW;
    h.advance(GOAL_STALL_MS);
    await h.service.tick();
    expect(h.session.writes).toEqual([]);
    expect(h.service.status('ada').waiting).toContain('no resume line is typed while its plan reached a usage limit');
    facts = room;
    await h.service.tick();
    expect(typed(h.session)).toEqual([RESUME]);
  });

  it('starts one stopped loop at a time across the office', async () => {
    const h = harness({ team: ['bo'] });
    for (const session of h.sessions.values()) {
      session.screen = interrupted('3h');
      session.lastPromptTime = NOW;
    }
    h.advance(GOAL_STALL_MS);
    await h.service.tick();
    expect([...h.sessions.values()].map((session) => typed(session))).toEqual([[RESUME], []]);
    h.advance(GOAL_OFFICE_SPACING_MS);
    await h.service.tick();
    expect([...h.sessions.values()].map((session) => typed(session))).toEqual([[RESUME], [RESUME]]);
  });
});

describe('the rules reminder after a new context', () => {
  const REMINDER =
    'Reverie: your context was compacted. Reread the rules channel first with reverie agent chat read --room rules, then carry on.\r';

  it('points compacted agents at live pins when present', async () => {
    const message = room().messages[0];
    const pinned = { ...message, pinned: { at: NOW, by: 'owner', kind: 'user' as const } };
    const h = harness({ rooms: [room({ messages: [message, { ...pinned, id: 'pinned-rules' }] })] });
    h.issues.length = 0;
    h.session.reset('compaction', NOW);
    await h.service.tick();
    await h.service.tick();
    expect(typed(h.session)).toEqual([
      'Reverie: your context was compacted. Reread the rules channel first with reverie agent chat pins --room rules, then carry on.\r',
    ]);
  });

  it('is typed once at the next idle moment, before the goal, which follows at the idle moment after', async () => {
    const h = harness();
    h.session.reset('compaction', NOW);
    h.session.isWorking = true;
    await h.service.tick();
    expect(h.session.writes).toEqual([]);
    h.session.isWorking = false;
    await h.service.tick();
    expect(h.session.writes).toEqual([
      { data: REMINDER, options: expect.objectContaining({ requireIdle: true, requireEmptyComposer: true }) },
    ]);
    expect(h.audits[0]).toMatchObject({
      action: 'rules_reminder_sent',
      detail: { cause: 'compaction', roomId: 'room-rules' },
    });
    await h.service.tick();
    expect(typed(h.session)).toEqual([REMINDER, GOAL_1]);
    await h.service.tick();
    expect(h.session.writes).toHaveLength(2);
  });

  it('sends one line for many new contexts, and at most one per half hour', async () => {
    const h = harness();
    h.issues.length = 0;
    h.session.reset('compaction', NOW);
    h.session.reset('compaction', NOW);
    await h.service.tick();
    expect(typed(h.session)).toEqual([REMINDER]);
    h.advance(60_000);
    h.session.reset('compaction', NOW + 60_000);
    await h.service.tick();
    expect(h.session.writes).toHaveLength(1);
    h.advance(RULES_REMINDER_MIN_INTERVAL_MS);
    await h.service.tick();
    await h.service.tick();
    expect(typed(h.session)).toEqual([REMINDER, REMINDER]);
  });

  it('names a new conversation as a new context', async () => {
    const h = harness();
    h.issues.length = 0;
    h.session.reset('new-conversation', NOW);
    await h.service.tick();
    expect(typed(h.session)).toEqual([
      'Reverie: you are starting from a new context. Reread the rules channel first with reverie agent chat read --room rules, then carry on.\r',
    ]);
  });

  it('sends nothing without a rules room, with an empty one, or when the owner switched it off', async () => {
    for (const h of [
      harness({ rooms: [] }),
      harness({ rooms: [room({ messages: [] })] }),
      harness({ settings: { rulesReminder: false } }),
    ]) {
      h.issues.length = 0;
      h.session.reset('compaction', NOW);
      await h.service.tick();
      await h.service.tick();
      expect(h.session.writes).toEqual([]);
    }
  });

  it('counts a new session object from zero', async () => {
    const h = harness();
    h.issues.length = 0;
    h.session.reset('compaction', NOW);
    h.session.reset('compaction', NOW);
    await h.service.tick();
    h.advance(RULES_REMINDER_MIN_INTERVAL_MS);
    h.session.contextReset = { count: 1, at: NOW + 1, cause: 'new-conversation', conversationAt: NOW + 1 }; // a relaunched session object
    await h.service.tick();
    expect(h.session.writes).toHaveLength(2);
  });
});

describe('goals across the office', () => {
  it('starts one goal loop at a time, at least two minutes apart, never all at once', async () => {
    const h = harness({ team: ['burt', 'cleo', 'dana'] });
    const goalsTyped = () =>
      [...h.sessions.values()].filter((session) => session.writes.some((write) => write.data.startsWith('/goal ')));
    await h.service.tick();
    expect(goalsTyped()).toHaveLength(1);
    h.advance(20_000);
    await h.service.tick();
    expect(goalsTyped()).toHaveLength(1);
    const waiting = ['ada', 'burt', 'cleo', 'dana'].map((id) => h.service.status(id).waiting ?? '');
    expect(waiting.filter((why) => why.includes('one at a time'))).toHaveLength(3);
    for (let n = 2; n <= 4; n++) {
      h.advance(GOAL_OFFICE_SPACING_MS);
      await h.service.tick();
      expect(goalsTyped()).toHaveLength(n);
    }
  });

  it('gives the turn back when the typing was refused, so the next employee need not wait', async () => {
    const h = harness({ team: ['burt'] });
    h.session.screen = DRAFT; // Ada's owner is typing: her goal waits
    h.session.readScreen = () => NO_GOAL; // the read before the write saw an empty composer
    h.session.writeViaMux = async () => false;
    await h.service.tick();
    await h.service.tick();
    expect(h.sessions.get('session-burt')!.writes).toHaveLength(1);
  });
});

describe('goals and money', () => {
  const EXTRA = frame(['● Done.', '  Now using extra usage']);
  for (const [name, billing, screen, why] of [
    ['on an API key or an endpoint of its own', { subscription: false, payPerUse: false }, NO_GOAL, 'API key'],
    ['on a plan billed per use', { subscription: true, payPerUse: true }, NO_GOAL, 'bills per use'],
    [
      'on a plan that showed extra usage this week',
      { subscription: true, payPerUse: false, extraUsageAt: NOW - 6 * 24 * HOUR },
      NO_GOAL,
      'extra (paid) usage was seen',
    ],
    [
      'when the office cannot know about extra usage',
      { subscription: true, payPerUse: false, extraUsageAt: null },
      NO_GOAL,
      'cannot tell',
    ],
    ['whose screen shows extra usage now', { subscription: true, payPerUse: false }, EXTRA, 'shows extra (paid) usage'],
    [
      'whose plan the office cannot read',
      { subscription: true, payPerUse: false, readable: false },
      NO_GOAL,
      'cannot read how its plan bills',
    ],
    [
      'whose plan reached a usage limit an hour ago',
      { subscription: true, payPerUse: false, limitAt: NOW },
      NO_GOAL,
      'usage limit in the last five hours',
    ],
  ] as const) {
    it(`sets and replaces no goal for an employee ${name}, and clears its own goal that shows`, async () => {
      let facts: GoalBilling = { subscription: true, payPerUse: false, extraUsageAt: undefined, readable: true };
      const h = harness({ deps: { billing: () => facts } });
      await h.service.tick();
      expect(h.session.writes).toHaveLength(1);
      facts = { extraUsageAt: undefined, readable: true, ...billing };
      h.advance(GOAL_MIN_INTERVAL_MS);
      // Its own goal on screen: cleared at once, never replaced. A screen without the indicator shows no goal of it.
      h.session.screen = screen === NO_GOAL ? withGoal('5m') : screen;
      h.issues.push(issue('i-2'));
      await h.service.tick();
      expect(typed(h.session).slice(1)).toEqual(screen === NO_GOAL ? ['/goal clear\r'] : []);
      h.session.screen = screen;
      await h.service.tick();
      await h.service.tick();
      expect(h.session.writes).toHaveLength(screen === NO_GOAL ? 2 : 1);
      expect(h.service.status('ada').waiting).toContain(why);
    });
  }

  it('clears its own goal once a working screen shows extra usage, and sets it again only when the facts clear', async () => {
    let facts: GoalBilling = { subscription: true, payPerUse: false, extraUsageAt: undefined, readable: true };
    const noted: string[] = [];
    const h = harness({
      deps: {
        billing: () => facts,
        noteMoney: (_employee, seen) => {
          noted.push(seen);
          facts = { ...facts, extraUsageAt: NOW };
        },
      },
    });
    await h.service.tick();
    // Mid-turn, in the loop: the plan's limit was reached and the account went on into paid usage.
    h.session.isWorking = true;
    h.session.screen = frame(['● Working.', '  Now using extra usage', ' '.repeat(99) + '◎ /goal active (2m)']);
    await h.service.tick();
    expect(noted).toEqual(['extra-usage']);
    expect(h.session.writes).toHaveLength(1);
    // At the next idle moment the loop is ended.
    h.session.isWorking = false;
    h.session.screen = withGoal('3m');
    await h.service.tick();
    expect(typed(h.session)).toEqual([GOAL_1, '/goal clear\r']);
    expect(h.audits.at(-1)).toMatchObject({
      action: 'assignment_goal_cleared',
      detail: { why: expect.stringContaining('extra') },
    });
    h.advance(GOAL_MIN_INTERVAL_MS);
    h.session.screen = NO_GOAL;
    await h.service.tick();
    expect(h.session.writes).toHaveLength(2);
    // A week on, with nothing more seen, it is set again.
    h.advance(7 * 24 * HOUR);
    await h.service.tick();
    expect(typed(h.session)[2]).toBe(GOAL_1);
  });

  it('runs goals on extra usage only when the owner said so', async () => {
    const h = harness({
      settings: { assignmentGoalsOnExtraUsage: true },
      deps: { billing: () => ({ subscription: true, payPerUse: false, extraUsageAt: NOW, readable: true }) },
    });
    await h.service.tick();
    expect(typed(h.session)).toEqual([GOAL_1]);
  });

  it('still clears its own goal when nothing is open, which starts no turn', async () => {
    let facts: GoalBilling = { subscription: true, payPerUse: false, extraUsageAt: undefined, readable: true };
    const h = harness({ deps: { billing: () => facts } });
    await h.service.tick();
    facts = { subscription: false, payPerUse: false, extraUsageAt: undefined, readable: true };
    h.issues[0] = { ...h.issues[0], status: 'done' };
    await h.service.tick();
    expect(typed(h.session)).toEqual([GOAL_1, '/goal clear\r']);
  });

  it('sets a goal again once extra usage is a week old', async () => {
    const h = harness({
      deps: {
        billing: () => ({ subscription: true, payPerUse: false, extraUsageAt: NOW - 7 * 24 * HOUR, readable: true }),
      },
    });
    await h.service.tick();
    expect(h.session.writes).toHaveLength(1);
  });
});

describe('after an office start', () => {
  it('types nothing, neither reminder nor goal, until the terminal is attached again and chat is put back', async () => {
    let restoring: string | undefined = 'the office has attached its terminal again after the start';
    const h = harness({ deps: { restoring: () => restoring } });
    h.session.reset('compaction', NOW);
    await h.service.tick();
    expect(h.session.writes).toEqual([]);
    expect(h.service.status('ada').waiting).toBe(
      'waits until the office has attached its terminal again after the start'
    );
    restoring = 'chat delivery has put back what it owed from before the restart';
    await h.service.tick();
    expect(h.session.writes).toEqual([]);
    restoring = undefined;
    await h.service.tick();
    await h.service.tick();
    expect(typed(h.session)).toEqual([expect.stringContaining('Reread the rules channel'), GOAL_1]);
  });
});

describe('a Board that cannot be read', () => {
  it('is no change: the goal is neither cleared nor set again while it is held, nor when it loads', async () => {
    let held = false;
    const h = harness({ deps: { assignments: employeeId => held ? undefined : openAssignments(h.issues, employeeId) } });
    const service = h.service;
    await service.tick();
    expect(typed(h.session)).toEqual([GOAL_1]);
    held = true;
    h.advance(GOAL_MIN_INTERVAL_MS);
    await service.tick();
    expect(typed(h.session)).toEqual([GOAL_1]);
    expect(service.status('ada')).toMatchObject({
      state: 'set',
      waiting: expect.stringContaining('Board cannot be read'),
    });
    held = false;
    await service.tick();
    expect(typed(h.session)).toEqual([GOAL_1]);
  });
});

describe('a rules reminder whose write was not confirmed', () => {
  for (const [name, write] of [
    [
      'typed but its Enter withheld',
      async (_data: string, options?: { onTypedUnsent?: () => void }) => {
        options?.onTypedUnsent?.();
        return false;
      },
    ],
    [
      'failed after the write began',
      async () => {
        throw new Error('Terminal input outcome is unconfirmed');
      },
    ],
  ] as const) {
    it(`is never typed a second time when it was ${name}`, async () => {
      const h = harness();
      h.issues.length = 0;
      let writes = 0;
      h.session.writeViaMux = async (data, options) => {
        writes++;
        return write(data, options as { onTypedUnsent?: () => void });
      };
      h.session.reset('compaction', NOW);
      await h.service.tick();
      expect(writes).toBe(1);
      h.advance(RULES_REMINDER_MIN_INTERVAL_MS);
      await h.service.tick();
      await h.service.tick();
      expect(writes).toBe(1);
      expect(h.audits.map((a) => a.action)).toEqual(['rules_reminder_unconfirmed']);
    });
  }

  it('is typed at the next idle moment when the write was refused before anything was typed', async () => {
    const h = harness();
    h.issues.length = 0;
    let refuse = true;
    let writes = 0;
    h.session.writeViaMux = async () => {
      writes++;
      return !refuse;
    };
    h.session.reset('compaction', NOW);
    await h.service.tick();
    refuse = false;
    await h.service.tick();
    expect(writes).toBe(2);
    expect(h.audits.map((a) => a.action)).toEqual(['rules_reminder_sent']);
  });
});

describe('what an office restart waits for', () => {
  it('reports a goal or reminder being typed and watched as running, and nothing once the look is over', async () => {
    const h = harness();
    const seen: Array<string | undefined> = [];
    const write = h.session.writeViaMux.bind(h.session);
    h.session.writeViaMux = async (data, options) => {
      seen.push(h.service.typing());
      return write(data, options);
    };
    expect(h.service.typing()).toBeUndefined();
    await h.service.tick();
    expect(seen).toEqual(['a rules reminder or an assignment goal that is being typed']);
    expect(h.service.typing()).toBeUndefined();
  });
});

describe('a /goal whose Enter was withheld', () => {
  it('keeps the record and the turn, and presses Enter for its own line once the whole composer is that line', async () => {
    const h = harness({ team: ['burt'] });
    const line = GOAL_1.slice(0, -1);
    const resubmitted: string[] = [];
    let composerHolds = true;
    h.session.writeViaMux = async (data, options) => {
      h.session.writes.push({ data });
      h.session.screen = frame(['● Done.'], { composer: data.replace(/\r$/, '') });
      (options as { onTypedUnsent?: () => void } | undefined)?.onTypedUnsent?.();
      return false;
    };
    h.session.resubmitStranded = (text) => {
      if (!composerHolds) return false;
      resubmitted.push(text);
      h.session.screen = withGoal('0s');
      return true;
    };
    await h.service.tick();
    // The office's record stays; the turn is not given back, so Burt's goal waits its two minutes.
    expect(h.store.get('ada')).toMatchObject({ state: 'typed', text: line.slice(6) });
    expect(h.sessions.get('session-burt')!.writes).toEqual([]);
    expect(h.service.status('ada').waiting).toContain('unsent in the composer');
    // At the next look Enter is pressed for it, once, through the guarded path.
    await h.service.tick();
    expect(resubmitted).toEqual([line]);
    await h.service.tick();
    expect(resubmitted).toEqual([line]);
    expect(h.session.writes).toHaveLength(1);
    // The goal is the office's: once its item is done, the office clears it.
    h.issues[0] = { ...h.issues[0], status: 'done' };
    h.session.writeViaMux = async (data) => {
      h.session.writes.push({ data });
      if (data === '/goal clear\r') h.session.screen = goalCleared('Each');
      return true;
    };
    composerHolds = false;
    await h.service.tick();
    expect(typed(h.session).at(-1)).toBe('/goal clear\r');
  });

  it('stops waiting for a line that someone sent or cleared from the composer', async () => {
    const h = harness();
    h.session.writeViaMux = async (data, options) => {
      h.session.writes.push({ data });
      (options as { onTypedUnsent?: () => void } | undefined)?.onTypedUnsent?.();
      return false;
    };
    h.session.resubmitStranded = () => false;
    await h.service.tick();
    h.session.screen = NO_GOAL; // the composer is empty again
    await h.service.tick();
    expect(h.service.status('ada').waiting ?? '').not.toContain('unsent in the composer');
  });
});

describe('a goal the owner sets over the office’s own', () => {
  const closed = (h: ReturnType<typeof harness>) => (h.issues[0] = { ...h.issues[0], status: 'done' });

  it('is his once he submits /goal through the office, whatever the indicator says later', async () => {
    const h = harness();
    await h.service.tick();
    h.advance(30 * 60_000);
    h.session.submit('/goal finish the report my way');
    await Promise.resolve();
    expect(h.store.get('ada')?.state).toBe('superseded');
    h.advance(30 * 60_000);
    h.session.screen = withGoal('1h'); // up to two hours: as old as the office's goal could be
    closed(h);
    await h.service.tick();
    expect(typed(h.session)).toEqual([GOAL_1]);
    expect(h.audits.map((a) => a.action)).toEqual(['assignment_goal_set', 'assignment_goal_superseded']);
  });

  it('ends the office’s goal when he submits /goal clear, and sets no goal again for the same assignments', async () => {
    const h = harness();
    await h.service.tick();
    h.session.submit('/goal clear');
    await Promise.resolve();
    expect(h.store.get('ada')?.state).toBe('ended');
    h.session.screen = NO_GOAL;
    h.advance(GOAL_MIN_INTERVAL_MS);
    await h.service.tick();
    expect(typed(h.session)).toEqual([GOAL_1]);
  });

  it('is seen as his when the screen shows a goal set after the office typed its own, even mid-turn', async () => {
    const h = harness();
    await h.service.tick();
    h.advance(30 * 60_000);
    // Typed straight into the terminal: the office only sees the indicator start again, during the turn it starts.
    h.session.isWorking = true;
    h.session.screen = withGoal('0s');
    await h.service.tick();
    expect(h.store.get('ada')?.state).toBe('superseded');
    h.session.isWorking = false;
    h.advance(30 * 60_000);
    h.session.screen = withGoal('1h');
    closed(h);
    await h.service.tick();
    expect(typed(h.session)).toEqual([GOAL_1]);
  });
});
