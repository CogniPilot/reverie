/** Actual server-owned Goal composition. Private launch/bootstrap supplies provisioning; never HTTP input. */
import type { CompanyService } from './company-service.js';
import type { SessionRegistryReader } from './rest-canonical-metadata.js';
import type { ChatroomService } from './chatroom-service.js';
import type { OwnerAuthService } from './owner-auth/service.js';
import { GoalAccessError, goalAssertionPresented, type GoalAuthentication } from './goal-access.js';
import { GoalCanonicalAuthority } from './goal-canonical-authority.js';
import { GoalBrokerAuthentication, registerGoalBrokerBoundary, type GoalBrokerPorts } from './goal-broker-auth.js';
import { BoxedGoalAuthentication, type BoxedGoalCustody } from './goal-boxed-auth.js';
import { GoalNonceStore, type GoalNonceStoreOptions } from './goal-nonce-store.js';
import { createGoalServerBoundary, type GoalServerPorts } from './goal-server-integration.js';
import { CanonicalHealthMetadataReader } from './health-canonical-reader.js';
import { CanonicalRestMetadataReader } from './rest-canonical-metadata.js';
import type { CanonicalHealthBindingReader } from './session-health-provider.js';

/** Trusted in-process operator composition only; never parsed from HTTP, environment or company JSON.
 * Supplying these ports does not establish custody or authorize deployment. No test constants/default trust. */
export interface GoalServerProvisioning {
  readonly kind: 'canonical-goal-provisioning';
  /** Explicit trusted provisioning, never inferred from a request or a failed employee proof. */
  readonly mode: 'owner-only' | 'owner-and-employee';
  readonly issuer: GoalBrokerPorts['issuer'];
  readonly custody: Pick<GoalAuthentication, 'assertPrivateCustody'>;
  /** Pre-existing private ledger+lock; employee mode constructs the real backend. Owner-only retains namespace custody. */
  readonly nonce: GoalNonceStoreOptions;
  readonly now?: () => number;
  /** Release private bootstrap transport on server stop/start failure; grants no authority. */
  readonly close?: () => void;
}

/** Server-owned boxed custody. The worker credential and the canonical storage proof have different owners. */
export interface BoxedGoalServerProvisioning {
  readonly kind: 'boxed-goal-provisioning';
  readonly custody: BoxedGoalCustody;
  readonly close?: () => void;
}

/** Existing trusted embedding and explicit bootstrap inputs. Neither form is read from a request. */
export type GoalServerInput = GoalServerProvisioning | BoxedGoalServerProvisioning | GoalServerPorts;

export function createGoalServerAssembly(
  owner: Pick<OwnerAuthService, 'session'>,
  canonicalFile: string,
  input?: GoalServerInput,
  employeeTransport: 'broker' | 'boxed' = 'broker'
) {
  if (input && 'employee' in input) {
    if ('kind' in input) throw new GoalAccessError('Ambiguous Goal integration configuration');
    return {
      ...createGoalServerBoundary(owner, canonicalFile, input),
      metadataReader: undefined,
      restMetadataReader: new CanonicalRestMetadataReader(),
      attach: () => {},
    };
  }
  if (input && input.kind !== 'canonical-goal-provisioning' && input.kind !== 'boxed-goal-provisioning')
    throw new GoalAccessError('Unsupported Goal integration configuration');
  const provisioning = input;
  const broker = provisioning?.kind === 'canonical-goal-provisioning' ? provisioning : undefined;
  if (broker && broker.mode !== 'owner-only' && broker.mode !== 'owner-and-employee')
    throw new GoalAccessError('Unsupported Goal integration mode');
  if (provisioning?.kind === 'boxed-goal-provisioning' && employeeTransport !== 'boxed')
    throw new GoalAccessError('Boxed Goal provisioning requires the boxed employee identity hook');
  let authority: GoalCanonicalAuthority | undefined,
    attached = false;
  let metadata: CanonicalHealthMetadataReader | undefined;
  let restMetadata = new CanonicalRestMetadataReader();
  const restMetadataReader = {
    observe: (ownerId: string | undefined, employeeId: string) => restMetadata.observe(ownerId, employeeId),
    recoveryRead: (_ownerId: string, _employeeId: string) => null,
  };
  const metadataReader: CanonicalHealthBindingReader = {
    metadataBinding: (sessionId) => metadata?.metadataBinding(sessionId),
  };
  const employee: GoalAuthentication =
    provisioning?.kind === 'boxed-goal-provisioning'
      ? new BoxedGoalAuthentication(provisioning.custody, canonicalFile)
      : brokerEmployeeAuthentication(broker, canonicalFile, (sessionId) => authority?.binding(sessionId));
  const boundary = createGoalServerBoundary(
    owner,
    canonicalFile,
    provisioning
      ? {
          employee,
          ...(employee instanceof BoxedGoalAuthentication && { authenticateBeforeCustody: true as const }),
          registerEmployeeBoundary: (app) => {
            if (employee instanceof GoalBrokerAuthentication) registerGoalBrokerBoundary(app, employee);
            else if (employee instanceof BoxedGoalAuthentication) employee.register(app);
            else
              app.addHook('onRequest', async (request, reply) => {
                if (goalAssertionPresented(request.headers))
                  await reply
                    .code(403)
                    .send({ success: false, errorCode: 'GOAL_FORBIDDEN', error: 'Goal request refused' });
              });
          },
          assertAction: (action, principal, request) => {
            if (!authority) throw new GoalAccessError('Canonical Goal services not attached');
            authority.assertAction(action, principal, request);
          },
        }
      : undefined
  );
  return {
    ...boundary,
    metadataReader,
    restMetadataReader,
    attach(
      company: CompanyService,
      sessions: Pick<SessionRegistryReader, 'getSession'> & Partial<Pick<SessionRegistryReader, 'restSessionMetadata'>>,
      retirement: Pick<ChatroomService, 'isRetired'>
    ): void {
      if (attached || company.store.file !== canonicalFile)
        throw new GoalAccessError('Canonical Goal service attachment refused');
      attached = true;
      if (provisioning) {
        if (sessions.restSessionMetadata) {
          restMetadata = new CanonicalRestMetadataReader({
            company,
            sessions: { restSessionMetadata: (id) => sessions.restSessionMetadata!(id) },
            custody: provisioning.custody,
          });
        }
        authority = new GoalCanonicalAuthority({
          company, sessions, retirement, owner, custody: provisioning.custody,
          ...(employee instanceof BoxedGoalAuthentication && { requestScopedCustody: true as const }),
        });
        metadata = new CanonicalHealthMetadataReader({
          store: company.store,
          sessions,
          retirement,
          custody: provisioning.custody,
        });
      }
    },
  };
}

function brokerEmployeeAuthentication(
  provisioning: GoalServerProvisioning | undefined,
  canonicalFile: string,
  binding: GoalBrokerPorts['binding']
): GoalAuthentication {
  if (provisioning?.mode === 'owner-only') {
    const refuse = () => {
      throw new GoalAccessError('Employee Goal authentication disabled');
    };
    return {
      authenticate: async () => refuse(),
      assertCurrent: refuse,
      assertPrivateCustody: (file) => provisioning.custody.assertPrivateCustody(file),
    };
  }
  return new GoalBrokerAuthentication(
    provisioning && {
      canonicalFile,
      issuer: provisioning.issuer,
      binding,
      assertPrivateCustody: (file) => provisioning.custody.assertPrivateCustody(file),
      nonces: new GoalNonceStore(provisioning.nonce),
      now: provisioning.now,
    }
  );
}
