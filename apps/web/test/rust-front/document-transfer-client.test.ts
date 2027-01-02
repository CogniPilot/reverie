import { afterEach, expect, it, vi } from 'vitest';
import { documentCall, documentCallAsync, units } from '../../src/rust-front/document-transfer.js';
import { TerminalLaneFault } from '../../src/rust-front/terminal-lane-fault.js';
import { terminalReads } from '../../src/rust-front/terminal-reads.js';

afterEach(() => vi.restoreAllMocks());
function peer(interrupted = false) {
  const writes: number[] = [];
  const reply = units(JSON.stringify({ text: '😀'.repeat(3000) + '\ud800' }));
  const seen: Record<string, unknown>[] = [];
  let committed = false;
  const send = (request: Record<string, unknown>) => {
    seen.push(request);
    const kind = request.kind;
    let outcome: unknown;
    if (kind === 'begin') outcome = { kind: 'upload', handle: 7 };
    else if (kind === 'append') {
      expect(request.offset).toBe(writes.length);
      const part = request.units as number[];
      expect(part.length).toBeLessThanOrEqual(4096);
      writes.push(...part);
      outcome = { kind: 'appended', units: writes.length };
    } else if (kind === 'commit' || kind === 'inspect') {
      if (kind === 'commit') { expect(committed).toBe(false); committed = true; }
      else expect(committed).toBe(true);
      if (kind === 'commit' && interrupted) throw new TerminalLaneFault(503, 'Synthetic lost commit reply', true);
      outcome = { kind: 'download', handle: 7, units: reply.length };
    } else if (kind === 'part') outcome = { kind: 'part', units: reply.slice(request.offset as number, (request.offset as number) + 4096) };
    else if (kind === 'release') outcome = { kind: 'released' };
    else throw new Error('Unexpected document step');
    return { sessionPane: { outcome } };
  };
  return { seen, writes, send };
}

it.each(['synchronous', 'asynchronous'] as const)('uses the same complete-document custody on the %s lane', async (mode) => {
  const owner = peer(true);
  const request = { input: '😀'.repeat(3000) + '\ud800' };
  let reply: unknown;
  if (mode === 'synchronous') {
    vi.spyOn(terminalReads(), 'request').mockImplementation((op) => owner.send((op as { sessionPane: { request: Record<string, unknown> } }).sessionPane.request));
    reply = documentCall('sessionPane', request);
  } else reply = await documentCallAsync('sessionPane', request, async (step) => owner.send(step));
  expect(reply).toEqual({ text: request.input });
  expect(JSON.parse(String.fromCharCode(...owner.writes))).toEqual(request);
  expect(owner.seen.filter((step) => step.kind === 'commit')).toHaveLength(1);
  expect(owner.seen.filter((step) => step.kind === 'inspect')).toHaveLength(1);
  expect(owner.seen.at(-1)).toEqual({ kind: 'release', handle: 7, accepted: true });
});

it('releases an unreadable asynchronous result without accepting it or repeating commit', async () => {
  const owner = peer();
  await expect(documentCallAsync('sessionPane', { input: 'one write' }, async (step) => owner.send(step), () => { throw new Error('Synthetic invalid result'); }))
    .rejects.toThrow('Synthetic invalid result');
  expect(owner.seen.filter((step) => step.kind === 'commit')).toHaveLength(1);
  expect(owner.seen.at(-1)).toEqual({ kind: 'release', handle: 7, accepted: false });
});
