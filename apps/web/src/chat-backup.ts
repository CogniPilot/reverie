/**
 * @fileoverview The nightly chat backup, run inside the console process: at 03:30 in the company zone
 * the live chat.db is copied with SQLite's online backup to `chat-backups/chat-<UTC stamp>.db` (dir
 * 0700, files 0600) and checked (it opens, passes the integrity check, holds every message the source
 * held). On start, if the newest backup is more than a day old (or there is none), one catch-up run
 * goes first. Each run posts the result (or the failure) to the coordination room.
 *
 * Retention (`retiredBackups`): after a backup was written and checked, the newest backup of each of
 * the last 7 days that have one and of each of the last 4 weeks that have one are kept, and older
 * copies are removed, so the folder no longer grows without bound on a full disk. Nothing is removed
 * after a failed run, the newest checked backup is never removed, and nothing is removed while another
 * copy may still be being written (a `.partial` file younger than an hour). Of the copies that failed
 * their check (`.failed`) only the newest is kept.
 *
 * Retention removes only copies made since it was first seen (`chat-backup-retention.json` beside the backup folder,
 * written once), so the copies that existed before it are kept until the owner applies it to them as well (company setting
 * `chatBackupPruneOlder`). A record that cannot be read removes nothing.
 */

import fs from 'node:fs';
import { dirname, join } from 'node:path';
import { backupChatDb } from './chat-db.js';

const DAY_MS = 86_400_000;
const NAME = /^chat-(\d{4})(\d{2})(\d{2})T(\d{2})(\d{2})(\d{2})Z\.db$/;
const FAILED = /^chat-\d{8}T\d{6}Z\.db\.failed$/;
const PARTIAL = /^chat-\d{8}T\d{6}Z\.db\.partial$/;
/** A `.partial` file younger than this may still be written by another process; nothing is removed beside it. */
const PARTIAL_IN_USE_MS = 3_600_000;
/** When retention was first seen, beside the backup folder: copies made before it are the owner's to have removed. */
const SINCE_FILE = 'chat-backup-retention.json';

/** The first-seen time in the record, or undefined when it is missing, empty or not one. */
function readSince(file: string): number | undefined {
  try {
    const parsed: unknown = JSON.parse(fs.readFileSync(file, 'utf8'));
    const since = (parsed as { since?: unknown } | null)?.since;
    if (typeof since === 'number' && Number.isSafeInteger(since) && since >= 0) return since;
    console.error(`[chat-backup] ${SINCE_FILE} holds no time; it is written again`);
  } catch (err) {
    if ((err as NodeJS.ErrnoException).code !== 'ENOENT')
      console.error(`[chat-backup] ${SINCE_FILE} could not be read; it is written again:`, err);
  }
  return undefined;
}

/** Write a whole small file under a temporary name and rename it into place: a failed write leaves no part of it. */
function writeAtomically(file: string, body: string): void {
  const temporary = `${file}.${process.pid}.tmp`;
  const fd = fs.openSync(temporary, 'w', 0o600);
  try {
    fs.writeSync(fd, body);
    fs.fsyncSync(fd);
  } finally {
    fs.closeSync(fd);
  }
  fs.renameSync(temporary, file);
}

/** The time in a backup's or a failed copy's name. */
function stampedAt(name: string): number | undefined {
  const m = /^chat-(\d{4})(\d{2})(\d{2})T(\d{2})(\d{2})(\d{2})Z\.db/.exec(name);
  if (!m) return undefined;
  const [y, mo, d, h, mi, s] = m.slice(1).map(Number);
  return Date.UTC(y, mo - 1, d, h, mi, s);
}

/** How many backups retention keeps: the newest of each of the last `daily` days and `weekly` weeks that have one. */
export interface ChatBackupRetention {
  readonly daily: number;
  readonly weekly: number;
}
export const CHAT_BACKUP_RETENTION: ChatBackupRetention = { daily: 7, weekly: 4 };

/**
 * The backups retention removes, by name. Days and weeks are UTC (the stamp in the name); a week starts on
 * Monday. The newest backup is always kept, whatever the limits say.
 */
export function retiredBackups(
  backups: ReadonlyArray<{ name: string; at: number }>,
  keep: ChatBackupRetention = CHAT_BACKUP_RETENTION
): string[] {
  const newestFirst = [...backups].sort((a, b) => b.at - a.at);
  const kept = new Set<string>(newestFirst.slice(0, 1).map((b) => b.name));
  const keepNewestOf = (period: (at: number) => number, count: number) => {
    const seen = new Set<number>();
    for (const backup of newestFirst) {
      const key = period(backup.at);
      if (seen.has(key)) continue;
      if (seen.size >= count) break;
      seen.add(key);
      kept.add(backup.name);
    }
  };
  const day = (at: number) => Math.floor(at / DAY_MS);
  // 1970-01-01 was a Thursday: three days on, every week starts on a Monday.
  keepNewestOf(day, keep.daily);
  keepNewestOf((at) => Math.floor((day(at) + 3) / 7), keep.weekly);
  return newestFirst.filter((b) => !kept.has(b.name)).map((b) => b.name);
}

export interface ChatBackupDeps {
  database: string;
  dir: string;
  /** Defaults to `CHAT_BACKUP_RETENTION`. */
  retention?: ChatBackupRetention;
  /** The owner applies retention to the copies made before it was first seen as well. Absent means no. */
  pruneOlder?: () => boolean;
  now?: () => number;
  timeZone?: () => string | undefined;
  /** Post the nightly result; `failed` marks an alert. */
  notify: (text: string, failed: boolean) => void;
  setTimer?: (fn: () => void, ms: number) => { unref?: () => void };
  clearTimer?: (timer: unknown) => void;
}

/** The wall clock of `at` in `timeZone` (UTC when unset or unknown), as UTC fields. */
function wall(at: number, timeZone?: string): number {
  const parts = (zone: string) =>
    new Intl.DateTimeFormat('en-US', {
      timeZone: zone,
      hourCycle: 'h23',
      year: 'numeric',
      month: '2-digit',
      day: '2-digit',
      hour: '2-digit',
      minute: '2-digit',
      second: '2-digit',
    }).formatToParts(at);
  let p: Intl.DateTimeFormatPart[];
  try {
    p = parts(timeZone || 'UTC');
  } catch {
    p = parts('UTC');
  }
  const n = (t: string) => Number(p.find((x) => x.type === t)!.value);
  return Date.UTC(n('year'), n('month') - 1, n('day'), n('hour'), n('minute'), n('second'));
}

/** The first 03:30 in `timeZone` strictly after `now` (on a DST day without 03:30, the instant the clock shows past it). */
export function nextRunAt(now: number, timeZone?: string): number {
  const today = new Date(wall(now, timeZone));
  for (let days = 0; days < 3; days++) {
    const target = Date.UTC(today.getUTCFullYear(), today.getUTCMonth(), today.getUTCDate() + days, 3, 30);
    // Two passes settle the zone offset (it can differ either side of a DST change).
    let at = target - (wall(target, timeZone) - target);
    at = target - (wall(at, timeZone) - at);
    if (at > now) return at;
  }
  return now + DAY_MS;
}

function stamp(at: number): string {
  return new Date(at).toISOString().replace(/[-:]/g, '').replace(/\.\d+Z$/, 'Z');
}

function mb(bytes: number): string {
  return `${(bytes / 1_048_576).toFixed(1)} MB`;
}

export class ChatBackupScheduler {
  private timer: unknown;
  private running: Promise<void> | undefined;
  private stopped = false;

  constructor(private readonly deps: ChatBackupDeps) {}

  private now(): number {
    return this.deps.now?.() ?? Date.now();
  }

  /** Backups on disk, oldest first, with the time in their name. */
  list(): Array<{ name: string; at: number; bytes: number }> {
    let names: string[];
    try {
      names = fs.readdirSync(this.deps.dir);
    } catch (err) {
      if ((err as NodeJS.ErrnoException).code === 'ENOENT') return [];
      throw err;
    }
    return names
      .flatMap((name) => {
        const m = NAME.exec(name);
        if (!m) return [];
        const [y, mo, d, h, mi, s] = m.slice(1).map(Number);
        return [{ name, at: Date.UTC(y, mo - 1, d, h, mi, s), bytes: fs.statSync(join(this.deps.dir, name)).size }];
      })
      .sort((a, b) => a.at - b.at);
  }

  /** Start: one catch-up run if the newest backup is over a day old, then 03:30 each night. */
  start(): void {
    // Retention's first-seen time, taken before any copy of this run: everything already there is kept.
    if (fs.existsSync(dirname(this.deps.dir))) this.retentionSince();
    const newest = this.list().at(-1);
    if (!newest || this.now() - newest.at > DAY_MS) void this.run();
    this.schedule();
  }

  stop(): Promise<void> {
    this.stopped = true;
    if (this.timer !== undefined) (this.deps.clearTimer ?? clearTimeout)(this.timer as NodeJS.Timeout);
    this.timer = undefined;
    return this.running ?? Promise.resolve();
  }

  private schedule(): void {
    if (this.stopped) return;
    const at = nextRunAt(this.now(), this.deps.timeZone?.());
    const timer = (this.deps.setTimer ?? setTimeout)(() => {
      this.timer = undefined;
      void this.run().finally(() => this.schedule());
    }, Math.max(0, at - this.now()));
    timer.unref?.();
    this.timer = timer;
  }

  /** One backup now (a run already going is joined, not repeated). Never throws: a failure is posted. */
  run(): Promise<void> {
    this.running ??= this.once().finally(() => {
      this.running = undefined;
    });
    return this.running;
  }

  private async once(): Promise<void> {
    const name = `chat-${stamp(this.now())}.db`;
    try {
      fs.mkdirSync(this.deps.dir, { recursive: true, mode: 0o700 });
      fs.chmodSync(this.deps.dir, 0o700);
      // Taken before this copy exists, so the copy it is about to write is one made since.
      this.retentionSince();
      // Written under a name list() ignores, and given its real name only once checked; a failed copy
      // stays as .failed (nothing is deleted) and never counts as a backup.
      const partial = join(this.deps.dir, `${name}.partial`);
      let counts: { rooms: number; messages: number };
      try {
        counts = await backupChatDb(this.deps.database, partial);
      } catch (err) {
        if (fs.existsSync(partial)) fs.renameSync(partial, join(this.deps.dir, `${name}.failed`));
        throw err;
      }
      fs.renameSync(partial, join(this.deps.dir, name));
      const { rooms, messages } = counts;
      const removed = this.prune(name);
      const all = this.list();
      const size = all.find((b) => b.name === name)?.bytes ?? 0;
      const total = all.reduce((sum, b) => sum + b.bytes, 0);
      this.notify(
        `Nightly chat backup: ${name} (${rooms} rooms, ${messages} messages, ${mb(size)}), checked. ${all.length} backup(s) kept, ${mb(total)} in all.` +
          (removed ? ` ${removed} older backup(s) removed by retention.` : ''),
        false
      );
    } catch (err) {
      console.error('[chat-backup] nightly backup failed:', err);
      this.notify(
        `⚠️ Nightly chat backup FAILED (${name}): ${err instanceof Error ? err.message : String(err)}. Earlier backups are untouched; the next try is at 03:30 or the next console start.`,
        true
      );
    }
  }

  /**
   * Retention, right after `newest` was written and checked. Never throws: a copy that cannot be removed is
   * logged and tried again after the next backup. Returns how many backups were removed.
   */
  private prune(newest: string): number {
    try {
      const names = fs.readdirSync(this.deps.dir);
      const now = this.now();
      const writing = names.some((n) => {
        if (!PARTIAL.test(n)) return false;
        try {
          return now - fs.statSync(join(this.deps.dir, n)).mtimeMs < PARTIAL_IN_USE_MS;
        } catch {
          return false;
        }
      });
      if (writing) return 0;
      const backups = this.list();
      if (backups.at(-1)?.name !== newest) return 0;
      const since = this.retentionSince();
      if (since === undefined) return 0;
      const older = this.deps.pruneOlder?.() === true;
      const ours = (name: string) => older || (stampedAt(name) ?? 0) >= since;
      const failed = names.filter((n) => FAILED.test(n)).sort();
      const doomed = [
        ...retiredBackups(backups, this.deps.retention ?? CHAT_BACKUP_RETENTION),
        ...failed.slice(0, -1),
      ].filter(ours);
      let removed = 0;
      for (const name of doomed) {
        try {
          fs.unlinkSync(join(this.deps.dir, name));
          if (NAME.test(name)) removed++;
        } catch (err) {
          console.error(`[chat-backup] retention could not remove ${name}:`, err);
        }
      }
      return removed;
    } catch (err) {
      console.error('[chat-backup] retention skipped:', err);
      return 0;
    }
  }

  /**
   * When retention was first seen: read from the backup folder, or recorded there now when it is not there yet.
   * Undefined, and nothing removed, when the record cannot be read or written.
   */
  private retentionSince(): number | undefined {
    const file = join(dirname(this.deps.dir), SINCE_FILE);
    const read = readSince(file);
    if (read !== undefined) return read;
    // Missing, empty or unreadable: recorded (again) after every copy there is, whatever the clock says, so no copy
    // that exists now is ever taken for one made since.
    // Whole seconds, as the copies' names are, so a copy named in the same second counts as made since.
    const since = Math.max(Math.floor(this.now() / 1000) * 1000, this.newestCopyAt() + 1000);
    try {
      writeAtomically(file, JSON.stringify({ version: 1, since }) + '\n');
      return since;
    } catch (err) {
      console.error(`[chat-backup] ${SINCE_FILE} could not be written; retention removes nothing:`, err);
      return undefined;
    }
  }

  /** The time in the name of the newest copy in the backup folder, checked or failed; 0 when there is none. */
  private newestCopyAt(): number {
    let names: string[];
    try {
      names = fs.readdirSync(this.deps.dir);
    } catch {
      return 0;
    }
    return names.reduce((newest, name) => Math.max(newest, stampedAt(name) ?? 0), 0);
  }

  private notify(text: string, failed: boolean): void {
    try {
      this.deps.notify(text, failed);
    } catch (err) {
      console.error(`[chat-backup] could not post: ${text}`, err);
    }
  }
}
