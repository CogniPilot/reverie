/**
 * @fileoverview The mention feed behind `reverie agent chat mentions`: every message across the caller's rooms that
 * @-mentions it, addresses it by name, says @everyone, or (on request) uses hold wording, paged forward by a stable
 * (at, id) cursor. Nothing here expires: the feed reaches as far back as the room history kept on disk.
 *
 * The service hands in each visible room's messages after the cursor, already capped, and says which rooms hit
 * their cap. Reading the feed never moves a seen mark, acknowledges delivery or resolves attention.
 */
import { chatBackend } from './chatroom-native.js';
import { z } from 'zod';
import type { ChatMessage } from './chatroom-store.js';
import type { ChatHistorySource } from './chat-db.js';

export interface MentionCursor {
  at: number;
  id: string;
}

export type MentionReason = 'mention' | 'addressed' | 'everyone' | 'hold';

export interface MentionItem {
  roomId: string;
  room: string;
  messageId: string;
  at: number;
  from: string;
  fromKind: string;
  reasons: MentionReason[];
  /** Untrusted text: callers quote it before showing it. */
  excerpt: string;
}

export interface MentionRoomScan {
  id: string;
  name: string;
  /** Messages after the cursor, oldest first. */
  messages: ChatMessage[];
  /** At the scan cap, older messages are omitted for recent reads and newer ones for forward reads. */
  capped: boolean;
}

export interface MentionFeed {
  items: MentionItem[];
  /** Pass back as the next cursor; absent only when the feed returned nothing new. */
  next?: MentionCursor;
  /** False when more matching messages may follow `next` (the limit or a room's scan cap was reached). */
  complete: boolean;
  olderOmitted?: boolean;
}

const MENTION_EXCERPT = 240;
type MentionOptions = { cursor: MentionCursor; limit: number; holds: boolean; recent?: boolean };
type Observer = { sessionId: string; name: string };

const reasons = z.array(z.enum(['mention', 'addressed', 'everyone', 'hold'])).min(1).max(4);
const pageResult = z.object({
  complete: z.boolean(),
  olderOmitted: z.boolean().optional(),
  next: z.object({ at: z.number().int(), id: z.string() }).optional(),
});
const selection = pageResult.extend({
  hits: z.array(z.object({
    room: z.number().int().nonnegative(),
    row: z.number().int().nonnegative(),
    reasons,
  }).strict()).max(200),
}).strict();
const decodedText = z.union([z.string(), z.object({ utf16: z.string() }).strict()])
  .transform(value => typeof value === 'string' ? value : Buffer.from(value.utf16, 'base64').toString('utf16le'));
const historySelection = pageResult.extend({
  hits: z.array(z.object({
    room: z.number().int().nonnegative(), messageId: z.string(), at: z.number().int(),
    from: decodedText, fromKind: z.string(), excerpt: decodedText, reasons,
  }).strict()).max(200),
}).strict();

/** Unpaired UTF-16 surrogates in historical JavaScript strings cannot be decoded
 * as Rust strings. Preserve them explicitly while using plain JSON for normal text. */
function wireText(text: string) {
  return /[\uD800-\uDFFF]/u.test(text) ? { utf16: Buffer.from(text, 'utf16le').toString('base64') } : text;
}

function snapshot(rooms: MentionRoomScan[], sessionId: string) {
  return rooms.map(room => ({
    id: room.id,
    name: room.name,
    capped: room.capped,
    messages: room.messages.map(message => ({
      id: message.id,
      at: message.at,
      from: message.from.name,
      fromKind: message.from.kind,
      own: message.from.kind === 'agent' && message.from.sessionId === sessionId,
      deleted: !!message.deleted,
      addressed: Array.isArray(message.to) && message.to.includes(sessionId),
      text: message.text ?? '',
    })),
  }));
}

function windowFor(me: Observer, options: MentionOptions) {
  return {
    recent: options.recent ?? false, after: [options.cursor.at, options.cursor.id], limit: options.limit,
    name: wireText(me.name), holds: options.holds,
  };
}

function* records(rooms: ReturnType<typeof snapshot>, me: Observer, options: MentionOptions) {
  yield JSON.stringify(windowFor(me, options)) + '\n';
  for (const room of rooms) {
    yield JSON.stringify({ capped: room.capped, count: room.messages.length }) + '\n';
    for (const { id, at, own, deleted, addressed, text } of room.messages) {
      yield JSON.stringify({ id, at, own, deleted, addressed, text: own || deleted ? '' : wireText(text) }) + '\n';
    }
  }
}

export async function buildMentionFeed(rooms: MentionRoomScan[], me: Observer, options: MentionOptions): Promise<MentionFeed> {
  const visible = snapshot(rooms, me.sessionId);
  const response = await chatBackend(['--mention-page'], records(visible, me, options));
  const { hits, ...page } = selection.parse(JSON.parse(response));
  const items = hits.map(({ room: roomIndex, row, reasons }) => {
    const room = visible[roomIndex];
    const message = room?.messages[row];
    if (!message) throw new Error('Invalid mention page');
    return {
      roomId: room.id, room: room.name, messageId: message.id, at: message.at, from: message.from,
      fromKind: message.fromKind, reasons, excerpt: message.text.slice(0, MENTION_EXCERPT),
    };
  });
  return { items, ...page };
}

/** Query only the rooms the Office has authorized against its selected database. */
export async function readMentionHistory(
  database: ChatHistorySource, rooms: ReadonlyArray<{ id: string; name: string }>, me: Observer, options: MentionOptions,
): Promise<MentionFeed> {
  const response = await chatBackend(['--mention-history'], JSON.stringify({
    database, sessionId: me.sessionId, rooms: rooms.map(room => room.id), window: windowFor(me, options),
  }) + '\n', 512 * 1024);
  const { hits, ...page } = historySelection.parse(JSON.parse(response));
  const items = hits.map(({ room: index, ...hit }) => {
    const room = rooms[index];
    if (!room) throw new Error('Invalid mention history room');
    return { ...hit, roomId: room.id, room: room.name };
  });
  return { items, ...page };
}

/** `m1.<at>.<id>`: printable, and safe to pass back on a command line. */
export function encodeMentionCursor(cursor: MentionCursor): string {
  return `m1.${cursor.at}.${Buffer.from(cursor.id, 'utf8').toString('base64url')}`;
}

export function decodeMentionCursor(token: string): MentionCursor | undefined {
  const match = /^m1\.(\d{1,16})\.([A-Za-z0-9_-]{0,400})$/.exec(token);
  if (!match) return undefined;
  return { at: Number(match[1]), id: Buffer.from(match[2], 'base64url').toString('utf8') };
}
