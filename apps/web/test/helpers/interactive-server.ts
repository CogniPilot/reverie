import { afterAll, vi } from 'vitest';
import { WebServer } from '../../src/web/server.js';
import { createBehindFront } from './front.js';
import { installFixtureClis } from './fixture-claude.js';

// Discovery is inert under Vitest. Only the private binaries run on the real terminal lanes.
const fixture = installFixtureClis('claude', 'codex', 'opencode');
afterAll(fixture.restore);
vi.mock('../../src/utils/cli-resolver.js', async (original) => ({
  ...(await original<typeof import('../../src/utils/cli-resolver.js')>()),
  isCliAvailable: () => true,
  resolveCliBinDir: () => fixture.bin,
  missingCliMessage: () => null,
}));

export function startInteractiveServer() {
  return createBehindFront(() => new WebServer(0, false, true));
}
