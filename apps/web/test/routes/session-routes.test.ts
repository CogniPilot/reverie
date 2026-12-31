import { planOfficeTerminal } from '../helpers/plan-office-driver.js';
import { trustedFixtureOwner } from '../helpers/trusted-owner-fixture.js';
/**
 * @fileoverview Tests for session route handlers.
 *
 * Uses app.inject() (Fastify's built-in test helper) — no real HTTP ports needed.
 * Port: N/A (app.inject doesn't open ports)
 *
 * These tests assert the UNIFORM response envelope (stable HTTP contract):
 *   success -> 2xx, { success: true, data: <payload> }
 *   error   -> 4xx/5xx, { success: false, error, errorCode }
 * The production server applies this via a preSerialization hook (server.ts).
 * The shared route harness doesn't install it, so we build a local harness here
 * that mirrors production: the same preSerialization envelope hook + the shared
 * route error handler, so assertions match the real wire format.
 */

import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest';
import Fastify, { type FastifyInstance } from 'fastify';
import fastifyCookie from '@fastify/cookie';
import fastifyMultipart from '@fastify/multipart';
import { dirname, join } from 'node:path';
import { existsSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { registryFilePath, reloadCliRegistry } from '../../src/config/cli-registry/registry.js';
import fs, { mkdtemp, rm, mkdir, writeFile, readFile, readdir, symlink } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { createMockRouteContext, type MockRouteContext } from '../mocks/index.js';
import { installRouteErrorHandler } from '../../src/web/route-error-handler.js';
import { ApiErrorCode, httpStatusForErrorCode } from '../../src/types.js';
import { Session } from '../../src/session.js';
import { runtimeSwitches } from '../../src/session-restart-policy.js';
import { LiveSessionMap } from '../../src/rust-front/live-session-map.js';
import { nativeOffice } from '../../src/owner-auth/native-module.js';
import { PAIRED_SESSION_READ } from '../../src/rust-front/session-reads.js';

// The real converter spawns a worker thread (TS worker file — not loadable
// under vitest); the conversion pipeline itself is covered by
// test/heic-jpeg-core.test.ts against the real heic-decode WASM.
const heicConvert = vi.hoisted(() => vi.fn(async () => Buffer.from('ffd8ffe000104a4649460001', 'hex')));
vi.mock('../../src/web/heic-jpeg-converter.js', () => ({ convertHeicToJpeg: heicConvert }));
// A tiny video cap so the streamed path's truncation branch is reachable in-process.
vi.mock('../../src/config/buffer-limits.js', async (orig) => ({
  ...(await orig<typeof import('../../src/config/buffer-limits.js')>()),
  MAX_PASTE_VIDEO_BYTES: 64,
}));

// In-memory remote store so remote-case tests can inject hosts/cases without real JSON files.
const remoteStore = vi.hoisted(() => ({
  hosts: [] as unknown[],
  cases: [] as unknown[],
  tmuxCheck: { ok: true, tmuxPath: '/usr/bin/tmux' } as { ok: boolean; tmuxPath?: string; error?: string },
}));
vi.mock('../../src/remote-hosts.js', async (orig) => {
  const actual = await orig<typeof import('../../src/remote-hosts.js')>();
  return {
    ...actual,
    readRemoteHosts: vi.fn(async () => remoteStore.hosts),
    readRemoteCases: vi.fn(async () => remoteStore.cases),
    // Stub the remote-tmux prereq probe so quick-start never shells out to ssh.
    checkRemoteTmuxAvailable: vi.fn(async () => remoteStore.tmuxCheck),
  };
});


// Bounded path probe: a live session's workspace can sit on a network mount that
// stopped answering, and the paste-image route probes it before the first disk
// touch (#516). Default is call-through so the real probe runs for the other
// routes here (create / quick-start); the paste-image tests drive the result via
// pathProbe.kind (reset to null right after, since it is process-wide).
const pathProbe = vi.hoisted(() => ({
  kind: null as import('../../src/utils/bounded-path-probe.js').PathProbeKind | null,
}));
vi.mock('../../src/utils/bounded-path-probe.js', async (orig) => {
  const actual = await orig<typeof import('../../src/utils/bounded-path-probe.js')>();
  return {
    ...actual,
    probePathKind: vi.fn((path: string, opts?: { pastCap?: boolean }) =>
      pathProbe.kind !== null ? Promise.resolve(pathProbe.kind) : actual.probePathKind(path, opts)
    ),
  };
});

import { registerSessionRoutes, _resetPasteRateBuckets } from '../../src/web/routes/session-routes.js';
import { resolveTerminalHistoryConfig } from '../../src/config/terminal-history.js';
import { describeUnknownPath, probePathKind } from '../../src/utils/bounded-path-probe.js';

interface LocalHarness {
  app: FastifyInstance;
  ctx: MockRouteContext;
}

/**
 * Build a Fastify instance that mirrors production's uniform-envelope behavior
 * (server.ts preSerialization hook) so the test wire format matches the contract:
 * bare payloads become { success: true, data }, and { success:false } error
 * envelopes get the conventional HTTP status from their errorCode.
 */
async function createEnvelopeHarness(
  registerFn: (app: FastifyInstance, ctx: MockRouteContext) => void,
  sessions?: LiveSessionMap,
): Promise<LocalHarness> {
  const app = Fastify({ logger: false });
  await app.register(fastifyCookie);
  await app.register(fastifyMultipart, {
    limits: { fileSize: 10 * 1024 * 1024, files: 1, fields: 4, parts: 5 },
  });

  const ctx = createMockRouteContext(undefined, sessions);
  registerFn(app, ctx);

  // Mirror production uniform response envelope (server.ts).
  app.addHook('preSerialization', (req, reply, payload: unknown, done) => {
    if (!req.url.startsWith('/api')) return done(null, payload);
    if (payload === null || typeof payload !== 'object') return done(null, payload);
    if (Buffer.isBuffer(payload) || typeof (payload as { pipe?: unknown }).pipe === 'function') {
      return done(null, payload);
    }
    const p = payload as { success?: unknown; errorCode?: unknown };
    if (p.success === false) {
      if (reply.statusCode === 200 && typeof p.errorCode === 'string') {
        reply.code(httpStatusForErrorCode(p.errorCode as ApiErrorCode));
      }
      return done(null, payload);
    }
    if (p.success === true) return done(null, payload);
    return done(null, { success: true, data: payload });
  });

  installRouteErrorHandler(app);
  await app.ready();

  return { app, ctx };
}

describe('effects on the originally selected live session', () => {
  let registry: LiveSessionMap;
  let guarded: LocalHarness;

  beforeEach(async () => {
    registry = new LiveSessionMap();
    guarded = await createEnvelopeHarness(
      (app, ctx) => registerSessionRoutes(app, ctx, { verifiedOwner: trustedFixtureOwner }),
      registry,
    );
  });

  afterEach(async () => { await guarded.app.close(); });

  // The same JS object, owner, mode and public ID can return under a new registration.
  function rebind() {
    const { sessions, _session: session } = guarded.ctx;
    expect(sessions.delete(session.id)).toBe(true);
    sessions.set(session.id, session);
  }

  it.each(['before', 'during'])('refuses a prompt when a switch starts %s provider preflight', async when => {
    const { _session: session, broadcast } = guarded.ctx;
    let release: (() => void) | undefined;
    const occupy = () => {
      release = runtimeSwitches.claim(session.id);
      expect(release).toBeTypeOf('function');
    };
    if (when === 'before') occupy();
    else session.assertProviderLaunchAdmission.mockImplementationOnce(occupy);
    try {
      const res = await guarded.app.inject({
        method: 'POST', url: `/api/sessions/${session.id}/run`, payload: { prompt: 'observe' },
      });
      expect(res.statusCode).toBe(409);
      expect(res.json().errorCode).toBe(ApiErrorCode.SESSION_BUSY);
      expect(session.runPrompt).not.toHaveBeenCalled();
      expect(broadcast).not.toHaveBeenCalled();
      expect(runtimeSwitches.has(session.id)).toBe(true);
    } finally {
      release?.();
    }
  });

  it('refuses a prompt when provider preflight reselects the same CLI', async () => {
    const { _session: session, broadcast } = guarded.ctx;
    session.assertProviderLaunchAdmission.mockImplementationOnce(() => {
      const previous = session.mode;
      session.setMode('shell');
      session.setMode(previous);
    });
    const res = await guarded.app.inject({
      method: 'POST', url: `/api/sessions/${session.id}/run`, payload: { prompt: 'observe' },
    });
    expect(res.statusCode).toBe(409);
    expect(session.runPrompt).not.toHaveBeenCalled();
    expect(broadcast).not.toHaveBeenCalled();
  });

  it.each(['cli', 'model'])('refuses an interactive launch after listener setup replaces the %s', async change => {
    const { _session: session, setupSessionListeners, broadcast } = guarded.ctx;
    setupSessionListeners.mockImplementationOnce(() => {
      if (change === 'model') session.setCustomModel(undefined);
      else {
        const previous = session.mode;
        session.setMode('shell');
        session.setMode(previous);
      }
    });
    const res = await guarded.app.inject({ method: 'POST', url: `/api/sessions/${session.id}/interactive` });
    expect(res.statusCode).toBe(409);
    expect(session.startInteractive).not.toHaveBeenCalled();
    expect(broadcast).not.toHaveBeenCalled();
  });

  it('refuses a run if provider preflight replaces the original registration', async () => {
    const { _session: session, broadcast } = guarded.ctx;
    session.assertProviderLaunchAdmission.mockImplementationOnce(rebind);
    const res = await guarded.app.inject({
      method: 'POST', url: `/api/sessions/${session.id}/run`, payload: { prompt: 'observe' },
    });
    expect(res.statusCode).toBe(409);
    expect(session.runPrompt).not.toHaveBeenCalled();
    expect(broadcast).not.toHaveBeenCalled();
  });

  it('does not announce an accepted prompt on a successor session', async () => {
    const { _session: session, broadcast } = guarded.ctx;
    session.runPrompt.mockImplementationOnce(async () => rebind());
    const res = await guarded.app.inject({
      method: 'POST', url: `/api/sessions/${session.id}/run`, payload: { prompt: 'observe' },
    });
    expect(res.statusCode).toBe(200);
    expect(session.runPrompt).toHaveBeenCalledOnce();
    expect(broadcast).not.toHaveBeenCalled();
  });

  it.each(['interactive', 'shell'])('refuses %s if the placement check sees a new registration', async kind => {
    const { _session: session, setupSessionListeners } = guarded.ctx;
    Object.defineProperty(session, 'remote', {
      configurable: true,
      get() {
        Object.defineProperty(session, 'remote', { configurable: true, value: undefined });
        rebind();
        return undefined;
      },
    });
    const res = await guarded.app.inject({ method: 'POST', url: `/api/sessions/${session.id}/${kind}` });
    expect(res.statusCode).toBe(409);
    expect(setupSessionListeners).not.toHaveBeenCalled();
    expect(session.startInteractive).not.toHaveBeenCalled();
    expect(session.startShell).not.toHaveBeenCalled();
  });

  it('stops publication after persistence changes the registration', async () => {
    const { _session: session, broadcast, persistSessionState } = guarded.ctx;
    persistSessionState.mockImplementationOnce(rebind);
    const res = await guarded.app.inject({ method: 'POST', url: `/api/sessions/${session.id}/interactive` });
    expect(res.statusCode).toBe(409);
    expect(session.startInteractive).toHaveBeenCalledOnce();
    expect(persistSessionState).toHaveBeenCalledOnce();
    expect(broadcast).not.toHaveBeenCalled();
  });

  it('ends publication when an interactive notification replaces the original registration', async () => {
    const { _session: session, broadcast, getSessionStateWithRespawn } = guarded.ctx;
    broadcast.mockImplementationOnce(rebind);
    const res = await guarded.app.inject({ method: 'POST', url: `/api/sessions/${session.id}/shell` });
    expect(res.statusCode).toBe(409);
    expect(session.startShell).toHaveBeenCalledOnce();
    expect(broadcast).toHaveBeenCalledOnce();
    expect(getSessionStateWithRespawn).not.toHaveBeenCalled();
  });

  it('keeps a closing terminal read-only until a new resize request after cleanup', async () => {
    const { _session: session } = guarded.ctx;
    const cleanup = registry.claimCleanup(session.id, false)!;
    const resize = () => guarded.app.inject({
      method: 'POST', url: `/api/sessions/${session.id}/resize`, payload: { cols: 100, rows: 32 },
    });
    expect((await resize()).statusCode).toBe(409);
    expect(session.resize).not.toHaveBeenCalled();
    expect(cleanup.release()).toBe(true);
    expect((await resize()).statusCode).toBe(200);
    expect(session.resize).toHaveBeenCalledOnce();
  });

  it('withholds geometry if reading the reported size replaces the registration', async () => {
    const session = guarded.ctx._session;
    Object.defineProperty(session, 'ptyGeometry', {
      get() {
        rebind();
        return { cols: 132, rows: 52 };
      },
    });
    const res = await guarded.app.inject({
      method: 'POST', url: `/api/sessions/${session.id}/resize`, payload: { cols: 100, rows: 32 },
    });
    expect(session.resize).toHaveBeenCalledOnce();
    expect(res.statusCode).toBe(409);
    expect(res.json().data).toBeUndefined();
  });

  it('withholds the private resize handoff when the view is replaced during selection', async () => {
    const { _session: session } = guarded.ctx;
    Object.assign(session, {
      frontTerminalResizeScope: () => {
        rebind();
        return { handle: 7, view: 2 };
      },
    });
    const res = await guarded.app.inject({
      method: 'POST', url: `/api/sessions/${session.id}/resize`, payload: { cols: 100, rows: 32 },
      headers: { 'x-reverie-terminal-resize': '1' },
    });
    expect(res.statusCode).toBe(409);
    expect(res.headers['x-reverie-terminal-resize']).toBeUndefined();
    expect(session.resize).not.toHaveBeenCalled();
  });
});

describe('session-routes', () => {
  let harness: LocalHarness;

  beforeEach(async () => {
    harness = await createEnvelopeHarness((app, ctx) => registerSessionRoutes(app, ctx, { verifiedOwner: trustedFixtureOwner }));
    // Reset remote store so tests start with empty hosts/cases and a passing tmux probe
    remoteStore.hosts = [];
    remoteStore.cases = [];
    remoteStore.tmuxCheck = { ok: true, tmuxPath: '/usr/bin/tmux' };
  });

  afterEach(async () => {
    await harness.app.close();
  });

  it('preserves the terminal fixture close barrier when parsed assistant output is empty', async () => {
    const barrier = 'BCPLAN_' + 'a'.repeat(64);
    harness.ctx._session.terminalBuffer = barrier + '\n❯ ';
    harness.ctx._session.textOutput = '';
    (harness.ctx.mux as { captureActivePaneBuffer?: unknown }).captureActivePaneBuffer = vi.fn(() => null);
    const parsed = await harness.app.inject({ method: 'GET', url: '/api/sessions/' + harness.ctx._sessionId + '/output' });
    expect(parsed.statusCode).toBe(200);
    expect(parsed.json().data.textOutput).toBe('');
    await expect(planOfficeTerminal(new Response(parsed.body, { status: parsed.statusCode }))).rejects.toThrow();
    const actual = await harness.app.inject({ method: 'GET', url: '/api/sessions/' + harness.ctx._sessionId + '/terminal' });
    expect(actual.statusCode).toBe(200);
    expect(await planOfficeTerminal(new Response(actual.body, { status: actual.statusCode }))).toContain(barrier);
  });

  // ========== POST /api/sessions/:id/send-key ==========

  describe('POST /api/sessions/:id/send-key', () => {
    it('asks the terminal owner to write into the admitted session', async () => {
      const tracked = vi.spyOn(harness.ctx._session, 'trackUserInput');
      const res = await harness.app.inject({
        method: 'POST',
        url: '/api/sessions/test-session-1/send-key',
        payload: { key: 'S-Enter' },
      });

      expect(res.statusCode).toBe(200);
      expect(harness.ctx.mux.sendNewline).toHaveBeenCalledExactlyOnceWith('test-session-1', 'line-feed', expect.any(Function));
      expect(tracked).toHaveBeenCalledExactlyOnceWith('\n');
    });

    describe('newline chord comes from the CLI registry (capabilities.newline)', () => {
      const sentChord = async (mode: string, key: string): Promise<string | undefined> => {
        harness.ctx.mux.sendNewline.mockClear();
        const session = harness.ctx._session as unknown as { mode: string };
        const before = session.mode;
        session.mode = mode;
        try {
          const res = await harness.app.inject({
            method: 'POST',
            url: '/api/sessions/test-session-1/send-key',
            payload: { key },
          });
          expect(res.statusCode).toBe(200);
        } finally {
          session.mode = before;
        }
        return harness.ctx.mux.sendNewline.mock.calls[0]?.[1];
      };

      it('sends a line feed for Shift+Enter to a CLI that declares nothing', async () => {
        expect(await sentChord('claude', 'S-Enter')).toBe('line-feed');
        expect(await sentChord('opencode', 'S-Enter')).toBe('line-feed');
      });

      it('sends a line feed to Codex too: no stock CLI declares a chord', async () => {
        expect(await sentChord('codex', 'S-Enter')).toBe('line-feed');
      });

      describe('a CLI that declares esc-enter (here via a user clis.json override of codex)', () => {
        beforeEach(() => {
          const file = registryFilePath();
          mkdirSync(dirname(file), { recursive: true });
          writeFileSync(
            file,
            JSON.stringify({ schemaVersion: 1, clis: { codex: { capabilities: { newline: 'esc-enter' } } } }),
            { mode: 0o600 }
          );
          reloadCliRegistry();
        });
        afterEach(() => {
          rmSync(registryFilePath(), { force: true });
          reloadCliRegistry();
        });

        it('sends Esc+Enter for Shift+Enter, and only to that CLI', async () => {
          expect(await sentChord('codex', 'S-Enter')).toBe('esc-enter');
          expect(await sentChord('claude', 'S-Enter')).toBe('line-feed');
        });

        it('still sends a line feed for Ctrl+Enter', async () => {
          expect(await sentChord('codex', 'C-Enter')).toBe('line-feed');
        });
      });

      it('always sends a line feed for Ctrl+Enter', async () => {
        expect(await sentChord('codex', 'C-Enter')).toBe('line-feed');
        expect(await sentChord('claude', 'C-Enter')).toBe('line-feed');
      });

      it('falls back to a line feed for a mode the registry does not know', async () => {
        expect(await sentChord('no-such-cli', 'S-Enter')).toBe('line-feed');
      });
    });

    it('rejects keys outside the hex allowlist without invoking tmux', async () => {
      const res = await harness.app.inject({
        method: 'POST',
        url: '/api/sessions/test-session-1/send-key',
        payload: { key: 'rm -rf' },
      });
      expect(JSON.parse(res.body).success).toBe(false);
      expect(harness.ctx.mux.sendNewline).not.toHaveBeenCalled();
    });

    it('holds input when the terminal owner cannot confirm the newline', async () => {
      const dispatch = harness.ctx.mux.sendNewline;
      dispatch.mockImplementationOnce(async () => 'unconfirmed');
      const tracked = vi.spyOn(harness.ctx._session, 'trackUserInput');
      const request = () => harness.app.inject({
        method: 'POST',
        url: '/api/sessions/test-session-1/send-key',
        payload: { key: 'S-Enter' },
      });
      const first = await request();
      expect(first.json()).toMatchObject({ success: false, recoveryRequired: true });
      expect(harness.ctx._session.terminalInputHeld).toBe(true);
      expect((await request()).json()).toMatchObject({ success: false });
      expect(dispatch).toHaveBeenCalledTimes(1);
      expect(tracked).not.toHaveBeenCalled();
    });
  });

  // ========== POST /api/sessions/:id/paste-image ==========

  describe('POST /api/sessions/:id/paste-image', () => {
    // Rate buckets are process-global; clear them so one test's uploads cannot
    // exhaust another's budget (the video bucket is only 3/min).
    beforeEach(() => _resetPasteRateBuckets());

    function imageUploadBody(boundary: string, filename: string, mimetype: string, imageBytes: Buffer): Buffer {
      return Buffer.concat([
        Buffer.from(
          `--${boundary}\r\n` +
            `Content-Disposition: form-data; name="image"; filename="${filename}"\r\n` +
            `Content-Type: ${mimetype}\r\n\r\n`
        ),
        imageBytes,
        Buffer.from(`\r\n--${boundary}--\r\n`),
      ]);
    }

    it('converts HEIC paste images to JPEG attachments when browser-side normalization falls back', async () => {
      const workDir = await mkdtemp(join(tmpdir(), 'reverie-heic-'));
      harness.ctx._session.workingDir = workDir;
      heicConvert.mockClear();

      const boundary = 'reverie-test-boundary';
      const heic = Buffer.from('00000034667479706865696300000000', 'hex');
      const res = await harness.app.inject({
        method: 'POST',
        url: `/api/sessions/${harness.ctx._sessionId}/paste-image`,
        headers: {
          host: 'reverie.test',
          origin: 'http://reverie.test',
          'content-type': `multipart/form-data; boundary=${boundary}`,
        },
        payload: imageUploadBody(boundary, 'IMG_4996.HEIC', 'image/heic', heic),
      });

      await rm(workDir, { recursive: true });

      expect(res.statusCode).toBe(200);
      const body = JSON.parse(res.body);
      expect(body.success).toBe(true);
      expect(body.data.path).toMatch(/\/\.reverie-uploads\/paste-\d+-[a-f0-9]{8}\.jpg$/);
      expect(heicConvert).toHaveBeenCalledWith(heic);
    });

    it('converts mislabeled HEIC (declared image/jpeg, HEIF bytes — the MIUI/Android case) via magic sniff', async () => {
      const workDir = await mkdtemp(join(tmpdir(), 'reverie-heic-mislabel-'));
      harness.ctx._session.workingDir = workDir;
      heicConvert.mockClear();

      const boundary = 'reverie-test-boundary';
      // ftyp brand mif1 — HEIF bytes hiding under a JPEG filename + MIME.
      const heic = Buffer.from('000000346674797061696631000000006d69663168656963', 'hex');
      heic.write('mif1', 8, 'ascii'); // major brand
      const res = await harness.app.inject({
        method: 'POST',
        url: `/api/sessions/${harness.ctx._sessionId}/paste-image`,
        headers: {
          host: 'reverie.test',
          origin: 'http://reverie.test',
          'content-type': `multipart/form-data; boundary=${boundary}`,
        },
        payload: imageUploadBody(boundary, 'IMG_2001.jpg', 'image/jpeg', heic),
      });

      await rm(workDir, { recursive: true });

      expect(res.statusCode).toBe(200);
      const body = JSON.parse(res.body);
      expect(body.success).toBe(true);
      expect(body.data.path).toMatch(/\/\.reverie-uploads\/paste-\d+-[a-f0-9]{8}\.jpg$/);
      expect(heicConvert).toHaveBeenCalledWith(heic);
    });

    const jpeg = Buffer.from('ffd8ffe000104a46494600010100', 'hex');
    const upload = (name: string, mime: string, bytes: Buffer) =>
      harness.app.inject({
        method: 'POST',
        url: `/api/sessions/${harness.ctx._sessionId}/paste-image`,
        headers: {
          host: 'reverie.test',
          origin: 'http://reverie.test',
          'content-type': 'multipart/form-data; boundary=reverie-test-boundary',
        },
        payload: imageUploadBody('reverie-test-boundary', name, mime, bytes),
      });

    it('writes into .reverie-uploads with a self-ignoring .gitignore, written once and never over a file already there', async () => {
      const workDir = await mkdtemp(join(tmpdir(), 'reverie-uploads-'));
      harness.ctx._session.workingDir = workDir;
      try {
        const first = await upload('shot.jpg', 'image/jpeg', jpeg);
        expect(first.statusCode).toBe(200);
        expect(JSON.parse(first.body).data.path).toMatch(/\/\.reverie-uploads\/paste-\d+-[a-f0-9]{8}\.jpg$/);
        expect(await readdir(workDir)).toEqual(['.reverie-uploads']);
        expect(await readFile(join(workDir, '.reverie-uploads', '.gitignore'), 'utf8')).toBe('*\n');

        await writeFile(join(workDir, '.reverie-uploads', '.gitignore'), 'theirs\n');
        expect((await upload('shot.jpg', 'image/jpeg', jpeg)).statusCode).toBe(200);
        expect(await readFile(join(workDir, '.reverie-uploads', '.gitignore'), 'utf8')).toBe('theirs\n');
      } finally {
        await rm(workDir, { recursive: true });
      }
    });

    it('takes back an ignore file whose write failed, so the next upload writes a real one', async () => {
      const workDir = await mkdtemp(join(tmpdir(), 'reverie-uploads-'));
      harness.ctx._session.workingDir = workDir;
      const ignoreFile = join(workDir, '.reverie-uploads', '.gitignore');
      // The exclusive create succeeds and the two-byte write fails, as on a full disk.
      const spy = vi.spyOn(fs, 'writeFile').mockImplementationOnce(async (path) => {
        await writeFile(path as string, '');
        throw Object.assign(new Error('no space left on device'), { code: 'ENOSPC' });
      });
      try {
        expect((await upload('shot.jpg', 'image/jpeg', jpeg)).statusCode).toBe(500);
        expect(existsSync(ignoreFile)).toBe(false);
        expect((await upload('shot.jpg', 'image/jpeg', jpeg)).statusCode).toBe(200);
        expect(await readFile(ignoreFile, 'utf8')).toBe('*\n');
      } finally {
        spy.mockRestore();
        await rm(workDir, { recursive: true });
      }
    });

    it('refuses a planted symlink at .reverie-uploads and writes nothing through it', async () => {
      const workDir = await mkdtemp(join(tmpdir(), 'reverie-uploads-'));
      const elsewhere = await mkdtemp(join(tmpdir(), 'reverie-elsewhere-'));
      harness.ctx._session.workingDir = workDir;
      await symlink(elsewhere, join(workDir, '.reverie-uploads'));
      try {
        const res = await upload('shot.jpg', 'image/jpeg', jpeg);
        expect(res.statusCode).toBe(403);
        expect(JSON.parse(res.body).error).toBe('.reverie-uploads is not a regular directory');
        expect(await readdir(elsewhere)).toEqual([]);
      } finally {
        await rm(workDir, { recursive: true });
        await rm(elsewhere, { recursive: true });
      }
    });

    it('refuses an upload for a remote session before touching disk', async () => {
      const workDir = await mkdtemp(join(tmpdir(), 'reverie-uploads-'));
      harness.ctx._session.workingDir = workDir;
      // A remote session's workingDir is the REMOTE path: a file written here is unreadable there.
      (harness.ctx._session as unknown as { remote: unknown }).remote = { hostId: 'gpu-box' };
      try {
        const res = await upload('shot.jpg', 'image/jpeg', jpeg);
        expect(res.statusCode).toBe(400);
        expect(JSON.parse(res.body).error).toMatch(/remote/);
        expect(await readdir(workDir)).toEqual([]);
      } finally {
        (harness.ctx._session as unknown as { remote: unknown }).remote = undefined;
        await rm(workDir, { recursive: true });
      }
    });

    it('returns 415 with the error envelope when HEIC conversion fails', async () => {
      heicConvert.mockClear();
      heicConvert.mockRejectedValueOnce(new Error('HEIC dimensions 30000x30000 exceed the 64MP decode limit'));

      const boundary = 'reverie-test-boundary';
      const heic = Buffer.from('00000034667479706865696300000000', 'hex');
      const res = await harness.app.inject({
        method: 'POST',
        url: `/api/sessions/${harness.ctx._sessionId}/paste-image`,
        headers: {
          host: 'reverie.test',
          origin: 'http://reverie.test',
          'content-type': `multipart/form-data; boundary=${boundary}`,
        },
        payload: imageUploadBody(boundary, 'IMG_4997.HEIC', 'image/heic', heic),
      });

      expect(res.statusCode).toBe(415);
      const body = JSON.parse(res.body);
      expect(body.success).toBe(false);
      expect(body.errorCode).toBe('INVALID_INPUT');
      expect(body.error).toMatch(/HEIC/);
    });

    it('rejects ftyp brands heic-decode cannot convert (e.g. heim) without invoking the converter', async () => {
      heicConvert.mockClear();

      const boundary = 'reverie-test-boundary';
      const heim = Buffer.from('00000034667479706865696d00000000', 'hex');
      const res = await harness.app.inject({
        method: 'POST',
        url: `/api/sessions/${harness.ctx._sessionId}/paste-image`,
        headers: {
          host: 'reverie.test',
          origin: 'http://reverie.test',
          'content-type': `multipart/form-data; boundary=${boundary}`,
        },
        payload: imageUploadBody(boundary, 'IMG_4998.HEIC', 'image/heic', heim),
      });

      expect(res.statusCode).toBe(415);
      expect(JSON.parse(res.body).success).toBe(false);
      expect(heicConvert).not.toHaveBeenCalled();
    });

    it('probes the session workspace past the stall cap before writing (#516)', async () => {
      const workDir = await mkdtemp(join(tmpdir(), 'reverie-uploads-'));
      harness.ctx._session.workingDir = workDir;
      try {
        // Clear right before the request so only THIS upload's call can satisfy the pin.
        vi.mocked(probePathKind).mockClear();
        const res = await upload('shot.jpg', 'image/jpeg', jpeg);
        expect(res.statusCode).toBe(200);
        expect(probePathKind).toHaveBeenCalledWith(workDir, { pastCap: true });
      } finally {
        await rm(workDir, { recursive: true });
      }
    });

    it('refuses with the describeUnknownPath message, and writes nothing, when the workspace does not answer', async () => {
      const workDir = await mkdtemp(join(tmpdir(), 'reverie-uploads-'));
      harness.ctx._session.workingDir = workDir;
      pathProbe.kind = 'unknown';
      try {
        const res = await upload('shot.jpg', 'image/jpeg', jpeg);
        expect(res.statusCode).toBe(422);
        const body = JSON.parse(res.body);
        expect(body.errorCode).toBe('OPERATION_FAILED');
        expect(body.error).toBe(describeUnknownPath('Workspace', workDir, { pastCap: true }));
        expect(await readdir(workDir)).toEqual([]);
      } finally {
        pathProbe.kind = null;
        await rm(workDir, { recursive: true });
      }
    });

    // `?kind=video`: the phone Attach button's camera-roll videos. Streamed to
    // disk under their own cap; without the flag the route stays image-only.
    const boundary = 'reverie-test-boundary';
    const movHeaders = {
      host: 'reverie.test',
      origin: 'http://reverie.test',
      'content-type': `multipart/form-data; boundary=${boundary}`,
    };
    // size + ftyp + "qt  " brand, as an iPhone writes it, padded past the 12-byte sniff.
    const qtMov = Buffer.concat([Buffer.from('0000001466747970717420200000000071742020', 'hex'), Buffer.alloc(20)]);

    it('streams a ?kind=video upload to .reverie-uploads under the video extension', async () => {
      const workDir = await mkdtemp(join(tmpdir(), 'reverie-video-'));
      harness.ctx._session.workingDir = workDir;
      const res = await harness.app.inject({
        method: 'POST',
        url: `/api/sessions/${harness.ctx._sessionId}/paste-image?kind=video`,
        headers: movHeaders,
        payload: imageUploadBody(boundary, 'IMG_0001.MOV', 'video/quicktime', qtMov),
      });
      expect(res.statusCode).toBe(200);
      const body = JSON.parse(res.body);
      expect(body.data.path).toMatch(/\/\.reverie-uploads\/paste-\d+-[a-f0-9]{8}\.mov$/);
      expect(await readFile(body.data.path)).toEqual(qtMov);
      await rm(workDir, { recursive: true });
    });

    it('accepts the registry video containers across their magic families (m4v, webm, ogv)', async () => {
      // The admitted set is VIDEO_ATTACHMENT_EXTENSIONS (mp4/webm/mov/m4v/ogv); mov is
      // covered above. These three exercise the three sniff families: ISO BMFF (m4v),
      // EBML (webm) and Ogg (ogv). Three per session stays inside the 3/min video budget.
      const workDir = await mkdtemp(join(tmpdir(), 'reverie-video-'));
      harness.ctx._session.workingDir = workDir;
      const m4v = Buffer.concat([Buffer.from('00000018667479706d703432', 'hex'), Buffer.alloc(16)]); // ftyp mp42
      const webm = Buffer.concat([Buffer.from('1a45dfa3a3428681', 'hex'), Buffer.alloc(16)]); // EBML
      const ogv = Buffer.concat([Buffer.from('4f67675300020000', 'hex'), Buffer.alloc(16)]); // "OggS"
      for (const [name, mime, bytes, ext] of [
        ['VID_0001.m4v', 'video/x-m4v', m4v, '.m4v'],
        ['VID_0002.webm', 'video/webm', webm, '.webm'],
        ['VID_0003.ogv', '', ogv, '.ogv'], // no MIME type: the name's extension carries it
      ] as const) {
        const res = await harness.app.inject({
          method: 'POST',
          url: `/api/sessions/${harness.ctx._sessionId}/paste-image?kind=video`,
          headers: movHeaders,
          payload: imageUploadBody(boundary, name, mime || 'application/octet-stream', bytes),
        });
        expect(res.statusCode, name).toBe(200);
        expect(JSON.parse(res.body).data.filename.endsWith(ext), name).toBe(true);
      }
      await rm(workDir, { recursive: true });
    });

    it('refuses 3gp and mkv, which a phone camera roll does not produce and the viewer cannot play', async () => {
      const workDir = await mkdtemp(join(tmpdir(), 'reverie-video-'));
      harness.ctx._session.workingDir = workDir;
      const threeGp = Buffer.concat([Buffer.from('0000001866747970336770340000000033677034', 'hex'), Buffer.alloc(20)]);
      const mkv = Buffer.concat([Buffer.from('1a45dfa3a3428681', 'hex'), Buffer.alloc(24)]);
      for (const [name, mime, bytes] of [
        ['VID.3gp', 'video/3gpp', threeGp],
        ['VID.mkv', 'video/x-matroska', mkv],
      ] as const) {
        const res = await harness.app.inject({
          method: 'POST',
          url: `/api/sessions/${harness.ctx._sessionId}/paste-image?kind=video`,
          headers: movHeaders,
          payload: imageUploadBody(boundary, name, mime, bytes),
        });
        expect(res.statusCode, name).toBe(400);
        expect(JSON.parse(res.body).error, name).toMatch(/Unsupported video type/);
      }
      await rm(workDir, { recursive: true });
    });

    it('rejects a video without the flag, so the image path stays image-only', async () => {
      const res = await harness.app.inject({
        method: 'POST',
        url: `/api/sessions/${harness.ctx._sessionId}/paste-image`,
        headers: movHeaders,
        payload: imageUploadBody(boundary, 'IMG_0001.MOV', 'video/quicktime', qtMov),
      });
      // The image path falls back to .png for an unknown type and fails its magic check.
      expect(res.statusCode).toBe(415);
      expect(JSON.parse(res.body).error).toMatch(/do not match declared type/);
    });

    it('refuses an image declared under ?kind=video, so nothing rides the video cap through memory', async () => {
      const res = await harness.app.inject({
        method: 'POST',
        url: `/api/sessions/${harness.ctx._sessionId}/paste-image?kind=video`,
        headers: movHeaders,
        payload: imageUploadBody(boundary, 'a.png', 'image/png', qtMov),
      });
      expect(res.statusCode).toBe(400);
      expect(JSON.parse(res.body).error).toMatch(/Unsupported video type/);
    });

    it('unlinks a ?kind=video upload whose bytes are not a video container', async () => {
      const workDir = await mkdtemp(join(tmpdir(), 'reverie-video-'));
      harness.ctx._session.workingDir = workDir;
      const png = Buffer.concat([Buffer.from('89504e470d0a1a0a', 'hex'), Buffer.alloc(24)]);
      const res = await harness.app.inject({
        method: 'POST',
        url: `/api/sessions/${harness.ctx._sessionId}/paste-image?kind=video`,
        headers: movHeaders,
        payload: imageUploadBody(boundary, 'fake.mov', 'video/quicktime', png),
      });
      expect(res.statusCode).toBe(415);
      expect(await readdir(join(workDir, '.reverie-uploads'))).toEqual(['.gitignore']); // the folder's own ignore file, no upload
      await rm(workDir, { recursive: true });
    });

    it('leaves no partial file behind when a ?kind=video transfer ends early', async () => {
      const workDir = await mkdtemp(join(tmpdir(), 'reverie-video-'));
      harness.ctx._session.workingDir = workDir;
      // The body stops mid-part: no closing boundary ever arrives.
      const cut = imageUploadBody(boundary, 'IMG_0003.MOV', 'video/quicktime', qtMov).subarray(0, -12);
      const res = await harness.app.inject({
        method: 'POST',
        url: `/api/sessions/${harness.ctx._sessionId}/paste-image?kind=video`,
        headers: movHeaders,
        payload: cut,
      });
      expect(res.statusCode).toBeGreaterThanOrEqual(400); // "Premature close" out of the write loop
      expect(await readdir(join(workDir, '.reverie-uploads'))).toEqual(['.gitignore']); // the folder's own ignore file, no upload
      await rm(workDir, { recursive: true });
    });

    it('unlinks a ?kind=video upload over the video cap and answers 413', async () => {
      const workDir = await mkdtemp(join(tmpdir(), 'reverie-video-'));
      harness.ctx._session.workingDir = workDir;
      const big = Buffer.concat([qtMov, Buffer.alloc(200)]); // cap is mocked to 64 bytes
      const res = await harness.app.inject({
        method: 'POST',
        url: `/api/sessions/${harness.ctx._sessionId}/paste-image?kind=video`,
        headers: movHeaders,
        payload: imageUploadBody(boundary, 'IMG_0002.MOV', 'video/quicktime', big),
      });
      expect(res.statusCode).toBe(413);
      expect(JSON.parse(res.body).error).toMatch(/too large/);
      expect(await readdir(join(workDir, '.reverie-uploads'))).toEqual(['.gitignore']); // the folder's own ignore file, no upload
      await rm(workDir, { recursive: true });
    });

    it('judges a ?kind=video upload on its header, before the body has landed on disk', async () => {
      const workDir = await mkdtemp(join(tmpdir(), 'reverie-video-'));
      harness.ctx._session.workingDir = workDir;
      // Mislabeled AND over the (64-byte) cap: the header verdict comes first, so the
      // answer is 415, never the 413 that would mean the whole body was taken in.
      const big = Buffer.concat([Buffer.from('89504e470d0a1a0a', 'hex'), Buffer.alloc(200)]);
      const res = await harness.app.inject({
        method: 'POST',
        url: `/api/sessions/${harness.ctx._sessionId}/paste-image?kind=video`,
        headers: movHeaders,
        payload: imageUploadBody(boundary, 'fake.mov', 'video/quicktime', big),
      });
      expect(res.statusCode).toBe(415);
      expect(await readdir(join(workDir, '.reverie-uploads'))).toEqual(['.gitignore']); // the folder's own ignore file, no upload
      await rm(workDir, { recursive: true });
    });

    it('refuses an upload for a remote session before touching disk, video or image', async () => {
      const workDir = await mkdtemp(join(tmpdir(), 'reverie-video-'));
      harness.ctx._session.workingDir = workDir;
      // A remote session's workingDir is the REMOTE path: a file written here is unreadable there.
      (harness.ctx._session as unknown as { remote: unknown }).remote = { hostId: 'gpu-box' };
      for (const [url, name, mime, bytes] of [
        [`/api/sessions/${harness.ctx._sessionId}/paste-image?kind=video`, 'IMG_0001.MOV', 'video/quicktime', qtMov],
        [
          `/api/sessions/${harness.ctx._sessionId}/paste-image`,
          'shot.png',
          'image/png',
          Buffer.from('89504e470d0a1a0a00000000', 'hex'),
        ],
      ] as const) {
        const res = await harness.app.inject({
          method: 'POST',
          url,
          headers: movHeaders,
          payload: imageUploadBody(boundary, name, mime, bytes),
        });
        expect(res.statusCode).toBe(400);
        expect(JSON.parse(res.body).error).toMatch(/remote/);
      }
      (harness.ctx._session as unknown as { remote: unknown }).remote = undefined;
      expect(await readdir(workDir)).toEqual([]);
      await rm(workDir, { recursive: true });
    });

    it('keeps the image path on its own size cap: a valid image past the video cap is accepted without the flag', async () => {
      const workDir = await mkdtemp(join(tmpdir(), 'reverie-uploads-'));
      harness.ctx._session.workingDir = workDir;
      try {
        // A real PNG far larger than the mocked 64-byte video cap but well under the
        // harness's 10MB image cap. If the video path's per-call cap override leaked
        // onto the image path, @fastify/multipart would truncate this and the magic
        // check would fail; without ?kind=video it must be accepted whole.
        const png = Buffer.concat([Buffer.from('89504e470d0a1a0a', 'hex'), Buffer.alloc(4096)]);
        const res = await harness.app.inject({
          method: 'POST',
          url: `/api/sessions/${harness.ctx._sessionId}/paste-image`,
          headers: movHeaders,
          payload: imageUploadBody(boundary, 'shot.png', 'image/png', png),
        });
        expect(res.statusCode).toBe(200);
        const body = JSON.parse(res.body);
        expect(body.data.path).toMatch(/\/\.reverie-uploads\/paste-\d+-[a-f0-9]{8}\.png$/);
        expect(await readFile(body.data.path)).toEqual(png);
      } finally {
        await rm(workDir, { recursive: true });
      }
    });

    it('caps ?kind=video at 3 per minute per session, far below the image rate, on its own bucket', async () => {
      const workDir = await mkdtemp(join(tmpdir(), 'reverie-uploads-'));
      harness.ctx._session.workingDir = workDir;
      try {
        for (let i = 0; i < 3; i++) {
          const ok = await harness.app.inject({
            method: 'POST',
            url: `/api/sessions/${harness.ctx._sessionId}/paste-image?kind=video`,
            headers: movHeaders,
            payload: imageUploadBody(boundary, `IMG_000${i}.MOV`, 'video/quicktime', qtMov),
          });
          expect(ok.statusCode).toBe(200);
        }
        const limited = await harness.app.inject({
          method: 'POST',
          url: `/api/sessions/${harness.ctx._sessionId}/paste-image?kind=video`,
          headers: movHeaders,
          payload: imageUploadBody(boundary, 'IMG_0004.MOV', 'video/quicktime', qtMov),
        });
        expect(limited.statusCode).toBe(429);
        expect(JSON.parse(limited.body).error).toMatch(/3 video uploads\/min/);
        // The image bucket is independent, so an image still goes through.
        const png = Buffer.concat([Buffer.from('89504e470d0a1a0a', 'hex'), Buffer.alloc(24)]);
        const img = await harness.app.inject({
          method: 'POST',
          url: `/api/sessions/${harness.ctx._sessionId}/paste-image`,
          headers: movHeaders,
          payload: imageUploadBody(boundary, 'shot.png', 'image/png', png),
        });
        expect(img.statusCode).toBe(200);
      } finally {
        await rm(workDir, { recursive: true });
      }
    });
  });

  // ========== GET /api/sessions ==========

  describe('GET /api/sessions', () => {
    it('returns session list when sessions exist', async () => {
      const res = await harness.app.inject({ method: 'GET', url: '/api/sessions' });
      expect(res.statusCode).toBe(200);
      const body = JSON.parse(res.body);
      expect(Array.isArray(body.data)).toBe(true);
      expect(body.data).toHaveLength(1);
    });

    it('returns empty array when no sessions', async () => {
      harness.ctx.sessions.clear();
      const res = await harness.app.inject({ method: 'GET', url: '/api/sessions' });
      expect(res.statusCode).toBe(200);
      expect(JSON.parse(res.body).data).toEqual([]);
    });

    it('scopes the native session list and paired detail to the caller', async () => {
      const visible = new Session({ workingDir: process.cwd(), owner: 'alice', mode: 'shell' });
      const hidden = new Session({ workingDir: process.cwd(), owner: 'bob', mode: 'shell' });
      const registry = new LiveSessionMap();
      const observe = (session: Session) => ({
        ...session.lightReadSnapshot(), viewerHealth: 'unknown' as const,
      });
      const one = vi.fn(observe);
      const scoped = await createEnvelopeHarness((app, ctx) => {
        app.addHook('onRequest', async (req) => {
          req.authUser = { username: 'alice', role: 'user' };
        });
        registry.clear();
        for (const session of [visible, hidden]) registry.set(session.id, session);
        ctx.sessionReads = {
          list: user => registry.readList(user, observe),
          access: (id, user) => registry.captureRead(id, user),
          response: (id, user) => registry.readResponse(id, user),
          detail: (id, user) => registry.readSession(id, user, one),
        };
        registerSessionRoutes(app, ctx, { pairedFront: true });
      }, registry);
      try {
        vi.stubEnv('REVERIE_MULTIUSER', '1');
        const headers = { [PAIRED_SESSION_READ]: '1' };
        const list = await scoped.app.inject({ url: '/api/sessions', headers });
        expect(list.statusCode).toBe(200);
        expect(list.json().data.map(({ id }: { id: string }) => id)).toEqual([visible.id]);
        const detail = await scoped.app.inject({ url: `/api/sessions/${hidden.id}`, headers });
        expect(detail.statusCode).toBe(404);
        expect(detail.headers[PAIRED_SESSION_READ]).toBeUndefined();
        expect(one).not.toHaveBeenCalled();
        one.mockImplementationOnce(session => {
          const row = observe(session);
          session.owner = 'bob';
          session.owner = 'alice';
          return row;
        });
        const changed = await scoped.app.inject({ url: `/api/sessions/${visible.id}`, headers });
        expect(changed.statusCode).toBe(404);
        expect(changed.headers[PAIRED_SESSION_READ]).toBeUndefined();
        const current = await scoped.app.inject({ url: `/api/sessions/${visible.id}`, headers });
        expect(current.statusCode).toBe(200);
        expect(current.headers[PAIRED_SESSION_READ]).toBe('1');
      } finally {
        await scoped.app.close();
        await Promise.all([visible.stop(), hidden.stop()]);
        vi.unstubAllEnvs();
      }
    });
  });

  // ========== GET /api/sessions/:id ==========

  describe('GET /api/sessions/:id', () => {
    it('returns session state for existing session', async () => {
      const res = await harness.app.inject({
        method: 'GET',
        url: `/api/sessions/${harness.ctx._sessionId}`,
      });
      expect(res.statusCode).toBe(200);
      const body = JSON.parse(res.body);
      expect(body.data.id).toBe(harness.ctx._sessionId);
    });

    it('returns error for unknown session', async () => {
      const res = await harness.app.inject({
        method: 'GET',
        url: '/api/sessions/nonexistent',
      });
      expect(res.statusCode).toBe(404);
      const body = JSON.parse(res.body);
      expect(body.success).toBe(false);
      expect(body.error).toBeDefined();
    });

  });

  // ========== DELETE /api/sessions/:id ==========

  describe('DELETE /api/sessions/:id', () => {
    it.each([
      'killMux=false&killMux=false',
      'killMux=false&killMux=true',
      'killMux=',
      'killMux=0',
      'killMux=FALSE',
      'killmux=false',
      'killMux[]=false',
    ])('rejects ambiguous teardown intent before selecting a terminal (%s)', async query => {
      for (const id of [harness.ctx._sessionId, 'saved-only']) {
        const response = await harness.app.inject({ method: 'DELETE', url: `/api/sessions/${id}?${query}` });
        expect(response.statusCode).toBe(400);
        expect(response.json().errorCode).toBe('INVALID_INPUT');
      }
      expect(harness.ctx.captureSessionDeletion).not.toHaveBeenCalled();
      expect(harness.ctx.retireDetachedSession).not.toHaveBeenCalled();
      expect(harness.ctx.cleanupSession).not.toHaveBeenCalled();
      expect(harness.ctx.broadcast).not.toHaveBeenCalled();
    });

    it('rejects misplaced intent in the body without selecting any session', async () => {
      for (const [url, payload] of [
        [`/api/sessions/${harness.ctx._sessionId}`, { killMux: false }],
        ['/api/sessions', { id: harness.ctx._sessionId }],
      ] as const) {
        const response = await harness.app.inject({ method: 'DELETE', url, payload });
        expect(response.statusCode).toBe(400);
        expect(response.json().errorCode).toBe('INVALID_INPUT');
      }
      expect(harness.ctx.captureSessionDeletion).not.toHaveBeenCalled();
      expect(harness.ctx.retireDetachedSession).not.toHaveBeenCalled();
      expect(harness.ctx.cleanupSession).not.toHaveBeenCalled();
    });

    it.each([true, false])('honours an explicit killMux=%s', async kill => {
      const id = harness.ctx._sessionId;
      const response = await harness.app.inject({ method: 'DELETE', url: `/api/sessions/${id}?killMux=${kill}` });
      expect(response.statusCode).toBe(200);
      expect(harness.ctx.cleanupSession).toHaveBeenCalledExactlyOnceWith(id, kill, 'user_delete');
    });

    it('deletes existing session', async () => {
      const res = await harness.app.inject({
        method: 'DELETE',
        url: `/api/sessions/${harness.ctx._sessionId}`,
      });
      expect(res.statusCode).toBe(200);
      const body = JSON.parse(res.body);
      expect(body.success).toBe(true);
      expect(harness.ctx.cleanupSession).toHaveBeenCalledWith(harness.ctx._sessionId, true, 'user_delete');
    });

    it('returns a conflict when the selected live registration cannot be claimed', async () => {
      harness.ctx.captureSessionDeletion.mockReturnValueOnce(async () => false);
      const res = await harness.app.inject({
        method: 'DELETE',
        url: `/api/sessions/${harness.ctx._sessionId}`,
      });
      expect(res.statusCode).toBe(409);
      expect(harness.ctx.cleanupSession).not.toHaveBeenCalled();
    });

    it('returns error for unknown session', async () => {
      const res = await harness.app.inject({
        method: 'DELETE',
        url: '/api/sessions/nonexistent',
      });
      expect(res.statusCode).toBe(404);
      const body = JSON.parse(res.body);
      expect(body.success).toBe(false);
    });

    it('never retires the saved session when a detach is repeated', async () => {
      harness.ctx.retireDetachedSession.mockReturnValueOnce('removed');
      const result = await harness.app.inject({ method: 'DELETE', url: '/api/sessions/saved-only?killMux=false' });
      expect(result.statusCode).toBe(404);
      expect(harness.ctx.retireDetachedSession).not.toHaveBeenCalled();
      expect(harness.ctx.broadcast).not.toHaveBeenCalled();
    });

    it('does not announce a detached deletion without a receipt from the selected saved row', async () => {
      harness.ctx.retireDetachedSession.mockReturnValueOnce('removed');
      const result = await harness.app.inject({ method: 'DELETE', url: '/api/sessions/no-receipt' });
      expect(result.statusCode).toBe(409);
      expect(harness.ctx.broadcast).not.toHaveBeenCalled();
    });

    it('expires an unused saved row selection when the retirement callback returns', async () => {
      const live = new LiveSessionMap();
      const saved = new (nativeOffice().OfficeStateSessions)();
      const id = 'late-retirement';
      saved.set(id, JSON.stringify({ id }));
      vi.spyOn(harness.ctx, 'reviewSessionDeletion').mockImplementationOnce(
        (endpoint, input) => live.reviewDeletion(endpoint, input, saved),
      );
      harness.ctx.retireDetachedSession.mockReturnValueOnce('removed');
      const response = await harness.app.inject({ method: 'DELETE', url: '/api/sessions/' + id });
      expect(response.statusCode).toBe(409);
      const [ticket] = harness.ctx.retireDetachedSession.mock.calls[0]!;
      expect(live.retireDetached(ticket, saved)).toBe('changed');
      expect(saved.get(id)).toBe(JSON.stringify({ id }));
      expect(harness.ctx.broadcast).not.toHaveBeenCalled();
    });

    it('retires a detached session through the guarded saved-row operation', async () => {
      const live = new LiveSessionMap();
      const saved = new (nativeOffice().OfficeStateSessions)();
      saved.set('ghost-session', JSON.stringify({ id: 'ghost-session' }));
      vi.spyOn(harness.ctx, 'reviewSessionDeletion').mockImplementationOnce(
        (endpoint, input) => live.reviewDeletion(endpoint, input, saved),
      );
      harness.ctx.retireDetachedSession.mockImplementationOnce(ticket => live.retireDetached(ticket, saved));
      const res = await harness.app.inject({
        method: 'DELETE',
        url: '/api/sessions/ghost-session',
      });
      expect(res.statusCode).toBe(200);
      const body = JSON.parse(res.body);
      expect(body.success).toBe(true);
      expect(harness.ctx.retireDetachedSession).toHaveBeenCalledWith(expect.objectContaining({ id: 'ghost-session' }));
      expect(harness.ctx.cleanupSession).not.toHaveBeenCalled();
      // Ark0N/Codeman#353 review: the persisted-only branch used to demote/remove
      // with no broadcast, so other open tabs kept showing the retired row until
      // their next unrelated fetch.
      expect(harness.ctx.broadcast).toHaveBeenCalledWith('session:deleted', { id: 'ghost-session' });
    });

    it('404s a persisted-only session id the state store does not recognize either', async () => {
      const res = await harness.app.inject({
        method: 'DELETE',
        url: '/api/sessions/truly-nonexistent',
      });
      expect(res.statusCode).toBe(404);
      expect(harness.ctx.broadcast).not.toHaveBeenCalledWith('session:deleted', expect.anything());
    });

    it('returns a conflict while a detached session has a restore claim', async () => {
      harness.ctx.retireDetachedSession.mockReturnValueOnce('held');
      const res = await harness.app.inject({
        method: 'DELETE',
        url: '/api/sessions/restore-active',
      });
      expect(res.statusCode).toBe(409);
      expect(harness.ctx.cleanupSession).not.toHaveBeenCalled();
      expect(harness.ctx.broadcast).not.toHaveBeenCalledWith('session:deleted', expect.anything());
    });
  });

  // ========== DELETE /api/sessions (delete all) ==========

  describe('DELETE /api/sessions', () => {
    it.each(['killMux=false', 'id=not-a-bulk-request'])('never expands a narrower request into a bulk stop (%s)', async query => {
      const response = await harness.app.inject({ method: 'DELETE', url: `/api/sessions?${query}` });
      expect(response.statusCode).toBe(400);
      expect(response.json().errorCode).toBe('INVALID_INPUT');
      expect(harness.ctx.captureSessionDeletion).not.toHaveBeenCalled();
      expect(harness.ctx.cleanupSession).not.toHaveBeenCalled();
    });

    it('deletes all sessions', async () => {
      const res = await harness.app.inject({
        method: 'DELETE',
        url: '/api/sessions',
      });
      expect(res.statusCode).toBe(200);
      const body = JSON.parse(res.body);
      expect(body.success).toBe(true);
      expect(body.data.killed).toBe(1);
      expect(harness.ctx.cleanupSession).toHaveBeenCalled();
    });

    it('captures only the reader’s own sessions and excludes sessions created during deletion', async () => {
      vi.stubEnv('REVERIE_MULTIUSER', '1');
      const scoped = await createEnvelopeHarness((app, ctx) => {
        app.addHook('onRequest', async req => { req.authUser = { username: 'alice', role: 'user' }; });
        registerSessionRoutes(app, ctx, { verifiedOwner: trustedFixtureOwner });
      });
      try {
        const current = scoped.ctx.sessions.get(scoped.ctx._sessionId)!;
        scoped.ctx.sessions.clear();
        const own = { ...current, id: 'selected', owner: 'alice' };
        scoped.ctx.sessions.set(own.id, own);
        scoped.ctx.sessions.set('foreign', { ...current, id: 'foreign', owner: 'bob' });
        scoped.ctx.sessions.set('unowned', { ...current, id: 'unowned', owner: undefined });
        for (const id of ['foreign', 'unowned']) {
          const response = await scoped.app.inject({ method: 'DELETE', url: `/api/sessions/${id}` });
          expect(response.statusCode).toBe(404);
        }
        expect(scoped.ctx.retireDetachedSession).not.toHaveBeenCalled();
        scoped.ctx.cleanupSession.mockImplementationOnce(async () => {
          scoped.ctx.sessions.set('new', { ...own, id: 'new' });
        });
        const result = await scoped.app.inject({ method: 'DELETE', url: '/api/sessions' });
        expect(result.json().data.killed).toBe(1);
        expect(scoped.ctx.captureSessionDeletion).toHaveBeenCalledExactlyOnceWith(own,
          expect.objectContaining({ id: own.id, killing: true, reason: 'user_bulk_delete' }));
        expect(scoped.ctx.cleanupSession).toHaveBeenCalledExactlyOnceWith(own.id, true, 'user_bulk_delete');
      } finally {
        await scoped.app.close();
        vi.unstubAllEnvs();
      }
    });

    it('stops the sweep when an adapter reports removal without publishing its own claim', async () => {
      const first = harness.ctx.sessions.get(harness.ctx._sessionId)!;
      const later = { ...first, id: 'after-unpublished' };
      harness.ctx.sessions.set(later.id, later);
      harness.ctx.captureSessionDeletion.mockReturnValueOnce(async () => true);
      const response = await harness.app.inject({ method: 'DELETE', url: '/api/sessions' });
      expect(response.statusCode).toBe(500);
      expect(harness.ctx.cleanupSession).not.toHaveBeenCalled();
      expect(harness.ctx.sessions.get(later.id)).toBe(later);
    });

    it('does not stop a later session when the previous deletion is unconfirmed', async () => {
      const first = harness.ctx.sessions.get(harness.ctx._sessionId)!;
      const later = { ...first, id: 'after-unconfirmed' };
      harness.ctx.sessions.set(later.id, later);
      harness.ctx.cleanupSession.mockRejectedValueOnce(new Error('Unconfirmed session stop'));
      const response = await harness.app.inject({ method: 'DELETE', url: '/api/sessions' });
      expect(response.statusCode).toBe(500);
      expect(harness.ctx.cleanupSession).toHaveBeenCalledExactlyOnceWith(first.id, true, 'user_bulk_delete');
      expect(harness.ctx.sessions.get(later.id)).toBe(later);
    });

    it('skips a registration replaced while an earlier session is being removed', async () => {
      const first = harness.ctx.sessions.get(harness.ctx._sessionId)!;
      const later = { ...first, id: 'later-cleanup' };
      harness.ctx.sessions.set(later.id, later);
      harness.ctx.cleanupSession.mockImplementationOnce(async () => {
        harness.ctx.sessions.set(later.id, { ...later });
      });

      const response = await harness.app.inject({ method: 'DELETE', url: '/api/sessions' });
      expect(response.json().data.killed).toBe(1);
      expect(harness.ctx.cleanupSession).toHaveBeenCalledExactlyOnceWith(first.id, true, 'user_bulk_delete');
    });

    it('skips a new registration even when it projects the same session object', async () => {
      const nativeSessions = new LiveSessionMap();
      const guarded = await createEnvelopeHarness(
        (app, ctx) => registerSessionRoutes(app, ctx, { verifiedOwner: trustedFixtureOwner }),
        nativeSessions
      );
      const first = guarded.ctx.sessions.get(guarded.ctx._sessionId)!;
      const later = { ...first, id: 'reinserted-cleanup' };
      guarded.ctx.sessions.set(later.id, later);
      guarded.ctx.cleanupSession.mockImplementationOnce(async () => {
        guarded.ctx.sessions.delete(later.id);
        guarded.ctx.sessions.set(later.id, later);
      });
      try {
        const response = await guarded.app.inject({ method: 'DELETE', url: '/api/sessions' });
        expect(response.json().data.killed).toBe(1);
        expect(guarded.ctx.cleanupSession).toHaveBeenCalledExactlyOnceWith(first.id, true, 'user_bulk_delete');
        expect(guarded.ctx.sessions.get(later.id)).toBe(later);
      } finally {
        await guarded.app.close();
      }
    });
  });

  // ========== PUT /api/sessions/:id/name ==========

  describe('PUT /api/sessions/:id/name', () => {
    it('renames session', async () => {
      const { selection, project } = nativeOffice().officeSessionSettingsHttp();
      const res = await harness.app.inject({
        method: 'PUT',
        url: `/api/sessions/${harness.ctx._sessionId}/name`,
        headers: { [selection]: project },
        payload: { name: 'new-name' },
      });
      expect(res.statusCode).toBe(200);
      expect(res.headers[selection]).toBeUndefined();
      const body = JSON.parse(res.body);
      expect(body.success).toBe(true);
      expect(body.data.name).toBe('new-name');
      expect(harness.ctx.persistSessionState).toHaveBeenCalled();
      expect(harness.ctx.broadcast).toHaveBeenCalledWith('session:updated', expect.anything());
    });

    it('gives the paired front the admitted name and leaves lookup refusals public', async () => {
      const { selection, project } = nativeOffice().officeSessionSettingsHttp();
      const paired = await createEnvelopeHarness((app, ctx) => registerSessionRoutes(app, ctx, { pairedFront: true }));
      try {
        const rename = (id: string) => paired.app.inject({
          method: 'PUT',
          url: `/api/sessions/${id}/name`,
          headers: { [selection]: project },
          payload: { name: 'new-name' },
        });
        const applied = await rename(paired.ctx._sessionId);
        expect(applied.headers[selection]).toBe('applied');
        expect(applied.json()).toEqual({ name: 'new-name' });
        const refused = await rename('missing-session');
        expect(refused.statusCode).toBe(404);
        expect(refused.headers[selection]).toBeUndefined();
      } finally {
        await paired.app.close();
      }
    });

    it('leaves a same-name options submission untouched', async () => {
      const name = harness.ctx._session.name;
      const res = await harness.app.inject({
        method: 'PUT',
        url: `/api/sessions/${harness.ctx._sessionId}/name`,
        payload: { name },
      });
      expect(res.json()).toEqual({ success: true, data: { name } });
      expect(harness.ctx.persistSessionState).not.toHaveBeenCalled();
      expect(harness.ctx.broadcast).not.toHaveBeenCalled();
    });

    it('returns error for unknown session', async () => {
      const res = await harness.app.inject({
        method: 'PUT',
        url: '/api/sessions/nonexistent/name',
        payload: { name: 'test' },
      });
      expect(res.statusCode).toBe(404);
      const body = JSON.parse(res.body);
      expect(body.success).toBe(false);
    });
  });

  // ========== PUT /api/sessions/:id/color ==========

  describe('PUT /api/sessions/:id/color', () => {
    it('sets session color', async () => {
      const res = await harness.app.inject({
        method: 'PUT',
        url: `/api/sessions/${harness.ctx._sessionId}/color`,
        payload: { color: 'blue' },
      });
      expect(res.statusCode).toBe(200);
      const body = JSON.parse(res.body);
      expect(body.success).toBe(true);
      expect(body.data.color).toBe('blue');
    });

    it('rejects invalid color', async () => {
      const res = await harness.app.inject({
        method: 'PUT',
        url: `/api/sessions/${harness.ctx._sessionId}/color`,
        payload: { color: 'neon-rainbow' },
      });
      expect(res.statusCode).toBe(400);
      const body = JSON.parse(res.body);
      expect(body.success).toBe(false);
    });
  });

  // ========== POST /api/sessions/:id/auto-resume ==========

  describe('POST /api/sessions/:id/auto-resume', () => {
    it('enables auto-resume on usage limit', async () => {
      const res = await harness.app.inject({
        method: 'POST',
        url: `/api/sessions/${harness.ctx._sessionId}/auto-resume`,
        payload: { enabled: true },
      });
      expect(res.statusCode).toBe(200);
      const body = JSON.parse(res.body);
      expect(body.success).toBe(true);
      expect(body.data.autoResume.enabled).toBe(true);
      const session = harness.ctx.sessions.get(harness.ctx._sessionId)!;
      expect(session.setAutoResume).toHaveBeenCalledWith(true);
      expect(harness.ctx.persistSessionState).toHaveBeenCalled();
      expect(harness.ctx.broadcast).toHaveBeenCalledWith('session:updated', expect.anything());
    });

    it('disables auto-resume', async () => {
      const session = harness.ctx.sessions.get(harness.ctx._sessionId)!;
      session.autoResumeEnabled = true;
      const res = await harness.app.inject({
        method: 'POST',
        url: `/api/sessions/${harness.ctx._sessionId}/auto-resume`,
        payload: { enabled: false },
      });
      expect(res.statusCode).toBe(200);
      const body = JSON.parse(res.body);
      expect(body.data.autoResume.enabled).toBe(false);
      expect(session.setAutoResume).toHaveBeenCalledWith(false);
    });

    it('rejects invalid body', async () => {
      const res = await harness.app.inject({
        method: 'POST',
        url: `/api/sessions/${harness.ctx._sessionId}/auto-resume`,
        payload: { enabled: 'yes' },
      });
      expect(res.statusCode).toBe(400);
      const body = JSON.parse(res.body);
      expect(body.success).toBe(false);
      expect(body.errorCode).toBe(ApiErrorCode.INVALID_INPUT);
    });

    it('returns 404 for unknown session', async () => {
      const res = await harness.app.inject({
        method: 'POST',
        url: '/api/sessions/nonexistent/auto-resume',
        payload: { enabled: true },
      });
      expect(res.statusCode).toBe(404);
      const body = JSON.parse(res.body);
      expect(body.success).toBe(false);
    });
  });

  // ========== POST /api/sessions/:id/input ==========

  describe('POST /api/sessions/:id/input', () => {
    it('sends input to session', async () => {
      const res = await harness.app.inject({
        method: 'POST',
        url: `/api/sessions/${harness.ctx._sessionId}/input`,
        payload: { input: 'hello' },
      });
      expect(res.statusCode).toBe(200);
      const body = JSON.parse(res.body);
      expect(body.success).toBe(true);
    });

    it('returns error for unknown session', async () => {
      const res = await harness.app.inject({
        method: 'POST',
        url: '/api/sessions/nonexistent/input',
        payload: { input: 'hello' },
      });
      expect(res.statusCode).toBe(404);
      const body = JSON.parse(res.body);
      expect(body.success).toBe(false);
    });

    it('re-checks the terminal of a provider-held session, names the owner action, and never replays the refused input', async () => {
      const url = `/api/sessions/${harness.ctx._sessionId}/input`;
      // eslint-disable-next-line @typescript-eslint/no-explicit-any
      const session = harness.ctx.sessions.get(harness.ctx._sessionId) as any;
      session.writeBuffer.length = 0;
      session.providerDispatchHeld = true;

      // The office cannot tell from the pane: refused, with the supported way out.
      const refused = await harness.app.inject({ method: 'POST', url, payload: { input: 'refused prompt', seq: 1, clientId: 'cid-hold' } });
      expect(refused.statusCode).toBe(409);
      expect(JSON.parse(refused.body)).toMatchObject({
        success: false,
        errorCode: ApiErrorCode.CONFLICT,
        recoveryRequired: true,
        code: 'PROVIDER_INPUT_HELD',
        reason: 'provider-not-visible',
        allowedActions: ['confirm-provider-running', 'report-provider-not-running', 'recheck-terminal'],
        reconcile: { method: 'POST', path: `/api/sessions/${harness.ctx._sessionId}/provider-hold`, requires: 'verified-owner' },
      });
      expect(session.reconcileProviderHold).toHaveBeenCalledTimes(1);
      expect(session.writeBuffer).toEqual([]);

      // The pane now shows the running agent: this request is delivered, the earlier one is not.
      session.providerHoldReading = { outcome: 'confirmed', source: 'screen', evidence: 'composer' };
      const delivered = await harness.app.inject({ method: 'POST', url, payload: { input: 'new prompt', seq: 2, clientId: 'cid-hold' } });
      expect(delivered.statusCode).toBe(200);
      expect(session.writeBuffer).toEqual(['new prompt']);
      expect(session.providerDispatchHeld).toBe(true);
      // Released: later input flows without another terminal check.
      const next = await harness.app.inject({ method: 'POST', url, payload: { input: '\r', seq: 3, clientId: 'cid-hold' } });
      expect(next.statusCode).toBe(200);
      expect(session.reconcileProviderHold).toHaveBeenCalledTimes(2);
      expect(session.writeBuffer).toEqual(['new prompt', '\r']);
    });

    it('rejects empty payload', async () => {
      const res = await harness.app.inject({
        method: 'POST',
        url: `/api/sessions/${harness.ctx._sessionId}/input`,
        payload: {},
      });
      expect(res.statusCode).toBe(400);
      const body = JSON.parse(res.body);
      expect(body.success).toBe(false);
    });

    it('applies a tagged (clientId, seq) input exactly once on redelivery', async () => {
      const url = `/api/sessions/${harness.ctx._sessionId}/input`;
      // eslint-disable-next-line @typescript-eslint/no-explicit-any
      const session = harness.ctx.sessions.get(harness.ctx._sessionId) as any;
      session.writeBuffer.length = 0;

      const post = (payload: unknown) => harness.app.inject({ method: 'POST', url, payload });

      // First delivery of seq 1 — applied (200, written once).
      const first = await post({ input: 'prompt', seq: 1, clientId: 'cid-1' });
      expect(first.statusCode).toBe(200);

      // Redelivery of the SAME seq (client never saw the ACK) — still 200, but
      // must NOT write again.
      const dup = await post({ input: 'prompt', seq: 1, clientId: 'cid-1' });
      expect(dup.statusCode).toBe(200);

      // A genuinely new seq — applied.
      const next = await post({ input: '\r', seq: 2, clientId: 'cid-1' });
      expect(next.statusCode).toBe(200);

      expect(session.writeBuffer).toEqual(['prompt', '\r']);
    });

    it('always applies untagged input (curl/legacy, no dedup)', async () => {
      const url = `/api/sessions/${harness.ctx._sessionId}/input`;
      // eslint-disable-next-line @typescript-eslint/no-explicit-any
      const session = harness.ctx.sessions.get(harness.ctx._sessionId) as any;
      session.writeBuffer.length = 0;

      const post = () => harness.app.inject({ method: 'POST', url, payload: { input: 'x' } });
      await post();
      await post();
      // No seq/clientId ⇒ no dedup ⇒ both writes land.
      expect(session.writeBuffer).toEqual(['x', 'x']);
    });
  });

  // ========== POST /api/sessions/:id/resize ==========

  describe('POST /api/sessions/:id/resize', () => {
    it('returns an empty geometry report when there is no attached pane', async () => {
      Object.assign(harness.ctx._session, { ptyGeometry: null });
      const res = await harness.app.inject({
        method: 'POST',
        url: `/api/sessions/${harness.ctx._sessionId}/resize`,
        payload: { cols: 120, rows: 40 },
      });
      expect(res.statusCode).toBe(200);
      const body = JSON.parse(res.body);
      expect(body.success).toBe(true);
      expect(body.data).toEqual({});
      expect(harness.ctx._session.resize).toHaveBeenCalledWith(120, 40, { viewportType: undefined, force: undefined });
    });

    it('reports the size held after resize arbitration when the desktop retains the pane', async () => {
      const held = { cols: 132, rows: 52 };
      harness.ctx._session.resize.mockImplementationOnce(() => {
        Object.assign(harness.ctx._session, { ptyGeometry: held });
      });
      const res = await harness.app.inject({
        method: 'POST',
        url: `/api/sessions/${harness.ctx._sessionId}/resize`,
        payload: { cols: 48, rows: 28, viewportType: 'mobile' },
      });
      expect(res.statusCode).toBe(200);
      const body = JSON.parse(res.body);
      expect(body.success).toBe(true);
      expect(body.data).toEqual(held);
      expect(harness.ctx._session.resize).toHaveBeenCalledWith(48, 28, { viewportType: 'mobile', force: undefined });
    });

    it('passes force resize through for redraw requests', async () => {
      const res = await harness.app.inject({
        method: 'POST',
        url: `/api/sessions/${harness.ctx._sessionId}/resize`,
        payload: { cols: 120, rows: 40, force: true },
      });
      expect(res.statusCode).toBe(200);
      const body = JSON.parse(res.body);
      expect(body.success).toBe(true);
      expect(harness.ctx._session.resize).toHaveBeenCalledWith(120, 40, { viewportType: undefined, force: true });
    });

    it('rejects cols exceeding max (500)', async () => {
      const res = await harness.app.inject({
        method: 'POST',
        url: `/api/sessions/${harness.ctx._sessionId}/resize`,
        payload: { cols: 501, rows: 24 },
      });
      expect(res.statusCode).toBe(400);
      const body = JSON.parse(res.body);
      expect(body.success).toBe(false);
    });

    it('rejects rows exceeding max (200)', async () => {
      const res = await harness.app.inject({
        method: 'POST',
        url: `/api/sessions/${harness.ctx._sessionId}/resize`,
        payload: { cols: 80, rows: 201 },
      });
      expect(res.statusCode).toBe(400);
      const body = JSON.parse(res.body);
      expect(body.success).toBe(false);
    });

    it('rejects zero dimensions', async () => {
      const res = await harness.app.inject({
        method: 'POST',
        url: `/api/sessions/${harness.ctx._sessionId}/resize`,
        payload: { cols: 0, rows: 24 },
      });
      expect(res.statusCode).toBe(400);
      const body = JSON.parse(res.body);
      expect(body.success).toBe(false);
    });
  });

  // ========== GET /api/sessions/:id/terminal ==========

  describe('GET /api/sessions/:id/terminal', () => {
    it('serves another request during a slow pane capture and discards the frame after a respawn', async () => {
      let resolveCapture!: (frame: string) => void;
      const capture = vi.fn(() => new Promise<string>((resolve) => { resolveCapture = resolve; }));
      harness.ctx.mux.captureActivePaneBuffer = capture;
      const id = harness.ctx._sessionId;
      const response = harness.app.inject({ method: 'GET', url: `/api/sessions/${id}/terminal?full=1` }).then((res) => res);
      try {
        await vi.waitFor(() => expect(capture).toHaveBeenCalledOnce());
        const list = await harness.app.inject({ method: 'GET', url: '/api/sessions' });
        expect(list.statusCode).toBe(200);
        harness.ctx._session.pid = (harness.ctx._session.pid ?? 0) + 1;
        harness.ctx._session.terminalBuffer = 'Replacement pane output';
        resolveCapture('Expired pane frame');
        const replay = await response;
        expect(replay.statusCode).toBe(200);
        expect(replay.json().data).toMatchObject({ source: 'history', terminalBuffer: 'Replacement pane output' });
      } finally {
        resolveCapture?.('');
        await response;
      }
    });

    it('discards a pane response if the pane changes during native response preparation', async () => {
      harness.ctx.mux.captureActivePaneBuffer = vi.fn(async () => 'Expired pane frame');
      const prototype = nativeOffice().OfficeTerminalReplay.prototype;
      const compose = prototype.compose;
      const replaced = vi.spyOn(prototype, 'compose').mockImplementationOnce(function (
        this: typeof prototype, input: Parameters<typeof compose>[0]
      ) {
        harness.ctx._session.pid = (harness.ctx._session.pid ?? 0) + 1;
        harness.ctx._session.terminalBuffer = 'Replacement pane output';
        return compose.call(this, input);
      });
      try {
        const res = await harness.app.inject({
          method: 'GET', url: `/api/sessions/${harness.ctx._sessionId}/terminal?full=1`,
        });
        expect(res.statusCode).toBe(200);
        expect(res.json().data).toMatchObject({ source: 'history', terminalBuffer: 'Replacement pane output' });
        expect(replaced).toHaveBeenCalledTimes(2);
      } finally {
        replaced.mockRestore();
      }
    });

    it('preserves UTF-16 tail accounting at the HTTP boundary', async () => {
      harness.ctx._session.terminalBuffer = 'A🙂';
      const res = await harness.app.inject({
        method: 'GET', url: `/api/sessions/${harness.ctx._sessionId}/terminal?tail=1`,
      });
      expect(res.statusCode).toBe(200);
      expect(res.json().data).toMatchObject({
        terminalBuffer: '\ude42', fullSize: 3, retainedBytes: 1, truncationReason: 'tail',
      });
    });

    it('returns terminal buffer', async () => {
      harness.ctx._session.terminalBuffer = 'hello world';
      const res = await harness.app.inject({
        method: 'GET',
        url: `/api/sessions/${harness.ctx._sessionId}/terminal`,
      });
      expect(res.statusCode).toBe(200);
      const body = JSON.parse(res.body);
      expect(body.data.terminalBuffer).toBeDefined();
    });

    // ── #258: a single `truncated` boolean could not distinguish "we tailed for
    // speed, the rest is still there" from "the oldest bytes are gone". The UI
    // needs that difference to know whether offering "Load full history" is a
    // promise it can keep.
    describe('truncation reason (#258)', () => {
      const lines = (n: number) => Array.from({ length: n }, (_, i) => `history line ${i}`).join('\n');

      beforeEach(() => {
        (harness.ctx.mux as { captureActivePaneBuffer?: unknown }).captureActivePaneBuffer = vi.fn(() => null);
        harness.ctx._session.mode = 'shell';
      });

      it('reports no reason when nothing was cut', async () => {
        harness.ctx._session.terminalBuffer = 'short buffer';
        const res = await harness.app.inject({
          method: 'GET',
          url: `/api/sessions/${harness.ctx._sessionId}/terminal`,
        });
        const body = JSON.parse(res.body);
        expect(body.data.truncated).toBe(false);
        expect(body.data.truncationReason).toBeNull();
        expect(body.data.retainedBytes).toBe(body.data.terminalBuffer.length);
      });

      it("reports 'tail' for an intentional partial replay", async () => {
        harness.ctx._session.terminalBuffer = lines(4000);
        const res = await harness.app.inject({
          method: 'GET',
          url: `/api/sessions/${harness.ctx._sessionId}/terminal?tail=500`,
        });
        const body = JSON.parse(res.body);
        expect(body.data.truncated).toBe(true);
        expect(body.data.truncationReason).toBe('tail');
        // fullSize describes what existed, retainedBytes what was sent.
        expect(body.data.retainedBytes).toBeLessThan(body.data.fullSize);
      });

      it("reports 'capped' when the byte ceiling dropped the oldest output", async () => {
        harness.ctx.getTerminalHistoryConfig = vi.fn(async () => ({
          ...resolveTerminalHistoryConfig({}),
          terminalBufferMaxBytes: 2000,
        }));
        harness.ctx._session.terminalBuffer = lines(4000);

        const res = await harness.app.inject({
          method: 'GET',
          url: `/api/sessions/${harness.ctx._sessionId}/terminal`,
        });
        const body = JSON.parse(res.body);
        expect(body.data.truncated).toBe(true);
        expect(body.data.truncationReason).toBe('capped');
      });

      it("keeps 'capped' when a tail cut lands on top of it", async () => {
        // Both sites fire. 'capped' is the stronger statement (bytes are gone),
        // so a subsequent tail must not downgrade it to the recoverable reason.
        harness.ctx.getTerminalHistoryConfig = vi.fn(async () => ({
          ...resolveTerminalHistoryConfig({}),
          terminalBufferMaxBytes: 2000,
        }));
        harness.ctx._session.terminalBuffer = lines(4000);

        const res = await harness.app.inject({
          method: 'GET',
          url: `/api/sessions/${harness.ctx._sessionId}/terminal?tail=500`,
        });
        const body = JSON.parse(res.body);
        expect(body.data.truncationReason).toBe('capped');
      });
    });

    it('does not strip VPA-like shell scrollback as Ink redraw bloat', async () => {
      const shellHistory = Array.from(
        { length: 3000 },
        (_, index) => `SHELL_SCROLLBACK_${String(index + 1).padStart(6, '0')} payload payload payload \x1b[1d`
      ).join('\n');
      harness.ctx._session.terminalBuffer = shellHistory;
      harness.ctx._session.mode = 'shell';
      (harness.ctx.mux as { captureActivePaneBuffer?: unknown }).captureActivePaneBuffer = vi.fn(() => null);

      const res = await harness.app.inject({
        method: 'GET',
        url: `/api/sessions/${harness.ctx._sessionId}/terminal`,
      });

      expect(res.statusCode).toBe(200);
      const body = JSON.parse(res.body);
      expect(body.data.terminalBuffer).toContain('SHELL_SCROLLBACK_000001');
      expect(body.data.terminalBuffer).toContain('SHELL_SCROLLBACK_003000');
    });

    it('preserves accumulated history before the live mux pane snapshot for Codex TUI replay', async () => {
      harness.ctx._session.terminalBuffer = 'hello world\nlater accumulated history';
      harness.ctx._session.mode = 'codex';
      (harness.ctx.mux as { captureActivePaneBuffer?: unknown }).captureActivePaneBuffer = vi.fn(
        () => 'visible tmux pane only\n› current prompt'
      );

      const res = await harness.app.inject({
        method: 'GET',
        url: `/api/sessions/${harness.ctx._sessionId}/terminal`,
      });

      expect(res.statusCode).toBe(200);
      const body = JSON.parse(res.body);
      expect(body.data.terminalBuffer).toContain('hello world');
      expect(body.data.terminalBuffer).toContain('later accumulated history');
      expect(body.data.terminalBuffer).toContain('\x1b[H\x1b[2Jvisible tmux pane only');
      expect(body.data.terminalBuffer.indexOf('hello world')).toBeLessThan(
        body.data.terminalBuffer.indexOf('visible tmux pane only')
      );
      // No ?full=1 → visible-frame capture (no fullHistory opts).
      expect(harness.ctx.mux.captureActivePaneBuffer).toHaveBeenCalledWith(
        harness.ctx._session.muxName,
        expect.not.objectContaining({ fullHistory: true }),
        undefined,
      );
    });

    // ── The geometry a capture was taken at ──
    //
    // A visible-frame capture repaints each row at an absolute position
    // (`\x1b[<row>;1H`). A terminal with fewer rows than the pane clamps every
    // address past its own height onto its last line, so the overflow rows
    // overwrite each other and the rows they land on are lost. The client can
    // only notice that if the response says what height the frame was built
    // for, which is what captureRows/captureCols carry.

    it('reports the geometry the capture was really taken at', async () => {
      harness.ctx._session.terminalBuffer = '';
      const pane = {
        sessionId: harness.ctx._sessionId,
        muxName: harness.ctx._session.muxName!,
        pid: 1234,
        createdAt: 1,
        workingDir: harness.ctx._session.workingDir,
        mode: 'shell' as const,
        attached: true,
      };
      vi.mocked(harness.ctx.mux.getSession).mockReturnValue(pane);
      (harness.ctx.mux as { captureActivePaneBuffer?: unknown }).captureActivePaneBuffer = vi.fn(
        (_name: string, opts?: { capturedGeometry?: { cols: number; rows: number } }) => {
          // Stand in for TmuxManager, which fills this from the pane itself.
          if (opts) opts.capturedGeometry = { cols: 100, rows: 50 };
          return 'visible frame';
        }
      );

      const res = await harness.app.inject({
        method: 'GET',
        url: `/api/sessions/${harness.ctx._sessionId}/terminal`,
      });

      const body = JSON.parse(res.body);
      expect(harness.ctx.mux.captureActivePaneBuffer).toHaveBeenCalledWith(pane.muxName, expect.any(Object), pane);
      expect(body.data.source).toBe('mux-visible');
      expect(body.data.captureCols).toBe(100);
      expect(body.data.captureRows).toBe(50);
    });

    it('omits the geometry when the capture reports none', async () => {
      // The cursor query can fail, and a byte-history response never captures
      // at all. Neither frame was positioned, so neither can be damaged by a
      // terminal of the wrong size. Naming the session's own PTY size here
      // would describe a geometry no frame was built for, and the client would
      // read it as a mismatch worth replaying for.
      harness.ctx._session.terminalBuffer = 'byte history only';
      (harness.ctx.mux as { captureActivePaneBuffer?: unknown }).captureActivePaneBuffer = vi.fn(() => null);

      const res = await harness.app.inject({
        method: 'GET',
        url: `/api/sessions/${harness.ctx._sessionId}/terminal`,
      });

      const body = JSON.parse(res.body);
      expect(body.data.source).toBe('history');
      expect(body.data.captureCols).toBeUndefined();
      expect(body.data.captureRows).toBeUndefined();
    });

    it('omits the geometry when the capture reported a size but returned nothing', async () => {
      // A capture can report geometry and still hand back no frame. The
      // full-history path writes `capturedGeometry` from the cursor query, then
      // returns '' for a pane holding nothing visible, which drops the source
      // to `history` with the geometry already recorded. Reporting it there
      // would name a size for a body that is the byte stream.
      harness.ctx._session.terminalBuffer = 'byte history only';
      (harness.ctx.mux as { captureActivePaneBuffer?: unknown }).captureActivePaneBuffer = vi.fn(
        (_name: string, opts?: { capturedGeometry?: { cols: number; rows: number } }) => {
          if (opts) opts.capturedGeometry = { cols: 100, rows: 50 };
          return '';
        }
      );

      const res = await harness.app.inject({
        method: 'GET',
        url: `/api/sessions/${harness.ctx._sessionId}/terminal?full=1`,
      });

      const body = JSON.parse(res.body);
      expect(body.data.source).toBe('history');
      expect(body.data.captureCols).toBeUndefined();
      expect(body.data.captureRows).toBeUndefined();
    });

    it('reports how many scrollback rows tmux holds for the captured pane', async () => {
      // `truncated` measures the byte stream; this is what a `full=1` pull can
      // return. 0 (a fullscreen CLI in the alternate screen) is the case where
      // the client must not offer to load the rest.
      harness.ctx._session.terminalBuffer = 'x'.repeat(4096);
      (harness.ctx.mux as { captureActivePaneBuffer?: unknown }).captureActivePaneBuffer = vi.fn(
        (
          _name: string,
          opts?: { capturedGeometry?: { cols: number; rows: number }; capturedHistoryLines?: number }
        ) => {
          if (opts) {
            opts.capturedGeometry = { cols: 100, rows: 50 };
            opts.capturedHistoryLines = 0;
          }
          return 'visible frame';
        }
      );

      const res = await harness.app.inject({
        method: 'GET',
        url: `/api/sessions/${harness.ctx._sessionId}/terminal?tail=1024`,
      });

      const body = JSON.parse(res.body);
      expect(body.data.truncated).toBe(true);
      expect(body.data.paneHistoryLines).toBe(0);
    });

    it("omits paneHistoryLines for a remote session, whose local pane's 0 is not the remote history", async () => {
      // The local pane hosts the remote tmux client in the alternate screen, so it
      // reports 0, while full=1 reads the real scrollback from the remote tmux.
      const session = harness.ctx._session as unknown as { remote?: unknown };
      session.remote = { hostId: 'h1', label: 'workerfour', host: 'workerfour.lan', username: 'operator', remotePath: '/home/operator' };
      harness.ctx._session.terminalBuffer = 'x'.repeat(4096);
      (harness.ctx.mux as { captureActivePaneBuffer?: unknown }).captureActivePaneBuffer = vi.fn(
        (_name: string, opts?: { capturedHistoryLines?: number }) => {
          if (opts) opts.capturedHistoryLines = 0;
          return 'visible frame';
        }
      );
      try {
        const res = await harness.app.inject({
          method: 'GET',
          url: `/api/sessions/${harness.ctx._sessionId}/terminal?tail=1024`,
        });
        const body = JSON.parse(res.body);
        expect(body.data.truncated).toBe(true);
        expect(body.data.paneHistoryLines).toBeUndefined();
      } finally {
        session.remote = undefined;
      }
    });

    it('omits paneHistoryLines when the body is the byte history, not a capture', async () => {
      harness.ctx._session.terminalBuffer = 'byte history only';
      (harness.ctx.mux as { captureActivePaneBuffer?: unknown }).captureActivePaneBuffer = vi.fn(
        (_name: string, opts?: { capturedHistoryLines?: number }) => {
          if (opts) opts.capturedHistoryLines = 12;
          return null;
        }
      );

      const res = await harness.app.inject({
        method: 'GET',
        url: `/api/sessions/${harness.ctx._sessionId}/terminal`,
      });

      const body = JSON.parse(res.body);
      expect(body.data.source).toBe('history');
      expect(body.data.paneHistoryLines).toBeUndefined();
    });

    // ── COD-47: full tmux scrollback replay on full page reload ──
    it('full reload (?full=1) requests full tmux history and replays boundary markers', async () => {
      // A realistic scrollback-length capture: ~5000 lines, well past one screen.
      const firstLine = 'SCROLLBACK_FIRST_LINE_0001';
      const lastLine = 'SCROLLBACK_LAST_LINE_5000';
      const lines: string[] = [firstLine];
      for (let i = 2; i <= 4999; i++) {
        lines.push(`scrollback line ${String(i).padStart(4, '0')} lorem ipsum payload`);
      }
      lines.push(lastLine);
      const fullHistoryCapture = lines.join('\n');

      harness.ctx._session.mode = 'shell';
      harness.ctx._session.terminalBuffer = '';
      const captureSpy = vi.fn((_name: string, opts?: { fullHistory?: boolean }) =>
        opts?.fullHistory ? fullHistoryCapture : 'only the visible frame'
      );
      (harness.ctx.mux as { captureActivePaneBuffer?: unknown }).captureActivePaneBuffer = captureSpy;

      const res = await harness.app.inject({
        method: 'GET',
        url: `/api/sessions/${harness.ctx._sessionId}/terminal?full=1`,
      });

      expect(res.statusCode).toBe(200);
      const body = JSON.parse(res.body);
      // Full reload asked tmux for the entire scrollback, with the configured
      // capture bounds (history-line limit + byte cap for exec maxBuffer).
      expect(captureSpy).toHaveBeenCalledWith(
        harness.ctx._session.muxName,
        expect.objectContaining({
          fullHistory: true,
          historyLimitLines: expect.any(Number),
          maxCaptureBytes: expect.any(Number),
        }),
        undefined,
      );
      // Both boundary markers survived the capture → route pipeline.
      expect(body.data.terminalBuffer).toContain(firstLine);
      expect(body.data.terminalBuffer).toContain(lastLine);
      expect(body.data.source).toBe('mux-full-history');
      expect(typeof body.data.fullSize).toBe('number');
      expect(res.headers['server-timing']).toMatch(/^capture;dur=\d+\.\d, prepare;dur=\d+\.\d, total;dur=\d+\.\d$/);
    });

    it('full reload with a tail (?full=1&tail=) cuts the full capture to its newest bytes, cursor restore intact', async () => {
      // A Shell scroll-to-top asks for exactly this (`_maybeRefetchFullHistory`):
      // tmux's whole scrollback, bounded to the tab-switch tail size. The client
      // relies on all three answers below, so a refactor that dropped the tail on
      // a full capture (an unbounded pull from an ordinary scroll) or cut off the
      // closing cursor move (a caret parked below the prompt) must fail here.
      const tail = 1024 * 1024;
      const oldestMarker = 'BOUNDED_OLDEST_LINE_00001';
      const newestMarker = 'BOUNDED_NEWEST_LINE_40000';
      const rows: string[] = [oldestMarker];
      for (let i = 2; i < 40_000; i++) rows.push(`shell history line ${String(i).padStart(5, '0')} lorem ipsum`);
      rows.push(newestMarker);
      // The replay restores the cursor up from the last row, then across to its column.
      const cursorRestore = '\x1b[3A\r\x1b[2C';
      const fullHistoryCapture = `${rows.join('\r\n')}${cursorRestore}`;
      expect(fullHistoryCapture.length).toBeGreaterThan(tail);

      harness.ctx._session.mode = 'shell';
      harness.ctx._session.terminalBuffer = '';
      const captureSpy = vi.fn((_name: string, opts?: { fullHistory?: boolean }) =>
        opts?.fullHistory ? fullHistoryCapture : 'only the visible frame'
      );
      (harness.ctx.mux as { captureActivePaneBuffer?: unknown }).captureActivePaneBuffer = captureSpy;

      const res = await harness.app.inject({
        method: 'GET',
        url: `/api/sessions/${harness.ctx._sessionId}/terminal?full=1&tail=${tail}`,
      });

      expect(res.statusCode).toBe(200);
      const body = JSON.parse(res.body);
      // Still the scrollback, not the visible frame a plain `?tail=` gets.
      expect(captureSpy).toHaveBeenCalledWith(
        harness.ctx._session.muxName,
        expect.objectContaining({ fullHistory: true }),
        undefined,
      );
      expect(body.data.source).toBe('mux-full-history');
      // Recoverable, not 'capped': Load full history can still bring the rest back.
      expect(body.data.truncated).toBe(true);
      expect(body.data.truncationReason).toBe('tail');
      expect(body.data.fullSize).toBe(fullHistoryCapture.length);
      expect(body.data.terminalBuffer.length).toBeLessThanOrEqual(tail);
      expect(body.data.terminalBuffer).toContain(newestMarker);
      expect(body.data.terminalBuffer).not.toContain(oldestMarker);
      expect(body.data.terminalBuffer.endsWith(`${newestMarker}${cursorRestore}`)).toBe(true);
    });

    it('`lines=` bounds the history a full capture reads, clamped to the configured limit', async () => {
      // Grid tiles send it (TerminalTile._historyLinesQuery): without it a full
      // capture reads the whole history limit synchronously, and `tail` cuts it
      // only afterwards. Absent or malformed, the limit itself, as before.
      const limit = (await harness.ctx.getTerminalHistoryConfig()).tmuxHistoryLimit;
      harness.ctx._session.mode = 'claude';
      const captureSpy = vi.fn((_name: string, _opts?: { historyLimitLines?: number }) => 'captured frame');
      (harness.ctx.mux as { captureActivePaneBuffer?: unknown }).captureActivePaneBuffer = captureSpy;
      const linesFor = async (query: string) => {
        captureSpy.mockClear();
        await harness.app.inject({ method: 'GET', url: `/api/sessions/${harness.ctx._sessionId}/terminal?${query}` });
        return captureSpy.mock.calls[0]?.[1]?.historyLimitLines;
      };

      expect(await linesFor(`full=1&tail=${1024 * 1024}&lines=10040`)).toBe(10040);
      expect(await linesFor('full=1&lines=1')).toBe(1);
      expect(await linesFor('full=1')).toBe(limit);
      expect(await linesFor(`full=1&lines=${limit + 5}`)).toBe(limit);
      for (const bad of ['0', '-5', 'abc', '1.5', '', '1e4', '0000002599']) {
        expect(await linesFor(`full=1&lines=${bad}`), `lines=${bad}`).toBe(limit);
      }
    });

    it('reads archived SSH history from the Office terminal recording', async () => {
      Object.assign(harness.ctx._session, { remote: { hostId: 'archived-host' }, mode: 'shell' });
      harness.ctx._session.terminalBuffer = 'archived Office recording';
      const response = await harness.app.inject({
        method: 'GET',
        url: '/api/sessions/' + harness.ctx._sessionId + '/terminal?full=1',
      });
      expect(response.statusCode).toBe(200);
      expect(response.json().data.terminalBuffer).toContain('archived Office recording');
    });

    it('`lines=` leaves a visible-frame capture (no full=1) exactly as it was', async () => {
      harness.ctx._session.mode = 'shell';
      const captureSpy = vi.fn(() => 'only the visible frame');
      (harness.ctx.mux as { captureActivePaneBuffer?: unknown }).captureActivePaneBuffer = captureSpy;
      await harness.app.inject({
        method: 'GET',
        url: `/api/sessions/${harness.ctx._sessionId}/terminal?tail=${1024 * 1024}&lines=500`,
      });
      expect(captureSpy).toHaveBeenCalledWith(harness.ctx._session.muxName, {}, undefined);
    });

    // A shell's tab-select load reads a `lines=` window SMALLER than xterm's
    // scrollback, so a cut there is real: the client must hear that tmux holds
    // more, or it treats the window as the whole history and scroll-to-top
    // stops offering the rest. tmux reports its history depth on the capture.
    it('reports a `lines=` cut of tmux history as a recoverable tail truncation', async () => {
      harness.ctx._session.mode = 'shell';
      const lineCountFor = async (lines: number, historySize: number | undefined) => {
        (harness.ctx.mux as { captureActivePaneBuffer?: unknown }).captureActivePaneBuffer = vi.fn(
          (_name: string, opts?: { capturedHistoryLines?: number }) => {
            if (opts && historySize !== undefined) opts.capturedHistoryLines = historySize;
            return 'captured rows\r\nlast row';
          }
        );
        const res = await harness.app.inject({
          method: 'GET',
          url: `/api/sessions/${harness.ctx._sessionId}/terminal?full=1&tail=${1024 * 1024}&lines=${lines}`,
        });
        const data = JSON.parse(res.body).data;
        return { truncated: data.truncated, reason: data.truncationReason, linesCut: data.historyLinesCut };
      };

      expect(await lineCountFor(10000, 25000)).toEqual({ truncated: true, reason: 'tail', linesCut: true });
      expect(await lineCountFor(10000, 10000)).toEqual({ truncated: false, reason: null, linesCut: false });
      expect(await lineCountFor(10000, 400)).toEqual({ truncated: false, reason: null, linesCut: false });
      // No depth reported (an older tmux, a failed query): nothing is claimed.
      expect(await lineCountFor(10000, undefined)).toEqual({ truncated: false, reason: null, linesCut: false });
    });

    // Without `lines=` the bound is the configured ceiling. On tmux before 3.7 a
    // live pane keeps history deeper than a lowered ceiling, which no request
    // can read, so reporting it as a recoverable cut would offer Load full
    // history on a pull that can never return more.
    it('reports no cut for a full capture without `lines=`, nor for `lines=` at the ceiling', async () => {
      harness.ctx._session.mode = 'shell';
      const limit = (await harness.ctx.getTerminalHistoryConfig()).tmuxHistoryLimit;
      (harness.ctx.mux as { captureActivePaneBuffer?: unknown }).captureActivePaneBuffer = vi.fn(
        (_name: string, opts?: { capturedHistoryLines?: number }) => {
          if (opts) opts.capturedHistoryLines = limit * 5;
          return 'captured rows\r\nlast row';
        }
      );
      for (const query of ['full=1', `full=1&tail=${1024 * 1024}`, `full=1&lines=${limit}`]) {
        const res = await harness.app.inject({
          method: 'GET',
          url: `/api/sessions/${harness.ctx._sessionId}/terminal?${query}`,
        });
        const data = JSON.parse(res.body).data;
        expect({ truncated: data.truncated, reason: data.truncationReason }, query).toEqual({
          truncated: false,
          reason: null,
        });
      }
    });

    // A nested tmux (remote SSH and Docker cases, or `tmux` run by hand in a
    // shell) holds the pane in the alternate screen, where tmux keeps no
    // history: the full capture is one screen. `alt=recording` (a shell's
    // automatic load) then gets the visible frame over the byte recording,
    // which still carries the scrollback.
    describe('alt=recording on a pane in the alternate screen', () => {
      const install = (alternateOn: boolean | undefined) => {
        const spy = vi.fn((_name: string, opts?: { fullHistory?: boolean; capturedAlternateOn?: boolean }) => {
          if (opts?.fullHistory) {
            if (alternateOn !== undefined) opts.capturedAlternateOn = alternateOn;
            return 'one screen of full capture';
          }
          return 'visible frame';
        });
        (harness.ctx.mux as { captureActivePaneBuffer?: unknown }).captureActivePaneBuffer = spy;
        return spy;
      };
      const load = async (query: string) => {
        const res = await harness.app.inject({
          method: 'GET',
          url: `/api/sessions/${harness.ctx._sessionId}/terminal?${query}`,
        });
        return JSON.parse(res.body).data;
      };

      beforeEach(() => {
        harness.ctx._session.mode = 'shell';
        harness.ctx._session.terminalBuffer = 'recorded scrollback\r\n';
      });

      it('falls back to the visible frame over the tailed byte recording', async () => {
        const spy = install(true);
        const data = await load(`full=1&tail=${1024 * 1024}&alt=recording&lines=10000`);
        expect(spy).toHaveBeenCalledTimes(2);
        expect(spy.mock.calls[1][1]).toEqual({});
        expect(data.source).toBe('mux-visible');
        expect(data.terminalBuffer).toContain('recorded scrollback');
        expect(data.terminalBuffer).toContain('visible frame');
        expect(data.terminalBuffer).not.toContain('one screen of full capture');
      });

      it('keeps the full capture when the pane is in the normal screen or tmux did not say', async () => {
        for (const alternateOn of [false, undefined]) {
          const spy = install(alternateOn);
          const data = await load(`full=1&tail=${1024 * 1024}&alt=recording&lines=10000`);
          expect(spy, String(alternateOn)).toHaveBeenCalledTimes(1);
          expect(data.source).toBe('mux-full-history');
          expect(data.terminalBuffer).toContain('one screen of full capture');
        }
      });

      it('keeps the full capture without the opt-in (agents, Load full history, scroll pulls)', async () => {
        const spy = install(true);
        const data = await load(`full=1&tail=${1024 * 1024}&lines=10000`);
        expect(spy).toHaveBeenCalledTimes(1);
        expect(data.source).toBe('mux-full-history');
      });
    });

    it('lets the byte cap outrank a `lines=` cut: the oldest bytes of the window are gone for good', async () => {
      harness.ctx._session.mode = 'shell';
      const { terminalBufferMaxBytes } = await harness.ctx.getTerminalHistoryConfig();
      (harness.ctx.mux as { captureActivePaneBuffer?: unknown }).captureActivePaneBuffer = vi.fn(
        (_name: string, opts?: { capturedHistoryLines?: number }) => {
          if (opts) opts.capturedHistoryLines = 25000;
          return `${'x'.repeat(100)}\r\n`.repeat(Math.ceil(terminalBufferMaxBytes / 102) + 10);
        }
      );
      const res = await harness.app.inject({
        method: 'GET',
        url: `/api/sessions/${harness.ctx._sessionId}/terminal?full=1&lines=10000`,
      });
      const data = JSON.parse(res.body).data;
      expect(data.truncated).toBe(true);
      expect(data.truncationReason).toBe('capped');
    });

    it('a capture bounded by `lines=` is still a full capture: rows kept, cursor restore last', async () => {
      // Only how much history tmux reads changes. The row-preserving skips key
      // on isFullCapture, and the relative cursor move must still end it.
      const cursorRestore = '\x1b[3A\r\x1b[2C';
      const capture = `\r\n${['first row', 'second row', 'last row'].join('\r\n')}${cursorRestore}`;
      harness.ctx._session.mode = 'claude';
      harness.ctx._session.terminalBuffer = 'byte history that must not be prepended';
      const captureSpy = vi.fn((_name: string, opts?: { fullHistory?: boolean }) =>
        opts?.fullHistory ? capture : 'only the visible frame'
      );
      (harness.ctx.mux as { captureActivePaneBuffer?: unknown }).captureActivePaneBuffer = captureSpy;
      const res = await harness.app.inject({
        method: 'GET',
        url: `/api/sessions/${harness.ctx._sessionId}/terminal?full=1&tail=${1024 * 1024}&lines=40`,
      });
      const body = JSON.parse(res.body);
      expect(body.data.source).toBe('mux-full-history');
      expect(body.data.terminalBuffer.startsWith('\r\nfirst row')).toBe(true);
      expect(body.data.terminalBuffer.endsWith(`last row${cursorRestore}`)).toBe(true);
      expect(body.data.terminalBuffer).not.toContain('byte history');
    });

    it('full reload (?full=1) returns the tmux capture ALONE — byte history is not duplicated', async () => {
      // The full-history capture is the rendered form of everything already in
      // the byte buffer; prepending the byte history would replay the whole
      // conversation twice (\x1b[2J clears the viewport, not xterm scrollback).
      harness.ctx._session.mode = 'claude';
      harness.ctx._session.terminalBuffer = 'BYTE_BUFFER_COPY of the conversation';
      const rendered = 'BYTE_BUFFER_COPY of the conversation\r\nplus older scrollback\r\n› prompt';
      const captureSpy = vi.fn((_name: string, opts?: { fullHistory?: boolean }) =>
        opts?.fullHistory ? rendered : 'visible frame only'
      );
      (harness.ctx.mux as { captureActivePaneBuffer?: unknown }).captureActivePaneBuffer = captureSpy;

      const res = await harness.app.inject({
        method: 'GET',
        url: `/api/sessions/${harness.ctx._sessionId}/terminal?full=1`,
      });

      expect(res.statusCode).toBe(200);
      const body = JSON.parse(res.body);
      expect(body.data.source).toBe('mux-full-history');
      expect(body.data.terminalBuffer).toContain('plus older scrollback');
      // Capture alone: no history+clear-viewport concat, and the byte-buffer
      // content appears exactly once (from the capture, not a duplicate prepend).
      expect(body.data.terminalBuffer).not.toContain('\x1b[H\x1b[2J');
      expect(body.data.terminalBuffer.indexOf('BYTE_BUFFER_COPY')).toBe(
        body.data.terminalBuffer.lastIndexOf('BYTE_BUFFER_COPY')
      );
    });

    it('full reload (?full=1) keeps every leading row so the restored cursor lands on the right line', async () => {
      // The capture ends with an absolute cursor move, so its rows and the pane's
      // rows must line up one for one. Three transforms used to run over it and
      // each could delete a leading line: redraw-bloat stripping, the trim that
      // cuts everything above the Claude banner, and a leading-whitespace strip.
      // Any one of them shifted the frame up and left the caret a row off.
      harness.ctx._session.mode = 'claude';
      harness.ctx._session.terminalBuffer = '';
      // A blank first row, then the banner — the shape a real pane has.
      const rendered = ['', '\x1b[1mClaude Code v2.1.266', 'conversation', '\u276f ', '\x1b[4;3H'].join('\r\n');
      (harness.ctx.mux as { captureActivePaneBuffer?: unknown }).captureActivePaneBuffer = vi.fn(
        (_name: string, opts?: { fullHistory?: boolean }) => (opts?.fullHistory ? rendered : 'visible frame')
      );

      const res = await harness.app.inject({
        method: 'GET',
        url: `/api/sessions/${harness.ctx._sessionId}/terminal?full=1`,
      });

      expect(res.statusCode).toBe(200);
      const body = JSON.parse(res.body);
      expect(body.data.source).toBe('mux-full-history');
      // The blank first row survives, so row N of the reply is row N of the pane.
      expect(body.data.terminalBuffer.startsWith('\r\n')).toBe(true);
      expect(body.data.terminalBuffer.split('\r\n')).toHaveLength(rendered.split('\r\n').length);
    });

    it('full reload (?full=1) still strips the byte history when no capture came back', async () => {
      // The row-preserving skips exist for a rendered pane. When the capture is
      // unavailable the reply IS the byte stream — successive Ink frames, no row
      // alignment to protect — so keying the skips on the query parameter rather
      // than on the capture returned it unstripped, which is the whole reason
      // redraw collapse exists. A session with no mux takes this path on
      // every first selection, not just during an outage.
      harness.ctx._session.mode = 'claude';
      // A VPA cluster the stripper will collapse: >= 10 sequences, spanning the
      // 32KB minimum, with real content after it.
      const frame = '\x1b[12d' + 'spinner frame '.repeat(240);
      harness.ctx._session.terminalBuffer = frame.repeat(20) + 'REAL CONTENT AFTER THE BLOAT';
      (harness.ctx.mux as { captureActivePaneBuffer?: unknown }).captureActivePaneBuffer = vi.fn(() => null);

      const res = await harness.app.inject({
        method: 'GET',
        url: `/api/sessions/${harness.ctx._sessionId}/terminal?full=1`,
      });

      expect(res.statusCode).toBe(200);
      const body = JSON.parse(res.body);
      expect(body.data.source).toBe('history');
      expect(body.data.terminalBuffer).toContain('REAL CONTENT AFTER THE BLOAT');
      // Stripped, not passed through whole.
      expect(body.data.terminalBuffer.length).toBeLessThan(harness.ctx._session.terminalBuffer.length);
    });

    it('full reload (?full=1) keeps the byte history when the capture is empty', async () => {
      // Pins the contract the capture side relies on: an empty capture means
      // "nothing to replay" and the byte history survives. capturePaneBuffer
      // returns '' for an all-blank pane precisely to reach this branch, since
      // retaining trailing blank rows and appending a cursor move would
      // otherwise make a blank screen non-empty and replace the history with it.
      // The Rust replay tests cover blank and styled blank captures.
      harness.ctx._session.mode = 'claude';
      harness.ctx._session.terminalBuffer = 'a real conversation worth keeping';
      (harness.ctx.mux as { captureActivePaneBuffer?: unknown }).captureActivePaneBuffer = vi.fn(
        (_name: string, opts?: { fullHistory?: boolean }) => (opts?.fullHistory ? '' : 'visible frame')
      );

      const res = await harness.app.inject({
        method: 'GET',
        url: `/api/sessions/${harness.ctx._sessionId}/terminal?full=1`,
      });

      expect(res.statusCode).toBe(200);
      const body = JSON.parse(res.body);
      expect(body.data.source).toBe('history');
      expect(body.data.terminalBuffer).toContain('a real conversation worth keeping');
    });

    it('full reload (?full=1) falls back to the byte history when the capture is unavailable', async () => {
      harness.ctx._session.mode = 'claude';
      harness.ctx._session.terminalBuffer = 'byte history survives';
      (harness.ctx.mux as { captureActivePaneBuffer?: unknown }).captureActivePaneBuffer = vi.fn(() => null);

      const res = await harness.app.inject({
        method: 'GET',
        url: `/api/sessions/${harness.ctx._sessionId}/terminal?full=1`,
      });

      expect(res.statusCode).toBe(200);
      const body = JSON.parse(res.body);
      expect(body.data.source).toBe('history');
      expect(body.data.terminalBuffer).toContain('byte history survives');
    });

    it('full reload forwards the configured history-line limit and byte cap to the capture', async () => {
      harness.ctx.getTerminalHistoryConfig = vi.fn(async () => ({
        terminalScrollbackLines: 60_000,
        tmuxHistoryLimit: 123_456,
        terminalBufferMaxBytes: 5 * 1024 * 1024,
        terminalBufferTrimBytes: 4 * 1024 * 1024,
      }));
      const captureSpy = vi.fn(() => 'full scrollback');
      (harness.ctx.mux as { captureActivePaneBuffer?: unknown }).captureActivePaneBuffer = captureSpy;

      const res = await harness.app.inject({
        method: 'GET',
        url: `/api/sessions/${harness.ctx._sessionId}/terminal?full=1`,
      });

      expect(res.statusCode).toBe(200);
      expect(captureSpy).toHaveBeenCalledWith(harness.ctx._session.muxName, {
        fullHistory: true,
        historyLimitLines: 123_456,
        maxCaptureBytes: 5 * 1024 * 1024,
      }, undefined);
    });

    it('tab switch (with tail) uses the visible frame, not full history', async () => {
      harness.ctx._session.mode = 'codex';
      harness.ctx._session.terminalBuffer = 'accumulated history';
      const captureSpy = vi.fn((_name: string, opts?: { fullHistory?: boolean }) =>
        opts?.fullHistory ? 'FULL_HISTORY_SHOULD_NOT_APPEAR' : 'visible frame only\n› prompt'
      );
      (harness.ctx.mux as { captureActivePaneBuffer?: unknown }).captureActivePaneBuffer = captureSpy;

      const res = await harness.app.inject({
        method: 'GET',
        url: `/api/sessions/${harness.ctx._sessionId}/terminal?tail=65536`,
      });

      expect(res.statusCode).toBe(200);
      const body = JSON.parse(res.body);
      // Tail/tab-switch must NOT request fullHistory (undefined opts).
      expect(captureSpy).toHaveBeenCalledWith(
        harness.ctx._session.muxName,
        expect.not.objectContaining({ fullHistory: true }),
        undefined,
      );
      expect(body.data.terminalBuffer).toContain('visible frame only');
      expect(body.data.terminalBuffer).not.toContain('FULL_HISTORY_SHOULD_NOT_APPEAR');
      expect(body.data.source).toBe('mux-visible');
    });

    it('caps huge full-history at the configured terminal buffer limit and marks truncated', async () => {
      // Shrink the cap so the test can exceed it without allocating 32MB.
      harness.ctx.getTerminalHistoryConfig = vi.fn(async () => ({
        terminalScrollbackLines: 100_000,
        tmuxHistoryLimit: 100_000,
        terminalBufferMaxBytes: 4096,
        terminalBufferTrimBytes: 4096,
      }));
      harness.ctx._session.mode = 'shell';
      harness.ctx._session.terminalBuffer = '';
      const oldestMarker = 'OLDEST_EVICTED_MARKER';
      const newestMarker = 'NEWEST_KEPT_MARKER';
      const filler = Array.from({ length: 400 }, (_, i) => `line ${i} ${'x'.repeat(30)}`).join('\n');
      const huge = `${oldestMarker}\n${filler}\n${newestMarker}`;
      (harness.ctx.mux as { captureActivePaneBuffer?: unknown }).captureActivePaneBuffer = vi.fn(
        (_name: string, opts?: { fullHistory?: boolean }) => (opts?.fullHistory ? huge : 'visible')
      );

      const res = await harness.app.inject({
        method: 'GET',
        url: `/api/sessions/${harness.ctx._sessionId}/terminal?full=1`,
      });

      expect(res.statusCode).toBe(200);
      const body = JSON.parse(res.body);
      expect(body.data.truncated).toBe(true);
      expect(body.data.fullSize).toBeGreaterThan(4096);
      expect(body.data.terminalBuffer.length).toBeLessThanOrEqual(4096);
      // Cap keeps the most RECENT bytes: newest marker survives, oldest is dropped.
      expect(body.data.terminalBuffer).toContain(newestMarker);
      expect(body.data.terminalBuffer).not.toContain(oldestMarker);
    });

    it('separates settings, capture and snapshot time on paired terminal reads', async () => {
      let now = 0;
      const clock = vi.spyOn(performance, 'now').mockImplementation(() => now);
      try {
        harness.ctx._session.mode = 'shell';
        harness.ctx.getTerminalHistoryConfig = vi.fn(async () => {
          now += 17;
          return resolveTerminalHistoryConfig({});
        });
        (harness.ctx.mux as { captureActivePaneBuffer?: unknown }).captureActivePaneBuffer = vi.fn(() => {
          now += 5;
          return 'only the visible frame';
        });
        Object.assign(harness.ctx._session, { frontTerminalReplaySnapshot: () => {
          now += 7;
          return 'empty';
        } });
        const res = await harness.app.inject({
          method: 'GET',
          url: `/api/sessions/${harness.ctx._sessionId}/terminal?tail=4096`,
          headers: { 'x-reverie-terminal-replay': '1' },
        });
        expect(res.statusCode).toBe(200);
        expect(res.headers['x-reverie-recorded-replay']).toBe('empty');
        expect(res.headers['server-timing']).toBe('capture;dur=5.0, settings;dur=17.0, snapshot;dur=7.0, handler;dur=29.0');
      } finally {
        clock.mockRestore();
      }
    });

    it('keeps oversized captures on the local replay path even when paired', async () => {
      harness.ctx._session.mode = 'shell';
      const snapshot = vi.fn(() => 'empty');
      Object.assign(harness.ctx._session, { frontTerminalReplaySnapshot: snapshot });
      const row = 'a terminal history row\n';
      const full = row.repeat(Math.ceil(21 * 1024 * 1024 / row.length)) + 'FINAL_REPLAY_ROW';
      (harness.ctx.mux as { captureActivePaneBuffer?: unknown }).captureActivePaneBuffer = vi.fn(() => full);

      const res = await harness.app.inject({
        method: 'GET',
        url: `/api/sessions/${harness.ctx._sessionId}/terminal?full=1&tail=1024`,
        headers: { 'x-reverie-terminal-replay': '1' },
      });

      expect(res.statusCode).toBe(200);
      expect(res.headers['x-reverie-recorded-replay']).toBeUndefined();
      expect(snapshot).not.toHaveBeenCalled();
      expect(JSON.parse(res.body).data).toMatchObject({
        terminalBuffer: expect.stringContaining('FINAL_REPLAY_ROW'),
        source: 'mux-full-history',
        truncationReason: 'tail',
      });
    });

    it('treats stale Codex scrollback config as TUI replay', async () => {
      harness.ctx._session.terminalBuffer = 'hello world\nlater accumulated history';
      harness.ctx._session.mode = 'codex';
      Object.assign(harness.ctx._session, { codexConfig: { renderMode: 'scrollback' } });
      (harness.ctx.mux as { captureActivePaneBuffer?: unknown }).captureActivePaneBuffer = vi.fn(
        () => 'visible tmux pane only\n› current prompt'
      );

      const res = await harness.app.inject({
        method: 'GET',
        url: `/api/sessions/${harness.ctx._sessionId}/terminal`,
      });

      expect(res.statusCode).toBe(200);
      const body = JSON.parse(res.body);
      expect(body.data.terminalBuffer).toContain('hello world');
      expect(body.data.terminalBuffer).toContain('later accumulated history');
      expect(body.data.terminalBuffer).toContain('\x1b[H\x1b[2Jvisible tmux pane only');
      expect(body.data.terminalBuffer.indexOf('hello world')).toBeLessThan(
        body.data.terminalBuffer.indexOf('visible tmux pane only')
      );
      expect(harness.ctx.mux.captureActivePaneBuffer).toHaveBeenCalledWith(
        harness.ctx._session.muxName,
        expect.not.objectContaining({ fullHistory: true }),
        undefined,
      );
    });

    it('preserves one-time OAuth authorization URLs in Codex TUI replay history', async () => {
      const authUrl =
        'https://auth.atlassian.com/authorize?response_type=code&client_id=abc&redirect_uri=http%3A%2F%2F127.0.0.1%3A35547%2Fcallback%2Fxyz';
      harness.ctx._session.terminalBuffer =
        'Authorize `atlassian` by opening this URL in your browser:\n' +
        authUrl +
        '\n(Browser launch failed; please copy the URL above manually.)\n';
      harness.ctx._session.mode = 'codex';
      (harness.ctx.mux as { captureActivePaneBuffer?: unknown }).captureActivePaneBuffer = vi.fn(
        () => 'visible tmux pane only\n› current prompt'
      );

      const res = await harness.app.inject({
        method: 'GET',
        url: `/api/sessions/${harness.ctx._sessionId}/terminal`,
      });

      expect(res.statusCode).toBe(200);
      const body = JSON.parse(res.body);
      expect(body.data.terminalBuffer).toContain(authUrl);
      expect(body.data.terminalBuffer).toContain('visible tmux pane only');
      expect(body.data.terminalBuffer.indexOf(authUrl)).toBeLessThan(
        body.data.terminalBuffer.indexOf('visible tmux pane only')
      );
    });

    it('preserves incidental OAuth URL mentions as ordinary Codex TUI history', async () => {
      const authUrl =
        'https://auth.atlassian.com/authorize?response_type=code&client_id=abc&redirect_uri=http%3A%2F%2F127.0.0.1%3A35547%2Fcallback%2Fxyz';
      harness.ctx._session.terminalBuffer =
        'Root cause: URLs like ' +
        authUrl +
        ' could be present in history but missing from browser-rendered terminal replay.\n' +
        "+        'Authorize `atlassian` by opening this URL in your browser:\\n' +\n";
      harness.ctx._session.mode = 'codex';
      (harness.ctx.mux as { captureActivePaneBuffer?: unknown }).captureActivePaneBuffer = vi.fn(
        () => 'visible tmux pane only\n› current prompt'
      );

      const res = await harness.app.inject({
        method: 'GET',
        url: `/api/sessions/${harness.ctx._sessionId}/terminal`,
      });

      expect(res.statusCode).toBe(200);
      const body = JSON.parse(res.body);
      expect(body.data.terminalBuffer).toContain(authUrl);
      expect(body.data.terminalBuffer).toContain('visible tmux pane only');
    });

    it('preserves accumulated history before a live mux pane snapshot for non-Codex sessions', async () => {
      harness.ctx._session.terminalBuffer = 'hello world\nlater accumulated history';
      harness.ctx._session.mode = 'claude';
      (harness.ctx.mux as { captureActivePaneBuffer?: unknown }).captureActivePaneBuffer = vi.fn(
        () => 'visible tmux pane only\n› current prompt'
      );

      const res = await harness.app.inject({
        method: 'GET',
        url: `/api/sessions/${harness.ctx._sessionId}/terminal`,
      });

      expect(res.statusCode).toBe(200);
      const body = JSON.parse(res.body);
      expect(body.data.terminalBuffer).toContain('hello world');
      expect(body.data.terminalBuffer).toContain('later accumulated history');
      expect(body.data.terminalBuffer).toContain('visible tmux pane only');
      expect(body.data.terminalBuffer).toContain('\x1b[H\x1b[2Jvisible tmux pane only');
      expect(body.data.terminalBuffer.indexOf('hello world')).toBeLessThan(
        body.data.terminalBuffer.indexOf('visible tmux pane only')
      );
      expect(harness.ctx.mux.captureActivePaneBuffer).toHaveBeenCalledWith(
        harness.ctx._session.muxName,
        expect.not.objectContaining({ fullHistory: true }),
        undefined,
      );
    });

    it('uses live mux pane capture only when the accumulated buffer is empty', async () => {
      harness.ctx._session.terminalBuffer = '';
      harness.ctx._session.mode = 'codex';
      (harness.ctx.mux as { captureActivePaneBuffer?: unknown }).captureActivePaneBuffer = vi.fn(
        () => 'visible restored tmux pane\n› current prompt'
      );

      const res = await harness.app.inject({
        method: 'GET',
        url: `/api/sessions/${harness.ctx._sessionId}/terminal`,
      });

      expect(res.statusCode).toBe(200);
      const body = JSON.parse(res.body);
      expect(body.data.terminalBuffer).toContain('visible restored tmux pane');
      expect(body.data.terminalBuffer).toContain('› current prompt');
      expect(harness.ctx.mux.captureActivePaneBuffer).toHaveBeenCalledWith(
        harness.ctx._session.muxName,
        expect.not.objectContaining({ fullHistory: true }),
        undefined,
      );
    });

    it('returns error for unknown session', async () => {
      const res = await harness.app.inject({
        method: 'GET',
        url: '/api/sessions/nonexistent/terminal',
      });
      expect(res.statusCode).toBe(404);
      const body = JSON.parse(res.body);
      expect(body.success).toBe(false);
    });

    it('prepends the live tmux pane buffer (cleared) before the byte history', async () => {
      harness.ctx._session.terminalBuffer = 'history-bytes';
      harness.ctx.mux.captureActivePaneBuffer = vi.fn(() => 'LIVE-PANE-FRAME');

      const res = await harness.app.inject({
        method: 'GET',
        url: `/api/sessions/${harness.ctx._sessionId}/terminal`,
      });
      expect(res.statusCode).toBe(200);
      const buf = JSON.parse(res.body).data.terminalBuffer as string;
      // history, then a viewport clear, then the live pane frame
      expect(buf).toContain('history-bytes');
      expect(buf).toContain('\x1b[H\x1b[2J');
      expect(buf).toContain('LIVE-PANE-FRAME');
      expect(buf.indexOf('history-bytes')).toBeLessThan(buf.indexOf('LIVE-PANE-FRAME'));
      expect(harness.ctx.mux.captureActivePaneBuffer).toHaveBeenCalledWith(
        harness.ctx._session.muxName,
        expect.not.objectContaining({ fullHistory: true }),
        undefined,
      );
    });

    it('falls back to the byte history when no live pane buffer is available', async () => {
      harness.ctx._session.terminalBuffer = 'history-only';
      // Empty string (the test-mode return) and null both mean "no live frame".
      harness.ctx.mux.captureActivePaneBuffer = vi.fn(() => '');

      const res = await harness.app.inject({
        method: 'GET',
        url: `/api/sessions/${harness.ctx._sessionId}/terminal`,
      });
      expect(res.statusCode).toBe(200);
      const buf = JSON.parse(res.body).data.terminalBuffer as string;
      expect(buf).toContain('history-only');
      expect(buf).not.toContain('\x1b[H\x1b[2J');
    });
  });

  // ========== POST /api/sessions/:id/run ==========

  describe('POST /api/sessions/:id/run', () => {
    it('runs prompt on session', async () => {
      const res = await harness.app.inject({
        method: 'POST',
        url: `/api/sessions/${harness.ctx._sessionId}/run`,
        payload: { prompt: 'do something' },
      });
      expect(res.statusCode).toBe(200);
      const body = JSON.parse(res.body);
      expect(body.success).toBe(true);
      expect(harness.ctx._session.runPrompt).toHaveBeenCalledWith('do something', { admitted: expect.any(Function) });
    });

    it('rejects empty prompt', async () => {
      const res = await harness.app.inject({
        method: 'POST',
        url: `/api/sessions/${harness.ctx._sessionId}/run`,
        payload: { prompt: '' },
      });
      expect(res.statusCode).toBe(400);
      const body = JSON.parse(res.body);
      expect(body.success).toBe(false);
    });

    it('returns error for unknown session', async () => {
      const res = await harness.app.inject({
        method: 'POST',
        url: '/api/sessions/nonexistent/run',
        payload: { prompt: 'test' },
      });
      expect(res.statusCode).toBe(404);
      const body = JSON.parse(res.body);
      expect(body.success).toBe(false);
    });

    it('returns error if session is busy', async () => {
      harness.ctx._session.isBusy.mockReturnValue(true);
      const res = await harness.app.inject({
        method: 'POST',
        url: `/api/sessions/${harness.ctx._sessionId}/run`,
        payload: { prompt: 'test' },
      });
      expect(res.statusCode).toBe(409);
      const body = JSON.parse(res.body);
      expect(body.success).toBe(false);
    });
  });

  describe('POST /api/run', () => {
    it.each([false, true])('keeps cleanup scoped to the original prompt session when replaced is %s', async (replaced) => {
      const run = vi.spyOn(Session.prototype, 'runPrompt').mockImplementationOnce(async function (this: Session, _, options) {
        expect(options?.admitted?.()).toBe(true);
        await Promise.resolve();
        if (replaced) {
          const original = harness.ctx.sessions.get(this.id)!;
          harness.ctx.sessions.set(this.id, { ...original });
          expect(options?.admitted?.()).toBe(false);
        }
        return { result: 'synthetic response', cost: 0 };
      });
      try {
        const res = await harness.app.inject({
          method: 'POST',
          url: '/api/run',
          payload: { prompt: 'synthetic prompt', workingDir: tmpdir() },
        });
        const original = harness.ctx.addSession.mock.calls[0][0];
        if (replaced) {
          expect(res.statusCode).toBe(409);
          expect(res.json()).toMatchObject({ recoveryRequired: true, sessionId: original.id });
          expect(harness.ctx.cleanupSession).not.toHaveBeenCalled();
        } else {
          expect(res.statusCode).toBe(200);
          expect(res.json().data).toEqual({ sessionId: original.id, result: 'synthetic response', cost: 0 });
          expect(harness.ctx.cleanupSession).toHaveBeenCalledExactlyOnceWith(
            original.id, true, 'run_prompt_complete', { session: original, owner: original.owner }
          );
        }
      } finally {
        run.mockRestore();
      }
    });
  });

  // ========== POST /api/sessions/:id/interactive ==========

  describe('POST /api/sessions/:id/interactive', () => {
    it('starts interactive mode', async () => {
      const res = await harness.app.inject({
        method: 'POST',
        url: `/api/sessions/${harness.ctx._sessionId}/interactive`,
      });
      expect(res.statusCode).toBe(200);
      const body = JSON.parse(res.body);
      expect(body.success).toBe(true);
      expect(harness.ctx._session.startInteractive).toHaveBeenCalled();
    });

    it('returns error for unknown session', async () => {
      const res = await harness.app.inject({
        method: 'POST',
        url: '/api/sessions/nonexistent/interactive',
      });
      expect(res.statusCode).toBe(404);
      const body = JSON.parse(res.body);
      expect(body.success).toBe(false);
    });

    // Ark0N/Codeman#446: starting a command in the pane retracts `paneExit`, and
    // the pane-exit watcher cannot write that retraction for us — its next tick
    // finds the field already cleared, reports no change and persists nothing.
    // Broadcasting without persisting leaves state.json saying the agent exited.
    it('persists the session, not just broadcasts it', async () => {
      const res = await harness.app.inject({
        method: 'POST',
        url: `/api/sessions/${harness.ctx._sessionId}/interactive`,
      });
      expect(res.statusCode).toBe(200);
      expect(harness.ctx.persistSessionState).toHaveBeenCalledWith(harness.ctx._session);
    });

    it('returns error if session is busy', async () => {
      harness.ctx._session.isBusy.mockReturnValue(true);
      const res = await harness.app.inject({
        method: 'POST',
        url: `/api/sessions/${harness.ctx._sessionId}/interactive`,
      });
      expect(res.statusCode).toBe(409);
      const body = JSON.parse(res.body);
      expect(body.success).toBe(false);
    });

    // COD-118: this endpoint is ALSO the frontend's automatic re-attach path, so it
    // must never clear a tripped PTY-exit breaker unless the request explicitly asks.
    it('does NOT clear the PTY-exit breaker on an automatic re-attach (no body)', async () => {
      const res = await harness.app.inject({
        method: 'POST',
        url: `/api/sessions/${harness.ctx._sessionId}/interactive`,
      });
      expect(res.statusCode).toBe(200);
      expect(harness.ctx._session.resetRespawnBreaker).not.toHaveBeenCalled();
      expect(harness.ctx._session.startInteractive).toHaveBeenCalled();
    });

    it('clears the PTY-exit breaker when the explicit restart flag is sent (COD-118)', async () => {
      const res = await harness.app.inject({
        method: 'POST',
        url: `/api/sessions/${harness.ctx._sessionId}/interactive`,
        payload: { clearBreaker: true },
      });
      expect(res.statusCode).toBe(200);
      expect(harness.ctx._session.resetRespawnBreaker).toHaveBeenCalledTimes(1);
      expect(harness.ctx._session.startInteractive).toHaveBeenCalled();
    });

    it('rejects a non-boolean clearBreaker flag', async () => {
      const res = await harness.app.inject({
        method: 'POST',
        url: `/api/sessions/${harness.ctx._sessionId}/interactive`,
        payload: { clearBreaker: 'yes' },
      });
      expect(res.statusCode).toBe(400);
      const body = JSON.parse(res.body);
      expect(body.success).toBe(false);
      expect(body.errorCode).toBe(ApiErrorCode.INVALID_INPUT);
      expect(harness.ctx._session.resetRespawnBreaker).not.toHaveBeenCalled();
      expect(harness.ctx._session.startInteractive).not.toHaveBeenCalled();
    });

    // COD-118: the wiring exit handler detaches ALL session listeners on PTY exit;
    // re-attach must restore them or later trips/output go unobserved.
    it('re-runs session listener wiring before starting', async () => {
      const res = await harness.app.inject({
        method: 'POST',
        url: `/api/sessions/${harness.ctx._sessionId}/interactive`,
      });
      expect(res.statusCode).toBe(200);
      expect(harness.ctx.setupSessionListeners).toHaveBeenCalledWith(harness.ctx._session);
    });
  });

  // ========== POST /api/sessions/:id/shell ==========

  describe('POST /api/sessions/:id/shell', () => {
    it('starts shell mode', async () => {
      const res = await harness.app.inject({
        method: 'POST',
        url: `/api/sessions/${harness.ctx._sessionId}/shell`,
      });
      expect(res.statusCode).toBe(200);
      const body = JSON.parse(res.body);
      expect(body.success).toBe(true);
      expect(harness.ctx._session.startShell).toHaveBeenCalled();
      // COD-118: re-attach restores listener wiring detached by a prior PTY exit.
      expect(harness.ctx.setupSessionListeners).toHaveBeenCalledWith(harness.ctx._session);
    });

    // Same reason as /interactive above (Ark0N/Codeman#446).
    it('persists the session, not just broadcasts it', async () => {
      const res = await harness.app.inject({
        method: 'POST',
        url: `/api/sessions/${harness.ctx._sessionId}/shell`,
      });
      expect(res.statusCode).toBe(200);
      expect(harness.ctx.persistSessionState).toHaveBeenCalledWith(harness.ctx._session);
    });

    it('returns error if session is busy', async () => {
      harness.ctx._session.isBusy.mockReturnValue(true);
      const res = await harness.app.inject({
        method: 'POST',
        url: `/api/sessions/${harness.ctx._sessionId}/shell`,
      });
      expect(res.statusCode).toBe(409);
      const body = JSON.parse(res.body);
      expect(body.success).toBe(false);
    });
  });

  it.each(['interactive', 'shell'] as const)('refuses %s after listener setup loses the original session', async (mode) => {
    harness.ctx.setupSessionListeners.mockImplementationOnce(async () => {
      harness.ctx.sessions.delete(harness.ctx._sessionId);
    });
    const response = await harness.app.inject({ method: 'POST', url: `/api/sessions/${harness.ctx._sessionId}/${mode}` });
    expect(response.statusCode).toBe(409);
    expect(harness.ctx._session.startInteractive).not.toHaveBeenCalled();
    expect(harness.ctx._session.startShell).not.toHaveBeenCalled();
    expect(harness.ctx.persistSessionState).not.toHaveBeenCalled();
  });

  it('prevents a competing shell start while an interactive start is preparing', async () => {
    let listenerReady!: () => void;
    let releaseListener!: () => void;
    const entered = new Promise<void>((resolve) => { listenerReady = resolve; });
    const held = new Promise<void>((resolve) => { releaseListener = resolve; });
    harness.ctx.setupSessionListeners.mockImplementationOnce(async () => {
      listenerReady();
      await held;
    });
    const base = `/api/sessions/${harness.ctx._sessionId}`;
    const interactive = harness.app.inject({ method: 'POST', url: `${base}/interactive` }).then((response) => response);
    try {
      await entered;
      const competing = await harness.app.inject({ method: 'POST', url: `${base}/shell` });
      expect(competing.statusCode).toBe(409);
      expect(harness.ctx._session.startShell).not.toHaveBeenCalled();
    } finally {
      releaseListener();
      await interactive;
    }
    expect((await interactive).statusCode).toBe(200);
    expect((await harness.app.inject({ method: 'POST', url: `${base}/shell` })).statusCode).toBe(200);
  });

  it('refuses a newly busy session without resetting its breaker after listener setup', async () => {
    harness.ctx.setupSessionListeners.mockImplementationOnce(async () => {
      harness.ctx._session.isBusy.mockReturnValue(true);
    });
    const response = await harness.app.inject({
      method: 'POST',
      url: `/api/sessions/${harness.ctx._sessionId}/interactive`,
      payload: { clearBreaker: true },
    });
    expect(response.statusCode).toBe(409);
    expect(response.json().errorCode).toBe(ApiErrorCode.SESSION_BUSY);
    expect(harness.ctx._session.resetRespawnBreaker).not.toHaveBeenCalled();
    expect(harness.ctx._session.startInteractive).not.toHaveBeenCalled();
  });

  // ========== GET /api/sessions/:id/output ==========

  describe('GET /api/sessions/:id/output', () => {
    it('returns session output data', async () => {
      const res = await harness.app.inject({
        method: 'GET',
        url: `/api/sessions/${harness.ctx._sessionId}/output`,
      });
      expect(res.statusCode).toBe(200);
      const body = JSON.parse(res.body);
      expect(body.success).toBe(true);
      expect(body.data).toHaveProperty('textOutput');
      expect(body.data).toHaveProperty('messages');
      expect(body.data).toHaveProperty('errorBuffer');
    });

    it('returns error for unknown session', async () => {
      const res = await harness.app.inject({
        method: 'GET',
        url: '/api/sessions/nonexistent/output',
      });
      expect(res.statusCode).toBe(404);
      const body = JSON.parse(res.body);
      expect(body.success).toBe(false);
    });
  });

  // ========== GET /api/sessions/:id/active-tools ==========

  describe('GET /api/sessions/:id/active-tools', () => {
    it('returns active tools', async () => {
      const res = await harness.app.inject({
        method: 'GET',
        url: `/api/sessions/${harness.ctx._sessionId}/active-tools`,
      });
      expect(res.statusCode).toBe(200);
      const body = JSON.parse(res.body);
      expect(body.success).toBe(true);
      expect(body.data).toHaveProperty('tools');
    });
  });

  // ========== POST /api/logout ==========

  describe('POST /api/logout', () => {
    it('returns success', async () => {
      const res = await harness.app.inject({
        method: 'POST',
        url: '/api/logout',
      });
      expect(res.statusCode).toBe(200);
      const body = JSON.parse(res.body);
      expect(body.success).toBe(true);
    });
  });

  // ========== GET /api/history/sessions ==========

  describe('GET /api/history/sessions', () => {
    async function historyFixture(workingDir: string, sessionId: string, cwd?: string): Promise<string> {
      const projectKey = workingDir.replace(/[^A-Za-z0-9]/g, '-');
      const projDir = join(process.env.HOME!, '.claude', 'projects', projectKey);
      await mkdir(projDir, { recursive: true });
      const line = JSON.stringify({ type: 'user', cwd, message: { role: 'user', content: 'synthetic history' } }) + '\n';
      await writeFile(join(projDir, `${sessionId}.jsonl`), line + '#'.repeat(4200 - line.length));
      return projectKey;
    }

    it('shows the archived worktree and last visible prompt with private labels filtered', async () => {
      const sessionId = '0000000a-000c-4000-8000-000000000028';
      const projectKey = 'proj-native-worktree-preview';
      const project = join(process.env.HOME!, '.claude', 'projects', projectKey);
      const repository = join(process.env.HOME!, 'already-removed');
      const workingDir = join(repository, '.claude', 'worktrees', 'review');
      const prompt = (content: string) => ({ type: 'user', message: { content } });
      const records = [
        { type: 'worktree-state', worktreeSession: { worktreePath: workingDir, worktreeName: 'review', originalCwd: repository } },
        prompt('/resume'),
        prompt('<injected>Opening \ud800 question'),
        { type: 'assistant', gitBranch: 'review-branch', message: { content: 'x'.repeat(4500) } },
        prompt('Last visible follow-up'),
        prompt('SECRET synthetic label'),
      ].map(record => JSON.stringify(record)).join('\n');
      await mkdir(project, { recursive: true });
      await writeFile(join(project, `${sessionId}.jsonl`), records);
      try {
        const res = await harness.app.inject({ method: 'GET', url: `/api/history/sessions?projectKey=${projectKey}` });
        expect(res.json().data.sessions).toEqual([expect.objectContaining({
          sessionId, workingDir, workingDirExact: true, worktreeName: 'review', worktreeRepo: repository,
          gitBranch: 'review-branch', firstPrompt: 'Opening \ud800 question', lastPrompt: 'Last visible follow-up',
        })]);
      } finally {
        await rm(project, { recursive: true, force: true });
      }
    });

    it.each(['nix-shell.fixture', 'cache.v1_build-2', 'many-dashes-in-this-project-name', 'cache.v1_build-2.with.dots'].flatMap(ancestor =>
      ['.dotcase', 'cache.repo'].map(leaf => ({ ancestor, leaf }))
    ))('decodes mixed internal periods and a $leaf directory beneath $ancestor', async ({ ancestor, leaf }) => {
      const root = await mkdtemp(join(process.env.HOME!, 'history-dots-'));
      const realDir = join(root, ancestor, leaf);
      await mkdir(realDir, { recursive: true });
      await mkdir(join(root, ancestor, leaf.replace(/\./g, '')), { recursive: true });
      const sessionId = '0000000a-000c-4000-8000-000000000019';
      const projectKey = await historyFixture(realDir, sessionId);
      try {
        const res = await harness.app.inject({ method: 'GET', url: `/api/history/sessions?projectKey=${projectKey}` });
        expect(res.statusCode).toBe(200);
        const row = res.json().data.sessions.find((s: { sessionId: string }) => s.sessionId === sessionId);
        expect(row).toMatchObject({ workingDir: realDir, workingDirExact: false });
        expect(row.workingDir).not.toContain('//');
      } finally {
        await rm(root, { recursive: true, force: true });
        await rm(join(process.env.HOME!, '.claude', 'projects', projectKey), { recursive: true, force: true });
      }
    });

    it('keeps the transcript cwd authoritative when an encoded period path exists and the original cwd is gone', async () => {
      const root = await mkdtemp(join(process.env.HOME!, 'history-cwd-'));
      const encodedDir = join(root, 'nix-shell.fixture', '.dotcase');
      const originalCwd = join(root, 'removed.worktree', '.original');
      await mkdir(encodedDir, { recursive: true });
      const projectKey = await historyFixture(encodedDir, '0000000a-000c-4000-8000-000000000020', originalCwd);
      try {
        const res = await harness.app.inject({ method: 'GET', url: `/api/history/sessions?projectKey=${projectKey}` });
        expect(res.json().data.sessions).toEqual([expect.objectContaining({ workingDir: originalCwd, workingDirExact: true })]);
        expect(existsSync(originalCwd)).toBe(false);
      } finally {
        await rm(root, { recursive: true, force: true });
        await rm(join(process.env.HOME!, '.claude', 'projects', projectKey), { recursive: true, force: true });
      }
    });

    it('does not expose a foreign owner through a decoded internal-period directory', async () => {
      const root = await mkdtemp(join(process.env.HOME!, 'history-scope-'));
      vi.stubEnv('REVERIE_MULTIUSER', '1');
      vi.stubEnv('REVERIE_USER_SPACES_DIR', join(root, 'users.fixture'));
      const foreignDir = join(root, 'users.fixture', 'bob', 'cases', '.foreign');
      const ownDir = join(root, 'users.fixture', 'alice', 'cases', '.own');
      await mkdir(foreignDir, { recursive: true });
      await mkdir(ownDir, { recursive: true });
      const projectKey = await historyFixture(foreignDir, '0000000a-000c-4000-8000-000000000021');
      const ownId = '0000000a-000c-4000-8000-000000000022';
      const ownKey = await historyFixture(ownDir, ownId);
      const escapedDir = join(dirname(ownDir), '.linked.part');
      await symlink(foreignDir, escapedDir);
      const escapedKey = await historyFixture(escapedDir, '0000000a-000c-4000-8000-000000000023');
      const scoped = await createEnvelopeHarness((app, ctx) => {
        app.addHook('onRequest', async req => { req.authUser = { username: 'alice', role: 'user' }; });
        registerSessionRoutes(app, ctx, { verifiedOwner: trustedFixtureOwner });
      });
      try {
        const own = await scoped.app.inject({ method: 'GET', url: `/api/history/sessions?projectKey=${ownKey}` });
        expect(own.json().data.sessions).toEqual([expect.objectContaining({ sessionId: ownId, workingDir: ownDir })]);
        const res = await scoped.app.inject({ method: 'GET', url: `/api/history/sessions?projectKey=${projectKey}` });
        expect(res.json().data).toEqual({ sessions: [], total: 0 });
        const escaped = await scoped.app.inject({ method: 'GET', url: `/api/history/sessions?projectKey=${escapedKey}` });
        expect(escaped.json().data).toEqual({ sessions: [], total: 0 });
        const all = await scoped.app.inject({ method: 'GET', url: '/api/history/sessions' });
        expect(all.json().data.sessions.map((s: { sessionId: string }) => s.sessionId)).toEqual([ownId]);
        const traversal = await scoped.app.inject({ method: 'GET', url: '/api/history/sessions?projectKey=..' });
        expect(traversal.json().data).toEqual({ sessions: [], total: 0 });
      } finally {
        await scoped.app.close();
        vi.unstubAllEnvs();
        await rm(root, { recursive: true, force: true });
        for (const key of [projectKey, ownKey, escapedKey])
          await rm(join(process.env.HOME!, '.claude', 'projects', key), { recursive: true, force: true });
      }
    });

    it('returns sessions array', async () => {
      const res = await harness.app.inject({
        method: 'GET',
        url: '/api/history/sessions',
      });
      expect(res.statusCode).toBe(200);
      const body = JSON.parse(res.body);
      expect(body.data).toHaveProperty('sessions');
      expect(Array.isArray(body.data.sessions)).toBe(true);
    });

    it('sessions have required fields', async () => {
      const res = await harness.app.inject({
        method: 'GET',
        url: '/api/history/sessions',
      });
      const body = JSON.parse(res.body);
      for (const session of body.data.sessions) {
        expect(session).toHaveProperty('sessionId');
        expect(session).toHaveProperty('workingDir');
        expect(session).toHaveProperty('projectKey');
        expect(session).toHaveProperty('sizeBytes');
        expect(session).toHaveProperty('lastModified');
        // sessionId must be a valid UUID
        expect(session.sessionId).toMatch(/^[a-f0-9]{8}-[a-f0-9]{4}-[a-f0-9]{4}-[a-f0-9]{4}-[a-f0-9]{12}$/);
      }
    });

    it('sessions are sorted by lastModified descending', async () => {
      const res = await harness.app.inject({
        method: 'GET',
        url: '/api/history/sessions',
      });
      const body = JSON.parse(res.body);
      const dates = body.data.sessions.map((s: { lastModified: string }) => new Date(s.lastModified).getTime());
      for (let i = 1; i < dates.length; i++) {
        expect(dates[i - 1]).toBeGreaterThanOrEqual(dates[i]);
      }
    });

    it('returns at most 50 sessions', async () => {
      const res = await harness.app.inject({
        method: 'GET',
        url: '/api/history/sessions',
      });
      const body = JSON.parse(res.body);
      expect(body.data.sessions.length).toBeLessThanOrEqual(50);
    });

    it('decodes a dotdir working directory (e.g. ~/.reverie) instead of falling back to $HOME', async () => {
      // Claude Code's project-key encoding maps both '/' and '.' to '-', so
      // "/home/x/.dotcase" and "/home/x/dotcase" collapse to the same-looking
      // dash run except for a doubled dash. decodeProjectKey() must still
      // recover the real (dotdir) path rather than silently falling back to
      // bare $HOME (COD bug: 2026-08-01, ~/.reverie resumed sessions got
      // workingDir "/home/timkjr" instead of "/home/timkjr/.reverie").
      const home = process.env.HOME as string;
      const realDir = join(home, '.dotcase');
      await mkdir(realDir, { recursive: true });

      const projectKey = realDir.replace(/\//g, '-').replace(/\./g, '-');
      const projDir = join(home, '.claude', 'projects', projectKey);
      await mkdir(projDir, { recursive: true });

      const sessionId = '0000000a-000c-4000-8000-00000000000f';
      const transcriptLine = JSON.stringify({ type: 'user', message: { role: 'user', content: 'hello world' } }) + '\n';
      // scanProjectDir skips files under 4000 bytes.
      const padding = '#'.repeat(4200 - transcriptLine.length);
      await writeFile(join(projDir, `${sessionId}.jsonl`), transcriptLine + padding);

      const res = await harness.app.inject({
        method: 'GET',
        url: `/api/history/sessions?projectKey=${projectKey}`,
      });
      expect(res.statusCode).toBe(200);
      const body = JSON.parse(res.body);
      const row = body.data.sessions.find((s: { sessionId: string }) => s.sessionId === sessionId);
      expect(row).toBeDefined();
      expect(row.workingDir).toBe(realDir);
      expect(row.workingDir).not.toBe(home);
    });

    it('prefers the dotdir over a same-named non-dot sibling, and never emits a "//" path', async () => {
      // A doubled dash also lets the decoder read the empty split segment as a
      // directory NAME. `isDir(current + '/' + '')` stats `current + '/'`, which
      // always succeeds, so `~/.sib` + `~/sib` both existing used to resolve to
      // "/home/x//sib": the wrong directory, spelled with a double slash that
      // then fails every string comparison against session.workingDir. The empty
      // candidate is never a real path component, so it is skipped outright,
      // which is also what lets the dotdir branch below it run at all.
      const home = process.env.HOME as string;
      const dotDir = join(home, '.sib');
      await mkdir(dotDir, { recursive: true });
      await mkdir(join(home, 'sib'), { recursive: true });

      const projectKey = dotDir.replace(/\//g, '-').replace(/\./g, '-');
      const projDir = join(home, '.claude', 'projects', projectKey);
      await mkdir(projDir, { recursive: true });

      const sessionId = '0000000c-0010-4000-8000-000000000014';
      const line = JSON.stringify({ type: 'user', message: { role: 'user', content: 'hello world' } }) + '\n';
      await writeFile(join(projDir, `${sessionId}.jsonl`), line + '#'.repeat(4200 - line.length));

      const res = await harness.app.inject({ method: 'GET', url: `/api/history/sessions?projectKey=${projectKey}` });
      expect(res.statusCode).toBe(200);
      const row = JSON.parse(res.body).data.sessions.find((s: { sessionId: string }) => s.sessionId === sessionId);
      expect(row).toBeDefined();
      expect(row.workingDir).toBe(dotDir);
      expect(row.workingDir).not.toContain('//');
    });

    it('excludes non-interactive (SDK-driven) transcripts from the history list', async () => {
      // CI review bots and other automated tools write transcripts into the same
      // ~/.claude/projects tree as interactive sessions (entrypoint "sdk-py" etc.)
      // but were never something a user can resume into — no PTY, no running
      // process. They cluttered Past Sessions as blank rows or identical
      // boilerplate ("Review this change for security vulnerabilities...").
      const home = process.env.HOME as string;
      const projPath = join(home, '.claude', 'projects', 'proj-entrypoint-test');
      await mkdir(projPath, { recursive: true });

      const cliId = '0000000f-0014-4000-8000-00000000001b';
      const sdkId = '00000013-0019-4000-8000-000000000022';
      const noEntrypointId = '00000018-001e-4000-8000-000000000028';

      const cliLine =
        JSON.stringify({ type: 'user', entrypoint: 'cli', message: { role: 'user', content: 'a real question' } }) +
        '\n';
      const sdkLine =
        JSON.stringify({
          type: 'user',
          entrypoint: 'sdk-py',
          message: { role: 'user', content: 'Review this change for security vulnerabilities.' },
        }) + '\n';
      // Older transcripts predate the entrypoint field entirely — must still show.
      const noEntrypointLine =
        JSON.stringify({ type: 'user', message: { role: 'user', content: 'a pre-entrypoint session' } }) + '\n';

      await writeFile(join(projPath, `${cliId}.jsonl`), cliLine + '#'.repeat(4200 - cliLine.length));
      await writeFile(join(projPath, `${sdkId}.jsonl`), sdkLine + '#'.repeat(4200 - sdkLine.length));
      await writeFile(
        join(projPath, `${noEntrypointId}.jsonl`),
        noEntrypointLine + '#'.repeat(4200 - noEntrypointLine.length)
      );

      const res = await harness.app.inject({
        method: 'GET',
        url: '/api/history/sessions?projectKey=proj-entrypoint-test',
      });
      expect(res.statusCode).toBe(200);
      const ids = JSON.parse(res.body).data.sessions.map((s: { sessionId: string }) => s.sessionId);
      expect(ids).toContain(cliId);
      expect(ids).toContain(noEntrypointId);
      expect(ids).not.toContain(sdkId);
    });

    it('ignores a bookkeeping line that happens to mention "entrypoint" outside a real message record', async () => {
      // Scanning must anchor on "type":"user"/"assistant" lines specifically,
      // not any line that happens to contain the substring "entrypoint".
      const home = process.env.HOME as string;
      const projPath = join(home, '.claude', 'projects', 'proj-entrypoint-bookkeeping-test');
      await mkdir(projPath, { recursive: true });

      const sessionId = '00000021-0027-4000-8000-000000000033';
      const bookkeepingLine = JSON.stringify({ type: 'mode', mode: 'normal', entrypoint: 'sdk-py' }) + '\n';
      const realLine =
        JSON.stringify({ type: 'user', entrypoint: 'cli', message: { role: 'user', content: 'a real message' } }) +
        '\n';

      // scanProjectDir skips files under 4000 bytes.
      const body = bookkeepingLine + realLine;
      await writeFile(join(projPath, `${sessionId}.jsonl`), body + '#'.repeat(4200 - body.length));

      const res = await harness.app.inject({
        method: 'GET',
        url: '/api/history/sessions?projectKey=proj-entrypoint-bookkeeping-test',
      });
      expect(res.statusCode).toBe(200);
      const ids = JSON.parse(res.body).data.sessions.map((s: { sessionId: string }) => s.sessionId);
      expect(ids).toContain(sessionId);
    });

    it('shows a session with ANY interactive (cli) message, even if an earlier message was automated', async () => {
      // "First field wins" would have misattributed this: an old transcript
      // whose true first message predates the entrypoint field, later resumed
      // under something automated (entrypoint: 'sdk-py' on message 2), then
      // continued interactively by a real person (entrypoint: 'cli' on message
      // 3). Stopping at the first entrypoint-bearing line found ('sdk-py')
      // would wrongly exclude a session a human genuinely used. One real
      // interactive message anywhere is enough to keep it visible.
      const home = process.env.HOME as string;
      const projPath = join(home, '.claude', 'projects', 'proj-entrypoint-any-cli-test');
      await mkdir(projPath, { recursive: true });

      const sessionId = '00000025-002c-4000-8000-00000000003b';
      const firstLine =
        JSON.stringify({ type: 'user', message: { role: 'user', content: 'pre-entrypoint-field message' } }) + '\n';
      const automatedLine =
        JSON.stringify({
          type: 'user',
          entrypoint: 'sdk-py',
          message: { role: 'user', content: 'an automated follow-up' },
        }) + '\n';
      const interactiveLine =
        JSON.stringify({
          type: 'user',
          entrypoint: 'cli',
          message: { role: 'user', content: 'a real person continued this' },
        }) + '\n';

      const body = firstLine + automatedLine + interactiveLine;
      await writeFile(join(projPath, `${sessionId}.jsonl`), body + '#'.repeat(4200 - body.length));

      const res = await harness.app.inject({
        method: 'GET',
        url: '/api/history/sessions?projectKey=proj-entrypoint-any-cli-test',
      });
      expect(res.statusCode).toBe(200);
      const ids = JSON.parse(res.body).data.sessions.map((s: { sessionId: string }) => s.sessionId);
      expect(ids).toContain(sessionId);
    });

    it('still excludes a session where every entrypoint-bearing message is automated', async () => {
      // Mirror of the previous test with no 'cli' message anywhere — proves the
      // "any cli wins" fix isn't just failing open unconditionally.
      const home = process.env.HOME as string;
      const projPath = join(home, '.claude', 'projects', 'proj-entrypoint-all-automated-test');
      await mkdir(projPath, { recursive: true });

      const sessionId = '0000002d-0037-4000-8000-000000000051';
      const firstLine =
        JSON.stringify({
          type: 'user',
          entrypoint: 'sdk-py',
          message: { role: 'user', content: 'Review this change for security vulnerabilities.' },
        }) + '\n';
      const secondLine =
        JSON.stringify({
          type: 'assistant',
          entrypoint: 'sdk-py',
          message: { role: 'assistant', content: [{ type: 'text', text: 'Looking at the diff...' }] },
        }) + '\n';

      const body = firstLine + secondLine;
      await writeFile(join(projPath, `${sessionId}.jsonl`), body + '#'.repeat(4200 - body.length));

      const res = await harness.app.inject({
        method: 'GET',
        url: '/api/history/sessions?projectKey=proj-entrypoint-all-automated-test',
      });
      expect(res.statusCode).toBe(200);
      const ids = JSON.parse(res.body).data.sessions.map((s: { sessionId: string }) => s.sessionId);
      expect(ids).not.toContain(sessionId);
    });

    it('keeps a session whose entrypoint is an unrecognized non-SDK value (fail open)', async () => {
      // The exclusion is a blocklist on the SDK shape, NOT an allowlist on 'cli'.
      // An allowlist fails CLOSED on any value Claude Code has not shipped yet:
      // the day it stamps a new interactive entrypoint, nothing matches 'cli' and
      // the entire Past Sessions list silently goes blank. Excluding only what we
      // positively recognize as automated fails open instead — a few noisy rows,
      // not a dead feature.
      const home = process.env.HOME as string;
      const projPath = join(home, '.claude', 'projects', 'proj-entrypoint-unknown-test');
      await mkdir(projPath, { recursive: true });

      const sessionId = '00000038-0046-4000-8000-000000000067';
      const line =
        JSON.stringify({
          type: 'user',
          entrypoint: 'cli-next',
          message: { role: 'user', content: 'a question from a future interactive host' },
        }) + '\n';
      await writeFile(join(projPath, `${sessionId}.jsonl`), line + '#'.repeat(4200 - line.length));

      const res = await harness.app.inject({
        method: 'GET',
        url: '/api/history/sessions?projectKey=proj-entrypoint-unknown-test',
      });
      expect(res.statusCode).toBe(200);
      const ids = JSON.parse(res.body).data.sessions.map((s: { sessionId: string }) => s.sessionId);
      expect(ids).toContain(sessionId);
    });

    it('finds the real first prompt past a large run of pre-message bookkeeping lines', async () => {
      // A session restarted many times over a long conversation accumulates a batch
      // of small bookkeeping lines (mode/permission-mode/last-prompt/queue-operation)
      // per restart, ahead of the real first message. With enough restarts these can
      // push the genuine first prompt past a 16KB head-read window even though the
      // message itself is tiny — the row showed up blank despite having real content.
      const home = process.env.HOME as string;
      const projPath = join(home, '.claude', 'projects', 'proj-bookkeeping-test');
      await mkdir(projPath, { recursive: true });

      const sessionId = '0000001c-0022-4000-8000-00000000002d';
      const bookkeepingLine = JSON.stringify({ type: 'mode', mode: 'normal', sessionId }) + '\n';
      // > 16KB (the old head-read size) but well under 128KB (the new one).
      const prefix = bookkeepingLine.repeat(Math.ceil(20000 / bookkeepingLine.length));
      const realLine =
        JSON.stringify({
          type: 'user',
          entrypoint: 'cli',
          message: { role: 'user', content: 'the real first message' },
        }) + '\n';
      expect(prefix.length).toBeGreaterThan(16384);

      await writeFile(join(projPath, `${sessionId}.jsonl`), prefix + realLine);

      const res = await harness.app.inject({
        method: 'GET',
        url: '/api/history/sessions?projectKey=proj-bookkeeping-test',
      });
      expect(res.statusCode).toBe(200);
      const row = JSON.parse(res.body).data.sessions.find((s: { sessionId: string }) => s.sessionId === sessionId);
      expect(row).toBeDefined();
      expect(row.firstPrompt).toBe('the real first message');
    });

    it('still falls back to the tail read when bookkeeping alone exceeds the new 128KB head window', async () => {
      // Raising the head buffer to 128KB helps most restart-heavy sessions, but an
      // even more extreme case (many more restarts) can still exceed it. This
      // proves the tail-read fallback itself is intact after the threshold
      // rewrite (`fileStat.size > headBuf.length` replacing the old hardcoded
      // 16384/65536) — the fallback's own logic, not the exact threshold value,
      // is what could have silently broken (e.g. a copy-paste slip that dropped
      // the `> headBuf.length` check entirely). The real message sits near the
      // end of the file, well inside the 32KB tail window, so a working fallback
      // finds it; a broken one leaves the row blank exactly like the bug this
      // whole fix addresses.
      const home = process.env.HOME as string;
      const projPath = join(home, '.claude', 'projects', 'proj-tail-fallback-test');
      await mkdir(projPath, { recursive: true });

      const sessionId = '00000023-0029-4000-8000-000000000037';
      const bookkeepingLine = JSON.stringify({ type: 'mode', mode: 'normal', sessionId }) + '\n';
      // Comfortably past the new 128KB head window (was 16KB), so the head read
      // never reaches a single "type":"user"/"assistant"/"summary" line.
      const prefix = bookkeepingLine.repeat(Math.ceil(140000 / bookkeepingLine.length));
      const realLine =
        JSON.stringify({
          type: 'user',
          entrypoint: 'cli',
          message: { role: 'user', content: 'found via tail fallback' },
        }) + '\n';
      expect(prefix.length).toBeGreaterThan(131072);

      await writeFile(join(projPath, `${sessionId}.jsonl`), prefix + realLine);

      const res = await harness.app.inject({
        method: 'GET',
        url: '/api/history/sessions?projectKey=proj-tail-fallback-test',
      });
      expect(res.statusCode).toBe(200);
      const row = JSON.parse(res.body).data.sessions.find((s: { sessionId: string }) => s.sessionId === sessionId);
      expect(row).toBeDefined();
      expect(row.firstPrompt).toBe('found via tail fallback');
    });
  });

  // ========== POST /api/sessions (with resumeSessionId) ==========

  describe('POST /api/sessions with resumeSessionId', () => {
    it('refuses archived SSH launches and attachments without waking a host', async () => {
      remoteStore.hosts = [{ id: 'old-host', label: 'Archived host', host: 'old.example.invalid', username: 'fixture' }];
      remoteStore.cases = [{ name: 'archived-work', type: 'remote', hostId: 'old-host', remotePath: '/srv/archive' }];
      const before = harness.ctx.sessions.size;
      const launch = await harness.app.inject({
        method: 'POST',
        url: '/api/quick-start',
        payload: { caseName: 'archived-work', mode: 'shell' },
      });
      const attach = await harness.app.inject({
        method: 'POST',
        url: '/api/sessions',
        payload: { mode: 'shell', attachRemoteSession: { hostId: 'old-host', remoteSessionName: 'reverie-abc12345' } },
      });
      expect([launch.statusCode, attach.statusCode]).toEqual([410, 410]);
      expect(harness.ctx.sessions.size).toBe(before);

      Object.assign(harness.ctx._session, { remote: { hostId: 'old-host' } });
      const sessionUrl = `/api/sessions/${harness.ctx._sessionId}`;
      for (const [route, payload] of [
        ['input', { input: 'archived input' }],
        ['interactive', {}],
        ['shell', {}],
        ['run', { prompt: 'archived prompt' }],
        ['send-key', { key: 'C-Enter' }],
      ] as const) {
        const response = await harness.app.inject({ method: 'POST', url: `${sessionUrl}/${route}`, payload });
        expect(response.statusCode, route).toBe(410);
      }
      expect((await harness.app.inject({ method: 'POST', url: `${sessionUrl}/wake` })).statusCode).toBe(404);
      expect((await harness.app.inject({ method: 'GET', url: `${sessionUrl}/reachability` })).statusCode).toBe(404);
    });

    it('creates session with valid resumeSessionId', async () => {
      // 82d: a resume needs its transcript in this session's config dir (no silent fresh start), so give it one.
      const home = mkdtempSync(join(tmpdir(), 'resume-home-'));
      vi.stubEnv('HOME', home);
      vi.stubEnv('CLAUDE_CONFIG_DIR', '');
      mkdirSync(join(home, '.claude', 'projects', '-w'), { recursive: true });
      writeFileSync(
        join(home, '.claude', 'projects', '-w', '00000027-002f-4000-8000-00000000003f.jsonl'),
        JSON.stringify({ type: 'user', sessionId: '00000027-002f-4000-8000-00000000003f' }) + '\n'
      );
      const res = await harness.app.inject({
        method: 'POST',
        url: '/api/sessions',
        payload: {
          name: 'resume-test',
          mode: 'claude',
          workingDir: process.env.HOME || '/tmp',
          resumeSessionId: '00000027-002f-4000-8000-00000000003f',
        },
      });
      expect(res.statusCode).toBe(200);
      const body = JSON.parse(res.body);
      expect(body.success).toBe(true);
      expect(body.data.session).toBeDefined();
      vi.unstubAllEnvs();
    });

    it('rejects invalid resumeSessionId format', async () => {
      const res = await harness.app.inject({
        method: 'POST',
        url: '/api/sessions',
        payload: {
          name: 'bad-resume',
          mode: 'claude',
          workingDir: process.env.HOME || '/tmp',
          resumeSessionId: 'not-a-uuid',
        },
      });
      expect(res.statusCode).toBe(400);
      const body = JSON.parse(res.body);
      expect(body.success).toBe(false);
    });

    it('creates session without resumeSessionId (optional field)', async () => {
      const res = await harness.app.inject({
        method: 'POST',
        url: '/api/sessions',
        payload: {
          name: 'no-resume',
          mode: 'claude',
          workingDir: process.env.HOME || '/tmp',
        },
      });
      expect(res.statusCode).toBe(200);
      const body = JSON.parse(res.body);
      expect(body.success).toBe(true);
    });
  });
});
