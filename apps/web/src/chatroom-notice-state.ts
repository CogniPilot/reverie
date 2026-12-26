/** Versioned notice data and the paired Office's source projection. */
import { createHash } from 'node:crypto';
import { resolve } from 'node:path';
import { ChatroomError, type ChatMessage } from './chatroom-store.js';
import { nativeOffice, type NativeChatNotices } from './owner-auth/native-module.js';

export interface NoticeSource {
  roomId: string;
  messageId: string;
  digest: string;
}
export interface NoticeRecipient {
  owner: string | null;
  kind: 'employee' | 'session';
  id: string;
}
export interface NoticeRecord {
  recipient: NoticeRecipient;
  source: NoticeSource;
  disposition: 'handled' | 'superseded' | 'stale';
  recordedAt: number;
  proof: { kind: 'exact-read'; receiptDigest: string };
  replacement?: NoticeSource;
}
export interface NoticeAttention {
  disposition: 'pending' | 'handled' | 'superseded' | 'stale';
  proof?: { kind: 'linked-reply'; reply: NoticeSource } | { kind: 'exact-read'; recordedAt: number };
  replacement?: NoticeSource;
}

/** Canonical JSON keys; delivery bookkeeping, votes, reactions and pinning are not source edits. */
function canonical(value: unknown): string {
  if (value === undefined) return 'null';
  if (value === null || typeof value !== 'object') return JSON.stringify(value);
  if (Array.isArray(value)) return '[' + value.map(canonical).join(',') + ']';
  return (
    '{' +
    Object.entries(value)
      .filter(([, v]) => v !== undefined)
      .sort(([a], [b]) => a.localeCompare(b))
      .map(([k, v]) => JSON.stringify(k) + ':' + canonical(v))
      .join(',') +
    '}'
  );
}

export function noticeDigest(message: ChatMessage): string {
  const { id, roomId, at, from, to, text, edited, deleted, replyTo, attachments, audioUrl, voice, spoken, poll } =
    message;
  return createHash('sha256')
    .update(
      canonical({
        version: 1,
        id,
        roomId,
        at,
        from,
        to,
        text,
        edited,
        deleted,
        replyTo,
        alsoAnswers: message.alsoAnswers,
        attachments,
        audioUrl,
        voice,
        spoken,
        poll: poll && {
          question: poll.question,
          options: poll.options,
          multi: poll.multi,
          closesAt: poll.closesAt,
          recommended: poll.recommended,
        },
      })
    )
    .digest('hex');
}

export class ChatroomNoticeState {
  private readonly journal: NativeChatNotices;

  constructor(file: string | undefined) {
    this.journal = new (nativeOffice().OfficeChatNotices)(file === undefined ? undefined : resolve(file));
  }

  get available(): boolean {
    return this.journal.available;
  }

  forSource(recipient: NoticeRecipient, roomId: string, messageId: string): NoticeRecord[] {
    return JSON.parse(this.journal.forSource(JSON.stringify(recipient), roomId, messageId)) as NoticeRecord[];
  }

  commit(input: NoticeRecord, validateCurrent: () => void): NoticeRecord {
    let refusal: { error: unknown } | undefined;
    try {
      const saved = this.journal.commit(JSON.stringify(input), () => {
        try {
          validateCurrent();
          return true;
        } catch (error) {
          refusal = { error };
          return false;
        }
      });
      return JSON.parse(saved) as NoticeRecord;
    } catch (error) {
      if (refusal) throw refusal.error;
      throw new ChatroomError(error instanceof Error ? error.message : 'Notice state is unavailable', 'UNAVAILABLE');
    }
  }
}
