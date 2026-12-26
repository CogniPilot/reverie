/** Actual styled office, original StateStore fault and real authenticated SSE. No workers. */
import { execFile } from 'node:child_process';
import { randomBytes, randomUUID } from 'node:crypto';
import * as stateFile from '../src/state-file-publication.js';
import { StateFileWriteError } from '../src/state-file-publication.js';
import type { MuxMetadataPublicationStatus } from '../src/rust-front/mux-publication.js';
import * as asyncFs from 'node:fs/promises';
import { mkdir, writeFile } from 'node:fs/promises';
import { join } from 'node:path';
import { chromium, type BrowserContext, type Page } from 'playwright';
import { expect, it, vi } from 'vitest';
import { createIsolatedOffice } from './helpers/isolated-office.js';
import {
  contextFor,
  observeOffice,
  claimOwner,
  json,
  requireOfficeReady,
  paint,
  closeCoveredPage,
  closeCoveredContext,
  closeCoveredBrowser,
} from './helpers/office-browser.js';

vi.mock('../src/state-file-publication.js', async (original) => {
  const actual = await original<typeof import('../src/state-file-publication.js')>();
  return { ...actual, publishStateFile: vi.fn(actual.publishStateFile), saveStateFile: vi.fn(actual.saveStateFile) };
});
const writer = await vi.importActual<typeof import('../src/state-file-publication.js')>('../src/state-file-publication.js');
const artifacts = process.env.TEST_STATE_PUBLICATION_SCREENSHOT_DIR;
const executablePath = process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH;
const officeCli = process.env.NIX_REVERIE_TEST_OWNER_STORE;
type App = {
  eventSource: EventSource;
  connectSSE(): void;
  showToast(message: string, type: 'error', options: { duration: number }): void;
  _updateSseSubscription(sessionId: string | null): Promise<void>;
};

async function nativeTerminalStatus(backend: string, origin: string, sessionId: string, ownerSession: string) {
  return new Promise<string>((resolve, reject) => {
    const command = execFile(backend, ['--office', 'terminal', 'status', sessionId, '--session-stdin', '--json'], {
      encoding: 'utf8',
      env: { PATH: process.env.PATH, REVERIE_API_URL: origin },
      timeout: 10_000,
    }, (error, stdout) => {
      if (error) reject(error);
      else resolve(stdout);
    });
    command.stdin?.end(ownerSession + '\n');
  });
}

it('uses the paired terminal stream when WebSockets are unavailable and follows the selected tab', async () => {
  const office = await createIsolatedOffice({ ownerSetup: true });
  const browser = await chromium.launch({ headless: true, executablePath, chromiumSandbox: true });
  const context = await browser.newContext({ viewport: { width: 1280, height: 800 } });
  try {
    await contextFor(context, office.origin(), []);
    const page = await context.newPage();
    await observeOffice(page, 'paired-terminal-fallback');
    const password = 'Synthetic-' + randomBytes(18).toString('hex');
    await claimOwner(page, office.origin(), 'fixture-owner', password);
    const rows = await office.seedUnstartedSessions();
    if (officeCli) {
      const ownerSession = (await context.cookies(office.origin())).find(cookie => cookie.name === 'reverie_owner');
      if (!ownerSession) throw new Error('The isolated Office did not issue an owner session');
      const id = rows[0].id;
      const api = await json<unknown>(page, `/api/sessions/${id}/provider-hold`);
      const cli = await nativeTerminalStatus(officeCli, office.origin(), id, ownerSession.value);
      expect(JSON.parse(cli)).toEqual({ version: 1, success: true, data: api });
    }
    await page.goto(office.origin() + '/?legacy=1', { waitUntil: 'domcontentloaded' });
    const select = async (id: string) => {
      await page.locator(`.session-tab[data-id="${id}"]`).click({ timeout: 10_000 });
      await page.waitForFunction((id) => {
        const { app } = window as unknown as {
          app: { _wsReady: boolean; _terminalView?: { sessionId: string; source: EventSource } };
        };
        return !app._wsReady && app._terminalView?.sessionId === id &&
          app._terminalView.source.readyState === EventSource.OPEN;
      }, id, { timeout: 10_000 });
    };
    const emit = (id: string, text: string) =>
      office.currentServer()['sessions'].get(id)!['_handleTerminalOutput'](text);
    const terminalText = () => page.evaluate(() => {
      const { app } = window as unknown as {
        app: { terminal: { buffer: { active: { length: number; getLine(i: number): { translateToString(): string } | undefined } } } };
      };
      const buffer = app.terminal.buffer.active;
      return Array.from({ length: buffer.length }, (_, i) => buffer.getLine(i)?.translateToString()).join('\n');
    });
    await select(rows[0].id);
    emit(rows[0].id, 'native-first-tab\r\n');
    await expect.poll(terminalText).toContain('native-first-tab');
    await select(rows[1].id);
    emit(rows[0].id, 'inactive-tab-must-stay-hidden\r\n');
    emit(rows[1].id, 'native-second-tab\r\n');
    await expect.poll(terminalText).toContain('native-second-tab');
    expect(await terminalText()).not.toContain('inactive-tab-must-stay-hidden');
    await office.assertNoRunningIntent();
  } finally {
    await closeCoveredContext(context);
    await closeCoveredBrowser(browser);
    await office.close();
  }
}, 90_000);

for (const authentication of ['unacknowledged-public', 'rotated-owner-login', 'lost-update-reply'] as const) {
  it(`reconnects read-only to the selected terminal after ${authentication} refuses the old subscription`, async () => {
    vi.resetModules();
    const forwardedSessionWrites: string[] = [];
    const office = await createIsolatedOffice({
      ownerSetup: authentication !== 'unacknowledged-public',
      beforeStart: (server) => {
        server['app'].addHook('onRequest', async (request) => {
          if (request.method !== 'GET' && request.url.startsWith('/api/sessions/'))
            forwardedSessionWrites.push(request.method + ' ' + request.url);
        });
      },
    });
    const browser = await chromium.launch({ headless: true, executablePath, chromiumSandbox: true });
    let context: BrowserContext | undefined, page: Page | undefined;
    const blocked: string[] = [],
      errors: string[] = [],
      mutations: string[] = [];
    try {
      context = await browser.newContext({ viewport: { width: 1280, height: 800 } });
      await contextFor(context, office.origin(), blocked);
      page = await context.newPage();
      page.on('pageerror', (error) => errors.push(error.stack || error.message));
      await observeOffice(page, 'state-publication-' + authentication);
      const password = 'Synthetic-' + randomBytes(18).toString('hex');
      if (authentication !== 'unacknowledged-public') {
        await claimOwner(page, office.origin(), 'fixture-owner', password);
      } else {
        await page.goto(office.origin());
        await requireOfficeReady(page);
      }
      const rows = await office.seedUnstartedSessions(); // Genuine registered Sessions, never started.
      const resizePaths = new Set(rows.map((row) => `/api/sessions/${row.id}/resize`));
      await context.route('**/api/sessions/*/resize', async (route) => {
        if (!resizePaths.has(new URL(route.request().url()).pathname) || route.request().method() !== 'POST')
          return route.fallback();
        await office.assertNoRunningIntent();
        const response = await route.fetch(); // Only the real pid-null Session's ordinary geometry metadata route.
        try {
          expect(response.status()).toBe(200);
          await office.assertNoRunningIntent();
          await route.fulfill({ response });
        } finally {
          await response.dispose();
        }
      });
      const { getStore } = await import('../src/state-store.js');
      const store = getStore(),
        original = store.getSessions()[rows[0].id];
      try {
        store.setSession(rows[0].id, { ...original, pid: 42 });
        await store.saveNowAsync();
        await expect(office.assertNoRunningIntent()).rejects.toThrow('stored fixture Session');
        store.setSession(rows[0].id, { ...original, status: 'busy' });
        await store.saveNowAsync();
        await expect(office.assertNoRunningIntent()).rejects.toThrow('stored fixture Session');
      } finally {
        store.setSession(rows[0].id, original);
        await store.saveNowAsync();
      }
      await office.assertNoRunningIntent();
      const network = await context.newCDPSession(page);
      const streams = new Map<string, URL>();
      const frames: Array<{ nonce: string | null; event: string; data: { id?: string; data?: string } }> = [];
      network.on('Network.requestWillBeSent', (event) => {
        const url = new URL(event.request.url);
        if (url.pathname === '/api/events') streams.set(event.requestId, url);
      });
      network.on('Network.eventSourceMessageReceived', (event) => {
        const url = streams.get(event.requestId);
        if (url)
          frames.push({
            nonce: url.searchParams.get('streamNonce'),
            event: event.eventName,
            data: JSON.parse(event.data),
          });
      });
      await network.send('Network.enable');
      page.on('request', (request) => {
        if (
          request.method() !== 'GET' &&
          request.method() !== 'HEAD' &&
          new URL(request.url()).pathname !== '/api/crash-diag'
        )
          mutations.push(request.method() + ' ' + new URL(request.url()).pathname);
      });
      await page.goto(office.origin() + '/?legacy=1');
      await requireOfficeReady(page);
      // Exercise the existing subscription API as an older browser without
      // the dedicated terminal stream would. The paired stream has its own test.
      await page.evaluate(() => {
        const { app } = window as unknown as { app: App };
        Object.defineProperty(app, '_terminalViewEnabled', { get: () => false, set: () => {} });
      });
      await page.locator(`.session-tab[data-id="${rows[0].id}"]`).click();
      await page.waitForFunction(
        (id) => (window as unknown as { app: { activeSessionId: string } }).app.activeSessionId === id,
        rows[0].id
      );
      await page.evaluate(() => (window as unknown as { app: App }).app.connectSSE());
      const oldNonce = await page.evaluate(() =>
        new URL((window as unknown as { app: App }).app.eventSource.url).searchParams.get('streamNonce')
      );
      await expect.poll(() => frames.some((frame) => frame.nonce === oldNonce && frame.event === 'init')).toBe(true);
      if (authentication === 'rotated-owner-login') {
        const login = await context.request.post(office.origin() + '/api/owner/login', {
          headers: { origin: office.origin() },
          data: { username: 'fixture-owner', password },
        });
        expect(login.status()).toBe(200); // Browser cookie rotates; the existing SSE still belongs to the original login.
      }
      const subscriptions: number[] = [];
      const committedReplies: number[] = [];
      if (authentication === 'lost-update-reply') {
        await context.route('**/api/events/subscribe', async (route) => {
          const committed = await route.fetch(); // Actual authorized metadata mutation commits before its reply is lost.
          committedReplies.push(committed.status());
          await committed.dispose();
          await route.abort('connectionreset');
        });
      }
      page.on('response', (response) => {
        if (new URL(response.url()).pathname === '/api/events/subscribe') subscriptions.push(response.status());
      });
      await page.locator(`.session-tab[data-id="${rows[1].id}"]`).click();
      await page.waitForFunction(
        (id) => (window as unknown as { app: { activeSessionId: string } }).app.activeSessionId === id,
        rows[1].id
      );
      if (authentication === 'lost-update-reply') await expect.poll(() => committedReplies).toEqual([204]);
      else await expect.poll(() => subscriptions).toEqual([404]);
      await page.waitForFunction(
        ({ nonce, id }) => {
          const source = (window as unknown as { app: App }).app.eventSource,
            url = new URL(source.url);
          return (
            source.readyState === EventSource.OPEN &&
            url.searchParams.get('streamNonce') !== nonce &&
            url.searchParams.get('sessions') === id
          );
        },
        { nonce: oldNonce, id: rows[1].id }
      );
      const currentNonce = await page.evaluate(() =>
        new URL((window as unknown as { app: App }).app.eventSource.url).searchParams.get('streamNonce')
      );
      await expect
        .poll(() => frames.some((frame) => frame.nonce === currentNonce && frame.event === 'init'))
        .toBe(true);
      const marker = 'Synthetic current terminal ' + authentication;
      const transport = office.currentServer()['sse'];
      transport.batchTerminalData(rows[0].id, 'EXCLUDED ORIGINAL TERMINAL');
      transport['flushSessionTerminalBatch'](rows[0].id);
      transport.batchTerminalData(rows[1].id, marker);
      transport['flushSessionTerminalBatch'](rows[1].id);
      await expect
        .poll(() =>
          frames
            .filter((frame) => frame.nonce === currentNonce && frame.event === 'session:terminal')
            .map((frame) => frame.data.id)
        )
        .toEqual([rows[1].id]);
      await expect
        .poll(() =>
          page!.evaluate(() => {
            const terminal = (
              window as unknown as {
                app: {
                  terminal: {
                    buffer: {
                      active: {
                        length: number;
                        getLine(index: number): { translateToString(trim: boolean): string } | undefined;
                      };
                    };
                  };
                };
              }
            ).app.terminal;
            const buffer = terminal.buffer.active;
            return Array.from(
              { length: buffer.length },
              (_, index) => buffer.getLine(index)?.translateToString(true) || ''
            ).join('\n');
          })
        )
        .toContain(marker);
      expect(await page.locator('.xterm-screen').isVisible()).toBe(true);
      await page.evaluate(() =>
        (window as unknown as { app: App }).app._updateSseSubscription(
          (window as unknown as { app: { activeSessionId: string } }).app.activeSessionId
        )
      );
      expect(subscriptions).toEqual(authentication === 'lost-update-reply' ? [] : [404]);
      expect(committedReplies).toEqual(authentication === 'lost-update-reply' ? [204] : []);
      // Matching fresh GET init cannot cause a denial/reconnect loop, even after a committed reply was lost.
      await office.assertNoRunningIntent();
      if (artifacts && errors.length) {
        await mkdir(artifacts, { recursive: true });
        await writeFile(
          join(artifacts, authentication + '-failure.json'),
          JSON.stringify({ errors, blocked, mutations }, null, 2)
        );
      }
      expect(errors).toEqual([]);
      expect(
        mutations.filter(
          (value) =>
            value !== 'POST /api/events/subscribe' &&
            value !== 'POST /api/office/presence' &&
            value !== 'PUT /api/subagent-window-states' &&
            ![...resizePaths].some((path) => value === 'POST ' + path) &&
            !blocked.includes(value)
        )
      ).toEqual([]);
      // The browser's normal terminal socket attempts are denied by the owned
      // fixture boundary; no provider/input request is forwarded.
      expect(forwardedSessionWrites.length).toBeGreaterThan(0);
      expect(forwardedSessionWrites.every((value) => [...resizePaths].some((path) => value === 'POST ' + path))).toBe(
        true
      );
      expect(
        blocked.every((value) =>
          rows.some(
            (row) =>
              value === `WEBSOCKET /ws/sessions/${row.id}/terminal` || value === `POST /api/sessions/${row.id}/shell`
          )
        )
      ).toBe(true);
    } finally {
      if (page) await closeCoveredPage(page);
      if (context) await closeCoveredContext(context);
      await closeCoveredBrowser(browser);
      await office.close();
    }
  });
}

it('shows a known subscription authentication refusal without navigating or spending the editable draft', async () => {
  vi.resetModules();
  const office = await createIsolatedOffice();
  const browser = await chromium.launch({ headless: true, executablePath, chromiumSandbox: true });
  let context: BrowserContext | undefined, page: Page | undefined;
  const blocked: string[] = [],
    errors: string[] = [];
  try {
    context = await browser.newContext({ viewport: { width: 320, height: 640 } });
    await contextFor(context, office.origin(), blocked);
    page = await context.newPage();
    page.on('pageerror', (error) => errors.push(error.stack || error.message));
    await observeOffice(page, 'state-publication-auth-refusal');
    await claimOwner(page, office.origin(), 'fixture-owner', 'Synthetic-' + randomBytes(18).toString('hex'));
    const created = await context.request.post(office.origin() + '/api/chatrooms', {
      headers: { origin: office.origin() },
      data: { name: 'Draft fixture' },
    });
    expect(created.status()).toBe(200);
    const roomId = (await created.json()).data.id as string;
    await page.evaluate(
      (id) => (window as unknown as { reverieChat: { selectRoom(id: string): Promise<void> } }).reverieChat.selectRoom(id),
      roomId
    );
    const draftPage = page.url();
    const draft = page.locator('.ca-root textarea.chatroom-input:visible');
    await draft.fill('Unsubmitted original draft Ω');
    await page.evaluate(() => {
      const { app } = window as unknown as { app: App };
      // This case covers clients that still receive terminal output on the general event stream.
      Object.defineProperty(app, '_terminalViewEnabled', { get: () => false, set: () => {} });
    });
    const statuses: number[] = [];
    page.on('response', (response) => {
      if (new URL(response.url()).pathname === '/api/events/subscribe') statuses.push(response.status());
    });
    const anonymous = await browser.newContext();
    try {
      await context.route(
        '**/api/events/subscribe',
        async (route) => {
          // Test the real Office refusal for a request without a cookie while the other
          // browser transports retain their authority.
          const response = await anonymous.request.post(route.request().url(), {
            headers: { origin: office.origin() },
            data: route.request().postDataJSON(),
          });
          try {
            await route.fulfill({ response });
          } finally {
            await response.dispose();
          }
        },
        { times: 1 }
      );
      await page.evaluate(() =>
        (window as unknown as { app: App }).app._updateSseSubscription('readonly-auth-fixture')
      );
    } finally {
      await anonymous.close();
    }
    expect(statuses).toEqual([401]);
    if (artifacts) {
      await mkdir(artifacts, { recursive: true });
      await writeFile(
        join(artifacts, 'auth-refusal-result.json'),
        JSON.stringify(
          await page.evaluate(() => ({
            url: location.href,
            toasts: [...document.querySelectorAll('.toast')].map((element) => ({
              text: element.textContent,
              display: getComputedStyle(element).display,
              parent: element.parentElement?.outerHTML.slice(0, 1000),
            })),
            stream: (window as unknown as { app?: App }).app?.eventSource?.url,
          })),
          null,
          2
        )
      );
    }
    const message = 'Sign in again to refresh terminal output. Unsaved drafts are kept.';
    await expect
      .poll(() =>
        page!.evaluate((text) => {
          const element = [...document.querySelectorAll('.toast-message')].find((item) => item.textContent === text);
          const toast = element?.closest('.toast');
          if (!toast) return null;
          const rect = toast.getBoundingClientRect();
          const hit = document.elementFromPoint(rect.x + rect.width / 2, rect.y + rect.height / 2);
          return {
            opaque: getComputedStyle(toast).opacity === '1',
            fits: rect.left >= 0 && rect.right <= innerWidth && rect.top >= 0 && rect.bottom <= innerHeight,
            unobstructed: !!hit && toast.contains(hit),
          };
        }, message)
      )
      .toEqual({ opaque: true, fits: true, unobstructed: true });
    if (artifacts) await page.screenshot({ path: join(artifacts, 'auth-refusal-result.png'), timeout: 5_000 });
    expect(page.url()).toBe(draftPage);
    expect(await draft.inputValue()).toBe('Unsubmitted original draft Ω');
    expect(await draft.isVisible()).toBe(true);
    expect(office.currentServer()['chatroomService'].room(roomId)?.messages).toEqual([]);
    expect(errors).toEqual([]);
    expect(blocked).toEqual([]);
    await office.assertNoRunningIntent();
  } finally {
    if (page) await closeCoveredPage(page);
    if (context) await closeCoveredContext(context);
    await closeCoveredBrowser(browser);
    await office.close();
  }
});
async function holdToastBelowWarning(page: Page, bannerBottom: number) {
  // Hold the notification open so its ordinary timeout cannot hide an overlap.
  const message = 'The channel directory is unavailable. Retry the read.';
  await page.evaluate((text) => {
    (window as unknown as { app: App }).app.showToast(text, 'error', { duration: 0 });
  }, message);
  const toast = page.locator('.toast.show').filter({ hasText: message });
  await toast.waitFor();
  const top = await page.locator('.toast-container').evaluate((element) => element.getBoundingClientRect().top);
  expect(top).toBeGreaterThanOrEqual(bannerBottom);
  return async () => {
    await toast.getByRole('button', { name: 'Dismiss' }).click();
    await toast.waitFor({ state: 'detached' });
  };
}

async function visible(page: Page) {
  const banner = page.getByRole('alert').filter({ hasText: 'App state saving is blocked' });
  await expect(banner.isVisible()).resolves.toBe(true);
  const takeGeometry = () => banner.evaluate((element) => {
    const rect = element.getBoundingClientRect();
    const center = document.elementFromPoint(rect.x + rect.width / 2, rect.y + rect.height / 2);
    return {
      top: rect.top,
      left: rect.left,
      right: rect.right,
      bottom: rect.bottom,
      width: innerWidth,
      height: innerHeight,
      unobscured: !!center && element.contains(center),
      overflow: document.documentElement.scrollWidth > document.documentElement.clientWidth,
    };
  });
  await expect.poll(async () => (await takeGeometry()).unobscured).toBe(true);
  const geometry = await takeGeometry();
  expect(geometry.top).toBeGreaterThanOrEqual(0);
  expect(geometry.left).toBeGreaterThanOrEqual(0);
  expect(geometry.right).toBeLessThanOrEqual(geometry.width);
  expect(geometry.bottom).toBeLessThanOrEqual(geometry.height);
  expect(geometry.overflow).toBe(false);
  expect(await banner.textContent()).toContain('Recent changes may already be saved');
  return banner;
}

it('keeps an actual publication warning visible in phone and desktop chat/Company views across stale init', async () => {
  vi.resetModules();
  const office = await createIsolatedOffice();
  const browser = await chromium.launch({ headless: true, executablePath, chromiumSandbox: true });
  const contexts: BrowserContext[] = [],
    pages: Page[] = [],
    blocked: string[] = [],
    errors: string[] = [];
  const writes: string[] = [];
  try {
    const employees = await office.seedStoppedEmployees();
    const owner = await browser.newContext({ viewport: { width: 320, height: 640 } });
    contexts.push(owner);
    await contextFor(owner, office.origin(), blocked);
    const phone = await owner.newPage();
    pages.push(phone);
    phone.on('pageerror', (error) => errors.push(error.message));
    await observeOffice(phone, 'state-publication-phone');
    await claimOwner(phone, office.origin(), 'fixture-owner', 'Synthetic-' + randomBytes(18).toString('hex'));
    const desktopContext = await browser.newContext({
      viewport: { width: 1280, height: 800 },
      storageState: { cookies: (await owner.storageState()).cookies, origins: [] },
    });
    contexts.push(desktopContext);
    await contextFor(desktopContext, office.origin(), blocked);
    const desktop = await desktopContext.newPage();
    pages.push(desktop);
    desktop.on('pageerror', (error) => errors.push(error.message));
    await observeOffice(desktop, 'state-publication-desktop');
    await desktop.goto(office.origin());
    await requireOfficeReady(desktop);
    const clientIds = await Promise.all(
      pages.map((page) => page.evaluate(() => (window as unknown as { app: { _clientId: string } }).app._clientId))
    );
    expect(new Set(clientIds).size).toBe(2); // Independent devices share auth, not browser-local input/device state.
    const sibling = await owner.newPage(); // Genuine same-context tab shares the original browser localStorage.
    pages.push(sibling);
    sibling.on('pageerror', (error) => errors.push(error.message));
    await observeOffice(sibling, 'state-publication-same-browser-tab');
    await sibling.goto(office.origin());
    await requireOfficeReady(sibling);
    expect(await sibling.evaluate(() => (window as unknown as { app: { _clientId: string } }).app._clientId)).toBe(
      clientIds[0]
    );
    await sibling.evaluate(() =>
      (window as unknown as { reverieChat: { openCompany(section: string): Promise<void> } }).reverieChat.openCompany(
        'people'
      )
    );
    const selection = (page: Page) =>
      page.evaluate(() => {
        const scope = window as unknown as {
          app: { activeSessionId: string | null };
          reverieChat: { view: string; embed: string | null; roomId: string | null };
        };
        return {
          view: scope.reverieChat.view,
          embed: scope.reverieChat.embed ?? null,
          roomId: scope.reverieChat.roomId ?? null,
          session: scope.app.activeSessionId ?? null,
        };
      });
    const selectedViews = await Promise.all(pages.map(selection));
    expect(selectedViews[2].embed).toBe('company');
    expect(selectedViews[0].embed).not.toBe('company');
    for (const page of pages) {
      expect(await page.locator('#statePublicationBanner').isVisible()).toBe(false);
      page.on('request', (request) => {
        const url = new URL(request.url());
        if (request.method() !== 'GET' && request.method() !== 'HEAD' && url.pathname !== '/api/crash-diag')
          writes.push(request.method() + ' ' + url.pathname);
      });
    }
    const snapshotResponse = await owner.request.get(office.origin() + '/api/status');
    const snapshotBody = await snapshotResponse.json();
    const oldSnapshot = snapshotBody.data ?? snapshotBody;
    const { getStore } = await import('../src/state-store.js');
    const store = getStore();
    vi.mocked(stateFile.publishStateFile).mockImplementationOnce((...args) => {
      writer.publishStateFile(...args);
      throw new StateFileWriteError(true, new Error('PRIVATE_STATE_PUBLICATION_BROWSER_EVIDENCE'));
    });
    await expect(store.commitCronWatch(() => {})).rejects.toMatchObject({ code: 'STATE_PUBLICATION_UNCONFIRMED' });
    for (const page of pages) await page.locator('#statePublicationBanner:not([hidden])').waitFor({ timeout: 5_000 });
    expect(await Promise.all(pages.map(selection))).toEqual(selectedViews); // Real same-browser tabs keep independent view selection.
    for (const [index, page] of pages.entries()) {
      const label = index === 0 ? 'phone' : index === 1 ? 'desktop' : 'same-browser-tab';
      const width = page.viewportSize()!.width;
      await page.locator('#statePublicationBanner:not([hidden])').waitFor({ timeout: 5_000 });
      await visible(page); // Reached by the original server's actual SSE notification, not a client dispatch.
      await paint(page);
      if (artifacts) {
        await mkdir(artifacts, { recursive: true });
        await page.screenshot({ path: join(artifacts, label + '-chat-' + width + '.png') });
      }
      await page.evaluate(() => {
        (window as unknown as { reverieChat: { openCompany(section: string): Promise<void> } }).reverieChat.openCompany(
          'people'
        );
      });
      await page.locator('.ca-root:visible').waitFor();
      await visible(page);
      const contentTop = await page.locator('.ca-root').evaluate((element) => element.getBoundingClientRect().top);
      const bannerBottom = await page
        .locator('#statePublicationBanner')
        .evaluate((element) => element.getBoundingClientRect().bottom);
      expect(contentTop).toBeGreaterThanOrEqual(bannerBottom - 1);
      const dismiss = await holdToastBelowWarning(page, bannerBottom);
      await visible(page);
      await dismiss();
      const contentBottom = await page
        .locator('.ca-root')
        .evaluate((element) => element.getBoundingClientRect().bottom);
      expect(contentBottom).toBeLessThanOrEqual(page.viewportSize()!.height + 1);
      await paint(page);
      if (artifacts) await page.screenshot({ path: join(artifacts, label + '-company-' + width + '.png') });
      await page.getByRole('button', { name: 'Company settings', exact: true }).click();
      const settings = page.getByRole('dialog', { name: 'Company settings', exact: true });
      const ownerDraft = settings.getByLabel('Owner display name', { exact: true });
      await ownerDraft.waitFor({ state: 'attached' });
      await settings.getByRole('tab', { name: 'Company', exact: true }).click();
      await ownerDraft.fill('Unsubmitted owner draft');
      await ownerDraft.focus();
      await visible(page);
      for (const control of [
        settings.locator('h2'),
        settings.getByRole('button', { name: 'Close company settings', exact: true }),
        ownerDraft,
      ]) {
        const rect = await control.boundingBox();
        expect(rect).not.toBeNull();
        expect(rect!.y).toBeGreaterThanOrEqual(bannerBottom - 1);
        expect(rect!.y + rect!.height).toBeLessThanOrEqual(page.viewportSize()!.height);
      }
      expect(await ownerDraft.inputValue()).toBe('Unsubmitted owner draft');
      expect(await ownerDraft.evaluate((element) => document.activeElement === element)).toBe(true);
      if (artifacts) await page.screenshot({ path: join(artifacts, label + '-settings-' + width + '.png') });
      await settings.getByRole('button', { name: 'Close company settings', exact: true }).click();
      await page.getByRole('button', { name: 'Edit profile for ' + employees[0].name, exact: true }).click();
      const profile = page.getByRole('dialog', { name: 'Edit profile: ' + employees[0].name, exact: true });
      const roleDraft = profile.getByLabel('Role title', { exact: true });
      await roleDraft.fill('Unsubmitted profile draft');
      await profile.getByRole('tab', { name: 'Permissions', exact: true }).click();
      const permission = profile.getByRole('checkbox').first();
      await permission.focus();
      await visible(page);
      const closeProfile = profile.getByRole('button', { name: 'Close profile for ' + employees[0].name, exact: true });
      for (const control of [profile.locator('h2'), closeProfile, permission]) {
        const rect = await control.boundingBox();
        expect(rect).not.toBeNull();
        expect(rect!.y).toBeGreaterThanOrEqual(bannerBottom - 1);
        expect(rect!.y + rect!.height).toBeLessThanOrEqual(page.viewportSize()!.height);
      }
      expect(await roleDraft.inputValue()).toBe('Unsubmitted profile draft');
      expect(await permission.evaluate((element) => document.activeElement === element)).toBe(true);
      if (artifacts) await page.screenshot({ path: join(artifacts, label + '-permissions-' + width + '.png') });

      // Generic native-dialog composition: insert the new fixture before the
      // actual profile, then show it above that profile without moving any open dialog.
      const nativeOrder = await page.evaluate(() => {
        const profile = document.querySelector('dialog.ca-expert-profile');
        if (!profile?.matches(':modal')) throw new Error('Actual profile must remain native modal');
        const upper = document.createElement('dialog');
        upper.className = 'ca-dialog';
        upper.setAttribute('aria-label', 'Native top-layer ordering fixture');
        const label = document.createElement('label');
        label.textContent = 'Native top-layer draft';
        const input = document.createElement('input');
        input.value = 'Original top-layer draft';
        label.append(input);
        const close = document.createElement('button');
        close.textContent = 'Close native ordering fixture';
        close.addEventListener('click', () => upper.close());
        upper.addEventListener('close', () => upper.remove());
        upper.append(label, close);
        document.body.insertBefore(upper, profile);
        upper.showModal();
        input.focus();
        return {
          bothModal: upper.matches(':modal') && profile.matches(':modal'),
          focused: document.activeElement === input,
          order: [...document.querySelectorAll('dialog:modal')].map((dialog) => dialog.getAttribute('aria-label')),
        };
      });
      expect(nativeOrder).toEqual({
        bothModal: true,
        focused: true,
        order: ['Native top-layer ordering fixture', 'Edit profile: ' + employees[0].name],
      });
      if (artifacts) await writeFile(join(artifacts, label + '-native-order.json'), JSON.stringify(nativeOrder));
      const upperDraft = page
        .getByRole('dialog', { name: 'Native top-layer ordering fixture', exact: true })
        .getByLabel('Native top-layer draft', { exact: true });
      await visible(page);
      expect(await upperDraft.inputValue()).toBe('Original top-layer draft');
      expect(await upperDraft.evaluate((element) => document.activeElement === element)).toBe(true);
      expect(await roleDraft.inputValue()).toBe('Unsubmitted profile draft');
      if (artifacts) await page.screenshot({ path: join(artifacts, label + '-native-order-' + width + '.png') });
      await page.getByRole('button', { name: 'Close native ordering fixture', exact: true }).click();
      await visible(page);
      await closeProfile.click();
      await page.evaluate(() =>
        (window as unknown as { reverieChat: { setView(view: string): void } }).reverieChat.setView('debug')
      );
      await visible(page);
      for (const control of [page.locator('.ca-back'), page.locator('.app > .main')]) {
        const rect = await control.boundingBox();
        expect(rect).not.toBeNull();
        expect(rect!.y).toBeGreaterThanOrEqual(bannerBottom - 1);
        expect(rect!.y + rect!.height).toBeLessThanOrEqual(page.viewportSize()!.height + 1);
      }
      const debugBottom = await page.locator('.app').evaluate((element) => element.getBoundingClientRect().bottom);
      expect(debugBottom).toBeLessThanOrEqual(page.viewportSize()!.height + 1);
      if (artifacts) await page.screenshot({ path: join(artifacts, label + '-debug-' + width + '.png') });
      await page.evaluate(() =>
        (window as unknown as { reverieChat: { setView(view: string): void } }).reverieChat.setView('chat')
      );
      await visible(page);
      await page.evaluate((snapshot) => {
        const app = (window as unknown as { app: App }).app;
        app.eventSource.dispatchEvent(new MessageEvent('init', { data: JSON.stringify(snapshot) }));
        app.eventSource.dispatchEvent(
          new MessageEvent('state:publicationHeld', {
            data: JSON.stringify({ version: 1, kind: 'no-hold-observed' }),
          })
        );
        app.eventSource.dispatchEvent(
          new MessageEvent('init', { data: JSON.stringify({ ...snapshot, statePublication: false }) })
        );
      }, oldSnapshot);
      await visible(page);
    }
    const keys = await Promise.all(
      pages.map((page) =>
        page.evaluate(() =>
          new URL((window as unknown as { app: App }).app.eventSource.url).searchParams.get('clientId')
        )
      )
    );
    expect(new Set(keys).size).toBe(3);
    for (const page of pages) {
      const originalKey = await page.evaluate(() =>
        new URL((window as unknown as { app: App }).app.eventSource.url).searchParams.get('clientId')
      );
      await page.evaluate(() => (window as unknown as { app: App }).app._updateSseSubscription(null));
      const staleHandlersPreserveSuccessor = await page.evaluate(() => {
        const app = (window as unknown as { app: App }).app;
        const predecessor = app.eventSource,
          oldOpen = predecessor.onopen,
          oldError = predecessor.onerror;
        const oldNonce = new URL(predecessor.url).searchParams.get('streamNonce');
        app.connectSSE();
        const successor = app.eventSource;
        oldOpen?.call(predecessor, new Event('open'));
        oldError?.call(predecessor, new Event('error'));
        return (
          app.eventSource === successor &&
          successor.readyState !== EventSource.CLOSED &&
          new URL(successor.url).searchParams.get('streamNonce') !== oldNonce
        );
      });
      expect(staleHandlersPreserveSuccessor).toBe(true);
      await requireOfficeReady(page);
      expect(
        await page.evaluate(() =>
          new URL((window as unknown as { app: App }).app.eventSource.url).searchParams.get('clientId')
        )
      ).toBe(originalKey);
      await visible(page);
    }
    expect(Object.keys(store.getSessions())).toEqual([]);
    // Presence, subscriptions and window state can refresh. No application write is replayed.
    const streamMetadata = new Set([
      'POST /api/office/presence',
      'POST /api/events/subscribe',
      'PUT /api/subagent-window-states',
    ]);
    expect(writes.filter((write) => !streamMetadata.has(write))).toEqual([]);
    expect(errors).toEqual([]);
    expect(blocked).toEqual([]);
    await office.assertNoRunningIntent();
  } catch (error) {
    if (artifacts) {
      await mkdir(artifacts, { recursive: true });
      const states = await Promise.all(
        pages.map((page) =>
          page.evaluate(() => {
            const scope = window as unknown as {
              app: App & {
                _clientId: string;
                _wsTabNonce: string;
                _statePublicationHoldObserved?: boolean;
                _sseHandlerWrappers?: Map<string, unknown>;
              };
            };
            const banner = document.getElementById('statePublicationBanner');
            return {
              deviceId: scope.app._clientId,
              pageNonce: scope.app._wsTabNonce,
              streamKey: new URL(scope.app.eventSource.url).searchParams.get('clientId'),
              streamState: scope.app.eventSource.readyState,
              registered: scope.app._sseHandlerWrappers?.has('state:publicationHeld'),
              observed: scope.app._statePublicationHoldObserved ?? false,
              bannerHidden: banner?.hidden,
              bannerDisplay: banner ? getComputedStyle(banner).display : null,
              ancestors: (() => {
                const rows = [];
                for (let node: Element | null = banner; node; node = node.parentElement) {
                  rows.push({
                    tag: node.tagName,
                    id: node.id,
                    class: node.className,
                    display: getComputedStyle(node).display,
                    open: node.getAttribute('open'),
                    style: node.getAttribute('style'),
                  });
                }
                return rows;
              })(),
              dialogs: [...document.querySelectorAll('dialog')].map((dialog) => ({
                name: dialog.getAttribute('aria-label'),
                open: dialog.open,
              })),
            };
          })
        )
      );
      await writeFile(
        join(artifacts, 'failure-state.json'),
        JSON.stringify({ states, errors, writes, blocked }, null, 2)
      );
      for (const [index, page] of pages.entries())
        await page.screenshot({ path: join(artifacts, 'failure-' + index + '.png') });
    }
    throw error;
  } finally {
    vi.mocked(stateFile.publishStateFile).mockImplementation(writer.publishStateFile);
    for (const page of pages) await closeCoveredPage(page);
    for (const context of contexts) await closeCoveredContext(context);
    await closeCoveredBrowser(browser);
    await office.close();
  }
}, 60_000);

it('keeps the genuine Config publication failure visible above Terminal settings without losing its independent draft', async () => {
  vi.resetModules();
  const office = await createIsolatedOffice();
  const browser = await chromium.launch({ headless: true, executablePath, chromiumSandbox: true });
  const contexts: BrowserContext[] = [],
    pages: Page[] = [],
    blocked: string[] = [],
    errors: string[] = [];
  try {
    const phoneContext = await browser.newContext({ viewport: { width: 320, height: 640 } });
    contexts.push(phoneContext);
    await contextFor(phoneContext, office.origin(), blocked);
    const phone = await phoneContext.newPage();
    pages.push(phone);
    phone.on('pageerror', (error) => errors.push(error.message));
    await observeOffice(phone, 'config-held-phone');
    await claimOwner(phone, office.origin(), 'fixture-owner', 'Synthetic-' + randomBytes(18).toString('hex'));
    const desktopContext = await browser.newContext({
      viewport: { width: 1280, height: 800 },
      storageState: { cookies: (await phoneContext.storageState()).cookies, origins: [] },
    });
    contexts.push(desktopContext);
    await contextFor(desktopContext, office.origin(), blocked);
    const desktop = await desktopContext.newPage();
    pages.push(desktop);
    desktop.on('pageerror', (error) => errors.push(error.message));
    await observeOffice(desktop, 'config-held-desktop');
    await desktop.goto(office.origin());
    await requireOfficeReady(desktop);
    for (const page of pages) {
      await page.evaluate(() =>
        (window as unknown as { reverieChat: { openPage(name: string): Promise<void> } }).reverieChat.openPage('office')
      );
      await page.getByRole('button', { name: 'Open terminal settings', exact: true }).click();
      await page.locator('#appSettingsSearch').fill('display name');
      await page.locator('#appSettingsDisplayName').fill('Unsaved independent settings draft');
    }
    const store = office.currentServer()['store'];
    const before = store.getConfig().maxConcurrentSessions;
    let lost = false;
    vi.mocked(stateFile.publishStateFile).mockImplementation((...args) => {
      writer.publishStateFile(...args);
      if (!lost && args[0] === store['filePath']) {
        lost = true;
        throw new StateFileWriteError(true, new Error('Synthetic Config commit answer lost'));
      }
    });
    const result = await phone.request.put(office.origin() + '/api/config', {
      headers: { Origin: office.origin() },
      data: { maxConcurrentSessions: before + 1 },
    });
    expect(result.status()).toBe(503);
    expect(lost).toBe(true);
    expect((await phone.request.get(office.origin() + '/api/config')).status()).toBe(503);
    for (const page of pages) {
      const warning = page.locator('#statePublicationBanner');
      await warning.waitFor({ state: 'visible' });
      await paint(page);
      const close = page.getByRole('button', { name: 'Close app settings', exact: true });
      const warningBox = await warning.boundingBox(),
        closeBox = await close.boundingBox();
      expect(warningBox).not.toBeNull();
      expect(closeBox).not.toBeNull();
      const dismiss = await holdToastBelowWarning(page, warningBox!.y + warningBox!.height);
      if (artifacts) {
        await mkdir(artifacts, { recursive: true });
        await page.screenshot({
          path: join(artifacts, 'config-held-terminal-settings-' + page.viewportSize()!.width + '.png'),
        });
      }
      expect(closeBox!.y).toBeGreaterThanOrEqual(warningBox!.y + warningBox!.height);
      expect(
        await close.evaluate((element) => {
          const r = element.getBoundingClientRect();
          return element.contains(document.elementFromPoint(r.x + r.width / 2, r.y + r.height / 2));
        })
      ).toBe(true);
      expect(await page.locator('#appSettingsDisplayName').inputValue()).toBe('Unsaved independent settings draft');
      expect(await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth)).toBe(true);
      await dismiss();
      await close.click();
    }
    await office.assertNoRunningIntent();
    expect(blocked).toEqual([]);
    expect(errors).toEqual([]);
  } finally {
    vi.mocked(stateFile.publishStateFile).mockImplementation(writer.publishStateFile);
    for (const page of pages) await closeCoveredPage(page);
    for (const context of contexts) await closeCoveredContext(context);
    await closeCoveredBrowser(browser);
    await office.close();
  }
}, 60_000);

it('reconciles a Rust owner mux incident after a lost HTTP reply and ignores an older acknowledgement', async () => {
  vi.resetModules();
  // The Rust publisher tests exercise actual file writes, held incidents and repair admission. This browser
  // test supplies the owner's terminal-lane observations so it can control the arrival of each real HTTP reply.
  const { LaneRegistry } = await import('../src/rust-front/mux-registry.js');
  const { TerminalLane } = await import('../src/rust-front/terminals.js');
  const readMetadata = LaneRegistry.prototype.metadata;
  const listeners = new Set<(status: Record<string, unknown>) => void>();
  let observed: MuxMetadataPublicationStatus | undefined;
  let ordinal = 0;
  const publishStatus = (status: MuxMetadataPublicationStatus) => {
    observed = status;
    for (const listener of listeners) listener({ ...status });
  };
  const metadata = vi.spyOn(LaneRegistry.prototype, 'metadata').mockImplementation(function (this: LaneRegistry) {
    const actual = readMetadata.call(this);
    return observed ? { ...actual, status: observed } : actual;
  });
  const subscription = vi.spyOn(TerminalLane.prototype, 'onMuxMetadata').mockImplementation((listener) => {
    listeners.add(listener);
    return () => listeners.delete(listener);
  });
  const repair = vi.spyOn(TerminalLane.prototype, 'muxRepair').mockImplementation(async (writerId, incidentId) => {
    if (observed?.kind !== 'unconfirmed' || observed.writerId !== writerId || observed.incidentId !== incidentId)
      return { kind: 'changed' };
    const receipt = {
      version: 1,
      writerId,
      kind: 'reconciled',
      repairedIncidentId: incidentId,
      repairedThrough: observed.incidentOrdinal,
    } as const;
    publishStatus(receipt);
    return { kind: 'reconciled', receipt: { ...receipt } };
  });
  const office = await createIsolatedOffice();
  const browser = await chromium.launch({ headless: true, executablePath, chromiumSandbox: true });
  const contexts: BrowserContext[] = [],
    pages: Page[] = [],
    blocked: string[] = [],
    errors: string[] = [];
  const { TmuxManager } = await import('../src/tmux-manager.js');
  let releaseOldReply = () => {};
  try {
    await office.seedStoppedEmployees();
    // Seeding restarts the owned server; capture the actual current writer only afterwards.
    const manager = office.currentServer()['mux'];
    if (!(manager instanceof TmuxManager)) throw Error('Expected actual fixture tmux metadata owner');
    const owner = await browser.newContext({ viewport: { width: 320, height: 640 } });
    contexts.push(owner);
    await contextFor(owner, office.origin(), blocked);
    const phone = await owner.newPage();
    pages.push(phone);
    phone.on('pageerror', (error) => errors.push(error.message));
    await observeOffice(phone, 'mux-metadata-phone');
    await claimOwner(phone, office.origin(), 'fixture-owner', 'Synthetic-' + randomBytes(18).toString('hex'));
    const desktopContext = await browser.newContext({
      viewport: { width: 1280, height: 800 },
      storageState: { cookies: (await owner.storageState()).cookies, origins: [] },
    });
    contexts.push(desktopContext);
    await contextFor(desktopContext, office.origin(), blocked);
    const desktop = await desktopContext.newPage();
    pages.push(desktop);
    desktop.on('pageerror', (error) => errors.push(error.message));
    await observeOffice(desktop, 'mux-metadata-desktop');
    await desktop.goto(office.origin());
    await requireOfficeReady(desktop);
    const dataDirectory = (await import('../src/config/instance.js')).getDataDir();
    const before = await asyncFs.readFile(join(dataDirectory, 'company.json'), 'utf8');
    const writerId = manager.getMuxMetadataPublicationStatus().writerId;
    const announceIncident = () => {
      const incidentOrdinal = String(++ordinal);
      publishStatus({ version: 1, writerId, kind: 'unconfirmed', incidentId: randomUUID(), incidentOrdinal });
    };
    announceIncident();
    const first = manager.getMuxMetadataPublicationStatus();
    if (first.kind !== 'unconfirmed') throw Error('Expected the actual original incident');
    const status = await phone.request.get(office.origin() + '/api/status');
    expect(status.status()).toBe(200);
    const body = await status.json();
    expect(body.data.muxMetadataPublication).toEqual(first);
    expect(body.data.statePublication).toEqual({ version: 1, kind: 'no-hold-observed' });
    const outsider = await browser.newContext();
    contexts.push(outsider);
    const denied = await outsider.request.post(office.origin() + '/api/mux/metadata/reconcile', {
      headers: { Origin: office.origin() },
      data: { writerId: first.writerId, expectedIncidentId: first.incidentId },
    });
    expect(denied.status()).toBe(401);
    expect(repair).not.toHaveBeenCalled();
    expect(
      (
        await phone.request.post(office.origin() + '/api/mux/metadata/reconcile', {
          headers: { Origin: office.origin() },
          data: { writerId: randomUUID(), expectedIncidentId: first.incidentId },
        })
      ).status()
    ).toBe(409);
    expect(manager.getMuxMetadataPublicationStatus()).toEqual(first);
    const repairCallsBeforeRetry = repair.mock.calls.length;
    for (const page of pages) {
      const notice = page.locator('#muxMetadataPublicationNotice');
      await notice.waitFor({ state: 'visible' });
      await paint(page);
      const bounds = await notice.boundingBox(),
        viewport = page.viewportSize()!;
      expect(bounds).not.toBeNull();
      expect(bounds!.y).toBeGreaterThanOrEqual(0);
      expect(bounds!.y + bounds!.height).toBeLessThanOrEqual(viewport.height);
      expect(await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth)).toBe(true);
      if (artifacts) {
        await mkdir(artifacts, { recursive: true });
        await page.screenshot({ path: join(artifacts, `mux-metadata-unconfirmed-${viewport.width}.png`) });
      }
      await page.evaluate(() =>
        (
          window as unknown as {
            reverieChat: {
              openCompany(section: string): Promise<void>;
            };
          }
        ).reverieChat.openCompany('people')
      );
      await page.getByRole('button', { name: 'Company settings', exact: true }).click();
      const settings = page.getByRole('dialog', { name: 'Company settings', exact: true });
      const draft = settings.getByLabel('Owner display name', { exact: true });
      await draft.waitFor({ state: 'attached' });
      await settings.getByRole('tab', { name: 'Company', exact: true }).click();
      await draft.fill('Unsubmitted metadata-warning draft');
      await draft.focus();
      await paint(page);
      const banner = page.locator('#statePublicationBanner');
      const bannerBounds = await banner.boundingBox();
      expect(bannerBounds).not.toBeNull();
      expect(await banner.evaluate((element) => element.scrollHeight <= element.clientHeight)).toBe(true);
      for (const name of ['Refresh metadata status', 'Reconcile current metadata']) {
        const bounds = await banner.getByRole('button', { name, exact: true }).boundingBox();
        expect(bounds).not.toBeNull();
        expect(bounds!.y).toBeGreaterThanOrEqual(bannerBounds!.y);
        expect(bounds!.y + bounds!.height).toBeLessThanOrEqual(bannerBounds!.y + bannerBounds!.height);
        expect(bounds!.y + bounds!.height).toBeLessThanOrEqual(viewport.height);
      }
      const bannerBottom = bannerBounds!.y + bannerBounds!.height;
      for (const control of [
        settings.locator('h2'),
        draft,
        settings.getByRole('button', { name: 'Close company settings', exact: true }),
      ]) {
        const bounds = await control.boundingBox();
        expect(bounds!.y).toBeGreaterThanOrEqual(bannerBottom - 1);
        expect(bounds!.y + bounds!.height).toBeLessThanOrEqual(viewport.height);
      }
      if (artifacts) await page.screenshot({ path: join(artifacts, `mux-metadata-settings-${viewport.width}.png`) });
    }
    // Close only this browser's original read stream so a lost POST reply cannot
    // be mistaken for a delivered repair receipt. Desktop still observes real SSE.
    await phone.evaluate(() => (window as unknown as { app: App }).app.eventSource.close());
    let writes = 0;
    const repairPath = '**/api/mux/metadata/reconcile';
    await phone.route(repairPath, async (route) => {
      writes++;
      const response = await route.fetch();
      expect(response.status()).toBe(200);
      await route.abort('failed');
      await response.dispose();
    });
    await phone.getByRole('button', { name: 'Reconcile current metadata', exact: true }).click();
    await expect
      .poll(() => phone.locator('#muxMetadataPublicationResult').textContent())
      .toContain('may already have saved');
    expect(writes).toBe(1);
    expect(await phone.locator('#muxMetadataPublicationNotice').isVisible()).toBe(true);
    await expect.poll(() => desktop.locator('#statePublicationBanner').isVisible()).toBe(false);
    await phone.getByRole('button', { name: 'Refresh metadata status', exact: true }).click();
    await expect.poll(() => phone.locator('#statePublicationBanner').isVisible()).toBe(false);
    expect(writes).toBe(1); // Readback never republishes the lost original request.
    expect(repair).toHaveBeenCalledTimes(repairCallsBeforeRetry + 1);
    expect(
      await phone
        .getByRole('dialog', { name: 'Company settings', exact: true })
        .getByLabel('Owner display name', { exact: true })
        .inputValue()
    ).toBe('Unsubmitted metadata-warning draft');
    await phone.getByRole('button', { name: 'Close company settings', exact: true }).click();
    await phone.unroute(repairPath);
    await phone.reload();
    await requireOfficeReady(phone);
    announceIncident();
    await phone.locator('#muxMetadataPublicationNotice').waitFor({ state: 'visible' });
    let replyReady!: () => void;
    const ready = new Promise<void>((resolve) => {
      replyReady = resolve;
    });
    const heldReply = new Promise<void>((resolve) => {
      releaseOldReply = resolve;
    });
    await phone.route(repairPath, async (route) => {
      writes++;
      const response = await route.fetch();
      expect(response.status()).toBe(200);
      replyReady();
      await heldReply;
      await route.fulfill({ response });
      await response.dispose();
    });
    await phone.getByRole('button', { name: 'Reconcile current metadata', exact: true }).click();
    await ready;
    announceIncident(); // New incident on the same writer after the earlier known repair.
    const latest = manager.getMuxMetadataPublicationStatus();
    if (latest.kind !== 'unconfirmed') throw Error('Expected the new original incident');
    await expect
      .poll(() =>
        phone.evaluate(
          () =>
            (
              window as unknown as {
                app: { _muxMetadataIncident?: { incidentId: string } };
              }
            ).app._muxMetadataIncident?.incidentId
        )
      )
      .toBe(latest.incidentId);
    releaseOldReply();
    await expect
      .poll(() =>
        phone.evaluate(
          () =>
            !!(
              window as unknown as {
                app: { _muxMetadataNoticeFlight?: unknown };
              }
            ).app._muxMetadataNoticeFlight
        )
      )
      .toBe(false);
    expect(await phone.locator('#muxMetadataPublicationNotice').isVisible()).toBe(true);
    expect(manager.getMuxMetadataPublicationStatus()).toEqual(latest);
    expect(writes).toBe(2);
    // A successful metadata repair cannot clear the independent original main-state fence.
    const { getStore } = await import('../src/state-store.js');
    vi.mocked(stateFile.publishStateFile).mockImplementationOnce((...args) => {
      writer.publishStateFile(...args);
      throw new StateFileWriteError(true, new Error('Synthetic original main-state answer lost'));
    });
    await expect(getStore().commitCronWatch(() => {})).rejects.toMatchObject({ code: 'STATE_PUBLICATION_UNCONFIRMED' });
    await phone.locator('#mainStatePublicationNotice').waitFor({ state: 'visible' });
    const compoundBounds = await phone.locator('#statePublicationBanner').boundingBox();
    expect(compoundBounds!.y + compoundBounds!.height).toBeLessThanOrEqual(640);
    if (artifacts) await phone.screenshot({ path: join(artifacts, 'mux-and-main-unconfirmed-320.png') });
    await phone.getByRole('button', { name: 'Reconcile current metadata', exact: true }).click();
    await expect.poll(() => phone.locator('#muxMetadataPublicationNotice').isVisible()).toBe(false);
    expect(await phone.locator('#mainStatePublicationNotice').isVisible()).toBe(true);
    expect(await phone.locator('#statePublicationBanner').isVisible()).toBe(true);
    expect(getStore().getStatePublicationStatus()).toEqual({ version: 1, kind: 'unconfirmed' });
    expect(writes).toBe(3);
    expect(await asyncFs.readFile(join(dataDirectory, 'company.json'), 'utf8')).toBe(before);
    await office.assertNoRunningIntent();
    expect(errors).toEqual([]);
    expect(blocked).toEqual([]);
  } finally {
    releaseOldReply();
    vi.mocked(stateFile.publishStateFile).mockImplementation(writer.publishStateFile);
    repair.mockRestore();
    subscription.mockRestore();
    metadata.mockRestore();
    for (const page of pages) await closeCoveredPage(page);
    for (const context of contexts) await closeCoveredContext(context);
    await closeCoveredBrowser(browser);
    await office.close();
  }
}, 60_000);
