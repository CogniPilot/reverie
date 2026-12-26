import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { nativeOffice, type NativeCapacityRetry } from '../src/owner-auth/native-module.js';
import { bindCapacityTestClock } from './helpers/capacity-clock.js';

type CapacityRetryEvent =
  | { kind: 'scheduled'; attempt: number; delayMs: number; line: string }
  | { kind: 'retried'; attempt: number }
  | { kind: 'gave-up'; attempts: number; line: string };

function capacityStallLine(screen: string | null, glyph: string): string | null {
  return nativeOffice().officeCapacityStallLine(screen ?? undefined, glyph) ?? null;
}

// Rows as `capture-pane -p -e` returned them from codex-cli 0.163.0 after a mock `server_is_overloaded`; synthetic text only.
const ESC = '\u001b';
const ECHO = (text: string) => `${ESC}[1;2m› ${ESC}[0m${text}`;
const ERROR = `${ESC}[38;5;1m■ Selected model is at capacity. Please try a different model.${ESC}[39m`;
const COMPOSER = `${ESC}[1m›${ESC}[0m ${ESC}[2mAsk Codex to do anything${ESC}[0m`;
const FOOTER = `  ${ESC}[38;2;246;226;183mmock-model default${ESC}[39m · ${ESC}[38;2;171;223;167m/owned/fixture${ESC}[39m`;
const STALLED = `${ECHO('do work')}\n\n${ERROR}\n\n${COMPOSER}\n\n${FOOTER}`;
const ANSWERED = `${ECHO('continue')}\n\n${ESC}[2m• ${ESC}[0mmock answer\n\n${COMPOSER}\n\n${FOOTER}`;

afterEach(() => vi.useRealTimers());

describe('capacityStallLine', () => {
  it('finds the capacity error that ended the last turn', () => {
    expect(capacityStallLine(STALLED, '›')).toBe('■ Selected model is at capacity. Please try a different model.');
  });
  it('ignores an answer, a quoted message, older errors, a draft and other CLIs', () => {
    expect(capacityStallLine(ANSWERED, '›')).toBeNull();
    // An agent quoting the message sits under its bullet, indented.
    const quoted = `${ECHO('why')}\n\n• The pane said:\n  ■ Selected model is at capacity.\n\n${COMPOSER}\n\n${FOOTER}`;
    expect(capacityStallLine(quoted, '›')).toBeNull();
    expect(capacityStallLine(`${ERROR}\n\n${ANSWERED}`, '›')).toBeNull();
    expect(capacityStallLine(STALLED.replace(COMPOSER, `${ESC}[1m›${ESC}[0m user draft`), '›')).toBeNull();
    expect(capacityStallLine(STALLED, '❯')).toBeNull();
    expect(capacityStallLine(null, '›')).toBeNull();
  });
});

describe('CapacityRetry', () => {
  let restoreClock: () => void;
  beforeEach(() => { restoreClock = bindCapacityTestClock(); });
  afterEach(() => { restoreClock(); });

  function harness(start = STALLED) {
    const state = { screen: start as string | null, working: false, stopped: false, sent: [] as string[], events: [] as CapacityRetryEvent[] };
    const policy = new (nativeOffice().OfficeCapacityRetry)([1_000, 2_000]);
    const observe = (firing: boolean, timer?: number) => {
      const { stopped, working, screen } = state;
      const canRead = policy.canObserve(stopped, working, firing, timer);
      return { stopped, working, glyph: canRead ? '›' : '', screen: canRead ? screen ?? undefined : undefined };
    };
    const fire = (timer: number) => {
      const attempt = policy.fire(observe(true, timer), timer);
      if (!attempt || !policy.attemptCurrent(attempt.id)) return;
      state.sent.push(attempt.prompt);
      if (policy.finishAttempt(attempt.id, true)?.retried) {
        state.events.push({ kind: 'retried', attempt: attempt.attempt });
      }
    };
    const check = (timer?: number) => {
      const outcome = policy.check(observe(false, timer), timer);
      if (!outcome) return;
      const { line, attempt, deadline } = outcome;
      if (deadline) {
        state.events.push({ kind: 'scheduled', attempt, line, delayMs: deadline.delayMs });
        const { id } = deadline;
        deadline.listen(() => fire(id));
      } else {
        state.events.push({ kind: 'gave-up', attempts: attempt, line });
      }
    };
    return {
      state, retry: {
        check,
        pause: () => {
          const hold = policy.pause();
          return () => { if (policy.release(hold)) check(); };
        },
        noteOutput: (text: string) => {
          const deadline = policy.noteOutput(text);
          if (deadline) {
            const { id } = deadline;
            deadline.listen(() => check(id));
          }
        },
        destroy: () => policy.destroy(),
      },
    };
  }

  it('types continue after the backoff, backs off again on a repeat and gives up after the last delay', async () => {
    vi.useFakeTimers();
    const { state, retry } = harness();
    retry.check();
    await vi.advanceTimersByTimeAsync(999);
    expect(state.sent).toEqual([]);
    await vi.advanceTimersByTimeAsync(1);
    expect(state.sent).toEqual(['continue']);
    retry.check(); // the retried turn failed the same way
    await vi.advanceTimersByTimeAsync(2_000);
    expect(state.sent).toHaveLength(2);
    retry.check();
    retry.check();
    await vi.advanceTimersByTimeAsync(60_000);
    expect(state.sent).toHaveLength(2);
    expect(state.events.map((e) => e.kind)).toEqual(['scheduled', 'retried', 'scheduled', 'retried', 'gave-up']);
    retry.destroy();
  });

  it('starts afresh once a turn ends normally', async () => {
    vi.useFakeTimers();
    const { state, retry } = harness();
    retry.check();
    await vi.advanceTimersByTimeAsync(1_000);
    state.screen = ANSWERED;
    retry.check();
    state.screen = STALLED;
    retry.check();
    await vi.advanceTimersByTimeAsync(1_000);
    expect(state.sent).toHaveLength(2);
    retry.destroy();
  });

  it('never types when the session is busy, stopped, edited or no longer stalled at fire time', async () => {
    vi.useFakeTimers();
    for (const change of [
      (s: { working: boolean }) => { s.working = true; },
      (s: { stopped: boolean }) => { s.stopped = true; },
      (s: { screen: string | null }) => { s.screen = STALLED.replace(COMPOSER, `${ESC}[1m›${ESC}[0m typed by a person`); },
      (s: { screen: string | null }) => { s.screen = ANSWERED; },
    ]) {
      const { state, retry } = harness();
      retry.check();
      change(state);
      await vi.advanceTimersByTimeAsync(5_000);
      expect(state.sent).toEqual([]);
      retry.destroy();
    }
  });

  it('neither schedules nor types while paused, and resumes after release', async () => {
    vi.useFakeTimers();
    const { state, retry } = harness();
    const release = retry.pause();
    retry.check();
    await vi.advanceTimersByTimeAsync(5_000);
    expect(state.events).toEqual([]);
    release();
    release(); // idempotent
    retry.check();
    const late = retry.pause(); // a move starts after scheduling: the try is skipped, not spent
    await vi.advanceTimersByTimeAsync(1_000);
    expect(state.sent).toEqual([]);
    late(); // releasing re-arms by itself, without waiting for another turn end
    await vi.advanceTimersByTimeAsync(1_000);
    expect(state.sent).toEqual(['continue']);
    retry.destroy();
  });

  it('looks at the screen after capacity output, and only then', async () => {
    vi.useFakeTimers();
    const { state, retry } = harness();
    retry.noteOutput('ordinary output');
    await vi.advanceTimersByTimeAsync(10_000);
    expect(state.events).toEqual([]);
    retry.noteOutput('■ Selected model is at capacity.');
    await vi.advanceTimersByTimeAsync(3_000);
    expect(state.events.map((e) => e.kind)).toEqual(['scheduled']);
    retry.destroy();
  });

  it('refuses stale deadline and write identities even after a move releases its hold', () => {
    const policy: NativeCapacityRetry = new (nativeOffice().OfficeCapacityRetry)([1_000, 2_000]);
    const observation = { stopped: false, working: false, screen: STALLED, glyph: '›' };
    const check = policy.noteOutput(ERROR)!;
    const deadline = policy.check(observation, check.id)!.deadline!;
    expect(policy.check(observation, check.id)).toBeNull();
    expect(policy.fire(observation, check.id)).toBeNull();
    const attempt = policy.fire(observation, deadline.id)!;
    expect(policy.attemptCurrent(attempt.id)).toBe(true);
    expect(policy.fire(observation, deadline.id)).toBeNull();
    expect(policy.release(policy.pause())).toBe(true);
    expect(policy.attemptCurrent(attempt.id)).toBe(false);
    expect(policy.finishAttempt(attempt.id, false)).toEqual({ retried: false, recheck: true });
    const next = policy.check(observation)!.deadline!;
    policy.destroy();
    expect(policy.fire(observation, next.id)).toBeNull();
    expect(policy.finishAttempt(attempt.id, true)).toBeNull();
  });
});
