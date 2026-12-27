// test/url-session-fragment.test.ts
// Port: N/A (no server/browser — loads constants.js and app.js via `vm`, like session-select-ack-gate.test.ts).
//
// A page that holds the dashboard's window switches its tab with a
// `#session=<id>` link, and sessionIdFromFragment() is what reads the link.
import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import vm from 'node:vm';
import { performance } from 'node:perf_hooks';
import { afterEach, describe, expect, it, vi } from 'vitest';

function loadHelper() {
  const context = vm.createContext({ window: {}, globalThis: {}, URLSearchParams });
  const source = readFileSync(resolve(import.meta.dirname, '../src/web/public/constants.js'), 'utf8');
  vm.runInContext(source, context, { filename: 'constants.js' });
  return (context.window as { ReverieUrlSession: { sessionIdFromFragment: (hash: unknown) => string | null } })
    .ReverieUrlSession;
}

describe('ReverieUrlSession.sessionIdFromFragment', () => {
  const { sessionIdFromFragment } = loadHelper();

  it('reads the id from a #session= fragment', () => {
    expect(sessionIdFromFragment('#session=00000020-0026-4000-8000-000000000032')).toBe(
      '00000020-0026-4000-8000-000000000032'
    );
  });

  it('accepts the fragment without its leading #', () => {
    expect(sessionIdFromFragment('session=abc')).toBe('abc');
  });

  it('decodes an encoded id', () => {
    expect(sessionIdFromFragment('#session=' + encodeURIComponent('w1 my/app'))).toBe('w1 my/app');
  });

  it('finds the id beside other fragment parameters', () => {
    expect(sessionIdFromFragment('#tab=2&session=abc')).toBe('abc');
  });

  it('asks for nothing when the fragment names no session', () => {
    expect(sessionIdFromFragment('')).toBeNull();
    expect(sessionIdFromFragment('#')).toBeNull();
    expect(sessionIdFromFragment('#settings')).toBeNull();
    expect(sessionIdFromFragment('#session=')).toBeNull();
    expect(sessionIdFromFragment('#session=%20')).toBeNull();
    expect(sessionIdFromFragment(undefined)).toBeNull();
  });
});

// The dashboard side: reading the link, holding an id it does not list yet,
// and handing the selection over. Loaded like session-select-ack-gate.test.ts,
// on a bare instance whose DOM-touching methods are stubbed. webview-tabs.js
// rides along because opening a web tab is one of the ways a waiting link ends.
function loadApp() {
  const constants = readFileSync(resolve(import.meta.dirname, '../src/web/public/constants.js'), 'utf8');
  const app = readFileSync(resolve(import.meta.dirname, '../src/web/public/app.js'), 'utf8');
  const webviewTabs = readFileSync(resolve(import.meta.dirname, '../src/web/public/webview-tabs.js'), 'utf8');
  const location = { hash: '', pathname: '/', search: '' };
  const history = {
    state: null,
    replaceState: vi.fn((_state: unknown, _title: string, url: string) => {
      location.hash = url.includes('#') ? url.slice(url.indexOf('#')) : '';
    }),
  };
  const debugStorage = new Map<string, string>();
  const context = vm.createContext({
    console: { ...console, log: vi.fn(), warn: vi.fn(), error: vi.fn() },
    performance,
    setInterval: vi.fn(),
    clearInterval: vi.fn(),
    setTimeout,
    clearTimeout,
    requestAnimationFrame: vi.fn(),
    HTMLCanvasElement: class HTMLCanvasElement {},
    WebSocket: { OPEN: 1 },
    fetch: vi.fn(),
    URLSearchParams,
    location,
    history,
    document: { addEventListener: vi.fn(), getElementById: () => null, querySelector: () => null },
    localStorage: { length: 0, key: vi.fn(), getItem: vi.fn(), setItem: vi.fn(), removeItem: vi.fn() },
    window: { addEventListener: vi.fn(), removeEventListener: vi.fn(), sessionStorage: {
      getItem: (key: string) => debugStorage.get(key) ?? null,
      setItem: (key: string, value: string) => debugStorage.set(key, value),
    } },
    MobileDetection: { isTouchDevice: () => false },
  });
  vm.runInContext(
    `${constants}\n${app}\n${webviewTabs}\nglobalThis.__ReverieApp = ReverieApp;\nglobalThis.__waitMs = URL_SESSION_WAIT_MS;`,
    context
  );
  const ReverieApp = (context as { __ReverieApp: { prototype: object } }).__ReverieApp;
  const waitMs = (context as { __waitMs: number }).__waitMs;
  const make = (ids: string[]) => {
    const inst = Object.create(ReverieApp.prototype) as Record<string, any>;
    inst.sessions = new Map(ids.map((id) => [id, { id, name: id }]));
    inst.sessionOrder = [...ids];
    inst.detachedSessions = new Set();
    inst.detachedWindows = new Map();
    inst.isSoloWindow = false;
    inst._urlSessionId = null;
    inst._urlSessionWaitTimer = null;
    inst.selectSession = vi.fn();
    inst.showToast = vi.fn();
    for (const stub of [
      'saveSessionOrder',
      'markSessionTabEntering',
      'markTerminalEntering',
      'renderSessionTabs',
      'updateCost',
      'startSystemStatsPolling',
    ]) {
      inst[stub] = vi.fn();
    }
    return inst;
  };
  return { make, location, history, ReverieApp, waitMs, debugStorage };
}

describe('refreshing an expert debug terminal', () => {
  it.each([undefined, 'morgan'])('keeps the linked terminal across a second Office snapshot with previous pin %s', previous => {
    const { make, debugStorage } = loadApp();
    debugStorage.set('reverie:view', 'debug');
    if (previous) debugStorage.set('reverie:debug-session', previous);
    const app = make(['morgan', 'jester']);
    app._urlSessionId = 'jester';
    expect(app._selectUrlSession()).toBe(true);
    expect(debugStorage.get('reverie:debug-session')).toBe('jester');
    app.activeSessionId = 'jester';
    app.selectSession.mockClear();
    expect(app._restorePinnedDebugSession()).toBe(true);
    expect(app.selectSession).toHaveBeenCalledExactlyOnceWith('jester', { auto: true, leaveTiles: true });
  });
  it('never switches a linked terminal to the old pin if the tab storage write fails', () => {
    const { make, debugStorage } = loadApp();
    debugStorage.set('reverie:view', 'debug');
    debugStorage.set('reverie:debug-session', 'morgan');
    vi.spyOn(debugStorage, 'set').mockImplementation(() => { throw new Error('storage full'); });
    const app = make(['morgan', 'jester']);
    app._urlSessionId = 'jester';
    expect(app._selectUrlSession()).toBe(true);
    app.selectSession.mockClear();
    expect(app._restorePinnedDebugSession()).toBe(true);
    expect(app.selectSession).toHaveBeenCalledExactlyOnceWith('jester', { auto: true, leaveTiles: true });
  });
  it('leaves the saved terminal alone until the linked session is listed', () => {
    const { make, debugStorage } = loadApp();
    debugStorage.set('reverie:view', 'debug');
    debugStorage.set('reverie:debug-session', 'morgan');
    const app = make(['morgan']);
    app._urlSessionId = 'later';
    expect(app._selectUrlSession()).toBe(false);
    expect(app._restorePinnedDebugSession({ availableId: 'morgan' })).toBe(false);
    expect(app.selectSession).not.toHaveBeenCalled();
    expect(debugStorage.get('reverie:debug-session')).toBe('morgan');
    app._onSessionCreated({ id: 'later', name: 'later' });
    expect(debugStorage.get('reverie:debug-session')).toBe('later');
  });
  it('resyncs a reconnect to the same live pin without reopening the terminal', () => {
    const { make, debugStorage } = loadApp();
    const app = make(['morgan', 'jester']);
    app._chatApp = { built: true, view: 'debug' };
    // An initial legacy view has no pin. A link can arrive before view storage is ready.
    expect(app._restorePinnedDebugSession()).toBe(false);
    app._urlSessionId = 'jester';
    expect(app._selectUrlSession()).toBe(true);
    expect(debugStorage.size).toBe(0);
    app.activeSessionId = 'jester';
    app.selectSession.mockClear();
    expect(app._restorePinnedDebugSession({ keepTerminal: true })).toBe(false);
    expect(app.activeSessionId).toBe('jester');
    expect(app._restorePinnedDebugSession({ availableId: 'morgan' })).toBe(false);
    expect(app.selectSession).not.toHaveBeenCalled();
    app.activeSessionId = null;
    expect(app._restorePinnedDebugSession({ availableId: 'jester' })).toBe(true);
    expect(app.selectSession).toHaveBeenCalledExactlyOnceWith('jester', { auto: true, leaveTiles: true });
  });
  it.each([undefined, '', ' ', 'x'.repeat(101), '../morgan', 'morgan?other=true'])('keeps a legacy debug view with invalid pin %s empty instead of choosing another expert', pin => {
    const { make, debugStorage } = loadApp();
    debugStorage.set('reverie:view', 'debug');
    if (pin !== undefined) debugStorage.set('reverie:debug-session', pin);
    const app = make(['morgan']);
    app.activeSessionId = 'morgan'; app._disconnectWs = vi.fn();
    app.terminal = { clear: vi.fn(), write: vi.fn() };
    expect(app._restorePinnedDebugSession()).toBe(true);
    expect(app.activeSessionId).toBeNull();
    expect(app._disconnectWs).toHaveBeenCalledOnce();
    expect(app.terminal.clear).toHaveBeenCalledOnce();
    expect(app.terminal.write).toHaveBeenCalledWith(expect.stringContaining('no saved expert'));
    expect(app.selectSession).not.toHaveBeenCalled();
  });
  it('keeps an identified debug view empty if its saved target cannot be read', () => {
    const { make, debugStorage } = loadApp();
    debugStorage.set('reverie:view', 'debug');
    const get = debugStorage.get.bind(debugStorage);
    vi.spyOn(debugStorage, 'get').mockImplementation(key => {
      if (key === 'reverie:debug-session') throw new Error('synthetic storage refusal');
      return get(key);
    });
    const app = make(['morgan']);
    app.activeSessionId = 'morgan'; app._disconnectWs = vi.fn();
    app.terminal = { clear: vi.fn(), write: vi.fn() };
    expect(app._restorePinnedDebugSession()).toBe(true);
    expect(app.activeSessionId).toBeNull();
    expect(app.selectSession).not.toHaveBeenCalled();
  });
  it('restores the tab-specific expert instead of another tab’s last active session', () => {
    const { make, debugStorage } = loadApp();
    debugStorage.set('reverie:view', 'debug');
    debugStorage.set('reverie:debug-session', 'jester');
    const app = make(['morgan', 'jester']);
    app.activeSessionId = 'morgan';
    expect(app._restorePinnedDebugSession()).toBe(true);
    expect(app.selectSession).toHaveBeenCalledWith('jester', { auto: true, leaveTiles: true });
  });
  it('disconnects and shows unavailable when the pinned expert is absent, without selecting someone else', () => {
    const { make, debugStorage } = loadApp();
    debugStorage.set('reverie:view', 'debug');
    debugStorage.set('reverie:debug-session', 'jester');
    const app = make(['morgan']);
    app.activeSessionId = 'morgan';app._disconnectWs = vi.fn();
    app.terminal = { clear: vi.fn(), write: vi.fn() };
    app._selectGeneration = 7;
    expect(app._restorePinnedDebugSession()).toBe(true);
    expect(app._isStaleSelect(7)).toBe(true);
    expect(app.activeSessionId).toBeNull();
    expect(app._disconnectWs).toHaveBeenCalledOnce();
    expect(app.terminal.write).toHaveBeenCalledWith(expect.stringContaining('unavailable'));
    expect(app.selectSession).not.toHaveBeenCalled();
    debugStorage.delete('reverie:view');
    expect(app._restorePinnedDebugSession()).toBe(false);
  });
});

describe('dashboard handling of a #session=<id> link', () => {
  it('reads the link and removes the fragment, so the same link counts as a change next time', () => {
    const { make, location, history } = loadApp();
    const app = make(['a']);
    location.hash = '#session=a';
    expect(app._takeUrlSession()).toBe('a');
    expect(history.replaceState).toHaveBeenCalledWith(null, '', '/');
    expect(location.hash).toBe('');
  });

  it('leaves a URL without a session link alone', () => {
    const { make, location, history } = loadApp();
    location.hash = '#settings';
    expect(make([])._takeUrlSession()).toBeNull();
    expect(history.replaceState).not.toHaveBeenCalled();
  });

  it('selects a listed session as an app selection, which leaves its idle alert armed', () => {
    const { make } = loadApp();
    const app = make(['a']);
    app._urlSessionId = 'a';
    expect(app._selectUrlSession()).toBe(true);
    expect(app.selectSession).toHaveBeenCalledWith('a', { auto: true, leaveTiles: true });
    expect(app._urlSessionId).toBeNull();
  });

  it('holds an unlisted id until session:created names it', () => {
    const { make } = loadApp();
    const app = make([]);
    app._urlSessionId = 'new';
    expect(app._selectUrlSession()).toBe(false);
    expect(app.selectSession).not.toHaveBeenCalled();
    app._onSessionCreated({ id: 'other', name: 'other' });
    expect(app.selectSession).not.toHaveBeenCalled();
    app._onSessionCreated({ id: 'new', name: 'new' });
    expect(app.selectSession).toHaveBeenCalledWith('new', { auto: true, leaveTiles: true });
    expect(app._urlSessionId).toBeNull();
  });

  it('retires a waiting link when you pick another tab yourself', async () => {
    const { make, ReverieApp } = loadApp();
    const app = make(['a', 'b']);
    app.selectSession = (ReverieApp.prototype as Record<string, any>).selectSession;
    app._urlSessionId = 'later';
    await app.selectSession('b').catch(() => {});
    expect(app._urlSessionId).toBeNull();
  });

  it('keeps a waiting link through a selection the app makes itself', async () => {
    const { make, ReverieApp } = loadApp();
    const app = make(['a', 'b']);
    app.selectSession = (ReverieApp.prototype as Record<string, any>).selectSession;
    app._urlSessionId = 'later';
    await app.selectSession('b', { auto: true }).catch(() => {});
    expect(app._urlSessionId).toBe('later');
  });

  it('starts the wait for an unlisted link once the page has loaded its session list', () => {
    const source = readFileSync(resolve(import.meta.dirname, '../src/web/public/app.js'), 'utf8');
    const link = source.indexOf('if (this._urlSessionId && this.sessions.has(this._urlSessionId))');
    const wait = source.indexOf('if (this._urlSessionId) this._armUrlSessionWait(this._urlSessionId);');
    const restore = source.indexOf("restoreId = localStorage.getItem('reverie-active-session')");
    expect(wait).toBeGreaterThan(link);
    expect(wait).toBeLessThan(restore);
  });

  it('puts the link ahead of restoring the last active tab when the page loads', () => {
    const source = readFileSync(resolve(import.meta.dirname, '../src/web/public/app.js'), 'utf8');
    const link = source.indexOf('if (this._urlSessionId && this.sessions.has(this._urlSessionId))');
    const restore = source.indexOf("restoreId = localStorage.getItem('reverie-active-session')");
    expect(link).toBeGreaterThan(-1);
    expect(link).toBeLessThan(restore);
  });

  it('never reads the link in a solo window', () => {
    const source = readFileSync(resolve(import.meta.dirname, '../src/web/public/app.js'), 'utf8');
    expect(source).toContain('this._urlSessionId = this.isSoloWindow ? null : this._takeUrlSession();');
    expect(source).toMatch(/if \(!this\.isSoloWindow\) \{\s*window\.addEventListener\('hashchange'/);
  });
});

// A link whose session never turns up: a stale link (the session is closed), a
// typo, or in multi-user mode another user's session, which is never in this
// client's list. It must not wait forever with nothing on screen, and choosing
// something else must end it, or a session turning up later takes the screen.
describe('a #session=<id> link that is still waiting', () => {
  afterEach(() => {
    vi.useRealTimers();
  });

  it('waits 30 seconds', () => {
    expect(loadApp().waitMs).toBe(30_000);
  });

  it('is dropped with a toast when its session has not appeared in time', () => {
    vi.useFakeTimers();
    const { make, waitMs } = loadApp();
    const app = make([]);
    app._urlSessionId = 'gone';
    expect(app._selectUrlSession()).toBe(false);
    vi.advanceTimersByTime(waitMs - 1);
    expect(app._urlSessionId).toBe('gone');
    expect(app.showToast).not.toHaveBeenCalled();
    vi.advanceTimersByTime(1);
    expect(app._urlSessionId).toBeNull();
    expect(app._urlSessionWaitTimer).toBeNull();
    expect(app.showToast).toHaveBeenCalledWith('Session not found', 'warning');
    // Retired for good: the session turning up afterwards does not take the tab.
    app._onSessionCreated({ id: 'gone', name: 'gone' });
    expect(app.selectSession).not.toHaveBeenCalled();
  });

  it('still selects a session that arrives before the wait runs out, and stops the timer', () => {
    vi.useFakeTimers();
    const { make, waitMs } = loadApp();
    const app = make([]);
    app._urlSessionId = 'new';
    app._selectUrlSession();
    vi.advanceTimersByTime(waitMs - 1);
    app._onSessionCreated({ id: 'new', name: 'new' });
    expect(app.selectSession).toHaveBeenCalledWith('new', { auto: true, leaveTiles: true });
    expect(app._urlSessionWaitTimer).toBeNull();
    vi.advanceTimersByTime(waitMs);
    expect(app.showToast).not.toHaveBeenCalled();
  });

  it('does not restart its wait when handleInit asks again', () => {
    vi.useFakeTimers();
    const { make, waitMs } = loadApp();
    const app = make([]);
    app._urlSessionId = 'gone';
    app._armUrlSessionWait('gone');
    vi.advanceTimersByTime(waitMs - 1000);
    app._armUrlSessionWait('gone');
    vi.advanceTimersByTime(1000);
    expect(app._urlSessionId).toBeNull();
    expect(app.showToast).toHaveBeenCalledTimes(1);
  });

  it('is retired by going Home', () => {
    vi.useFakeTimers();
    const { make, waitMs } = loadApp();
    const app = make([]);
    app.terminal = { clear: vi.fn() };
    app.showWelcome = vi.fn();
    app._urlSessionId = 'later';
    app._selectUrlSession();
    app.goHome();
    expect(app._urlSessionId).toBeNull();
    expect(app._urlSessionWaitTimer).toBeNull();
    app._onSessionCreated({ id: 'later', name: 'later' });
    expect(app.selectSession).not.toHaveBeenCalled();
    vi.advanceTimersByTime(waitMs);
    expect(app.showToast).not.toHaveBeenCalled();
  });

  function withWebTab(app: Record<string, any>) {
    const webview = { id: 'dash', name: 'Dash', url: 'http://127.0.0.1:8080/' };
    app.webviews = new Map([['dash', webview]]);
    app.webviewOrder = ['dash'];
    app._persistWebviewOrder = vi.fn();
    app._apiJson = vi.fn(async () => ({ webview, embedUrl: '/webview/cap/' }));
    app._mountWebviewFrame = vi.fn();
    app.hideWelcome = vi.fn();
    app._updateActiveWebviewTab = vi.fn();
    app.closeSessionSidebarOnHandheld = vi.fn();
    return app;
  }

  it('is retired by opening a web tab', async () => {
    vi.useFakeTimers();
    const { make, waitMs } = loadApp();
    const app = withWebTab(make([]));
    app._urlSessionId = 'later';
    app._selectUrlSession();
    const opening = app.openWebview('dash');
    // Before the open's await: a session:created landing inside it finds no link.
    expect(app._urlSessionId).toBeNull();
    expect(app._urlSessionWaitTimer).toBeNull();
    await opening;
    expect(app.activeWebviewId).toBe('dash');
    app._onSessionCreated({ id: 'later', name: 'later' });
    expect(app.selectSession).not.toHaveBeenCalled();
    vi.advanceTimersByTime(waitMs);
    expect(app.showToast).not.toHaveBeenCalled();
  });

  it('survives a web tab the app opens itself', async () => {
    const { make } = loadApp();
    const app = withWebTab(make([]));
    app._urlSessionId = 'later';
    await app.openWebview('dash', { auto: true });
    expect(app._urlSessionId).toBe('later');
  });
});
