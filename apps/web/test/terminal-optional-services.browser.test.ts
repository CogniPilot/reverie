/** Real owner, front, shell and Chromium while optional stores are unavailable.
 * This fixture owns only the runner's temporary instance and its exact session. */
import { afterAll, beforeAll, expect, it, vi } from 'vitest';
import { execFile, execFileSync } from 'node:child_process';
import { readFile, writeFile } from 'node:fs/promises';
import { homedir } from 'node:os';
import { isAbsolute } from 'node:path';
import { performance } from 'node:perf_hooks';
import { chromium, type Browser, type BrowserContext, type Page } from 'playwright';
import type { Terminal } from '@xterm/xterm';
import { z } from 'zod';
import { WebServer } from '../src/web/server.js';
import { dataPath } from '../src/config/instance.js';
import { OWNER_COOKIE } from '../src/owner-auth/policy.js';
import { createBehindFront } from './helpers/front.js';
import { prepareHttpOwner } from './helpers/real-owner-fixture.js';
import { terminalChromiumOptions } from './helpers/terminal-chromium.js';
import { checkTimings, pasteFixture } from './helpers/action-timings.js';

type TerminalApp = {
  terminal: Terminal;
  activeSessionId: string;
  _onPtyGeometryReport(id: string, cols: number, rows: number): void;
};
let server: WebServer | undefined, browser: Browser | undefined, context: BrowserContext | undefined;
let page: Page, origin: string, sessionId: string | undefined;
let humanSession: string;
let owner: Awaited<ReturnType<Awaited<ReturnType<typeof prepareHttpOwner>>>>;
const unavailable = ['board.json', 'chat.db'] as const;
const damaged = '{not json';

beforeAll(async () => {
  // The inherited login shell may use a non-Bash prompt. This POSIX fixture
  // selects its own shell and plain prompt without reading a personal profile.
  vi.stubEnv('SHELL', execFileSync('which', ['bash'], { encoding: 'utf8' }).trim());
  vi.stubEnv('PS1', 'RV_TEST_READY$ ');
  vi.stubEnv('PROMPT_COMMAND', '');
  const login = await prepareHttpOwner();
  for (const file of unavailable) await writeFile(dataPath(file), damaged, { mode: 0o600 });
  server = await createBehindFront(() => new WebServer(0, false, true));
  origin = 'http://127.0.0.1:' + server.boundPort;
  let cookie = '';
  owner = await login(origin, (value) => {
    cookie = value;
  });
  expect(cookie.startsWith(OWNER_COOKIE + '=')).toBe(true);
  humanSession = decodeURIComponent(cookie.slice(OWNER_COOKIE.length + 1));
  browser = await chromium.launch(terminalChromiumOptions());
  context = await browser.newContext({ viewport: { width: 1280, height: 844 } });
  await context.addCookies([
    {
      name: OWNER_COOKIE,
      value: cookie.slice(OWNER_COOKIE.length + 1),
      url: origin,
      httpOnly: true,
      sameSite: 'Lax',
    },
  ]);
  page = await context.newPage();
  // Optional external services cannot accidentally make the fixture succeed.
  await page.route('**/*', (route) => {
    const url = new URL(route.request().url());
    const local = new URL(origin);
    return url.hostname === local.hostname && url.port === local.port && ['http:', 'ws:'].includes(url.protocol)
      ? route.continue()
      : route.abort();
  });
}, 90_000);

afterAll(async () => {
  try {
    if (sessionId) {
      const response = await owner(origin + '/api/sessions/' + sessionId, { method: 'DELETE' });
      expect(response.ok).toBe(true);
    }
  } finally {
    try {
      await context?.close();
      await browser?.close();
    } finally {
      try {
        await server?.stop();
      } finally {
        vi.unstubAllEnvs();
      }
    }
  }
  for (const file of unavailable) expect(await readFile(dataPath(file), 'utf8')).toBe(damaged);
}, 60_000);

async function shellPost(path: string, body?: object) {
  const response = await owner(origin + path, {
    method: 'POST',
    ...(body ? { headers: { 'content-type': 'application/json' }, body: JSON.stringify(body) } : {}),
  });
  const text = await response.text();
  if (!response.ok) throw Error('Synthetic shell request failed: ' + response.status + ' ' + text);
  return JSON.parse(text);
}

async function afterPaint() {
  await page.evaluate(
    () => new Promise<void>((resolve) => requestAnimationFrame(() => requestAnimationFrame(() => resolve())))
  );
}

async function waitForText(text: string) {
  await page.waitForFunction(
    (text) => {
      const app = (window as unknown as { app?: TerminalApp }).app;
      const buffer = app?.terminal?.buffer.active;
      if (!buffer) return false;
      return Array.from({ length: buffer.length }, (_, row) => buffer.getLine(row)?.translateToString(true) ?? '')
        .join('\n')
        .includes(text);
    },
    text,
    { timeout: 5000 }
  );
  await afterPaint();
}

async function waitForDraft(text: string) {
  await page.waitForFunction(
    (text) => {
      const buffer = (window as unknown as { app?: TerminalApp }).app?.terminal?.buffer.active;
      if (!buffer) return false;
      let row = buffer.baseY + buffer.cursorY;
      let line = buffer.getLine(row)?.translateToString(true) ?? '';
      while (row > 0 && buffer.getLine(row)?.isWrapped) {
        row--;
        line = (buffer.getLine(row)?.translateToString(false) ?? '') + line;
      }
      return line.endsWith(text);
    },
    text,
    { timeout: 5000 }
  );
  await afterPaint();
}

async function officeCli(args: string[]) {
  const binary = process.env.NIX_REVERIE_TEST_OWNER_STORE;
  if (!binary || !isAbsolute(binary)) throw Error('The paired native Office client is required');
  // The packaged human entry dispatches these commands to --office. Keep its
  // session off argv and yield the event loop while the real HTTP client runs.
  const output = await new Promise<string>((resolve, reject) => {
    const child = execFile(
      binary,
      ['--office', ...args, '--session-stdin', '--json'],
      {
        env: { ...process.env, REVERIE_API_URL: origin },
        timeout: 10_000,
        maxBuffer: 1024 * 1024,
      },
      (error, stdout, stderr) => {
        if (error)
          reject(
            Error(
              'Native Office client ' +
                args.slice(0, 2).join(' ') +
                ' failed: ' +
                stdout.slice(0, 4096) +
                stderr.slice(0, 4096)
            )
          );
        else resolve(stdout);
      }
    );
    child.stdin?.end(humanSession + '\n');
  });
  const result = JSON.parse(output);
  return result;
}

it('core action timings for an authenticated plain terminal during optional-service outages', async () => {
  expect((await fetch(origin + '/api/sessions')).status).toBe(401);
  for (const path of ['/api/board', '/api/chatrooms']) {
    const response = await owner(origin + path);
    expect(response.status).toBe(503);
  }
  const created = await shellPost('/api/sessions', { mode: 'shell', workingDir: homedir() });
  const id = z.string().uuid().parse(created.data.session.id);
  sessionId = id;
  expect((await officeCli(['terminal', 'shell', id])).success).toBe(true);
  const inventory = await officeCli(['terminal', 'list']);
  expect(inventory.version).toBe(1);
  expect(inventory.success).toBe(true);
  expect(inventory.data.sessions.map((row: { sessionId: string }) => row.sessionId)).toContain(id);
  await page.goto(origin + '/#session=' + sessionId, { waitUntil: 'domcontentloaded' });
  await page.waitForFunction(
    (id) => {
      const app = (window as unknown as { app?: TerminalApp }).app;
      return !!app && app.activeSessionId === id && !!app.terminal;
    },
    sessionId,
    { timeout: 30_000 }
  );
  expect(await page.getAttribute('html', 'data-reverie-view')).toBe('debug');
  expect((await officeCli(['terminal', 'send', id, '--text', "printf 'READY_%s\\n' OPTIONAL\r"])).success).toBe(true);
  await waitForText('READY_OPTIONAL');
  await page.locator('#terminalContainer').click({ timeout: 5000 });
  await page.waitForFunction(() => {
    const term = (window as unknown as { app: TerminalApp }).app.terminal;
    return document.activeElement === term.textarea;
  });
  const keyToEcho: number[] = [];
  let typed = '';
  for (const key of 'prin') {
    const started = performance.now();
    await page.keyboard.type(key);
    typed += key;
    await waitForDraft(typed);
    keyToEcho.push(performance.now() - started);
  }
  const pasted = "tf 'OPTIONAL_%s\\n' READY";
  const pasting = performance.now();
  await pasteFixture(page, pasted);
  await waitForDraft(typed + pasted);
  const pasteToEcho = performance.now() - pasting;
  const submitting = performance.now();
  await page.keyboard.press('Enter');
  await waitForText('OPTIONAL_READY');
  const commandToOutput = performance.now() - submitting;
  const count = await page.evaluate(() => {
    const buffer = (window as unknown as { app: TerminalApp }).app.terminal.buffer.active;
    return Array.from({ length: buffer.length }, (_, row) => buffer.getLine(row)?.translateToString(true) ?? '').filter(
      (line) => line.trim() === 'OPTIONAL_READY'
    ).length;
  });
  expect(count).toBe(1);
  const scrollback = await officeCli(['terminal', 'show', id]);
  expect(scrollback.version).toBe(1);
  expect(scrollback.success).toBe(true);
  expect(JSON.stringify(scrollback.data)).toContain('OPTIONAL_READY');
  await pasteFixture(page, "printf 'SLEEP_%s\\n' STARTED; sleep 30");
  await page.keyboard.press('Enter');
  await waitForText('SLEEP_STARTED');
  const interrupting = performance.now();
  await page.keyboard.press('Control+C');
  await pasteFixture(page, "printf 'INTERRUPT_%s\\n' READY");
  await page.keyboard.press('Enter');
  await waitForText('INTERRUPT_READY');
  const interruptToPrompt = performance.now() - interrupting;
  const previous = await page.evaluate(() => {
    const term = (window as unknown as { app: TerminalApp }).app.terminal;
    return { cols: term.cols, rows: term.rows };
  });
  await page.evaluate(
    ({ id, before }) => {
      const fixture = window as unknown as {
        app: TerminalApp;
        optionalSize: Promise<{ cols: number; rows: number }>;
      };
      const app = fixture.app,
        receive = app._onPtyGeometryReport;
      fixture.optionalSize = new Promise((resolve, reject) => {
        const timeout = setTimeout(() => reject(Error('No native resize confirmation')), 5000);
        app._onPtyGeometryReport = function (sid, cols, rows) {
          receive.call(this, sid, cols, rows);
          if (
            sid === id &&
            (cols !== before.cols || rows !== before.rows) &&
            cols === app.terminal.cols &&
            rows === app.terminal.rows
          ) {
            clearTimeout(timeout);
            app._onPtyGeometryReport = receive;
            resolve({ cols, rows });
          }
        };
      });
    },
    { id: sessionId, before: previous }
  );
  const resizing = performance.now();
  await page.setViewportSize({ width: 980, height: 720 });
  const size = await page.evaluate(
    () => (window as unknown as { optionalSize: Promise<{ cols: number; rows: number }> }).optionalSize
  );
  await pasteFixture(page, "printf 'SIZE_%s=' MARKER; stty size");
  await page.keyboard.press('Enter');
  await waitForText('SIZE_MARKER=' + size.rows + ' ' + size.cols);
  const resizeThroughShell = performance.now() - resizing;
  await checkTimings('terminal-optional-services', {
    keyToEcho,
    pasteToEcho: [pasteToEcho],
    commandToOutput: [commandToOutput],
    interruptToPrompt: [interruptToPrompt],
    resizeThroughShell: [resizeThroughShell],
  });
});
