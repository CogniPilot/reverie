/** Let a boxed employee accept a short-lived owner grant for one prepared release. */
import type { FastifyInstance } from 'fastify';
import { createConnection } from 'node:net';
import { z } from 'zod';
import { dockerWorkerIdentityOf, type DockerWorkerRequestIdentity } from '../../docker-worker-identity.js';

const activation = z.object({
  operation: z.string().regex(/^[0-9a-f]{32}$/),
  image: z.string().regex(/^sha256:[0-9a-f]{64}$/),
  confirmed: z.literal(true),
}).strict();

function submit(worker: DockerWorkerRequestIdentity, operation: string, image: string): Promise<boolean> {
  return new Promise((resolve, reject) => {
    const socket = createConnection({ path: `/run/reverie-control/update-${operation}.sock` });
    let sent = false;
    let reply = '';
    const timeout = setTimeout(() => socket.destroy(), 5000);
    socket.on('error', () => socket.destroy());
    socket.on('connect', () => {
      if (!worker.current()) { socket.destroy(); return; }
      sent = true;
      socket.end(JSON.stringify({
        operation, image, employee: worker.employeeId, session: worker.sessionId, generation: worker.sessionGeneration,
      }));
    });
    socket.on('data', chunk => {
      reply += chunk;
      if (reply.length > 16) socket.destroy();
    });
    socket.on('close', () => {
      clearTimeout(timeout);
      if (!sent || reply === 'DENIED\n') resolve(false);
      else if (reply === 'ACCEPTED\n') resolve(true);
      else reject(new Error('Activation unconfirmed'));
    });
  });
}

export function registerOfficeUpdateRoutes(app: FastifyInstance, send = submit): void {
  app.post('/api/company/office-update', async (request, reply) => {
    const worker = dockerWorkerIdentityOf(request);
    if (!worker) return reply.code(403).send({ success: false, error: 'Current laptop identity required.' });
    const parsed = activation.safeParse(request.body);
    if (!parsed.success) return reply.code(400).send({ success: false, error: 'Confirm an exact operation and image.' });
    const { operation, image } = parsed.data;
    try {
      if (await send(worker, operation, image))
        return reply.code(202).send({ success: true, data: { operation, image, stage: 'ACCEPTED' } });
      return reply.code(403).send({ success: false, error: 'No active owner grant for this operation.' });
    } catch {
      return reply.code(503).send({ success: false, error: 'Update unconfirmed. Inspect the operation on the host before retrying.', operation });
    }
  });
}
