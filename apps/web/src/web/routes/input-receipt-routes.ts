import type { FastifyInstance } from 'fastify';
import { nativeOffice } from '../../owner-auth/native-module.js';
import type { SessionPort } from '../ports/session-port.js';
import { findSessionOrFail } from '../route-helpers.js';
import { ApiErrorCode, createErrorResponse } from '../../types.js';

/** Inspect the original input receipt without entering any dispatch/admission/reservation path. */
export function registerInputReceiptRoutes(app: FastifyInstance, ctx: SessionPort): void {
  app.get('/api/sessions/:id/input-receipt', async (req, reply) => {
    reply.header('Cache-Control', 'no-store').header('Vary', 'Cookie, Authorization');
    const session = findSessionOrFail(ctx, (req.params as { id: string }).id, req);
    const query = nativeOffice().officeInputReceiptQuery(JSON.stringify(req.query ?? null));
    if (!query)
      return reply
        .code(400)
        .send(
          createErrorResponse(
            ApiErrorCode.INVALID_INPUT,
            'Expected exact clientId, safe integer seq and SHA-256 fingerprint'
          )
        );
    const state = await ctx.terminalInput.inspect(session, query, () => ctx.sessions.get(session.id) === session);
    return { success: true, data: { version: 1, ...query, state } };
  });
}
