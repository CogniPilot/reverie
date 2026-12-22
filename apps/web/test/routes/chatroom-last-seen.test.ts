import { trustedFixtureOwner } from '../helpers/trusted-owner-fixture.js';
/**
 * An agent's seen-marker per room: a line that was only typed into its pane does not count, a read through the API does,
 * and nobody else's read moves it.
 */
import { afterEach, beforeEach, describe, expect, it } from 'vitest';
import { mkdtempSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import type { FastifyInstance } from 'fastify';
import { createRouteTestHarness } from './_route-test-utils.js';
import { createMockSession, type MockRouteContext } from '../mocks/index.js';
import { ChatroomService } from '../../src/chatroom-service.js';
import { ChatFileStore } from '../../src/chatroom-files.js';
import { registerChatroomRoutes } from '../../src/web/routes/chatroom-routes.js';

const A = '0000002d-0035-4000-8000-000000000047';
const B = '00000038-0043-4000-8000-000000000060';
const C = '0000003e-004c-4000-8000-00000000006f';
const AS = (id: string) => ({ 'x-reverie-parent-session': id });

describe('what an agent has seen of a room', () => {
  let app: FastifyInstance;
  let ctx: MockRouteContext;
  let service: ChatroomService;
  let clock: number;

  beforeEach(async () => {
    clock = 1_000_000;
    const file = join(mkdtempSync(join(tmpdir(), 'chatroom-')), 'chatrooms.json');
    const harness = await createRouteTestHarness((fastify, c) => {
      service = new ChatroomService({ file, getSession: (id) => c.sessions.get(id), broadcast: () => {}, now: () => clock });
      registerChatroomRoutes(fastify, c, service, new ChatFileStore(mkdtempSync(join(tmpdir(), 'chatfiles-'))), trustedFixtureOwner);
    });
    app = harness.app;
    ctx = harness.ctx;
    for (const [id, name] of [[A, 'alpha'], [B, 'bravo'], [C, 'charlie']]) {
      const s = createMockSession(id);
      s.name = name;
      s.submitOutcome = 'none'; // This fixture deliberately models typed input without a submission receipt.
      ctx.sessions.set(id, s as never);
    }
    await service.init();
  });
  afterEach(async () => {
    await service.stop();
    await app.close();
  });

  it('pages unread oldest first even within a millisecond, for this member only', async () => {
    const res = await app.inject({ method: 'POST', url: '/api/chatrooms', payload: { name: 'Reverie', members: [{ sessionId: A }, { sessionId: B }] } });
    const room = res.json().data.id;
    const url = `/api/chatrooms/${room}`;
    for (const text of ['one', 'two']) await app.inject({ method: 'POST', url: url + '/messages', payload: { text } });
    const read = async () => (await app.inject({ method: 'GET', url: url + '/unread?limit=1', headers: AS(A) })).json().data;
    const first = await read();
    expect(first).toMatchObject({ previousCursor: null, messages: [{ text: 'one' }], more: true });
    expect(first.cursor.messageId).toBe(first.messages[0].id);
    const second = await read();
    expect(second).toMatchObject({ previousCursor: first.cursor, messages: [{ text: 'two' }], more: false });
    expect(await read()).toMatchObject({ cursor: second.cursor, messages: [] });
    expect(service.lastSeen(B, room)).toBeUndefined();
    expect((await app.inject({ method: 'GET', url: url + '/unread', headers: AS(C) })).statusCode).toBe(404);
    expect((await app.inject({ method: 'GET', url: url + '/unread' })).statusCode).toBe(403);
  });

  it('typed is not seen; an agent read moves only its own marker, to the newest message it got', async () => {
    const res = await app.inject({ method: 'POST', url: '/api/chatrooms', payload: { name: 'Reverie', members: [{ sessionId: A }, { sessionId: B }] } });
    const room = res.json().data.id as string;
    const ids: string[] = [];
    for (const text of ['first', 'second']) {
      clock += 1_000;
      const r = await app.inject({ method: 'POST', url: `/api/chatrooms/${room}/messages`, payload: { text } });
      ids.push(r.json().data.id ?? r.json().data.message?.id);
    }
    clock += 10_000;
    await service.delivery.flushAll(); // typed into A's and B's panes; the mock pane reports no outcome
    expect(service.lastSeen(A, room)).toBeUndefined();

    expect((await app.inject({ method: 'GET', url: `/api/chatrooms/${room}/messages`, headers: AS(A) })).statusCode).toBe(200);
    expect(service.lastSeen(A, room)?.messageId).toBe(ids[1]);
    expect(service.lastSeen(B, room)).toBeUndefined(); // A's read is not B's

    await app.inject({ method: 'GET', url: `/api/chatrooms/${room}/messages` }); // the owner's read marks no agent
    expect(service.lastSeen(B, room)).toBeUndefined();
    await app.inject({ method: 'GET', url: `/api/chatrooms/${room}/messages`, headers: AS(C) }); // not a member
    expect(service.lastSeen(C, room)).toBeUndefined();
  });

  it('a non-member cannot read a PUBLIC room here, so it never gets a marker there', async () => {
    const res = await app.inject({ method: 'POST', url: '/api/chatrooms', payload: { name: 'Open', members: [{ sessionId: A }] } });
    const room = res.json().data.id as string;
    expect((await app.inject({ method: 'PUT', url: `/api/chatrooms/${room}/visibility`, payload: { visibility: 'public' } })).statusCode).toBe(200);
    clock += 1_000;
    await app.inject({ method: 'POST', url: `/api/chatrooms/${room}/messages`, payload: { text: 'hello' } });
    // The route refuses non-members even for a public room; the read hook's own membership check is only a second guard.
    expect((await app.inject({ method: 'GET', url: `/api/chatrooms/${room}/messages`, headers: AS(C) })).statusCode).toBe(404);
    expect(service.lastSeen(C, room)).toBeUndefined();
  });

  it('a submitted wake records delivery but marks nothing seen: the wake line shows the member no message', async () => {
    const pane = ctx.sessions.get(B) as unknown as { writeViaMux: (d: string, o?: { onOutcome?: (x: string) => void }) => Promise<boolean> };
    pane.writeViaMux = async (_data, options) => {
      options?.onOutcome?.('submitted');
      return true;
    };
    const res = await app.inject({ method: 'POST', url: '/api/chatrooms', payload: { name: 'Reverie', members: [{ sessionId: A }, { sessionId: B }] } });
    const room = res.json().data.id as string;
    clock += 1_000;
    const r = await app.inject({ method: 'POST', url: `/api/chatrooms/${room}/messages`, payload: { text: '@bravo please look' } });
    const id = r.json().data.id ?? r.json().data.message?.id;
    clock += 10_000;
    await service.delivery.flushAll();
    // Only reading the room (chat read) moves the seen cursor; the submitted wake is a receipt for its batch.
    expect(service.lastSeen(B, room)).toBeUndefined();
    expect(service.delivery.receivedBy(room, id)).toContain(B);
    expect(service.lastSeen(A, room)).toBeUndefined();
  });
});
