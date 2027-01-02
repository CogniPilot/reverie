/**
 * The employee model service against a scripted session: what it types, when it refuses, and how a
 * per-model limit is left and later restored. Frames: test/fixtures/claude-model-frames.ts.
 */
import { describe, expect, it } from 'vitest';
import {
  EmployeeModelError,
  EmployeeModelService,
  type ModelEmployee,
  type ModelSession,
} from '../src/employee-model-service.js';
import { EmployeeModelStore } from '../src/employee-model-store.js';
import {
  DRAFT,
  FOOTER,
  IDLE,
  MENU,
  NOTICE,
  NOW,
  RESEND_PLACEHOLDER,
  WORKING,
  frame,
  incidentFrame,
} from './fixtures/claude-model-frames.js';

const RESET = Date.UTC(2026, 10, 26, 4, 0);

class FakeSession implements ModelSession {
  readonly id = 'session-1';
  mode = 'claude';
  pid: number | null = 42;
  isWorking = false;
  /** A held launch of a new provider: true on every laptop whose running agent the office attached to. Not read. */
  providerDispatchHeld = false;
  providerInputHeld = false;
  terminalInputHeld = false;
  paneDialog: string | null = null;
  displayModel: { model: string } | undefined = { model: 'Fable 5.2' };
  screen: string = IDLE;
  writes: Array<{ data: string; options?: { requireIdle?: boolean; requireEmptyComposer?: boolean } }> = [];
  /** What the CLI does with a typed `/model <id>`: report this display name. */
  answers: Record<string, string> = { 'claude-opus-5-5': 'Opus 5.5', 'claude-fable-5-2': 'Fable 5.2' };
  /** What Escape leaves on screen. */
  afterEscape = IDLE;
  refreshed = 0;
  /** The CLI looks busy for a moment after a /model. */
  busyAfterModel = false;
  /** The next typed command is left unsent: its Enter is withheld and it stays in the composer. */
  leaveUnsent = false;
  /** Lines the office pressed Enter for after they were left unsent. */
  resubmitted: string[] = [];
  resubmitStranded(text: string) {
    if (this.isWorking || this.screen !== frame([], { composer: text })) return false;
    this.resubmitted.push(text);
    this.screen = IDLE;
    const model = /^\/model (\S+)$/.exec(text)?.[1];
    if (model && this.answers[model]) this.displayModel = { model: this.answers[model] };
    return true;
  }
  readScreen() {
    return this.screen;
  }
  async readScreenAsync() {
    return this.screen;
  }
  startupScreen() {
    return null;
  }
  refreshPaneDialog() {
    this.refreshed++;
  }
  async writeViaMux(data: string, options?: { requireIdle?: boolean; requireEmptyComposer?: boolean; onTypedUnsent?: () => void }) {
    this.writes.push({ data, ...(options ? { options: { requireIdle: options.requireIdle, requireEmptyComposer: options.requireEmptyComposer } } : {}) });
    if (this.leaveUnsent) {
      this.screen = frame([], { composer: data.replace(/\r$/, '') });
      options?.onTypedUnsent?.();
      return false;
    }
    if (data === '\x1b') this.screen = this.afterEscape;
    const model = /^\/model (\S+)\r$/.exec(data)?.[1];
    if (model && this.answers[model]) this.displayModel = { model: this.answers[model] };
    if (model && this.busyAfterModel) this.isWorking = true;
    return true;
  }
}

function harness(options: { fallback?: string | null; mode?: string; restoring?: () => boolean; handoffPending?: (id: string) => Promise<boolean> } = {}) {
  let now = NOW;
  const session = new FakeSession();
  if (options.mode) session.mode = options.mode;
  const store = new EmployeeModelStore(undefined);
  const posts: string[] = [];
  const logs: string[] = [];
  const employee: ModelEmployee = {
    id: 'employee-1',
    name: 'Stan',
    sessionId: session.id,
    onVacation: false,
    desiredRunning: true,
  };
  const service = new EmployeeModelService({
    store,
    employees: () => [employee],
    session: (id) => (id === session.id ? session : undefined),
    takesModel: (mode) => mode === 'claude',
    glyph: () => '❯',
    fallbackModel: () => (options.fallback === undefined ? 'claude-opus-5-5' : options.fallback),
    timeZone: () => 'UTC',
    post: (_owner, text) => posts.push(text),
    now: () => now,
    sleep: async (ms) => {
      now += ms;
    },
    log: (line) => logs.push(line),
    ...(options.restoring ? { restoring: options.restoring } : {}),
    ...(options.handoffPending ? { handoffPending: options.handoffPending } : {}),
  });
  return { service, session, store, posts, logs, employee, advance: (ms: number) => (now += ms), at: () => now };
}

const typed = (session: FakeSession) => session.writes.map((write) => write.data);

describe('choosing a model', () => {
  it('types /model into an idle empty composer through the gated write and reports it applied', async () => {
    const h = harness();
    const status = await h.service.choose(h.employee, { model: 'claude-opus-5-5' }, 'owner');
    expect(h.session.writes).toEqual([
      { data: '/model claude-opus-5-5\r', options: { requireIdle: true, requireEmptyComposer: true } },
    ]);
    expect(status).toMatchObject({
      state: 'applied',
      live: 'Opus 5.5',
      target: 'claude-opus-5-5',
      preferred: { model: 'claude-opus-5-5', by: 'owner' },
    });
    expect(h.store.get('employee-1').preferred?.model).toBe('claude-opus-5-5');
  });

  for (const [name, setup, reason] of [
    ['a non-empty composer', (s: FakeSession) => (s.screen = DRAFT), 'something is typed in its composer'],
    ['a limit menu', (s: FakeSession) => (s.screen = MENU), 'a usage-limit menu is showing'],
    ['a pane mid-turn', (s: FakeSession) => (s.isWorking = true), 'it is in the middle of a turn'],
    ['a working frame', (s: FakeSession) => (s.screen = WORKING), 'it is in the middle of a turn'],
    [
      'a first-run screen',
      (s: FakeSession) => (s.startupScreen = () => ({ screen: 'theme' })),
      'a start-up screen is showing',
    ],
    ['held input', (s: FakeSession) => (s.terminalInputHeld = true), 'its terminal input is held'],
    ['held provider input', (s: FakeSession) => (s.providerInputHeld = true), 'its terminal input is held'],
  ] as const) {
    it(`never types into ${name}: the choice is kept pending`, async () => {
      const h = harness({ fallback: null });
      setup(h.session);
      const status = await h.service.choose(h.employee, { model: 'claude-opus-5-5' }, 'owner');
      expect(h.session.writes).toEqual([]);
      expect(status).toMatchObject({ state: 'pending', reason });
      expect(h.store.get('employee-1').preferred?.model).toBe('claude-opus-5-5');
    });
  }

  it('applies a pending choice at the next idle tick, and the effort after it', async () => {
    const h = harness({ fallback: null });
    h.session.screen = DRAFT;
    await h.service.choose(h.employee, { model: 'claude-opus-5-5', effort: 'high' }, 'employee Burt');
    expect(h.session.writes).toEqual([]);
    h.session.screen = IDLE;
    await h.service.tick();
    await h.service.tick();
    await h.service.tick();
    expect(typed(h.session)).toEqual(['/model claude-opus-5-5\r', '/effort high\r']);
    expect(h.service.status(h.employee).state).toBe('applied');
  });

  it('switches a relaunched session that came back on another model', async () => {
    const h = harness({ fallback: null });
    await h.service.choose(h.employee, { model: 'claude-opus-5-5' }, 'owner');
    h.session.displayModel = { model: 'Fable 5.2' };
    h.session.pid = 43;
    await h.service.tick();
    expect(typed(h.session)).toEqual(['/model claude-opus-5-5\r', '/model claude-opus-5-5\r']);
  });

  it('stops after a bounded number of unconfirmed tries', async () => {
    const h = harness({ fallback: null });
    h.session.answers = {};
    const first = await h.service.choose(h.employee, { model: 'claude-nonexistent-1' }, 'owner');
    expect(first.state).toBe('pending');
    for (let i = 0; i < 6; i++) {
      h.advance(30_000);
      await h.service.tick();
    }
    expect(typed(h.session)).toEqual(Array(3).fill('/model claude-nonexistent-1\r'));
    expect(h.service.status(h.employee)).toMatchObject({ state: 'failed' });
  });

  it('counts a /model left unsent as a try, types nothing else meanwhile, and presses Enter for it once idle (2026-12-19)', async () => {
    // Before, a line whose Enter was withheld counted as refused: one pane got /model typed 33 times.
    const h = harness({ fallback: null });
    h.session.leaveUnsent = true;
    const first = await h.service.choose(h.employee, { model: 'claude-opus-5-5', effort: 'high' }, 'owner');
    expect(first.state).toBe('pending');
    h.session.leaveUnsent = false;
    // Mid-turn the line waits; nothing is typed beside it.
    h.session.isWorking = true;
    h.advance(30_000);
    await h.service.tick();
    expect([typed(h.session), h.session.resubmitted]).toEqual([['/model claude-opus-5-5\r'], []]);
    // Idle with exactly that line in the composer: Enter for it, and the model is applied without typing it again.
    h.session.isWorking = false;
    h.advance(30_000);
    await h.service.tick();
    expect(h.session.resubmitted).toEqual(['/model claude-opus-5-5']);
    for (let i = 0; i < 3; i++) {
      h.advance(30_000);
      await h.service.tick();
    }
    expect(typed(h.session)).toEqual(['/model claude-opus-5-5\r', '/effort high\r']);
    expect(h.service.status(h.employee).state).toBe('applied');
  });

  it('leaves a composer alone when the unsent line has words added, and stops for good after its tries', async () => {
    const h = harness({ fallback: null });
    h.session.answers = {};
    h.session.leaveUnsent = true;
    await h.service.choose(h.employee, { model: 'claude-nonexistent-1' }, 'owner');
    h.session.leaveUnsent = false;
    h.session.screen = frame([], { composer: '/model claude-nonexistent-1 and my note' });
    for (let i = 0; i < 4; i++) {
      h.advance(30_000);
      await h.service.tick();
    }
    expect([typed(h.session).length, h.session.resubmitted]).toEqual([1, []]);
    // The person clears the composer; the remaining tries run out, and a relaunch does not start them over.
    h.session.screen = IDLE;
    for (let i = 0; i < 6; i++) {
      h.advance(30_000);
      await h.service.tick();
    }
    expect(typed(h.session)).toEqual(Array(3).fill('/model claude-nonexistent-1\r'));
    h.session.pid = 43;
    for (let i = 0; i < 3; i++) {
      h.advance(30_000);
      await h.service.tick();
    }
    expect(typed(h.session)).toHaveLength(3);
    expect(h.service.status(h.employee)).toMatchObject({ state: 'failed' });
  });

  it('refuses a CLI that does not take a model this way', async () => {
    const h = harness({ mode: 'codex' });
    await expect(h.service.choose(h.employee, { model: 'claude-opus-5-5' }, 'owner')).rejects.toBeInstanceOf(
      EmployeeModelError
    );
    expect(h.session.writes).toEqual([]);
    expect(h.store.get('employee-1')).toEqual({});
  });
});

describe('leaving a model that reached its limit', () => {
  for (const [name, screen, escape] of [
    ['its menu', MENU, true],
    ['its auto-continue footer', FOOTER, true],
    ['its notice', NOTICE, false],
  ] as const) {
    it(`answers ${name} with Escape only, switches, nudges and says so once`, async () => {
      const h = harness();
      h.session.screen = screen;
      h.session.paneDialog = escape ? 'Esc to cancel' : null;
      await h.service.tick();
      const keys = typed(h.session);
      expect(keys[0]).toBe(escape ? '\x1b' : '/model claude-opus-5-5\r');
      expect(keys).toContain('/model claude-opus-5-5\r');
      // Never a menu choice: no digit, no bare Enter.
      expect(keys.some((key) => /^[0-9]\r?$|^\r$/.test(key))).toBe(false);
      expect(keys.at(-1)).toMatch(
        /^Reverie: your fable usage limit was reached, so you now run on claude-opus-5-5 .*Continue where you left off\.\r$/
      );
      expect(h.session.refreshed).toBe(escape ? 1 : 0);
      expect(h.posts).toHaveLength(1);
      expect(h.posts[0]).toMatch(
        /^Stan: Fable 5\.2 reached its usage limit, switched to claude-opus-5-5( until .+)?\.$/
      );
      expect(h.store.get('employee-1').fallback).toMatchObject({
        from: 'Fable 5.2',
        to: 'claude-opus-5-5',
        restore: 'claude-fable-5-2',
      });
      await h.service.tick();
      expect(h.posts).toHaveLength(1);
    });
  }

  it('sends a refused resume nudge at a later idle tick, once', async () => {
    const h = harness();
    h.session.screen = NOTICE;
    h.session.busyAfterModel = true;
    await h.service.tick();
    expect(typed(h.session)).toEqual(['/model claude-opus-5-5\r']);
    expect(h.posts).toHaveLength(1);
    h.session.isWorking = false;
    h.session.screen = IDLE;
    await h.service.tick();
    await h.service.tick();
    expect(typed(h.session)).toHaveLength(2);
    expect(typed(h.session)[1]).toMatch(/^Reverie: your fable usage limit was reached/);
    expect(h.posts).toHaveLength(1);
  });

  it('names the stated reset time in the office line', async () => {
    const h = harness();
    h.session.screen = NOTICE;
    await h.service.tick();
    expect(h.posts).toEqual([
      'Stan: Fable 5.2 reached its usage limit, switched to claude-opus-5-5 until Nov 26, 4:00 AM UTC.',
    ]);
    expect(h.store.get('employee-1').fallback?.resetAt).toBe(RESET);
  });

  it('waits when Escape does not close the prompt, and types nothing else', async () => {
    const h = harness();
    h.session.screen = MENU;
    h.session.afterEscape = MENU;
    await h.service.tick();
    expect(typed(h.session)).toEqual(['\x1b', '\x1b']);
    expect(h.store.get('employee-1').fallback).toBeUndefined();
    expect(h.posts).toEqual([]);
  });

  it('switches back after the reset and forgets the fallback', async () => {
    const h = harness();
    h.session.screen = NOTICE;
    await h.service.tick();
    h.session.screen = frame(['● Back at work.'], { model: 'Opus 5.5' });
    const before = h.session.writes.length;
    h.advance(RESET - h.at() + 60_000);
    await h.service.tick();
    // Inside the two-minute buffer after the stated reset: nothing yet.
    expect(h.session.writes).toHaveLength(before);
    h.advance(120_000);
    await h.service.tick();
    expect(typed(h.session).at(-1)).toBe('/model claude-fable-5-2\r');
    expect(h.session.displayModel).toEqual({ model: 'Fable 5.2' });
    expect(h.store.get('employee-1').fallback).toBeUndefined();
    expect(h.logs.some((line) => line.includes('back on claude-fable-5-2'))).toBe(true);
  });

  it('does nothing when the company turned the switch off, or for an account-wide limit', async () => {
    const off = harness({ fallback: null });
    off.session.screen = MENU;
    await off.service.tick();
    expect(off.session.writes).toEqual([]);
    const account = harness();
    account.session.screen = frame(["  ⎿  You've hit your limit · resets 1:40pm (America/New_York)"]);
    await account.service.tick();
    expect(account.session.writes).toEqual([]);
  });

  it('lets a person’s choice replace a fallback in force', async () => {
    const h = harness();
    h.session.screen = NOTICE;
    await h.service.tick();
    h.session.screen = IDLE;
    const status = await h.service.choose(h.employee, { model: 'claude-fable-5-2' }, 'owner');
    expect(status).toMatchObject({ state: 'applied', target: 'claude-fable-5-2' });
    expect(status.fallback).toBeUndefined();
  });
});

describe('a laptop session whose running agent the office attached to (Stan, 2026-11-27)', () => {
  it('is switched off a per-model limit although a launch of a new provider is held', async () => {
    const h = harness();
    // Every attached laptop holds a NEW provider launch; typing into the running one is admitted, as chat wakes were.
    h.session.providerDispatchHeld = true;
    h.session.screen = incidentFrame();
    await h.service.tick();
    expect(typed(h.session)[0]).toBe('/model claude-opus-5-5\r');
    expect(h.session.writes[0]?.options).toEqual({ requireIdle: true, requireEmptyComposer: true });
    expect(h.service.status(h.employee)).toMatchObject({ state: 'applied', target: 'claude-opus-5-5' });
  });

  it('still waits while input to the running provider is not admitted', async () => {
    const h = harness();
    h.session.providerDispatchHeld = true;
    h.session.providerInputHeld = true;
    h.session.screen = incidentFrame();
    await h.service.tick();
    expect(h.session.writes).toEqual([]);
    expect(h.service.status(h.employee)).toMatchObject({ state: 'pending', reason: 'its terminal input is held' });
  });
});

describe('a conversation too long for the model switched to', () => {
  const NUDGE_ROWS = [
    '❯ Reverie: your fable usage limit was reached, so you now run on claude-opus-5-5 until about Dec 2, 11:00 PM UTC.',
    '  Continue where you left off.',
  ];
  /** Stan's pane after the switch: the old failures, the /model, and the nudge's turn failed at once on Opus. */
  const failedOnOpus = (after: string[] = []) =>
    frame(
      [
        ...incidentFrame().split('\n').slice(0, 9),
        '❯ /model claude-opus-5-5',
        '  ⎿  Set model to Opus 5.5',
        ...NUDGE_ROWS,
        '  ⎿  Prompt is too long',
        ...after,
      ],
      { model: 'Opus 5.5', composer: RESEND_PLACEHOLDER }
    );

  it('types /compact once after the switch, then the resume nudge again, and never /clear', async () => {
    const h = harness();
    h.session.providerDispatchHeld = true;
    h.session.screen = incidentFrame();
    await h.service.tick();
    expect(typed(h.session)).toEqual(['/model claude-opus-5-5\r', expect.stringMatching(/^Reverie: your fable/)]);
    h.session.screen = failedOnOpus();
    await h.service.tick();
    expect(typed(h.session).at(-1)).toBe('/compact\r');
    expect(h.session.writes.at(-1)?.options).toEqual({ requireIdle: true, requireEmptyComposer: true });
    // While the compaction runs nothing is typed.
    h.session.isWorking = true;
    await h.service.tick();
    expect(typed(h.session)).toHaveLength(3);
    h.session.isWorking = false;
    h.session.screen = frame(['❯ /compact', '  ⎿  Compacted (ctrl+o to see full summary)'], { model: 'Opus 5.5' });
    await h.service.tick();
    expect(typed(h.session).at(-1)).toMatch(
      /^Reverie: your fable usage limit was reached.*Continue where you left off\.\r$/
    );
    // The same failure again after the compaction: /compact is not typed a second time for this switch.
    h.session.screen = failedOnOpus(['❯ /compact', '  ⎿  Compacted', ...NUDGE_ROWS, '  ⎿  Prompt is too long']);
    await h.service.tick();
    await h.service.tick();
    expect(typed(h.session).filter((key) => key === '/compact\r')).toHaveLength(1);
    expect(typed(h.session).some((key) => key.startsWith('/clear'))).toBe(false);
  });

  it('does not compact for a failure from before the switch, or into a draft', async () => {
    const h = harness();
    h.session.screen = incidentFrame();
    await h.service.tick();
    h.session.screen = frame(incidentFrame().split('\n').slice(0, 9), { model: 'Opus 5.5' });
    await h.service.tick();
    expect(typed(h.session)).not.toContain('/compact\r');
    h.session.screen = failedOnOpus().replace(RESEND_PLACEHOLDER, 'half a sentence');
    await h.service.tick();
    expect(typed(h.session)).not.toContain('/compact\r');
    expect(h.service.status(h.employee)).toMatchObject({ state: 'applied' });
  });
});

describe('after an office start', () => {
  it('keeps the chosen model pending until the plan handoff clears', async () => {
    let held = true;
    const h = harness({ handoffPending: async () => held });
    const status = await h.service.choose(h.employee, { model: 'claude-opus-5-5' }, 'owner');
    expect(h.session.writes).toEqual([]);
    expect(status.state).toBe('pending');
    held = false;
    await h.service.tick();
    expect(typed(h.session)).toEqual(['/model claude-opus-5-5\r']);
  });

  it('types no /model into a terminal the office is still attaching, and types it once that is done', async () => {
    let restoring = true;
    const h = harness({ restoring: () => restoring });
    const status = await h.service.choose(h.employee, { model: 'claude-opus-5-5' }, 'owner');
    expect(h.session.writes).toEqual([]);
    expect(status).toMatchObject({
      state: 'pending',
      reason: 'the office is still attaching its terminal after the office started',
    });
    restoring = false;
    await h.service.tick();
    expect(typed(h.session)).toEqual(['/model claude-opus-5-5\r']);
  });
});

describe('what an office restart waits for', () => {
  it('reports a /model being typed and confirmed as running, and nothing once it is done', async () => {
    const h = harness();
    const seen: Array<string | undefined> = [];
    const write = h.session.writeViaMux.bind(h.session);
    h.session.writeViaMux = async (data, options) => {
      seen.push(h.service.typing());
      return write(data, options);
    };
    expect(h.service.typing()).toBeUndefined();
    await h.service.choose(h.employee, { model: 'claude-opus-5-5' }, 'owner');
    expect(seen).toEqual(['a model switch that is being typed']);
    expect(h.service.typing()).toBeUndefined();
  });
});
