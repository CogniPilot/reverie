/** Conversation-first navigation and the minimal agent terminal in real Chromium. */
import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { afterAll, afterEach, beforeAll, describe, expect, it } from 'vitest';
import { chromium, type Browser, type Page } from 'playwright';
import { createServer, member, room } from './helpers/chat-app-harness.mjs';
import { checkTimings, pasteFixture, samples } from './helpers/action-timings.js';

const publicDir = resolve(import.meta.dirname, '../src/web/public');
const read = (name: string) => readFileSync(resolve(publicDir, name), 'utf8');
const A = '00000026-002d-4000-8000-00000000003c';
const B = '00000035-0040-4000-8000-00000000005c';

describe('minimal agent terminal in Chromium', () => {
  let browser: Browser;
  let page: Page;
  let errors: string[];
  beforeAll(async () => {
    browser = await chromium.launch({
      headless: true,
      ...(process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH
        ? { executablePath: process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH }
        : {}),
    });
  });
  afterEach(async () => {
    await page?.close();
    expect(errors).toEqual([]);
  });
  afterAll(async () => browser?.close());

  async function open(width = 1280, query = '', stored = '', secondRoom = false) {
    errors = [];
    page = await browser.newPage({ viewport: { width, height: 844 } });
    page.on('pageerror', (error) => errors.push(error.message));
    const rooms = [room('r1', 'General', [member(A, 'alpha'), member(B, 'bravo')])];
    if (secondRoom) rooms.push(room('r2', 'Projects', [member(B, 'bravo')]));
    const server = createServer(rooms);
    await page.route('http://reverie.test/api/**', async (route) => {
      const request = route.request();
      const url = new URL(request.url());
      const ok = (data: object) => route.fulfill({ json: { success: true, data } });
      if (url.pathname === '/api/company') return ok({ canManage: true, employees: [], settings: { ownerName: 'Owner' } });
      if (url.pathname === '/api/chatrooms/phone-status') return ok({ self: 'owner', canSetOwn: true });
      if (url.pathname === '/api/office/me') return ok({ person: { id: 'owner', role: 'owner', primary: true } });
      const response = await server.handle(url.pathname + url.search, {
        method: request.method(),
        body: request.postData() ? JSON.parse(request.postData()!) : undefined,
      });
      await route.fulfill({ status: response.status, json: await response.json() });
    });
    await page.route('http://reverie.test/chat-app.css', (route) =>
      route.fulfill({ contentType: 'text/css', body: read('chat-app.css') })
    );
    await page.route('http://reverie.test/chat-app.js', (route) =>
      route.fulfill({ contentType: 'application/javascript', body: read('chat-app.js') })
    );
    await page.route('http://reverie.test/board', (route) =>
      route.fulfill({ contentType: 'text/html', body: '<!doctype html><h1>Board</h1><p>Usage and resets</p>' })
    );
    await page.route('http://reverie.test/?*', (route) =>
      route.fulfill({ contentType: 'text/html', body: '<!doctype html><html><body></body></html>' })
    );
    await page.route('http://reverie.test/', (route) =>
      route.fulfill({ contentType: 'text/html', body: '<!doctype html><html><body></body></html>' })
    );
    await page.goto('http://reverie.test/' + query, { waitUntil: 'domcontentloaded' });
    await page.setContent(`<!doctype html><html><head><style>${read('styles.css')}\n${read('mobile.css')}</style></head><body>
      <div class="app">
        <header class="header"><div class="header-brand">Reverie</div><button>Settings</button><div id="sessionTabs">All sessions</div></header>
        <main class="main"><aside id="tabRail">Session rail</aside><aside id="sessionSidebar">Session list</aside>
          <div class="terminal-wrap"><div id="terminalContainer" class="terminal-container"><textarea aria-label="Terminal"></textarea></div><textarea id="cjkInput" aria-label="CJK input"></textarea></div>
          <section id="tileGrid">Tiled sessions</section><div id="webviewLayer">Web view</div><div id="welcomeOverlay">Welcome</div>
        </main>
        <div class="modal" id="appSettingsModal" style="display:none">Legacy settings</div>
      </div><svg id="connectionLines"><path d="M0 0L100 100"/></svg>
    </body></html>`);
    await page.evaluate(
      ({ stored }) => {
        if (stored) sessionStorage.setItem('reverie:view', stored);
        (window as any).ReverieUrlSession = {
          sessionIdFromFragment: (hash: string) => new URLSearchParams(hash.replace(/^#/, '')).get('session'),
        };
      },
      { stored }
    );
    await page.addScriptTag({
      content: `
        ${read('action-timing.js')}
        class ReverieApp {
          constructor() {
            this.sessions = new Map([
              ['${A}', {id:'${A}', name:'alpha', mode:'shell'}],
              ['${B}', {id:'${B}', name:'bravo', mode:'shell'}]
            ]);
            this.activeSessionId = '${B}';
            this.selected = [];
            this.toasts = [];
            this.pendingHooks = new Map();
            this._connectionStatus = 'connected';
          }
          _api(path, opts = {}) {
            return fetch(path, {method:opts.method || 'GET', headers:{'Content-Type':'application/json'},
              ...(opts.body === undefined ? {} : {body:JSON.stringify(opts.body)})});
          }
          selectSession(id) { this.activeSessionId = id; this.selected.push(id); }
          showToast(text) { this.toasts.push(text); }
          getSessionName(session) { return session.name; }
          _chatVoiceTarget() { return null; }
          _bindChatMic() {}
          setConnectionStatus(status) { this._connectionStatus = status; }
          closeSplitPane() {}
        }
        window.ReverieApp = ReverieApp;
        window.app = new ReverieApp();
        ${read('chatroom-ui.js')}
        ${read('chat-media.js')}
      `,
    });
    await page.waitForFunction(() => (window as any).reverieChat?.built);
    if (await page.evaluate(() => (window as any).reverieChat.view === 'chat')) {
      await page.waitForFunction(() => Boolean((window as any).reverieChat.room));
    }
    return server;
  }

  it('core action timings for terminal keys while the optional timing script is stalled', async () => {
    page = await browser.newPage();
    errors = [];
    page.on('pageerror', error => errors.push(error.message));
    // Use the actual script attributes and startup event. The PTY here only echoes.
    const tags = read('index.html').match(/<script\b[^>]*\bsrc="(?:vendor\/xterm\.min|action-timing)\.js"[^>]*><\/script>/g);
    expect(tags).toHaveLength(2);
    let release!: () => void;
    const blocked = new Promise<void>(resolve => { release = resolve; });
    let requested = false;
    await page.route('http://reverie.test/**', async route => {
      const path = new URL(route.request().url()).pathname;
      if (path === '/action-timing.js') {
        requested = true;
        await blocked;
        return route.fulfill({ contentType: 'application/javascript', body: read('action-timing.js') });
      }
      if (path === '/vendor/xterm.min.js')
        return route.fulfill({ contentType: 'application/javascript', body: read('vendor/xterm.min.js') });
      if (path !== '/') return route.abort();
      return route.fulfill({ contentType: 'text/html', body: `<!doctype html>
        <style>${read('vendor/xterm.css')}</style>${tags!.join('\n')}
        <div id="pane"></div>
        <script>
          document.addEventListener('DOMContentLoaded', () => {
            const term = new Terminal({ cols: 32, rows: 6 });
            term.open(document.getElementById('pane'));
            term.onData(data => term.write(data));
            term.focus();
          });
        </script>` });
    });
    const timeThroughEcho = async (input: () => Promise<void>, expected: string) => {
      const start = performance.now();
      await input();
      await page.waitForFunction(value => document.querySelector('.xterm-rows')?.textContent?.trim() === value,
        expected, { timeout: 5000 });
      return performance.now() - start;
    };
    let beforeDiagnostics: number;
    let pasteDuringStall: number;
    let navigationToEcho: number;
    try {
      const navigation = performance.now();
      await page.goto('http://reverie.test/', { waitUntil: 'domcontentloaded', timeout: 5000 });
      await expect.poll(() => requested, { timeout: 5000 }).toBe(true);
      expect(await page.evaluate(() => typeof window.ReverieTimings)).toBe('undefined');
      beforeDiagnostics = await timeThroughEcho(() => page.keyboard.type('before'), 'before');
      navigationToEcho = performance.now() - navigation;
      pasteDuringStall = await timeThroughEcho(() => pasteFixture(page, ' paste '), 'before paste');
    } finally {
      release();
    }
    await page.waitForFunction(() => Boolean(window.ReverieTimings));
    await checkTimings('terminal-startup', {
      navigationToEcho: [navigationToEcho],
      typingDuringStall: [beforeDiagnostics],
      pasteDuringStall: [pasteDuringStall],
      typingAfterLoad: [await timeThroughEcho(() => page.keyboard.type('after'), 'before paste after')],
    });
  });

  it.each([390, 1280])('core action timings for chat at %i px', async width => {
    await open(width, '', '', true);
    const input = page.locator('.ca-root .chatroom-input');
    await input.waitFor();
    await page.evaluate(() => window.ReverieTimings.reset());
    await input.click();
    const draft = 'Test message';
    await page.keyboard.type(draft, { delay: 16 });
    const edits = await samples(page, 'edit', draft.length);
    expect(await input.inputValue()).toBe(draft);
    const sendStart = performance.now();
    await page.locator('.ca-root .chatroom-send').click();
    const send = await samples(page, 'send', 1);
    expect(await input.inputValue()).toBe('');
    await page.getByText(draft, { exact: true }).first().waitFor({ timeout: 5000 });
    const sendThroughDisplay = performance.now() - sendStart;
    const navigation = await page.evaluate(async () => {
      const shell = (window as unknown as { reverieChat: {
        selectRoom(id: string): Promise<void>;
        roomId: string;
      } }).reverieChat;
      const elapsed = [];
      for (const id of ['r2', 'r1', 'r2', 'r1']) {
        const start = performance.now();
        await shell.selectRoom(id);
        if (shell.roomId !== id) throw new Error('Conversation switch did not complete');
        await new Promise<void>(resolve => requestAnimationFrame(() => requestAnimationFrame(() => resolve())));
        elapsed.push(performance.now() - start);
      }
      return elapsed;
    });
    await page.evaluate(id => {
      (window as unknown as { reverieChat: { showDebug(id: string): void } }).reverieChat.showDebug(id);
    }, A);
    const terminalView = await samples(page, 'terminalView', 1);
    expect(await page.getByRole('textbox', { name: 'Terminal', exact: true }).isVisible()).toBe(true);
    await page.getByRole('button', { name: 'Back to chat', exact: true }).click();
    const returnToChat = await samples(page, 'chatView', 1);
    expect(await input.isVisible()).toBe(true);
    await checkTimings(width < 500 ? 'chat-phone' : 'chat-desktop', {
      keyToFrame: await samples(page, 'key', draft.length),
      editToFrame: edits,
      clickToFrame: await samples(page, 'click', 3),
      send,
      sendThroughDisplay: [sendThroughDisplay],
      terminalView,
      returnToChat,
      switchConversation: await samples(page, 'room', navigation.length),
      switchThroughPaint: navigation,
    });
  });

  it('reports actual editor interactions and offers a fresh local comparison', async () => {
    await open();
    const input = page.locator('.ca-root .chatroom-input');
    await input.click();
    await page.keyboard.type('private draft');
    await samples(page, 'edit', 1);
    await page.evaluate(() => {
      const shell = (window as unknown as { reverieChat: {
        officeToolEntries(): {label: string; run(): void}[];
      } }).reverieChat;
      shell.officeToolEntries().find(row => row.label === 'Action timings')!.run();
    });
    const dialog = page.getByRole('dialog', { name: 'Action timings' });
    const rows = await dialog.innerText();
    expect(rows).toContain('Key to frame');
    expect(rows).toContain('Edit to frame');
    expect(rows).not.toContain('private draft');
    await dialog.getByRole('button', { name: 'Set baseline' }).click();
    expect(await page.evaluate(() => sessionStorage.getItem('reverie:action-p95-v1'))).toContain('"edit"');
    await dialog.getByRole('button', { name: 'Clear baseline' }).click();
    expect(await page.evaluate(() => sessionStorage.getItem('reverie:action-p95-v1'))).toBeNull();
    await dialog.getByRole('button', { name: 'Refresh' }).click();
    await dialog.getByRole('button', { name: 'Close' }).click();
    expect(await input.inputValue()).toBe('private draft');
  });

  it.each([375, 1280])('sizes the composer without forced measurements on native sizing browsers at %i px', async width => {
    await open(width);
    const dimensions = await page.evaluate(() => {
      const input = document.querySelector<HTMLTextAreaElement>('.ca-root .chatroom-input')!;
      const descriptor = Object.getOwnPropertyDescriptor(Element.prototype, 'scrollHeight')!;
      let reads = 0;
      Object.defineProperty(input, 'scrollHeight', {
        configurable: true,
        get() {
          reads++;
          return descriptor.get!.call(this);
        },
      });
      const height = (text: string) => {
        input.value = text;
        input.dispatchEvent(new InputEvent('input', { bubbles: true }));
        return input.getBoundingClientRect().height;
      };
      const small = height('a');
      const tall = height('line\n'.repeat(60));
      const shrunk = height('b');
      return { small, tall, shrunk, reads, native: CSS.supports('field-sizing', 'content'), screen: innerHeight };
    });
    expect(dimensions.small).toBeGreaterThanOrEqual(32);
    expect(dimensions.tall).toBeGreaterThan(dimensions.small);
    expect(dimensions.tall).toBeLessThanOrEqual(Math.ceil(dimensions.screen * 0.4));
    expect(dimensions.shrunk).toBe(dimensions.small);
    if (dimensions.native) expect(dimensions.reads).toBe(0);
    else expect(dimensions.reads).toBeGreaterThan(0);
  });

  it.each([
    [320, 844],
    [393, 852],
    [844, 390],
    [1280, 844],
  ])('keeps the Voice control and its panel on screen at %ix%i, with Car mode and spoken replies one tap away', async (width, height) => {
    await open(width);
    await page.setViewportSize({ width, height });
    await page.evaluate(() => {
      const app = (window as any).app;
      const shell = (window as any).reverieChat;
      const modes = new Map();
      app._speakRepliesMode = (id: string) => modes.get(id) || 'off';
      app._setSpeakReplies = (id: string, mode: string) => { if (mode === 'off') modes.delete(id); else modes.set(id, mode); };
      app.openCarMode = () => { (window as any).carOpened = true; };
      shell.room.members[0].voice = true;
      shell.renderHeader();
    });
    expect(await page.locator('.ca-head-speak').count()).toBe(0);
    const voice = page.getByRole('button', { name: 'Voice: Off', exact: true });
    await expect.poll(() => voice.isVisible()).toBe(true);
    const inside = async (selector: string) => {
      const box = (await page.locator(selector).boundingBox())!;
      expect(box.x).toBeGreaterThanOrEqual(0);
      expect(box.y).toBeGreaterThanOrEqual(0);
      expect(box.x + box.width).toBeLessThanOrEqual(width + 0.5);
      expect(box.y + box.height).toBeLessThanOrEqual(height + 0.5);
    };
    await inside('.ca-voice-btn');
    await voice.click();
    await inside('.ca-voice-panel');
    expect(await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth)).toBe(true);
    await page.getByRole('button', { name: 'Spoken replies: Replies to me', exact: true }).click();
    expect(await page.getByRole('button', { name: 'Spoken replies: Replies to me', exact: true }).getAttribute('aria-pressed')).toBe('true');
    await inside('.ca-voice-car');
    await page.getByRole('button', { name: 'Car mode', exact: true }).click();
    expect(await page.evaluate(() => (window as any).carOpened)).toBe(true);
    expect(await page.locator('.ca-voice-panel').count()).toBe(0);
  });

  it.each([1280, 390])('shows only the chosen terminal and Back to chat at %ipx', async (width) => {
    await open(width);
    const shell = page.locator('#chatApp');
    expect(await shell.isVisible()).toBe(true);
    expect(await page.getByRole('button', { name: 'Debug terminals', exact: true }).count()).toBe(0);
    await page.evaluate(() => (window as any).reverieChat.showDebug('00000026-002d-4000-8000-00000000003c'));
    await page.evaluate(() => {
      document.getElementById('appSettingsModal')!.style.display = 'block';
    });
    expect(await shell.isVisible()).toBe(false);
    expect(await page.getByRole('button', { name: 'Back to chat', exact: true }).isVisible()).toBe(true);
    expect(await page.getByRole('textbox', { name: 'Terminal', exact: true }).isVisible()).toBe(true);
    for (const selector of [
      '.header',
      '#sessionTabs',
      '#tabRail',
      '#sessionSidebar',
      '#connectionLines',
      '#appSettingsModal',
      '#tileGrid',
      '#webviewLayer',
    ]) {
      expect(await page.locator(selector).isVisible()).toBe(false);
    }
    expect(await page.evaluate(() => (window as any).app.selected)).toEqual([A]);
    const terminal = await page.locator('#terminalContainer').boundingBox();
    expect(terminal!.x).toBeGreaterThanOrEqual(0);
    expect(terminal!.x + terminal!.width).toBeLessThanOrEqual(width + 1);
    await page.getByRole('button', { name: 'Back to chat', exact: true }).click();
    expect(await shell.isVisible()).toBe(true);
    expect(await page.evaluate(() => sessionStorage.getItem('reverie:view'))).toBeNull();
  });

  it('keeps full legacy controls behind the explicit query flag', async () => {
    await open(1280, '?legacy=1');
    expect(await page.locator('html').getAttribute('data-reverie-view')).toBe('debug');
    expect(await page.locator('.header').isVisible()).toBe(true);
    expect(await page.getByRole('button', { name: 'Settings', exact: true }).isVisible()).toBe(true);
    expect(await page.locator('#sessionTabs').isVisible()).toBe(true);
  });

  it('restores a requested debug view with minimal chrome and closes tile/split views for an agent pick', async () => {
    await open(1280, '', 'debug');
    expect(await page.locator('.header').isVisible()).toBe(false);
    await page.evaluate(() => {
      const w = window as any;
      w.app._tileGrid = { open: true };
      w.app.closeTileGrid = () => {
        w.app._tileGrid.open = false;
        w.closedTiles = true;
      };
      w.app.closeSplitPane = () => {
        w.closedSplit = true;
      };
      w.reverieChat.showDebug('00000026-002d-4000-8000-00000000003c');
    });
    expect(
      await page.evaluate(() => ({ tiles: (window as any).closedTiles, split: (window as any).closedSplit }))
    ).toEqual({ tiles: true, split: true });
    expect(await page.getByRole('textbox', { name: 'Terminal', exact: true }).isVisible()).toBe(true);
  });

  it('offers Board and its usage view, while #plans opens no page', async () => {
    await open(1280, '#plans');
    expect(await page.locator('.ca-pages .ca-item').allTextContents()).toEqual([]);
    expect(await page.locator('.ca-page').count()).toBe(0);
    const gear = page.getByRole('button', { name: 'Office settings', exact: true });
    if (await gear.getAttribute('aria-expanded') !== 'true') await gear.click();
    await page.getByRole('button', { name: 'Board', exact: true }).click();
    expect(await page.locator('.ca-board-frame').getAttribute('src')).toBe('/board');
    await page.frameLocator('.ca-board-frame').getByText('Usage and resets').waitFor({ state: 'visible' });
    expect(await page.frameLocator('.ca-board-frame').getByText('Usage and resets').isVisible()).toBe(true);
  });
  it('fits the debug terminal to keyboard height and viewport panning, then restores it', async () => {
    await open(390);
    await page.evaluate(() => (window as any).reverieChat.showDebug('00000026-002d-4000-8000-00000000003c'));
    for (const [height, top, event] of [[480, 32, 'resize'], [480, 64, 'scroll'], [560, 0, 'resize'], [844, 0, 'resize']] as const) {
      await page.evaluate(({height, top, event}) => {
        const vv = window.visualViewport!;
        Object.defineProperty(vv, 'height', {value: height, configurable: true});
        Object.defineProperty(vv, 'offsetTop', {value: top, configurable: true});
        vv.dispatchEvent(new Event(event));
      }, {height, top, event});
      const main = await page.locator('.app > .main').boundingBox();
      const terminal = await page.locator('#terminalContainer').boundingBox();
      const back = await page.getByRole('button', {name:'Back to chat', exact:true}).boundingBox();
      expect(main!.y).toBeCloseTo(top + 48, 0);
      expect(main!.y + main!.height).toBeLessThanOrEqual(top + height + 1);
      expect(terminal!.y + terminal!.height).toBeLessThanOrEqual(top + height + 1);
      expect(back!.y).toBeGreaterThanOrEqual(top);
      expect(back!.y + back!.height).toBeLessThanOrEqual(top + 48);
    }
    await page.getByRole('button', {name:'Back to chat', exact:true}).click();
    expect(await page.locator('#chatApp').isVisible()).toBe(true);
  });

});
