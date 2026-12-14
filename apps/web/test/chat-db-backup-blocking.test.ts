/**
 * The nightly backup of chat.db must not freeze the office. It ran SQLite's full integrity check twice on the event
 * loop, on the live database and on the copy: 4.9 to 6.9 s with nothing else served, every night at 03:30 UTC. Both
 * checks now run on a native worker. Measured here on a synthetic database by the longest gap between ticks of a 5 ms
 * timer while the backup runs, against the time one check takes on the event loop.
 */
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { ChatDb, ChatDbError, backupChatDb, integrityCheckOffThread } from '../src/chat-db.js';

import { sqlite } from '../src/node-sqlite.js';

let dir: string;
beforeEach(() => {
  dir = mkdtempSync(join(tmpdir(), 'chat-db-blocking-'));
});
afterEach(() => {
  vi.restoreAllMocks();
  rmSync(dir, { recursive: true, force: true });
});

/** A chat database of `n` messages, written straight into its tables. */
function seed(file: string, n: number): void {
  ChatDb.open(file).close();
  const db = new (sqlite().DatabaseSync)(file);
  try {
    db.exec('BEGIN');
    db.prepare("INSERT INTO rooms(id, data) VALUES ('r', '{}')").run();
    const insert = db.prepare('INSERT INTO messages(room_id, id, at, data) VALUES (?, ?, ?, ?)');
    const body = 'x'.repeat(400);
    for (let i = 0; i < n; i++)
      insert.run(
        'r',
        `m${i}`,
        i,
        JSON.stringify({
          id: `m${i}`,
          from: { kind: i % 2 ? 'user' : 'agent', mark: 'owner_typed' },
          replyTo: i % 3 ? 'm1' : undefined,
          text: body + i,
        })
      );
    db.exec('COMMIT');
  } finally {
    db.close();
  }
}

/** The longest time the event loop was held while `work` ran, by a 5 ms timer. */
async function longestStall(work: () => Promise<unknown>): Promise<number> {
  let last = performance.now();
  let longest = 0;
  const timer = setInterval(() => {
    const now = performance.now();
    longest = Math.max(longest, now - last);
    last = now;
  }, 5);
  try {
    await work();
  } finally {
    clearInterval(timer);
  }
  return Math.max(longest, performance.now() - last);
}

describe('chat database backup and the event loop', () => {
  it('runs neither integrity check on the event loop, and holds it far shorter than one check takes there', async () => {
    const file = join(dir, 'chat.db');
    seed(file, 40_000);
    let started = performance.now();
    ChatDb.open(file).close();
    const onLoop = performance.now() - started;
    const checks: string[] = [];
    const prepare = sqlite().DatabaseSync.prototype.prepare;
    vi.spyOn(sqlite().DatabaseSync.prototype, 'prepare').mockImplementation(function (this: unknown, sql: string) {
      if (/integrity_check/i.test(sql)) checks.push(sql);
      return prepare.call(this, sql);
    });
    started = performance.now();
    const stall = await longestStall(() => backupChatDb(file, join(dir, 'copy.db')));
    const total = performance.now() - started;
    expect(checks).toEqual([]);
    // Before: the longest stall was at least one whole check (both checks ran on the loop, so it was most of `total`).
    expect(stall).toBeLessThan(onLoop / 2);
    expect(total).toBeGreaterThan(stall);
  }, 60_000);

  it('still refuses a backup source that fails its integrity check', async () => {
    const file = join(dir, 'chat.db');
    seed(file, 10);
    writeFileSync(join(dir, 'garbage.db'), 'not a database at all, just text '.repeat(200));
    await expect(backupChatDb(join(dir, 'garbage.db'), join(dir, 'copy.db'))).rejects.toBeInstanceOf(ChatDbError);
    expect(await integrityCheckOffThread(file)).toEqual([{ integrity_check: 'ok' }]);
  });
});
