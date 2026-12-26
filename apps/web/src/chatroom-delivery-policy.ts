/** Project the paired server's current room, message and pane observations for Rust. */
import { nativeOffice, type NativeDeliveryMessage, type NativeDeliverySeat } from './owner-auth/native-module.js';
import type { ChatMember, ChatMessage, ChatRoom } from './chatroom-store.js';
import type { AlertMode } from './employee-alert-mode.js';

type NameOf = (id: string) => string;
type Pane = Pick<NativeDeliverySeat, 'running' | 'paneAcceptsChat' | 'pollsChat'>;

export function deliveryMessage(message: ChatMessage, original?: ChatMessage): NativeDeliveryMessage {
  return {
    kind: message.from.kind,
    sessionId: message.from.kind === 'agent' ? message.from.sessionId : undefined,
    ownerMark: message.from.kind === 'user' ? message.from.mark : undefined,
    to: message.to === 'all' ? undefined : message.to,
    text: message.text ?? '',
    replyAuthor: original?.from.kind === 'agent' ? original.from.sessionId : undefined,
    deleted: Boolean(message.deleted),
    poll: Boolean(message.poll),
  };
}

function seat(member: ChatMember, nameOf: NameOf, pane?: Pane): NativeDeliverySeat {
  return {
    id: member.sessionId, name: nameOf(member.sessionId), coordinator: member.role === 'coordinator',
    mentionsOnly: member.notify === 'mentions', voice: Boolean(member.voice), postOnly: Boolean(member.postOnly),
    running: pane?.running ?? false, paneAcceptsChat: pane?.paneAcceptsChat ?? false, pollsChat: pane?.pollsChat ?? false,
  };
}

function context(room: ChatRoom, message: ChatMessage, visible = false): ChatMessage | undefined {
  return message.replyTo ? room.messages.find(item => item.id === message.replyTo && (!visible || !item.deleted)) : undefined;
}

export function isDm(room: ChatRoom): room is ChatRoom & { kind: 'dm'; dm: string[] } {
  return room.kind === 'dm' && Array.isArray(room.dm) && room.dm.length >= 2;
}

export function wakesByMention(room: ChatRoom, env: Record<string, string | undefined> = process.env): boolean {
  const office = env.REVERIE_CHAT_WAKE;
  return nativeOffice().officeChatWakesByMention(
    room.wake === undefined ? undefined : room.wake === 'mentions',
    office === 'mentions' ? true : office === 'all' ? false : undefined,
  );
}

export function wakeRecipients(
  room: ChatRoom,
  message: ChatMessage,
  recipients: string[],
  nameOf: NameOf,
  env: Record<string, string | undefined> = process.env,
  deliverable: (id: string) => boolean = () => true,
): Set<string> {
  const selection = nativeOffice().officeChatWaking(
    room.members.map(member => seat(member, nameOf)), recipients,
    deliveryMessage(message, context(room, message)), isDm(room),
    wakesByMention(room, env), recipients.filter(deliverable),
  );
  return new Set(selection);
}

export function deliverySelection(
  room: ChatRoom, message: ChatMessage, nameOf: NameOf, paneOf: (id: string) => Pane, pollingPhones: boolean,
): { recipients: string[]; awake: Set<string> } {
  const selection = nativeOffice().officeChatDeliverySelect(
    room.members.map(member => seat(member, nameOf, paneOf(member.sessionId))),
    deliveryMessage(message, context(room, message)), isDm(room), wakesByMention(room), pollingPhones,
  );
  return { recipients: selection.recipients, awake: new Set(selection.awake) };
}

export function isAddressedVoiceTurn(room: ChatRoom, message: ChatMessage, sessionId: string, nameOf: NameOf): boolean {
  return nativeOffice().officeChatVoiceTurn(
    room.members.map(member => seat(member, nameOf)), deliveryMessage(message, context(room, message, true)), sessionId,
  );
}

export function phonePolicy(mode: AlertMode, room: ChatRoom | undefined, sessionId: string, nameOf: NameOf) {
  const office = nativeOffice();
  const name = mode === 'ring' ? '' : nameOf(sessionId);
  const unique = mode !== 'ring' && office.officeChatUniqueName(
    (room?.members ?? []).map(member => nameOf(member.sessionId)), name,
  );
  return (message: ChatMessage | undefined): { allows: boolean; forcesWake: boolean } => {
    return office.officeChatPhoneDecision(
      mode, message ? deliveryMessage(message) : undefined, sessionId, name, unique,
    );
  };
}
