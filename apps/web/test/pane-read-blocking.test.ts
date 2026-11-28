/**
 * Pane reads on the chat delivery and supervisor paths must not hold the event loop. Each synchronous `tmux
 * capture-pane` (5 s time limit) stops the whole office until tmux answers, and on a busy box that took over a
 * second: 4,462 stalls over 1 s in seven days. The reads that only watch a pane now run off the event loop; the read
 * that decides whether a key is sent stays synchronous, so nothing runs between it and the key.
 *
 * Measured here with a pane whose synchronous read holds the loop for READ_MS and whose asynchronous read takes as
 * long without holding it. Blocked time is what the gaps of more than STALL_MS between ticks of a 5 ms timer add up to.
 */
import { describe, expect, it } from 'vitest';
import { submitAndConfirm, type SubmitSettleIo } from '../src/submit-settle.js';
import { ChatroomDelivery, type DeliverySession } from '../src/chatroom-delivery.js';

const READ_MS = 40;
const STALL_MS = 25;

/** Hold the event loop, as a synchronous child process does. */
function block(ms: number): void {
  const end = performance.now() + ms;
  while (performance.now() < end) {
    /* busy */
  }
}
const later = <T>(value: T) => new Promise<T>((resolve) => setTimeout(() => resolve(value), READ_MS));

/** How long, in all, the event loop was held in stalls of more than STALL_MS while `work` ran. */
async function blocked(work: () => Promise<unknown>): Promise<number> {
  let last = performance.now();
  let total = 0;
  const gap = () => {
    const now = performance.now();
    if (now - last > STALL_MS) total += now - last;
    last = now;
  };
  const timer = setInterval(gap, 5);
  try {
    await work();
  } finally {
    clearInterval(timer);
  }
  return total;
}

const CODEX = { glyph: '›', workingLine: '[Ee]sc to interrupt' };
const typed = '• earlier answer\n\n› please check the build\n\nGPT-6.1-Sol high · /owned/fixture';
const working =
  '• earlier answer\n\n› please check the build\n\n• Working (2s • esc to interrupt)\n\n› \n\nGPT-6.1-Sol high · /owned/fixture';

describe('pane reads and the event loop', () => {
  it('watches for the turn after Enter without holding the loop; only the read before the key does', async () => {
    const run = async (asynchronous: boolean) => {
      let enters = 0;
      let reads = 0;
      // The turn shows on the sixth read after Enter.
      const screen = () => (enters > 0 && ++reads >= 6 ? working : typed);
      const io: SubmitSettleIo = {
        sendEnter: async () => void enters++,
        capture: () => {
          block(READ_MS);
          return screen();
        },
        ...(asynchronous ? { captureAsync: () => later(screen()) } : {}),
        sleep: (ms) => new Promise((resolve) => setTimeout(resolve, ms)),
      };
      let outcome: unknown;
      const ms = await blocked(async () => {
        outcome = await submitAndConfirm(io, 'please check the build', CODEX);
      });
      return { outcome, ms };
    };
    const before = await run(false);
    const after = await run(true);
    expect(before.outcome).toBe('started');
    expect(after.outcome).toBe('started');
    // Before: the read before Enter and the six polls after it held the loop. After: only the read before Enter.
    expect(before.ms).toBeGreaterThanOrEqual(6 * READ_MS);
    expect(after.ms).toBeLessThan(2 * READ_MS);
  }, 20_000);

  it('polls a member whose composer is not empty without holding the loop', async () => {
    const run = async (asynchronous: boolean) => {
      const session: DeliverySession = {
        id: 's',
        name: 'Agent',
        mode: 'claude',
        pid: 42,
        isWorking: false,
        // A composer with someone's draft in it: chat input is closed and every poll looks again.
        canAcceptChatInput: (screen?: string | null) => {
          if (screen === undefined) block(READ_MS);
          return false;
        },
        ...(asynchronous ? { readScreenStyledAsync: () => later('❯ a draft') } : {}),
        writeViaMux: async () => true,
      };
      const delivery = new ChatroomDelivery({ getSession: () => session });
      delivery.enqueue('s', { id: 'office', name: 'office' }, '@Agent please check the build', { messageId: 'm-1' });
      const ms = await blocked(async () => {
        // Polls come from a timer, as DELIVERY_POLL_MS does, with the loop free between them.
        for (let poll = 0; poll < 5; poll++) {
          expect(await delivery.flush('s')).toBe(false);
          await new Promise((resolve) => setTimeout(resolve, 20));
        }
      });
      expect(delivery.waitingFor('s')?.reason).toBe('input_closed');
      return ms;
    };
    // Before: every poll read the pane on the loop. After: none of them did.
    expect(await run(false)).toBeGreaterThanOrEqual(5 * READ_MS);
    expect(await run(true)).toBeLessThan(READ_MS);
  }, 20_000);
});
