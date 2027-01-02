import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { FrontSessionGraph } from '../../src/rust-front/session-graph.js';
import { graphCreation } from '../../src/rust-front/session-graph-creation.js';
import { TerminalLaneFault } from '../../src/rust-front/terminal-lane-fault.js';
import { scalar } from '../../src/rust-front/wire-number.js';
import type { NativeSessionCreation } from '../../src/owner-auth/native-module.js';

const wire = vi.hoisted(() => ({ calls: [] as Record<string, unknown>[], accepted: [] as boolean[], reply: (_request: Record<string, unknown>): unknown => ({ kind: 'done' }) }));
vi.mock('../../src/rust-front/document-transfer.js', async (original) => ({
  ...await original<typeof import('../../src/rust-front/document-transfer.js')>(),
  documentCall: <T>(channel: string, request: Record<string, unknown>, validate: (reply: unknown) => T): T => {
    expect(channel).toBe('sessionGraph');
    wire.calls.push(request);
    let accepted = false;
    try { const result = validate(wire.reply(request)); accepted = true; return result; }
    finally { wire.accepted.push(accepted); }
  },
}));
beforeEach(() => { wire.calls = []; wire.accepted = []; wire.reply = () => ({ kind: 'created' }); });
afterEach(() => vi.restoreAllMocks());

function setup(): NativeSessionCreation {
  return {
    identity: { id: 'original', remote: false, workerAttachOnly: false, historyLimit: Infinity, createdAt: -0, owner: 'owner\ud800' },
    runtime: { mode: 'claude', acceptsPrompts: true },
    placement: { useMux: false, docker: false, remote: false, remoteViewer: false, resourceLaunch: false, discovered: false, dockerContinuation: false, restoredHold: false },
    tab: { name: 'name\ud800' }, conversation: { chain: [], pending: false },
  };
}

it('releases the originally known graph identity after an uncertain creation without repeating it', () => {
  const failure = new TerminalLaneFault(503, 'Synthetic lost creation reply', true);
  wire.reply = (request) => { if (request.kind === 'create') throw failure; return { kind: 'done' }; };
  expect(() => new FrontSessionGraph(setup())).toThrow(failure);
  expect(wire.calls.map((request) => request.kind)).toEqual(['create', 'release']);
  expect(wire.calls[0].handle).toBe(wire.calls[1].handle);
});

it('validates change custody and sends no caller-supplied session ID or rollback snapshot', () => {
  const graph = new FrontSessionGraph(setup());
  wire.reply = () => ({ kind: 'change', id: 0 });
  expect(() => graph.beginRuntimeChange()).toThrow('Invalid terminal document counter');
  expect(wire.accepted.at(-1)).toBe(false);
  wire.reply = () => ({ kind: 'change', id: 7 });
  const change = graph.beginRuntimeChange();
  wire.reply = () => ({ kind: 'done' });
  const recipe = { mode: 'codex' as const, acceptsPrompts: true, source: 'subscription:', environment: [], sessionId: 'other' };
  change.replaceRecipe(recipe);
  expect(wire.calls.at(-1)).toMatchObject({ kind: 'change', id: 7, request: { kind: 'replaceRecipe' } });
  expect(JSON.stringify(wire.calls.at(-1))).not.toContain('sessionId');
  wire.reply = () => ({ kind: 'changed', value: true });
  expect(change.rollback()).toBe(true);
  expect(wire.calls.at(-1)?.request).toEqual({ kind: 'rollback' });
});

it('validates a returned selection before acknowledging its custody', () => {
  const graph = new FrontSessionGraph(setup());
  wire.reply = () => ({ kind: 'selection', id: 0 });
  expect(() => graph.captureSelection()).toThrow('Invalid terminal document counter');
  expect(wire.accepted.at(-1)).toBe(false);
});

it('rejects invalid environment captures before accepting their document', () => {
  const { environment } = new FrontSessionGraph(setup());
  wire.reply = () => ({ kind: 'environment', value: { kind: 'launch', token: 0 } });
  expect(() => environment.captureLaunch('recipe')).toThrow('Invalid terminal document counter');
  wire.reply = () => ({ kind: 'environment', value: { kind: 'removals', token: 2, keys: [[65536]] } });
  expect(() => environment.captureRemovals()).toThrow('Invalid terminal UTF-16 text');
  expect(wire.accepted.slice(-2)).toEqual([false, false]);
});

it('encodes only the closed constructor fields and keeps exact UTF-16 and IEEE observations', () => {
  const config = setup();
  Object.assign(config.identity, { unrelated: 'SYNTHETIC_PRIVATE_EXTRA' });
  const encoded = graphCreation(config) as { identity: Record<string, unknown>; tab: { name: number[] } };
  expect(encoded.identity.createdAt).toEqual(scalar(-0));
  expect(encoded.identity.historyLimit).toEqual(scalar(Infinity));
  expect(encoded.tab.name.at(-1)).toBe(0xd800);
  expect(JSON.stringify(encoded)).not.toContain('SYNTHETIC_PRIVATE_EXTRA');
});
