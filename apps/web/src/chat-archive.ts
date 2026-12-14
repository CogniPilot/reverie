/** Coordinates the native weekly archive with the office's room and calendar views. */
import { nativeOffice, type NativeChatArchive, type NativeChatDatabase, type NativeChatWindow } from './owner-auth/native-module.js';
import type { ChatMessage, ChatRoom } from './chatroom-store.js';

const DAY_MS = 86_400_000;

export interface ArchiveEntry {
  roomId: string;
  room: string;
  archivedAt: number;
  message: ChatMessage;
}

/** `YYYY-MM-DD` of `at` in `timeZone` (UTC when unset or unknown). */
export function zoneDate(at: number, timeZone?: string): string {
  const format = (zone: string) =>
    new Intl.DateTimeFormat('en-CA', { timeZone: zone, year: 'numeric', month: '2-digit', day: '2-digit' }).format(at);
  try {
    return format(timeZone || 'UTC');
  } catch {
    return format('UTC');
  }
}

/** ISO week `YYYY-Www` of `at` in `timeZone` (weeks start Monday; week 1 holds the year's first Thursday). */
export function zoneWeek(at: number, timeZone?: string): string {
  const [y, m, d] = zoneDate(at, timeZone).split('-').map(Number);
  const day = Date.UTC(y, m - 1, d);
  const thursday = day + (3 - ((new Date(day).getUTCDay() + 6) % 7)) * DAY_MS;
  const year = new Date(thursday).getUTCFullYear();
  const week = 1 + Math.floor((thursday - Date.UTC(year, 0, 1)) / (7 * DAY_MS));
  return `${year}-W${String(week).padStart(2, '0')}`;
}

interface SweepReport {
  packed: string[];
  issues: Array<{ file: string; kind: 'alreadyPacked' | 'mismatch' | 'changed' }>;
  deferred: boolean;
}

export type ChatSyncResult =
  | { status: 'committed'; trimmed: Array<{ id: string; count: number }> }
  | { status: 'rejected' | 'held'; reason: string };

const issueText: Record<SweepReport['issues'][number]['kind'], (file: string) => string> = {
  alreadyPacked: (file) => `${file}.gz already exists; leaving ${file} as it is`,
  mismatch: (file) => `${file}.gz did not read back to the same bytes; leaving ${file} as it is`,
  changed: (file) => `${file} changed while it was being packed; leaving it as it is`,
};

export class ChatArchive {
  private archive: NativeChatArchive | undefined;
  private latestSweep: { day: string; done: Promise<string[]> } | undefined;
  private recovery: Promise<string[]> | undefined;

  constructor(readonly dir: string) {}

  private native(): NativeChatArchive {
    return this.archive ??= new (nativeOffice().OfficeChatArchive)(this.dir);
  }

  /** Archive the JSON room-store overflow before the caller drops it. */
  async append(batches: Array<{ room: ChatRoom; messages: ChatMessage[]; week: string }>, now: number, timeZone?: string): Promise<void> {
    const encoded = batches.map(({ room, messages, week }) => ({
      week,
      messages: messages.map(message => ({
        roomId: room.id,
        at: message.at,
        line: JSON.stringify({ roomId: room.id, room: room.name, archivedAt: now, message }),
      })),
    }));
    await this.native().appendLegacy(JSON.stringify(encoded));
    try {
      await this.sweep(now, timeZone);
    } catch (error) {
      console.warn('[chat-archive] gzip of ended weeks failed (kept as plain files):', error);
    }
  }

  /** Append the baseline for a newly imported database. */
  appendSync(week: string, lines: string[]): void {
    if (lines.length) this.native().append(week, lines);
  }

  commit(database: NativeChatDatabase, window: NativeChatWindow, at: number, defaultWeek: string): ChatSyncResult {
    return JSON.parse(database.commitJournaled(this.native(), window, at, defaultWeek)) as ChatSyncResult;
  }

  recover(database: NativeChatDatabase, week: string, at: number): Promise<string[]> {
    return this.recovery ??= database.recoverJournal(this.native(), week, at)
      .then((result) => JSON.parse(result) as string[])
      .finally(() => { this.recovery = undefined; });
  }

  sweep(now: number, timeZone?: string): Promise<string[]> {
    const day = zoneDate(now, timeZone);
    if (this.latestSweep?.day === day) {
      return this.latestSweep.done.then(() => [], () => this.sweep(now, timeZone));
    }
    const week = zoneWeek(now, timeZone);
    const run = (this.latestSweep?.done.catch(() => undefined) ?? Promise.resolve()).then(async () => {
      const result = JSON.parse(await this.native().sweep(day, week)) as SweepReport;
      for (const issue of result.issues) console.warn(`[chat-archive] ${issueText[issue.kind](issue.file)}`);
      if (result.deferred && this.latestSweep?.done === run) this.latestSweep = undefined;
      return result.packed;
    });
    this.latestSweep = { day, done: run };
    void run.catch(() => {
      if (this.latestSweep?.done === run) this.latestSweep = undefined;
    });
    return run;
  }

  async idle(): Promise<void> {
    await Promise.allSettled([this.latestSweep?.done, this.recovery]);
  }
}
