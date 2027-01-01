/** @fileoverview Real Chromium + real WebSocket coverage for TerminalTile (Task 4 of the split-pane-sessions plan). */
import { describe, it, expect, beforeAll, afterAll, afterEach } from 'vitest';
import { chromium, type Browser, type Page } from 'playwright';
import { tmpdir } from 'node:os';
import { mkdtemp, readFile, rm, writeFile } from 'node:fs/promises';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { WebServer } from '../src/web/server.js';

import { createBehindFront } from './helpers/front.js';
import { checkTimings } from './helpers/action-timings.js';
import { terminalChromiumOptions } from './helpers/terminal-chromium.js';

describe('TerminalTile in a real browser', () => {
  let server: WebServer;
  let browser: Browser;
  let page: Page;
  let primary: string;

  beforeAll(async () => {
    server = await createBehindFront(() => new WebServer(0, false, true));
    const baseUrl = `http://localhost:${server.boundPort}`;
    browser = await chromium.launch(terminalChromiumOptions());
    page = await browser.newPage();
    // Give the main pane a session before it can auto-attach to a new secondary shell.
    await page.goto(`${baseUrl}/api/sessions`);
    primary = await createShell();
    await page.goto(baseUrl, { waitUntil: 'domcontentloaded' });
    await page.waitForFunction(() => (window as any).app?.terminal, null, { timeout: 30000 });
  }, 90000);

  afterAll(async () => {
    try {
      if (primary) await deleteShell(primary);
    } finally {
      await browser?.close();
      await server?.stop();
    }
  }, 60000);

  let shellId: string | undefined;

  async function createShell() {
    const id = await page.evaluate(async (workingDir) => {
      const created = await fetch('/api/sessions', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ workingDir, mode: 'shell' }),
      });
      if (!created.ok) throw new Error(`create failed: ${created.status} ${await created.text()}`);
      return (await created.json()).data.session.id as string;
    }, tmpdir());
    await page.evaluate(async (id) => {
      const started = await fetch(`/api/sessions/${id}/shell`, { method: 'POST' });
      if (!started.ok) throw new Error(`shell failed: ${started.status} ${await started.text()}`);
    }, id);
    return id;
  }

  async function deleteShell(id: string) {
    await page.evaluate(async (id) => {
      const deleted = await fetch(`/api/sessions/${id}`, { method: 'DELETE' });
      if (!deleted.ok) throw new Error(`cleanup failed: ${deleted.status} ${await deleted.text()}`);
    }, id);
  }

  async function startShell() {
    shellId = await createShell();
    return shellId;
  }

  afterEach(async () => {
    if (shellId) await deleteShell(shellId);
    shellId = undefined;
  });

  it('core action timings for split-pane resize and actual shell echo', async () => {
    const sessionId = await startShell();

    const result = await page.evaluate(async (id) => {
      const mount = document.createElement('div');
      mount.style.width = '400px';
      mount.style.height = '300px';
      document.body.appendChild(mount);

      const pane = new (window as any).TerminalTile(id, mount);
      const confirmed = new Promise<{cols: number; rows: number}>((resolve, reject) => {
        const timer = setTimeout(() => reject(new Error('Missing resize confirmation')), 5000);
        const receive = pane._onPtyGeometryReport.bind(pane);
        pane._onPtyGeometryReport = (cols: number, rows: number) => {
          receive(cols, rows);
          clearTimeout(timer);
          resolve({ cols, rows });
        };
      });
      const opening = performance.now();
      await pane.connect();
      const size = await confirmed;
      const connectToSize = performance.now() - opening;
      if (size.cols !== pane.terminal.cols || size.rows !== pane.terminal.rows) {
        throw new Error('Tile and confirmed terminal sizes differ');
      }
      // Only the shell can produce the marker with the PTY size it actually observes.
      const marker = `SPLITPANE_MARKER=${size.rows} ${size.cols}`;
      const sending = performance.now();
      pane.terminal.input("printf 'SPLITPANE_%s=%s\\n' MARKER \"$(stty size)\"\r", true);

      const hasEcho = await new Promise((resolve) => {
        const deadline = Date.now() + 5000;
        const poll = () => {
          const buf = pane.terminal.buffer.active;
          for (let i = 0; i < buf.length; i++) {
            if (buf.getLine(i)?.translateToString(true).includes(marker)) {
              resolve(true);
              return;
            }
          }
          if (Date.now() > deadline) resolve(false);
          else requestAnimationFrame(poll);
        };
        poll();
      });
      const commandToEcho = performance.now() - sending;

      pane.destroy();
      const cleanedUp = mount.querySelector('.xterm') === null;
      document.body.removeChild(mount);

      return { hasEcho, cleanedUp, connectToSize, commandToEcho };
    }, sessionId);

    await checkTimings('terminal-split', {
      connectToSize: [result.connectToSize],
      commandToEcho: [result.commandToEcho],
    });
    expect(result.hasEcho).toBe(true);
    expect(result.cleanedUp).toBe(true);
  });

  async function startWithHistory() {
    const sessionId = await startShell();
    // Confirm the shell output exists before attaching the tile. Send the command only once.
    await page.evaluate(async (id) => {
      const input = await fetch(`/api/sessions/${id}/input`, {
        method: 'POST',
        headers: { 'Content-Type': 'application/json', 'X-Reverie-Input-Protocol': '2' },
        body: JSON.stringify({ input: "printf 'PRE_EXISTING_%s\\n' MARKER\r", useMux: false }),
      });
      if (!input.ok) throw new Error(`fixture input failed: ${input.status} ${await input.text()}`);
      const deadline = Date.now() + 8000;
      for (;;) {
        const response = await fetch(`/api/sessions/${id}/terminal?full=1`);
        if (!response.ok) throw new Error(`capture failed: ${response.status}`);
        const buffer = (await response.json()).data.terminalBuffer;
        if (buffer.includes('PRE_EXISTING_MARKER')) return;
        if (Date.now() > deadline) throw new Error('Missing marker in terminal capture');
        await new Promise((resolve) => setTimeout(resolve, 100));
      }
    }, sessionId);

    return sessionId;
  }

  it('shows existing scrollback immediately on connect, before any new output', async () => {
    const sessionId = await startWithHistory();
    const hasMarker = await page.evaluate(async (id) => {
      const mount = document.createElement('div');
      mount.style.width = '400px';
      mount.style.height = '300px';
      document.body.appendChild(mount);

      const pane = new (window as any).TerminalTile(id, mount);
      await pane.connect();

      // xterm's write() parses asynchronously (it queues data and processes it
      // on a later microtask/frame), so the fetched buffer connect() writes is
      // not necessarily in the rendered buffer the instant connect() resolves.
      // Poll rather than check once — no new input is sent here, so any pass
      // still comes from the ?full=1 fetch inside connect(), never a live echo.
      let found = false;
      const deadline = Date.now() + 3000;
      while (!found && Date.now() < deadline) {
        const buf = pane.terminal.buffer.active;
        for (let i = 0; i < buf.length; i++) {
          if (buf.getLine(i)?.translateToString(true).includes('PRE_EXISTING_MARKER')) {
            found = true;
            break;
          }
        }
        if (!found) await new Promise((r) => setTimeout(r, 50));
      }

      pane.destroy();
      document.body.removeChild(mount);
      return found;
    }, sessionId);

    expect(hasMarker).toBe(true);
  });

  async function openViewer(viewer: Page, id: string) {
    await viewer.goto(`http://localhost:${server.boundPort}`, { waitUntil: 'domcontentloaded' });
    await viewer.waitForFunction(() => (window as any).app?.terminal);
    await viewer.evaluate(async session => {
      const mount = document.createElement('div');
      mount.style.cssText = 'position:fixed;inset:0;z-index:100000';
      document.body.appendChild(mount);
      const tile = new (window as any).TerminalTile(session, mount, { mode: 'shell' });
      (window as any).jobTile = tile;
      await tile.connect();
    }, id);
    await viewer.waitForFunction(() => (window as any).jobTile._wsReady);
  }

  async function see(viewer: Page, marker: string) {
    const visible = await viewer.waitForFunction(needle => {
      const buffer = (window as any).jobTile.terminal.buffer.active;
      const lines = Array.from({ length: buffer.length }, (_, i) => buffer.getLine(i)?.translateToString(true) ?? '');
      const text = lines.join('\n');
      return text.includes(needle) ? text : undefined;
    }, marker, { timeout: 10_000 });
    try {
      return await visible.jsonValue() as string;
    } finally {
      await visible.dispose();
    }
  }

  function type(viewer: Page, bytes: string) {
    return viewer.evaluate(text => (window as any).jobTile.terminal.input(text, true), bytes);
  }

  function numberedJob(directory: string) {
    const job = fileURLToPath(new URL('./helpers/numbered-terminal.mjs', import.meta.url));
    return [process.execPath, job, directory].map(value => "'" + value.replaceAll("'", "'\\''") + "'").join(' ');
  }

  it('preserves an unfinished edit and every numbered line across a closed offline tab and a narrow viewer', async () => {
    const id = await startShell();
    const directory = await mkdtemp(join(tmpdir(), 'tile-job-'));
    const command = numberedJob(directory);
    let viewer: Page | undefined;
    try {
      viewer = await browser.newPage({ viewport: { width: 1280, height: 760 } });
      await openViewer(viewer, id);
      await type(viewer, command + '\r');
      const initial = await see(viewer, 'JOB_START_');
      const pid = /JOB_START_(\d+)/.exec(initial)?.[1];
      expect(pid).toBeTruthy();
      await type(viewer, 'first-');
      await see(viewer, 'first-');
      await viewer.context().setOffline(true);
      await viewer.close();
      await writeFile(join(directory, 'continue'), '');
      await page.waitForFunction(async session => {
        const response = await fetch(`/api/sessions/${session}/terminal?full=1`);
        return (await response.json()).data.terminalBuffer.includes('JOB_ROW_48');
      }, id, { timeout: 10_000 });

      viewer = await browser.newPage({ viewport: { width: 390, height: 760 } });
      await openViewer(viewer, id);
      const recovered = await see(viewer, 'JOB_ROW_48');
      expect(recovered).toContain('first-');
      await type(viewer, 'second\r');
      await see(viewer, 'JOB_EDIT_first-second');
      await type(viewer, 'finish\r');
      const final = await see(viewer, 'JOB_END_' + pid);
      expect(await readFile(join(directory, 'effects'), 'utf8')).toBe('first-second\n');
      expect(final.match(/JOB_ROW_\d+/g)).toEqual(Array.from({ length: 64 }, (_, i) => 'JOB_ROW_' + (i + 1)));
    } finally {
      await viewer?.close();
      await rm(directory, { recursive: true, force: true });
    }
  });

  it('settles a lost reply once and keeps another shell usable during the receipt check', async () => {
    const id = await startShell();
    const directory = await mkdtemp(join(tmpdir(), 'tile-lost-'));
    const viewer = await browser.newPage();
    let resume!: () => void;
    const delayed = new Promise<void>(resolve => { resume = resolve; });
    const receipt = (url: URL) => url.pathname === '/api/sessions/' + id + '/input-receipt';
    try {
      await openViewer(viewer, id);
      await writeFile(join(directory, 'continue'), '');
      await type(viewer, numberedJob(directory) + '\r');
      await see(viewer, 'JOB_ROW_48');
      await viewer.waitForFunction(session => {
        const app = (window as any).app;
        return !app._inputFlights.has(session) && !app._pendingDeliveries.get(session)?.length;
      }, id);
      await viewer.route(receipt, async route => {
        await delayed;
        await route.continue();
      });
      // Lose one genuine successful reply at the tile, then drop its socket.
      // Leave the journal and the Office's dispatch and receipt paths intact.
      await viewer.evaluate(session => {
        const app = (window as any).app;
        const socket: WebSocket = app._inputSocketFor(session).ws;
        (window as any).lostSocket = socket;
        const deliver = socket.onmessage!;
        socket.onmessage = event => {
          const message = JSON.parse(event.data);
          if (message.t !== 'ia' || message.seq !== app._inputFlights.get(session)?.record.seq)
            return deliver.call(socket, event);
          (window as any).droppedReply = message.confirmed;
          socket.close();
        };
      }, id);
      const checking = viewer.waitForRequest(req => receipt(new URL(req.url())), { timeout: 12_000 });
      await type(viewer, 'count-once\r');
      await checking;
      expect(await viewer.evaluate(() => (window as any).droppedReply)).toBe(true);
      await expect.poll(() => readFile(join(directory, 'effects'), 'utf8')).toBe('count-once\n');
      expect(await viewer.evaluate(session =>
        (window as any).app._sendInputAsync(session, "printf '%s%s\\n' 'SECOND_' 'READY'\r"), primary)).toBe(true);
      await viewer.waitForFunction(async session => {
        const output = await fetch('/api/sessions/' + session + '/terminal?full=1');
        return (await output.json()).data.terminalBuffer.includes('SECOND_READY');
      }, primary, { timeout: 10_000 });
      await viewer.waitForFunction(session => {
        const app = (window as any).app;
        const socket = app._inputSocketFor(session)?.ws;
        return socket?.readyState === WebSocket.OPEN && socket !== (window as any).lostSocket;
      }, id);
      const confirmation = viewer.waitForResponse(res => receipt(new URL(res.url())), { timeout: 10_000 });
      resume();
      expect((await (await confirmation).json()).data.state).toBe('confirmed');
      await viewer.waitForFunction(session => {
        const app = (window as any).app;
        return !app._inputFlights.has(session) && !app._sessionInputHeld(session);
      }, id);
      await type(viewer, 'resumed\r');
      await see(viewer, 'JOB_EDIT_resumed');
      await type(viewer, 'finish\r');
      await see(viewer, 'JOB_END_');
      expect(await readFile(join(directory, 'effects'), 'utf8')).toBe('count-once\nresumed\n');
    } finally {
      resume();
      await viewer.close();
      await rm(directory, { recursive: true, force: true });
    }
  }, 45_000);

  it('accepts paste, resize and an interrupt with optional services stalled or offline', async () => {
    const id = await startShell();
    const viewer = await browser.newPage({ viewport: { width: 1100, height: 720 } });
    const directory = await mkdtemp(join(tmpdir(), 'tile-isolated-'));
    const unavailable = new Set<string>();
    let settingsWaiting = false;
    let release!: () => void;
    const stalled = new Promise<void>(resolve => { release = resolve; });
    try {
      await viewer.route(url => url.pathname === '/api/settings', async route => {
        settingsWaiting = true;
        await stalled;
        await route.continue();
      });
      await viewer.route(url => /^\/api\/(tunnel|chat|presence|board|usage|diagnostics|automation|plans)(\/|$)/.test(url.pathname),
        async route => {
          unavailable.add(new URL(route.request().url()).pathname.split('/')[2]);
          await route.fulfill({ status: 503, json: { success: false } });
        });
      await openViewer(viewer, id);
      expect(settingsWaiting).toBe(true);
      expect(unavailable.has('tunnel')).toBe(true);
      await viewer.evaluate(command => (window as any).jobTile.terminal.paste(command), numberedJob(directory));
      await type(viewer, '\r');
      await see(viewer, 'JOB_START_');
      const cols = await viewer.evaluate(() => (window as any).jobTile.terminal.cols);
      await viewer.setViewportSize({ width: 520, height: 680 });
      const resize = await viewer.evaluate(() => {
        const tile = (window as any).jobTile;
        return new Promise<{cols: number; rows: number}>((resolve, reject) => {
          const deadline = setTimeout(() => reject(new Error('Missing resize confirmation')), 5000);
          const report = tile._onPtyGeometryReport.bind(tile);
          tile._onPtyGeometryReport = (cols: number, rows: number) => {
            report(cols, rows);
            if (cols !== tile.terminal.cols || rows !== tile.terminal.rows) return;
            clearTimeout(deadline);
            resolve({ cols, rows });
          };
          tile.fit();
        });
      });
      expect(resize.cols).toBeLessThan(cols);
      await type(viewer, '\x03');
      await type(viewer, "printf 'INTERRUPTED_%s=%s\\n' SIZE \"$(stty size)\"\r");
      const output = await see(viewer, 'INTERRUPTED_SIZE=');
      expect(output).toContain('INTERRUPTED_SIZE=' + resize.rows + ' ' + resize.cols);
      release();
      await type(viewer, "printf 'STILL_%s\\n' USABLE\r");
      await see(viewer, 'STILL_USABLE');
    } finally {
      release();
      await viewer.close();
      await rm(directory, { recursive: true, force: true });
    }
  }, 45_000);

  it('gates app-level chords out of Pane B instead of forwarding their raw bytes', async () => {
    // Regression guard for PR #453's Ctrl+K/Alt+1/Alt+B leak: Pane B had no
    // attachCustomKeyEventHandler of its own, so the document capture-phase
    // shortcut handler's preventDefault() (which does not stop xterm) left
    // every one of these chords ALSO writing its raw byte/escape sequence into
    // Pane B's live PTY on top of whatever the app action did to Pane A.
    const sessionId = await startWithHistory();

    const result = await page.evaluate(async (id) => {
      const mount = document.createElement('div');
      mount.style.width = '400px';
      mount.style.height = '300px';
      document.body.appendChild(mount);

      const pane = new (window as any).TerminalTile(id, mount);
      await pane.connect();
      await new Promise((resolve) => {
        const check = () => (pane._wsReady ? resolve(undefined) : setTimeout(check, 100));
        check();
      });

      const sent: string[] = [];
      const realSend = pane.ws.send.bind(pane.ws);
      pane.ws.send = (payload: string) => {
        sent.push(payload);
        return realSend(payload);
      };

      pane.terminal.focus();
      // Dispatch straight at xterm's own textarea, matching how a real
      // keypress reaches attachCustomKeyEventHandler — page.keyboard.press()
      // goes through the OS/CDP input pipeline and would also trigger the
      // app's document-capture handler (opening a real command palette),
      // which is not what this test is isolating.
      const textarea = (pane.terminal as any)._core?.textarea || (pane.terminal as any).textarea;
      const fire = (init: KeyboardEventInit) => {
        const event = new KeyboardEvent('keydown', { bubbles: true, cancelable: true, ...init });
        textarea.dispatchEvent(event);
        return event.defaultPrevented;
      };
      // keyCode is what xterm's evaluateKeyboardEvent switches on to decide
      // whether to produce a data frame at all — at keyCode 0 (unset) it can
      // never emit bytes, so the assertion below held regardless of whether
      // the custom key handler's gate actually fired. Real values (K=75,
      // 1=49, B=66) are what a real keypress carries.
      const app = window.app as any;
      fire({ key: 'k', code: 'KeyK', keyCode: 75, ctrlKey: true }); // command palette
      fire({ key: '1', code: 'Digit1', keyCode: 49, altKey: true }); // Alt+1 tab switch

      // Ctrl+Z (SIGTSTP): this pane's own sessionMode is undefined (no `mode`
      // opt passed to the constructor above), so `this.sessionMode !== 'shell'`
      // holds and the gate must block it, mirroring a non-shell (agent) mode.
      fire({ key: 'z', code: 'KeyZ', keyCode: 90, ctrlKey: true });

      // Shift+Enter: must never reach the PTY as a bare \r (that would submit
      // an incomplete prompt instead of inserting a newline) — it goes out as
      // a POST to /api/sessions/:id/send-key instead.
      const sendKeyCalls: unknown[] = [];
      const realFetch = window.fetch.bind(window);
      window.fetch = ((...args: Parameters<typeof fetch>) => {
        const url = String(args[0]);
        if (url.includes('/send-key')) {
          sendKeyCalls.push(args[1] ? JSON.parse((args[1] as RequestInit).body as string) : null);
        }
        return realFetch(...args);
      }) as typeof fetch;
      fire({ key: 'Enter', code: 'Enter', keyCode: 13, shiftKey: true });
      window.fetch = realFetch;

      // Smart-copy Ctrl+C: with a real selection in THIS pane's own terminal,
      // Ctrl+C must copy it (never send 0x03) and must copy Pane B's
      // selection, not Pane A's. app._copyText is stubbed rather than relying
      // on a real clipboard, which headless Chromium may refuse permission
      // for.
      // Select real shell output so a tmux repaint preserves the text being copied.
      pane.terminal.selectAll();
      let copiedText: string | null = null;
      const realCopyText = app._copyText;
      app._copyText = async (text: string) => {
        copiedText = text;
        return true;
      };
      fire({ key: 'c', code: 'KeyC', keyCode: 67, ctrlKey: true });
      await new Promise((r) => setTimeout(r, 50));
      app._copyText = realCopyText;

      // Ctrl+Shift+C with NO selection: the blanket "no 'i' frames" check
      // below is NOT what proves this gate works — xterm's own
      // evaluateKeyboardEvent never emits data for a shifted ctrl-letter in
      // the first place (verified live: removing the gate entirely still
      // produces zero WS frames for this exact key), so an absent 'i' frame
      // is true whether or not the app-level shiftKey branch fires. What the
      // branch actually buys is `preventDefault()`, so the browser's own
      // handling of the chord (e.g. Chrome's Inspect-Element binding) is
      // pre-empted, mirroring Pane A's own "never falls through" contract —
      // asserted directly via the dispatched event's defaultPrevented.
      pane.terminal.clearSelection();
      const ctrlShiftCPrevented = fire({ key: 'c', code: 'KeyC', keyCode: 67, ctrlKey: true, shiftKey: true });

      // Alt+B only reaches shouldToggleSessionSidebarFromShortcut's gate when
      // the sidebar layout is actually active (app.js:4325) — under the
      // default header-strip layout the app doesn't treat Alt+B as its own
      // shortcut either, so Pane A forwards the same `ESC b` to its own PTY.
      // Assert the gate where it is meant to hold: sidebar layout active.
      //
      // Setting only the `data-session-list` attribute is not enough: this
      // event bubbles (matching how a real keypress reaches xterm), so it
      // also reaches app.js's OWN document-level capture-phase shortcut
      // dispatcher, which matches the same Alt+B binding and calls the real
      // toggleSessionSidebar() — that reads the persisted settings (still
      // 'header'), re-runs applySessionListLayout(), and resets the
      // attribute back to 'header' before xterm's own (later, non-capture)
      // key handler ever sees it. Persisting the setting through the app's
      // own settings cache keeps the attribute stable across that bubble.
      const prevSettings = { ...app.loadAppSettingsFromStorage() };
      app._cachedAppSettings = { ...prevSettings, sessionListLayout: 'sidebar' };
      app.applySessionListLayout();
      fire({ key: 'b', code: 'KeyB', keyCode: 66, altKey: true }); // Alt+B sidebar toggle
      app._cachedAppSettings = prevSettings;
      app.applySessionListLayout();

      pane.destroy();
      document.body.removeChild(mount);
      return { sent, sendKeyCalls, copiedText, ctrlShiftCPrevented };
    }, sessionId);

    expect(result.sent.every((f) => JSON.parse(f).t !== 'i')).toBe(true);
    expect(result.sendKeyCalls).toEqual([{ key: 'S-Enter' }]);
    expect(result.copiedText).toContain('PRE_EXISTING_MARKER');
    expect(result.ctrlShiftCPrevented).toBe(true);
  });
});
