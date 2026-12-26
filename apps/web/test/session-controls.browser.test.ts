/** Shipped console controls in Chromium. Synthetic tabs never start a provider. */
import { randomBytes } from 'node:crypto';
import { readFile } from 'node:fs/promises';
import { afterAll, afterEach, beforeAll, beforeEach, expect, it } from 'vitest';
import { chromium, type Browser, type BrowserContext, type Page } from 'playwright';
import { createIsolatedOffice, type IsolatedOffice } from './helpers/isolated-office.js';
import {
  claimOwner,
  contextFor,
  observeOffice,
  requireOfficeReady,
  closeCoveredPage,
  closeCoveredContext,
  closeCoveredBrowser,
} from './helpers/office-browser.js';

interface ControlWindow {
  selectedTab?: string;
  app: {
    sessions: Map<string, { id: string; name: string; mode: string; status: string; workingDir: string }>;
    muxSessions: { sessionId: string }[];
    runSummaryData?: { sessionName: string } | null;
    openAppSettings(): void;
    openSessionOptions(id: string): void;
    openRunSummary(id: string): Promise<void>;
    closeSessionOptions(): void;
    loadRunSummary(id: string): Promise<void>;
    refreshRunSummary(): Promise<void>;
    toggleMonitorPanel(): Promise<void>;
    selectSession(id: string): void;
  };
}

let office: IsolatedOffice;
let browser: Browser;
let context: BrowserContext;
let page: Page;
const blocked: string[] = [];
const errors: string[] = [];

beforeAll(async () => {
  office = await createIsolatedOffice();
  browser = await chromium.launch({
    headless: true,
    chromiumSandbox: true,
    executablePath: process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH,
  });
  context = await browser.newContext({ viewport: { width: 1440, height: 980 } });
  await contextFor(context, office.origin(), blocked);
  const setup = await context.newPage();
  await observeOffice(setup, 'session-controls:setup');
  await claimOwner(setup, office.origin(), 'session-owner', 'Synthetic-' + randomBytes(18).toString('hex'));
  await closeCoveredPage(setup);
}, 90_000);

beforeEach(async ({ task }) => {
  page = await context.newPage();
  await observeOffice(page, 'session-controls:' + task.name);
  page.on('pageerror', (error) => errors.push(error.message));
  await page.goto(office.origin(), { waitUntil: 'domcontentloaded' });
  await requireOfficeReady(page);
}, 30_000);

afterEach(async () => {
  if (page) await closeCoveredPage(page);
  expect(blocked.splice(0)).toEqual([]);
  expect(errors.splice(0)).toEqual([]);
});

afterAll(async () => {
  if (context) await closeCoveredContext(context);
  if (browser) await closeCoveredBrowser(browser);
  await office?.close();
}, 60_000);

async function preferences() {
  await page.evaluate(() => (window as unknown as ControlWindow).app.openAppSettings());
  await page.locator('#appSettingsModal .set-rail-item[data-section="settings-notifications"]').click();
  return page.locator('#settings-notifications input[id^="eventAutoClear"]');
}

it('saves and reloads the four independent context auto-clear preferences', async () => {
  const controls = await preferences();
  expect(await controls.count()).toBe(4);
  const state = () => controls.evaluateAll((nodes) => nodes.map((node) => (node as HTMLInputElement).checked));
  expect(await state()).toEqual([true, false, false, false]);
  for (const flags of [
    [false, true, true, false],
    [true, true, false, true],
  ]) {
    for (const [index, value] of flags.entries()) await controls.nth(index).setChecked(value);
    const [saved] = await Promise.all([
      page.waitForResponse((r) => new URL(r.url()).pathname === '/api/settings' && r.request().method() === 'PUT'),
      page.locator('#appSettingsModal .set-foot').getByRole('button', { name: 'Save', exact: true }).click(),
    ]);
    expect(saved.ok()).toBe(true);
    const [enabled, browser, push, audio] = flags;
    expect(saved.request().postDataJSON().notificationPreferences.eventTypes.respawn_cycle).toEqual({
      enabled,
      browser,
      push,
      audio,
    });
    await page.locator('#appSettingsModal').waitFor({ state: 'hidden' });
    await page.reload({ waitUntil: 'domcontentloaded' });
    await requireOfficeReady(page);
    await preferences();
    expect(await state()).toEqual(flags);
  }
});

async function options(id: string) {
  await page.evaluate((id) => {
    const app = (window as unknown as ControlWindow).app;
    app.sessions.set(id, { id, name: id, mode: 'claude', status: 'stopped', workingDir: '/synthetic' });
    app.openSessionOptions(id);
  }, id);
}

const summary = (sessionName: string) => ({
  sessionName,
  sessionId: sessionName,
  startedAt: 1000,
  lastUpdatedAt: 5000,
  stats: {},
  events: [],
});

it('opens Limits and downloads only the summary for the selected tab', async () => {
  const loaded = await page.evaluate(() => {
    const source = Array.from(document.scripts).find(
      (script) => script.src && new URL(script.src).pathname === '/run-summary-ui.js'
    );
    return source?.defer && performance.getEntriesByName(source.src).length > 0;
  });
  expect(loaded).toBe(true);
  await page.route('**/api/sessions/second/run-summary', (route) =>
    route.fulfill({ json: { success: true, data: { summary: summary('second') } } })
  );
  await options('second');
  await page.locator('#sessionOptionsModal [data-tab="context"]').click();
  await page.locator('#sessionOptionsModal [data-tab="limits"]').click();
  expect(await page.locator('#limits-tab').isVisible()).toBe(true);
  expect(await page.locator('#context-tab').isVisible()).toBe(false);
  await page.locator('#sessionOptionsModal [data-tab="summary"]').click();
  await page.locator('#runSummarySessionInfo').filter({ hasText: 'second' }).waitFor();
  const file = page.waitForEvent('download');
  await page.getByRole('button', { name: 'Export JSON' }).click();
  const download = await file;
  expect(download.suggestedFilename()).toMatch(/^run-summary-second-.*\.json$/);
  expect(JSON.parse(await readFile(await download.path(), 'utf8'))).toEqual(summary('second'));
  expect(await page.locator('a[download^="run-summary-"]').count()).toBe(0);
});

it('discards a late summary after switching tabs and clears data on a failed refresh', async () => {
  let release!: () => void;
  const delay = new Promise<void>((resolve) => {
    release = resolve;
  });
  await page.route('**/api/sessions/first/run-summary', async (route) => {
    await delay;
    await route.fulfill({ json: { success: true, data: { summary: summary('first') } } });
  });
  await page.route('**/api/sessions/second/run-summary', (route) =>
    route.fulfill({ json: { success: true, data: { summary: summary('second') } } })
  );
  await options('first');
  const requested = page.waitForRequest('**/api/sessions/first/run-summary');
  const first = page.evaluate(() => (window as unknown as ControlWindow).app.loadRunSummary('first'));
  try {
    await requested;
    await options('second');
    await page.evaluate(() => (window as unknown as ControlWindow).app.loadRunSummary('second'));
  } finally {
    release();
    await first;
  }
  const active = () =>
    page.evaluate(() => (window as unknown as ControlWindow).app.runSummaryData?.sessionName ?? null);
  expect(await active()).toBe('second');
  await page.route('**/api/sessions/second/run-summary', (route) =>
    route.fulfill({ status: 404, json: { success: false, error: 'Session closed' } })
  );
  await page.evaluate(() => (window as unknown as ControlWindow).app.refreshRunSummary());
  expect(await active()).toBeNull();
  expect(await page.locator('#runSummarySessionInfo').textContent()).toBe('');
});

it('loads one summary per open and ignores obsolete responses for the same session', async () => {
  await options('first');
  let release!: () => void;
  const delay = new Promise<void>((resolve) => {
    release = resolve;
  });
  let requests = 0;
  await page.route('**/api/sessions/first/run-summary', async (route) => {
    const current = ++requests;
    if (current === 1) await delay;
    const data = { summary: { ...summary('first'), sessionName: 'revision-' + current } };
    await route.fulfill({ json: { success: true, data } });
  });
  const requested = page.waitForRequest('**/api/sessions/first/run-summary');
  const opening = page.evaluate(() => (window as unknown as ControlWindow).app.openRunSummary('first'));
  try {
    await requested;
    await page.evaluate(() => (window as unknown as ControlWindow).app.refreshRunSummary());
  } finally {
    release();
    await opening;
  }
  expect(requests).toBe(2);
  expect(await page.locator('#runSummarySessionInfo').textContent()).toContain('revision-2');
  await page.evaluate(() => (window as unknown as ControlWindow).app.closeSessionOptions());
  expect(await page.evaluate(() => (window as unknown as ControlWindow).app.runSummaryData)).toBeNull();
});

it('keeps a refused mux close visible and targets only the confirmed row', async () => {
  await page.goto(office.origin() + '/?legacy=1');
  await requireOfficeReady(page);
  const sessions = [
    { sessionId: 'first', name: 'Original' },
    { sessionId: 'second', name: 'Other' },
  ];
  await page.route('**/api/mux-sessions', (route) => route.fulfill({ json: { success: true, data: { sessions } } }));
  await page.route('**/api/mux-sessions/stats/start', (route) => route.fulfill({ json: { success: true } }));
  await page.evaluate(async () => {
    const app = (window as unknown as ControlWindow).app;
    await app.toggleMonitorPanel();
    app.selectSession = (id: string) => {
      (window as unknown as ControlWindow).selectedTab = id;
    };
  });
  const requests: string[] = [];
  let allowed = false;
  await page.route('**/api/sessions/first*', (route) => {
    const method = route.request().method();
    requests.push(method);
    return route.fulfill({ status: method === 'DELETE' && !allowed ? 409 : 200, json: { success: allowed } });
  });
  const rows = page.locator('#muxSessionsBody .process-item');
  const kill = rows.filter({ hasText: 'Original' }).getByTitle('Kill session');
  page.once('dialog', (dialog) => dialog.dismiss());
  await kill.click();
  expect(requests).toEqual([]);
  page.once('dialog', (dialog) => dialog.accept());
  await kill.click();
  await page.getByText('Failed to close session', { exact: true }).first().waitFor();
  expect(requests).toEqual(['DELETE', 'GET']);
  const ids = () =>
    page.evaluate(() => (window as unknown as ControlWindow).app.muxSessions.map((row) => row.sessionId));
  expect(await ids()).toEqual(['first', 'second']);
  allowed = true;
  page.once('dialog', (dialog) => dialog.accept());
  await kill.click();
  await expect.poll(ids).toEqual(['second']);
  expect(requests).toEqual(['DELETE', 'GET', 'DELETE']);
  expect(await page.evaluate(() => (window as unknown as ControlWindow).selectedTab)).toBeUndefined();
  await rows.filter({ hasText: 'Other' }).locator('.process-name').click();
  expect(await page.evaluate(() => (window as unknown as ControlWindow).selectedTab)).toBe('second');
});
