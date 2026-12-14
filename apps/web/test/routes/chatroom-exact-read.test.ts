import { trustedFixtureOwner } from '../helpers/trusted-owner-fixture.js';
import { it, expect } from 'vitest';
import { mkdtempSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { createRouteTestHarness } from './_route-test-utils.js';
import { createMockSession } from '../mocks/index.js';
import { ChatroomService } from '../../src/chatroom-service.js';
import { ChatFileStore } from '../../src/chatroom-files.js';
import { registerChatroomRoutes } from '../../src/web/routes/chatroom-routes.js';

it('exact-read routes preserve membership scope, require an agent and never acknowledge on GET', async () => {
  const a = '0000002d-0035-4000-8000-000000000047';
  const b = '00000038-0043-4000-8000-000000000060';
  const dir = mkdtempSync(join(tmpdir(), 'exact-api-'));
  let service!: ChatroomService;
  const { app, ctx } = await createRouteTestHarness((fastify, c) => {
    c.sessions.set(a, createMockSession(a));
    c.sessions.set(b, createMockSession(b));
    service = new ChatroomService({ file: join(dir, 'rooms.json'), getSession: (id) => c.sessions.get(id), broadcast: () => {} });
    registerChatroomRoutes(fastify, c, service, new ChatFileStore(dir), trustedFixtureOwner);
  });
  await service.init();
  try {
    service.delivery.stop();
    const room = service.createRoom('private', undefined);
    service.addMember(room.id, a);
    const message = service.post(room.id, { kind: 'user', name: 'owner' }, 'read this', 'all', { deliver: false });
    service.delivery.holdForInspection(a, [{ roomId: room.id, messageId: message.id }]);
    const headers = { 'x-reverie-parent-session': a };
    const other = service.createRoom('other', undefined);
    service.addMember(other.id, a);
    service.addMember(other.id, b);
    const lookup = '/api/chatrooms?member=self&replyTo=' + message.id;
    expect((await app.inject({ url: lookup, headers })).json().data.rooms.map((r: { id: string }) => r.id)).toEqual([room.id]);
    expect((await app.inject({ url: lookup, headers: { 'x-reverie-parent-session': b } })).json().data.rooms).toEqual([]);
    const url = `/api/chatrooms/${room.id}/messages/${message.id}`;
    expect((await app.inject({ method: 'GET', url })).statusCode).toBe(403);
    expect((await app.inject({ method: 'GET', url, headers: { 'x-reverie-parent-session': b } })).statusCode).toBe(404);
    const read = await app.inject({ method: 'GET', url, headers });
    expect(read.statusCode).toBe(200);
    expect((await app.inject({ method: 'GET', url: '/api/chatrooms/delivery-status', headers })).json().data.blocked).toBe(true);
    expect((await app.inject({ method: 'POST', url: url + '/read-ack', headers, payload: { readToken: 'guessed' } })).statusCode).toBe(409);
    const ack = (readToken: string) => app.inject({ method: 'POST', url: url + '/read-ack', headers, payload: { readToken } });
    // The same public session ID can belong to a different live object.
    ctx.sessions.set(a, createMockSession(a));
    expect((await ack(read.json().data.readToken)).statusCode).toBe(409);
    expect(service.deliveryStatus(a).blocked).toBe(true);

    const beforeEdit = (await app.inject({ url, headers })).json().data.readToken;
    await service.editMessage(room.id, message.id, 'revised', 'owner');
    expect((await ack(beforeEdit)).statusCode).toBe(409);
    const current = (await app.inject({ url, headers })).json().data.readToken;
    const attempts = await Promise.all([ack(current), ack(current)]);
    expect(attempts.map(result => result.statusCode).sort()).toEqual([200, 409]);
    expect(service.deliveryStatus(a).blocked).toBe(false);
    expect(service.room(room.id)?.messages.some((m) => m.id === message.id)).toBe(true);

    const beforeDelete = (await app.inject({ url, headers })).json().data.readToken;
    await service.deleteMessage(room.id, message.id, 'owner');
    expect((await ack(beforeDelete)).statusCode).toBe(409);
  } finally { await service.stop(); await app.close(); }
});
