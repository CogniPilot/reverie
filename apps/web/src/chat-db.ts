/**
 * @fileoverview The chat database: every room (members and settings included) and every message, in
 * SQLite (`chat.db` next to chatrooms.json; WAL, synchronous=FULL, file mode 0600).
 *
 * The service keeps working on the in-memory store (chatroom-store.ts) with a recent window of each
 * room's messages; `sync()` writes what changed since the last sync in one transaction and returns
 * only once it is committed, so a change is on disk before the request that made it is answered.
 * Messages that leave the window stay in the database (nothing is deleted, not even the messages of a
 * deleted room). What changed is diffed against the JSON last written, so no mutation site needs to
 * know about the database.
 *
 * Tables: `rooms(id, data)` holds a room without its messages, `messages(room_id, id, at, data)` a
 * message as stored (poll, reactions, edits, the deleted flag and upload refs live in `data`), and
 * `messages_fts` the searchable text of every message that is not deleted (its rowid is the
 * message's rowid).
 *
 * The importer (first start, and the dry run) builds a database from chatrooms.json plus the weekly
 * archive files and checks it against them before anything switches.
 */

import fs from 'node:fs';
import type { ChatArchive, ChatSyncResult } from './chat-archive.js';
import { nativeOffice, type NativeChatDatabase, type NativeRoomRetirement } from './owner-auth/native-module.js';
import { shownMessage, type ChatMessage, type ChatRoom } from './chatroom-store.js';

export class ChatDbError extends Error {}

/**
 * The database itself was refused: it failed its integrity check, or it is of a newer schema than this build knows.
 * Opening the same file again gives the same answer, so a held chat tries again only once the file changed.
 */
export class ChatDbRefusal extends ChatDbError {}

/** Run SQLite integrity checks on the native worker pool. */
export async function integrityCheckOffThread(file: string): Promise<Array<{ integrity_check: string }>> {
  try {
    const rows = JSON.parse(await nativeOffice().officeChatDatabaseCheck(file)) as string[];
    return rows.map(integrity_check => ({ integrity_check }));
  } catch (error) {
    throw new ChatDbError((error as Error).message, { cause: error });
  }
}

/** The native coordinator could not accept the write. Held writes require reconciliation. */
export class ChatDbSyncError extends ChatDbError {
  constructor(message: string, readonly held: boolean) {
    super(message);
  }
}

/** A room row: the room without its messages. */
export type RoomRow = Omit<ChatRoom, 'messages'>;

/**
 * One line of the weekly archive files (chat-archive.ts): a message as it was at `archivedAt`, a room,
 * or a room's removal. Lines journaled by one database sync share a `txn`; a `void` line says that
 * sync's commit failed, so readers skip its lines (lines from before the database have no txn).
 */
export type JournalLine =
  | { kind?: 'message'; txn?: string; roomId: string; room: string; archivedAt: number; message: ChatMessage }
  | { kind: 'room'; txn?: string; roomId: string; archivedAt: number; data: RoomRow }
  | { kind: 'room-deleted'; txn?: string; roomId: string; archivedAt: number }
  | { kind: 'void'; txn: string; archivedAt: number };

interface JournalCommit {
  archive: ChatArchive;
  at: number;
  defaultWeek: string;
  weekFor(owner: string | undefined): string;
}

function roomRow(room: ChatRoom): RoomRow {
  const { messages: _messages, ...row } = room;
  return row;
}

export interface ChatHistorySource {
  readonly path: string;
  readonly device: string;
  readonly inode: string;
}

interface StoredRoom { data: string; messages: string[] }
interface RoomRecord { id: string; data: string }
interface MessageRecord {
  roomId: string;
  id: string;
  data: string;
}
interface HistoryCursor { at: number; id: string }
type SearchCursor = HistoryCursor & { roomId: string };
export interface SearchPage {
  hits: Array<SearchCursor & { sender: string; text: string }>;
  next: SearchCursor | null;
}
interface NoticeBudget { rows: number; replyRows?: number; bytes: number }
interface Counts { rooms: number; messages: number }

/** SQLite index text uses UTF-8. The stored JSON retains the original UTF-16. */
function sqliteText(value: string): string {
  return /[\uD800-\uDFFF]/u.test(value) ? Buffer.from(value).toString('utf8') : value;
}

function roomView(row: StoredRoom): ChatRoom {
  return { ...(JSON.parse(row.data) as RoomRow), messages: row.messages.map(raw => JSON.parse(raw) as ChatMessage) };
}

export class ChatDb {
  private constructor(private readonly storage: NativeChatDatabase, readonly history: ChatHistorySource) {}

  static open(file: string): ChatDb {
    let storage: NativeChatDatabase | undefined;
    try {
      storage = nativeOffice().OfficeChatDatabase.open(file);
      return new ChatDb(storage, JSON.parse(storage.dispatch('{"op":"source"}')) as ChatHistorySource);
    } catch (error) {
      storage?.close();
      const native = error as Error & { code?: string };
      if (native.code === 'InvalidArg') throw new ChatDbRefusal(native.message, { cause: error });
      throw new ChatDbError(`chat database ${file} could not be opened: ${native.message}`, { cause: error });
    }
  }

  close(): void {
    this.storage.close();
  }

  private request<T>(payload: { op: string; [field: string]: unknown }): T {
    try {
      return JSON.parse(this.storage.dispatch(JSON.stringify(payload))) as T;
    } catch (error) {
      throw new ChatDbError((error as Error).message, { cause: error });
    }
  }

  searchMessages(rooms: string[], query: string, before?: SearchCursor): SearchPage {
    return this.request({ op: 'search', rooms, query: sqliteText(query), before });
  }

  message(room: string, id: string): ChatMessage | null {
    const raw = this.request<string | null>({ op: 'message', room, id });
    return raw === null ? null : JSON.parse(raw) as ChatMessage | null;
  }

  historyWindow(room: string, id: string, bounds: { older: number; newer: number; include: boolean }):
    { messages: ChatMessage[]; olderMore: boolean; newerMore: boolean } | undefined {
    const value = this.request<{ messages: string[]; olderMore: boolean; newerMore: boolean } | null>(
      { op: 'window', room, id, ...bounds }
    );
    if (value === null) return undefined;
    return { ...value, messages: value.messages.map(raw => shownMessage(JSON.parse(raw) as ChatMessage)) };
  }

  async recoverJournal(archive: ChatArchive, week: string, at: number): Promise<string[]> {
    try {
      return await archive.recover(this.storage, week, at);
    } catch (error) {
      throw new ChatDbError((error as Error).message, { cause: error });
    }
  }

  historyCurrent(): boolean {
    return this.request({ op: 'current' });
  }

  noticeHistory(room: string, budget: NoticeBudget, before?: HistoryCursor):
    { messages: ChatMessage[]; replies: ChatMessage[]; complete: boolean; before?: HistoryCursor } {
    const page = this.request<{
      messages: string[]; replies: string[]; complete: boolean; before: HistoryCursor | null; budget: NoticeBudget;
    }>({ op: 'notices', room, budget, before });
    budget.rows = page.budget.rows;
    if (budget.replyRows !== undefined) budget.replyRows = page.budget.replyRows;
    budget.bytes = page.budget.bytes;
    return {
      messages: page.messages.map(raw => JSON.parse(raw) as ChatMessage),
      replies: page.replies.map(raw => JSON.parse(raw) as ChatMessage),
      complete: page.complete,
      ...(page.before ? { before: page.before } : {}),
    };
  }

  loadRooms(window: number): ChatRoom[] {
    return this.request<StoredRoom[]>({ op: 'load', limit: window }).map(roomView);
  }

  /**
   * Send the selected windows and the complete set of room IDs to the native store.
   * Apply its trimming result after the durable commit.
   */
  sync(
    rooms: readonly ChatRoom[],
    window: number,
    journal?: JournalCommit,
    touched?: ReadonlySet<string>,
    change?: { roomId: string; messages: readonly ChatMessage[] },
    retirement?: NativeRoomRetirement,
  ): boolean {
    const live = rooms.map(room => room.id);
    const selected = new Map<string, ChatRoom>();
    for (const room of rooms) {
      if (!touched || touched.has(room.id)) selected.set(room.id, room);
    }
    const weeks = new Map<string | undefined, string | undefined>([[undefined, journal?.defaultWeek]]);
    const input = {
      live,
      limit: window,
      selected: [...selected.values()].map(room => {
        const week = weeks.get(room.owner) ?? journal?.weekFor(room.owner);
        weeks.set(room.owner, week);
        const scoped = change?.roomId === room.id ? change : undefined;
        const messages = scoped?.messages ?? room.messages;
        return {
          id: room.id, data: JSON.stringify(roomRow(room)), week,
          visibleIds: scoped ? room.messages.map(message => message.id) : undefined,
          messageIds: messages.map(message => message.id),
          messageRows: Buffer.from(messages.map(message => JSON.stringify(message)).join('\n')),
        };
      }),
    };
    let result: ChatSyncResult;
    try {
      result = journal
        ? journal.archive.commit(this.storage, input, journal.at, journal.defaultWeek, retirement)
        : JSON.parse(this.storage.syncWindow(input)) as ChatSyncResult;
    } catch (error) {
      throw new ChatDbError((error as Error).message, { cause: error });
    }
    if (result.status !== 'committed') throw new ChatDbSyncError(result.reason, result.status === 'held');
    for (const { id, count } of result.trimmed) selected.get(id)!.messages.splice(0, count);
    return result.retirementPending ?? false;
  }

  recoverRetirement(archive: ChatArchive, file: string, week: string, at: number): string | undefined {
    return archive.recoverRetirement(this.storage, file, week, at);
  }

  /** The rooms as last committed, each with the messages memory held then: what memory goes back to when a sync fails. */
  committed(): ChatRoom[] {
    return this.request<StoredRoom[]>({ op: 'committed' }).map(roomView);
  }

  /** Every room with all of its messages, oldest first: the JSON shape of chatrooms.json (export, rollback). */
  exportRooms(): ChatRoom[] {
    return this.request<StoredRoom[]>({ op: 'rooms' }).map(roomView);
  }

  contents(): { rooms: Map<string, string>; messages: Map<string, string> } {
    const records = this.request<{ rooms: RoomRecord[]; messages: MessageRecord[] }>({ op: 'contents' });
    return {
      rooms: new Map(records.rooms.map(row => [row.id, row.data])),
      messages: new Map(records.messages.map(row => [`${row.roomId}/${row.id}`, row.data])),
    };
  }

  counts(): Counts {
    return this.request({ op: 'counts' });
  }

  journalMode(): string {
    return this.request({ op: 'journalMode' });
  }
}

// ─── Archive files ───────────────────────────────────────────────────────────

/**
 * Every line of the archive files, in the order the changes happened (archivedAt, then file order);
 * unreadable lines are counted, not fatal. `plainOnly`: only the weeks not yet gzipped.
 */
export function readArchive(dir: string, opts: { plainOnly?: boolean; standingOnly?: boolean } = {}): { lines: JournalLine[]; torn: number } {
  try {
    return JSON.parse(nativeOffice().officeChatJournalAudit(dir, opts.plainOnly ?? false, opts.standingOnly ?? false));
  } catch (error) {
    throw new ChatDbError((error as Error).message, { cause: error });
  }
}

// ─── Import (first start and the dry run) ────────────────────────────────────

export interface ImportRoomReport {
  id: string;
  name: string;
  members: number;
  /** Messages in chatrooms.json / in the archive files / in the new database. */
  json: number;
  archive: number;
  db: number;
  ok: boolean;
}

export interface ImportReport {
  ok: boolean;
  problems: string[];
  rooms: ImportRoomReport[];
  /** Archive messages whose room is gone: imported (nothing is dropped), shown in no room. */
  orphanMessages: number;
  tornLines: number;
  totals: { rooms: number; messages: number };
}

/**
 * Build a database at `dbFile` (must not exist) from chatrooms.json and the archive files, then check
 * it against them: the same rooms, each room's members and settings exactly, and each room's message
 * ids exactly (the archive's copies and the file's, a message in both counted once; the file's copy
 * wins, it is the newer). The database is left at `dbFile` either way; the caller switches only on `ok`.
 */
export function importLegacy(opts: { json: string; archiveDir: string; dbFile: string }): ImportReport {
  try {
    return JSON.parse(nativeOffice().officeChatDatabaseImport(opts.json, opts.archiveDir, opts.dbFile)) as ImportReport;
  } catch (error) {
    throw new ChatDbError((error as Error).message, { cause: error });
  }
}

/** Rebuild a new database from the journal, including the receipts for replayed transactions. */
export function rebuildFromArchive(archiveDir: string, dbFile: string): Counts & { tornLines: number } {
  try {
    return JSON.parse(nativeOffice().officeChatDatabaseRebuild(archiveDir, dbFile)) as Counts & { tornLines: number };
  } catch (error) {
    throw new ChatDbError((error as Error).message, { cause: error });
  }
}

/** Where two databases differ, as row keys (empty when the same rooms and messages are stored byte for byte). */
export function compareDbs(a: ChatDb, b: ChatDb): { rooms: string[]; messages: string[] } {
  const x = a.contents();
  const y = b.contents();
  const diff = (p: Map<string, string>, q: Map<string, string>) => {
    const out: string[] = [];
    for (const [k, v] of p) if (q.get(k) !== v) out.push(k);
    for (const k of q.keys()) if (!p.has(k)) out.push(k);
    return out;
  };
  return { rooms: diff(x.rooms, y.rooms), messages: diff(x.messages, y.messages) };
}

/**
 * A backup of the live database at `dest` (0600) with SQLite's online backup (never a file copy: a
 * copy taken mid-write can be torn), then checked: it opens, passes the integrity check, and holds
 * every room and at least every message the source held when the backup started.
 */
export async function backupChatDb(source: string, dest: string): Promise<Counts> {
  if (fs.existsSync(dest)) throw new ChatDbError(`${dest} already exists`);
  if (!fs.existsSync(source)) throw new ChatDbError(`no chat database at ${source}`);
  try {
    return JSON.parse(await nativeOffice().officeChatDatabaseBackup(source, dest)) as Counts;
  } catch (error) {
    throw new ChatDbError((error as Error).message, { cause: error });
  }
}
