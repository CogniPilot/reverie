/** Real front dialog state, large screen transfer and cancellation of original timers. */
import { afterAll, beforeAll, expect, it } from 'vitest';
import { FrontSessionActivity } from '../../src/rust-front/session-activity.js';
import { WebServer } from '../../src/web/server.js';
import { createBehindFront } from '../helpers/front.js';
import type { TerminalLane } from '../../src/rust-front/terminals.js';

let server: WebServer | undefined;
beforeAll(async () => { server = await createBehindFront(() => new WebServer(0, false, true)); }, 60_000);
afterAll(async () => { await server?.stop(); });

it('retains large current evidence and refuses a superseded capture on the same original subject', () => {
  const owner = new FrontSessionActivity(1);
  const dialog = owner.dialogs();
  const current = dialog.beginCapture()!;
  expect(dialog.completeCapture(current, 'x'.repeat(131072) + '\nChoice\nEnter to confirm · Esc to cancel', false)).toBe(true);
  expect(dialog.footer).toContain('Enter to confirm');
  const old = dialog.beginCapture()!;
  const replacement = dialog.beginCapture()!;
  expect(dialog.completeCapture(old, 'done\n❯ ', false)).toBe(false);
  expect(dialog.footer).toContain('Enter to confirm');
  expect(dialog.completeCapture(replacement, undefined, false)).toBe(false);
  expect(dialog.footer).toContain('Enter to confirm');
  expect(dialog.noteWorking()).toBe(true);
  expect(dialog.footer).toBeNull();
});

it('cancels a stopped scan and delivers the original input timer only once', async () => {
  const lane = (server as unknown as { terminals: TerminalLane }).terminals;
  const owner = new FrontSessionActivity(1, undefined, (handle, id, delayMs) => lane.awaitSessionDialog(handle, id, delayMs));
  const dialog = owner.dialogs();
  let stoppedCalls = 0;
  const stopped = dialog.scheduleScan()!;
  stopped.listen(() => { stoppedCalls++; });
  dialog.stop();
  const capture = dialog.beginCapture()!;
  dialog.completeCapture(capture, 'Choice\nEnter to confirm · Esc to cancel', false);
  const input = dialog.scheduleAfterInput()!;
  expect(input.delayMs).toBe(1000);
  let calls = 0;
  const elapsed = new Promise<void>((resolve) => input.listen(() => { calls++; resolve(); }));
  input.listen(() => { calls++; });
  await elapsed;
  expect(calls).toBe(1);
  expect(stoppedCalls).toBe(0);
  expect(dialog.poll(input.id, false)?.capture).toBeTypeOf('number');
  expect(dialog.poll(input.id, false)).toBeNull();
  dialog.stop();
}, 10_000);

it('delivers a full scan deadline beyond the ordinary command reply timeout', async () => {
  const lane = (server as unknown as { terminals: TerminalLane }).terminals;
  const owner = new FrontSessionActivity(1, undefined, (handle, id, delayMs) => lane.awaitSessionDialog(handle, id, delayMs));
  const dialog = owner.dialogs();
  const scan = dialog.scheduleScan()!;
  expect(scan.delayMs).toBe(30_000);
  const started = performance.now();
  try {
    await new Promise<void>((resolve) => scan.listen(resolve));
    expect(performance.now() - started).toBeGreaterThan(10_000);
    expect(dialog.poll(scan.id, false)?.capture).toBeTypeOf('number');
  } finally {
    dialog.stop();
  }
}, 45_000);
