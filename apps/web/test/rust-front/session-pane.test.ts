/** Actual front pane state and shared probe delivery, including stale-result retirement. */
import { afterAll, beforeAll, expect, it } from 'vitest';
import { FrontSessionActivity } from '../../src/rust-front/session-activity.js';
import type { AsyncDocumentWire } from '../../src/rust-front/document-transfer.js';
import type { ProbeResult, TerminalLane } from '../../src/rust-front/terminals.js';
import { WebServer } from '../../src/web/server.js';
import { createBehindFront } from '../helpers/front.js';

let server: WebServer | undefined;
beforeAll(async () => { server = await createBehindFront(() => new WebServer(0, false, true)); }, 60_000);
afterAll(async () => { await server?.stop(); });
function owner(document?: AsyncDocumentWire) {
  const lane = (server as unknown as { terminals: TerminalLane }).terminals;
  return new FrontSessionActivity(1, undefined, undefined, {
    document: document ?? ((request) => lane.sessionPaneDocument(request)),
    deadline: (handle, id, delayMs) => lane.awaitSessionPaneDeadline(handle, id, delayMs),
    probe: (handle, id) => lane.awaitSessionProbe(handle, id),
  });
}

it('shares the original false verdict and retains one stable client view', async () => {
  const subject = owner(), pane = subject.pane();
  expect(subject.pane()).toBe(pane);
  const probe = pane.beginProbe(100)!;
  const first = pane.shareProbe(probe)!;
  const joined = pane.joinProbe()!;
  expect(first).not.toBe(joined);
  expect(pane.completeProbe(probe, false, 'watching')).toBe(true);
  pane.resolveProbe(probe, true, false);
  expect(await first).toBe(false);
  expect(await joined).toBe(false);
  expect(pane.probeInFlight).toBe(false);
  expect(pane.watching).toBe('watching');
  expect(pane.probeWorking).toBe(false);
});

it('delivers the first original local Error to every joined caller', async () => {
  const pane = owner().pane(), probe = pane.beginProbe(100)!;
  const first = pane.shareProbe(probe)!;
  const joined = pane.joinProbe()!;
  const observed = Promise.all([first.catch((error: unknown) => error), joined.catch((error: unknown) => error)]);
  const original = new Error('Synthetic original probe failure');
  pane.rejectProbe(probe, original);
  pane.rejectProbe(probe, new Error('Synthetic late rejection'));
  const results = await observed;
  expect(results[0]).toBe(original);
  expect(results[1]).toBe(original);
});

it('keeps an original probe available after an unconfirmed asynchronous read failure', async () => {
  const lane = (server as unknown as { terminals: TerminalLane }).terminals;
  const failure = new Error('Synthetic interrupted probe read');
  let interrupted = true;
  const pane = new FrontSessionActivity(1, undefined, undefined, {
    deadline: (handle, id, delayMs) => lane.awaitSessionPaneDeadline(handle, id, delayMs),
    probe: (handle, id): Promise<ProbeResult> => {
      if (interrupted) { interrupted = false; return Promise.reject(failure); }
      return lane.awaitSessionProbe(handle, id);
    },
  }).pane();
  const probe = pane.beginProbe(100)!;
  expect(await pane.shareProbe(probe)!.catch((error: unknown) => error)).toBe(failure);
  expect(pane.probeInFlight).toBe(true);
  const recovered = pane.joinProbe();
  expect(recovered).not.toBeNull();
  expect(pane.completeProbe(probe, false, 'recovered')).toBe(true);
  pane.resolveProbe(probe, true, false);
  expect(await recovered).toBe(false);
  expect(pane.probeInFlight).toBe(false);
  expect(pane.probeWorking).toBe(false);
  expect(pane.watching).toBe('recovered');
  const next = pane.beginProbe(5000)!;
  const changed = pane.shareProbe(next)!;
  expect(pane.completeProbe(next, true, 'recovered')).toBe(false);
  pane.resolveProbe(next, true, true);
  expect(await changed).toBe(true);
  expect(pane.probeWorking).toBe(true);
});

it('retiring a discarded probe reply cannot settle its replacement', async () => {
  const pane = owner().pane(), original = pane.beginProbe(100)!;
  const oldReply = pane.shareProbe(original)!;
  pane.discardReads();
  const replacement = pane.beginProbe(100)!;
  const reply = pane.shareProbe(replacement)!;
  expect(await oldReply).toBeUndefined();
  expect(pane.probeInFlight).toBe(true);
  expect(pane.completeProbe(original, true, 'stale')).toBeNull();
  pane.resolveProbe(original, true, true);
  expect(pane.probeInFlight).toBe(true);
  pane.resolveProbe(replacement, true, undefined);
  expect(await reply).toBeNull();
  expect(pane.watching).toBeNull();
});

it('uses native idle evidence and suppresses a discarded timer callback', async () => {
  const pane = owner().pane();
  pane.noteWorking();
  const deadline = pane.composerSeen()!;
  await new Promise<void>((resolve) => deadline.listen(resolve));
  expect(pane.elapsed(deadline.id, 0, 3000)?.action).toBe('read');
  expect(pane.observed(deadline.id, true, false, 0, 3000, false)?.action).toBe('announce-idle');
  pane.noteIdle();
  const stopped = pane.composerSeen()!;
  let called = false;
  stopped.listen(() => { called = true; });
  pane.discardReads();
  expect(pane.elapsed(stopped.id, 0, 10000)).toBeNull();
  await new Promise((resolve) => setTimeout(resolve, 20));
  expect(called).toBe(false);
}, 10_000);

it('retains composer drafts in the front across complete input writes and bounded document frames', async () => {
  const original = owner().submitted(), other = owner().submitted();
  expect(await original.feed('first \x1b[')).toEqual([]);
  expect(await original.feed('200~line\r')).toEqual([]);
  expect(await other.feed('separate\r')).toEqual(['separate']);
  expect(await original.feed('two\x1b[201~\r')).toEqual(['first line two']);
  expect(await original.feed('\r')).toEqual([]);
  const long = '😀'.repeat(3000) + '\ud800';
  expect(await original.feed(long)).toEqual([]);
  expect(await original.feed('\r')).toEqual([long]);
  expect(await original.feed('recalled\x1b[A fragment\r')).toEqual([]);
  expect(await original.feed('fresh\r')).toEqual(['fresh']);
});

it('discards an uncertain draft after an interrupted optional observation and then tracks fresh input', async () => {
  const lane = (server as unknown as { terminals: TerminalLane }).terminals;
  let interrupt = false;
  const tracker = owner(async (request) => {
    if (interrupt) { interrupt = false; throw new Error('Synthetic optional observation interruption'); }
    return lane.sessionPaneDocument(request);
  }).submitted();
  expect(await tracker.feed('original draft')).toEqual([]);
  interrupt = true;
  expect(await tracker.feed('missing write')).toEqual([]);
  expect(await tracker.feed('unrelated fragment\r')).toEqual([]);
  expect(await tracker.feed('fresh prompt\r')).toEqual(['fresh prompt']);
});
