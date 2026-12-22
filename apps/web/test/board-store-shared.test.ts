/**
 * The console's Board store beside another writer of board.json (the Rust Office): the store reads the Board again
 * when the file was replaced, tells its listeners, and saves its own changes on the Board that writer left.
 */
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { mkdtempSync, readFileSync, rmSync } from 'node:fs';
import { join } from 'node:path';
import { tmpdir } from 'node:os';
import { BoardStore } from '../src/board-store.js';
import type { BoardState } from '../src/board-types.js';

const win = (id: string) => ({ id, at: 1, who: 'owner', text: `result ${id}` });
const card = (id: string, owner: string) =>
  ({ id, title: `Card ${id}`, status: 'doing', owner, tags: [], links: [], scale: 'day', createdAt: 1, updatedAt: 1 }) as BoardState['issues'][number];

describe('the Board store beside another writer of board.json', () => {
  let directory: string;
  let file: string;
  let console_: BoardStore;
  /** Stands in for the Rust Office: its own revision of the same file, published through the same native store. */
  let office: BoardStore;
  let heard: number[];
  beforeEach(async () => {
    directory = mkdtempSync(join(tmpdir(), 'board-shared-'));
    file = join(directory, 'board.json');
    console_ = new BoardStore(file);
    office = new BoardStore(file);
    await Promise.all([console_.init(), office.init()]);
    heard = [];
    console_.onChange((rev) => void heard.push(rev));
  });
  afterEach(() => rmSync(directory, { recursive: true, force: true }));

  it('reads the other writer\'s Board on the next read and tells its listeners once', async () => {
    const before = console_.committed();
    expect(console_.committed()).toBe(before);
    expect(console_.refresh()).toBe(false);
    await office.update({}, (board) => { board.issues.push(card('i-00000001', 'emp-sam')); });
    expect(heard).toEqual([]);
    expect(console_.rev).toBe(1);
    expect(heard).toEqual([1]);
    expect(console_.issue('i-00000001')).toMatchObject({ owner: 'emp-sam' });
    expect(console_.openAssignments('emp-sam').map((item) => item.id)).toEqual(['i-00000001']);
    expect(console_.resumeAssignment('emp-sam').activeCard).toMatchObject({ id: 'i-00000001' });
    expect(console_.snapshot().issues).toHaveLength(1);
    expect(console_.committed()).not.toBe(before);
    expect(console_.held).toBe(false);
    // Nothing more was written: no second reading, no second notice.
    expect(console_.refresh()).toBe(false);
    expect(heard).toEqual([1]);
  });

  it('tells its listeners of the other writer\'s change while nothing reads the Board', async () => {
    const stop = console_.watch(5);
    try {
      await office.update({}, (board) => { board.wins.push(win('w-1')); });
      await vi.waitFor(() => expect(heard).toEqual([1]));
      await office.update({}, (board) => { board.wins.push(win('w-2')); });
      await vi.waitFor(() => expect(heard).toEqual([1, 2]));
    } finally {
      stop();
    }
  });

  it('refuses a change that names the revision the other writer replaced', async () => {
    await office.update({}, (board) => { board.wins.push(win('w-1')); });
    const mutate = vi.fn();
    await expect(console_.update({ ifRev: 0 }, mutate)).rejects.toMatchObject({
      status: 409, message: 'The board changed (rev 1, you sent 0); reload and try again',
    });
    expect(mutate).not.toHaveBeenCalled();
    expect(console_.held).toBe(false);
    await expect(console_.update({ ifRev: 1 }, (board) => { board.wins.push(win('w-2')); })).resolves.toMatchObject({ rev: 2 });
    expect(heard).toEqual([1, 2]);
  });

  it('saves its change on the Board the other writer published while it was being audited', async () => {
    let audited!: () => void;
    const entered = new Promise<void>((resolve) => { audited = resolve; });
    let finishAudit!: () => void;
    const gate = new Promise<void>((resolve) => { finishAudit = resolve; });
    const beforeSave = vi.fn(() => { audited(); return gate; });
    const saving = console_.update({ beforeSave }, (board) => { board.wins.push(win('console')); return board.wins.length; });
    await entered;
    try {
      await office.update({}, (board) => { board.wins.push(win('office')); });
    } finally {
      finishAudit();
    }
    await expect(saving).resolves.toEqual({ rev: 2, result: 2 });
    expect(beforeSave).toHaveBeenCalledTimes(2);
    expect(console_.held).toBe(false);
    expect(heard).toEqual([1, 2]);
    expect((JSON.parse(readFileSync(file, 'utf8')) as BoardState).wins.map((entry) => entry.id)).toEqual(['office', 'console']);
    // And the other writer reads that Board in turn.
    expect(office.snapshot()).toEqual(console_.snapshot());
  });

  it('gives up with a conflict when the Board is replaced under every attempt', async () => {
    const beforeSave = vi.fn(async () => {
      await office.update({}, (board) => { board.wins.push(win(`w-${board.wins.length}`)); });
    });
    await expect(console_.update({ beforeSave }, (board) => { board.wins.push(win('console')); }))
      .rejects.toMatchObject({ status: 409, message: 'The Board changed on disk. Reload the Board before trying again.' });
    expect(beforeSave).toHaveBeenCalledTimes(8);
    expect(console_.held).toBe(false);
    expect((JSON.parse(readFileSync(file, 'utf8')) as BoardState).wins.some((entry) => entry.id === 'console')).toBe(false);
  });
});
