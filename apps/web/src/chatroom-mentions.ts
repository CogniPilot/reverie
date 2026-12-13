/**
 * @fileoverview The mention feed behind `reverie agent chat mentions`: every message across the caller's rooms that
 * @-mentions it, addresses it by name, says @everyone, or (on request) uses hold wording, paged forward by a stable
 * (at, id) cursor. Nothing here expires: the feed reaches as far back as the room history kept on disk.
 *
 * The service hands in each visible room's messages after the cursor, already capped, and says which rooms hit
 * their cap. Reading the feed never moves a seen mark, acknowledges delivery or resolves attention.
 */
import { execFile } from 'node:child_process';
import { z } from 'zod';
import { textMentions, type ChatMessage } from './chatroom-store.js';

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

export const MENTION_EXCERPT = 240;

/** Hold wording, as reviewers use it. Broad on purpose: a coordinator would rather see a stray "hold" than miss one. */
const HOLD_WORDING = /\b(hold|holds|holding|blocker|blocked|do not merge|don't merge)\b|\bNO[- ]GO\b/i;

/** Why `message` is in the caller's feed, or an empty list when it is not. */
export function mentionReasons(
  message: ChatMessage,
  me: { sessionId: string; name: string },
  holds: boolean
): MentionReason[] {
  if (message.deleted || (message.from.kind === 'agent' && message.from.sessionId === me.sessionId)) return [];
  const reasons: MentionReason[] = [];
  if (me.name && textMentions(message.text, me.name)) reasons.push('mention');
  if (message.to !== 'all' && message.to.includes(me.sessionId)) reasons.push('addressed');
  if (textMentions(message.text, 'everyone')) reasons.push('everyone');
  if (holds && HOLD_WORDING.test(message.text ?? '')) reasons.push('hold');
  return reasons;
}

// Send only ordering keys to the Rust service, once per explicit read. Never forward
// office credentials, bodies or excerpts. The API still owns membership checks.
const selection = z.object({
  indices: z.array(z.number().int().nonnegative()).max(200),
  complete: z.boolean(),
  olderOmitted: z.boolean().optional(),
  next: z.object({ at: z.number().int(), id: z.string() }).optional(),
}).strict();

function selectPage(input: string): Promise<z.infer<typeof selection>> {
  return new Promise((resolve, reject) => {
    const child = execFile(process.env.REVERIE_MENTION_BACKEND ?? 'reverie-backend', ['--mention-page'],
      { timeout: 2000, maxBuffer: 64 * 1024, env: { PATH: process.env.PATH } }, (error, stdout) => {
        if (error) return reject(error);
        try { resolve(selection.parse(JSON.parse(stdout))); } catch (invalid) { reject(invalid); }
      });
    child.stdin?.on('error', reject);
    child.stdin?.end(input);
  });
}

export async function buildMentionFeed(
  rooms: MentionRoomScan[],
  me: { sessionId: string; name: string },
  options: { cursor: MentionCursor; limit: number; holds: boolean; recent?: boolean }
): Promise<MentionFeed> {
  const scans = rooms.flatMap(room => {
    const last = room.messages.at(-1);
    return last ? [[last.at, last.id, room.capped]] : [];
  });
  const matched: MentionItem[] = [];
  for (const room of rooms)
    for (const message of room.messages) {
      const reasons = mentionReasons(message, me, options.holds);
      if (!reasons.length) continue;
      matched.push({
        roomId: room.id,
        room: room.name,
        messageId: message.id,
        at: message.at,
        from: message.from.name,
        fromKind: message.from.kind,
        reasons,
        excerpt: (message.text ?? '').slice(0, MENTION_EXCERPT),
      });
    }
  const { indices, ...page } = await selectPage(JSON.stringify({
    recent: options.recent ?? false, after: [options.cursor.at, options.cursor.id], limit: options.limit,
    scans, hits: matched.map(item => [item.at, item.messageId]),
  }));
  const items = indices.map(index => {
    if (!matched[index]) throw new Error('Invalid mention page');
    return matched[index];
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
