import type { DockerWakeOutcome } from './company-wake.js';
import type { LaptopOperationsInFlight } from './office-self-restart.js';
import { employeeStartupOrder, heldFirstNotice } from './employee-startup-order.js';
import { renewExistingDockerProviderView } from './docker-existing-view-renewal.js';
import { boxedRecoveryOffer, type BoxedRecoveryOffer } from './boxed-recovery-adoption.js';
import {dockerPlanWorkerContainerIds}from'./docker-plan-worker-inventory.js';
import {DockerPlanMoveActor}from'./docker-plan-move-actor.js';
import type{PlanService}from'./plan-accounts.js';
import {PlanMoveStore}from'./plan-move-store.js';
import type{ChatroomService}from'./chatroom-service.js';
import {DockerPoolReconciliation} from './docker-pool-reconciliation.js';
import { DockerLaptopLimitUpkeep } from './docker-laptop-limit-upkeep.js';
import {
  DockerAbsentReprovision,
  type DockerAbsentReprovisionPlanMoves,
  type DockerAbsentReprovisionSeatAccounts,
} from './docker-absent-reprovision.js';
import { DockerPlanAccountSnapshot } from './docker-plan-account.js';
import { DockerSupervisorLaptops, type DockerSupervisorLaptopDeps } from './docker-employee-supervisor-laptops.js';
import { ownLaptop } from './docker-standing-defaults.js';
import { DockerLaptopSignInHolder } from './docker-signin-holder.js';
import type { SignInProvider } from './plan-signin-office-copy.js';
import { laptopSignInHolderId } from './plan-signin-reconciler.js';
import { clampEnvOverridesForOwner } from './session-env-clamp.js';
import { DockerColdPoolJournal } from './docker-cold-pool-journal.js';
import { DockerStorageIdentityJournal } from './docker-storage-identity-journal.js';
import type { DockerVerifierCapability } from './docker-worker-reattach-helper.js';
import { DockerPoolCpuCeiling } from './docker-pool-cpu-ceiling.js';
import { DockerPoolCpuCeilingStore } from './docker-pool-cpu-ceiling-store.js';
import { registerDockerPoolCpuCeilingRoutes } from './web/routes/docker-pool-cpu-ceiling-routes.js';
import { DockerCpuReservation } from './docker-cpu-reservation.js';
import { registerDockerCpuReservationRoutes } from './web/routes/docker-cpu-reservation-routes.js';
import { DockerLeftoverCleanup } from './docker-leftover-cleanup.js';
import { registerDockerLeftoverCleanupRoutes } from './web/routes/docker-leftover-cleanup-routes.js';
import { dockerProviderModeReader } from './docker-employee-provider-hooks.js';
import { DockerProviderHealth } from './docker-provider-health.js';
import { PlanMoveError, type PlanMoveRecord } from './plan-move.js';
import { isMultiUserMode } from './config/multiuser.js';
/** Explicit Docker-only application composition. Config and journal are DATA;
 * only actual Engine/helper observations and current Company actions permit effects. */
import { basename, dirname, join } from 'node:path';
import { DockerResourceRevisionStore, dockerRevisedPolicy } from './docker-resource-revisions.js';
import { DockerResourceRevisionService } from './docker-resource-revision-service.js';
import { registerDockerResourceRevisionRoutes } from './web/routes/docker-resource-revision-routes.js';
import type { FastifyInstance, FastifyRequest } from 'fastify';
import type { CompanyService } from './company-service.js';
import type { CompanyEmployee } from './company-types.js';
import type { SessionPort, ConfigPort, InfraPort } from './web/ports/index.js';
import { nativeOffice, type NativeBoxedRuntimeValue, type NativeWorkerKey } from './owner-auth/native-module.js';
import {
  DockerWorkerIdentityAuthentication,
  dockerWorkerIdentityOf,
  type DockerWorkerIdentityBinding,
} from './docker-worker-identity.js';
import {
  DockerEmployeeContinuation,
  DockerEmployeeContinuationError,
  dockerContinuationDigest,
  dockerContinuationFailureCauses,
} from './docker-employee-continuation.js';
import { Session } from './session.js';
import { CompanyDockerContinuationStore, dockerEmployeeProviderSourceDigest } from './docker-employee-store.js';
import { traceViewerCheck } from './docker-viewer-diagnostic.js';
import { DockerEmployeeEngine, type DockerEmployeeProviderView } from './docker-employee-engine.js';
import { DockerContainedResources } from './docker-contained-resource-controller.js';
import { DockerResourceRepairJournal } from './docker-resource-repair-journal.js';
import { PackagedDockerEngineCommand } from './docker-engine-command.js';
import { boxedGoalCustody } from './goal-boxed-custody.js';
import { DockerWorkerReattachHelper } from './docker-worker-reattach-helper.js';
import { readLaptopSeccomp } from './docker-laptop-seccomp.js';
import { officeModelSettings } from './office-model-container.js';
import type { DockerEmployeeBinding, DockerEmployeeContinuationRecord } from './docker-employee-continuation-data.js';
import { DockerOwnerStopDiagnostic, DockerOwnerStopDiagnosticError } from './docker-owner-stop-status.js';
import { registerDockerOwnerStopRoutes } from './web/routes/docker-owner-stop-routes.js';
import { DockerEmployeeSessionProvider } from './docker-employee-session-provider.js';
import { DockerFirstLaptop } from './docker-first-laptop.js';
import { DockerFirstLaptopJournal } from './docker-first-laptop-journal.js';
import { DockerLaptopImageRecord, DockerLaptopImageSelection } from './docker-laptop-image-selection.js';
import { readLegacyDockerPolicyProposal } from './docker-employee-policy-import.js';
import { OfficeWorkerClient, registerWorkerClientRoutes } from './worker-client-office.js';
import { WorkerClientFollowers } from './worker-client-followers.js';
import {
  registerDockerEmployeeContinuationRoutes,
  type DockerContinuationRouteAuthentication,
} from './web/routes/docker-employee-continuation-routes.js';
export type DockerRuntimeConfiguration = NativeBoxedRuntimeValue;
export const BOXED_RUNTIME_CONFIGURATION = '/etc/reverie/boxed-runtime.json';

function configuredRuntime(wire: string): DockerRuntimeConfiguration {
  const { value, ignored } = JSON.parse(wire) as { value: DockerRuntimeConfiguration; ignored: string[] };
  if (ignored.length > 0)
    console.warn(`[docker] the boxed runtime configuration has settings this version does not know (${ignored.join(', ')}); they are ignored`);
  return value;
}

export function parseRuntimeConfiguration(text: string): DockerRuntimeConfiguration {
  return configuredRuntime(nativeOffice().officeParseBoxedConfiguration(text));
}
type Context = SessionPort & ConfigPort & Pick<InfraPort, 'mux'>;
interface Attached {
  company: CompanyService;
  ctx: Context;
  store: CompanyDockerContinuationStore;
  engine: DockerEmployeeEngine;
  provider: DockerEmployeeSessionProvider;
  service: DockerEmployeeContinuation;
  pool: DockerPoolReconciliation;
  limits: DockerLaptopLimitUpkeep;
  repairs: DockerResourceRepairJournal;
  resourceRevisions: DockerResourceRevisionService;
  cpuCeiling: DockerPoolCpuCeiling;
  cpuReservation: DockerCpuReservation;
  leftovers: DockerLeftoverCleanup;
  recoveryHelper?: DockerWorkerReattachHelper;
  absent: DockerAbsentReprovision;
  firstLaptop: DockerFirstLaptop;
  command: PackagedDockerEngineCommand;
  laptopImages: DockerLaptopImageSelection;
}
function config() {
  const configuration = nativeOffice().OfficeBoxedConfiguration.open(BOXED_RUNTIME_CONFIGURATION, process.env.REVERIE_API_URL);
  try {
    return {
      value: configuredRuntime(configuration.projection()),
      current: () => configuration.current(process.env.REVERIE_API_URL),
      stamp: () => configuration.stamp(),
      close: () => configuration.close(),
    };
  } catch (error) {
    try {
      configuration.close();
    } catch (close) {
      throw new AggregateError([error, close], 'Boxed runtime acquisition failed');
    }
    throw error;
  }
}
/** Retain runtime currency around every use of the original verified identity ports. */
export function guardDockerRuntimeOrigin(
  auth: DockerContinuationRouteAuthentication,
  requireCurrent: () => void
): DockerContinuationRouteAuthentication {
  return {
    verifiedOwner(request) {
      requireCurrent();
      return auth.verifiedOwner(request);
    },
    worker(request) {
      requireCurrent();
      const worker = auth.worker(request);
      if (!worker) return undefined;
      return {
        owner: worker.owner,
        sessionId: worker.sessionId,
        require() {
          requireCurrent();
          worker.require();
        },
      };
    },
    owner(request) {
      requireCurrent();
      return auth.owner(request);
    },
  };
}
export type DockerExistingViewRestoration = {
  readonly employeeId: string;
  readonly sessionId: string;
  readonly sessionGeneration: number;
  readonly operationId: string;
  readonly bindingDigest: string;
} & (
  | { readonly state: 'attached' }
  | {
      readonly state: 'held';
      readonly code:
        | 'DOCKER_CONTINUATION_ORIGINAL_ATTEMPT_PENDING'
        | 'DOCKER_CONTINUATION_DESTINATION_STOPPED'
        | 'DOCKER_CONTINUATION_EXISTING_PROVIDER_UNCONFIRMED'
        | 'DOCKER_CONTINUATION_EXISTING_VIEW_UNCONFIRMED';
    }
);
const runtimeOrigin = Symbol('actual boxed runtime configuration');
/**
 * How long the office waits for the terminal of one laptop to be attached again before it reports that laptop as
 * held and goes on with the next. Each Engine call is bounded to thirty seconds and an attach makes a few; a laptop
 * past this is not coming back in this pass. The attach that was given up is told to stop at its next check and,
 * until it returns, no second attach of that laptop is started.
 */
export const VIEW_RESTORE_DEADLINE_MS = 3 * 60_000;
/** Leave the protected cutover time for Office startup and recovery. */
const STARTUP_CANARY_VIEW_DEADLINE_MS = 12_000;
/** The most a laptop's set-up waits for its copy of the plan sign-in to be made current before it starts the agent. */
export const LAUNCH_SIGN_IN_WAIT_MS = 20_000;
const SIGN_IN_PHASES: readonly string[] = ['provider-issued', 'ready'];
const LAUNCHING_SIGN_IN_PHASES: readonly string[] = ['identity-ready', ...SIGN_IN_PHASES];
/** Whether the office keeps a terminal attached to this employee's laptop. */
function wantsView(
  employee: CompanyEmployee
): employee is CompanyEmployee & { dockerBinding: NonNullable<CompanyEmployee['dockerBinding']> } {
  return !!employee.dockerBinding && !employee.onVacation && employee.desiredRunning === true;
}
export class DockerEmployeeRuntime {
  readonly authentication: DockerWorkerIdentityAuthentication;
  readonly #key: NativeWorkerKey;
  readonly #initialViewerRestore = new (nativeOffice().OfficeStartupViewerRestore)();
  #attached?: Attached;
  readonly #planActors=new Set<DockerPlanMoveActor>();
  #planMoves?:PlanMoveStore;
  #absentPlanMoves?: DockerAbsentReprovisionPlanMoves;
  #seatPlans?: Pick<PlanService, 'account'>;
  #launchSignIn?: (employeeId: string) => Promise<void>;
  /** Posts one message in the owner's office room; true once posted (bindOwnerNotice). */
  #ownerNotice?: (text: string) => boolean;
  #restorationReports: readonly DockerExistingViewRestoration[] = [];
  readonly #restorationFailures = new Map<string, unknown>();
  #restoring?: Promise<readonly DockerExistingViewRestoration[]>;
  #startupCanary?: Promise<DockerExistingViewRestoration & { state: 'attached' }>;
  /** Employees whose terminal the first restore after start has not reached yet. */
  readonly #viewPending = new Set<string>();
  /** Attaches of a restore that are still running, given up at their deadline or not, by employee. */
  readonly #attaching = new Map<string, Promise<DockerExistingViewRestoration>>();
  /** Of those, the ones given up at their deadline: no longer restoring for anyone, though no second one starts. */
  readonly #overdue = new Set<string>();
  #viewSettled?: (sessionId: string) => void;
  #resourceConvergence?: ReturnType<DockerResourceRevisionService['convergeAll']>;
  #resourceTimer?: ReturnType<typeof setInterval>;
  #resourceTick?: Promise<void>;
  #tick = 0;
  /** Timer firings to skip after a pass that changed nothing. */
  #quietSkips = 0;
  #viewerRetries = new WeakMap<DockerExistingViewRestoration, { delay: number; due: number }>();
  readonly #directory: string;
  /** The laptop clients that follow the office's own (worker-client-followers.ts), read once. */
  #followers?: WorkerClientFollowers;
  /** The office's own worker client, which the laptops' `reverie` follows (worker-client-office.ts). */
  #workerClient?: OfficeWorkerClient;

  get restorationReports(): readonly DockerExistingViewRestoration[] {
    const attached = this.#attached;
    if (!attached || !this.current()) return [];
    const employees = attached.company.store.view().employees;
    return this.#restorationReports.filter((report) =>
      employees.some(
        (employee) =>
          employee.id === report.employeeId &&
          employee.sessionId === report.sessionId &&
          employee.sessionGeneration === report.sessionGeneration &&
          employee.dockerBinding?.operationId === report.operationId &&
          dockerContinuationDigest(employee.dockerBinding) === report.bindingDigest
      )
    );
  }
  constructor(
    origin: typeof runtimeOrigin,
    private readonly selected: ReturnType<typeof config>,
    directory: string
  ) {
    if (origin !== runtimeOrigin) throw Error('Original boxed runtime configuration required');
    this.#key = nativeOffice().OfficeWorkerKey.open(directory);
    this.#directory = directory;
    this.authentication = new DockerWorkerIdentityAuthentication(this.#key.instanceId, this.#key, {
      keyCurrent: () => this.current(),
      binding: (id) => this.#binding(id),
      reconnecting: (id) => (this.viewRestoring(id) ? this.#selected(id)?.worker.binding() : undefined),
    });
  }
  current(): boolean {
    return this.selected.current() && this.#key.current();
  }
  goalProvisioning(canonicalFile: string) {
    const { deployment, helperImageId, goalMountHelperImageId, workerImageId, sourceImageIds, workerGpu } = this.selected.value;
    if (!goalMountHelperImageId) return undefined;
    return boxedGoalCustody({
      deployment,
      helperImageId,
      boxId: dockerContinuationDigest({ instanceId: this.#key.instanceId, deployment }),
      observerImageId: goalMountHelperImageId,
      workerImages: [workerImageId, ...sourceImageIds],
      gpu: workerGpu,
      model: officeModelSettings(),
      seccomp: readLaptopSeccomp()?.securityOpt,
    }, canonicalFile, () => this.current());
  }
  /** The digest of the client capsule the office's own image carries and its new laptops are built with. */
  clientManifestDigest(): string {
    return this.selected.value.clientManifestDigest;
  }
  /**
   * A laptop client with this manifest digest follows the office's own (worker-client-followers.ts). Read, and the
   * office's own client added, at the first ask: the client this office carries follows it from now on.
   */
  #clientFollows(digest: string): boolean {
    this.#followers ??= WorkerClientFollowers.open(
      dockerWorkerClientFollowersPath(this.#directory),
      this.clientManifestDigest(),
      (line) => console.log(line)
    );
    return this.#followers.follows(digest);
  }
  /** The office's own worker client, while this runtime is current. */
  #officeClient(): OfficeWorkerClient | undefined {
    if (!this.current()) return undefined;
    const digest = this.clientManifestDigest();
    if (this.#workerClient?.manifestDigest !== digest) this.#workerClient = new OfficeWorkerClient(digest);
    return this.#workerClient;
  }
  /**
   * For the office's own restart (office-self-restart.ts), which is what settles a runtime that is no longer
   * current. `identityStamp` changes whenever the configuration or the key changes on disk.
   * `restartWouldKeepIdentity` says whether a new office process would accept the configuration that is in place
   * and read the same instance key; with another key every laptop's credential would be out of use, and that is
   * never restarted into. Both read only, and neither makes this runtime current again.
   */
  identityStamp(): string {
    return this.selected.stamp() + '|' + this.#key.stamp();
  }
  restartWouldKeepIdentity(): boolean {
    try {
      config().close();
    } catch {
      return false;
    }
    return this.#key.sameOnDisk();
  }
  /** A set-up step, a limits repair or a rebuild of this employee's laptop is running in this office. Denial DATA. */
  laptopOperationInFlight(employeeId: string): boolean {
    const a = this.#attached;
    return (
      !!a &&
      (a.service.flightActive(employeeId) ||
        a.limits.flightActive(employeeId) ||
        a.absent.flightActive(employeeId) ||
        a.firstLaptop.flightActive(employeeId))
    );
  }
  /** The laptop operations of this employee that are in flight, as a restart of the office weighs them. */
  laptopOperations(employeeId: string): LaptopOperationsInFlight {
    const a = this.#attached;
    if (!a) return {};
    const setUpSince = a.service.flightSince(employeeId),
      rebuildSince = a.absent.flightSince(employeeId),
      limitsSince = a.limits.flightSince(employeeId);
    return {
      ...(setUpSince === undefined ? {} : { setUpSince }),
      ...(rebuildSince === undefined ? {} : { rebuildSince }),
      ...(limitsSince === undefined ? {} : { limitsSince }),
    };
  }
  /**
   * Why the container engine last refused the deployment's laptop GPU, while no laptop with it has started since;
   * undefined otherwise. The office container requests the same GPU, so the engine would refuse to start it again.
   */
  gpuRefusal(): string | undefined {
    return this.#attached?.engine.gpu.standingRefusal();
  }
  /** One read-only Engine command for the office's own use, where no laptop is involved. */
  engineRead(args: readonly string[]): Promise<string> {
    const attached = this.#attached;
    if (!attached) return Promise.reject(Error('Boxed runtime is not attached'));
    return attached.command.run(args, undefined, 10_000);
  }
  /**
   * The laptop the company record selects for this employee, with the identity its credential carries, before any
   * look at the office's own terminal of it. `#binding` admits it only with that terminal; an office that just
   * started has none until the laptop's turn in the first restore, and says so instead (`reconnecting`).
   */
  #selected(employeeId: string) {
    const attached = this.#attached;
    if (!attached || !this.current()) return;
    const selected = attached.store.selectedWorker(employeeId);
    return selected && { attached, ...selected };
  }
  #binding(employeeId: string): DockerWorkerIdentityBinding | undefined {
    const selected = this.#selected(employeeId);
    if (!selected) return;
    const { attached, row, worker } = selected,
      identity = worker.binding(),
      session = attached.ctx.sessions.get(identity.sessionId);
    if (!session) return;
    return worker.live({
      sessionId: session.id,
      ownerPresent: session.owner !== undefined,
      containerId: session.docker?.containerName,
      operationId: session.docker?.continuation?.operationId,
      dispatchHeld: session.providerDispatchHeld,
      continuationCurrent: session.dockerContinuationViewCurrent,
      inputHeld: session.terminalInputHeld,
      paneExited: !!session.paneExit,
      originalPreparing: attached.provider.ownsPreparing(session, row),
      hasProcess: session.pid !== null,
      stopped: session.status === 'stopped',
    }) ? identity : undefined;
  }
  attach(company: CompanyService, ctx: Context): void {
    if (this.#attached || !this.current()) throw Error('Boxed runtime composition is not current');
    const configuration = this.selected.value,
      revisions = new DockerResourceRevisionStore(join(dirname(company.store.file), 'docker-resource-revisions')),
      boxId = dockerContinuationDigest({ instanceId: this.#key.instanceId, deployment: configuration.deployment }),
      cpuReservation = new DockerCpuReservation(
        company,
        join(dirname(company.store.file), 'docker-cpu-reservation.jsonl'),
        boxId,
        () => {
          if (!this.current()) throw new DockerEmployeeContinuationError('DOCKER_CONTINUATION_RUNTIME_CHANGED');
        }
      ),
      // Owner-approved defaults for NEW laptop operations only: the soft memory
      // revision, then the CPUs kept free for the owner's own system.
      store = new CompanyDockerContinuationStore(company, (id) => ctx.store.getSession(id), (owner, policy) => {
        const desired = revisions.desired(owner);
        return cpuReservation.policy(desired ? dockerRevisedPolicy(policy, desired) : policy);
      });
    const inventory = () => store.resourceInventory();
    const coldPool = new DockerColdPoolJournal(join(dirname(company.store.file), 'docker-pool-cold-recovery.jsonl'));
    const cpuCeilings = new DockerPoolCpuCeilingStore(
      join(dirname(company.store.file), 'docker-pool-cpu-ceiling.jsonl'),
      boxId
    );
    // The office's own in-place repairs of limits that a reload of the host's
    // service manager reset. One private journal beside the company store.
    const repairs = new DockerResourceRepairJournal(
      join(dirname(company.store.file), 'docker-resource-repair.jsonl'),
      boxId
    );
    const command = new PackagedDockerEngineCommand(),
      resources = new DockerContainedResources(command, store, {
        boxId,
        deployment: configuration.deployment,
        helperImageId: configuration.helperImageId,
        memoryHighHelperImageId: configuration.memoryHighHelperImageId,
        poolRestoreHelperImageId: configuration.poolRestoreHelperImageId,
        poolCpuHelperImageId: configuration.poolCpuHelperImageId,
        leafWriterHelperImageId: configuration.leafWriterHelperImageId,
        previousLeafWriterHelperImageIds: configuration.previousLeafWriterHelperImageIds,
        requireColdPoolIdle: () => coldPool.requireIdle(),
        repairs,
        approvedPoolCpuMax: () => cpuCeilings.acceptedCpuMax(),
        selectedWorkerContainerIds:()=>dockerPlanWorkerContainerIds(inventory,this.#planMoves,()=>{if(!this.current())throw new DockerEmployeeContinuationError('DOCKER_CONTINUATION_RUNTIME_CHANGED');}),
        retainedPoolConfigurationTasks: () =>
          store.retainedPoolConfigurationTasks(
            'reverie-boxed-anchor-' + boxId.slice(0, 32), configuration.helperImageId, boxId
          ),
      }, revisions);
    // The image's own profile for every laptop made from now on. An image without one makes laptops as before.
    const laptopSeccomp = readLaptopSeccomp();
    // Which image laptops are made from: the configured one when an agent can run in it, else the last one that
    // worked (docker-laptop-image-selection.ts). Everything below that makes a laptop reads it at each use.
    const laptopImages = new DockerLaptopImageSelection({
      command,
      configured: { imageId: configuration.workerImageId, clientManifestDigest: configuration.clientManifestDigest },
      record: new DockerLaptopImageRecord(dirname(company.store.file)),
      used: () =>
        store
          .resourceInventory()
          .filter((row) => row.phase === 'provider-issued' || row.phase === 'ready')
          .map((row) => ({
            imageId: row.workerImage.imageId,
            clientManifestDigest: row.workerImage.clientManifestDigest,
          })),
      runtimeCurrent: () => {
        if (!this.current()) throw new DockerEmployeeContinuationError('DOCKER_CONTINUATION_RUNTIME_CHANGED');
      },
      tell: (text) => this.#ownerNotice?.(text) === true,
    });
    // The configured laptop image stays an accepted source while laptops are made from another one: a laptop or an
    // unused source that was made from it is then read as one of an image no longer in use, which the office
    // rebuilds, and not as a container of an image it has never heard of.
    const laptopSources = Object.freeze([...new Set([...configuration.sourceImageIds, configuration.workerImageId])]);
    const engine = new DockerEmployeeEngine(
      command,
      configuration.deployment,
      resources,
      {
        get imageId() {
          return laptopImages.effective().imageId;
        },
        get clientManifestDigest() {
          return laptopImages.effective().clientManifestDigest;
        },
        sourceImageIds: laptopSources,
        usable: () => laptopImages.require(),
        confirmed: (image) => laptopImages.confirmed(image),
        withoutTools: (imageId) => laptopImages.withoutTools(imageId),
        ...(configuration.workerGpu ? { workerGpu: configuration.workerGpu } : {}),
        ...(laptopSeccomp ? { laptopSeccomp } : {}),
      },
      store,
      configuration.helperImageId,
      boxId,
      dockerProviderModeReader(company, ctx.store),
      (row, digest) => {
        const recordDigest = dockerContinuationDigest(row);
        const current = () => {
          if (!this.current() || row.version === 3 || !row.destination ||
            !['provider-issued', 'ready'].includes(row.phase) ||
            dockerContinuationDigest(store.record(row.employeeId)) !== recordDigest ||
            !store.existingSubject(row.employeeId, row))
            throw Error('Original published worker credential binding changed');
          return true;
        };
        current();
        return this.authentication.matchesIssuedDigest({
          employeeId: row.employeeId,
          owner: row.owner,
          sessionId: row.request.sessionId,
          sessionGeneration: row.request.sessionGeneration,
          containerId: row.destination!.containerId,
          credentialId: row.credentialId,
        }, digest, current);
      },
      (row) => {
        if (
          !this.current() ||
          row.version !== 3 ||
          row.phase !== 'ready' ||
          !store.existingSubject(row.employeeId, row)
        )
          throw Error('Canonical published plan replacement changed');
      }
    );
    const provider = new DockerEmployeeSessionProvider(
      store,
      ctx,
      configuration.apiUrl,
      (row, workingDir, current) => engine.observeCodexWorkspace(row, workingDir, current),
      undefined,
      (row) => this.#prepareLaunchSignIn(row.employeeId)
    );
    const service = new DockerEmployeeContinuation(
      store,
      engine,
      provider,
      {
        issue: (row, current) => {
          current();
          if (!this.current() || !row.destination) throw Error('Boxed identity custody changed');
          return this.authentication.issue(
            {
              employeeId: row.employeeId,
              owner: row.owner,
              sessionId: row.request.sessionId,
              sessionGeneration: row.request.sessionGeneration,
              containerId: row.destination.containerId,
              credentialId: row.credentialId,
            },
            () => {
              current();
              return this.current();
            }
          );
        },
      },
      (failure) => console.error('[docker-employee-continuation] recovery held', JSON.stringify(failure)),
      // Bound to the rebuild service made below; asked only once both exist.
      (employeeId) => absent.flightActive(employeeId) || firstLaptop.flightActive(employeeId)
    );
    const pool = new DockerPoolReconciliation(company,store,resources,()=>{
      if (!this.current()) throw new DockerEmployeeContinuationError('DOCKER_CONTINUATION_RUNTIME_CHANGED');
    }, coldPool);
    const resourceRevisions = new DockerResourceRevisionService(company, store, revisions, resources, engine);
    const cpuCeiling = new DockerPoolCpuCeiling(company, cpuCeilings, resources, boxId, () => {
      if (!this.current()) throw new DockerEmployeeContinuationError('DOCKER_CONTINUATION_RUNTIME_CHANGED');
    });
    // What the office itself has seen of the filesystem each employee's directories are on, and the owner's
    // standing answer for a device renumbering that this record cannot prove.
    const storageIdentity = new DockerStorageIdentityJournal(
      join(dirname(company.store.file), 'docker-storage-identity.jsonl')
    );
    // What the owner's grant accepted where the office held no record, apart from the office's own records, so
    // that `docker-storage-identity.jsonl` holds only what running laptops showed, in the form it always had.
    const storageGrants = new DockerStorageIdentityJournal(
      join(dirname(company.store.file), 'docker-storage-identity-granted.jsonl')
    );
    const recoveryHelper = configuration.recoveryHelperImageId
      ? new DockerWorkerReattachHelper(
          command,
          configuration.recoveryHelperImageId,
          () => this.#key.recoveryKey(),
          {
            granted: (owner) => company.view(owner).settings.acceptStorageRenumbering === true,
            identity: storageIdentity,
            grants: storageGrants,
          }
        )
      : undefined;
    // The in-place repair of a finished laptop's own limits that does not ask where its employee is. It stands
    // aside for every set-up step and rebuild of that employee, and they stand aside for it.
    const limits: DockerLaptopLimitUpkeep = new DockerLaptopLimitUpkeep({
      store,
      engine,
      busy: (employeeId): boolean =>
        service.flightActive(employeeId) || absent.flightActive(employeeId) || firstLaptop.flightActive(employeeId),
      // Bound later, by the server's composition. Until then the office cannot say, and a plan move's record is
      // left alone.
      openMoves: async (employeeId, owner) => {
        const moves = this.#absentPlanMoves;
        if (!moves) throw Error('The plan moves are not bound yet');
        return moves.openMoves(employeeId, owner);
      },
    });
    const absent: DockerAbsentReprovision = new DockerAbsentReprovision(
      company,
      store,
      command,
      {
        deployment: configuration.deployment,
        boxId,
        apiUrl: configuration.apiUrl,
        get workerImageId() {
          return laptopImages.effective().imageId;
        },
        sourceImageIds: configuration.sourceImageIds,
        requireUsableWorkerImage: () => laptopImages.require(),
      },
      {
        saved: (id) => ctx.store.getSession(id) ?? undefined,
        live: (id) => {
          const session = ctx.sessions.get(id);
          return session
            ? {
                inert: session.pid === null && session.runningTaskCount === 0 && !session.paneLifecycleInFlight,
                ...(session.docker?.continuation ? { container: session.docker.containerName } : {}),
              }
            : undefined;
        },
        // Only a viewer that is not starting or attaching can be the one a rebuild discards.
        blocked: (id, owner, discardingViewer) => {
          const viewer = discardingViewer ? ctx.sessions.get(id) : undefined;
          return ctx.store.dockerAbsentReprovisionBlocker(
            id,
            owner,
            viewer?.docker?.continuation && !viewer.paneLifecycleInFlight ? viewer : undefined
          );
        },
        viewerLaunchOwned: (id) => {
          const viewer = ctx.sessions.get(id);
          return !!viewer?.docker?.continuation && ctx.store.absentLaptopViewOwnsLaunch(viewer);
        },
        overrides: async (id) => {
          const saved = ctx.store.getSession(id);
          return saved
            ? clampEnvOverridesForOwner(
                saved.owner,
                (saved as { __envOverrides?: Record<string, string> }).__envOverrides
              )
            : undefined;
        },
        discard: (id) => ctx.discardPartiallyBuiltSession(id),
        ...(ctx.discardAbsentLaptopView
          ? { discardView: (id, absent) => ctx.discardAbsentLaptopView!(id, absent) }
          : {}),
        clear: (proof) => ctx.store.commitDockerAbsentReprovision(proof),
      },
      () => this.#absentPlanMoves,
      (employeeId) =>
        service.flightActive(employeeId) || limits.flightActive(employeeId) || firstLaptop.flightActive(employeeId),
      () => {
        if (!this.current()) throw new DockerEmployeeContinuationError('DOCKER_CONTINUATION_RUNTIME_CHANGED');
      },
      Date.now,
      () => this.#seatAccounts()
    );
    // The first laptop of a newly hired employee: the source a rebuild would make, from the hire's request instead
    // of a laptop record. The continuation then sets it up like every other laptop (docker-first-laptop.ts).
    const firstLaptop: DockerFirstLaptop = new DockerFirstLaptop({
      company,
      command,
      configuration: {
        deployment: configuration.deployment,
        boxId,
        apiUrl: configuration.apiUrl,
        get workerImageId() {
          return laptopImages.effective().imageId;
        },
        sourceImageIds: configuration.sourceImageIds,
        requireUsableWorkerImage: () => laptopImages.require(),
      },
      sessions: {
        saved: (id) => ctx.store.getSession(id) ?? undefined,
        live: (id) => {
          const session = ctx.sessions.get(id);
          return session
            ? { inert: session.pid === null && session.runningTaskCount === 0 && !session.paneLifecycleInFlight }
            : undefined;
        },
        overrides: async (id) => {
          const saved = ctx.store.getSession(id);
          return saved
            ? clampEnvOverridesForOwner(saved.owner, (saved as { __envOverrides?: Record<string, string> }).__envOverrides)
            : undefined;
        },
      },
      journal: new DockerFirstLaptopJournal(join(dirname(company.store.file), 'docker-first-laptop.jsonl'), boxId),
      busy: (employeeId) =>
        service.flightActive(employeeId) || absent.flightActive(employeeId) || limits.flightActive(employeeId),
      runtimeCurrent: () => {
        if (!this.current()) throw new DockerEmployeeContinuationError('DOCKER_CONTINUATION_RUNTIME_CHANGED');
      },
      seatAccounts: () => this.#seatAccounts(),
    });
    // The owner's cleanup of superseded helpers and laptop images. It reads the same records and
    // removes only through the same Engine port as every laptop workflow above.
    const leftovers = new DockerLeftoverCleanup(
      command,
      {
        deployment: configuration.deployment,
        boxId,
        workerImageId: configuration.workerImageId,
        // The image laptops are made from while the configured one cannot be used, and every image that could be:
        // never removed as a leftover.
        knownGoodImageIds: () => [
          laptopImages.effective().imageId,
          ...laptopImages.knownGoodImageIds(),
        ],
        sourceImageIds: configuration.sourceImageIds,
        helperImageIds: [
          configuration.helperImageId,
          configuration.goalMountHelperImageId,
          configuration.memoryHighHelperImageId,
          configuration.poolRestoreHelperImageId,
          configuration.poolCpuHelperImageId,
          configuration.leafWriterHelperImageId,
          configuration.recoveryHelperImageId,
          ...(configuration.previousLeafWriterHelperImageIds ?? []),
        ].filter((id): id is string => id !== undefined),
      },
      {
        records: () => company.store.view(),
        inFlight: (employeeId) =>
          service.flightActive(employeeId) ||
          absent.flightActive(employeeId) ||
          limits.flightActive(employeeId) ||
          firstLaptop.flightActive(employeeId),
        planMoves: () => this.#absentPlanMoves,
        runtimeCurrent: () => {
          if (!this.current() || company.store.publicationUnconfirmed)
            throw new DockerEmployeeContinuationError('DOCKER_CONTINUATION_RUNTIME_CHANGED');
        },
      }
    );
    this.#attached = {
      company,
      ctx,
      store,
      engine,
      provider,
      service,
      pool,
      limits,
      repairs,
      resourceRevisions,
      cpuCeiling,
      cpuReservation,
      leftovers,
      recoveryHelper,
      absent,
      firstLaptop,
      command,
      laptopImages,
    };
    // At start, before anyone asks for a laptop: the office reads its own laptop image and, where no agent can run
    // in it, settles on the last one that worked. Whatever this finds is logged; a failed read is made again at the
    // first laptop that is asked for.
    void laptopImages.resolve().catch(() => {
      console.warn('[docker] the laptop image could not be read from the container engine at start; it is read again when a laptop is made');
    });
  }
  /** Server composition only: one message in the owner's office room, true once it is posted. Until it is bound,
   * what the office decides about its laptop image is logged only and told when the decision is next looked at. */
  bindOwnerNotice(post: (text: string) => boolean): void {
    this.#ownerNotice = post;
  }
  /** Server composition only: the in-memory owner of the private move journal.
   * Until it is bound, an absent-laptop reprovision is refused. */
  bindPlanMoves(moves: DockerAbsentReprovisionPlanMoves): void {
    if (this.#absentPlanMoves && this.#absentPlanMoves !== moves) throw Error('Original plan move owner required');
    this.#absentPlanMoves = moves;
  }
  /** Server composition only: the plan account catalogue a plan move reads.
   * Until it is bound, a rebuilt laptop gets its seat folder and no sign-in. */
  bindSeatAccounts(plans: Pick<PlanService, 'account'>): void {
    if (this.#seatPlans && this.#seatPlans !== plans) throw Error('Original plan account service required');
    this.#seatPlans = plans;
  }
  /** Server composition only: the step that makes one laptop's copy of its plan sign-in current before an agent
   * is started in it. Until it is bound, an agent starts with the copy its laptop has. */
  bindLaunchSignIn(prepare: (employeeId: string) => Promise<void>): void {
    if (this.#launchSignIn && this.#launchSignIn !== prepare) throw Error('Original launch sign-in step required');
    this.#launchSignIn = prepare;
  }
  /** Bounded: a laptop that does not answer delays its agent's start by LAUNCH_SIGN_IN_WAIT_MS at most. */
  async #prepareLaunchSignIn(employeeId: string): Promise<void> {
    const prepare = this.#launchSignIn;
    if (!prepare) return;
    let timer: NodeJS.Timeout | undefined;
    try {
      await Promise.race([
        prepare(employeeId),
        new Promise<void>((resolve) => {
          timer = setTimeout(resolve, LAUNCH_SIGN_IN_WAIT_MS);
          timer.unref();
        }),
      ]);
    } finally {
      clearTimeout(timer);
    }
  }
  /** The office's signed-in copy of one plan account, captured exactly as a
   * plan move captures its target: held private files, re-verified on use.
   * An account that cannot be read that way is reported as not signed in. */
  #seatAccounts(): DockerAbsentReprovisionSeatAccounts | undefined {
    const plans = this.#seatPlans;
    if (!plans) return undefined;
    return {
      capture: async (profileId, provider, current) => {
        let snapshot: DockerPlanAccountSnapshot;
        try {
          snapshot = await DockerPlanAccountSnapshot.capture(plans, profileId, current);
        } catch (error) {
          current();
          if (error instanceof DockerEmployeeContinuationError && error.code === 'DOCKER_PLAN_ACCOUNT_UNCONFIRMED')
            return undefined;
          throw error;
        }
        if (snapshot.descriptor.provider !== provider) {
          snapshot.close();
          return undefined;
        }
        return snapshot;
      },
    };
  }
  /** Server composition only: one employee's running laptop as a holder of its plan's sign-in. The laptop is the
   * recorded destination of a finished set-up; the holder stops answering once that record names another
   * container or the runtime is no longer current. Nothing is read or written until the reconciler asks.
   * `launching`: also the laptop of a set-up that has its identity and starts its agent next, for the one pass
   * its launch asks for (`bindLaunchSignIn`). A plan replacement is never one: its move owns its sign-in. */
  signInHolder(
    employeeId: string,
    label: string,
    profileId: string,
    launching = false,
    provider: SignInProvider = 'anthropic'
  ): DockerLaptopSignInHolder | undefined {
    const a = this.#attached;
    if (!a || !this.current()) return undefined;
    const row = a.store.record(employeeId),
      containerId = row?.destination?.containerId;
    const phases = launching && row?.version !== 3 ? LAUNCHING_SIGN_IN_PHASES : SIGN_IN_PHASES;
    if (!row || !containerId || !phases.includes(row.phase)) return undefined;
    return new DockerLaptopSignInHolder(
      a.command,
      { id: laptopSignInHolderId(employeeId), label, containerId, profileId, provider },
      () =>
        this.current() &&
        this.#attached === a &&
        a.store.record(employeeId)?.destination?.containerId === containerId
    );
  }
  /** Server composition only: the hire's request for the first laptop of the employee it is making, keyed by the
   * session it made. Written before the employee is published; see docker-first-laptop-journal.ts. */
  async requestFirstLaptop(sessionId: string, owner: string | undefined): Promise<void> {
    const a = this.#attached;
    if (!a || !this.current()) throw new DockerEmployeeContinuationError('DOCKER_CONTINUATION_RUNTIME_CHANGED');
    await a.firstLaptop.request(sessionId, owner);
  }
  /** Server composition only: the office supervisor's laptop reads and steps. Each one is a call to the same
   * service the owner's route for that step calls, under the authority `DockerSupervisorLaptops` documents. */
  supervisorLaptops(
    office: Pick<DockerSupervisorLaptopDeps, 'holdInput'> = {}
  ): DockerSupervisorLaptops | undefined {
    const a = this.#attached;
    if (!a) return undefined;
    // Once, at office start: what the office can check of a stopped laptop's stored home with the recovery helper
    // image it is configured with. The same is shown on every employee (`supervisor.storedHomeCheck`).
    const said = (capability: 'none' | DockerVerifierCapability) =>
      console.log('[supervisor] stored home check: ' + DOCKER_STORED_HOME_CHECKS[capability]);
    if (a.recoveryHelper)
      void a.recoveryHelper
        .probe()
        .then(said)
        .catch(() => said('unknown'));
    else said('none');
    return new DockerSupervisorLaptops({
      ...office,
      log: (line) => console.log(line),
      clientFollows: (digest) => this.#clientFollows(digest),
      inspectLaptop: async (containerId) =>
        ownLaptop((JSON.parse(await a.command.run(['container', 'inspect', containerId])) as unknown[])[0]),
      company: a.company,
      store: a.store,
      engine: a.engine,
      service: a.service,
      pool: a.pool,
      limits: a.limits,
      absent: a.absent,
      firstLaptop: a.firstLaptop,
      gpu: a.engine.gpu,
      storage: {
        stopped: (row, current, layout) => a.engine.stoppedStorage(row, a.recoveryHelper, current, layout),
        capability: () => a.recoveryHelper?.capability() ?? 'none',
        ...(a.recoveryHelper
          ? {
              remember: (row: DockerEmployeeContinuationRecord, current: () => void) =>
                a.engine.rememberStorage(row, a.recoveryHelper!, current),
            }
          : {}),
      },
      moves: () => this.#absentPlanMoves,
      sessions: a.ctx.sessions,
      inputHeldOnRecord: (id) => a.ctx.store.getSession(id)?.terminalInputHeld === true,
      current: () => this.current() && this.#attached === a,
    });
  }
  registerRoutes(
    app: FastifyInstance,
    auth: { verifiedOwner(request: FastifyRequest): boolean; owner(request: FastifyRequest): string | undefined }
  ): void {
    const a = this.#attached;
    if (!a) throw Error('Boxed runtime is not attached');
    const requireCurrent = () => {
      if (!this.current()) throw new DockerOwnerStopDiagnosticError('DOCKER_OWNER_STOP_RUNTIME_CHANGED');
    };
    registerWorkerClientRoutes(app, () => this.#officeClient(), dockerWorkerIdentityOf);
    registerDockerResourceRevisionRoutes(app, a.resourceRevisions,
      guardDockerRuntimeOrigin({ ...auth, worker: dockerWorkerIdentityOf }, requireCurrent));
    registerDockerPoolCpuCeilingRoutes(
      app,
      a.cpuCeiling,
      guardDockerRuntimeOrigin({ ...auth, worker: dockerWorkerIdentityOf }, requireCurrent)
    );
    registerDockerCpuReservationRoutes(
      app,
      a.cpuReservation,
      guardDockerRuntimeOrigin({ ...auth, worker: dockerWorkerIdentityOf }, requireCurrent)
    );
    registerDockerLeftoverCleanupRoutes(
      app,
      a.leftovers,
      guardDockerRuntimeOrigin({ ...auth, worker: dockerWorkerIdentityOf }, requireCurrent)
    );
    registerDockerOwnerStopRoutes(
      app,
      new DockerOwnerStopDiagnostic(a.company, requireCurrent),
      guardDockerRuntimeOrigin({ ...auth, worker: dockerWorkerIdentityOf }, requireCurrent)
    );
    registerDockerEmployeeContinuationRoutes(
      app,
      a.company,
      a.store,
      a.service,
      guardDockerRuntimeOrigin({ ...auth, worker: dockerWorkerIdentityOf }, () => {
        if (!this.current()) throw new DockerEmployeeContinuationError('DOCKER_CONTINUATION_RUNTIME_CHANGED');
      }),
      readLegacyDockerPolicyProposal,
      a.pool,
      a.recoveryHelper,
      a.absent,
      a.limits
    );
  }
  /** Server composition only. Inert until the API supplies its genuine captured
   * requester; no request body selects Engine, paths, accounts or commands. */
  planMoveActor(plans:PlanService,moves:PlanMoveStore,chat:ChatroomService):DockerPlanMoveActor|undefined{
    const a=this.#attached;if(!a||!this.current())return;
    if(!(moves instanceof PlanMoveStore)||(this.#planMoves&&this.#planMoves!==moves))throw Error('Original private plan journal required');this.#planMoves=moves;
    const current=()=>{if(!this.current()||this.#attached!==a||a.company.store.publicationUnconfirmed)throw new DockerEmployeeContinuationError('DOCKER_CONTINUATION_RUNTIME_CHANGED');};
    return new DockerPlanMoveActor({company:a.company,ctx:a.ctx,plans,moves,chat,store:a.store,engine:a.engine,provider:a.provider,configuration:this.selected.value,laptopImage:()=>a.laptopImages.effective(),boxId:dockerContinuationDigest({instanceId:this.#key.instanceId,deployment:this.selected.value.deployment}),approvedPoolCpuMax:()=>a.cpuCeiling.acceptedCpuMax(),authentication:this.authentication,revisions:a.resourceRevisions.revisions,repairs:a.repairs,current,renewPublishedView:(row,session,admitted)=>this.#renewPublishedPlanView(row,session,admitted),
      requireReconciledSourcePool: (row, admitted) => a.pool.requirePlanSourcePool(row, admitted),
      recoveryHelper: a.recoveryHelper,
      recoverPublishedPlanView: async (row, authDigest, admitted) => {
        const check = () => {
          admitted();
          current();
          if (row.version !== 3 || !a.store.existingSubject(row.employeeId, row))
            throw new DockerEmployeeContinuationError('DOCKER_CONTINUATION_PROVIDER_VIEW_CHANGED');
        };
        check();
        if (!a.recoveryHelper) return;
        const policy = a.store.policy(row.employeeId);
        const policyDigest = dockerContinuationDigest(policy);
        const view = await a.engine.captureReattachedProviderView(row, policy, a.recoveryHelper, () => {
          check();
          if (dockerContinuationDigest(a.store.policy(row.employeeId)) !== policyDigest)
            throw new DockerEmployeeContinuationError('DOCKER_CONTINUATION_REATTACH_POLICY_UNCONFIRMED');
        }, authDigest);
        return view === 'stopped' ? undefined : view;
      },
      retain:actor=>this.#planActors.add(actor)});
  }
  /** Separate from wake/restore: only fixed metadata/kernel reads, never a viewer or launch. */
  providerHealthObserver(changed: () => void): DockerProviderHealth {
    const a = this.#attached;
    if (!a) throw Error('Boxed runtime is not attached');
    return new DockerProviderHealth({
      employees: () => a.company.registeredEmployees(),
      employeeForSession: (sessionId, owner) => a.company.employeeForSession(sessionId, owner),
      active: () => this.current() && !a.company.store.publicationUnconfirmed,
      changed,
      observe: async (employee, requireHealthCurrent) => {
        const binding = employee.dockerBinding,
          row = a.store.record(employee.id);
        if (!binding || !row) throw Error('Original Docker provider binding unavailable');
        const rowDigest = dockerContinuationDigest(row);
        let revoked = false;
        const current = () => {
          if (revoked) throw Error('Original Docker provider health changed');
          try {
            // The health observer rechecks the complete employee and Docker
            // binding. The engine additionally requires the original continuation.
            requireHealthCurrent();
            const subject = a.store.existingSubject(employee.id, row);
            if (
              !this.current() ||
              !subject ||
              subject.owner !== employee.owner ||
              subject.sessionId !== binding.sessionId ||
              subject.sessionGeneration !== binding.sessionGeneration ||
              dockerContinuationDigest(a.store.record(employee.id)) !== rowDigest
            )
              throw Error('Original Docker provider health changed');
          } catch (error) {
            revoked = true;
            throw error;
          }
        };
        current();
        const proof = await a.engine.captureProviderHealth(row, binding, current);
        current();
        return proof;
      },
    });
  }
  async #observeRunningProviderView(
    a: Attached, row: DockerEmployeeContinuationRecord, binding: DockerEmployeeBinding, current: () => void
  ) {
    const observed = await this.#observeProvider(a, row, binding, current);
    return observed === 'stopped' ? undefined : observed;
  }
  async #observeProvider(
    a: Attached,
    row: DockerEmployeeContinuationRecord,
    binding: DockerEmployeeBinding,
    current: () => void
  ) {
    current();
    try {
      const seen = await a.engine.observeDestination(row);
      current();
      if (seen?.state === 'stopped' && seen.original?.containerId === binding.containerId) return 'stopped' as const;
      if (seen?.state === 'running' && seen.provider.kind === 'running' &&
        seen.provider.operationId === binding.operationId && seen.provider.sessionId === binding.sessionId &&
        a.engine.existingResourcePolicyCurrent(row, seen.resources))
        return await a.engine.captureProviderView(row, current);
    } catch (cause) {
      current();
      if (!a.recoveryHelper) throw cause;
    }
    if (!a.recoveryHelper) return;
    const policy = a.store.policy(row.employeeId), policyDigest = dockerContinuationDigest(policy);
    const policyCurrent = () => {
      current();
      if (dockerContinuationDigest(a.store.policy(row.employeeId)) !== policyDigest)
        throw Error('Boxed recovery resource policy changed');
    };
    return a.engine.captureReattachedProviderView(row, policy, a.recoveryHelper, policyCurrent);
  }
  /** Reobserve the current boxed destination of an already-stopped legacy move.
   * This supplies only the live view fence for journal settlement. */
  async verifyBoxedLegacyTarget(record: Readonly<PlanMoveRecord>, authorized: () => void): Promise<() => void> {
    authorized();
    const a = this.#attached;
    const employee = a?.company.employeeForSession(record.newSession ?? '', record.owner);
    const row = employee && a?.store.record(employee.id);
    const binding = employee?.dockerBinding;
    const session = employee && a?.ctx.sessions.get(employee.sessionId);
    if (
      !a || !employee || !row || !binding || !session?.docker?.continuation ||
      record.dockerReplacement || record.resourceIntent || record.purpose ||
      !record.sourceStopRequested || record.sourceCleanupVerified !== true ||
      record.phase !== 'recovery-required' || record.newSession === record.oldSession ||
      employee.id !== record.employeeId || session.subscriptionProfile?.id !== record.toAccount
    ) throw new PlanMoveError('The original boxed destination is unavailable', 409);
    const bindingDigest = dockerContinuationDigest(binding);
    const current = () => {
      authorized();
      const live = a.company.employeeForSession(session.id, record.owner);
      const subject = a.store.existingSubject(employee.id, row);
      if (
        this.#attached !== a || !this.current() || a.company.store.publicationUnconfirmed ||
        !live || live.id !== employee.id || live.onVacation || !live.desiredRunning || live.bindingMigration ||
        !subject || subject.sessionGeneration !== binding.sessionGeneration ||
        dockerContinuationDigest(live.dockerBinding ?? null) !== bindingDigest ||
        a.ctx.sessions.get(session.id) !== session || session.pid === null || session.paneExit ||
        session.providerInputHeld || session.terminalInputHeld ||
        !session.dockerContinuationViewCurrent || session.subscriptionProfile?.id !== record.toAccount
      ) throw new PlanMoveError('The original boxed destination changed', 409);
    };
    current();
    const view = await this.#observeRunningProviderView(a, row, binding, current);
    if (!view) throw new PlanMoveError('The original boxed destination is unconfirmed', 409);
    const fence = () => {
      current();
      view.require(session.id, session.docker!);
      current();
    };
    fence();
    return fence;
  }
  /** Read-only native observation plus one attach-only website client repair.
   * No resource convergence, provider installation or generic wake is admitted. */
  async reconnectViewer(employeeId: string, expected: { sessionId: string; sessionGeneration: number },
    owner: string | undefined, admitted: () => boolean, revalidateMove?: () => Promise<boolean>
  ): Promise<'connected' | 'unconfirmed' | 'unavailable'> {
    traceViewerCheck(expected.sessionId, 'begin');
    const a = this.#attached;
    if (!a || !this.current()) return 'unavailable';
    const employee = a.company.registeredEmployees().find(value => value.id === employeeId && value.owner === owner);
    const row = employee && a.store.record(employee.id), binding = employee?.dockerBinding;
    const session = employee && a.ctx.sessions.get(employee.sessionId);
    if (!employee || !row || !binding || !session || !session.docker?.continuation ||
      employee.sessionId !== expected.sessionId || employee.sessionGeneration !== expected.sessionGeneration ||
      !['ready', 'provider-issued'].includes(row.phase)) return 'unavailable';
    const rowDigest = dockerContinuationDigest(row), bindingDigest = dockerContinuationDigest(binding);
    const saved = a.ctx.store.getSession(employee.sessionId);
    if (!saved) return 'unavailable';
    const source = row.version === 1 ? dockerEmployeeProviderSourceDigest(employee, saved) : row.providerSourceDigest;
    const end = performance.now() + 25_000;
    let publication: 'preparing' | 'published' | 'failed' = 'preparing';
    const published = () => publication === 'published';
    let revoked = false;
    const current = () => {
      if (revoked) throw Error('Original Docker viewer repair changed');
      const live = a.company.registeredEmployees().find(value => value.id === employeeId);
      const subject = a.store.existingSubject(employeeId, row);
      if (publication === 'failed' ||
        (publication === 'preparing' && (!admitted() || performance.now() >= end)) ||
        !this.current() || a.company.store.publicationUnconfirmed ||
        !live || !subject || live.owner !== owner || subject.owner !== owner || live.onVacation ||
        live.desiredRunning !== true || live.bindingMigration || live.sessionId !== expected.sessionId ||
        live.sessionGeneration !== expected.sessionGeneration || subject.sessionId !== expected.sessionId ||
        subject.sessionGeneration !== expected.sessionGeneration || a.ctx.sessions.get(expected.sessionId) !== session ||
        session.owner !== owner || dockerContinuationDigest(live.dockerBinding) !== bindingDigest ||
        dockerContinuationDigest(a.store.record(employeeId)) !== rowDigest ||
        dockerEmployeeProviderSourceDigest(live, { ...saved, ...session.providerRecipeState() }) !== source) {
        revoked = true;
        traceViewerCheck(expected.sessionId, subject ? 'binding' : 'missing-subject');
        throw Error('Original Docker viewer repair changed');
      }
    };
    const allowed = () => { try { current(); return true; } catch { return false; } };
    const capture = async () => {
      current();
      traceViewerCheck(expected.sessionId, 'move');
      if (revalidateMove && !await revalidateMove()) throw Error('Original Docker viewer move hold changed');
      current();
      traceViewerCheck(expected.sessionId, 'provider');
      const view = await this.#observeRunningProviderView(a, row, binding, current);
      current();
      if (!view) throw Error('Original Docker provider is unconfirmed');
      return view;
    };
    try {
      const view = await capture();
      const repaired = await Session.prototype.reconnectDockerContinuationView.call(session, view, allowed, capture, () => {
        current();
        publication = 'published';
      });
      if (repaired && published() && allowed()) return 'connected';
      publication = 'failed';
      return 'unconfirmed';
    } catch { publication = 'failed'; return 'unconfirmed'; }
  }
  /** Server-private read renewal; a request cannot choose an Engine or a fallback effect. */
  async #renewPublishedPlanView(row: DockerEmployeeContinuationRecord, session: Session, admitted: () => void): Promise<void> {
    const a = this.#attached;
    if (!a || row.version !== 3 || row.phase !== 'ready') throw Error('Original published plan reader required');
    await renewExistingDockerProviderView({
      company: a.company, store: a.store, engine: a.engine, sessions: a.ctx.sessions,
      saved: id => a.ctx.store.getSession(id),
      runtimeCurrent: () => {
        if (!this.current() || this.#attached !== a) throw Error('Boxed runtime changed');
      },
      observeRunningView: (observedRow, observedBinding, current) =>
        this.#observeRunningProviderView(a, observedRow, observedBinding, current),
    }, row, session, () => {admitted(); return true;});
    admitted();
  }
  /** Normal wake attaches only an actually matching already-running provider.
   * Missing containers/provider ACKs remain explicitly held; no local/native fallback. */
  async wake(employee: CompanyEmployee, allowed: () => boolean): Promise<boolean> {
    return (await this.attachExistingEmployee(employee, allowed)) === 'attached';
  }
  /** A current terminal on the running provider of this binding: an Engine-observed view, or the pane through which
   * this office process launched exactly this binding's provider (a continuation leaves no separate view to renew). */
  #currentViewer(actual: unknown, binding: DockerEmployeeBinding): boolean {
    return actual instanceof Session &&
      (actual.dockerContinuationViewCurrent || actual.dockerContinuationLaunchedFor(binding)) &&
      actual.pid != null && !actual.paneExit && !actual.providerInputHeld &&
      !actual.terminalInputHeld && actual.docker?.containerName === binding.containerId;
  }
  async attachExistingEmployee(employee: CompanyEmployee, allowed: () => boolean): Promise<DockerWakeOutcome> {
    const a = this.#attached;
    if (!a) throw Error('Boxed runtime is not attached');
    const row = a.store.record(employee.id),
      binding = employee.dockerBinding;
    if (!row || !binding || !['ready', 'provider-issued'].includes(row.phase)) return 'unconfirmed';
    let publication: 'preparing' | 'published' | 'failed' = 'preparing';
    const current = () => {
      const subject = a.store.existingSubject(employee.id, row);
      const live = a.company.store.view().employees.find((value) => value.id === employee.id);
      if (
        !this.current() ||
        publication === 'failed' || (publication === 'preparing' && !allowed()) ||
        !live ||
        live.owner !== employee.owner ||
        dockerContinuationDigest(live.dockerBinding) !== dockerContinuationDigest(binding) ||
        dockerContinuationDigest(a.store.record(employee.id)) !== dockerContinuationDigest(row) ||
        !subject ||
        subject.onVacation ||
        subject.desiredRunning !== true ||
        subject.sessionId !== binding.sessionId ||
        subject.sessionGeneration !== binding.sessionGeneration
      )
        throw Error('Boxed wake binding changed');
    };
    try {
    current();
    try { await a.resourceRevisions.converge(employee.id, current); }
    catch { current(); } // A pending desired revision never replaces fresh original/view admission.
    current();
    const actual = a.ctx.sessions.get(employee.sessionId);
    const offer = boxedRecoveryOffer(dirname(a.company.store.file), employee.sessionId);
    const adopt = (session: Session, view: DockerEmployeeProviderView, admitted: () => void) => {
      if (!offer) throw Error('Original boxed recovery offer is unavailable');
      return a.ctx.store.commitBoxedRecoveryAdoption(session, offer,
        () => Session.prototype.adoptBoxedRecoveryView.call(session, view, JSON.parse(offer) as BoxedRecoveryOffer),
        () => {
          admitted();
          if (a.ctx.sessions.get(employee.sessionId) !== session || a.company.store.publicationUnconfirmed)
            throw Error('Original boxed recovery Session changed');
        });
    };
    if (!offer && this.#currentViewer(actual, binding)) { publication = 'published'; return 'attached'; }
    if (actual instanceof Session && actual.pid !== null && (offer || !actual.dockerContinuationViewCurrent)) {
      await renewExistingDockerProviderView({
        company: a.company, store: a.store, engine: a.engine, sessions: a.ctx.sessions,
        saved: id => a.ctx.store.getSession(id),
        runtimeCurrent: () => {
          if (!this.current() || this.#attached !== a) throw Error('Boxed runtime changed');
        },
        observeRunningView: (observedRow, observedBinding, admitted) =>
          this.#observeRunningProviderView(a, observedRow, observedBinding, admitted),
      }, row, actual, () => {current(); return true;}, () => {publication = 'published';},
        offer ? (view, admitted) => adopt(actual, view, admitted) : undefined);
      publication = 'published';
      return 'attached';
    }
    const view = await this.#observeProvider(a, row, binding, current);
    current();
    if (!view || view === 'stopped') { publication = 'failed'; return view ?? 'unconfirmed'; }
    await a.provider.attach(row, binding, current, view);
    current();
    const restored = a.ctx.sessions.get(employee.sessionId);
    if (offer && restored instanceof Session) await adopt(restored, view, current);
    publication = 'published';
    return 'attached';
    } catch (cause) {
      publication = 'failed';
      throw cause;
    }
  }
  /** Restore a viewer of a current running provider, independently of auto-wake.
   * Ready or retained-issued records are only correlation: fresh physical proof is required.
   * Only a separately approved resource-helper phase may create its leaf writer.
   * No branch creates a destination, launches a provider, or releases a paid disk fence.
   */
  /** Separate resource-default convergence precedes read-only provider attachment. */
  #convergeResources(): ReturnType<DockerResourceRevisionService['convergeAll']> {
    if (this.#resourceConvergence) return this.#resourceConvergence;
    const a = this.#attached;
    if (!a) throw Error('Boxed runtime is not attached');
    const current = () => { if (!this.current()) throw new DockerEmployeeContinuationError('DOCKER_CONTINUATION_RUNTIME_CHANGED'); };
    const work = a.resourceRevisions.convergeAll(current).finally(() => { this.#resourceConvergence = undefined; });
    this.#resourceConvergence = work; return work;
  }
  #startResourceConvergence(): void {
    if (this.#resourceTimer || !this.current()) return;
    this.#resourceTimer = setInterval(() => {
      if (this.#resourceTick || this.#restoring || !this.current()) return;
      if (this.#quietSkips > 0) { this.#quietSkips--; return; }
      this.#resourceTick = this.#reconcileTick().catch(() => {
        // A failed observation grants no authority. The next tick reads fresh state.
      }).finally(() => { this.#resourceTick = undefined; });
    }, 10_000);
    this.#resourceTimer.unref();
  }
  async #reconcileTick(): Promise<void> {
    const a = this.#attached;
    if (!a) return;
    const reports = new Map(this.restorationReports.map(report => [report.employeeId, report]));
    this.#tick++;
    // An approved group CPU ceiling the kernel no longer shows (the host restarted) is put back: on the first
    // pass and every thirtieth after it. A refusal changes nothing and is read again then.
    if (this.#tick % 30 === 1) await a.cpuCeiling.reconcile().catch(() => undefined);
    // A laptop image the office fell back from, or holds for, is looked at again on its own schedule: the hold ends
    // by itself once a usable image is on the host. A decision that stands costs nothing here.
    void a.laptopImages.resolve().catch(() => undefined);
    let converged = true;
    const results = await this.#convergeResources().catch((error: unknown) => {
      if (!this.current()) throw error;
      converged = false;
      return [];
    });
    const changed = new Set(results.flatMap(result => result.status === 'fulfilled' &&
      (result.value.state === 'observed' || result.value.state === 'applied') ? [result.value.employeeId] : []));
    const keep = new Map<string, DockerExistingViewRestoration>();
    for (const employee of a.company.store.view().employees) {
      const report = reports.get(employee.id);
      if (!employee.dockerBinding || !report || changed.has(employee.id)) continue;
      if (boxedRecoveryOffer(dirname(a.company.store.file), employee.sessionId)) continue;
      if (report.state === 'attached') {
        if (this.#currentViewer(a.ctx.sessions.get(employee.sessionId), employee.dockerBinding))
          keep.set(employee.id, report);
      } else if (report.code === 'DOCKER_CONTINUATION_ORIGINAL_ATTEMPT_PENDING') {
        const phase = a.store.record(employee.id)?.phase;
        if (phase !== 'ready' && phase !== 'provider-issued') keep.set(employee.id, report);
      } else if ((this.#viewerRetries.get(report)?.due ?? 0) > this.#tick) keep.set(employee.id, report);
    }
    const after = await this.#restore(keep);
    // Each pass inspects every laptop against every other one. When a pass changed nothing and every wanted
    // viewer is attached, wait three intervals before the next instead of repeating it every ten seconds.
    this.#quietSkips = converged && changed.size === 0 && results.every(result => result.status === 'fulfilled') &&
      after.every(report => report.state === 'attached') ? 2 : 0;
  }
  restoreStartupViews(options: {
    current: () => boolean;
    settled: (sessionId: string) => void;
    restored: () => void;
    retrying: (error: unknown, delayMs: number) => void;
  }): Promise<void> | null | undefined {
    const current = () => options.current() && this.current();
    const settled = (sessionId: string) => {
      if (current()) options.settled(sessionId);
    };
    const completion = this.#initialViewerRestore.start(async (delayMs) => {
      if (!current()) return 'retired';
      try {
        await this.restoreExistingViews({ settled });
      } catch (error) {
        if (!current()) return 'retired';
        options.retrying(error, delayMs);
        return 'retry';
      }
      if (!current()) return 'retired';
      options.restored();
      return 'settled';
    });
    // Reserve the initial viewers before Office chat delivery starts.
    if (completion && current()) this.#markViewsPending();
    return completion;
  }

  /**
   * Attach the office's terminals to the laptops that run, one laptop after the other, each bounded by
   * `deadlineMs`. The office starts it in the background: until an employee's turn has come and gone,
   * `viewRestoring` says so, and chat delivery, the supervisor, the plan fallback and the crash wake leave that
   * employee alone (and only that employee). `settled` is told each session whose turn is over.
   */
  restoreExistingViews(
    options: { readonly settled?: (sessionId: string) => void; readonly deadlineMs?: number } = {}
  ): Promise<readonly DockerExistingViewRestoration[]> {
    if (this.#startupCanary) {
      return this.#startupCanary.then(() => this.#restoreAllViews(options));
    }
    return this.#restoreAllViews(options);
  }

  #restoreAllViews(
    options: { readonly settled?: (sessionId: string) => void; readonly deadlineMs?: number }
  ): Promise<readonly DockerExistingViewRestoration[]> {
    this.#markViewsPending();
    if (options.settled) this.#viewSettled = options.settled;
    return this.#restore(undefined, options.deadlineMs);
  }

  #markViewsPending(): void {
    const a = this.#attached;
    if (a && !this.#restoring)
      for (const employee of a.company.store.view().employees)
        if (wantsView(employee) && !a.company.employeeRuntimeOccupied(employee.sessionId))
          this.#viewPending.add(employee.id);
  }

  verifyStartupEmployeeCanary(): Promise<DockerExistingViewRestoration & { state: 'attached' }> {
    this.#startupCanary ??= this.#verifyStartupEmployeeCanary();
    return this.#startupCanary;
  }

  async #verifyStartupEmployeeCanary(): Promise<DockerExistingViewRestoration & { state: 'attached' }> {
    const attached = this.#attached;
    const moves = this.#absentPlanMoves;
    if (!attached || !moves || !this.current() || this.#restoring || this.#attaching.size ||
        this.#restorationReports.length > 0) {
      throw Error('Startup employee canary requires the original Office before terminal restoration');
    }
    const employees = employeeStartupOrder(attached.company.store.view().employees).filter(wantsView);
    for (const employee of employees) this.#viewPending.add(employee.id);
    // The saved row selects a candidate. The registered live pane supplies the proof.
    for (const employee of employees) {
      const saved = attached.ctx.store.getSession(employee.sessionId);
      const row = attached.store.record(employee.id);
      if (!saved || saved.owner !== employee.owner || saved.status !== 'idle' || saved.paneExit ||
          saved.providerDispatchHeld || saved.terminalInputHeld || saved.viewerInputHeld ||
          !row || !SIGN_IN_PHASES.includes(row.phase)) continue;
      const hasOpenMove = async () =>
        (await moves.openMoves(employee.id, employee.owner, { includeHeldLegacy: true })).length > 0;
      if (await hasOpenMove()) continue;
      const report = await this.#attachStartupCanary(attached, employee, hasOpenMove);
      if (report.state !== 'attached') throw Error('Startup employee canary viewer unconfirmed');
      this.#viewDone(employee);
      return report;
    }
    throw Error('Startup employee canary requires an idle employee with no open plan move');
  }

  async #attachStartupCanary(
    attached: Attached,
    employee: CompanyEmployee & { dockerBinding: DockerEmployeeBinding },
    hasOpenMove: () => Promise<boolean>
  ): Promise<DockerExistingViewRestoration> {
    const base = this.#restorationSubject(employee);
    let expired = false;
    return this.#boundedView(employee, async (current) => {
      const allowed = () => current() && !expired && this.#restorationCurrent(attached, employee, base.bindingDigest);
      const report = await this.#restoreView(attached, employee, base, allowed);
      if (report.state === 'attached' &&
          (!allowed() || await hasOpenMove() || !(await this.#readStartupCanary(attached, employee, allowed)))) {
        throw Error('Startup employee canary lost its idle pane or plan move proof');
      }
      return report;
    }, STARTUP_CANARY_VIEW_DEADLINE_MS, () => {
      expired = true;
      return { ...base, state: 'held', code: 'DOCKER_CONTINUATION_EXISTING_VIEW_UNCONFIRMED' };
    });
  }

  async #readStartupCanary(
    attached: Attached,
    employee: CompanyEmployee & { dockerBinding: DockerEmployeeBinding },
    allowed: () => boolean
  ): Promise<boolean> {
    const { mux, sessions } = attached.ctx;
    const id = employee.sessionId;
    const session = sessions.get(id);
    const pane = mux.getSession(id);
    if (!(session instanceof Session) || !pane || !mux.observeProviderPane) return false;
    const samePane = mux.capturePaneRegistration?.(id, pane);
    const pid = pane.pid;
    const current = () => allowed() && samePane?.() === true && mux.getSession(id) === pane &&
      pane.pid === pid && sessions.get(id) === session && session.owner === employee.owner &&
      this.#currentViewer(session, employee.dockerBinding) && !session.paneLifecycleInFlight;
    if (!current()) return false;
    const frame = await mux.observeProviderPane(pane, true);
    return current() && frame?.before.state === 'live' && frame.before.pid === pid &&
      frame.after.state === 'live' && frame.after.pid === pid && typeof frame.screen === 'string' &&
      session.composerProvablyIdle(frame.screen);
  }
  /**
   * The office's terminal of this employee's laptop is still being attached after the office started. An attach past
   * its deadline no longer counts, whether or not it has returned: the employee is then one whose terminal is not
   * connected, for the supervisor's ordinary ladder (`viewer-lost`), never one that everything leaves alone forever.
   */
  viewRestoring(employeeId: string): boolean {
    return this.#viewPending.has(employeeId) || (this.#attaching.has(employeeId) && !this.#overdue.has(employeeId));
  }
  /** `viewRestoring` for the employee of this session. */
  viewRestoringSession(sessionId: string): boolean {
    if (!this.#viewPending.size && !this.#attaching.size) return false;
    const employee = this.#attached?.company.store.view().employees.find((value) => value.sessionId === sessionId);
    return !!employee && this.viewRestoring(employee.id);
  }
  /** This employee's turn in the first restore is over; `settled` hears of it once no attach of it runs either. */
  #viewDone(employee: Pick<CompanyEmployee, 'id' | 'sessionId'>): void {
    if (!this.#viewPending.delete(employee.id)) return;
    this.#viewIdle(employee);
  }
  #viewIdle(employee: Pick<CompanyEmployee, 'id' | 'sessionId'>): void {
    if (this.viewRestoring(employee.id)) return;
    try {
      this.#viewSettled?.(employee.sessionId);
    } catch {
      /* A listener's failure changes no restore. */
    }
  }
  #restore(
    keep?: ReadonlyMap<string, DockerExistingViewRestoration>,
    deadlineMs = VIEW_RESTORE_DEADLINE_MS
  ): Promise<readonly DockerExistingViewRestoration[]> {
    if (this.#restoring) return this.#restoring;
    const work = this.#restoreExistingViews(keep, deadlineMs).then((reports) => {
      this.#restoring = undefined; this.#startResourceConvergence(); return reports;
    }, (cause: unknown) => { this.#restoring = undefined; throw cause; });
    this.#restoring = work; return work;
  }
  #restorationSubject(employee: CompanyEmployee & { dockerBinding: DockerEmployeeBinding }) {
    return {
      employeeId: employee.id,
      sessionId: employee.sessionId,
      sessionGeneration: employee.sessionGeneration,
      operationId: employee.dockerBinding.operationId,
      bindingDigest: dockerContinuationDigest(employee.dockerBinding),
    };
  }

  #restorationCurrent(attached: Attached, employee: CompanyEmployee, bindingDigest: string): boolean {
    const live = attached.company.store.view().employees.find((value) => value.id === employee.id);
    return this.#attached === attached && this.current() && !!live && wantsView(live) &&
      live.owner === employee.owner && live.sessionId === employee.sessionId &&
      live.sessionGeneration === employee.sessionGeneration &&
      dockerContinuationDigest(live.dockerBinding) === bindingDigest;
  }

  async #restoreExistingViews(
    keep: ReadonlyMap<string, DockerExistingViewRestoration> | undefined,
    deadlineMs: number
  ): Promise<readonly DockerExistingViewRestoration[]> {
    const a = this.#attached;
    if (!a) throw Error('Boxed runtime is not attached');
    try { if (!keep) await this.#convergeResources(); }
    catch { if (!this.current()) throw new DockerEmployeeContinuationError('DOCKER_CONTINUATION_RUNTIME_CHANGED'); }
    const reports: DockerExistingViewRestoration[] = [];
    const previous = new Map(this.restorationReports.map(report => [report.employeeId, report]));
    // Order only (employee-startup-order.ts): each employee below is still attached or held on its own.
    for (const employee of employeeStartupOrder(a.company.store.view().employees)) {
      if (!wantsView(employee)) {
        this.#viewDone(employee);
        continue;
      }
      const retained = keep?.get(employee.id);
      if (retained && retained === previous.get(employee.id)) {
        reports.push(retained);
        continue;
      }
      const base = this.#restorationSubject(employee);
      const allowed = () => this.#restorationCurrent(a, employee, base.bindingDigest);
      // An attach given up at its deadline that has not returned: no second one is started beside it.
      const unreturned = this.#attaching.has(employee.id);
      let expired = false;
      try {
        reports.push(
          unreturned
            ? Object.freeze({ ...base, state: 'held', code: 'DOCKER_CONTINUATION_EXISTING_VIEW_UNCONFIRMED' })
            : await this.#boundedView(
                employee,
                (current) => this.#restoreView(a, employee, base, () => current() && !expired && allowed()),
                deadlineMs,
                () => {
                  expired = true;
                  return Object.freeze({ ...base, state: 'held', code: 'DOCKER_CONTINUATION_EXISTING_VIEW_UNCONFIRMED' });
                }
              )
        );
      } catch (cause) {
        if (!this.#restorationFailures.has(employee.id) && this.#restorationFailures.size < 64) {
          this.#restorationFailures.set(employee.id, cause);
          try {
            console.error(
              '[docker-employee-continuation] existing viewer held',
              JSON.stringify({ ...base, causes: dockerContinuationFailureCauses(cause) })
            );
          } catch {
            /* Reporting cannot change the held result or another employee's admission. */
          }
        }
        reports.push(Object.freeze({ ...base, state: 'held', code: 'DOCKER_CONTINUATION_EXISTING_VIEW_UNCONFIRMED' }));
      } finally {
        const notice = heldFirstNotice(employee, reports.at(-1), previous.get(employee.id));
        if (notice) console.warn('[docker-employee-continuation] ' + notice);
        this.#viewDone(employee);
      }
    }
    for (const id of [...this.#viewPending]) {
      const left = a.company.store.view().employees.find((value) => value.id === id);
      if (left) this.#viewDone(left);
      else this.#viewPending.delete(id);
    }
    for (const report of reports) {
      if (report.state !== 'held' || report.code === 'DOCKER_CONTINUATION_ORIGINAL_ATTEMPT_PENDING' ||
          this.#viewerRetries.has(report)) continue;
      const prior = previous.get(report.employeeId);
      const delay = prior?.state === 'held' && prior.code === report.code
        ? Math.min(12, (this.#viewerRetries.get(prior)?.delay ?? 1) * 2) : 1;
      this.#viewerRetries.set(report, { delay, due: this.#tick + delay });
    }
    this.#restorationReports = Object.freeze(reports);
    return this.#restorationReports;
  }
  /** One laptop's terminal, attached again from its laptop record. */
  async #restoreView(
    a: Attached,
    employee: CompanyEmployee,
    base: Omit<DockerExistingViewRestoration, 'state' | 'code'>,
    allowed: () => boolean
  ): Promise<DockerExistingViewRestoration> {
    await a.store.migrateProviderSource(employee.id, () => {
      if (!allowed()) throw Error('Boxed format migration custody changed');
    });
    const row = a.store.record(employee.id);
    if (!row || !['ready', 'provider-issued'].includes(row.phase))
      return Object.freeze({ ...base, state: 'held', code: 'DOCKER_CONTINUATION_ORIGINAL_ATTEMPT_PENDING' });
    const attached = await this.attachExistingEmployee(employee, allowed);
    return Object.freeze(
      attached === 'attached'
        ? { ...base, state: 'attached' }
        : { ...base, state: 'held', code: attached === 'stopped'
          ? 'DOCKER_CONTINUATION_DESTINATION_STOPPED' : 'DOCKER_CONTINUATION_EXISTING_PROVIDER_UNCONFIRMED' }
    );
  }
  /**
   * `attempt`, waited for at most `deadlineMs`; past it, `expire`'s held report. The attempt stays recorded as
   * running for this employee until it returns, whenever that is.
   */
  async #boundedView(
    employee: Pick<CompanyEmployee, 'id' | 'sessionId'>,
    attempt: (current: () => boolean) => Promise<DockerExistingViewRestoration>,
    deadlineMs: number,
    expire: () => DockerExistingViewRestoration
  ): Promise<DockerExistingViewRestoration> {
    const employeeId = employee.id;
    // An owner wake and a background restore need the same native session lease.
    // Publishing a restore while a wake owns it would invalidate that wake.
    const flight = this.#attached?.company.prepareWake(employeeId, employee.sessionId);
    if (!flight) return expire();
    const running = Promise.resolve().then(() => attempt(flight.current));
    this.#attaching.set(employeeId, running);
    void running
      .finally(() => {
        flight.finish();
        if (this.#attaching.get(employeeId) !== running) return;
        this.#attaching.delete(employeeId);
        this.#overdue.delete(employeeId);
        this.#viewIdle(employee);
      })
      .catch(() => {});
    let timer: ReturnType<typeof setTimeout> | undefined;
    const deadline = new Promise<DockerExistingViewRestoration>((resolve) => {
      timer = setTimeout(() => {
        console.warn(
          `[docker-employee-continuation] the terminal of employee ${employeeId} was not attached within ` +
            `${Math.round(deadlineMs / 1000)} s; it is held and tried again later`
        );
        if (this.#attaching.get(employeeId) === running) this.#overdue.add(employeeId);
        resolve(expire());
      }, deadlineMs);
      timer.unref?.();
    });
    try {
      return await Promise.race([running, deadline]);
    } finally {
      clearTimeout(timer);
    }
  }
  close(): void {
    this.#initialViewerRestore.close();
    if (this.#resourceTimer) clearInterval(this.#resourceTimer);
    this.#resourceTimer = undefined;
    const errors:unknown[]=[];
    for(const actor of this.#planActors){try{actor.close();}catch(error){errors.push(error);}}
    this.#planActors.clear();
    this.authentication.close();
    try { this.#attached?.resourceRevisions.revisions.close(); }
    catch (error) { errors.push(error); }
    try {
      this.#attached?.engine.close();
    } catch (error) {
      errors.push(error);
    }
    try {
      this.#key.close();
    } catch (error) {
      errors.push(error);
    }
    try {
      this.selected.close();
    } catch (error) {
      errors.push(error);
    }
    if (errors.length) throw new AggregateError(errors, 'Boxed runtime close is unconfirmed');
  }
}
/** What the office checks of a stopped laptop's stored home, by what its recovery helper image can do. */
export const DOCKER_STORED_HOME_CHECKS: Readonly<Record<'none' | DockerVerifierCapability, string>> = {
  none:
    'no recovery helper image is configured (recoveryHelperImageId), so nothing is checked: a stopped laptop is ' +
    'rebuilt by its recorded home path, as before this check existed.',
  full:
    'the recovery helper image reads what is mounted. A stopped laptop is rebuilt only on a confirmed home; a new ' +
    'device number is told from another directory, and the filesystem of each running laptop is recorded.',
  'compare-only':
    'the recovery helper image was built before the read of what is mounted existed. An unchanged home is ' +
    'confirmed. A changed one cannot be told apart (new device number or another directory) and is never rebuilt ' +
    'on, and no record of a filesystem is made. Configure an image built from this office’s source.',
  'image-missing':
    'the configured recovery helper image is not in the container engine. Nothing can be confirmed, so no stopped ' +
    'laptop is rebuilt until the image is loaded.',
  unknown:
    'the recovery helper image did not answer the probe. What it can do is found out at the first read; until a ' +
    'home is confirmed no stopped laptop is rebuilt.',
};
/**
 * Where the office records which laptop clients follow its own: beside the runtime key directory, never in it. The key
 * is current only while that directory is unchanged on disk, so a file written into it at the first
 * client ask revoked the whole runtime and every Docker action of the office until restart.
 */
export function dockerWorkerClientFollowersPath(runtimeDirectory: string): string {
  return join(dirname(runtimeDirectory), basename(runtimeDirectory) + '-worker-client-followers.json');
}
export function openDockerEmployeeRuntime(directory: string): DockerEmployeeRuntime | undefined {
  const mode = process.env.REVERIE_RUNTIME_BACKEND;
  if (mode === undefined) return;
  if (mode !== 'boxed-docker-v1') throw Error('Unsupported explicit runtime backend');
  if (isMultiUserMode()) throw Error('Boxed worker identity currently requires single-user mode');
  if (process.env.REVERIE_WORKER_SOCKET !== undefined || process.env.REVERIE_WORKER_VIEWER_SOCKET !== undefined)
    throw Error('Boxed runtime cannot combine native worker sockets');
  const selected = config();
  try {
    return new DockerEmployeeRuntime(runtimeOrigin, selected, directory);
  } catch (error) {
    try {
      selected.close();
    } catch (close) {
      throw new AggregateError([error, close], 'Boxed runtime acquisition failed');
    }
    throw error;
  }
}
