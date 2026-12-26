import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import vm from 'node:vm';
import { describe, expect, it, vi } from 'vitest';

const imageInputSource = readFileSync(resolve(import.meta.dirname, '../src/web/public/image-input.js'), 'utf8');

function loadImageInputApp() {
  const context = vm.createContext({ console, window: {}, document: {} });
  vm.runInContext('class ReverieApp {}', context);
  vm.runInContext(imageInputSource, context, { filename: 'image-input.js' });
  const ReverieApp = vm.runInContext('ReverieApp', context) as new () => Record<string, unknown>;
  const app = new ReverieApp();
  app.activeSessionId = 'session-1';
  app.showToast = vi.fn();
  app.sendInput = vi.fn(async () => {});
  app._sendInputAsync = vi.fn();
  app._normalizeImageForUpload = vi.fn(async (file) => file);
  app._uploadPasteImage = vi.fn(async (_sessionId, file: { path: string }) => file.path);
  return app as Record<string, any>;
}

describe('native terminal paste', () => {
  const image = { name: 'test.png', type: 'image/png' };

  function bind(session = () => 'debug-session') {
    const app = loadImageInputApp();
    const addEventListener = vi.fn();
    app._uploadAndInsertImages = vi.fn(async () => []);
    app._bindTerminalClipboard({ element: { addEventListener } }, session);
    expect(addEventListener).toHaveBeenCalledWith('paste', expect.any(Function), true);
    const paste = addEventListener.mock.calls[0][1];
    const fire = (clipboardData: unknown) => {
      const event = { clipboardData, preventDefault: vi.fn(), stopPropagation: vi.fn() };
      paste(event);
      return event;
    };
    return { app, fire };
  }

  it('uploads media once when the same file is exposed in both lists', () => {
    const { app, fire } = bind();
    const event = fire({ files: [image], items: [{ kind: 'file', getAsFile: () => image }] });

    expect(event.preventDefault).toHaveBeenCalledOnce();
    expect(event.stopPropagation).toHaveBeenCalledOnce();
    expect(app._uploadAndInsertImages).toHaveBeenCalledExactlyOnceWith([image], { sessionId: 'debug-session' });
  });

  it('uses clipboard items when files are absent and resolves the session at paste time', () => {
    let sessionId = 'old';
    const { app, fire } = bind(() => sessionId);
    sessionId = 'new';
    fire({ files: [], items: [{ kind: 'file', getAsFile: () => image }] });
    expect(app._uploadAndInsertImages).toHaveBeenCalledExactlyOnceWith([image], { sessionId: 'new' });
  });

  it('leaves text to xterm so bracketed paste still works', () => {
    const { app, fire } = bind();
    const event = fire({ files: [], items: [{ kind: 'string' }] });

    expect(event.preventDefault).not.toHaveBeenCalled();
    expect(event.stopPropagation).not.toHaveBeenCalled();
    expect(app._uploadAndInsertImages).not.toHaveBeenCalled();
  });

  it('respects input restrictions in the addressed pane', () => {
    const { app, fire } = bind();
    app._rawInputBlocked = vi.fn(() => true);
    fire({ files: [image] });
    expect(app._rawInputBlocked).toHaveBeenCalledWith('debug-session');
    expect(app._uploadAndInsertImages).not.toHaveBeenCalled();
  });
});

describe('image upload insertion policy', () => {
  it('returns ordered paths without terminal insertion when requested by the composer', async () => {
    const app = loadImageInputApp();
    const files = [{ path: '/tmp/first.png' }, { path: '/tmp/second.png' }];

    const paths = await app._uploadAndInsertImages(files, { insert: false });

    expect(Array.from(paths)).toEqual(['/tmp/first.png', '/tmp/second.png']);
    expect(app.sendInput).not.toHaveBeenCalled();
    expect(app._sendInputAsync).not.toHaveBeenCalled();
  });

  it('preserves terminal insertion by default', async () => {
    const app = loadImageInputApp();

    const paths = await app._uploadAndInsertImages([{ path: '/tmp/legacy.png' }]);

    expect(Array.from(paths)).toEqual(['/tmp/legacy.png']);
    // The same delivery sendInput() uses (durable queue, useMux for the POST
    // fallback), but addressed to the session the batch was uploaded to.
    expect(app._sendInputAsync).toHaveBeenCalledWith('session-1', '/tmp/legacy.png', { useMux: true });
  });

  it('inserts into the session the upload started in, even after a tab switch mid-upload', async () => {
    const app = loadImageInputApp();
    // The user switches tabs while the upload is in flight. sendInput() re-read
    // activeSessionId after the awaits, so the paths used to land in session-2.
    app._uploadPasteImage = vi.fn(async (_sessionId, file: { path: string }) => {
      app.activeSessionId = 'session-2';
      return file.path;
    });

    await app._uploadAndInsertImages([{ path: '/tmp/shot.png' }]);

    expect(app._uploadPasteImage).toHaveBeenCalledWith('session-1', { path: '/tmp/shot.png' });
    expect(app._sendInputAsync).toHaveBeenCalledWith('session-1', '/tmp/shot.png', { useMux: true });
    expect(app.sendInput).not.toHaveBeenCalled();
  });

  it('uploads to and inserts into an explicitly named session', async () => {
    const app = loadImageInputApp();

    await app._uploadAndInsertImages([{ path: '/tmp/pane-b.png' }], { sessionId: 'session-b' });

    expect(app._uploadPasteImage).toHaveBeenCalledWith('session-b', { path: '/tmp/pane-b.png' });
    expect(app._sendInputAsync).toHaveBeenCalledWith('session-b', '/tmp/pane-b.png', { useMux: true });
  });

  it('shows the server reason in the toast when an upload fails', async () => {
    const app = loadImageInputApp();
    const reason = 'Prompt uploads are not supported for remote (SSH) sessions';
    app._uploadPasteImage = vi.fn(async () => {
      throw new Error(reason);
    });

    await app._uploadAndInsertImages([{ path: '/tmp/shot.png' }]);

    expect(app.showToast).toHaveBeenCalledWith(`1 failed: ${reason}`, 'error');
  });
});
