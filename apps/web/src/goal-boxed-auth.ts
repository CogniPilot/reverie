import type { FastifyInstance, FastifyRequest } from 'fastify';
import { dockerWorkerIdentityOf, type DockerWorkerRequestIdentity } from './docker-worker-identity.js';
import { GoalAccessError, goalAssertionPresented, type GoalAuthentication, type GoalPrincipal } from './goal-access.js';
import { EMPLOYEE_GOAL_ACTIONS, goalRouteAction } from './goal-route-policy.js';

type EmployeeGoalPrincipal = Extract<GoalPrincipal, { kind: 'employee' }>;

export interface BoxedGoalActorEpoch {
  readonly id: string;
  readonly pid: number;
  readonly started: string;
}

export interface BoxedGoalCustody extends Pick<GoalAuthentication, 'assertPrivateCustody'> {
  observeActor(file: string, containerId: string, deadline: number, expected?: BoxedGoalActorEpoch): BoxedGoalActorEpoch;
}

const requestDeadlineMs = 5000;

/** Adapt only request-local identities issued by the installed boxed-worker hook. */
export class BoxedGoalAuthentication implements GoalAuthentication {
  private readonly issued = new WeakMap<
    FastifyRequest,
    { identity: DockerWorkerRequestIdentity; principal: EmployeeGoalPrincipal; epoch: BoxedGoalActorEpoch; deadline: number }
  >();

  constructor(private readonly custody: BoxedGoalCustody, private readonly canonicalFile: string) {}

  async authenticate(context: unknown): Promise<GoalPrincipal> {
    const { request, identity } = this.current(context);
    const previous = this.issued.get(request);
    if (previous) {
      if (previous.identity !== identity) this.refuse();
      this.custody.observeActor(this.canonicalFile, identity.containerId, previous.deadline, previous.epoch);
      return previous.principal;
    }
    const principal = Object.freeze({
      kind: 'employee' as const,
      owner: identity.owner,
      employeeId: identity.employeeId,
      sessionId: identity.sessionId,
      sessionGeneration: identity.sessionGeneration,
    });
    const deadline = performance.now() + requestDeadlineMs;
    const epoch = this.custody.observeActor(this.canonicalFile, identity.containerId, deadline);
    this.issued.set(request, { identity, principal, epoch, deadline });
    return principal;
  }

  assertCurrent(principal: GoalPrincipal, context: unknown): void {
    const { request, identity } = this.current(context);
    const original = this.issued.get(request);
    if (!original || original.identity !== identity || original.principal !== principal) this.refuse();
    this.custody.observeActor(this.canonicalFile, identity.containerId, original.deadline, original.epoch);
  }

  assertPrivateCustody(file: string): void {
    this.custody.assertPrivateCustody(file);
  }

  register(app: FastifyInstance): void {
    app.addHook('onRequest', async (request, reply) => {
      if (goalAssertionPresented(request.headers))
        await reply.code(403).send({ success: false, errorCode: 'GOAL_FORBIDDEN', error: 'Goal request refused' });
    });
  }

  private current(context: unknown) {
    const request = context as FastifyRequest | undefined;
    const action = request && goalRouteAction(request);
    if (!request?.headers || !action || !EMPLOYEE_GOAL_ACTIONS.has(action) || goalAssertionPresented(request.headers))
      this.refuse();
    const identity = dockerWorkerIdentityOf(request);
    if (!identity) this.refuse();
    return { request, identity };
  }

  private refuse(): never {
    throw new GoalAccessError('Boxed employee Goal authentication refused');
  }
}
