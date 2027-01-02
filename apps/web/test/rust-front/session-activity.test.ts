/** Actual front ownership of restored activity ordering and sustained output. */
import { afterAll, beforeAll, expect, it } from 'vitest';
import { FrontSessionActivity } from '../../src/rust-front/session-activity.js';
import { WebServer } from '../../src/web/server.js';
import { createBehindFront } from '../helpers/front.js';

let server: WebServer | undefined;
beforeAll(async () => {
  server = await createBehindFront(() => new WebServer(0, false, true));
}, 60_000);
afterAll(async () => { await server?.stop(); });

it('keeps recovered ordering until explicit activity without sharing a second session clock', () => {
  const original = new FrontSessionActivity(100_000, 1_000);
  const other = new FrontSessionActivity(200_000);
  original.recordActivity(114_999, false);
  original.recordOutput(114_998);
  expect(original.observedAt).toBe(114_999);
  expect(original.publishedAt).toBe(1_000);
  expect(original.outputAt).toBe(114_998);
  original.recordActivity(114_999, true);
  expect(original.publishedAt).toBe(114_999);
  expect(other.publishedAt).toBe(200_000);
  expect(other.outputAt).toBeNull();
});

it('uses the same front subject for activity streaks and preserves non-finite observations', () => {
  const owner = new FrontSessionActivity(-0, NaN);
  expect(Object.is(owner.publishedAt, -0)).toBe(true);
  expect(owner.record(100_000)).toBe(false);
  expect(owner.record(101_000)).toBe(false);
  expect(owner.record(102_000)).toBe(true);
  expect(owner.canMarkWorking(102_000, 102_001)).toBe(true);
  expect(owner.canMarkWorking(102_000, 102_001, false)).toBe(false);
  expect(owner.canMarkWorking(102_000, 104_500, true)).toBe(false);
  owner.clear();
  expect(owner.canMarkWorking(102_000, 102_001, true)).toBe(false);
  owner.recordOutput(Infinity);
  expect(owner.outputAt).toBe(Infinity);
});
