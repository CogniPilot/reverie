import { dockerPlanMoveNotIssuedOf } from '../../plan-move-store.js';
import { DockerEmployeeContinuationError } from '../../docker-employee-continuation.js';
import type { FastifyInstance, FastifyReply, FastifyRequest } from 'fastify';
import { z } from 'zod';
import { PlanMoveError, type PlanMoves, type PlanMoveExecutor, type PlanMoveInput } from '../../plan-move.js';
import type { PlanMoveDestination } from '../../plan-move-destination.js';
import { ApiErrorCode, createErrorResponse } from '../../types.js';
import { authenticatedPlanMover } from '../plan-move-auth.js';
import { invalidBody, ownerFor, parseBody } from '../route-helpers.js';
import type { AuthPort } from '../ports/auth-port.js';
import { OwnPlanRecoveries, type OwnPlanRecovery } from '../../agent-plan-recovery.js';
import type { OwnerAuthService } from '../../owner-auth/service.js';
import { RECOVERY_HEADER } from '../../worker-recovery-auth.js';
import type { PlanRequestExecution } from '../../plan-request.js';
import type { PlanJournalRecovery } from '../../agent-plan-journal-recovery.js';
import { dockerWorkerIdentityOf } from '../../docker-worker-identity.js';
import { nativeOffice } from '../../owner-auth/native-module.js';

export interface ForcedRecoveryInput {
  id: string;
  employeeId: string;
  sessionId: string;
  sessionGeneration?: number;
  toAccount: string;
  returnToOffice?: true;
  handoff: string;
}

function parseForceRequest(body: unknown) {
  const request = nativeOffice().OfficePlanForceRequest;
  const wire = JSON.stringify(body);
  try {
    return request.parse(wire);
  } catch (error) {
    if (!(error instanceof Error)) throw error;
    invalidBody(error.message);
  }
}

const Identifier = z
  .string()
  .min(1)
  .max(100)
  .regex(/^[a-zA-Z0-9_-]+$/);

export function registerPlanMoveRoutes(
  app: FastifyInstance,
  moves: PlanMoves,
  auth: Pick<AuthPort, 'authSessions'>,
  ownerAuth?: Pick<OwnerAuthService, 'session'>,
  execution?: (request: FastifyRequest) => PlanMoveExecutor,
  destinationFor?: (accountId: string) => Promise<PlanMoveDestination>,
  selfRecovery?: (request: FastifyRequest) => OwnPlanRecovery | undefined,
  nativeForce?: (request: FastifyRequest, input: ForcedRecoveryInput) => Promise<PlanRequestExecution | undefined>,
  nativeJournal?: (request: FastifyRequest, employeeId: string) => Promise<PlanJournalRecovery | undefined>,
  nativeOriginalAccess?: (request: FastifyRequest, id: string) => Promise<() => void>
): void {
  const failure = (reply: FastifyReply, error: unknown, expected?: ForcedRecoveryInput) => {
    const notIssued = dockerPlanMoveNotIssuedOf(error);
    if (
      notIssued &&
      expected &&
      notIssued.id === expected.id &&
      notIssued.employeeId === expected.employeeId &&
      notIssued.sessionId === expected.sessionId &&
      notIssued.toAccount === expected.toAccount
    )
      return reply.code(409).send({
        ...createErrorResponse(
          ApiErrorCode.CONFLICT,
          'Plan move settlement capacity is unavailable; no move was published'
        ),
        notIssued,
      });

    if (error instanceof DockerEmployeeContinuationError && error.status === 409) {
      return reply.code(409).send({ ...createErrorResponse(ApiErrorCode.CONFLICT, error.code), reason: error.code });
    }
    if (!(error instanceof PlanMoveError)) throw error;
    const code =
      error.status === 404
        ? ApiErrorCode.NOT_FOUND
        : error.status === 403
          ? ApiErrorCode.FORBIDDEN
          : error.status === 503
            ? ApiErrorCode.OPERATION_FAILED
            : ApiErrorCode.CONFLICT;
    return reply
      .code(error.status)
      .send({ ...createErrorResponse(code, error.message), ...(error.blocker ? { blocker: error.blocker } : {}) });
  };

  const recoveries = new OwnPlanRecoveries(moves);
  const nativeGuards = new WeakMap<FastifyRequest, () => void>();
  app.addHook('onClose', () => recoveries.close());
  const own = (request: FastifyRequest) => {
    const actor = selfRecovery?.(request);
    if (!actor)
      throw new PlanMoveError(
        'Own move recovery requires your current Move own plan permission and exact agent connection',
        403
      );
    actor.assertCurrent();
    return actor;
  };
  app.post('/api/plans/agent-moves/current', async (request, reply) => {
    reply.header('Cache-Control', 'no-store');
    parseBody(z.object({}).strict(), request.body ?? {});
    try {
      const actor = own(request);
      const data = (await moves.list(actor.owner)).filter(
        (row) => row.employeeId === actor.employeeId && !['completed', 'failed'].includes(row.phase)
      );
      actor.assertCurrent();
      return { success: true, data };
    } catch (error) {
      return failure(reply, error);
    }
  });
  for (const action of ['status', 'resolve'] as const)
    app.post<{ Params: { id: string } }>(`/api/plans/agent-moves/:id/${action}`, async (request, reply) => {
      reply.header('Cache-Control', 'no-store');
      try {
        const actor = own(request),
          id = Identifier.parse(request.params.id);
        const record = await moves.get(id, actor.owner);
        actor.assertCurrent();
        if (!record || record.employeeId !== actor.employeeId) throw new PlanMoveError('Unknown own move', 404);
        if (action === 'status') {
          parseBody(z.object({}).strict(), request.body ?? {});
          return { success: true, data: record, recovery: recoveries.status(id, actor.employeeId) };
        }
        const input = parseBody(
          z
            .object({
              action: z.literal('adopt-existing'),
              oldSession: Identifier,
              newSession: Identifier,
              toAccount: Identifier,
            })
            .strict(),
          request.body
        );
        if (record.newSession !== actor.sessionId)
          throw new PlanMoveError('Recovery requires your exact current destination session', 403);
        const recovery = recoveries.enqueue(record, input, actor);
        return reply.code(202).send({ success: true, data: record, recovery });
      } catch (error) {
        return failure(reply, error);
      }
    });

  app.register(async (routes) => {
    routes.addHook('preHandler', async (request, reply) => {
      reply.header('Cache-Control', 'no-store');
      if (dockerWorkerIdentityOf(request)) {
        const route = request.routeOptions.url;
        if (['/api/plans/moves/force', '/api/plans/moves/preview'].includes(route ?? '')) return;
        if (
          ['/api/plans/moves/:id/status', '/api/plans/moves/:id/resolve', '/api/plans/moves/:id/cancel'].includes(
            route ?? ''
          ) &&
          nativeOriginalAccess
        ) {
          try {
            const { id } = z.object({ id: Identifier }).parse(request.params);
            const guard = await nativeOriginalAccess(request, id);
            guard();
            nativeGuards.set(request, guard);
            return;
          } catch (error) {
            return failure(reply, error);
          }
        }
      }
      if (
        request.headers[RECOVERY_HEADER] !== undefined &&
        (request.routeOptions.url === '/api/plans/moves/force' ||
          ['/api/plans/moves/:id/status', '/api/plans/moves/:id/resolve', '/api/plans/moves/:id/cancel'].includes(
            request.routeOptions.url ?? ''
          ))
      )
        return;
      if (!authenticatedPlanMover(request, auth.authSessions, ownerAuth))
        return reply
          .code(403)
          .send(createErrorResponse(ApiErrorCode.FORBIDDEN, 'Plan moves require the signed-in owner browser'));
    });

    routes.post('/api/plans/moves/force', async (request, reply) => {
      const force = parseForceRequest(request.body);
      const input = JSON.parse(force.input()) as ForcedRecoveryInput;
      if (!execution || !destinationFor)
        return reply
          .code(503)
          .send(createErrorResponse(ApiErrorCode.OPERATION_FAILED, 'Owner force move is unavailable'));
      try {
        const delegated =
          request.headers[RECOVERY_HEADER] === undefined ? undefined : await nativeForce?.(request, input);
        if (request.headers[RECOVERY_HEADER] !== undefined && (!delegated || !delegated.authorized()))
          throw new PlanMoveError('Authenticated delegated plan recovery is unavailable or revoked', 403);
        const executor = delegated?.executor ?? execution(request),
          owner = ownerFor(request);
        const ownerBrowser = !delegated && !dockerWorkerIdentityOf(request) &&
          request.headers['x-reverie-parent-session'] === undefined;
        if (!force.permitsActor(ownerBrowser))
          throw new PlanMoveError('Returning an out-of-office employee with a move requires the owner', 403);
        const snapshot = await executor.snapshot(input.employeeId, owner);
        const boxed = snapshot.backend === 'docker';
        const refusal = force.sourceRefusal(boxed, snapshot.sessionId, snapshot.sessionGeneration);
        if (refusal) throw new PlanMoveError(refusal);
        const target = await destinationFor(input.toAccount);
        if (delegated && !delegated.authorized()) throw new PlanMoveError('The delegated plan permission changed', 403);
        let move: PlanMoveInput;
        try {
          move = JSON.parse(force.prepareMove(JSON.stringify(snapshot), target.mode)) as PlanMoveInput;
        } catch (error) {
          if (!(error instanceof Error)) throw error;
          throw new PlanMoveError(error.message);
        }
        const data = target.reservation
          ? await moves.begin(move, owner, executor, undefined, target.reservation)
          : await moves.begin(move, owner, executor);
        return reply.code(202).send({ success: true, data });
      } catch (error) {
        return failure(reply, error, input);
      }
    });

    routes.post('/api/plans/moves/recent', async (request) => ({
      success: true,
      data: await moves.list(ownerFor(request)),
    }));

    routes.post('/api/plans/moves/preview', async (request, reply) => {
      const input = parseBody(z.object({
        employeeId: Identifier, sessionId: Identifier, toAccount: Identifier.optional(),
      }).strict(), request.body);
      if (!execution)
        return reply.code(503).send(createErrorResponse(ApiErrorCode.OPERATION_FAILED, 'Move preview is unavailable'));
      try {
        const requireOwner = () => {
          if (!authenticatedPlanMover(request, auth.authSessions, ownerAuth))
            throw new PlanMoveError('The owner sign-in changed while reading the move preview', 403);
        };
        if (input.toAccount) requireOwner();
        const snapshot = await execution(request).snapshot(input.employeeId, ownerFor(request));
        if (snapshot.sessionId !== input.sessionId)
          throw new PlanMoveError('The employee changed; refresh before moving');
        if (!input.toAccount) return { success: true, data: snapshot };
        if (!destinationFor) throw new PlanMoveError('Destination plan preview is unavailable', 503);
        requireOwner();
        let mode;
        try {
          mode = (await destinationFor(input.toAccount)).mode;
        } catch (error) {
          requireOwner();
          if (error instanceof PlanMoveError && error.status === 409)
            throw new PlanMoveError(error.message, 422);
          throw error;
        }
        requireOwner();
        return { success: true, data: { ...snapshot, destination: { account: input.toAccount, mode } } };
      } catch (error) {
        return failure(reply, error);
      }
    });

    routes.post<{ Params: { id: string } }>('/api/plans/moves/:id/status', async (request, reply) => {
      try {
        const delegated = await journal(request, z.object({ employeeId: Identifier }).strict());
        const record = await moves.get(
          Identifier.parse(request.params.id),
          delegated?.actor.owner ?? ownerFor(request)
        );
        nativeGuards.get(request)?.();
        delegated?.actor.assertCurrent();
        if (!record || (delegated && record.employeeId !== delegated.employeeId))
          throw new PlanMoveError('Unknown move', 404);
        return {
          success: true,
          data: record,
          ...(delegated ? { recovery: recoveries.status(record.id, delegated.employeeId) } : {}),
        };
      } catch (error) {
        return failure(reply, error);
      }
    });

    routes.post<{ Params: { id: string } }>('/api/plans/moves/:id/resolve', async (request, reply) => {
      if (!execution)
        return reply
          .code(503)
          .send(createErrorResponse(ApiErrorCode.OPERATION_FAILED, 'Native recovery inspection is unavailable'));
      try {
        const schema = z.object({
          action: z.enum(['adopt-existing', 'continue-original']),
          oldSession: Identifier,
          newSession: Identifier,
          toAccount: Identifier,
        });
        const delegated = await journal(request, schema.extend({ employeeId: Identifier }).strict());
        const input = delegated
          ? schema.parse(request.body)
          : nativeGuards.has(request)
            ? parseBody(schema.extend({ employeeId: Identifier.optional() }).strict(), request.body)
            : parseBody(schema.strict(), request.body);
        const owner = delegated?.actor.owner ?? ownerFor(request);
        const record = delegated && (await moves.get(Identifier.parse(request.params.id), owner));
        delegated?.actor.assertCurrent();
        if (delegated && (!record || record.employeeId !== delegated.employeeId))
          throw new PlanMoveError('Unknown move', 404);
        const executor = delegated && record ? delegated.actor.inspect(record) : execution(request);
        if (nativeGuards.has(request) && 'employeeId' in input && input.employeeId !== undefined) {
          const existing = await moves.get(request.params.id, owner);
          nativeGuards.get(request)!();
          if (!existing || existing.employeeId !== input.employeeId)
            throw new PlanMoveError('The original employee changed', 403);
        }
        if (input.action === 'continue-original') {
          const authorize = nativeGuards.get(request) ?? (() => {
            if (delegated) delegated.actor.assertCurrent();
            else if (!authenticatedPlanMover(request, auth.authSessions, ownerAuth))
              throw new PlanMoveError('The owner sign-in changed while continuing the move', 403);
          });
          const data = await moves.continueDocker(request.params.id, input, owner, executor, authorize);
          return reply.code(202).send({ success: true, data });
        }
        if (delegated && record && delegated.actor.employeeId === delegated.employeeId) {
          const recovery = recoveries.enqueue(record, input, {
            employeeId: delegated.employeeId,
            sessionId: delegated.actor.sessionId,
            owner,
            assertCurrent: delegated.actor.assertCurrent,
            executor,
          });
          return reply.code(202).send({ success: true, data: record, recovery });
        }
        const data = await moves.resolve(request.params.id, input, owner, executor);
        return { success: true, data };
      } catch (error) {
        return failure(reply, error);
      }
    });

    routes.post<{ Params: { id: string } }>('/api/plans/moves/:id/cancel', async (request, reply) => {
      try {
        const delegated = await journal(request, z.object({ employeeId: Identifier }).strict());
        const owner = delegated?.actor.owner ?? ownerFor(request);
        if (delegated) {
          const record = await moves.get(Identifier.parse(request.params.id), owner);
          delegated.actor.assertCurrent();
          if (!record || record.employeeId !== delegated.employeeId) throw new PlanMoveError('Unknown move', 404);
        }
        if (delegated)
          await moves.cancel(request.params.id, owner, () => {
            delegated.actor.assertCurrent();
            return true;
          });
        else if (nativeGuards.has(request))
          await moves.cancel(request.params.id, owner, () => {
            nativeGuards.get(request)!();
            return true;
          });
        else await moves.cancel(request.params.id, owner);
        return { success: true };
      } catch (error) {
        return failure(reply, error);
      }
    });
    // The signed-in owner gives up a move that is held for recovery. Same
    // authentication as close-restored: never an agent, a worker identity, a
    // service token or a delegated recovery header, whatever its permission.
    // It changes the move journal only; the laptop rebuild discards containers.
    routes.post<{ Params: { id: string } }>('/api/plans/moves/:id/abandon', async (request, reply) => {
      if (
        request.headers[RECOVERY_HEADER] !== undefined ||
        dockerWorkerIdentityOf(request) ||
        request.headers['x-reverie-worker-identity'] !== undefined ||
        request.headers['x-reverie-parent-session'] !== undefined ||
        request.headers['x-reverie-service-token'] !== undefined
      )
        return failure(reply, new PlanMoveError('Abandoning a held move requires the signed-in owner', 403));
      try {
        const id = Identifier.parse(request.params.id);
        const input = parseBody(z.object({ employeeId: Identifier }).strict(), request.body);
        const authorized = () => {
          if (!authenticatedPlanMover(request, auth.authSessions, ownerAuth))
            throw new PlanMoveError('The owner sign-in changed while abandoning the move', 403);
        };
        const data = await moves.abandonHeldDockerMove(id, input.employeeId, ownerFor(request), authorized);
        return {
          success: true,
          data,
          message:
            'The move is closed and the employee is no longer locked by it. Nothing was stopped or removed. ' +
            'Rebuild the laptop to discard what the move left behind and start a fresh one.',
          allowedActions: ['rebuild'],
        };
      } catch (error) {
        if (error instanceof PlanMoveError && error.status === 409)
          return reply.code(409).send({
            ...createErrorResponse(ApiErrorCode.CONFLICT, error.message),
            allowedActions: ['status'],
          });
        return failure(reply, error);
      }
    });
    routes.post<{ Params: { id: string } }>('/api/plans/moves/:id/close-restored', async (request, reply) => {
      if (!execution || request.headers[RECOVERY_HEADER] !== undefined || dockerWorkerIdentityOf(request) ||
          request.headers['x-reverie-parent-session'] !== undefined)
        return failure(reply, new PlanMoveError('Restored source settlement requires the signed-in owner', 403));
      try {
        const id = Identifier.parse(request.params.id);
        return { success: true, data: await moves.closeRestoredDockerMove(id, ownerFor(request), execution(request)) };
      } catch (error) {
        return failure(reply, error);
      }
    });
  });
  async function journal(request: FastifyRequest, schema: z.ZodType<{ employeeId: string }>) {
    if (request.headers[RECOVERY_HEADER] === undefined) return undefined;
    const input = parseBody(schema, request.body);
    const actor = await nativeJournal?.(request, input.employeeId);
    if (!actor || actor.owner !== ownerFor(request))
      throw new PlanMoveError('Authenticated delegated move recovery is required', 403);
    actor.assertCurrent();
    return { actor, employeeId: input.employeeId };
  }
}
