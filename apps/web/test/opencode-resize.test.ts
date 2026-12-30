/**
 * OpenCode session UI tests
 *
 * Tests OpenCode-specific UI behavior:
 * - Initial terminal resize (not stuck at 120x40)
 * - Close modal shows "Kill Tmux & OpenCode" (not "Claude Code")
 * - needsRefresh handler sends resize
 *
 * Port: ephemeral
 *
 * Run: npx vitest run test/opencode-resize.test.ts
 */

import { describe, it, expect, beforeAll, beforeEach, afterEach, afterAll } from 'vitest';
import { chromium, type Browser, type Page } from 'playwright';
import { startInteractiveServer } from './helpers/interactive-server.js';
import {
  closeTerminalSession,
  createTerminalSession,
  openDebugShell,
  openDebugTerminal,
  terminalChromiumOptions,
} from './helpers/terminal-chromium.js';

let baseUrl: string;

let server: Awaited<ReturnType<typeof startInteractiveServer>>;
let browser: Browser;

let page: Page;
let created: string | undefined;

beforeEach(async () => {
  page = await browser.newPage({ viewport: { width: 1280, height: 800 } });
});

afterEach(async () => {
  try {
    if (created) await closeTerminalSession(page, created);
  } finally {
    created = undefined;
    await page?.close();
  }
});

async function createSession(name: string, mode: 'opencode' | 'claude'): Promise<string> {
  created = await createTerminalSession(page, name, mode);
  return created;
}

async function selectSession(sessionId: string): Promise<void> {
  await page.evaluate(async (sid) => {
    const { app } = window as unknown as { app: { selectSession(id: string): Promise<void> } };
    await app.selectSession(sid);
  }, sessionId);
}

beforeAll(async () => {
  server = await startInteractiveServer();
  baseUrl = `http://localhost:${server.boundPort}`;
  browser = await chromium.launch(terminalChromiumOptions());
}, 30_000);

afterAll(async () => {
  await browser?.close();
  await server?.stop();
}, 30_000);

describe('OpenCode session initial resize', () => {
  it('selectSession is not bypassed when the shared launcher sets activeSessionId', async () => {
    // This test verifies at the code level that the OpenCode launch path does
    // NOT pre-set activeSessionId before calling selectSession. If it did,
    // selectSession would early-return and skip sendResize.
    //
    // PR B2 consolidated runOpenCode() (and 7 siblings) into one shared
    // _runCliMode(mode) — runOpenCode is now a one-line wrapper
    // (`return this._runCliMode('opencode')`), so inspecting ITS source would
    // never see the real launch logic and this check would pass vacuously
    // regardless of what _runCliMode actually does. Inspect _runCliMode itself.
    await openDebugTerminal(page, baseUrl);

    const { selectIdx, assignIdx } = await page.evaluate(() => {
      const app = (window as unknown as { app: { _runCliMode: { toString: () => string } } }).app;
      const source = app._runCliMode.toString();

      // The launcher hands the FIRST created session to selectSession
      // (`_launchQuickStartInstances()` returns `firstSessionId`). An earlier
      // version of this check looked for `this.selectSession(data.sessionId)`,
      // a string that exists nowhere in session-ui.js, so both lookups came
      // back -1 and the assertion could never fail. Hence the anti-vacuity
      // check below: the select call itself must be found.
      const selectIdx = source.indexOf('this.selectSession(firstSessionId)');
      // ANY assignment to activeSessionId (whatever the right-hand side is
      // called), not `==`/`===` comparisons and not the comment that mentions
      // pre-setting it without a `this.` prefix.
      const assign = /this\.activeSessionId\s*=(?!=)/.exec(source);
      return { selectIdx, assignIdx: assign ? assign.index : -1 };
    });

    // Anti-vacuity: if the select call is renamed again, fail here rather
    // than pass on two -1s.
    expect(selectIdx).toBeGreaterThan(-1);
    // Correct: no assignment at all. Bug: an assignment that lands BEFORE
    // selectSession runs, which makes selectSession early-return.
    expect(
      assignIdx === -1 || assignIdx > selectIdx,
      `activeSessionId is assigned at ${assignIdx}, before selectSession at ${selectIdx}`
    ).toBe(true);
  });

  it('sends resize to server after creating a session via quick-start', async () => {
    await openDebugTerminal(page, baseUrl);

    // Intercept resize API calls to track when they happen
    const resizeCalls: Array<{ url: string; cols: number; rows: number }> = [];
    // While the WebSocket is connected, resizes go out as {t:'z',c,r} frames
    // instead of POST /resize, so record both transports.
    page.on('websocket', (ws) => {
      ws.on('framesent', (frame) => {
        try {
          const msg = JSON.parse(String(frame.payload));
          if (msg.t === 'z') resizeCalls.push({ url: ws.url(), cols: msg.c, rows: msg.r });
        } catch {
          /* not JSON */
        }
      });
    });
    await page.route('**/api/sessions/*/resize', async (route) => {
      const request = route.request();
      const body = request.postDataJSON();
      resizeCalls.push({
        url: request.url(),
        cols: body.cols,
        rows: body.rows,
      });
      // Let the request through to the server
      await route.continue();
    });

    // Create a session via API (simulating what quick-start does)
    const sessionId = await createSession('oc-resize-test', 'opencode');

    // Call selectSession (which is what runOpenCode does after fix)
    await selectSession(sessionId);

    // The resize may arrive through either transport.
    await expect.poll(() => resizeCalls.some((call) => call.url.includes(sessionId))).toBe(true);

    const lastResize = resizeCalls.filter((call) => call.url.includes(sessionId)).at(-1)!;
    expect(lastResize.url).toContain(sessionId);
    // Browser viewport is 1280x800 — terminal cols/rows should be substantially
    // different from the hardcoded 120x40 default. xterm.js calculates these
    // from container dimensions and cell size, but in headless mode with a
    // 1280x800 viewport, we should get something reasonable (>= 40 cols).
    expect(lastResize.cols).toBeGreaterThanOrEqual(40);
    expect(lastResize.rows).toBeGreaterThanOrEqual(10);
  });

  it('selectSession does NOT early-return for a new session', async () => {
    await openDebugTerminal(page, baseUrl);

    // Create a session
    const sessionId = await createSession('oc-earlyret-test', 'opencode');

    // Verify activeSessionId is NOT the new session before selectSession
    const activeBeforeSelect = await page.evaluate(() => {
      const app = (window as unknown as { app: { activeSessionId: string | null } }).app;
      return app.activeSessionId;
    });

    // activeSessionId should be null or empty (welcome screen) — not our session
    expect(activeBeforeSelect).not.toBe(sessionId);

    // Now call selectSession and verify it actually runs (sets activeSessionId)
    await selectSession(sessionId);

    const activeAfterSelect = await page.evaluate(() => {
      const app = (window as unknown as { app: { activeSessionId: string | null } }).app;
      return app.activeSessionId;
    });

    expect(activeAfterSelect).toBe(sessionId);
  });

  it('resizes a refreshed terminal after the WebSocket disconnects', async () => {
    const sessionId = await openDebugShell(page, baseUrl);
    created = sessionId;

    // Seed a nonempty native recording once. Poll only the read side.
    await page.evaluate(async (sid) => {
      const path = '/api/sessions/' + sid;
      const input = await fetch(path + '/input', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json', 'x-reverie-input-protocol': '2' },
        body: JSON.stringify({ input: "printf 'needs-%s-seed\\n' refresh\r", useMux: false }),
      });
      if (!input.ok) throw new Error('Shell input failed: ' + (await input.text()));
    }, sessionId);
    await page.waitForFunction(
      async (sid) => {
        const res = await fetch('/api/sessions/' + sid + '/terminal?full=1');
        return (await res.json())?.data?.terminalBuffer?.includes('needs-refresh-seed');
      },
      sessionId,
      { timeout: 5000 }
    );

    // Intercept resize calls
    const resizeCalls: Array<{ url: string }> = [];
    await page.route('**/api/sessions/*/resize', async (route) => {
      resizeCalls.push({ url: route.request().url() });
      await route.continue();
    });

    // Exercise the SSE fallback path. While WebSocket owns terminal I/O these
    // duplicate SSE terminal events are intentionally ignored.
    await page.evaluate((sid: string) => {
      const app = (window as unknown as { app: { eventSource: EventSource; _disconnectWs: () => void } }).app;
      app._disconnectWs();
      if (!app.eventSource) throw new Error('Missing session event stream');
      const event = new MessageEvent('session:needsRefresh', {
        data: JSON.stringify({ id: sid }),
      });
      app.eventSource.dispatchEvent(event);
    }, sessionId);

    await expect.poll(() => resizeCalls.some((call) => call.url.includes(sessionId))).toBe(true);
  });
});

describe('OpenCode close modal text', () => {
  it.each([
    { mode: 'opencode', label: 'OpenCode' },
    { mode: 'claude', label: 'Claude Code' },
  ] as const)('shows "Kill Tmux & $label" for $mode sessions', async ({ mode, label }) => {
    await openDebugTerminal(page, baseUrl);
    const sessionId = await createSession('close-test', mode);
    await page.waitForFunction(
      (id) => {
        const { app } = window as unknown as { app: { sessions: Map<string, unknown> } };
        return app.sessions.has(id);
      },
      sessionId,
      { timeout: 5000 }
    );
    await page.evaluate((id) => {
      const { app } = window as unknown as { app: { requestCloseSession(id: string): void } };
      app.requestCloseSession(id);
    }, sessionId);
    expect(await page.locator('#closeConfirmKillTitle').textContent()).toBe('Kill Tmux & ' + label);
    await page.evaluate(() => {
      const { app } = window as unknown as { app: { cancelCloseSession(): void } };
      app.cancelCloseSession();
    });
  });
});
