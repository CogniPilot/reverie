import { afterEach, beforeEach, describe, expect, it } from 'vitest';
import { chmod, mkdtemp, readFile, readdir, rm, stat, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { PlanMoveStore } from '../src/plan-move-store.js';
import { nativeOffice } from '../src/owner-auth/native-module.js';
import type { PlanMoveRecord } from '../src/plan-move.js';

describe('private bounded durable plan move journal', () => {
  let directory: string;
  let store: PlanMoveStore;
  const record: PlanMoveRecord = {
    id: 'move',
    employeeId: 'casey',
    name: 'Casey',
    oldSession: 'old',
    fromAccount: 'first',
    toAccount: 'second',
    phase: 'waiting',
    at: 1,
  };
  beforeEach(async () => {
    directory = await mkdtemp(join(tmpdir(), 'plan-move-store-'));
    store = new PlanMoveStore(join(directory, 'moves.json'));
  });
  afterEach(async () => {
    await rm(directory, { recursive: true, force: true });
  });

  it('starts empty only when absent, and writes private atomically replaced state', async () => {
    expect(await store.load()).toEqual([]);
    await store.save([record]);
    expect(await new PlanMoveStore(store.file).load()).toEqual([record]);
    expect((await stat(store.file)).mode & 0o777).toBe(0o600);
  });

  it('serializes concurrent phase writes without reverting the latest phase', async () => {
    await Promise.all([
      store.save([record]),
      store.save([{ ...record, phase: 'starting' }]),
      store.save([{ ...record, phase: 'completed' }]),
    ]);
    expect((await store.load())[0].phase).toBe('completed');
  });

  it('reads live resource evidence through the native journal without applying startup recovery', async () => {
    const resource = {
      ...record,
      toAccount: record.fromAccount,
      purpose: 'runtime-refresh' as const,
      runtimeDigest: 'a'.repeat(64),
      resourceOwnerScope: 'b'.repeat(64),
      resourceIntent: {
        operationId: '00000000-0000-4000-8000-000000000001',
        reservationId: '00000000-0000-4000-8000-000000000002',
        profileVersion: '1',
        profileDigest: 'c'.repeat(64),
        previewDigest: 'd'.repeat(64),
      },
      newSession: 'candidate',
      resourcePhase: 'verified' as const,
      phase: 'completed' as const,
    };
    await store.save([resource]);
    expect(await store.resourceRecord(resource.id)).toEqual(resource);
    expect((await store.load())[0].phase).toBe('recovery-required');
    await chmod(store.file, 0o644);
    await expect(store.resourceRecord(resource.id)).rejects.toThrow('PRIVATE_STORE_FILE');
    await expect(store.load()).rejects.toThrow('PRIVATE_STORE_FILE');
  });

  it('retains the explicit same-account runtime binding across reopen and refuses incomplete refresh journals', async () => {
    const refresh = {
      ...record,
      toAccount: 'first',
      purpose: 'runtime-refresh' as const,
      runtimeDigest: 'a'.repeat(64),
    };
    await store.save([refresh]);
    expect(await new PlanMoveStore(store.file).load()).toEqual([refresh]);
    for (const change of [{ runtimeDigest: undefined }, { toAccount: 'second' }, { purpose: undefined }])
      expect(() => store.save([{ ...refresh, ...change }])).toThrow('refresh journal');
    expect(await store.load()).toEqual([refresh]);
  });

  it('retains the exact boolean source stop request across durable phase transitions and reopen', async () => {
    for (const phase of ['stopping', 'starting', 'checking', 'recovery-required', 'completed'] as const) {
      await store.save([{ ...record, phase, sourceStopRequested: true }]);
      expect(await new PlanMoveStore(store.file).load()).toEqual([{ ...record, phase, sourceStopRequested: true }]);
    }
    expect(() => store.save([{ ...record, sourceStopRequested: 'true' } as unknown as PlanMoveRecord])).toThrow();
    expect((await store.load())[0].sourceStopRequested).toBe(true);
  });

  it('fails closed on corruption, duplicate ids, unknown fields and oversized journals', async () => {
    await writeFile(store.file, '{broken', { mode: 0o600 });
    await expect(store.load()).rejects.toThrow();
    await writeFile(store.file, JSON.stringify([record, record]));
    await expect(store.load()).rejects.toThrow('Duplicate');
    expect(() => store.save([{ ...record, cookie: 'never persist' } as PlanMoveRecord])).toThrow();
    expect(() => store.save(Array.from({ length: 101 }, (_, index) => ({ ...record, id: String(index) })))).toThrow();
    await writeFile(store.file, ' '.repeat(8 * 1024 * 1024 + 1));
    await expect(store.load()).rejects.toThrow('size bound');
  });

  it('validates before replacing a good journal', async () => {
    await store.save([record]);
    const before = await readFile(store.file, 'utf8');
    expect(() => store.save([{ ...record, phase: 'unknown' } as unknown as PlanMoveRecord])).toThrow();
    expect(await readFile(store.file, 'utf8')).toBe(before);
  });
  it('persists verified cleanup and terminal owner adoption across restart with private mode', async () => {
    const adopted = {
      ...record,
      newSession: 'new',
      phase: 'completed' as const,
      sourceStopRequested: true,
      sourceCleanupVerified: true,
      recoveryAction: 'adopt-existing' as const,
      recoveredAt: 2,
    };
    await store.recoveryPending(adopted);
    await store.save([adopted]);
    await store.recoveryConfirmed(adopted);
    expect(await new PlanMoveStore(store.file).load()).toEqual([adopted]);
    expect(() => store.save([{ ...record, sourceCleanupVerified: true }])).toThrow('cleanup proof');
    expect(() => store.save([{ ...adopted, phase: 'waiting' }])).toThrow('terminal receipt');
  });

  it('never treats terminal recovery journal bytes alone as verified completion', async () => {
    const adopted = {
      ...record,
      newSession: 'new',
      phase: 'completed' as const,
      sourceStopRequested: true,
      sourceCleanupVerified: true,
      recoveryAction: 'adopt-existing' as const,
      recoveredAt: 2,
    };
    await store.recoveryPending(adopted);
    await store.save([adopted]);
    expect((await new PlanMoveStore(store.file).load())[0].phase).toBe('recovery-required');
    await store.recoveryConfirmed(adopted);
    expect((await new PlanMoveStore(store.file).load())[0].phase).toBe('completed');
    await writeFile(store.file, JSON.stringify([adopted]));
    expect((await new PlanMoveStore(store.file).load())[0].phase).toBe('completed');
    await writeFile(store.file, JSON.stringify([{ ...adopted, toAccount: 'other' }]));
    await expect(new PlanMoveStore(store.file).load()).rejects.toThrow('differs from terminal');
  });
  it('hashes even legacy path-like identifiers and refuses malformed or duplicate-key private receipts', async () => {
    const id = '../legacy/move',
      legacy = { ...record, id };
    await store.save([legacy]);
    await store.recoveryPending(legacy);
    const pending = (await readdir(directory)).find((name) => name.endsWith('.pending.json'))!;
    expect(pending).toMatch(/^moves.json[.]recovery-[0-9a-f]{64}[.]pending[.]json$/);
    await writeFile(join(directory, pending), JSON.stringify({ version: 1, id, unknown: true }));
    await expect(store.load()).rejects.toThrow();
    await writeFile(join(directory, pending), '{"version":0,"version":1,"id":"../legacy/move"}');
    await expect(store.load()).rejects.toThrow('Noncanonical');
  });
});

describe('finished plan moves leave the live journal for its history file', () => {
  let directory: string;
  let store: PlanMoveStore;
  const row = (id: string, phase: PlanMoveRecord['phase'], at: number): PlanMoveRecord => ({
    id,
    employeeId: 'casey',
    name: 'Casey',
    oldSession: 'old',
    fromAccount: 'first',
    toAccount: 'second',
    phase,
    at,
  });
  const filler = Array.from({ length: 78 }, (_, index) => ({
    ...row('filler-' + index, 'completed', index + 10),
    employeeId: 'employee-' + index,
  }));
  const activity = () => new (nativeOffice().OfficePlanMoveActivity)();
  beforeEach(async () => {
    directory = await mkdtemp(join(tmpdir(), 'plan-move-history-'));
    store = new PlanMoveStore(join(directory, 'moves.json'));
  });
  afterEach(async () => {
    await rm(directory, { recursive: true, force: true });
  });

  it('writes finished records to private history before removing them, and keeps the rest', async () => {
    const rows = [row('a', 'completed', 1), row('b', 'failed', 2), row('c', 'completed', 3), row('d', 'waiting', 4), ...filler];
    await store.save(rows);
    const pendingArchive = store.archiveSettled(rows, activity());
    const queuedSave = store.save(rows.map((r) => (r.id === 'd' ? { ...r, phase: 'starting' as const } : r)));
    expect(await pendingArchive).toEqual(['a', 'b']);
    await queuedSave;
    expect((await store.load()).map((r) => r.id)).toEqual(['c', 'd', ...filler.map((r) => r.id)]);
    const history = (await readFile(store.historyFile, 'utf8')).trim().split('\n').map((line) => JSON.parse(line));
    expect(history).toEqual([rows[0], rows[1]]);
    expect((await stat(store.historyFile)).mode & 0o777).toBe(0o600);
    // The queued save was captured before archiving and must not bring the rows back.
    expect((await store.load()).slice(0, 2).map((r) => [r.id, r.phase])).toEqual([
      ['c', 'completed'],
      ['d', 'starting'],
    ]);
  });

  it('keeps a busy record, a recovery record, and the newest finished move', async () => {
    const rows = [row('a', 'completed', 1), row('c', 'completed', 3), row('d', 'recovery-required', 4), ...filler];
    const flights = activity();
    const held = flights.reserve('a', 'casey', false);
    expect(held).toBeTruthy();
    await store.save(rows);
    expect(await store.archiveSettled(rows, flights)).toEqual([]);
    await expect(readFile(store.historyFile)).rejects.toThrow();
    held?.close();
    expect(await store.archiveSettled(rows, flights)).toEqual(['a']);
    expect((await store.load()).map((r) => r.id)).toEqual(['c', 'd', ...filler.map((r) => r.id)]);
  });

  it('appends successive batches and skips stale or missing observations', async () => {
    const a = row('a', 'completed', 1);
    const b = row('b', 'completed', 2);
    const c = row('c', 'completed', 3);
    const rows = [a, b, c, ...filler];
    const flights = activity();
    await store.save(rows);
    const stale = { ...b, phase: 'recovery-required' } as const;
    expect(await store.archiveSettled([a, stale, c], flights)).toEqual(['a']);
    expect(await store.archiveSettled([a, b, c], flights)).toEqual(['b']);
    expect(await store.archiveSettled([a, b, c], flights)).toEqual([]);
    expect((await readFile(store.historyFile, 'utf8')).trim().split('\n')).toHaveLength(2);
  });
});
