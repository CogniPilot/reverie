/** A real Rust GET must never create, repair or overwrite the settings file. */
import { afterEach, beforeEach, describe, expect, it } from 'vitest';
import { chmodSync, existsSync, mkdirSync, readFileSync, rmSync, statSync, writeFileSync } from 'node:fs';
import { dirname } from 'node:path';
import { trustedFixtureOwner } from '../helpers/trusted-owner-fixture.js';
import { createRouteTestHarness, type RouteTestHarness } from './_route-test-utils.js';
import { registerSystemRoutes } from '../../src/web/routes/system-routes.js';
import { SETTINGS_PATH } from '../../src/web/route-helpers.js';

describe('GET /api/settings never writes settings.json', () => {
  let harness: RouteTestHarness;
  beforeEach(async () => {
    mkdirSync(dirname(SETTINGS_PATH), { recursive: true });
    harness = await createRouteTestHarness((app, ctx) => registerSystemRoutes(app, ctx, trustedFixtureOwner));
  });
  afterEach(async () => {
    await harness.app.close();
    rmSync(SETTINGS_PATH, { force: true });
  });

  it.each([
    ['unrelated', '{"someOtherSetting":true}', { someOtherSetting: true }],
    ['settings without plan usage', '{"subagentTrackingEnabled":true,"showSystemStats":false}', { subagentTrackingEnabled: true, showSystemStats: false }],
    ['missing', undefined, {}],
    ['unreadable', '{"private":true}', {}],
    ['malformed', '{"showPlanUsageLimits":tru', {}],
    ['explicit true', '{"showPlanUsageLimits":true}', { showPlanUsageLimits: true }],
    ['explicit false', '{"showPlanUsageLimits":false}', { showPlanUsageLimits: false }],
    ['explicit false with unrelated settings', '{"subagentTrackingEnabled":true,"showPlanUsageLimits":false}', { subagentTrackingEnabled: true, showPlanUsageLimits: false }],
  ] as const)('preserves the %s case', async (kind, text, expected) => {
    if (text) writeFileSync(SETTINGS_PATH, text, { mode: 0o600, flag: 'wx' });
    if (kind === 'unreadable') chmodSync(SETTINGS_PATH, 0o000);
    const before = text && statSync(SETTINGS_PATH);
    const res = await harness.app.inject('/api/settings');
    expect(res.statusCode).toBe(200);
    expect(res.json()).toEqual({ success: true, data: expected });
    if (!before) return expect(existsSync(SETTINGS_PATH)).toBe(false);
    expect(statSync(SETTINGS_PATH)).toMatchObject({ ino: before.ino, mtimeMs: before.mtimeMs, mode: before.mode });
    if (kind === 'unreadable') chmodSync(SETTINGS_PATH, 0o600);
    expect(readFileSync(SETTINGS_PATH, 'utf8')).toBe(text);
  });
});
