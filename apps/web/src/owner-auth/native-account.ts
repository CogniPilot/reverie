/** Request observations and response decoding for the installed Rust account service. */
import type { FastifyRequest } from 'fastify';
import { z } from 'zod';
import { OwnerMutationFault, type OwnerMutationChannel } from '../rust-front/owner-mutations.js';
import { OWNER_COOKIE, SERVICE_HEADER, sameOrigin } from './policy.js';
import { OwnerAuthError, type OwnerAuthService } from './service.js';

export function accountReadProof(req: FastifyRequest) {
  return {
    mixedIdentity: req.headers.authorization !== undefined || req.headers['x-reverie-parent-session'] !== undefined
      || req.headers[SERVICE_HEADER] !== undefined || req.headers['x-reverie-worker-identity'] !== undefined,
    crossSite: req.headers['sec-fetch-site'] === 'cross-site' || (req.headers.origin !== undefined && !sameOrigin(req)),
  };
}

export function ownerMutationProof(req: FastifyRequest, service: OwnerAuthService) {
  return {
    ...accountReadProof(req),
    token: req.cookies?.[OWNER_COOKIE],
    blockedScopes: service.blockedBrowserScopes(),
    source: req.ip,
    sameOrigin: sameOrigin(req),
  };
}

export type OwnerMutationProof = ReturnType<typeof ownerMutationProof>;

const mutationRefusal = z.strictObject({
  status: z.number().int().min(400).max(599),
  error: z.string(),
  retryAfter: z.number().int().positive().optional(),
});

export function mutationResult<T extends z.ZodType>(codec: T, reply: unknown): z.infer<T> {
  const refusal = mutationRefusal.safeParse(reply);
  if (refusal.success) throw new OwnerAuthError(refusal.data.error, refusal.data.status, refusal.data.retryAfter);
  const receipt = codec.safeParse(reply);
  if (!receipt.success) throw new OwnerAuthError('Office account changes are unavailable', 503);
  return receipt.data;
}

export async function sendRosterCommand<T extends z.ZodType>(
  channel: OwnerMutationChannel,
  proof: OwnerMutationProof | undefined,
  operation: 'listOfficeRoster' | 'listOfficeRooms' | 'invitePerson' | 'editPerson' | 'resetPerson' | 'advanceRosterCursor'
    | 'readOfficeRoom' | 'readOfficeAttendance' | 'officeHeartbeat',
  input: unknown,
  codec: T,
): Promise<z.infer<T>> {
  if (!proof) throw new OwnerAuthError('Sign in first', 401);
  try {
    return mutationResult(codec, await channel.send({ ...proof, operation, input }));
  } catch (error) {
    if (error instanceof OwnerMutationFault) throw new OwnerAuthError(error.message, error.status, error.retryAfter);
    throw error;
  }
}
