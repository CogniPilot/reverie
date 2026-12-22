import { WAKE_LINE } from './helpers/wake-payload.js';
/**
 * A wake whose turn ended at once on a provider error is not typed again at once.
 *
 * Observed 2026-11-27: every turn of Stan's agent ended at once on "Prompt is too long · automatic compaction failed: You've
 * hit your Fable limit", and delivery typed the same wake a dozen times into that pane. The next wake now waits 2, 5, 15, then
 * 30 minutes; a turn started any other way (a /model, a /compact, the owner's input) ends the series.
 */
import { describe, expect, it } from 'vitest';
import {
  ChatroomDelivery,
  WAKE_BACKOFF_MS,
  type DeliverySession,
} from '../src/chatroom-delivery.js';
import { IDLE, PROMPT_TOO_LONG_LIMIT_ROW, WAKE_ROW, frame, incidentFrame } from './fixtures/claude-model-frames.js';

type Options = Parameters<DeliverySession['writeViaMux']>[1];
const DELIVERY_SPACING_MS = 8_000;

/** A Claude pane whose turns end as `outcome` says: at once on the incident's error, or with a tool call. */
function fixture() {
  const clock = { now: 1_000_000 };
  const pane = { screen: IDLE, outcome: 'fails' as 'fails' | 'works', turns: [] as string[][] };
  const typed: string[] = [];
  const session: DeliverySession = {
    id: 's',
    name: 'Stan',
    mode: 'claude',
    pid: 42,
    isWorking: false,
    canAcceptChatInput: () => true,
    composerProvablyIdle: () => true,
    readScreen: () => pane.screen,
    writeViaMux: async (text: string, options: Options) => {
      typed.push(text);
      options?.onOutcome?.('submitted');
      // The turn ends at once: its prompt row and what it showed are on screen by the next poll.
      pane.turns.push(
        pane.outcome === 'fails' ? [WAKE_ROW, PROMPT_TOO_LONG_LIMIT_ROW] : [WAKE_ROW, '● Bash(reverie agent chat read)']
      );
      pane.screen = frame(pane.turns.flat());
      return true;
    },
  };
  const delivery = new ChatroomDelivery({ getSession: () => session, now: () => clock.now });
  let n = 0;
  const send = () =>
    delivery.enqueue('s', { id: 'office', name: 'office' }, `@Stan message ${++n}`, { messageId: `m-${n}` });
  /** One delivery attempt after `ms` (at least the spacing between two lines). */
  const poll = async (ms = DELIVERY_SPACING_MS) => {
    clock.now += ms;
    return delivery.flush('s');
  };
  const wakes = () => typed.filter((text) => text === `${WAKE_LINE}\r`).length;
  return { delivery, pane, clock, send, poll, wakes };
}

describe('a wake whose turn failed at once', () => {
  it('waits 2, 5, 15, then 30 minutes before the next wake, and says why', async () => {
    const f = fixture();
    f.send();
    expect(await f.poll()).toBe(true);
    let expected = 1;
    for (const delay of [...WAKE_BACKOFF_MS, WAKE_BACKOFF_MS.at(-1)!]) {
      f.send();
      // Polled every few seconds for the whole delay: nothing is typed.
      expect(await f.poll()).toBe(false);
      expect(f.delivery.waitingFor('s')?.reason).toBe('provider_error');
      expect(await f.poll(delay - DELIVERY_SPACING_MS)).toBe(false);
      expect(f.wakes()).toBe(expected);
      expect(await f.poll()).toBe(true);
      expect(f.wakes()).toBe(++expected);
    }
  });

  it('is not held back after a turn that worked', async () => {
    const f = fixture();
    f.pane.outcome = 'works';
    f.send();
    expect(await f.poll()).toBe(true);
    f.send();
    expect(await f.poll()).toBe(true);
    expect(f.wakes()).toBe(2);
  });

  for (const [what, rows] of [
    ['a model switch', ['❯ /model claude-opus-5-5', '  ⎿  Set model to Opus 5.5']],
    ['a /compact', ['❯ /compact', '  ⎿  Compacted (ctrl+o to see full summary)']],
    ['the owner’s own input', ['❯ please read the room and carry on', PROMPT_TOO_LONG_LIMIT_ROW]],
  ] as const) {
    it(`starts again after ${what}`, async () => {
      const f = fixture();
      f.send();
      await f.poll();
      f.send();
      await f.poll();
      await f.poll(WAKE_BACKOFF_MS[0]!);
      expect(f.wakes()).toBe(2);
      // Two failures in a row: the next wake would wait five minutes.
      f.send();
      expect(await f.poll()).toBe(false);
      f.pane.turns.push([...rows]);
      f.pane.screen = frame(f.pane.turns.flat());
      expect(await f.poll()).toBe(true);
      expect(f.wakes()).toBe(3);
      // The series starts again: the wake that just failed waits the first step only.
      f.send();
      expect(await f.poll()).toBe(false);
      expect(await f.poll(WAKE_BACKOFF_MS[0]!)).toBe(true);
    });
  }

  it('reads the pane of the incident, as delivery found it after the office restarted, as one failure', async () => {
    const f = fixture();
    f.pane.screen = incidentFrame();
    f.pane.turns = Array.from({ length: 12 }, () => [WAKE_ROW, PROMPT_TOO_LONG_LIMIT_ROW]);
    f.send();
    expect(await f.poll()).toBe(false);
    expect(await f.poll(WAKE_BACKOFF_MS[0]!)).toBe(true);
    expect(f.wakes()).toBe(1);
  });

  it('never waits for a pane it cannot read', async () => {
    const f = fixture();
    f.send();
    await f.poll();
    f.pane.screen = null as unknown as string;
    f.send();
    expect(await f.poll()).toBe(true);
  });
});
