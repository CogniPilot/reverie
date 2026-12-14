import { z } from 'zod';
import type { ChatMessage, ChatSender } from './chatroom-store.js';
import {
  nativeOffice, type OfficeChatCursor, type OfficeChatMessage, type OfficeChatSender, type OfficeHistoryFacts,
} from './owner-auth/native-module.js';

const access = z.enum(['read', 'hidden', 'join-first']);
const plan = z.union([
  z.strictObject({ kind: z.literal('recent'), limit: z.number() }),
  z.strictObject({ kind: z.literal('unread'), limit: z.number().int().positive().max(200) }),
  z.strictObject({ kind: z.enum(['exact-session-required', 'invalid-unread-limit']), limit: z.undefined().optional() }),
]);

export function chatRoomAccess(canSeeCompany: boolean, agent: boolean, joined: boolean, publicRoom: boolean) {
  return access.parse(nativeOffice().officeChatRoomAccess(canSeeCompany, agent, joined, publicRoom));
}

export function chatOwnerHistory(facts: OfficeHistoryFacts): boolean {
  return nativeOffice().officeChatOwnerHistory(facts);
}

export function chatReadPlan(unread: boolean, exactSession: boolean, sinceProvided: boolean, limit?: number) {
  return plan.parse(nativeOffice().officeChatReadPlan(unread, exactSession, sinceProvided, limit));
}

function select<T>(messages: readonly T[], indices: readonly number[]): T[] {
  return indices.map(index => {
    const message = messages[index];
    if (message === undefined) throw new Error('Native chat selection returned an unknown row');
    return message;
  });
}

export function recentMessages<T extends Pick<ChatMessage, 'at'>>(
  messages: readonly T[], since?: number, limit?: number
): T[] {
  return select(messages, nativeOffice().officeChatRecent(messages.map(message => message.at), since, limit));
}

type ReadableMessage = Pick<ChatMessage, 'id' | 'at' | 'from' | 'deleted'>;

function observeSender(sender: ChatSender): OfficeChatSender {
  const id = sender.kind === 'agent' ? sender.sessionId
    : sender.kind === 'user' || sender.kind === 'human' ? sender.humanId ?? undefined : undefined;
  return { kind: sender.kind, id };
}

function observeMessage(message: ReadableMessage): OfficeChatMessage {
  return { id: message.id, at: message.at, from: observeSender(message.from), deleted: Boolean(message.deleted) };
}

export function unreadMessagePage<T extends ReadableMessage>(
  messages: readonly T[], session: string, seen: OfficeChatCursor | undefined, limit?: number
): { messages: T[]; more: boolean } {
  const result = nativeOffice().officeChatUnread(messages.map(observeMessage), session, seen, limit);
  return { messages: select(messages, result.indices), more: result.more };
}

export function crossingMessages<T extends ReadableMessage>(
  messages: readonly T[], cursor: string, from: ChatSender, after?: number
): { count: number; latest: T[] } | undefined {
  const result = nativeOffice().officeChatCrossing(messages.map(observeMessage), cursor, observeSender(from), after);
  return result ? { count: result.count, latest: select(messages, result.latest) } : undefined;
}
