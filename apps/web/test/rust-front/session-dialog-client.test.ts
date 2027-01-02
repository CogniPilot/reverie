/** The view retains transport references; every dialog decision comes from the owner. */
import { beforeEach, expect, it, vi } from 'vitest';
import { FrontPaneDialogs } from '../../src/rust-front/session-dialogs.js';

const wire = vi.hoisted(() => ({ reply: undefined as unknown, requests: [] as unknown[] }));
vi.mock('../../src/rust-front/document-transfer.js', async (original) => ({
  ...await original<typeof import('../../src/rust-front/document-transfer.js')>(),
  documentCall: <T>(channel: unknown, request: unknown, validate?: (reply: unknown) => T): T => {
    expect(channel).toBe('sessionDialogs');
    wire.requests.push(request);
    return validate ? validate(wire.reply) : wire.reply as T;
  },
}));
beforeEach(() => { wire.requests = []; wire.reply = undefined; });

it('reads fresh footers and preserves the original UTF-16 screen supplied by the caller', () => {
  const dialog = new FrontPaneDialogs(() => 23);
  wire.reply = { kind: 'footer', units: [65, 0xd800] };
  expect(dialog.footer).toBe('A\ud800');
  wire.reply = { kind: 'footer', units: null };
  expect(dialog.footer).toBeNull();
  wire.reply = { kind: 'changed', value: false };
  expect(dialog.completeCapture(5, 'x\ud800', false)).toBe(false);
  expect(wire.requests.at(-1)).toEqual({ handle: 23, action: { kind: 'completeCapture', id: 5, screen: [120, 0xd800], working: false } });
});

it('uses the original owner deadline once and suppresses a canceled notification', async () => {
  const wait = vi.fn(async () => false);
  const dialog = new FrontPaneDialogs(() => 23, wait);
  wire.reply = { kind: 'scheduled', next: { id: 7, delayMs: 1000 } };
  const deadline = dialog.scheduleAfterInput()!;
  const listener = vi.fn();
  deadline.listen(listener);
  deadline.listen(listener);
  await Promise.resolve();
  expect(wait).toHaveBeenCalledExactlyOnceWith(23, 7, 1000);
  expect(listener).not.toHaveBeenCalled();
});

it('rejects an invalid deadline while the document result is still unaccepted', () => {
  const dialog = new FrontPaneDialogs(() => 23);
  wire.reply = { kind: 'scheduled', next: { id: 0, delayMs: 1000 } };
  expect(() => dialog.scheduleScan()).toThrow('Invalid session dialog identity');
});

it('transports an overflow sentinel without allocating the entire oversized screen again', () => {
  const dialog = new FrontPaneDialogs(() => 23);
  wire.reply = { kind: 'changed', value: false };
  dialog.completeCapture(5, 'x'.repeat(1_048_579), false);
  const request = wire.requests.at(-1) as { action: { screen: number[] } };
  expect(request.action.screen).toHaveLength(1_048_577);
});
