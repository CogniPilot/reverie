/**
 * @fileoverview The owner's read of the plan fallback (plan-fallback.ts).
 *
 * `GET /api/plans/fallback`: every plan as the fixed target rule reads it (provider, signed in, room, billed per
 * use, and why the rule would not move an employee there), each employee the fallback is concerned with, the move
 * it requested that is still in flight, and whether the owner's standing grant is on. It is what a caller that
 * chooses a target itself needs; that caller's choice is checked by the same rule when it asks for the move. A read
 * only; the signed-in owner only.
 */
import type { FastifyInstance } from 'fastify';
import type { OwnerVerifier } from '../../owner-auth/marks.js';
import type { PlanFallback } from '../../plan-fallback.js';
import { ApiErrorCode, createErrorResponse } from '../../types.js';
import { ownerFor } from '../route-helpers.js';

export function registerPlanFallbackRoutes(
  app: FastifyInstance,
  verifiedOwner: OwnerVerifier,
  fallback: () => PlanFallback | undefined,
  granted: (owner: string | undefined) => boolean
): void {
  app.get('/api/plans/fallback', async (request, reply) => {
    reply.header('Cache-Control', 'no-store');
    if (!verifiedOwner(request))
      return reply
        .code(403)
        .send(createErrorResponse(ApiErrorCode.FORBIDDEN, 'The plan fallback is the owner’s to read'));
    const service = fallback();
    if (!service)
      return reply
        .code(503)
        .send(createErrorResponse(ApiErrorCode.OPERATION_FAILED, 'The plan fallback runs only with laptops'));
    const owner = ownerFor(request);
    return {
      success: true,
      data: {
        granted: granted(owner),
        plans: await service.planView(),
        employees: service.reports(owner),
        inFlight: service.inFlight() ?? null,
      },
    };
  });
}
