import Fastify from 'fastify';
import { expect, it, vi } from 'vitest';
import { DockerWorkerIdentityAuthentication, registerDockerWorkerIdentity } from '../src/docker-worker-identity.js';
import { registerOfficeUpdateRoutes } from '../src/web/routes/office-update-routes.js';

it('requires a current laptop, strict confirmation and a host acknowledgement for the exact release', async () => {
  const app = Fastify();
  const employee = {
    employeeId: '22222222-2222-4222-8222-222222222222',
    sessionId: '33333333-3333-4333-8333-333333333333',
    credentialId: '44444444-4444-4444-8444-444444444444',
    owner: undefined, sessionGeneration: 2, containerId: 'a'.repeat(64),
  };
  let active = true;
  const identity = new DockerWorkerIdentityAuthentication('11111111-1111-4111-8111-111111111111', Buffer.alloc(32, 3), {
    binding: () => active ? employee : undefined, keyCurrent: () => true,
  });
  registerDockerWorkerIdentity(app, identity);
  const send = vi.fn(async () => false);
  registerOfficeUpdateRoutes(app, send);
  const headers = { 'x-reverie-parent-session': employee.sessionId, 'x-reverie-worker-identity': identity.issue(employee, () => true) };
  const request = {
    url: '/api/company/office-update', method: 'POST' as const, headers,
    payload: { operation: 'a'.repeat(32), image: 'sha256:' + 'b'.repeat(64), confirmed: true },
  };
  try {
    expect((await app.inject({ ...request, headers: { 'x-reverie-parent-session': employee.sessionId } })).statusCode).toBe(403);
    for (const change of [{ confirmed: false }, { employee: 'owner' }, { operation: '../update' }, { image: 'latest' }])
      expect((await app.inject({ ...request, payload: { ...request.payload, ...change } })).statusCode).toBe(400);
    expect(send).not.toHaveBeenCalled();
    expect((await app.inject(request)).statusCode).toBe(403);
    send.mockRejectedValueOnce(new Error('lost'));
    expect((await app.inject(request)).statusCode).toBe(503);
    send.mockResolvedValueOnce(true);
    expect((await app.inject(request)).statusCode).toBe(202);
    expect(send).toHaveBeenLastCalledWith(expect.objectContaining({ employeeId: employee.employeeId }), request.payload.operation, request.payload.image);
    active = false;
    expect((await app.inject(request)).statusCode).toBe(403);
    expect(send).toHaveBeenCalledTimes(3);
  } finally {
    await app.close();
  }
});
