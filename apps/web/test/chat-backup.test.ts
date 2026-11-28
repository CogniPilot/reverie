/**
 * The nightly chat backup: 03:30 in the company zone (DST included), one catch-up at start when the
 * newest backup is over a day old, private files that are checked before they count, retention of 7 daily and 4 weekly copies,
 * and a posted result or alert each run.
 */
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, statSync, utimesSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { ChatroomService } from '../src/chatroom-service.js';
import { ChatDb } from '../src/chat-db.js';
import { ChatBackupScheduler, nextRunAt, retiredBackups } from '../src/chat-backup.js';

const ZONE = 'America/New_York';
// Saturday 2026-10-17 14:00 EDT.
const NOW = Date.UTC(2026, 9, 17, 18, 0);

let dir: string;
let dbFile: string;
let backups: string;
let clock: number;
let posts: Array<{ text: string; failed: boolean }>;
let timers: Array<{ fn: () => void; ms: number }>;

function scheduler(database = dbFile): ChatBackupScheduler {
  return new ChatBackupScheduler({
    database,
    dir: backups,
    now: () => clock,
    timeZone: () => ZONE,
    notify: (text, failed) => posts.push({ text, failed }),
    setTimer: (fn, ms) => {
      timers.push({ fn, ms });
      return {};
    },
    clearTimer: () => {},
  });
}

async function seed(n: number): Promise<void> {
  let at = NOW - 1_000_000;
  const s = new ChatroomService({
    file: join(dir, 'chatrooms.json'),
    database: dbFile,
    archiveDir: join(dir, 'chat-archive'),
    getSession: () => undefined,
    broadcast: () => {},
    now: () => at++,
    timeZone: () => ZONE,
  });
  await s.init();
  const room = s.createRoom('r', undefined);
  for (let i = 0; i < n; i++) s.post(room.id, { kind: 'user', name: 'Owner' }, `m${i}`, 'all', { deliver: false });
  await s.stop();
}

beforeEach(() => {
  dir = mkdtempSync(join(tmpdir(), 'chat-backup-'));
  dbFile = join(dir, 'chat.db');
  backups = join(dir, 'chat-backups');
  clock = NOW;
  posts = [];
  timers = [];
  vi.spyOn(console, 'error').mockImplementation(() => {});
  vi.spyOn(console, 'log').mockImplementation(() => {});
});

afterEach(() => {
  vi.restoreAllMocks();
});

describe('chat backup', () => {
  it('runs at 03:30 in the company zone, across both DST changes', () => {
    // 14:00 EDT -> tomorrow 03:30 EDT (07:30 UTC).
    expect(nextRunAt(NOW, ZONE)).toBe(Date.UTC(2026, 9, 18, 7, 30));
    // 03:29 EDT -> today 03:30; 03:30 exactly -> tomorrow.
    expect(nextRunAt(Date.UTC(2026, 9, 18, 7, 29), ZONE)).toBe(Date.UTC(2026, 9, 18, 7, 30));
    expect(nextRunAt(Date.UTC(2026, 9, 18, 7, 30), ZONE)).toBe(Date.UTC(2026, 9, 19, 7, 30));
    // Clocks go back Sunday 2026-11-01: that night's 03:30 is EST (08:30 UTC).
    expect(nextRunAt(Date.UTC(2026, 9, 31, 18, 0), ZONE)).toBe(Date.UTC(2026, 10, 1, 8, 30));
    // Clocks go forward Sunday 2027-03-14 (02:00 -> 03:00): 03:30 EDT is 07:30 UTC.
    expect(nextRunAt(Date.UTC(2027, 2, 13, 18, 0), ZONE)).toBe(Date.UTC(2027, 2, 14, 7, 30));
    // Unset or unknown zone: UTC.
    expect(nextRunAt(NOW, undefined)).toBe(Date.UTC(2026, 9, 18, 3, 30));
    expect(nextRunAt(NOW, 'Not/AZone')).toBe(Date.UTC(2026, 9, 18, 3, 30));
  });

  it('writes a checked, private copy and posts its counts and size', async () => {
    await seed(5);
    await scheduler().run();
    const name = 'chat-20261017T180000Z.db';
    expect(readdirSync(backups)).toEqual([name]);
    expect(statSync(backups).mode & 0o777).toBe(0o700);
    expect(statSync(join(backups, name)).mode & 0o777).toBe(0o600);
    const db = ChatDb.open(join(backups, name));
    try {
      expect(db.counts()).toEqual({ rooms: 1, messages: 5 });
    } finally {
      db.close();
    }
    expect(posts).toHaveLength(1);
    expect(posts[0].failed).toBe(false);
    expect(posts[0].text).toMatch(/^Nightly chat backup: chat-20261017T180000Z\.db \(1 rooms, 5 messages, [\d.]+ MB\), checked\. 1 backup\(s\) kept, [\d.]+ MB in all\.$/);
  });

  it('keeps every copy of the last 7 days', async () => {
    await seed(2);
    const s = scheduler();
    for (let day = 0; day < 3; day++) {
      clock = NOW + day * 86_400_000;
      await s.run();
    }
    expect(readdirSync(backups).sort()).toEqual(['chat-20261017T180000Z.db', 'chat-20261018T180000Z.db', 'chat-20261019T180000Z.db']);
    expect(posts.at(-1)!.text).toContain('3 backup(s) kept');
  });

  it('catches up at start only when the newest backup is over a day old, then waits for 03:30', async () => {
    await seed(1);
    // None yet: one run now.
    const first = scheduler();
    first.start();
    await first.stop();
    expect(readdirSync(backups)).toHaveLength(1);
    expect(timers.at(-1)!.ms).toBe(Date.UTC(2026, 9, 18, 7, 30) - NOW);

    // 23 h later: no catch-up.
    clock = NOW + 23 * 3_600_000;
    const second = scheduler();
    second.start();
    await second.stop();
    expect(readdirSync(backups)).toHaveLength(1);

    // 25 h later: catch-up.
    clock = NOW + 25 * 3_600_000;
    const third = scheduler();
    third.start();
    await third.stop();
    expect(readdirSync(backups)).toHaveLength(2);
  });

  it('runs again when its timer fires, and schedules the next night', async () => {
    await seed(1);
    mkdirSync(backups, { mode: 0o700 });
    // A fresh backup exists: no catch-up.
    writeFileSync(join(backups, 'chat-20261017T170000Z.db'), '');
    const s = scheduler();
    s.start();
    expect(timers).toHaveLength(1);
    clock = Date.UTC(2026, 9, 18, 7, 30);
    timers[0].fn();
    await s.run();
    await vi.waitFor(() => expect(timers).toHaveLength(2));
    expect(existsSync(join(backups, 'chat-20261018T073000Z.db'))).toBe(true);
    expect(timers[1].ms).toBe(86_400_000);
    await s.stop();
  });

  it('alerts when a run fails, keeps earlier backups, and never counts a failed copy', async () => {
    await seed(1);
    const s = scheduler();
    await s.run();
    clock = NOW + 86_400_000;
    // The database is gone (as a broken disk would make it).
    await scheduler(join(dir, 'missing.db')).run();
    expect(posts.at(-1)!.failed).toBe(true);
    expect(posts.at(-1)!.text).toMatch(/^⚠️ Nightly chat backup FAILED \(chat-20261018T180000Z\.db\): .+\. Earlier backups are untouched/);
    expect(scheduler().list().map((b) => b.name)).toEqual(['chat-20261017T180000Z.db']);
    expect(existsSync(join(dir, 'missing.db'))).toBe(false);
    // A failed copy that left a file stays, under a name that never counts as a backup.
    writeFileSync(join(dir, 'bad.db'), 'not a database');
    await scheduler(join(dir, 'bad.db')).run();
    expect(posts.at(-1)!.failed).toBe(true);
    expect(scheduler().list()).toHaveLength(1);
    // A failed run at start is still followed by the nightly timer.
    clock = NOW + 3 * 86_400_000;
    const later = scheduler(join(dir, 'missing.db'));
    later.start();
    await later.stop();
    expect(posts.at(-1)!.failed).toBe(true);
    expect(timers).toHaveLength(1);
  });

  it('a post that fails is logged, not thrown', async () => {
    await seed(1);
    const s = new ChatBackupScheduler({
      database: dbFile,
      dir: backups,
      now: () => clock,
      notify: () => {
        throw new Error('chat is read-only');
      },
    });
    await expect(s.run()).resolves.toBeUndefined();
    expect(console.error).toHaveBeenCalledWith(expect.stringContaining('[chat-backup] could not post: Nightly chat backup'), expect.anything());
  });
});

describe('chat backup retention', () => {
  const DAY = 86_400_000;
  const named = (at: number) => `chat-${new Date(at).toISOString().replace(/[-:]/g, '').replace(/\.\d+Z$/, 'Z')}.db`;

  it('keeps the newest backup of each of the last 7 days and of each of the last 4 weeks', () => {
    // Every night for 40 nights, the newest on Saturday 2026-10-17, plus a second copy that newest day.
    const backups = Array.from({ length: 40 }, (_, i) => NOW - i * DAY).map((at) => ({ name: named(at), at }));
    backups.push({ name: named(NOW - 3_600_000), at: NOW - 3_600_000 });
    const removed = new Set(retiredBackups(backups));
    const kept = backups.filter((b) => !removed.has(b.name)).map((b) => b.name).sort();
    expect(kept).toEqual([
      // The Sundays that close the three weeks before this one (weeks start on Monday).
      'chat-20260927T180000Z.db',
      'chat-20261004T180000Z.db',
      // The last 7 days, the newest copy of each.
      'chat-20261011T180000Z.db',
      'chat-20261012T180000Z.db',
      'chat-20261013T180000Z.db',
      'chat-20261014T180000Z.db',
      'chat-20261015T180000Z.db',
      'chat-20261016T180000Z.db',
      'chat-20261017T180000Z.db',
    ]);
    expect(removed.has(named(NOW - 3_600_000))).toBe(true);
    expect(retiredBackups([{ name: 'only', at: 1 }], { daily: 0, weekly: 0 })).toEqual([]);
  });

  it('prunes after a checked backup only, never beside a copy being written, and keeps the newest failed copy', async () => {
    await seed(1);
    const s = scheduler();
    for (let day = 0; day < 12; day++) {
      clock = NOW + day * DAY;
      await s.run();
    }
    const after12 = s.list().map((b) => b.name);
    // The last 7 days and the Sunday 2026-10-18 that closes the week before them.
    expect(after12).toHaveLength(8);
    expect(after12[0]).toBe(named(NOW + DAY));
    expect(after12.at(-1)).toBe(named(NOW + 11 * DAY));
    expect(posts.at(-1)!.text).toContain('1 older backup(s) removed by retention.');

    // A failed run removes nothing.
    clock = NOW + 12 * DAY;
    await scheduler(join(dir, 'missing.db')).run();
    expect(s.list().map((b) => b.name)).toEqual(after12);

    // A copy that another process may still be writing holds retention back.
    const partial = join(backups, `${named(NOW + 12 * DAY)}.partial`);
    writeFileSync(partial, '');
    utimesSync(partial, (NOW + 13 * DAY) / 1000, (NOW + 13 * DAY) / 1000);
    clock = NOW + 13 * DAY + 60_000;
    await s.run();
    expect(s.list()).toHaveLength(9);
    // An hour later it is left over, not being written: retention goes on.
    clock = NOW + 13 * DAY + 2 * 3_600_000;
    for (const old of ['20261025T000000Z', '20261026T000000Z']) writeFileSync(join(backups, `chat-${old}.db.failed`), '');
    await s.run();
    expect(s.list()).toHaveLength(8);
    expect(existsSync(partial)).toBe(true);
    expect(readdirSync(backups).filter((n) => n.endsWith('.failed'))).toEqual(['chat-20261026T000000Z.db.failed']);
  });

  it('removes nothing that existed before it was first seen, until the owner applies it to those too', async () => {
    await seed(1);
    // 48 copies from before retention, every half hour, and an old failed one.
    mkdirSync(backups, { recursive: true, mode: 0o700 });
    const before = Array.from({ length: 48 }, (_, i) => named(NOW - DAY - i * 1_800_000));
    for (const name of before) writeFileSync(join(backups, name), '');
    writeFileSync(join(backups, 'chat-20261001T000000Z.db.failed'), '');
    writeFileSync(join(backups, 'chat-20261002T000000Z.db.failed'), '');
    let older = false;
    const s = new ChatBackupScheduler({
      database: dbFile,
      dir: backups,
      now: () => clock,
      timeZone: () => ZONE,
      notify: (text, failed) => posts.push({ text, failed }),
      pruneOlder: () => older,
    });
    for (let day = 0; day < 3; day++) {
      clock = NOW + day * DAY;
      await s.run();
    }
    // Every copy from before is still there; the first-seen time is on disk.
    expect(s.list().map((b) => b.name)).toEqual([...before].reverse().concat([0, 1, 2].map((d) => named(NOW + d * DAY))));
    expect(existsSync(join(backups, 'chat-20261001T000000Z.db.failed'))).toBe(true);
    expect(statSync(join(dir, 'chat-backup-retention.json')).mode & 0o777).toBe(0o600);
    // A new scheduler (an office restart) keeps the time first seen.
    const again = scheduler();
    clock = NOW + 3 * DAY;
    await again.run();
    expect(again.list()).toHaveLength(52);
    // The owner's setting applies the same rule to the older copies.
    older = true;
    clock = NOW + 4 * DAY;
    await s.run();
    expect(s.list().length).toBeLessThan(10);
    expect(existsSync(join(backups, 'chat-20261001T000000Z.db.failed'))).toBe(false);
  });
});

describe('the record of when retention was first seen', () => {
  const DAY = 86_400_000;
  const named = (at: number) => `chat-${new Date(at).toISOString().replace(/[-:]/g, '').replace(/\.\d+Z$/, 'Z')}.db`;
  const prune = (s: ChatBackupScheduler, newest: string) =>
    (s as unknown as { prune(newest: string): number }).prune(newest);
  const record = () => join(dir, 'chat-backup-retention.json');
  const withClock = (now: () => number, pruneOlder?: () => boolean) =>
    new ChatBackupScheduler({
      database: dbFile,
      dir: backups,
      now,
      timeZone: () => ZONE,
      notify: (text, failed) => posts.push({ text, failed }),
      ...(pruneOlder ? { pruneOlder } : {}),
    });

  it('is taken after every copy there is when the clock is behind, so none of them is removed', () => {
    mkdirSync(backups, { recursive: true, mode: 0o700 });
    const existing = Array.from({ length: 30 }, (_, i) => named(NOW - i * DAY));
    for (const name of existing) writeFileSync(join(backups, name), '');
    // The first start with the clock a year behind.
    expect(prune(withClock(() => NOW - 400 * DAY), existing[0])).toBe(0);
    expect(readdirSync(backups)).toHaveLength(30);
    const since = JSON.parse(readFileSync(record(), 'utf8')).since;
    expect(since).toBe(NOW + 1000);
    expect(statSync(record()).mode & 0o777).toBe(0o600);
  });

  it('is written again when it was left empty or unreadable, and retention goes on for the copies made since', () => {
    mkdirSync(backups, { recursive: true, mode: 0o700 });
    writeFileSync(record(), '');
    const before = Array.from({ length: 10 }, (_, i) => named(NOW - i * DAY));
    for (const name of before) writeFileSync(join(backups, name), '');
    let clock = NOW + 1000;
    const s = withClock(() => clock);
    expect(prune(s, before[0])).toBe(0);
    expect(JSON.parse(readFileSync(record(), 'utf8')).since).toBe(NOW + 1000);
    // Thirty nightly copies made since: the rule applies to them, the ten from before are kept.
    const after = Array.from({ length: 30 }, (_, i) => named(NOW + (i + 1) * DAY));
    for (const name of after) writeFileSync(join(backups, name), '');
    clock = NOW + 31 * DAY;
    expect(prune(s, after.at(-1)!)).toBeGreaterThan(0);
    const left = readdirSync(backups);
    for (const name of before) expect(left).toContain(name);
    expect(left.filter((name) => after.includes(name)).length).toBeLessThan(30);
  });
});
