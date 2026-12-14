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
import { gunzipSync } from 'node:zlib';
import { join } from 'node:path';
import { nativeOffice, type NativeChatDatabase } from './owner-auth/native-module.js';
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

/**
 * A sync that wrote nothing to the database. `journaled`: its lines (all carrying one `txn`) did
 * reach the archive files, so a `void` line for that txn must follow.
 */
export class ChatDbSyncError extends ChatDbError {
  constructor(
    message: string,
    readonly changes: SyncChanges,
    readonly journaled: boolean,
    options?: { cause?: unknown }
  ) {
    super(message, options);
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

/** The lines that stand: those of voided txns (and the void lines) left out. */
export function standingLines(lines: readonly JournalLine[]): Array<Exclude<JournalLine, { kind: 'void' }>> {
  const voided = new Set(lines.flatMap((l) => (l.kind === 'void' ? [l.txn] : [])));
  return lines.filter((l): l is Exclude<JournalLine, { kind: 'void' }> => l.kind !== 'void' && !(l.txn && voided.has(l.txn)));
}

export interface SyncChanges {
  rooms: RoomRow[];
  messages: Array<{ room: ChatRoom; message: ChatMessage }>;
  deletedRooms: string[];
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
  at: number;
  data: string;
  index?: { text: string; sender: string };
}
interface StoredBatch {
  rooms: RoomRecord[];
  messages: MessageRecord[];
  deletedRooms: string[];
  txn?: string;
}
interface HistoryCursor { at: number; id: string }
type SearchCursor = HistoryCursor & { roomId: string };
export interface SearchPage {
  hits: Array<SearchCursor & { sender: string; text: string }>;
  next: SearchCursor | null;
}
interface NoticeBudget { rows: number; replyRows?: number; bytes: number }
interface Counts { rooms: number; messages: number }

function storedMessage(roomId: string, message: ChatMessage, data = JSON.stringify(message)): MessageRecord {
  return {
    roomId, id: message.id, at: message.at, data,
    index: message.deleted ? undefined : { text: message.text ?? '', sender: message.from?.name ?? '' },
  };
}

function roomView(row: StoredRoom): ChatRoom {
  return { ...(JSON.parse(row.data) as RoomRow), messages: row.messages.map(raw => JSON.parse(raw) as ChatMessage) };
}

export class ChatDb {
  /** Exact canonical JSON from the last committed room window, used to diff and restore it. */
  private readonly savedRooms = new Map<string, string>();
  private readonly savedMessages = new Map<string, Map<string, string>>();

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

  private commitBatch(batch: StoredBatch): void {
    this.request({ op: 'commit', batch });
  }

  seedArchive(rooms: Iterable<RoomRow>, messages: ReadonlyMap<string, Map<string, ChatMessage>>): void {
    const batch: StoredBatch = { rooms: [], messages: [], deletedRooms: [] };
    for (const room of rooms) batch.rooms.push({ id: room.id, data: JSON.stringify(room) });
    for (const [roomId, byId] of messages) {
      for (const message of [...byId.values()].sort((a, b) => a.at - b.at)) {
        batch.messages.push(storedMessage(roomId, message));
      }
    }
    this.request({ op: 'seed', batch });
  }

  searchMessages(rooms: string[], query: string, before?: SearchCursor): SearchPage {
    return this.request({ op: 'search', rooms, query: Buffer.from(query).toString('utf8'), before });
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

  committedTxns(ids: Iterable<string>): Set<string> {
    return new Set(this.request<string[]>({ op: 'receipts', ids: [...ids] }));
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
    const rooms = this.request<StoredRoom[]>({ op: 'rooms', limit: window }).map(roomView);
    for (const room of rooms) {
      this.savedRooms.set(room.id, JSON.stringify(roomRow(room)));
      this.savedMessages.set(room.id, new Map(room.messages.map(message => [message.id, JSON.stringify(message)])));
    }
    return rooms;
  }

  /**
   * Write what changed in `rooms` since the last sync, in one transaction; `journal` (the archive's
   * second copy) sees the changes first, and if it throws nothing is written. Once committed, each
   * room's messages past `window` leave memory (they stay in the database). With `touched`, only those
   * rooms are compared (a full compare stringifies every message held); removed rooms are always found.
   * `txn` (the id on the journaled lines) is recorded in the same transaction, so after a crash or a
   * failed void the archive's txns can be checked against what was committed. Returns the changes.
   */
  sync(rooms: readonly ChatRoom[], window: number, journal?: (changes: SyncChanges) => void, touched?: ReadonlySet<string>, txn?: string): SyncChanges {
    const changes: SyncChanges = { rooms: [], messages: [], deletedRooms: [] };
    const roomJson = new Map<string, string>();
    const messageJson: string[] = [];
    const live = new Set<string>();
    for (const room of rooms) {
      live.add(room.id);
      if (touched && !touched.has(room.id)) continue;
      const row = roomRow(room);
      const json = JSON.stringify(row);
      if (this.savedRooms.get(room.id) !== json) {
        changes.rooms.push(row);
        roomJson.set(room.id, json);
      }
      const saved = this.savedMessages.get(room.id);
      for (const message of room.messages) {
        const json = JSON.stringify(message);
        if (saved?.get(message.id) !== json) {
          changes.messages.push({ room, message });
          messageJson.push(json);
        }
      }
    }
    for (const id of this.savedRooms.keys()) if (!live.has(id)) changes.deletedRooms.push(id);

    if (changes.rooms.length || changes.messages.length || changes.deletedRooms.length) {
      try {
        journal?.(changes);
      } catch (err) {
        throw new ChatDbSyncError(`chat archive append failed: ${(err as Error).message}`, changes, false, { cause: err });
      }
      try {
        this.commitBatch({
          rooms: [...roomJson].map(([id, data]) => ({ id, data })),
          messages: changes.messages.map(({ room, message }, i) => storedMessage(room.id, message, messageJson[i])),
          deletedRooms: changes.deletedRooms,
          txn,
        });
      } catch (err) {
        throw new ChatDbSyncError(`chat database commit failed: ${(err as Error).message}`, changes, true, { cause: err });
      }
      for (const [id, json] of roomJson) this.savedRooms.set(id, json);
      changes.messages.forEach(({ room, message }, i) => {
        let saved = this.savedMessages.get(room.id);
        if (!saved) this.savedMessages.set(room.id, (saved = new Map()));
        saved.set(message.id, messageJson[i]);
      });
      for (const id of changes.deletedRooms) {
        this.savedRooms.delete(id);
        this.savedMessages.delete(id);
      }
    }

    for (const room of rooms) {
      if (touched && !touched.has(room.id)) continue;
      const over = room.messages.length - window;
      if (over <= 0) continue;
      const saved = this.savedMessages.get(room.id);
      for (const message of room.messages.splice(0, over)) saved?.delete(message.id);
    }
    return changes;
  }

  /** The rooms as last committed, each with the messages memory held then: what memory goes back to when a sync fails. */
  committed(): ChatRoom[] {
    return [...this.savedRooms].map(([id, json]) => {
      const messages = [...(this.savedMessages.get(id)?.values() ?? [])].map((m) => JSON.parse(m) as ChatMessage);
      messages.sort((a, b) => a.at - b.at || (a.id < b.id ? -1 : a.id > b.id ? 1 : 0));
      return { ...(JSON.parse(json) as RoomRow), messages } as ChatRoom;
    });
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

const ARCHIVE_FILE = /^\d{4}-W\d{2}\.jsonl(\.gz)?$/;

/**
 * Every line of the archive files, in the order the changes happened (archivedAt, then file order);
 * unreadable lines are counted, not fatal. `plainOnly`: only the weeks not yet gzipped.
 */
export function readArchive(dir: string, opts: { plainOnly?: boolean } = {}): { lines: JournalLine[]; torn: number } {
  let names: string[];
  try {
    names = fs.readdirSync(dir).filter((n) => ARCHIVE_FILE.test(n) && !(opts.plainOnly && n.endsWith('.gz'))).sort();
  } catch (err) {
    if ((err as NodeJS.ErrnoException).code === 'ENOENT') return { lines: [], torn: 0 };
    throw err;
  }
  const lines: JournalLine[] = [];
  let torn = 0;
  for (const name of names) {
    const raw = fs.readFileSync(join(dir, name));
    const text = (name.endsWith('.gz') ? gunzipSync(raw) : raw).toString('utf-8');
    for (const line of text.split('\n')) {
      if (!line.trim()) continue;
      try {
        const entry = JSON.parse(line) as JournalLine;
        if (typeof entry?.archivedAt !== 'number') throw new Error('not an archive line');
        if (entry.kind === 'void') {
          if (typeof entry.txn !== 'string') throw new Error('no txn');
          lines.push(entry);
          continue;
        }
        if (typeof entry.roomId !== 'string') throw new Error('not an archive line');
        if ((entry.kind === undefined || entry.kind === 'message') && typeof entry.message?.id !== 'string') throw new Error('no message');
        if (entry.kind === 'room' && typeof entry.data?.id !== 'string') throw new Error('no room');
        lines.push(entry);
      } catch {
        torn++;
      }
    }
  }
  // Stable: lines written at the same moment keep their file order.
  lines.sort((a, b) => a.archivedAt - b.archivedAt);
  return { lines, torn };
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
  const problems: string[] = [];
  let rooms: ChatRoom[] = [];
  let raw: string | undefined;
  try {
    raw = fs.readFileSync(opts.json, 'utf-8');
  } catch (err) {
    if ((err as NodeJS.ErrnoException).code !== 'ENOENT') throw err;
  }
  if (raw !== undefined) {
    const parsed = JSON.parse(raw) as unknown;
    if (!Array.isArray(parsed)) throw new ChatDbError(`${opts.json} is not a list of rooms`);
    rooms = parsed as ChatRoom[];
    for (const r of rooms) {
      if (!r || typeof r.id !== 'string' || !Array.isArray(r.members) || !Array.isArray(r.messages)) {
        throw new ChatDbError(`${opts.json} holds a room this importer does not understand: ${JSON.stringify(r).slice(0, 120)}`);
      }
    }
  }
  if (fs.existsSync(opts.dbFile)) throw new ChatDbError(`${opts.dbFile} already exists`);

  const { lines, torn } = readArchive(opts.archiveDir);
  // What must end up in the database, per room: archive copies first, then the file's (newer) ones.
  const expected = new Map<string, Map<string, ChatMessage>>();
  const put = (roomId: string, m: ChatMessage) => {
    let byId = expected.get(roomId);
    if (!byId) expected.set(roomId, (byId = new Map()));
    byId.set(m.id, m);
  };
  const archiveCount = new Map<string, Set<string>>();
  for (const line of standingLines(lines)) {
    if (line.kind !== undefined && line.kind !== 'message') continue;
    put(line.roomId, line.message);
    let ids = archiveCount.get(line.roomId);
    if (!ids) archiveCount.set(line.roomId, (ids = new Set()));
    ids.add(line.message.id);
  }
  for (const room of rooms) for (const m of room.messages) put(room.id, m);

  const db = ChatDb.open(opts.dbFile);
  try {
    db.seedArchive(rooms.map(roomRow), expected);

    // Read back and compare.
    const { rooms: dbRooms, messages: dbMessages } = db.contents();
    const report: ImportRoomReport[] = [];
    const dbIdsByRoom = new Map<string, string[]>();
    for (const key of dbMessages.keys()) {
      const cut = key.indexOf('/');
      const roomId = key.slice(0, cut);
      let list = dbIdsByRoom.get(roomId);
      if (!list) dbIdsByRoom.set(roomId, (list = []));
      list.push(key.slice(cut + 1));
    }
    for (const room of rooms) {
      const want = [...(expected.get(room.id)?.keys() ?? [])].sort();
      const got = (dbIdsByRoom.get(room.id) ?? []).sort();
      const sameRoom = dbRooms.get(room.id) === JSON.stringify(roomRow(room));
      const sameIds = want.length === got.length && want.every((id, i) => id === got[i]);
      const fileIds = new Set(room.messages.map((m) => m.id));
      if (fileIds.size !== room.messages.length) problems.push(`room ${room.id} (${room.name}): chatrooms.json repeats a message id`);
      if (!sameRoom) problems.push(`room ${room.id} (${room.name}): room row differs from chatrooms.json`);
      if (!sameIds) problems.push(`room ${room.id} (${room.name}): ${got.length} message ids in the database, ${want.length} expected`);
      report.push({
        id: room.id,
        name: room.name,
        members: room.members.length,
        json: room.messages.length,
        archive: archiveCount.get(room.id)?.size ?? 0,
        db: got.length,
        ok: sameRoom && sameIds && fileIds.size === room.messages.length,
      });
    }
    if (dbRooms.size !== rooms.length) problems.push(`${dbRooms.size} rooms in the database, ${rooms.length} in chatrooms.json`);
    const roomIds = new Set(rooms.map((r) => r.id));
    let orphanMessages = 0;
    for (const [roomId, byId] of expected) {
      if (roomIds.has(roomId)) continue;
      orphanMessages += byId.size;
      if ((dbIdsByRoom.get(roomId)?.length ?? 0) !== byId.size) problems.push(`archived messages of removed room ${roomId}: not all imported`);
    }
    const totals = db.counts();
    const expectedTotal = [...expected.values()].reduce((n, byId) => n + byId.size, 0);
    if (totals.messages !== expectedTotal) problems.push(`${totals.messages} messages in the database, ${expectedTotal} expected`);
    return { ok: problems.length === 0, problems, rooms: report, orphanMessages, tornLines: torn, totals };
  } finally {
    db.close();
  }
}

/**
 * A database rebuilt from the archive files alone (the second record): rooms and messages replayed in
 * order, the last copy of each winning. Written to `dbFile` (must not exist).
 */
export function rebuildFromArchive(archiveDir: string, dbFile: string): { rooms: number; messages: number; tornLines: number } {
  if (fs.existsSync(dbFile)) throw new ChatDbError(`${dbFile} already exists`);
  const { lines, torn } = readArchive(archiveDir);
  const rooms = new Map<string, RoomRow>();
  const messages = new Map<string, Map<string, ChatMessage>>();
  for (const line of standingLines(lines)) {
    if (line.kind === 'room') rooms.set(line.roomId, line.data);
    else if (line.kind === 'room-deleted') rooms.delete(line.roomId);
    else {
      let byId = messages.get(line.roomId);
      if (!byId) messages.set(line.roomId, (byId = new Map()));
      byId.set(line.message.id, line.message);
    }
  }
  const db = ChatDb.open(dbFile);
  try {
    db.seedArchive(rooms.values(), messages);
    return { ...db.counts(), tornLines: torn };
  } finally {
    db.close();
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
