import { existsSync, mkdtempSync, readFileSync, rmSync, symlinkSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { nativeOffice } from '../../src/owner-auth/native-module.js';
import { LiveSessionMap } from '../../src/rust-front/live-session-map.js';
import { Session } from '../../src/session.js';
import { registerSessionRoutes } from '../../src/web/routes/session-routes.js';
import { trustedFixtureOwner } from '../helpers/trusted-owner-fixture.js';
import { createRouteTestHarness, type RouteTestHarness } from './_route-test-utils.js';

describe('session settings follow the selected registration', () => {
  const id = 'tab';
  const authUser = { username: 'first', role: 'user' } as const;
  const row = '{"type":"user"}\n';
  let harness: RouteTestHarness;
  let live: LiveSessionMap;
  let session: Session;
  let dir: string;
  let path: string;

  const rename = (name = 'chosen') => harness.app.inject({
    method: 'PUT', url: `/api/sessions/${id}/name`, payload: { name },
  });
  const unpin = () => harness.app.inject({
    method: 'POST', url: `/api/sessions/${id}/pin`, payload: { pinned: false },
  });

  beforeEach(async () => {
    vi.stubEnv('REVERIE_MULTIUSER', '1');
    live = new LiveSessionMap();
    harness = await createRouteTestHarness(
      (app, ctx) => registerSessionRoutes(app, ctx, { verifiedOwner: trustedFixtureOwner }),
      { nativeSessions: live, authUser },
    );
    dir = mkdtempSync(join(tmpdir(), 'tab-edit-'));
    path = join(dir, 'existing.jsonl');
    writeFileSync(path, row);
    session = new Session({ id, workingDir: dir, name: 'old', owner: authUser.username });
    live.set(id, session);
  });

  afterEach(async () => {
    vi.restoreAllMocks();
    vi.unstubAllEnvs();
    await harness.app.close();
    rmSync(dir, { recursive: true, force: true });
  });

  it('keeps a closing session readable but refuses both live and saved edits', async () => {
    const claim = live.claimCleanup(id, true);
    expect(claim).toBeDefined();
    expect(live.readSession(id, authUser, s => s.name)).toBe('old');
    expect((await unpin()).json()).toMatchObject({ success: false, errorCode: 'NOT_FOUND' });
    expect((await rename()).statusCode).toBe(404);
    expect(harness.ctx.store.setSavedSessionPin).not.toHaveBeenCalled();
    expect(harness.ctx.persistSessionState).not.toHaveBeenCalled();
    expect(session.name).toBe('old');
    expect(claim?.release()).toBe(true);
    expect((await unpin()).statusCode).toBe(200);
  });

  it('never falls through to a saved row for a hidden live session or a reserved start', async () => {
    session.owner = 'second';
    expect((await unpin()).json()).toMatchObject({ success: false, errorCode: 'NOT_FOUND' });
    expect((await rename()).statusCode).toBe(404);
    live.delete(id);
    const start = live.claimVacancy(id);
    expect(start).toBeDefined();
    expect((await unpin()).json()).toMatchObject({ success: false, errorCode: 'NOT_FOUND' });
    expect(harness.ctx.store.setSavedSessionPin).not.toHaveBeenCalled();
    expect(start?.release()).toBe(true);
    harness.ctx.store.setSavedSessionPin.mockImplementationOnce((_key, _pinned, allowed) => {
      expect(allowed(undefined)).toBe(false);
      expect(allowed('second')).toBe(false);
      expect(allowed('first')).toBe(true);
      live.set(id, session);
      expect(allowed('first')).toBe(false);
      return null;
    });
    expect((await unpin()).json()).toMatchObject({ success: false, errorCode: 'NOT_FOUND' });
    expect(harness.ctx.store.setSavedSessionPin).toHaveBeenCalledTimes(1);
  });

  it('does not broadcast the new occupant after a pin was persisted', async () => {
    session.setPinned(true);
    harness.ctx.persistSessionState.mockImplementationOnce(() => {
      live.set(id, new Session({ id, workingDir: dir, owner: 'second' }));
      session.setPinned(true);
    });
    const response = await unpin();
    expect(response.statusCode).toBe(200);
    expect(response.json()).toMatchObject({ success: true, data: { pinned: false } });
    expect(harness.ctx.broadcast).not.toHaveBeenCalled();
  });

  it('stops after a mux rename if the original assignment was lost', async () => {
    harness.ctx.mux.updateSessionName.mockImplementationOnce(() => {
      session.owner = 'second';
      session.owner = 'first';
      return true;
    });
    const response = await rename();
    expect(response.json()).toMatchObject({ name: 'chosen' });
    expect(harness.ctx.mux.updateSessionName).toHaveBeenCalledOnce();
    expect(harness.ctx.persistSessionState).not.toHaveBeenCalled();
    expect(harness.ctx.broadcast).not.toHaveBeenCalled();
    expect(harness.ctx.getTranscriptPath).not.toHaveBeenCalled();
  });

  it('never follows a conversation selected by a synchronous persistence listener', async () => {
    const lookup = vi.spyOn(nativeOffice(), 'officeFindClaudeTranscript').mockResolvedValueOnce({ path, sessionId: 'new' });
    harness.ctx.persistSessionState.mockImplementationOnce(() => {
      session.adoptClaudeSessionId('00000001-0002-4000-8000-000000000003', { firstHand: true });
    });
    expect((await rename()).statusCode).toBe(200);
    expect(readFileSync(path, 'utf8')).toBe(row);
    expect(lookup).not.toHaveBeenCalled();
  });

  it.each(['assignment', 'replacement', 'conversation', 'rename', 'cleanup', 'round-trip'] as const)(
    'skips a stale title after a change to the %s during discovery',
    async change => {
      const lookup = vi.spyOn(nativeOffice(), 'officeFindClaudeTranscript').mockImplementationOnce(async () => {
        switch (change) {
          case 'assignment':
            session.owner = 'second';
            session.owner = 'first';
            break;
          case 'replacement':
            live.set(id, new Session({ id, workingDir: dir, owner: 'first' }));
            live.set(id, session);
            break;
          case 'conversation':
            session.adoptClaudeSessionId('00000001-0002-4000-8000-000000000003', { firstHand: true });
            break;
          case 'rename':
            session.renameIfChanged('later');
            break;
          case 'round-trip':
            session.renameIfChanged('later');
            session.renameIfChanged('chosen');
            break;
          case 'cleanup':
            live.claimCleanup(id, false)?.release();
            break;
        }
        return { path, sessionId: 'existing' };
      });
      const response = await rename();
      expect(lookup).toHaveBeenCalledOnce();
      expect(response.statusCode).toBe(200);
      expect(response.json()).toMatchObject({ name: 'chosen' });
      expect(readFileSync(path, 'utf8')).toBe(row);
    },
  );

  it('appends one trimmed, escaped title and preserves all existing transcript bytes', async () => {
    vi.spyOn(nativeOffice(), 'officeFindClaudeTranscript').mockResolvedValueOnce({ path, sessionId: 'existing' });
    expect((await rename('  release notes "v2"  ')).statusCode).toBe(200);
    const expected = { type: 'custom-title', customTitle: 'release notes "v2"', sessionId: 'existing' };
    expect(readFileSync(path, 'utf8')).toBe(row + JSON.stringify(expected) + '\n');
  });

  it('never creates a missing transcript or appends a blank title', async () => {
    const missing = join(dir, 'missing.jsonl');
    const lookup = vi.spyOn(nativeOffice(), 'officeFindClaudeTranscript');
    lookup.mockResolvedValueOnce({ path: missing, sessionId: 'missing' });
    expect((await rename()).statusCode).toBe(200);
    expect(existsSync(missing)).toBe(false);
    lookup.mockResolvedValueOnce({ path, sessionId: 'existing' });
    expect((await rename('   ')).statusCode).toBe(200);
    expect(readFileSync(path, 'utf8')).toBe(row);
  });

  it('does not follow a transcript symlink for a best-effort title', async () => {
    const link = join(dir, 'link.jsonl');
    symlinkSync(path, link);
    vi.spyOn(nativeOffice(), 'officeFindClaudeTranscript').mockResolvedValueOnce({ path: link, sessionId: 'link' });
    expect((await rename()).statusCode).toBe(200);
    expect(readFileSync(path, 'utf8')).toBe(row);
  });
});
