/** An optional store that cannot be loaded is held, never written over, and loaded again by itself. */
import { afterEach, describe, expect, it, vi } from 'vitest';
import { chmodSync, mkdirSync, mkdtempSync, readFileSync, rmSync, statSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { tmpdir } from 'node:os';
import { StoreHold, StoreHeldError, heldStores } from '../src/held-store.js';
import { BoardStore } from '../src/board-store.js';
import { RoutinesGrants } from '../src/routines-grants.js';
import { SessionLifecycleLog } from '../src/session-lifecycle-log.js';

afterEach(() => {
  vi.useRealTimers();
  vi.restoreAllMocks();
});

const quiet = () => vi.spyOn(console, 'error').mockImplementation(() => {});

describe('StoreHold', () => {
  it('holds with the reason, backs off, and lets go on the first load that succeeds', async () => {
    vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout', 'Date'] });
    quiet();
    let failures = 2;
    const load = vi.fn(() => {
      if (failures-- > 0) throw new Error('Unexpected end of JSON input');
    });
    const hold = new StoreHold('example.json', 'the example', load, { firstRetryMs: 1_000 });
    expect(await hold.attempt()).toBe(false);
    expect(hold.status).toMatchObject({ store: 'example.json', reason: 'Unexpected end of JSON input', failures: 1 });
    expect(hold.status!.nextTryAt - Date.now()).toBe(1_000);
    expect(heldStores()).toContainEqual(hold.status);
    expect(() => hold.assertLoaded()).toThrow(StoreHeldError);
    try {
      hold.assertLoaded();
    } catch (error) {
      expect(error).toMatchObject({ statusCode: 503, code: 'STORE_HELD' });
      expect((error as Error).message).toMatch(
        /^held: the example is unavailable because example.json could not be loaded/
      );
    }
    await vi.advanceTimersByTimeAsync(1_000);
    expect(hold.status).toMatchObject({ failures: 2 });
    expect(hold.status!.nextTryAt - Date.now()).toBe(2_000);
    await vi.advanceTimersByTimeAsync(2_000);
    expect(hold.status).toBeUndefined();
    expect(heldStores()).not.toContainEqual(expect.objectContaining({ store: 'example.json' }));
    expect(load).toHaveBeenCalledTimes(3);
    hold.stop();
  });
});

describe('stores that cannot be read', () => {
  it('loads prior Board defaults and rejects invalid drafts before audit', async () => {
    const dir = mkdtempSync(join(tmpdir(), 'held-board-schema-'));
    const file = join(dir, 'board.json');
    const oldBoard = {
      version: 1, rev: 4, issues: [{ id: 'retained', title: ' Old card ', status: 'todo', createdAt: 1, updatedAt: 1 }],
      milestones: [], wins: [], blockers: [], decisions: [], agents: {}, marks: [], plans: {},
    };
    const beforeSave = vi.fn(async () => {});
    try {
      writeFileSync(file, JSON.stringify(oldBoard), { mode: 0o600 });
      const board = new BoardStore(file);
      await board.init();
      expect(board.issue('retained')).toMatchObject({ title: 'Old card', tags: [], links: [], scale: 'day' });
      expect(board.committed().pollNotes).toEqual({});
      await expect(board.update({ beforeSave }, (draft) => {
        draft.marks.push({ t: 0, label: '   ' });
      })).rejects.toMatchObject({ status: 400, message: expect.stringContaining('marks.0.label') });
      expect(beforeSave).not.toHaveBeenCalled();
      expect(readFileSync(file, 'utf8')).toBe(JSON.stringify(oldBoard));
      await expect(board.update({ beforeSave }, (draft) => {
        draft.marks.push({ t: 0, label: 'Milestone' });
      })).resolves.toMatchObject({ rev: 5 });
      expect(beforeSave).toHaveBeenCalledOnce();
      const reopened = new BoardStore(file);
      await reopened.init();
      expect(reopened.snapshot()).toEqual(board.snapshot());
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });

  it('refuses a changed Board generation after audit and reloads the winning revision', async () => {
    const dir = mkdtempSync(join(tmpdir(), 'held-board-race-'));
    const file = join(dir, 'board.json');
    const first = new BoardStore(file);
    const winner = new BoardStore(file);
    try {
      await Promise.all([first.init(), winner.init()]);
      let audited!: () => void;
      const entered = new Promise<void>((resolve) => { audited = resolve; });
      let finishAudit!: () => void;
      const gate = new Promise<void>((resolve) => { finishAudit = resolve; });
      const listener = vi.fn();
      first.onChange(listener);
      const stale = first.update({ beforeSave: () => { audited(); return gate; } }, (board) => {
        board.wins.push({ id: 'stale', at: 1, who: 'owner', text: 'stale result' });
      });
      const refusal = expect(stale).rejects.toMatchObject({ status: 409 });
      await entered;
      try {
        await winner.update({}, (board) => {
          board.wins.push({ id: 'winner', at: 1, who: 'owner', text: 'published result' });
        });
      } finally {
        finishAudit();
      }
      await refusal;
      expect(first.held).toBe(true);
      expect(listener).not.toHaveBeenCalled();
      expect(JSON.parse(readFileSync(file, 'utf8')).wins.map((win: { id: string }) => win.id)).toEqual(['winner']);
      await first.init();
      expect(first.held).toBe(false);
      expect(first.snapshot()).toEqual(winner.snapshot());
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });

  it('the Board refuses every write, keeps the file, and works once the file reads again', async () => {
    vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] });
    quiet();
    const dir = mkdtempSync(join(tmpdir(), 'held-board-'));
    const file = join(dir, 'board.json');
    writeFileSync(file, '{not json');
    const board = new BoardStore(file);
    const hold = new StoreHold('board.json', 'the Board', () => board.init(), { firstRetryMs: 1_000 });
    expect(await hold.attempt()).toBe(false);
    await expect(board.update({}, () => undefined)).rejects.toMatchObject({ status: 503 });
    expect(board.held).toBe(true);
    expect(readFileSync(file, 'utf8')).toBe('{not json');
    rmSync(file);
    await vi.advanceTimersByTimeAsync(1_000);
    // The retry reads the file with real I/O.
    await vi.waitFor(() => expect(hold.status).toBeUndefined());
    expect(board.held).toBe(false);
    await expect(board.update({}, () => 'ok')).resolves.toMatchObject({ rev: 1, result: 'ok' });
    hold.stop();
  });

  it('routines grants deny everyone but the owner while their file cannot be read', async () => {
    const dir = mkdtempSync(join(tmpdir(), 'held-grants-'));
    const file = join(dir, 'routines-grants.json');
    writeFileSync(file, '');
    const grants = new RoutinesGrants(file);
    await expect(grants.init()).rejects.toThrow();
    expect(grants.allows({ id: 'e1', position: 'CTO' })).toBe(false);
    await expect(grants.set({ roles: ['CTO'] })).rejects.toThrow(/could not be read/);
    expect(readFileSync(file, 'utf8')).toBe('');
    writeFileSync(file, JSON.stringify({ roles: ['CTO'], employees: {} }));
    await grants.init();
    expect(grants.allows({ id: 'e1', position: 'CTO' })).toBe(true);
  });
});

describe('session lifecycle log trim', () => {
  const long = (n: number) =>
    Array.from({ length: n }, (_, i) => JSON.stringify({ ts: i, event: 'x' })).join('\n') + '\n';

  it('writes the trimmed log to a new file and renames it over the old one', async () => {
    const dir = mkdtempSync(join(tmpdir(), 'lifecycle-'));
    const file = join(dir, 'session-lifecycle.jsonl');
    writeFileSync(file, long(10_001));
    const inode = statSync(file).ino;
    vi.spyOn(console, 'log').mockImplementation(() => {});
    await new SessionLifecycleLog(file).trimIfNeeded();
    expect(readFileSync(file, 'utf8').trim().split('\n')).toHaveLength(8_000);
    expect(statSync(file).ino).not.toBe(inode);
  });

  it('keeps the log as it is and never throws when the trim cannot be written or the log cannot be read', async () => {
    quiet();
    const dir = mkdtempSync(join(tmpdir(), 'lifecycle-'));
    const file = join(dir, 'session-lifecycle.jsonl');
    const original = long(10_001);
    writeFileSync(file, original);
    chmodSync(dir, 0o500);
    try {
      await expect(new SessionLifecycleLog(file).trimIfNeeded()).resolves.toBeUndefined();
    } finally {
      chmodSync(dir, 0o700);
    }
    expect(readFileSync(file, 'utf8')).toBe(original);
    const folder = join(dir, 'folder.jsonl');
    mkdirSync(folder);
    await expect(new SessionLifecycleLog(folder).trimIfNeeded()).resolves.toBeUndefined();
  });
});

describe('a held route answered to someone who is not an admin', () => {
  it('says only which feature is held; the owner is told the file, the reason and the retry time', async () => {
    const { default: Fastify } = await import('fastify');
    const { guardHeldRoutes } = await import('../src/held-store.js');
    const app = Fastify({ logger: false });
    const hold = new StoreHold(
      'board.json',
      'the Board',
      () => {
        throw new Error('EIO: i/o error, open /srv/private/data/board.json');
      },
      { log: () => undefined }
    );
    await hold.attempt();
    guardHeldRoutes(app, hold, ['/api/board'], (request) => request.headers['x-test-owner'] === '1');
    app.get('/api/board', async () => ({ ok: true }));
    try {
      const guest = await app.inject({ method: 'GET', url: '/api/board' });
      expect(guest.statusCode).toBe(503);
      expect(guest.json()).toEqual({
        success: false,
        code: 'STORE_HELD',
        error: 'held: the Board is unavailable for now and is tried again by itself',
        held: { feature: 'the Board' },
      });
      expect(guest.body).not.toContain('/srv/private');
      expect(guest.body).not.toContain('board.json');
      const owner = await app.inject({ method: 'GET', url: '/api/board', headers: { 'x-test-owner': '1' } });
      expect(owner.json()).toMatchObject({
        held: { store: 'board.json', reason: expect.stringContaining('/srv/private') },
      });
    } finally {
      hold.stop();
      await app.close();
    }
  });
});
