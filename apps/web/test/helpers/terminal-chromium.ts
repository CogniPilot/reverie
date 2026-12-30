import { tmpdir } from 'node:os';
import type { LaunchOptions, Page } from 'playwright';

/** Each suite imports the driver directly so the browser exclusion check sees it. */
export function terminalChromiumOptions(): LaunchOptions {
  return {
    headless: true,
    chromiumSandbox: true,
    executablePath: process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH || undefined,
  };
}

/** Load the Office with the same visible, connected terminal as the debug view. */
export async function openDebugTerminal(page: Page, url: string): Promise<void> {
  await page.addInitScript(() => sessionStorage.setItem('reverie:view', 'debug'));
  await page.goto(url, { waitUntil: 'domcontentloaded' });
  await page.locator('html[data-reverie-view="debug"] body.app-loaded #terminalContainer .xterm').waitFor({
    state: 'visible',
    timeout: 5000,
  });
}

export async function createTerminalSession(
  page: Page,
  name: string,
  mode: 'opencode' | 'claude' | 'shell'
): Promise<string> {
  const sessionId = await page.evaluate(
    async (request) => {
      const res = await fetch('/api/sessions', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify(request),
      });
      const data = await res.json();
      if (!res.ok || !data.success) throw new Error('Session creation failed: ' + JSON.stringify(data.error));
      return data.data?.session?.id;
    },
    { workingDir: tmpdir(), name, mode }
  );
  if (typeof sessionId !== 'string' || !sessionId) throw new Error('Expected a session id');
  return sessionId;
}

/** Open a working shell before the UI can auto-start it on selection. */
export async function openDebugShell(page: Page, baseUrl: string): Promise<string> {
  await page.goto(baseUrl + '/api/sessions');
  const id = await createTerminalSession(page, 'keyboard-test', 'shell');
  await page.evaluate(async (sid) => {
    const started = await fetch('/api/sessions/' + sid + '/shell', { method: 'POST' });
    if (!started.ok) throw new Error('Shell startup failed: ' + (await started.text()));
  }, id);
  await openDebugTerminal(page, baseUrl + '/#session=' + encodeURIComponent(id));
  await page.waitForFunction(
    (sid) => {
      const { app } = window as unknown as {
        app: { activeSessionId: string; terminal: { options: { disableStdin: boolean } } };
      };
      return app.activeSessionId === sid && !app.terminal.options.disableStdin;
    },
    id,
    { timeout: 5000 }
  );
  return id;
}

export async function closeTerminalSession(page: Page, id: string): Promise<void> {
  await page.evaluate(async (sid) => {
    const closed = await fetch('/api/sessions/' + sid, { method: 'DELETE' });
    if (!closed.ok) throw new Error('Session cleanup failed: ' + (await closed.text()));
  }, id);
}
