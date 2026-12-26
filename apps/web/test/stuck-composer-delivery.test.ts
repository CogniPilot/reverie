/**
 * Office lines piled up unsent in Claude Code 2.1.346 composers (2026-12-19).
 *
 * Seen live: three employees sat idle for most of a day, each composer holding 20 to 50 wrapped rows of the office's own
 * text with no separators (chat wakes, `/goal` nudges, `/model` lines), while the office logged "submit started" for writes
 * that stayed there and later reported the seats as not idle. One plain Enter submitted a whole pile. Three faults combined:
 *
 * 1. The idle-only gate read the turn from the output stream only. A turn the goal loop starts on its own shows as working
 *    seconds late, and Claude 2.1.346 draws no "esc to interrupt" while its composer holds text, so the screen check missed
 *    it too: lines went into a running turn, whose Enter Claude does not take.
 * 2. "Submit started" was concluded from a busy line anywhere on the screen even when the composer still held the text.
 * 3. A line left unsent that the pane had not drawn yet read as an empty composer, so the next line was typed after it.
 *
 * Every screen below is synthetic, in the shape of the captured panes, with made-up names and ids.
 */
import { afterEach, describe, expect, it, vi } from 'vitest';
import { useFakeSubmitTimers, useRealSubmitTimers } from './helpers/submit-verifier-clock.js';
import { WAKE_LINE } from './helpers/wake-payload.js';
import { registeredMuxFixture } from './helpers/registered-mux-fixture.js';
import { sessionTerminal } from './helpers/session-terminal.js';
import { nativeOffice } from '../src/owner-auth/native-module.js';
import { Session } from '../src/session.js';
import { submitAndConfirm, typeAndSubmit, withWriteGate, writeGateTypedUnsent } from '../src/submit-settle.js';
import { promptStillInComposer, turnRunning } from '../src/session-submit-verifier.js';
import { TerminalInputAttempt } from '../src/terminal-input-outcome.js';

const CLAUDE = { glyph: '❯', workingLine: String.raw`…\s*\((?:\d+h\s+)?(?:\d+m\s+)?\d+s\b|esc to interrupt` };
const SPINNER = '\x1b[38;5;174m✶\x1b[39m \x1b[38;5;174mBoogieing…\x1b[38;5;246m (55s · ↓\x1b[39m \x1b[38;5;246m3.0k tokens)\x1b[39m';
const IDLE_STATUS = ['\x1b[38;5;174m✻\x1b[39m Cogitated for 1m 2s · done 8:47 AM', '', '∷ Compacted while idle', ''];
const BUSY_STATUS = [SPINNER, '\x1b[38;5;246m  ⎿  Tip: Use /btw to ask a side question\x1b[39m', '   \x1b[38;5;153m◎ /goal active (55s)\x1b[39m'];
const GOAL = '/goal Continue your Board work. Close only verified completions.';
const NOTICE = 'Reverie: new chat messages are waiting. Read them with reverie agent chat read.';

/** A Claude Code 2.1.346 pane: transcript, live status rows, the ruled composer (wrapped at 100 columns) and its footer. */
function pane(body: string, status: string[] = IDLE_STATUS): string {
  const rows: string[] = [];
  let rest = body;
  do {
    rows.push(rest.slice(0, 100));
    rest = rest.slice(100);
  } while (rest);
  const composer = rows.map((row, i) => (i === 0 ? `\x1b[38;5;246m❯ \x1b[39m${row}` : `  ${row}`));
  return [
    '\x1b[38;5;231m●\x1b[39m Now the review. I will read the post.',
    '',
    ...status,
    '\x1b[38;5;244m──────────────────────────────────────────── Sam ─',
    ...composer,
    '\x1b[38;5;244m────────────────────────────────────────────────────',
    '  \x1b[38;5;246mOpus 5.5  in:73,638 out:173  ctx:18%\x1b[39m',
    '  \x1b[38;5;211m⏵⏵ bypass permissions on\x1b[38;5;246m (shift+tab to cycle)\x1b[39m',
  ].join('\n');
}

afterEach(() => useRealSubmitTimers());

describe('the screen says when a turn runs', () => {
  it('reads the spinner above the composer, whatever the composer holds', () => {
    expect(turnRunning(pane('', BUSY_STATUS), '❯')).toBe(true);
    expect(turnRunning(pane(GOAL, BUSY_STATUS), '❯')).toBe(true);
    expect(turnRunning(pane(GOAL), '❯')).toBe(false);
    expect(turnRunning(pane('compare Waiting… (12s · fixture)'), '❯')).toBe(false);
  });
});

describe('a submit is "started" only when the text left the composer', () => {
  const io = (screens: (enters: number) => string) => {
    let enters = 0;
    return {
      io: { sendEnter: async () => void enters++, capture: () => screens(enters), sleep: async () => {}, log: () => {} },
      enters: () => enters,
    };
  };

  it('a busy line with the text still in the composer is not a started turn (it was before)', async () => {
    // The office typed a wake after an earlier line; Claude is running a turn and ignores the Enter.
    const piled = `${GOAL}${NOTICE}`;
    const m = io(() => pane(piled, BUSY_STATUS));
    expect(await submitAndConfirm(m.io, NOTICE, CLAUDE)).toBe('unverified');
    expect(m.enters()).toBe(1);
  });

  it('a composer that held the text and reads empty after Enter is a started turn', async () => {
    const m = io((enters) => pane(enters ? '' : NOTICE));
    expect(await submitAndConfirm(m.io, NOTICE, CLAUDE)).toBe('started');
  });

  it("an owned write records text it cannot see leave as typed and unsent, and presses nothing more", async () => {
    const m = io(() => pane(`${GOAL}${NOTICE}`, BUSY_STATUS));
    const { result, typedUnsent } = await withWriteGate(() => true, () => submitAndConfirm(m.io, NOTICE, CLAUDE, 'pane', true, true, () => true));
    expect([result, typedUnsent]).toEqual(['unverified', true]);
    expect(m.enters()).toBe(0); // never held exactly the text, so no Enter at all
  });

  it('waits for a pane that paints the keys late before deciding on Enter', async () => {
    let reads = 0;
    let typed = false;
    let enters = 0;
    const outcome = await withWriteGate(() => true, () => typeAndSubmit({
      typeText: async () => { typed = true; },
      sendEnter: async () => { enters++; },
      // The text shows only on the fourth read after typing; the Enter empties the composer.
      capture: () => (enters ? pane('') : typed && ++reads > 3 ? pane(NOTICE) : pane('')),
      sleep: async () => {},
    }, NOTICE, CLAUDE, 'pane', true, () => true));
    expect([outcome.result, outcome.typedUnsent, enters]).toEqual(['started', false, 1]);
    expect(writeGateTypedUnsent()).toBe(false);
  });
});

describe('the office remembers text it typed and could not send', () => {
  const terminal = () => new (nativeOffice().OfficeSessionTerminal)({
    docker: false, remote: false, workerSocket: false, discovered: false, dockerContinuation: false, restoredHold: false,
  });

  it('holds the next line while an unsent one has not shown, and forgets it once it showed and left', () => {
    const text = terminal();
    text.noteOfficeComposerText(NOTICE, false, 0);
    expect(text.officeComposerWakeRefusal('❯', true, 1, pane(''))).toBe('composer_text');
    expect(text.officeComposerWakeRefusal('❯', true, 2, pane(NOTICE))).toBe('composer_text');
    expect(text.officeComposerWakeRefusal('❯', true, 3, pane('')) ?? null).toBeNull();
    expect(text.officeComposerCount(3)).toBe(0);
  });

  it('stops holding once a turn shows with the composer still empty, or after the hold', () => {
    const text = terminal();
    text.noteOfficeComposerText(NOTICE, false, 0);
    expect(text.officeComposerWakeRefusal('❯', true, 1, pane('', BUSY_STATUS))).toBe('busy');
    expect(text.officeComposerWakeRefusal('❯', true, 2, pane('')) ?? null).toBeNull();
    text.noteOfficeComposerText(GOAL, false, 2);
    expect(text.officeComposerWakeRefusal('❯', true, 3, pane(''))).toBe('composer_text');
    expect(text.officeComposerWakeRefusal('❯', true, 2 + 30 * 60_000, pane('')) ?? null).toBeNull();
  });

  it('matches only its own lines, in the order typed, as the whole composer', () => {
    const text = terminal();
    for (const line of [GOAL, NOTICE, '/model claude']) text.noteOfficeComposerText(line, false, 0);
    const match = (body: string) => text.officeComposerStrandedTarget('another wake', pane(body), '❯') ?? null;
    expect(match(`${GOAL}${NOTICE}/model claude`)).toBe(`${GOAL}${NOTICE}/model claude`);
    expect(match(`${GOAL}${NOTICE}`)).toBe(`${GOAL}${NOTICE}`);
    expect(match(`${NOTICE}${GOAL}`)).toBeNull();
    expect(match(`${GOAL}${NOTICE} and my own words`)).toBeNull();
    expect(match(`my draft ${GOAL}`)).toBeNull();
  });
});

/**
 * A real Session on a fake mux that types as TmuxManager.sendInput does (typeAndSubmit for text + Enter). `screen.text` is
 * what the pane shows; `frozen` keeps it from drawing typed keys, as a starved or briefly frozen pane did.
 */
function claudeSession(id = 'stuck-composer-1') {
  const state = { composer: '', status: IDLE_STATUS, frozen: false, unsent: '' };
  const keys: string[] = [];
  const show = () => pane(state.composer, state.status);
  const registered = registeredMuxFixture({ sessionId: id, muxName: `reverie-${id}`, pid: 42, mode: 'claude' as never });
  const mux = {
    getSession: registered.getSession,
    capturePaneText: () => show(),
    sendInput: vi.fn(async (_id: string, input: string, options?: { admitted?: () => boolean; settled?: () => boolean; requireEmptyComposer?: boolean; stillIdle?: () => boolean }) => {
      const attempt = new TerminalInputAttempt();
      if (options?.admitted && !options.admitted()) return false;
      const press = () => {
        keys.push('\r');
        if (state.status === IDLE_STATUS && state.composer) state.composer = '';
      };
      if (input === '\r') {
        attempt.beforeEffect();
        press();
        return attempt.finish(true, true);
      }
      const text = input.replace(/\r$/, '');
      const outcome = await typeAndSubmit({
        typeText: async () => {
          attempt.beforeEffect();
          keys.push(text);
          if (state.frozen) state.unsent += text;
          else state.composer += text;
        },
        sendEnter: async () => press(),
        capture: () => show(),
        sleep: async () => {},
      }, text, CLAUDE, 'fixture', options?.requireEmptyComposer, () => (!options?.admitted || options.admitted()) && (!options?.stillIdle || options.stillIdle()));
      if (outcome === 'not-written') return writeGateTypedUnsent() ? attempt.finishTypedUnsent(true) : attempt.finish(false, true);
      return writeGateTypedUnsent() ? attempt.finishTypedUnsent(true) : attempt.finish(true, true);
    }),
  };
  const session = new Session({ id, workingDir: '/tmp', mode: 'claude' as never, useMux: true, mux: mux as never, muxSession: registered.subject });
  Object.assign(session, { _pid: 42 });
  const close = async () => {
    Object.assign(session, { ptyProcess: null, _muxSession: null });
    await session.stop(false);
  };
  /** The frozen pane catches up: every key typed meanwhile lands in the composer at once, with no separators. */
  const thaw = () => {
    state.frozen = false;
    state.composer += state.unsent;
    state.unsent = '';
  };
  return { session, state, keys, close, thaw };
}

describe('an idle-only office line', () => {
  it('is not typed into a running turn that the output stream has not marked yet', async () => {
    const s = claudeSession();
    try {
      s.state.status = BUSY_STATUS;
      const refused: Array<string | undefined> = [];
      expect(await s.session.writeViaMux(`${WAKE_LINE}\r`, { requireIdle: true, requireEmptyComposer: true, onIdleRefused: (why) => refused.push(why) })).toBe(false);
      expect([s.keys, refused]).toEqual([[], ['busy']]);
    } finally {
      await s.close();
    }
  });

  it('is not typed after an earlier one the pane has not drawn yet, and the pile it would have made is sent once it shows', async () => {
    useFakeSubmitTimers();
    const s = claudeSession();
    try {
      s.state.frozen = true;
      const unsent: string[] = [];
      const write = (line: string) => s.session.writeViaMux(`${line}\r`, {
        requireIdle: true, requireEmptyComposer: true, onTypedUnsent: () => unsent.push(line),
      });
      // The pane shows an empty composer but does not draw the keys: Enter is withheld and the line is recorded unsent.
      expect(await write(GOAL)).toBe(false);
      expect(unsent).toEqual([GOAL]);
      // Before this fix the next line was typed straight after it (the pile). Now it waits, and says why.
      const refused: Array<string | undefined> = [];
      expect(await s.session.writeViaMux(`${WAKE_LINE}\r`, { requireIdle: true, requireEmptyComposer: true, onIdleRefused: (why) => refused.push(why) })).toBe(false);
      expect([s.keys, refused]).toEqual([[GOAL], ['composer_text']]);
      // The pane catches up and shows the line: the office presses Enter for its own line, and only once the pane is idle.
      s.thaw();
      expect(s.session.resubmitStranded(WAKE_LINE)).toBe(true);
      await vi.advanceTimersByTimeAsync(2_000);
      expect(s.keys).toEqual([GOAL, '\r']);
      expect(s.state.composer).toBe('');
      await vi.advanceTimersByTimeAsync(10_000);
      // Sent and seen leave: the next line goes in and is submitted.
      expect(await write(NOTICE)).toBe(true);
      expect(s.keys).toEqual([GOAL, '\r', NOTICE, '\r']);
    } finally {
      await s.close();
    }
  });

  it('a pile of the office lines left by an older office is sent as one, a person’s words beside it are never sent', async () => {
    useFakeSubmitTimers();
    for (const [extra, pressed] of [['', true], [' and my note', false]] as const) {
      const s = claudeSession();
      try {
        const terminal = sessionTerminal(s.session);
        for (const line of [GOAL, NOTICE, NOTICE]) terminal.noteOfficeComposerText(line, false, Date.now());
        s.state.composer = `${GOAL}${NOTICE}${NOTICE}${extra}`;
        expect(s.session.resubmitStranded(NOTICE)).toBe(pressed);
        await vi.advanceTimersByTimeAsync(2_000);
        expect(s.keys).toEqual(pressed ? ['\r'] : []);
        // Mid-turn nothing is pressed either.
        s.state.status = BUSY_STATUS;
        expect(s.session.resubmitStranded(NOTICE)).toBe(false);
      } finally {
        await s.close();
      }
    }
  });
});

describe('office lines left unsent are taken up without a later write', () => {
  it('presses Enter once the idle composer shows exactly the office line, and never for a person’s words added to it', async () => {
    const owned = claudeSession();
    const draft = claudeSession('stuck-composer-2');
    const sessions = [owned, draft];
    const sweeps = sessions.map(({ session }) => vi.spyOn(session, 'resubmitStranded'));
    try {
      for (const s of sessions) {
        // Start-up: the pane does not draw the wake in time, so Enter is withheld and the line is recorded unsent.
        s.state.frozen = true;
        expect(await s.session.writeViaMux(`${WAKE_LINE}\r`, { requireIdle: true, requireEmptyComposer: true })).toBe(false);
        expect(s.keys).toEqual([WAKE_LINE]);
        s.thaw();
        s.state.status = BUSY_STATUS;
      }
      draft.state.composer += ' and my note';
      // Wait for the real native deadline and confirm it checks both busy panes.
      await vi.waitFor(() => {
        for (const sweep of sweeps) expect(sweep).toHaveReturnedWith(false);
      }, { timeout: 20_000 });
      for (const s of sessions) {
        expect(s.keys).toEqual([WAKE_LINE]);
        s.state.status = IDLE_STATUS;
      }
      const ledger = sessionTerminal(owned.session);
      await vi.waitFor(() => expect(owned.keys).toEqual([WAKE_LINE, '\r']), { timeout: 20_000 });
      // Confirmation runs on the verifier's next deadline after Enter settles.
      await vi.waitFor(() => expect(ledger.officeComposerCount(Date.now())).toBe(0), { timeout: 8_000 });
      expect(owned.state.composer).toBe('');
      expect(sweeps[1]).toHaveBeenCalledTimes(2);
      expect(sweeps[1]).toHaveLastReturnedWith(false);
      expect(draft.keys).toEqual([WAKE_LINE]);
      expect(draft.state.composer).toBe(`${WAKE_LINE} and my note`);
    } finally {
      for (const s of sessions) await s.close();
    }
  }, 55_000);
});

describe('the synthetic screens read as the captures did', () => {
  it('the wrapped pile is exactly the concatenation of the office lines', () => {
    expect(promptStillInComposer(pane(`${GOAL}${NOTICE}${NOTICE}`), `${GOAL}${NOTICE}${NOTICE}`, '❯')).toBe(true);
    expect(promptStillInComposer(pane(`${GOAL}${NOTICE}`), NOTICE, '❯')).toBeUndefined();
  });
});
