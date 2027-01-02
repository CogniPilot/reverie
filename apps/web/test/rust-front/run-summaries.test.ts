/** Real front ownership, including documents larger than a terminal-lane frame. */
import { afterAll, beforeAll, expect, it } from 'vitest';
import { FrontRunSummaries } from '../../src/rust-front/run-summaries.js';
import { WebServer } from '../../src/web/server.js';
import { createBehindFront } from '../helpers/front.js';

let server: WebServer | undefined;
beforeAll(async () => {
  server = await createBehindFront(() => new WebServer(0, false, true));
}, 60_000);
afterAll(async () => {
  await server?.stop();
});

it('preserves large UTF-16 payloads, registry order and the original run after replacement', () => {
  const registry = new FrontRunSummaries();
  const original = registry.open('session', 'Original\ud800', 0, false);
  const payload = 'x'.repeat(4095) + '🧪' + 'x'.repeat(131072);
  original.recordHook('synthetic', undefined, JSON.stringify({ payload }), 1);
  registry.open('other', 'Other', 2, false);
  const replacement = registry.open('session', 'Replacement', 3, true);
  original.recordError('retained-original', undefined, 4);
  expect(registry.ids()).toEqual(['session', 'other']);
  const json = original.summaryJson(5);
  expect(Buffer.byteLength(json)).toBeGreaterThan(65536);
  const summary = JSON.parse(json);
  expect(summary.sessionName).toBe('Original\ud800');
  expect(summary.events[0].metadata.payload).toBe(payload);
  expect(summary.events).toHaveLength(2);
  expect(JSON.parse(replacement.summaryJson(5)).events).toEqual([]);
  registry.clear();
  expect(registry.size).toBe(0);
  expect(JSON.parse(original.summaryJson(6)).events).toHaveLength(2);
  expect(JSON.parse(replacement.summaryJson(6)).sessionName).toBe('Replacement');
});

it('keeps separate registries and non-finite observations on the same original owner', () => {
  const first = new FrontRunSummaries();
  const second = new FrontRunSummaries();
  const run = first.open('shared-name', 'First', 0, false);
  expect(second.get('shared-name')).toBeUndefined();
  run.recordTokens(NaN, Infinity, -0);
  expect(JSON.parse(run.summaryJson(1)).stats.totalTokensUsed).toBeNull();
  expect(first.get('shared-name')?.summaryJson(1)).toBe(run.summaryJson(1));
  first.finish('shared-name', 2);
  expect(first.get('shared-name')).toBeUndefined();
  expect(JSON.parse(run.summaryJson(3)).events[0].type).toBe('session_stopped');
});
