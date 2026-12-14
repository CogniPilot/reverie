/**
 * Chatroom store: direct messages (two-participant rooms), per-kind limits, the
 * user's read cursor and unread counts, and loading rooms saved before these fields.
 */
import { describe, expect, it } from 'vitest';
import { mkdtempSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import {
  ChatroomStore,
  dmPeer,
  isDm,
  loadChatrooms,
  messageRecipients,
  normalizeIcon,
  saveChatrooms,
  unreadFor,
  type ChatRoom,
} from '../src/chatroom-store.js';

const A = '0000002d-0035-4000-8000-000000000046';
const B = '00000038-0043-4000-8000-00000000005f';
const C = '0000003e-004c-4000-8000-00000000006d';
const agent = (sessionId: string) => ({ kind: 'agent' as const, sessionId, name: sessionId.slice(0, 1) });
const user = { kind: 'user' as const, name: 'USER' };

describe('live room registry', () => {
  const savedRoom = (id: string, name: string): ChatRoom => ({
    id, name, createdAt: 1, userReadAt: 1, members: [], messages: [],
  });

  it('restores the committed fields without replacing live room references', () => {
    const live = { ...savedRoom('live', 'changed'), topic: 'uncommitted' };
    const removed = savedRoom('removed', 'removed');
    const survivor = savedRoom('survivor', 'survivor');
    const incoming = savedRoom('new', 'new');
    const store = new ChatroomStore([live, removed, survivor]);
    store.reset([incoming, survivor, savedRoom(live.id, 'committed')]);
    expect(store.get(live.id)).toBe(live);
    expect(live.name).toBe('committed');
    expect(Object.hasOwn(live, 'topic')).toBe(false);
    expect(store.get(removed.id)).toBeUndefined();
    expect(store.get(incoming.id)).toBe(incoming);
    expect(store.list()).toEqual([live, survivor, incoming]);
    expect(store.setOrder([incoming.id, live.id])[1]).toBe(live);
  });

  it('preserves distinct UTF-16 keys and isolates independent stores', () => {
    const first = savedRoom('\ud801', 'first');
    const second = savedRoom('\ud802', 'second');
    const store = new ChatroomStore([first, second]);
    const other = new ChatroomStore([savedRoom(first.id, 'other')]);
    expect(store.get(first.id)).toBe(first);
    expect(store.get(second.id)).toBe(second);
    expect(store.delete(first.id)).toBe(true);
    expect(store.delete(first.id)).toBe(false);
    expect(store.get(second.id)).toBe(second);
    expect(other.get(first.id)?.name).toBe('other');
    expect(store.create('a'.repeat(79) + '😀', undefined).name.charCodeAt(79)).toBe(0xd83d);
  });

  it('skips malformed persisted pairs while preserving reuse and directory order', () => {
    const malformed = {
      ...savedRoom('malformed', 'malformed'),
      kind: 'dm',
      dm: [false, 12],
    } as unknown as ChatRoom;
    const pair = { ...savedRoom('pair', 'pair'), kind: 'dm' as const, dm: [A, B] };
    const channel = savedRoom('channel', 'channel');
    const store = new ChatroomStore([malformed, pair, channel]);
    const result = store.openDm([B, A], undefined);
    expect(result.created).toBe(false);
    expect(result.room).toBe(pair);
    expect(store.setOrder([malformed.id, pair.id, channel.id])).toEqual([channel]);
    expect(channel.position).toBe(1);
  });
});

describe('member transitions', () => {
  it('refuses invalid room updates before changing the current member or inserting a new one', () => {
    const store = new ChatroomStore();
    const room = store.create('room', undefined, 0);
    const current = store.addMember(room.id, A, { voice: true, goal: 'original' }, 1).member;
    expect(() => store.addMember(room.id, B, { voice: true, postOnly: true }, 2)).toThrow(/post-only/);
    expect(room.members).toEqual([current]);
    expect(current.voice).toBe(true);
    expect(() => store.setStatus(room.id, A, { goal: 'changed', avatar: 'https://example.com/foreign' }, 2))
      .toThrow(/profile image/);
    expect(current).toMatchObject({ goal: 'original', updatedAt: 1, voice: true });
    const poller = store.addMember(room.id, B, { postOnly: true, pollingLead: true, voice: true, role: 'coordinator' }, 3);
    expect(store.get(room.id)?.members[0]).toBe(current);
    expect(current.voice).toBeUndefined();
    expect(store.coordinator(room.id)).toBe(poller.member);
    expect(poller.member).toMatchObject({ postOnly: true, voice: true, role: 'coordinator' });
  });

  it('accepts joined emoji and rejects control characters in the same profile validator', () => {
    expect(normalizeIcon(' \t👩‍💻🙂 \t')).toBe('👩‍💻🙂');
    expect(normalizeIcon('x\n')).toBeUndefined();
    expect(normalizeIcon('x\u202e')).toBeUndefined();
    expect(normalizeIcon('A\ud801')).toBe('A\ud801');
    expect(normalizeIcon('👩🏽‍🚀𭉒\u0b54')).toBeUndefined();
    const store = new ChatroomStore();
    const room = store.create('room', undefined, 0);
    const { member } = store.addMember(room.id, A, { icon: ' 👩‍💻 ' }, 1);
    expect(member.icon).toBe('👩‍💻');
    expect(store.setStatus(room.id, A, {
      icon: '', avatar: '/api/avatars/abc-123?v=7', goal: 'x'.repeat(499) + '😀',
      away: 'x'.repeat(499) + ' y',
    }, 2)).toBe(member);
    expect(member.icon).toBeUndefined();
    expect(member.avatar).toBe('/api/avatars/abc-123?v=7');
    expect(member.goal.charCodeAt(499)).toBe(0xd83d);
    expect(member.away).toBe('x'.repeat(499));
  });
});

describe('direct messages', () => {
  it('opens one DM per pair, in either order, with the sessions as members', () => {
    const store = new ChatroomStore();
    const { room, created } = store.openDm([B, A], undefined, { now: 10 });
    expect(created).toBe(true);
    expect(isDm(room)).toBe(true);
    expect(room.dm).toEqual([A, B]);
    expect(room.name).toBe('');
    expect(room.members.map((m) => m.sessionId)).toEqual([A, B]);
    expect(store.openDm([A, B], undefined, { now: 20 })).toEqual({ room, created: false });
    expect(store.findDm(B, A)).toBe(room);

    const withUser = store.openDm(['user', C], undefined).room;
    expect(withUser.dm).toEqual([C, 'user'].sort());
    expect(withUser.members.map((m) => m.sessionId)).toEqual([C]);
    expect(dmPeer(withUser, 'user')).toBe(C);
    expect(dmPeer(withUser, C)).toBe('user');
    expect(() => store.openDm([A, A], undefined)).toThrow(/two different/);
  });

  it('refuses a coordinator, a third member and a rename', () => {
    const store = new ChatroomStore();
    const { room } = store.openDm([A, B], undefined);
    expect(() => store.setCoordinator(room.id, A)).toThrow(/no coordinator/);
    expect(() => store.addMember(room.id, A, { role: 'coordinator' })).toThrow(/no coordinator/);
    expect(() => store.addMember(room.id, C)).toThrow(/stays between those two/);
    expect(() => store.rename(room.id, 'x')).toThrow(/cannot be renamed/);
    expect(() => store.place(room.id, { category: 'x' })).toThrow(/no workspace/);
    expect(() => store.archive(room.id, true)).toThrow(/cannot be archived/);
    // A participant can still update its own synopsis or voice flag there.
    expect(store.addMember(room.id, A, { voice: true }).added).toBe(false);
    expect(store.setCoordinator(room.id, null)).toBeUndefined();
  });

  it('delivers to the other participant and stops once one has left', () => {
    const store = new ChatroomStore();
    const { room } = store.openDm([A, B], undefined);
    const m = store.post(room.id, agent(A), 'hi');
    expect(messageRecipients(room, m)).toEqual([B]);
    expect(() => store.post(room.id, agent(C), 'intruding')).toThrow(/Only its participants/);
    // The user reads and may post into any DM.
    expect(messageRecipients(room, store.post(room.id, user, 'both of you'))).toEqual([A, B]);
    store.removeMember(room.id, B);
    expect(() => store.post(room.id, agent(A), 'anyone?')).toThrow(/has left/);
    expect(store.post(room.id, { kind: 'system', name: 'SYSTEM' }, 'B left').text).toBe('B left');
  });

  it('counts rooms and DMs against their own limits', () => {
    const store = new ChatroomStore();
    for (let i = 0; i < 50; i++) store.create(`r${i}`, undefined);
    expect(() => store.create('one more', undefined)).toThrow('At most 50 chatrooms');
    expect(store.openDm([A, B], undefined).created).toBe(true);
    for (let i = 1; i < 200; i++) store.openDm(['user', `s-${i}`], undefined);
    expect(() => store.openDm(['user', 's-extra'], undefined)).toThrow('At most 200 direct messages');
    expect(store.openDm([B, A], undefined).created).toBe(false);
  });

  it('compares complete participant IDs and gives duplicate persisted pairs to the oldest room', () => {
    const store = new ChatroomStore();
    const pair = store.openDm(['a|b', 'c'], 'owner-1', { now: 20 }).room;
    const other = store.openDm(['a', 'b|c'], 'owner-2', { now: 20 }).room;
    expect(other.id).not.toBe(pair.id);
    const older = { ...pair, id: 'older-pair', createdAt: 10 };
    const copy = { ...pair, id: 'same-age-copy' };
    const reloaded = new ChatroomStore([copy, other, pair, older]);
    expect(reloaded.openDm(['c', 'a|b'], 'owner-1')).toEqual({ room: older, created: false });
    expect(new ChatroomStore([copy, pair]).findDm('a|b', 'c')).toBe(copy);
  });
});

describe('group direct messages', () => {
  it('starts a new group every time, takes participants, names and leaving', () => {
    const store = new ChatroomStore();
    const g1 = store.openDm(['user', A, B], undefined, { name: '  planning  ' }).room;
    const g2 = store.openDm([B, 'user', A], undefined).room;
    expect(g1.id).not.toBe(g2.id);
    expect(g1).toMatchObject({ kind: 'dm', dm: [A, B, 'user'].sort(), name: 'planning' });
    expect(g2.name).toBe('');
    expect(store.addMember(g1.id, C).added).toBe(true);
    expect(g1.dm).toEqual([A, B, C, 'user'].sort());
    expect(store.rename(g1.id, '').name).toBe('');
    // One leaves: the group goes on without them.
    store.removeMember(g1.id, A);
    expect(g1.dm).toEqual([B, C, 'user'].sort());
    expect(messageRecipients(g1, store.post(g1.id, agent(B), 'still here'))).toEqual([C]);
    expect(() => store.post(g1.id, agent(A), 'back?')).toThrow(/Only its participants/);
    expect(() => store.setCoordinator(g1.id, B)).toThrow(/no coordinator/);
  });

  it('caps a group at ten participants', () => {
    const store = new ChatroomStore();
    const ids = Array.from({ length: 10 }, (_, i) => `s-${i}`);
    const g = store.openDm(ids, undefined).room;
    expect(() => store.addMember(g.id, 'one-more')).toThrow(/at most/);
    expect(() => store.openDm([...ids, 'x'], undefined)).toThrow(/at most/);
  });
});

describe('workspaces, categories and archiving', () => {
  it('places rooms and archives them read-only', () => {
    const store = new ChatroomStore();
    const room = store.create('slam', undefined, 0, { workspace: 'rumoca', category: ' Working Groups ' });
    expect(room).toMatchObject({ workspace: 'rumoca', category: 'Working Groups' });
    store.place(room.id, { category: '' });
    expect(room.category).toBeUndefined();
    expect(room.workspace).toBe('rumoca');
    store.addMember(room.id, A);
    store.archive(room.id, true, 50);
    expect(room.archivedAt).toBe(50);
    expect(() => store.post(room.id, agent(A), 'hi')).toThrow(/archived/);
    expect(() => store.addMember(room.id, B)).toThrow(/archived/);
    expect(store.post(room.id, { kind: 'system', name: 'SYSTEM' }, 'archived').text).toBe('archived');
    store.archive(room.id, false);
    expect(room.archivedAt).toBeUndefined();
    expect(store.post(room.id, agent(A), 'hi again').text).toBe('hi again');
  });

  it('applies channel settings without changing live room or message references', () => {
    const store = new ChatroomStore();
    const room = store.create('name', undefined, 0);
    const dm = store.openDm([A, B, C], undefined, { name: 'plan' }).room;
    const message = store.post(room.id, user, 'hi');
    expect(store.edit(room.id, { name: 'a'.repeat(79) + '😀', topic: ' topic  ' })).toBe(room);
    expect(room.name.charCodeAt(79)).toBe(0xd83d);
    expect(room.topic).toBe('topic');
    expect(room.messages[0]).toBe(message);
    expect(() => store.edit(dm.id, { name: 'new plan', topic: 'no topic' })).toThrow('A direct message has no topic');
    expect(dm.name).toBe('plan');
    expect(store.setOrder([dm.id, room.id, room.id, 'unknown'])).toEqual([room]);
    expect(room.position).toBe(1);
    expect(dm.position).toBeUndefined();
  });
});

describe('read cursor and unread counts', () => {
  it('counts agent messages after the cursor; mentions are those for the user', () => {
    const store = new ChatroomStore();
    const room = store.create('Reverie', undefined, 0);
    store.addMember(room.id, A, {}, 0);
    store.post(room.id, agent(A), 'to all', 'all', 10);
    store.post(room.id, agent(A), 'to you', ['user'], 20);
    store.post(room.id, user, 'mine', 'all', 30);
    store.post(room.id, { kind: 'system', name: 'SYSTEM' }, 'joined', 'all', 40);
    expect(unreadFor(room)).toEqual({ unread: 2, mentions: 1 });
    expect(store.markRead(room.id, 15)).toBe(15);
    expect(unreadFor(room)).toEqual({ unread: 1, mentions: 1 });
    expect(store.markRead(room.id, 5)).toBe(15); // never back
    expect(store.markRead(room.id, 100, 40)).toBe(40);
    expect(unreadFor(room)).toEqual({ unread: 0, mentions: 0 });
  });

  it('every agent message in a DM with the user is a mention; agent-to-agent DMs only bold', () => {
    const store = new ChatroomStore();
    const mine = store.openDm(['user', A], undefined, { now: 0 }).room;
    store.post(mine.id, agent(A), 'psst', 'all', 5);
    expect(unreadFor(mine)).toEqual({ unread: 1, mentions: 1 });
    const theirs = store.openDm([A, B], undefined, { now: 0 }).room;
    store.post(theirs.id, agent(A), 'between us', 'all', 5);
    expect(unreadFor(theirs)).toEqual({ unread: 1, mentions: 0 });
  });

  it('loads rooms saved before DMs and cursors, read up to their newest message', async () => {
    const legacy = {
      id: 'r1',
      name: 'Reverie',
      createdAt: 1,
      members: [],
      messages: [{ id: 'm', roomId: 'r1', at: 99, from: agent(A), to: ['user'], text: 'old' }],
    };
    const file = join(mkdtempSync(join(tmpdir(), 'chatroom-dm-')), 'chatrooms.json');
    await saveChatrooms(file, [legacy as unknown as ChatRoom]);
    const store = new ChatroomStore(await loadChatrooms(file));
    const room = store.require('r1');
    expect(isDm(room)).toBe(false);
    expect(room.userReadAt).toBe(99);
    expect(unreadFor(room)).toEqual({ unread: 0, mentions: 0 });

    // A DM round-trips through the file with its participants and cursor.
    const { room: dm } = store.openDm(['user', A], undefined, { now: 200 });
    await saveChatrooms(file, store.toJSON());
    const again = new ChatroomStore(await loadChatrooms(file)).require(dm.id);
    expect(again).toMatchObject({ kind: 'dm', dm: [A, 'user'].sort(), userReadAt: 200, name: '' });
  });
});
