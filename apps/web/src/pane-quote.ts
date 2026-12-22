/**
 * @fileoverview Quoting for text that reaches an agent's pane or terminal from somewhere else (a message body,
 * a name, a goal): it is written as one JSON string, so nothing inside it can close the quote, start a new line or
 * pass itself off as a speaker label. Characters that look like punctuation, are invisible or act as keystrokes
 * (DEL is Backspace in a terminal input box) are shown as `\uXXXX` escapes, astral ones as surrogate pairs. Used by
 * chat delivery, the briefings and `reverie agent chat read`.
 */

import { nativeOffice } from './owner-auth/native-module.js';

const ELLIPSIS = '\u2026';

/** Native JSON quoting with a limit counted in whole Unicode code points. */
export function quoteForPane(text: unknown, max = 2400): string {
  return nativeOffice().officePaneQuote(String(text ?? ''), max);
}

/** Message parts count Unicode code points, before quoting expands control characters. */
export const CHAT_MESSAGE_PART_CHARS = 2400;
export interface ChatBodyOptions {
  full?: boolean;
  part?: number;
}

/** Only stored UUIDs may appear unquoted in a suggested shell command. */
export function chatReadCommand(roomId?: string, messageId?: string, part?: number): string | undefined {
  const uuid = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;
  if (!roomId || !messageId || roomId.length !== 36 || messageId.length !== 36 || !uuid.test(roomId) || !uuid.test(messageId)) return undefined;
  if (part !== undefined && (!Number.isSafeInteger(part) || part < 1)) return undefined;
  return `reverie agent chat read --room ${roomId} --message ${messageId}${part === undefined ? '' : ` --part ${part}`}`;
}

/** A quoted body followed by Reverie's own continuation notice, outside the quote. */
export function quoteChatBody(text: string, roomId?: string, messageId?: string, options: ChatBodyOptions = {}): string {
  const chars = Array.from(text);
  if (options.part !== undefined) {
    const count = Math.max(1, Math.ceil(chars.length / CHAT_MESSAGE_PART_CHARS));
    if (!Number.isSafeInteger(options.part) || options.part < 1 || options.part > count)
      throw new RangeError(`--part must be between 1 and ${count}`);
    const start = (options.part - 1) * CHAT_MESSAGE_PART_CHARS;
    const next = options.part < count ? chatReadCommand(roomId, messageId, options.part + 1) : undefined;
    return `${quoteForPane(chars.slice(start, start + CHAT_MESSAGE_PART_CHARS).join(''), Infinity)} [part ${options.part} of ${count}${next ? `; next: ${next}` : ''}]`;
  }
  if (options.full || chars.length <= CHAT_MESSAGE_PART_CHARS) return quoteForPane(text, Infinity);
  const next = chatReadCommand(roomId, messageId, 2);
  return `${quoteForPane(text, CHAT_MESSAGE_PART_CHARS)} [${chars.length - CHAT_MESSAGE_PART_CHARS} characters omitted${next ? `; continue: ${next}` : ''}]`;
}

/** A fragment within `max` UTF-16 units, including quote closure; code points and JSON escapes stay whole. */
export function cutQuoted(fragment: string, max: number): string {
  if (fragment.length <= max) return fragment;
  const { end, quoted } = quotedCutPoint(fragment, max);
  return `${fragment.slice(0, end)}${quoted ? QUOTE_CLOSE : ''}`;
}

/** The ellipsis and quote that close a quoted string cut at `quotedCutPoint`; the next part reopens it with QUOTE_REOPEN. */
export const QUOTE_CLOSE = `${ELLIPSIS}"`;
export const QUOTE_REOPEN = `"${ELLIPSIS}`;

/**
 * Where `fragment` can be cut within `max` UTF-16 units, leaving room for QUOTE_CLOSE when the cut falls inside a quoted
 * string (`quoted`); code points and JSON escapes stay whole.
 */
export function quotedCutPoint(fragment: string, max: number): { end: number; quoted: boolean } {
  let end = 0;
  let quoted = false;
  while (end < fragment.length) {
    const c = fragment[end];
    let size = (fragment.codePointAt(end) ?? 0) > 0xffff ? 2 : 1;
    if (quoted && c === '\\') {
      size = fragment[end + 1] === 'u' ? 6 : 2;
      // Escaped astral characters are two \uXXXX sequences representing one code point.
      if (/^\\u[dD][89aAbB][0-9a-fA-F]{2}\\u[dD][c-fC-F][0-9a-fA-F]{2}/.test(fragment.slice(end, end + 12))) size = 12;
    }
    const nextQuoted: boolean = size === 1 && c === '"' ? !quoted : quoted;
    if (end + size + (nextQuoted ? 2 : 0) > max) break;
    end += size;
    quoted = nextQuoted;
  }
  return { end, quoted };
}
