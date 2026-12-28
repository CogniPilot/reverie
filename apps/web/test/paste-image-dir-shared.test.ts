/**
 * @fileoverview Deleting a session keeps the upload dirs while a sibling in the
 * same working directory is still live (Ark0N/Codeman#446).
 *
 * `cleanupSession()` removes `{workingDir}/.reverie-uploads` (and the pre-move
 * `.claude-images`) recursively. That
 * dir belongs to the working directory, not to the session, and several
 * sessions routinely share one case directory, so closing one used to delete
 * the pasted images a live sibling still referred to. The exited-agent sweep
 * closes sessions unattended, which turns that from an occasional loss into a
 * routine one.
 *
 * Port: ephemeral
 */
import { existsSync, lstatSync, mkdirSync, mkdtempSync, rmSync, symlinkSync, unlinkSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import { afterAll, beforeAll, describe, expect, it, vi } from 'vitest';
import { WebServer } from '../src/web/server.js';
import { Session } from '../src/session.js';
import type { StateStore } from '../src/state-store.js';
import { probePathKind } from '../src/utils/bounded-path-probe.js';
import { customModelConfigDir } from '../src/custom-model-injection-apply.js';
import { seedAgentSessionPreamble } from '../src/hooks-config.js';

import { startBehindFront } from './helpers/front.js';
vi.mock('../src/utils/bounded-path-probe.js', async (importOriginal) => {
  const real = await importOriginal<typeof import('../src/utils/bounded-path-probe.js')>();
  return { ...real, probePathKind: vi.fn(real.probePathKind) };
});

describe('deleting a session that shares its working directory', () => {
  let server: WebServer;
  let workingDir: string;
  let base: string;

  beforeAll(async () => {
    workingDir = mkdtempSync(join(tmpdir(), 'reverie-paste-shared-'));
    server = new WebServer(0, false, true);
    await startBehindFront(server);
    base = `http://localhost:${server.boundPort}`;
  });

  afterAll(async () => {
    await server.stop();
    rmSync(workingDir, { recursive: true, force: true });
  }, 60000);

  const create = async (): Promise<string> => {
    const res = await fetch(`${base}/api/sessions`, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ workingDir }),
    });
    const body = await res.json();
    return body.data.session.id as string;
  };

  const remove = (id: string) => fetch(`${base}/api/sessions/${id}`, { method: 'DELETE' });

  it('never removes a model configuration through a linked parent', async () => {
    const id = await create();
    const parent = dirname(customModelConfigDir(id));
    const other = mkdtempSync(join(workingDir, 'other-'));
    const unrelated = join(other, id);
    mkdirSync(unrelated);
    mkdirSync(dirname(parent), { recursive: true });
    symlinkSync(other, parent, 'dir');
    try {
      expect((await remove(id)).status).toBe(200);
      expect(existsSync(unrelated)).toBe(true);
    } finally {
      unlinkSync(parent);
    }
  });

  it('retires private files for a stopped session while keeping the detached session files', async () => {
    const closing = await create();
    const detached = await create();
    const cache = process.env.XDG_CACHE_HOME!;
    const preamble = (id: string) => join(cache, `reverie-agent-${id}.sh`);
    for (const id of [closing, detached]) {
      await seedAgentSessionPreamble(id);
      mkdirSync(customModelConfigDir(id), { recursive: true });
      writeFileSync(join(customModelConfigDir(id), 'config'), 'fixture');
    }
    expect((await fetch(`${base}/api/sessions/${detached}?killMux=false`, { method: 'DELETE' })).status).toBe(200);
    expect((await remove(closing)).status).toBe(200);
    expect(existsSync(preamble(closing))).toBe(false);
    expect(existsSync(customModelConfigDir(closing))).toBe(false);
    expect(existsSync(preamble(detached))).toBe(true);
    expect(existsSync(join(customModelConfigDir(detached), 'config'))).toBe(true);
    await remove(detached);
  });

  it('keeps the uploads while a sibling is live, and removes them with the last session', async () => {
    const first = await create();
    const second = await create();
    // Both the current dir and the pre-move one, which a case in use back then still carries.
    const uploadDir = join(workingDir, '.reverie-uploads');
    const legacyDir = join(workingDir, '.claude-images');
    mkdirSync(uploadDir, { recursive: true });
    mkdirSync(legacyDir, { recursive: true });
    writeFileSync(join(uploadDir, 'paste-1.png'), 'x');
    writeFileSync(join(legacyDir, 'paste-0.png'), 'x');

    expect((await remove(first)).status).toBe(200);
    expect(existsSync(join(uploadDir, 'paste-1.png'))).toBe(true);
    expect(existsSync(join(legacyDir, 'paste-0.png'))).toBe(true);

    // The delete acts on one path at the user's request, so its probe goes past
    // the bulk stall cap (#516); the hourly sweep keeps the cap. Cleared first:
    // the create path probes the same workspace past the cap too.
    vi.mocked(probePathKind).mockClear();
    expect((await remove(second)).status).toBe(200);
    expect(existsSync(uploadDir)).toBe(false);
    expect(existsSync(legacyDir)).toBe(false);
    expect(probePathKind).toHaveBeenCalledWith(workingDir, { pastCap: true });
  });

  it('does not follow a planted symlink at the upload dir into another case when the last session closes', async () => {
    const other = mkdtempSync(join(tmpdir(), 'reverie-paste-other-'));
    const otherUploads = join(other, '.reverie-uploads');
    mkdirSync(otherUploads);
    writeFileSync(join(otherUploads, 'paste-7.png'), 'x');
    // Native cleanup must leave both the planted link and its destination alone.
    symlinkSync(otherUploads, join(workingDir, '.reverie-uploads'));
    try {
      const only = await create();
      expect((await remove(only)).status).toBe(200);
      expect(existsSync(join(otherUploads, 'paste-7.png'))).toBe(true);
      expect(lstatSync(join(workingDir, '.reverie-uploads')).isSymbolicLink()).toBe(true);
    } finally {
      rmSync(join(workingDir, '.reverie-uploads'), { force: true });
      rmSync(other, { recursive: true, force: true });
    }
  });

  it('preserves uploads when another session registers during the bounded directory probe', async () => {
    const closing = await create();
    const sessions = (server as unknown as { sessions: Map<string, Session> }).sessions;
    const sibling = new Session({ id: 'joined-during-upload-probe', workingDir, mode: 'claude' });
    const dirs = ['.reverie-uploads', '.claude-images'].map(name => join(workingDir, name));
    for (const dir of dirs) {
      mkdirSync(dir, { recursive: true });
      writeFileSync(join(dir, 'paste-pending.png'), 'still referenced');
    }
    vi.mocked(probePathKind).mockImplementationOnce(async (dir, options) => {
      expect(dir).toBe(workingDir);
      expect(options).toEqual({ pastCap: true });
      sessions.set(sibling.id, sibling);
      return 'directory';
    });
    try {
      expect((await remove(closing)).status).toBe(200);
      expect(sessions.get(sibling.id)).toBe(sibling);
      for (const dir of dirs) expect(existsSync(join(dir, 'paste-pending.png'))).toBe(true);
    } finally {
      if (sessions.get(sibling.id) === sibling) sessions.delete(sibling.id);
      for (const dir of dirs) rmSync(dir, { recursive: true, force: true });
    }
  });

  it('keeps the images while a sibling is only detached, since it still runs in tmux', async () => {
    const detached = await create();
    const deleted = await create();
    // Persisting a new record is debounced, and a detach cancels the pending
    // write, so wait for the record a long-running session would already have.
    const store = (server as unknown as { store: StateStore }).store;
    await vi.waitFor(() => expect(store.getSession(detached)).toBeTruthy(), { timeout: 10_000 });
    const imageDir = join(workingDir, '.reverie-uploads');
    mkdirSync(imageDir, { recursive: true });
    writeFileSync(join(imageDir, 'paste-2.png'), 'x');

    const { sessions } = server as unknown as { sessions: Map<string, Session> };
    const original = sessions.get(detached);
    expect(original).toBeDefined();
    for (const path of [`/${detached}?killMux=false&killMux=false`, '?killMux=false']) {
      const response = await fetch(`${base}/api/sessions${path}`, { method: 'DELETE' });
      expect(response.status).toBe(400);
      expect(sessions.get(detached)).toBe(original);
      expect(sessions.has(deleted)).toBe(true);
      expect(existsSync(join(imageDir, 'paste-2.png'))).toBe(true);
    }
    expect((await fetch(`${base}/api/sessions/${detached}?killMux=false`, { method: 'DELETE' })).status).toBe(200);
    const retained = store.getSession(detached);
    expect(retained).toBeTruthy();
    expect((await fetch(`${base}/api/sessions/${detached}?killMux=false`, { method: 'DELETE' })).status).toBe(404);
    expect(store.getSession(detached)).toEqual(retained);
    expect((await remove(deleted)).status).toBe(200);
    expect(existsSync(join(imageDir, 'paste-2.png'))).toBe(true);
    if (!retained) throw new Error('Missing detached session');
    const alias = 'saved-under-another-key';
    store.setSession(alias, retained);
    expect((await remove(alias)).status).toBe(409);
    expect(store.getSession(alias)).toEqual(retained);
    expect((await remove(detached)).status).toBe(200);
    expect(store.getSession(detached)).toBeNull();
    expect(store.getSession(alias)).toEqual(retained);
    store.removeSession(alias);
  });
});
