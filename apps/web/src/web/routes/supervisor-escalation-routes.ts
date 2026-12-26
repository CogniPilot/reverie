/**
 * @fileoverview The routes of an office supervisor escalation (supervisor-escalation.ts).
 *
 * The caller is either the agent the escalation was granted to, proved by its laptop's machine identity (a parent
 * session header alone is a routing hint and proves nothing), or the verified owner. The agent reads its brief,
 * has one of two keys typed, asks for the supervisor's rebuild, records its choice of plan and reports back; the
 * owner reads and may close. Everything else an agent does for the escalation goes through the owner routes the
 * product already has, which ask the escalation's grant themselves.
 */
import type { FastifyInstance, FastifyReply, FastifyRequest } from 'fastify';
import { z, ZodError } from 'zod';
import { dockerWorkerIdentityOf } from '../../docker-worker-identity.js';
import { EscalationError, type EscalationCaller, type SupervisorEscalations } from '../../supervisor-escalation.js';
import { ESCALATION_KEYS } from '../../supervisor-escalation-policy.js';
import { sameOrigin } from '../../owner-auth/policy.js';
import type { PlanMoveActor } from '../../plan-fallback.js';

export interface EscalationRouteAuthentication {
  verifiedOwner(request: FastifyRequest): boolean;
  owner(request: FastifyRequest): string | undefined;
  /**
   * The plan move's actor for this request: an executor built from the request itself, so that the move service
   * captures the agent's own laptop identity, with `current` asked at every later check. Absent: no plan moves here.
   */
  planMoveActor?(request: FastifyRequest, name: string, current: () => boolean): PlanMoveActor;
}

const Id = z.object({ id: z.string().uuid() }).strict();
const Input = z.object({ key: z.enum(ESCALATION_KEYS) }).strict();
const Decision = z.object({ decisionId: z.string().uuid(), choice: z.literal('copy') }).strict();
const Line = (max: number) => z.string().trim().min(1).max(max);
const PlanChoice = z
  .object({
    accountId: Line(100),
    reason: Line(400),
    better: z
      .object({ label: Line(100), url: Line(300), reason: Line(400) })
      .strict()
      .optional(),
  })
  .strict();
const Close = z.object({ outcome: z.enum(['fixed', 'needs-owner']), reason: Line(400) }).strict();
const PlanMove = z.object({ accountId: Line(100), reason: Line(300) }).strict();
/** How long a rebuild request waits for the supervisor's next pass before it answers that it is still queued. */
const REBUILD_WAIT_MS = 60_000;

/** The agent by its machine identity, or the verified owner on the console's own pages. Anyone else is refused. */
function callerOf(request: FastifyRequest, auth: EscalationRouteAuthentication): EscalationCaller {
  const worker = dockerWorkerIdentityOf(request);
  // Returned only while it is current; the escalation then checks its exact binding against the live employee.
  if (worker) {
    return {
      kind: 'agent',
      ...(worker.owner !== undefined ? { owner: worker.owner } : {}),
      binding: {
        employeeId: worker.employeeId,
        sessionId: worker.sessionId,
        sessionGeneration: worker.sessionGeneration,
      },
    };
  }
  const agentHint =
    request.headers['x-reverie-parent-session'] !== undefined ||
    request.headers['x-reverie-worker-identity'] !== undefined ||
    request.headers['x-reverie-service-token'] !== undefined;
  if (!agentHint && auth.verifiedOwner(request) && (request.method === 'GET' || sameOrigin(request))) {
    const owner = auth.owner(request);
    return { kind: 'owner', ...(owner !== undefined ? { owner } : {}) };
  }
  throw new EscalationError(
    'ESCALATION_NOT_GRANTED',
    403,
    'Only the agent asked, from its own laptop, or the signed-in owner acts on an escalation'
  );
}

async function answer(reply: FastifyReply, work: () => unknown) {
  try {
    return { success: true, data: await work() };
  } catch (error) {
    if (error instanceof EscalationError)
      return reply.code(error.status).send({ success: false, error: { code: error.code, message: error.message } });
    if (error instanceof ZodError)
      return reply
        .code(400)
        .send({ success: false, error: { code: 'ESCALATION_INVALID_INPUT', message: error.message } });
    throw error;
  }
}

export function registerSupervisorEscalationRoutes(
  app: FastifyInstance,
  escalations: () => SupervisorEscalations | undefined,
  auth: EscalationRouteAuthentication
): void {
  const service = () => {
    const value = escalations();
    if (!value) throw new EscalationError('ESCALATION_UNAVAILABLE', 503, 'This office has no supervisor escalations');
    return value;
  };
  const scoped = (request: FastifyRequest) => ({
    id: Id.parse(request.params).id,
    caller: callerOf(request, auth),
    escalations: service(),
  });
  app.get('/api/company/escalations/:id', async (request, reply) =>
    answer(reply, () => {
      const { id, caller, escalations } = scoped(request);
      return escalations.read(id, caller);
    })
  );
  app.post('/api/company/escalations/:id/input', async (request, reply) =>
    answer(reply, () => {
      const { id, caller, escalations } = scoped(request);
      return escalations.input(id, caller, Input.parse(request.body).key);
    })
  );
  app.post('/api/company/escalations/:id/decision', async (request, reply) =>
    answer(reply, () => {
      const { id, caller, escalations } = scoped(request);
      return escalations.copyDecision(id, caller, Decision.parse(request.body).decisionId);
    })
  );
  app.post('/api/company/escalations/:id/rebuild', async (request, reply) =>
    answer(reply, async () => {
      const { id, caller, escalations } = scoped(request);
      z.object({})
        .strict()
        .parse(request.body ?? {});
      let timer: ReturnType<typeof setTimeout> | undefined;
      const queued = new Promise<{ outcome: 'busy'; detail: string }>((resolve) => {
        timer = setTimeout(
          () =>
            resolve({
              outcome: 'busy',
              detail: "the rebuild is asked for; its outcome shows on the escalation and in the employee's report",
            }),
          REBUILD_WAIT_MS
        );
        timer.unref?.();
      });
      try {
        return await Promise.race([escalations.rebuild(id, caller), queued]);
      } finally {
        if (timer) clearTimeout(timer);
      }
    })
  );
  app.post('/api/company/escalations/:id/plan-choice', async (request, reply) =>
    answer(reply, () => {
      const { id, caller, escalations } = scoped(request);
      return escalations.choosePlan(id, caller, PlanChoice.parse(request.body));
    })
  );
  app.post('/api/company/escalations/:id/plan-move', async (request, reply) =>
    answer(reply, () => {
      const { id, caller, escalations } = scoped(request);
      const body = PlanMove.parse(request.body);
      const actor = auth.planMoveActor;
      if (!actor) throw new EscalationError('ESCALATION_UNAVAILABLE', 503, 'This office cannot move a plan here');
      return escalations.movePlan(id, caller, body, (name, current) => actor(request, name, current));
    })
  );
  app.post('/api/company/escalations/:id/close', async (request, reply) =>
    answer(reply, () => {
      const { id, caller, escalations } = scoped(request);
      const body = Close.parse(request.body);
      return escalations.close(id, caller, body.outcome, body.reason);
    })
  );
}
