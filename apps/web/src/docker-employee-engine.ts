import { requireDockerEffectiveResourceProof } from './docker-contained-resource-controller.js';
import { dockerPlanDestinationEnvironment, DockerPlanInitialReceipt, DockerPlanLiveReceipt } from './docker-plan-install-data.js';
import {parseDockerPlanProtocol}from'./docker-plan-protocol.js';
import { parseBoxedConfigurationJson } from './docker-employee-policy-import.js';
import type { DockerVerifierFailure, DockerWorkerReattachHelper } from './docker-worker-reattach-helper.js';
import { DockerEmployeeContinuationError } from './docker-employee-continuation.js';
import { DockerPlanInstaller } from './docker-plan-installer.js';
import { dockerProviderHookPolicy } from './docker-employee-provider-hooks.js';
import { DOCKER_CODEX_WORKSPACE_PROGRAM, type DockerCodexWorkspace } from './docker-employee-codex-workspace.js';
import type { CompanyEmployee } from './company-types.js';
import { DockerEphemeralRestoration } from './docker-ephemeral-restoration.js';
import { ephemeralContinuationProjection, ephemeralPublishedProjection, type EphemeralJournal } from './docker-ephemeral-data.js';
import {
  DockerEmployeeCredentialInstaller,
  type DockerCredentialHome,
} from './docker-employee-credential-installer.js';
/** Fixed adapter for a new boxed destination; the old laptop is read-only.
 * Resource helpers earn fresh original FD/cgroup proof inside their owning port.
 */
import { parseWorkerCredentialReadback } from './worker-client-manifest.js';
import {
  DockerEmployeeStorage,
  probeDockerEmployeeStorage,
  type DockerEmployeeStorageObservation,
} from './docker-employee-storage.js';
import type { DockerContinuationTaskJournal } from './docker-continuation-task.js';
import { isDeepStrictEqual } from 'node:util';
import { z } from 'zod';
import {
  DockerEmployeePlanReplacementWorkRecord,
  DockerEmployeeBinding,
  DockerPlanReplacementNetworkIds,
  DockerEmployeeOriginal,
  DockerEmployeeResourcePolicy,
  DockerEmployeeWorkerImage,
  DockerEmployeeContinuationRecord,
  type DockerEmployeePool,
} from './docker-employee-continuation-data.js';
import {
  dockerContinuationDigest,
  type DockerContinuationEngine,
  type DockerContinuationSubject,
  type DockerContainerObservation,
} from './docker-employee-continuation.js';
import {
  DockerEmployeeInspect,
  boxedOriginal,
  historicalBoxedInspect,
  boxedMountConfiguration,
  boxedStorageMounts,
  dockerEngineRefuse as refuse,
} from './docker-employee-engine-data.js';
import type { DockerEngineCommand } from './docker-engine-command.js';
import { parseDockerProviderExit, type DockerProviderExit } from './docker-provider-exit.js';
import {
  gpuHostConfig,
  gpuWorkerEnvironment,
  workerGpuLabel,
  workerGpuWithheldLabel,
  type DockerWorkerGpu,
} from './docker-worker-gpu.js';
import { DockerWorkerGpuAvailability, dockerGpuRefusal } from './docker-worker-gpu-availability.js';
import {
  isSeccompOption,
  isSeccompUnconfined,
  laptopSeccompLabel,
  type DockerLaptopSeccomp,
} from './docker-laptop-seccomp.js';
import type { SessionDocker } from './types.js';
import { DOCKER_PROVIDER_VIEW_ENV, DOCKER_PROVIDER_VIEW_NO_TOOLS, DOCKER_PROVIDER_VIEW_PROGRAM, dockerProviderRuntimeArguments, dockerPlanProviderSelection } from './docker-employee-provider-view-native.js';
export { PackagedDockerEngineCommand, type DockerEngineCommand } from './docker-engine-command.js';
export interface DockerContainedResourceController {
  validate(original: DockerEmployeeOriginal, policy: DockerEmployeeResourcePolicy): Promise<void>;
  preparePool(row: DockerEmployeeContinuationRecord, requireCurrent: () => void): Promise<void>;
  observePool(row: DockerEmployeeContinuationRecord): Promise<DockerEmployeePool | null>;
  read(row: DockerEmployeeContinuationRecord): Promise<DockerEmployeeResourcePolicy | null>;
  configure(row: DockerEmployeeContinuationRecord, requireCurrent: () => void): Promise<void>;
  /** Records a started pool or leaf writer that is proved terminal and failed. No effect. */
  settleFailedWriter?(row: DockerEmployeeContinuationRecord, requireCurrent: () => void): Promise<void>;
  /** Re-applies one published laptop's own approved limits in place. */
  repairLeaf?(row: DockerEmployeeContinuationRecord, requireCurrent: () => void): Promise<'unchanged' | 'restored'>;
  existingPolicy?(row: DockerEmployeeContinuationRecord, actual: DockerEmployeeResourcePolicy): unknown;
  readExistingAfterHostRestart?(
    row: DockerEmployeeContinuationRecord,
    policy: DockerEmployeeResourcePolicy,
    current: () => void
  ): Promise<DockerEmployeeResourcePolicy>;
}
export interface DockerEmployeeImageConfiguration {
  readonly workerGpu?: DockerWorkerGpu;
  /** The office image's seccomp profile for every new laptop: per-task `perf` (docker-laptop-seccomp.ts). */
  readonly laptopSeccomp?: DockerLaptopSeccomp;
  /** The image new laptops are made from. An office that selects it (docker-laptop-image-selection.ts) answers with
   * its decision of the moment here and in `clientManifestDigest`; every use reads it again. */
  readonly imageId: string;
  readonly clientManifestDigest: string;
  /** Accepted actual source base image IDs. No runtime request can add a base. */
  readonly sourceImageIds: readonly string[];
  /**
   * Shows that image usable, deciding it first where that is still open: asked before a laptop is made and before
   * anything is given up for one. Refuses `DOCKER_CONTINUATION_WORKER_TOOLS_MISSING` while no laptop image in which
   * an agent can run exists. An office without it makes laptops from the configured image as before.
   */
  readonly usable?: () => Promise<unknown>;
  /** A laptop of this image answered the presence read. */
  readonly confirmed?: (image: { readonly imageId: string; readonly clientManifestDigest: string }) => void;
  /** A laptop of this image answered that it has no tmux. */
  readonly withoutTools?: (imageId: string) => void;
}
/** Where a boxed laptop sees the office's shared local model socket. */
export const BOXED_MODEL_SOCKET_DIRECTORY = '/run/reverie-model';
/** The in-laptop report of a provider that exited inside its launch window. */
function exitedProvider(output: string): DockerProviderExit | undefined {
  try {
    return parseDockerProviderExit(output);
  } catch {
    return refuse('DOCKER_CONTINUATION_PROVIDER_VIEW_CHANGED');
  }
}
const providerViewOrigin = Symbol('original Engine-observed Docker provider view');
/** What the read inside a laptop reports of work that is neither the agent nor part of the laptop itself. */
const laptopOtherWork = z
  .object({
    version: z.literal(1),
    purpose: z.literal('reverie-laptop-other-work-v1'),
    agent: z.boolean(),
    others: z.number().int().nonnegative().max(4194304),
    names: z.array(z.string().regex(/^[A-Za-z0-9._+?-]{1,16}$/)).max(5),
    cpuUsec: z.string().regex(/^[0-9]{1,20}$/).nullable(),
  })
  .strict();
/**
 * Whether processes of the laptop's user run outside the agent's own process tree and the laptop's fixed service
 * processes (the in-laptop program says exactly which those are), how many, the names of up to five, and what
 * the whole laptop has used of the CPU so far (`cpuUsedMs`, from its own cgroup; absent where the laptop cannot
 * read it). A plain fact: nothing is decided here.
 */
export interface DockerLaptopOtherWork {
  readonly otherWork: boolean;
  readonly processes: number;
  readonly names: readonly string[];
  /** Whether the agent's own pane process was found. */
  readonly agent: boolean;
  readonly cpuUsedMs?: number;
}
const providerPane = z
  .object({
    paneId: z.string().regex(/^%[0-9]{1,10}$/),
    panePid: z.number().int().positive().max(2147483647),
    paneStartTicks: z.string().regex(/^[1-9][0-9]{0,19}$/),
    hooks: z.discriminatedUnion('kind', [
      z.object({ kind: z.literal('none') }).strict(),
      z
        .object({
          kind: z.literal('generation'),
          generation: z.string().regex(/^[A-Za-z0-9_.:-]{1,256}$/),
        })
        .strict(),
    ]),
  })
  .strict();
export interface DockerEmployeeProviderViewDescriptor {
  readonly employeeId: string;
  readonly containerId: string;
  readonly imageId: string;
  readonly operationId: string;
  readonly sessionId: string;
  readonly sessionGeneration: number;
  readonly paneId: string;
  readonly panePid: number;
  readonly paneStartTicks: string;
  readonly mode: string;
  readonly hooks:
    | { readonly kind: 'none'; readonly mode: string }
    | { readonly kind: 'generation'; readonly generation: string };
  readonly clientManifestDigest: string;
  readonly planReplacement?: Readonly<{
    provider: 'anthropic' | 'openai';
    projectionDigest: string;
    runtimeNamespace?: 'session-v1';
  }>;
}
/** A private observer admission. It grants no provider creation or relaunch. */
export class DockerEmployeeProviderView {
  readonly #descriptor: Readonly<DockerEmployeeProviderViewDescriptor>;
  readonly #current: () => void;
  constructor(origin: symbol, descriptor: DockerEmployeeProviderViewDescriptor, current: () => void) {
    if (origin !== providerViewOrigin) throw Error('Original Engine provider view required');
    this.#descriptor = Object.freeze({
      ...descriptor,
      hooks: Object.freeze({ ...descriptor.hooks }),
      ...(descriptor.planReplacement ? { planReplacement: Object.freeze({ ...descriptor.planReplacement }) } : {}),
    });
    this.#current = current;
    Object.freeze(this);
  }
  get descriptor(): Readonly<DockerEmployeeProviderViewDescriptor> {
    return this.#descriptor;
  }
  require(sessionId: string, docker: SessionDocker): void {
    const value = this.#descriptor;
    this.#current();
    if (
      sessionId !== value.sessionId ||
      docker.containerName !== value.containerId ||
      docker.image !== value.imageId ||
      docker.owned !== false ||
      docker.engine !== 'docker' ||
      docker.context !== undefined ||
      docker.daemonHost !== 'unix:///run/reverie-engine/docker.sock' ||
      docker.continuation?.operationId !== value.operationId ||
      docker.continuation.sessionGeneration !== value.sessionGeneration ||
      docker.continuation.employeeId !== value.employeeId ||
      docker.continuation.clientManifestDigest !== value.clientManifestDigest ||
      !isDeepStrictEqual(docker.continuation.planReplacement, value.planReplacement) ||
      docker.extraExecArgs !== undefined ||
      docker.extraCreateArgs !== undefined ||
      docker.commands !== undefined
    )
      refuse('DOCKER_CONTINUATION_PROVIDER_VIEW_CHANGED');
    this.#current();
  }
}
Object.freeze(DockerEmployeeProviderView.prototype);
/** Use the original branded method, never a caller-supplied lookalike method. */
export function requireDockerEmployeeProviderView(view: unknown, sessionId: string, docker: SessionDocker): void {
  DockerEmployeeProviderView.prototype.require.call(view as DockerEmployeeProviderView, sessionId, docker);
}
const healthOrigin = Symbol('original Engine-observed Docker provider health');
export type DockerProviderObservation = 'live' | 'absent' | 'stopped';
/** Read-only proof: no view, launch, attach or input authority is exposed. */
export class DockerEmployeeProviderHealthProof {
  readonly #binding: DockerEmployeeBinding;
  readonly #view?: DockerEmployeeProviderView;
  constructor(
    origin: symbol,
    binding: DockerEmployeeBinding,
    private readonly employeeId: string,
    private readonly owner: string | undefined,
    private readonly observation: DockerProviderObservation,
    private readonly current: () => void,
    view?: DockerEmployeeProviderView
  ) {
    if (origin !== healthOrigin) throw Error('Original Docker provider health proof required');
    this.#binding = Object.freeze(structuredClone(binding));
    this.#view = view;
    Object.freeze(this);
  }
  require(employee: CompanyEmployee): DockerProviderObservation {
    this.current();
    const b = this.#binding;
    if (
      employee.id !== this.employeeId ||
      employee.owner !== this.owner ||
      employee.sessionId !== b.sessionId ||
      employee.sessionGeneration !== b.sessionGeneration ||
      dockerContinuationDigest(employee.dockerBinding) !== dockerContinuationDigest(b)
    )
      refuse('DOCKER_CONTINUATION_PROVIDER_HEALTH_CHANGED');
    if (this.observation === 'live') {
      DockerEmployeeProviderView.prototype.require.call(this.#view, b.sessionId, {
        engine: 'docker',
        containerName: b.containerId,
        image: b.imageId,
        owned: false,
        daemonHost: 'unix:///run/reverie-engine/docker.sock',
        continuation: {
          operationId: b.operationId,
          employeeId: this.employeeId,
          sessionGeneration: b.sessionGeneration,
          clientManifestDigest: this.#view!.descriptor.clientManifestDigest,
          ...(this.#view!.descriptor.planReplacement
            ? { planReplacement: this.#view!.descriptor.planReplacement }
            : {}),
        },
      } as SessionDocker);
    }
    this.current();
    return this.observation;
  }
}
Object.freeze(DockerEmployeeProviderHealthProof.prototype);
function rowSubject(row: DockerEmployeeContinuationRecord): DockerContinuationSubject {
  return {
    employeeId: row.employeeId,
    sessionId: row.request.sessionId,
    sessionGeneration: row.request.sessionGeneration,
    owner: row.owner,
    sourceDigest: row.sourceDigest,
    providerSourceDigest: row.version === 1 ? row.sourceDigest : row.providerSourceDigest,
    onVacation: false,
    desiredRunning: true,
  };
}
/** A replacement reads its retained old placement under the old SID. The target
 * subject above is used only for the new destination; neither is launch authority. */
function sourceSubject(row: DockerEmployeeContinuationRecord): DockerContinuationSubject {
  if (row.version !== 3) return rowSubject(row);
  const source = row.planReplacement.source;
  return {
    ...rowSubject(row),
    sessionId: source.binding.sessionId,
    sessionGeneration: source.binding.sessionGeneration,
    providerSourceDigest: source.providerSourceDigest,
  };
}
function networkEntries(raw: DockerEmployeeInspect): Array<readonly [string, string]> {
  try {
    const value = z
      .object({
        Networks: z.record(
          z.string().regex(/^[A-Za-z0-9][A-Za-z0-9_.-]{0,254}$/),
          z.object({ NetworkID: z.string().regex(/^(?:[a-f0-9]{64})?$/) }).passthrough()
        ),
      })
      .parse(raw.NetworkSettings);
    const entries = Object.entries(value.Networks).map(([name, endpoint]) => [name, endpoint.NetworkID] as const);
    if (entries.length < 1 || entries.length > 16) refuse('DOCKER_PLAN_NETWORKS_UNCONFIRMED');
    return entries;
  } catch {
    return refuse('DOCKER_PLAN_NETWORKS_UNCONFIRMED');
  }
}
function networkStopped(raw: DockerEmployeeInspect | null): DockerEmployeeInspect {
  if (
    !raw ||
    raw.State.Running ||
    raw.State.Pid !== 0 ||
    !['created', 'exited'].includes(String(raw.State.Status)) ||
    raw.HostConfig.AutoRemove !== false ||
    (!isDeepStrictEqual(raw.HostConfig.RestartPolicy, {
      Name: 'no',
      MaximumRetryCount: 0,
    }) &&
      !isDeepStrictEqual(raw.HostConfig.RestartPolicy, { Name: 'no' }))
  )
    refuse('DOCKER_PLAN_NETWORK_SOURCE_CHANGED');
  return raw;
}
/** Incarnation/status fields, excluding mutable Docker HEALTHCHECK history. */
function containerReadState(raw: DockerEmployeeInspect) {
  const state = raw.State;
  return {
    Running: state.Running,
    Paused: state.Paused,
    Restarting: state.Restarting,
    Dead: state.Dead,
    Pid: state.Pid,
    StartedAt: state.StartedAt,
    FinishedAt: state.FinishedAt,
    ExitCode: state.ExitCode,
    OOMKilled: state.OOMKilled,
  };
}
function boundDestinationMatches(
  raw: DockerEmployeeInspect,
  row: DockerEmployeeContinuationRecord,
  deployment: string,
  afterRestart = false
): boolean {
  const subject = rowSubject(row);
  const selected = afterRestart && row.destination
    ? historicalBoxedInspect(raw, subject, deployment, row.destination)
    : raw;
  return isDeepStrictEqual(boxedOriginal(selected, subject, deployment, true), row.destination);
}
/** Why the stored directories of a stopped laptop could not be confirmed either way. */
export type DockerStoredHomeCause =
  | 'verifier-image-missing'
  | 'verifier-lacks-command'
  | 'verifier-timed-out'
  | 'verifier-failed'
  | 'receipt-unreadable'
  | 'laptop-unreadable';
/** See `DockerEmployeeEngine.stoppedStorage`. */
export type DockerStoppedStorage =
  | { readonly state: 'verified' | 'different' | 'changed' | 'not-stopped' | 'no-verifier' }
  | { readonly state: 'renumbered'; readonly reason: DockerRenumberedReason }
  | { readonly state: 'unconfirmed'; readonly cause: DockerStoredHomeCause };
/** Why a new device number was not accepted. */
export type DockerRenumberedReason =
  | 'no-record-no-grant'
  | 'record-names-other-directories'
  | 'not-one-ext4-filesystem'
  | 'record-unreadable'
  | 'verifier-refused'
  | 'absent-no-record-no-grant'
  | 'absent-record-unreadable'
  | 'grant-withdrawn'
  | 'grant-names-other-directories'
  | 'absent-grant-withdrawn';

/** Where a rebuild of a laptop would bind its HOME and Nix directories from, and the user it would run as. */
export interface DockerStoredHomeLayout {
  readonly home: string;
  readonly nix: string;
  readonly user: string;
}
const VERIFIER_CAUSES: Readonly<Record<DockerVerifierFailure, DockerStoredHomeCause>> = {
  'image-missing': 'verifier-image-missing',
  'lacks-command': 'verifier-lacks-command',
  'timed-out': 'verifier-timed-out',
  refused: 'verifier-failed',
  failed: 'verifier-failed',
};
export class DockerEmployeeEngine implements DockerContinuationEngine {
  readonly #storage: DockerEmployeeStorage;
  readonly #credentials: DockerEmployeeCredentialInstaller;
  readonly #planInstaller: DockerPlanInstaller;
  readonly #ephemeral: DockerEphemeralRestoration | undefined;
  readonly #reattached = new Map<string, { row: string; state: ReturnType<typeof containerReadState> }>();
  /** The engine refused to start a laptop for its perf profile, in this office process (`#seccompRefusal`). */
  #seccompRefused = false;
  constructor(
    private readonly command: DockerEngineCommand,
    private readonly deployment: string,
    private readonly resources: DockerContainedResourceController,
    private readonly workerImage: DockerEmployeeImageConfiguration,
    private readonly journal: DockerContinuationTaskJournal,
    helperImageId: string,
    private readonly boxId: string,
    private readonly providerMode: (row: DockerEmployeeContinuationRecord) => string = () => 'claude',
    /** Existing original credential verification only; never used by installation or launch. */
    private readonly verifyExistingCredential?: (row: DockerEmployeeContinuationRecord, digest: string) => boolean,
    /** Denial-only canonical READY currency, composed only by the main runtime. */
    private readonly requirePublishedV3Read?: (row: DockerEmployeeContinuationRecord) => void,
    /** Whether the deployment's laptop GPU can be attached now (docker-worker-gpu-availability.ts). */
    readonly gpu: DockerWorkerGpuAvailability = new DockerWorkerGpuAvailability()
  ) {
    this.#storage = new DockerEmployeeStorage(
      command,
      journal,
      helperImageId,
      (row) => this.#source(row),
      boxId,
      (row) => this.#readSource(row)
    );
    this.#credentials = new DockerEmployeeCredentialInstaller(
      command,
      journal,
      (row) => this.#storage.credentialHome(row),
      boxId,
      (row) => this.#storage.observedCredentialHome(row)
    );
    this.#planInstaller = new DockerPlanInstaller(
      command,
      journal,
      (row) => this.#storage.credentialHome(row),
      boxId,
      (row) => this.#storage.observedCredentialHome(row)
    );
    const ephemeralJournal = journal as DockerContinuationTaskJournal & Partial<EphemeralJournal>;
    if (ephemeralJournal.readEphemeral && ephemeralJournal.publishEphemeral)
      this.#ephemeral = new DockerEphemeralRestoration(
        command,
        ephemeralJournal as EphemeralJournal,
        boxId,
        () => workerImage.imageId,
        (row) => this.#source(row),
        (row) => this.#destination(row, () => {}, true),
        (row) => this.#storage.protectedDirectories(row),
        (row) => this.#readSource(row),
        (row, current) => this.#boundDestination(row, current, true)
      );
    if (!/^[a-f0-9]{64}$/.test(boxId)) throw Error('Fixed boxed namespace required');
    if (!/^[A-Za-z0-9][A-Za-z0-9_.-]{0,99}$/.test(deployment)) throw Error('Registered deployment required');
    if (!/^sha256:[a-f0-9]{64}$/.test(workerImage.imageId) || !/^[a-f0-9]{64}$/.test(workerImage.clientManifestDigest))
      throw Error('Fixed qualified worker image required');
  }
  async #networkIds(raw: DockerEmployeeInspect, current: () => void, allowCreated = false): Promise<readonly string[]> {
    current();
    const entries = networkEntries(raw);
    if (entries.every(([, id]) => id !== '')) {
      try {
        return Object.freeze(DockerPlanReplacementNetworkIds.parse(entries.map(([, id]) => id).sort()));
      } catch {
        return refuse('DOCKER_PLAN_NETWORKS_UNCONFIRMED');
      }
    }
    if (!allowCreated || raw.State.Running || raw.State.Status !== 'created' || raw.State.Pid !== 0)
      refuse('DOCKER_PLAN_NETWORKS_UNCONFIRMED');
    // Created endpoints can contain names and empty IDs. Resolve those exact
    // Engine selectors read-only; an empty value never supplies identity.
    let resolved: Array<{ Id: string; Name: string }>;
    try {
      const text = await this.command.run(['network', 'inspect', '--', ...entries.map(([name]) => name)]);
      current();
      resolved = z
        .array(
          z.object({
            Id: z.string().regex(/^[a-f0-9]{64}$/),
            Name: z.string().regex(/^[A-Za-z0-9][A-Za-z0-9_.-]{0,254}$/),
          })
        )
        .length(entries.length)
        .max(16)
        .parse(JSON.parse(text));
    } catch {
      current();
      return refuse('DOCKER_PLAN_NETWORKS_UNCONFIRMED');
    }
    const ids = entries.map(([selector, id]) => {
      const matches = resolved.filter((network) => network.Id === selector || network.Name === selector);
      if (matches.length !== 1 || (id !== '' && id !== matches[0]!.Id)) refuse('DOCKER_PLAN_NETWORKS_UNCONFIRMED');
      return matches[0]!.Id;
    });
    try {
      return Object.freeze(DockerPlanReplacementNetworkIds.parse(ids.sort()));
    } catch {
      return refuse('DOCKER_PLAN_NETWORKS_UNCONFIRMED');
    }
  }
  async #inspect(cid: string): Promise<DockerEmployeeInspect> {
    if (!/^[a-f0-9]{64}$/.test(cid)) refuse('DOCKER_CONTINUATION_CONTAINER_ID_INVALID');
    const rows = z
        .array(DockerEmployeeInspect)
        .length(1)
        .parse(JSON.parse(await this.command.run(['container', 'inspect', cid]))),
      row = rows[0]!;
    if (row.Id !== cid || row.State.Paused || row.State.Restarting || row.State.Dead)
      refuse('DOCKER_CONTINUATION_CONTAINER_STATE_UNKNOWN');
    return row;
  }
  async #source(row: DockerEmployeeContinuationRecord): Promise<DockerEmployeeInspect> {
    const inspected = await this.#inspect(row.original.containerId);
    const raw = historicalBoxedInspect(inspected, sourceSubject(row), this.deployment, row.original, row.version === 3);
    if (
      raw.State.Running ||
      (row.version === 3 &&
        (raw.Config.Labels?.['reverie.boxed.operation'] !== row.planReplacement.source.binding.operationId ||
          raw.Config.Labels?.['reverie.boxed.generation'] !==
            String(row.planReplacement.source.binding.sessionGeneration) ||
          raw.Config.Labels?.['reverie.boxed.box'] !== this.boxId)) ||
      !isDeepStrictEqual(boxedOriginal(raw, sourceSubject(row), this.deployment, row.version === 3), row.original)
    )
      refuse('DOCKER_CONTINUATION_ORIGINAL_CHANGED');
    return raw;
  }
  #publishedRead(row: DockerEmployeeContinuationRecord): boolean {
    if (row.version !== 3) return ['provider-issued', 'ready'].includes(row.phase);
    if (row.phase !== 'ready' || !this.requirePublishedV3Read) return false;
    this.requirePublishedV3Read(row);
    return true;
  }
  #readCurrent(row: DockerEmployeeContinuationRecord, current: () => void): () => void {
    return () => {
      current();
      this.#publishedRead(row);
    };
  }
  async #observePlanInstaller(row: DockerEmployeeContinuationRecord, current: () => void, auth?: string) {
    const check = this.#readCurrent(row, current);
    return this.#publishedRead(row)
      ? this.#planInstaller.observePublished(row, check, auth)
      : this.#planInstaller.observe(row, current, auth);
  }
  /** Published fingerprints qualify reads only; effect paths retain #source. */
  async #publishedDestination(
    row: DockerEmployeeContinuationRecord,
    current: () => void
  ): Promise<DockerEmployeeInspect> {
    current();
    if (!this.#publishedRead(row) || !row.destination) refuse('DOCKER_CONTINUATION_READY_PROVIDER_REQUIRED');
    return this.#boundDestination(row, this.#readCurrent(row, current), true);
  }
  /** The caller retains the canonical binding across each read. */
  async #boundDestination(
    row: DockerEmployeeContinuationRecord,
    current: () => void,
    afterRestart = false
  ): Promise<DockerEmployeeInspect> {
    current();
    if (!row.destination) refuse('DOCKER_CONTINUATION_READY_PROVIDER_REQUIRED');
    const inspected = await this.#inspect(row.destination.containerId);
    const raw = afterRestart
      ? historicalBoxedInspect(inspected, rowSubject(row), this.deployment, row.destination)
      : inspected;
    current();
    const epoch = z
      .object({
        Pid: z.number().int().min(0).max(2147483647),
        StartedAt: z.string().datetime(),
      })
      .safeParse(raw.State);
    if (!epoch.success || (raw.State.Running ? epoch.data.Pid === 0 : epoch.data.Pid !== 0))
      refuse('DOCKER_CONTINUATION_DESTINATION_STATE_UNKNOWN');
    this.#requireCapsuleMounts(raw);
    if (
      !boundDestinationMatches(raw, row, this.deployment, afterRestart) ||
      raw.Image !== row.workerImage.imageId ||
      raw.Config.Labels?.['reverie.boxed.box'] !== this.boxId ||
      raw.Config.Labels?.['reverie.boxed.operation'] !== row.request.operationId ||
      raw.Config.Labels?.['reverie.boxed.source'] !== row.original.containerId ||
      raw.Config.Labels?.['reverie.boxed.generation'] !== String(row.request.sessionGeneration)
    )
      refuse('DOCKER_CONTINUATION_DESTINATION_CHANGED');
    return raw;
  }
  async #readSource(row: DockerEmployeeContinuationRecord): Promise<DockerEmployeeInspect> {
    return this.#publishedRead(row) ? this.#publishedDestination(row, () => {}) : this.#source(row);
  }
  #requireCapsuleMounts(raw: DockerEmployeeInspect): void {
    if (Number(raw.Config.User.split(':')[0]) === 0) refuse('DOCKER_CONTINUATION_UNPRIVILEGED_WORKER_REQUIRED');
    for (const mount of raw.Mounts) {
      for (const prefix of ['/opt/reverie-worker-tools', '/opt/reverie-worker-client', '/proc']) {
        if (
          mount.Destination === '/' ||
          mount.Destination === prefix ||
          prefix.startsWith(mount.Destination + '/') ||
          mount.Destination.startsWith(prefix + '/')
        )
          refuse('DOCKER_CONTINUATION_CAPSULE_MOUNT_SHADOW');
      }
    }
  }
  /** The image new laptops are made from at this moment, read once: a pair that cannot change during one check. */
  #selectedImage(): Pick<DockerEmployeeWorkerImage, 'imageId' | 'clientManifestDigest'> {
    return Object.freeze({
      imageId: this.workerImage.imageId,
      clientManifestDigest: this.workerImage.clientManifestDigest,
    });
  }
  async image(original: DockerEmployeeOriginal): Promise<DockerEmployeeWorkerImage> {
    // Before a laptop is made: the image it is made from is shown to carry the worker tools, or another one is used.
    await this.workerImage.usable?.();
    if (!this.workerImage.sourceImageIds.includes(original.imageId) && original.imageId !== this.workerImage.imageId)
      refuse('DOCKER_CONTINUATION_SOURCE_IMAGE_UNSUPPORTED');
    return this.#imagePair(original, this.#selectedImage(), true);
  }
  /** Resume an existing identity installation on the currently selected worker
   * image. The old source image was admitted when this destination was created.
   * Fresh placement continues to require today's source allowlist. */
  async preparedIdentityImage(input: DockerEmployeeContinuationRecord, current: () => void): Promise<DockerEmployeeWorkerImage> {
    const row = DockerEmployeeContinuationRecord.parse(input);
    const check = () => {
      current();
      if (!isDeepStrictEqual(row, input)) refuse('DOCKER_CONTINUATION_ORIGINAL_CHANGED');
    };
    check();
    if (row.version === 3 || !['identity-ready', 'identity-issued'].includes(row.phase) ||
      !row.destination || row.workerImage.imageId !== this.workerImage.imageId ||
      row.workerImage.clientManifestDigest !== this.workerImage.clientManifestDigest)
      refuse('DOCKER_CONTINUATION_WORKER_IMAGE_CHANGED');
    const before = await this.#boundDestination(row, check, true);
    const actual = await this.#imagePair(row.original, this.#selectedImage(), true);
    check();
    if (!isDeepStrictEqual(actual, row.workerImage)) refuse('DOCKER_CONTINUATION_WORKER_IMAGE_CHANGED');
    const after = await this.#boundDestination(row, check, true);
    if (!isDeepStrictEqual(containerReadState(before), containerReadState(after)))
      refuse('DOCKER_CONTINUATION_DESTINATION_CHANGED_DURING_READ');
    return actual;
  }
  /** Select the current qualified replacement without assuming independently
   * built images have a Docker layer ancestry relationship. */
  async replacementTargetImage(
    original: DockerEmployeeOriginal,
    current: () => void
  ): Promise<DockerEmployeeWorkerImage> {
    current();
    // A plan move's candidate is a new laptop: its image is shown usable before the move stops anything.
    await this.workerImage.usable?.();
    current();
    if (!this.workerImage.sourceImageIds.includes(original.imageId) && original.imageId !== this.workerImage.imageId)
      refuse('DOCKER_CONTINUATION_SOURCE_IMAGE_UNSUPPORTED');
    const result = await this.#imagePair(original, this.#selectedImage(), false);
    current();
    return result;
  }
  /** Read-only compatibility of an immutable, already captured target pair.
   * This supplies no source view, task admission or launch capability. */
  async qualifyPlanReplacementImage(
    original: DockerEmployeeOriginal,
    expected: DockerEmployeeWorkerImage,
    current: () => void
  ): Promise<void> {
    current();
    const source = DockerEmployeeOriginal.parse(original),
      saved = DockerEmployeeWorkerImage.parse(expected);
    if (
      saved.sourceImageId !== source.imageId ||
      (!this.workerImage.sourceImageIds.includes(source.imageId) && source.imageId !== this.workerImage.imageId) ||
      (!this.workerImage.sourceImageIds.includes(saved.imageId) && saved.imageId !== this.workerImage.imageId)
    )
      refuse('DOCKER_CONTINUATION_SOURCE_IMAGE_UNSUPPORTED');
    const actual = await this.#imagePair(source, saved, false);
    current();
    if (!isDeepStrictEqual(actual, saved)) refuse('DOCKER_CONTINUATION_WORKER_IMAGE_CHANGED');
  }
  /** Read DATA only. The owning core separately checks the exact canonical
   * published binding, source closure and native destination/provider facts. */
  async existingImage(input: DockerEmployeeContinuationRecord, current: () => void): Promise<DockerEmployeeWorkerImage> {
    return this.#existingImage(input, current, true);
  }
  /** Historical source DATA only. The SourceReader separately owns the exact
   * stopped source/requester proof; this cannot mint a provider view or launch. */
  async existingPlanSourceImage(
    input: DockerEmployeeContinuationRecord,
    current: () => void
  ): Promise<DockerEmployeeWorkerImage> {
    try {
      return await this.#existingImage(input, current, false);
    } catch (error) {
      current();
      const row = DockerEmployeeContinuationRecord.parse(input);
      if (row.version !== 3) throw error;
      try {
        if (!this.#publishedRead(row)) throw error;
      } catch {
        throw error;
      }
      const digest = dockerContinuationDigest(row);
      const check = () => {
        current();
        if (dockerContinuationDigest(input) !== digest) refuse('DOCKER_CONTINUATION_ORIGINAL_CHANGED');
        this.#publishedRead(row);
      };
      if (!(await this.#historicalPlanContainerAbsent(row, check))) throw error;
      const image = await this.#existingImage(row, check, true);
      if (!(await this.#historicalPlanContainerAbsent(row, check)))
        refuse('DOCKER_CONTINUATION_ORIGINAL_CHANGED');
      return image;
    }
  }
  /** A failed inspect conveys no absence. Confirm the full immutable ID in
   * the same Docker engine's inventory before and after reading the binding. */
  async #historicalPlanContainerAbsent(
    row: DockerEmployeeContinuationRecord,
    current: () => void
  ): Promise<boolean> {
    current();
    const listed = await this.command.run([
      'container',
      'ls',
      '--all',
      '--no-trunc',
      '--filter',
      'id=' + row.original.containerId,
      '--format',
      '{{.ID}}',
    ]);
    current();
    return listed.trim() === '';
  }
  async #existingImage(
    input: DockerEmployeeContinuationRecord,
    current: () => void,
    publishedV3Read: boolean
  ): Promise<DockerEmployeeWorkerImage> {
    current();
    const row = DockerEmployeeContinuationRecord.parse(input),
      digest = dockerContinuationDigest(row);
    const check = () => {
      current();
      if (dockerContinuationDigest(input) !== digest) refuse('DOCKER_CONTINUATION_ORIGINAL_CHANGED');
    };
    if (!['provider-issued', 'ready'].includes(row.phase)) refuse('DOCKER_CONTINUATION_READY_PROVIDER_REQUIRED');
    if ((row.version !== 3 || publishedV3Read) && this.#publishedRead(row)) {
      const before = await this.#publishedDestination(row, check);
      const images = z
        .array(
          z.object({
            Id: z.literal(row.workerImage.imageId),
            Config: z.object({ Labels: z.record(z.string(), z.string()).nullable() }),
          })
        )
        .length(1)
        .parse(JSON.parse(await this.command.run(['image', 'inspect', row.workerImage.imageId])));
      check();
      if (images[0]!.Config.Labels?.['org.reverie.worker-client.manifest'] !== row.workerImage.clientManifestDigest)
        refuse('DOCKER_CONTINUATION_WORKER_IMAGE_CHANGED');
      const after = await this.#publishedDestination(row, check);
      if (!isDeepStrictEqual(containerReadState(before), containerReadState(after)))
        refuse('DOCKER_CONTINUATION_DESTINATION_CHANGED_DURING_READ');
      return DockerEmployeeWorkerImage.parse(row.workerImage);
    }
    await this.#source(row);
    check();
    const result = await this.#imagePair(row.original, row.workerImage, false);
    check();
    return result;
  }
  async #imagePair(
    original: DockerEmployeeOriginal,
    selected: Pick<DockerEmployeeWorkerImage, 'imageId' | 'clientManifestDigest'>,
    requireAncestor: boolean
  ): Promise<DockerEmployeeWorkerImage> {
    const rows = z
      .array(
        z.object({
          Id: z.string(),
          RootFS: z.object({ Layers: z.array(z.string()) }),
          Config: z.object({
            Entrypoint: z.array(z.string()).nullable(),
            Cmd: z.array(z.string()).nullable().default(null),
            Labels: z.record(z.string(), z.string()).nullable(),
          }),
        })
      )
      .length(1);
    const source = rows.parse(JSON.parse(await this.command.run(['image', 'inspect', original.imageId])))[0]!;
    const target = rows.parse(JSON.parse(await this.command.run(['image', 'inspect', selected.imageId])))[0]!;
    if (
      source.Id !== original.imageId ||
      target.Id !== selected.imageId ||
      (requireAncestor && source.RootFS.Layers.some((layer, index) => target.RootFS.Layers[index] !== layer)) ||
      target.Config.Labels?.['org.reverie.worker-client.manifest'] !== selected.clientManifestDigest
    )
      refuse('DOCKER_CONTINUATION_WORKER_IMAGE_CHANGED');
    return DockerEmployeeWorkerImage.parse({
      imageId: target.Id,
      sourceImageId: source.Id,
      clientManifestDigest: selected.clientManifestDigest,
    });
  }
  async observePlanReplacementSource(row: DockerEmployeeContinuationRecord, current: () => void) {
    current();
    if (row.version !== 3) refuse('DOCKER_PLAN_INSTALL_PROTOCOL_REQUIRED');
    const raw = await this.#source(row);
    current();
    const restart = z
      .object({ Name: z.literal('no') })
      .passthrough()
      .safeParse(raw.HostConfig.RestartPolicy);
    if (raw.State.Pid !== 0 || !restart.success) refuse('DOCKER_CONTINUATION_ORIGINAL_CHANGED');
    return {
      original: boxedOriginal(raw, sourceSubject(row), this.deployment, true),
      state: 'stopped' as const,
    };
  }
  /** Retained HOME identity only. The actor must independently retain its
   * genuine source-stop/request grant; this read cannot authorize a new helper. */
  async planReplacementHome(
    input: DockerEmployeeContinuationRecord,
    current: () => void,
    placement: 'running' | 'stopped' = 'stopped',
    retained?: {
      readonly helper: DockerWorkerReattachHelper;
      observed?: DockerEmployeeStorageObservation;
    }
  ): Promise<DockerCredentialHome> {
    const row = DockerEmployeeContinuationRecord.parse(input),
      key = dockerContinuationDigest(row);
    const check = () => {
      current();
      if (dockerContinuationDigest(input) !== key) refuse('DOCKER_PLAN_INSTALL_HOME_CHANGED');
    };
    check();
    if (!row.destination || !['provider-issued', 'ready'].includes(row.phase))
      refuse('DOCKER_PLAN_INSTALL_HOME_CHANGED');
    // Published fingerprints qualify only this retained read. New Storage,
    // credential and provider effects continue to require the original source.
    const before = await this.#destination(row, check, true);
    check();
    if (
      !before ||
      before.State.Running !== (placement === 'running') ||
      (placement === 'running'
        ? !z.number().int().positive().safeParse(before.State.Pid).success
        : before.State.Pid !== 0) ||
      before.State.Paused ||
      before.State.Restarting ||
      before.State.Dead ||
      !z
        .object({ Name: z.literal('no') })
        .passthrough()
        .safeParse(before.HostConfig.RestartPolicy).success
    )
      refuse('DOCKER_PLAN_INSTALL_HOME_CHANGED');
    let home: DockerCredentialHome | undefined;
    try {
      home = await this.#storage.observedCredentialHome(row);
    } catch (error) {
      check();
      if (!(error instanceof DockerEmployeeContinuationError) || error.code !== 'DOCKER_STORAGE_HOLDER_UNCONFIRMED' ||
          !retained) throw error;
      let observed: DockerEmployeeStorageObservation | undefined;
      home = await this.#storage.readExistingReference(row, before, (destination, seen, filesystemId) => {
        observed = seen;
        return retained.helper.storage(destination, seen, check, filesystemId);
      }, check, placement === 'stopped' ? retained.observed ?? 'original-reference' : undefined,
      (original, destination) => retained.helper.stoppedReference(row, original, destination, check));
      check();
      if (!home || !observed) throw error;
      if (placement === 'running') retained.observed = observed;
    }
    check();
    const after = await this.#destination(row, check, true);
    check();
    if (!after || !isDeepStrictEqual(containerReadState(before), containerReadState(after)))
      refuse('DOCKER_PLAN_INSTALL_HOME_CHANGED');
    return Object.freeze({ ...home });
  }
  /**
   * Whether the stored HOME and Nix directories of a finished laptop that is stopped are still the ones its storage
   * holder recorded. It is the same read a same-plan recovery makes before it reserves a move, and it changes
   * nothing. There are three kinds of answer, and they are never mixed:
   *
   * Confirmed the same:
   * - `verified`: the retained holder still holds them, or the pinned verifier confirmed them against the holder's
   *   receipt (under a new device number only when `stoppedReference` could accept that).
   *
   * Confirmed not the same:
   * - `renumbered`: the directories are otherwise unchanged on a new device number that was not accepted, with
   *   the reason.
   * - `different`: they are not the directories the laptop was built on.
   * - `changed`: the verifier refused the recorded reference, and the office could not read what is mounted to
   *   say which of the two it is (the verifier image predates that read).
   *
   * Could not tell (`unconfirmed`, with the cause): the laptop or the holder's receipt could not be read, or the
   * verifier gave no answer. Nothing is known, and nothing may be concluded from it.
   *
   * Beside these: `not-stopped` (the laptop is running or not finished, so there is no stopped storage to
   * compare) and `no-verifier` (this office is configured with none, and the holder does not hold the directories
   * any more).
   *
   * A laptop container that no longer exists is an ordinary state: containers get removed, and the rebuild is
   * for exactly that. When the Engine positively reports that no container of the recorded ID exists, and the
   * caller says where a rebuild would bind the directories from (`layout`), those paths are compared with the
   * office's own record of the employee: see `absentReference` of the reattach helper. The outcomes are the same
   * three. A container that is listed and cannot be inspected is not absent: that stays `laptop-unreadable`.
   */
  async stoppedStorage(
    row: DockerEmployeeContinuationRecord,
    helper: DockerWorkerReattachHelper | undefined,
    current: () => void,
    layout?: DockerStoredHomeLayout | (() => Promise<DockerStoredHomeLayout | undefined>)
  ): Promise<DockerStoppedStorage> {
    current();
    if (!row.destination || !['provider-issued', 'ready'].includes(row.phase)) return { state: 'not-stopped' };
    const unreadable = async (): Promise<DockerStoppedStorage> => {
      current();
      if (!helper) return { state: 'no-verifier' };
      if (!layout || !(await this.#positivelyAbsent(row.destination!.containerId)))
        return { state: 'unconfirmed', cause: 'laptop-unreadable' };
      current();
      // The layout is asked for only here, where a container is gone: a laptop that is there has its own mounts.
      const bound = typeof layout === 'function' ? await layout().catch(() => undefined) : layout;
      current();
      if (!bound) return { state: 'unconfirmed', cause: 'laptop-unreadable' };
      return this.#absentStorage(row, helper, bound, current);
    };
    let seen: DockerEmployeeInspect | null;
    try {
      seen = await this.#destination(row, current, true);
    } catch {
      return unreadable();
    }
    if (seen === null) return unreadable();
    current();
    if (seen.State.Running) return { state: 'not-stopped' };
    helper?.forgetVerdict(row);
    try {
      await this.planReplacementHome(row, current, 'stopped', helper ? { helper } : undefined);
      return { state: 'verified' };
    } catch {
      current();
      if (!helper) return { state: 'no-verifier' };
      const verdict = helper.verdict(row),
        failed = helper.failures(row);
      if (verdict === 'different') return { state: 'different' };
      if (verdict === 'renumbered') return { state: 'renumbered', reason: 'no-record-no-grant' };
      if (verdict === 'renumbered-grant-withdrawn') return { state: 'renumbered', reason: 'grant-withdrawn' };
      if (verdict === 'renumbered-grant-other') return { state: 'renumbered', reason: 'grant-names-other-directories' };
      if (verdict === 'renumbered-stale-record') return { state: 'renumbered', reason: 'record-names-other-directories' };
      if (verdict === 'renumbered-unverifiable') return { state: 'renumbered', reason: 'not-one-ext4-filesystem' };
      if (verdict === 'renumbered-record-unreadable') return { state: 'renumbered', reason: 'record-unreadable' };
      // The verifier ran and refused the reference it was given. That is an answer, and it is kept.
      if (failed.verify === 'refused')
        return verdict === 'same' || verdict === 'unobserved'
          ? { state: 'changed' }
          : { state: 'renumbered', reason: 'verifier-refused' };
      // No verdict: the holder's receipt was not reached. A verdict and no refusal: the verifier gave no answer.
      const failure = verdict === undefined ? undefined : (failed.verify ?? failed.observe);
      return { state: 'unconfirmed', cause: failure ? VERIFIER_CAUSES[failure] : 'receipt-unreadable' };
    }
  }
  /**
   * Reads, inside the finished laptop this record names, whether anything of the laptop's user runs besides the
   * agent and the laptop's own fixed processes. Read-only. Undefined when the laptop does not run, so that
   * nothing can run in it. Anything that cannot be read throws: the caller reports that as unknown.
   */
  async observeOtherWork(row: DockerEmployeeContinuationRecord): Promise<DockerLaptopOtherWork | undefined> {
    if (!row.destination || !['provider-issued', 'ready'].includes(row.phase))
      refuse('DOCKER_CONTINUATION_READY_PROVIDER_REQUIRED');
    const raw = await this.#destination(row, () => {}, true);
    if (!raw?.State.Running) return undefined;
    const output = await this.command.run([
      'exec',
      ...DOCKER_PROVIDER_VIEW_ENV,
      raw.Id,
      '/opt/reverie-worker-client/bin/node',
      '--input-type=commonjs',
      '-e',
      DOCKER_PROVIDER_VIEW_PROGRAM,
      '--',
      ...dockerProviderRuntimeArguments(row.version === 3 ? row.planReplacement.runtimeNamespace : undefined),
      'work',
      row.request.sessionId,
      row.request.operationId,
      this.providerHooks(row).kind,
    ]);
    if (Buffer.byteLength(output) > 1024) refuse('DOCKER_CONTINUATION_PROVIDER_VIEW_CHANGED');
    const seen = laptopOtherWork.parse(JSON.parse(output));
    const used = seen.cpuUsec === null ? undefined : Math.floor(Number(seen.cpuUsec) / 1000);
    return {
      otherWork: seen.others > 0,
      processes: seen.others,
      names: seen.names,
      agent: seen.agent,
      ...(used !== undefined && Number.isSafeInteger(used) ? { cpuUsedMs: used } : {}),
    };
  }
  /**
   * Whether the running laptop this record names answers, itself, that its image carries no tmux
   * (`DOCKER_PROVIDER_VIEW_NO_TOOLS`). No agent can be started in such a laptop, so none runs in it: for a decision
   * to stop or discard it, it is as empty as one whose read finds no agent. Read-only. It is never a reason to
   * start anything in it, which is why the reads that admit a launch refuse on that answer instead. False for a
   * laptop that does not run or answers anything else; a read that fails throws.
   */
  async laptopWithoutTools(row: DockerEmployeeContinuationRecord): Promise<boolean> {
    if (!row.destination) return false;
    const raw = await this.#destination(row, () => {}, true);
    if (!raw?.State.Running || raw.Id !== row.destination.containerId) return false;
    const output = await this.command.run([
      'exec',
      ...DOCKER_PROVIDER_VIEW_ENV,
      raw.Id,
      '/opt/reverie-worker-client/bin/node',
      '--input-type=commonjs',
      '-e',
      DOCKER_PROVIDER_VIEW_PROGRAM,
      '--',
      ...dockerProviderRuntimeArguments(row.version === 3 ? row.planReplacement.runtimeNamespace : undefined),
      'presence',
      row.request.sessionId,
      row.request.operationId,
      this.providerHooks(row).kind,
    ]);
    return output === DOCKER_PROVIDER_VIEW_NO_TOOLS;
  }
  /** Whether the Engine lists no container of exactly this ID, in any state. A census that fails says nothing. */
  async #positivelyAbsent(containerId: string): Promise<boolean> {
    try {
      const listed = await this.command.run([
        'container', 'ls', '--all', '--no-trunc', '--filter', 'id=' + containerId, '--format', '{{.ID}}',
      ]);
      return listed.trim() === '';
    } catch {
      return false;
    }
  }
  /** The stored home of a laptop whose container is positively absent, by the office's own record. */
  async #absentStorage(
    row: DockerEmployeeContinuationRecord,
    helper: DockerWorkerReattachHelper,
    layout: DockerStoredHomeLayout,
    current: () => void
  ): Promise<DockerStoppedStorage> {
    helper.forgetVerdict(row);
    let found: Awaited<ReturnType<DockerWorkerReattachHelper['absentReference']>>;
    try {
      found = await helper.absentReference(row, layout, current);
    } catch {
      found = 'unobserved';
    }
    current();
    if (found === 'proved' || found === 'granted') return { state: 'verified' };
    if (found === 'different') return { state: 'different' };
    if (found === 'no-record') return { state: 'renumbered', reason: 'absent-no-record-no-grant' };
    if (found === 'grant-withdrawn') return { state: 'renumbered', reason: 'absent-grant-withdrawn' };
    if (found === 'record-unreadable') return { state: 'renumbered', reason: 'absent-record-unreadable' };
    return { state: 'unconfirmed', cause: VERIFIER_CAUSES[helper.failures(row).observe ?? 'failed'] };
  }
  /**
   * Lets the office record, for a later proof, which filesystem a finished, running laptop's HOME and Nix
   * directories are on. It is the same for every finished laptop, whatever made it (a set-up, a rebuild or a plan
   * move). Reads only. `recorded`: the office holds a record of what this laptop shows now. `not-running`: there
   * is no running laptop to read. `not-recorded`: the verifier did not see the directories the laptop itself
   * reports on one ext4 filesystem, so there is nothing a later proof could use.
   */
  async rememberStorage(
    row: DockerEmployeeContinuationRecord,
    helper: DockerWorkerReattachHelper,
    current: () => void
  ): Promise<'recorded' | 'not-running' | 'not-recorded'> {
    current();
    if (!row.destination || !['provider-issued', 'ready'].includes(row.phase)) return 'not-running';
    const raw = await this.#destination(row, current, true);
    current();
    if (!raw?.State.Running) return 'not-running';
    const live = await probeDockerEmployeeStorage(this.command, raw.Id);
    current();
    return (await helper.rememberRunning(row, raw, live, current)) ? 'recorded' : 'not-recorded';
  }
  /** Read-only current stopped worker membership, separate from requester/effect
   * authority. The caller must retain the original binding across every await. */
  async planReplacementNetworkIds(
    input: DockerEmployeeContinuationRecord,
    current: () => void
  ): Promise<readonly string[]> {
    current();
    const row = DockerEmployeeContinuationRecord.parse(input),
      key = dockerContinuationDigest(row);
    if (!row.destination || !['provider-issued', 'ready'].includes(row.phase))
      refuse('DOCKER_PLAN_NETWORK_SOURCE_CHANGED');
    const check = () => {
      current();
      if (dockerContinuationDigest(input) !== key) refuse('DOCKER_PLAN_NETWORK_SOURCE_CHANGED');
    };
    const first = networkStopped(await this.#destination(row, check, true));
    check();
    const ids = await this.#networkIds(first, check, true);
    check();
    const last = networkStopped(await this.#destination(row, check, true));
    check();
    const afterIds = await this.#networkIds(last, check, true);
    check();
    if (!isDeepStrictEqual(containerReadState(first), containerReadState(last)) || !isDeepStrictEqual(ids, afterIds))
      refuse('DOCKER_PLAN_NETWORK_SOURCE_CHANGED');
    check();
    return Object.freeze([...ids]);
  }
  /** Original completed installer ACK only; no guest execution or live grant. */
  async planReplacementOriginal(row: DockerEmployeeContinuationRecord, current: () => void) {
    return this.#planInstaller.original(row, current);
  }
  async observeSource(subject: DockerContinuationSubject, containerId?: string, expected?: DockerEmployeeOriginal) {
    const selected = await this.command.run([
      'container',
      'ls',
      '--all',
      '--no-trunc',
      '--filter',
      'label=reverie.worker=' + this.deployment,
      '--filter',
      'label=reverie.employee=' + subject.employeeId,
      '--filter',
      'label=reverie.session=' + subject.sessionId,
      '--format',
      '{{.ID}}',
    ]);
    const cid = selected.trim();
    if (!/^[a-f0-9]{64}$/.test(cid) || (containerId !== undefined && cid !== containerId))
      refuse('DOCKER_CONTINUATION_UNIQUE_ORIGINAL_REQUIRED');
    const inspected = await this.#inspect(cid);
    const raw = expected ? historicalBoxedInspect(inspected, subject, this.deployment, expected, false) : inspected;
    const original = boxedOriginal(raw, subject, this.deployment);
    return {
      original,
      state: raw.State.Running ? ('running' as const) : ('stopped' as const),
    };
  }
  async validateCapabilities(original: DockerEmployeeOriginal, policy: DockerEmployeeResourcePolicy): Promise<void> {
    const raw = await this.#inspect(original.containerId);
    this.#requireCapsuleMounts(raw);
    if (
      raw.State.Running ||
      raw.Config.Entrypoint?.length !== 1 ||
      raw.Config.Entrypoint[0] !== '/opt/reverie/perf/bin/reverie-worker-init' ||
      (raw.Config.Cmd?.length ?? 0) !== 0
    )
      refuse('DOCKER_CONTINUATION_INERT_ORIGINAL_REQUIRED');
    if (
      raw.Config.Env.some((value) =>
        /^REVERIE_(USERNAME|PASSWORD|HOOK_SECRET|SERVICE_TOKEN|RECOVERY_[A-Z_]+)=/.test(value)
      )
    )
      refuse('DOCKER_CONTINUATION_SHARED_CREDENTIAL_ENV_DENIED');
    if (raw.Config.Env.filter((value) => value.startsWith('PATH=')).length !== 1)
      refuse('DOCKER_CONTINUATION_SOURCE_PATH_UNKNOWN');
    await this.image(original);
    await this.resources.validate(original, policy);
  }
  async prepareStorage(row: DockerEmployeeContinuationRecord, current: () => void) {
    await this.#storage.prepare(row, current);
    current();
    if (!this.#ephemeral && ephemeralContinuationProjection(await this.#source(row), row))
      refuse('DOCKER_EPHEMERAL_JOURNAL_REQUIRED');
    await this.#ephemeral?.prepare(row, current);
    current();
  }
  async observeStorage(
    row: DockerEmployeeContinuationRecord
  ): Promise<'ready' | 'unissued' | 'unknown' | 'ephemeral-unissued'> {
    const storage = await this.#storage.observe(row);
    if (storage !== 'ready') return storage;
    if (!this.#ephemeral && ephemeralPublishedProjection(await this.#readSource(row), row))
      refuse('DOCKER_EPHEMERAL_JOURNAL_REQUIRED');
    return (await this.#ephemeral?.observe(row)) === 'unissued' ? 'ephemeral-unissued' : 'ready';
  }
  assertPreparationCurrent(row: DockerEmployeeContinuationRecord): void {
    this.#ephemeral?.assertCurrent(row);
  }
  close(): void {
    this.#ephemeral?.close();
  }

  preparePool(row: DockerEmployeeContinuationRecord, current: () => void): Promise<void> {
    return this.resources.preparePool(row, current);
  }
  observePool(row: DockerEmployeeContinuationRecord): Promise<DockerEmployeePool | null> {
    return this.resources.observePool(row);
  }
  #configuration(
    row: DockerEmployeeContinuationRecord,
    source: DockerEmployeeInspect,
    existingRead = false,
    sourceNetworks?: readonly string[],
    withGpuProfile = true
  ): Record<string, unknown> {
    this.#requireCapsuleMounts(source);
    if (!row.pool) refuse('DOCKER_CONTINUATION_POOL_UNCONFIRMED');
    let networks: Record<string, Record<string, never>> | undefined;
    if (row.version === 3) {
      const expected = row.planReplacement.source.networkIds;
      if (!expected) {
        if (!existingRead || !row.destination || !['provider-issued', 'ready'].includes(row.phase))
          refuse('DOCKER_PLAN_NETWORKS_REQUIRED');
      } else {
        if (!existingRead && !isDeepStrictEqual(DockerPlanReplacementNetworkIds.parse(expected), sourceNetworks))
          refuse('DOCKER_PLAN_NETWORK_SOURCE_CHANGED');
        networks = Object.fromEntries(expected.map((id) => [id, {}]));
      }
    }
    const sourceHost = source.HostConfig;
    const host: Record<string, unknown> = {};
    for (const key of [
      'ReadonlyRootfs',
      'Init',
      'CapAdd',
      'CapDrop',
      'SecurityOpt',
      'Devices',
      'DeviceRequests',
      'Tmpfs',
      'MaskedPaths',
      'ReadonlyPaths',
      'ShmSize',
      'Ulimits',
      'NetworkMode',
      'Dns',
      'DnsOptions',
      'DnsSearch',
      'ExtraHosts',
    ])
      if (sourceHost[key] !== undefined) host[key] = structuredClone(sourceHost[key]);
    const sourceSecurity = sourceHost.SecurityOpt ?? [];
    if (!Array.isArray(sourceSecurity) || sourceSecurity.some((value) => typeof value !== 'string'))
      refuse('DOCKER_CONTINUATION_SECURITY_OPTIONS_UNKNOWN');
    // Every new laptop gets the office image's own profile, whatever its source had: a laptop made before the image
    // carried one gains it here, and a later image's profile replaces an earlier one. The syscall filter is never
    // switched off, with or without a profile. After the engine refused the profile (`#seccompRefusal`), a laptop
    // gets the engine's default filter and nothing of its source's.
    const carried = this.workerImage.laptopSeccomp,
      seccomp = this.#seccompRefused ? undefined : carried;
    host.SecurityOpt = [
      ...sourceSecurity.filter(
        (value) =>
          !/^no-new-privileges(?:[=:].*)?$/.test(value) &&
          !(carried ? isSeccompOption(value) : isSeccompUnconfined(value))
      ),
      'no-new-privileges',
      ...(seccomp ? [seccomp.securityOpt] : []),
    ];
    const gpu = withGpuProfile ? this.workerImage.workerGpu : undefined;
    // A laptop made without the deployment's GPU requests no CDI device of it at all, whatever its source did.
    const withheld = withGpuProfile ? undefined : this.workerImage.workerGpu;
    if (withheld && Array.isArray(host.DeviceRequests))
      host.DeviceRequests = (host.DeviceRequests as Array<{ DeviceIDs?: unknown } | null>).filter(
        (request) => !(Array.isArray(request?.DeviceIDs) && request.DeviceIDs.includes(withheld.device))
      );
    const mounts = boxedMountConfiguration(source);
    if (gpu) {
      const projection = gpuHostConfig(gpu);
      if (mounts.length + projection.Mounts.length > 128 ||
        projection.Mounts.some((driver) => mounts.some((mount) => mount.Target === driver.Target)))
        refuse('DOCKER_CONTINUATION_GPU_MOUNT_CONFLICT');
      host.DeviceRequests = projection.DeviceRequests;
      mounts.push(...projection.Mounts);
    }
    Object.assign(host, {
      Privileged: false,
      AutoRemove: false,
      RestartPolicy: { Name: 'no' },
      Mounts: mounts,
      CgroupParent: row.pool.cgroupParent,
      Memory: row.policy.memoryMaxBytes,
      MemorySwap: row.policy.memoryMaxBytes + row.policy.swapMaxBytes,
      PidsLimit: row.policy.pidsMax,
      CpuShares: 0,
      CpusetCpus: row.policy.allowedCpus.join(','),
    });
    const environment = source.Config.Env.filter(
      (value) => !value.startsWith('REVERIE_WORKER_SOCKET=') && !value.startsWith('REVERIE_WORKER_VIEWER_SOCKET=')
    ).map((value) =>
      value.startsWith('PATH=')
        ? 'PATH=/opt/reverie-worker-client/bin:' +
          value
            .slice(5)
            .split(':')
            .filter((part) => part !== '/opt/reverie-worker-client/bin')
            .join(':')
        : value.startsWith('REVERIE_CLI=')
          ? 'REVERIE_CLI=/opt/reverie-worker-client/bin/reverie'
          : value
    );
    if (!environment.some((value) => value.startsWith('REVERIE_CLI=')))
      environment.push('REVERIE_CLI=/opt/reverie-worker-client/bin/reverie');
    for (const entry of [
      'TERMINFO=/opt/reverie-worker-tools/share/terminfo',
      'TERMINFO_DIRS=/opt/reverie-worker-tools/share/terminfo',
      'LOCALE_ARCHIVE=/opt/reverie-worker-tools/share/locale/locale-archive',
    ]) {
      const name = entry.slice(0, entry.indexOf('=') + 1);
      if (!environment.some((value) => value.startsWith(name))) environment.push(entry);
    }
    const runtimeEnvironment = gpu ? gpuWorkerEnvironment(environment, gpu) : environment;
    return {
      Image: row.workerImage.imageId,
      User: source.Config.User,
      Entrypoint: ['/opt/reverie/perf/bin/reverie-worker-init'],
      Cmd: [],
      Env:
        row.version === 3
          ? dockerPlanDestinationEnvironment(runtimeEnvironment, {
              operationId: row.request.operationId,
              provider: row.planReplacement.account.provider,
              projectionDigest: row.planReplacement.account.projectionDigest,
            })
          : runtimeEnvironment,
      WorkingDir: source.Config.WorkingDir ?? '/',
      Hostname: source.Config.Hostname,
      Labels: {
        'reverie.boxed.instance': this.deployment,
        'reverie.boxed.box': this.boxId,
        'reverie.boxed.employee': row.employeeId,
        'reverie.boxed.session': row.request.sessionId,
        'reverie.boxed.generation': String(row.request.sessionGeneration),
        'reverie.boxed.operation': row.request.operationId,
        'reverie.boxed.source': row.original.containerId,
        'org.reverie.worker-client.manifest': row.workerImage.clientManifestDigest,
        ...(gpu ? { [workerGpuLabel]: dockerContinuationDigest(gpu) } : {}),
        ...(withheld ? { [workerGpuWithheldLabel]: dockerContinuationDigest(withheld) } : {}),
        ...(seccomp ? { [laptopSeccompLabel]: seccomp.policy + ':' + seccomp.digest } : {}),
      },
      ...(networks ? { NetworkingConfig: { EndpointsConfig: networks } } : {}),
      HostConfig: host,
    };
  }
  /** The normal continuation never obtains v3 paid/work authority. */
  async createDestination(row:DockerEmployeeContinuationRecord,current:()=>void):Promise<void>{if(row.version===3)refuse('DOCKER_PLAN_REPLACEMENT_ACTOR_REQUIRED');return this.#createDestination(row,current,false);}
  async createPlanReplacementDestination(input:DockerEmployeePlanReplacementWorkRecord,current:()=>void):Promise<void>{const row=DockerEmployeePlanReplacementWorkRecord.parse(input);current();if(row.phase!=='destination-issued'||row.destination)refuse('DOCKER_PLAN_REPLACEMENT_ACTOR_REQUIRED');return this.#createDestination(row,current,true);}
  async validatePlanReplacement(input:DockerEmployeePlanReplacementWorkRecord,current:()=>void):Promise<void>{
    const row=DockerEmployeePlanReplacementWorkRecord.parse(input);current();const source=await this.#source(row);current();this.#requireCapsuleMounts(source);
    if(source.Config.Entrypoint?.length!==1||source.Config.Entrypoint[0]!=='/opt/reverie/perf/bin/reverie-worker-init'||(source.Config.Cmd?.length??0)!==0||source.Config.Env.filter(v=>v.startsWith('PATH=')).length!==1||source.Config.Env.some(v=>/^REVERIE_(USERNAME|PASSWORD|HOOK_SECRET|SERVICE_TOKEN|RECOVERY_[A-Z_]+)=/.test(v)))refuse('DOCKER_CONTINUATION_INERT_ORIGINAL_REQUIRED');
    const selected=await this.replacementTargetImage(row.original,current);current();if(!isDeepStrictEqual(selected,row.workerImage))refuse('DOCKER_CONTINUATION_WORKER_IMAGE_CHANGED');await this.resources.validate(row.original,row.policy);current();
  }
  async settlePlanReplacementStorage(input:DockerEmployeePlanReplacementWorkRecord,current:()=>void):Promise<void>{const row=DockerEmployeePlanReplacementWorkRecord.parse(input);await this.#storage.settleObserved(row,current);current();}
  /** Read-only compatibility of one already installed original. The owning
   * actor retains every grant/journal fence; this returns no launch authority. */
  async inspectPlanReplacementProtocol(
    input: DockerEmployeePlanReplacementWorkRecord,
    current: () => void
  ): Promise<void> {
    const row = DockerEmployeePlanReplacementWorkRecord.parse(input);
    current();
    if (row.phase !== 'identity-ready' || !row.destination) refuse('DOCKER_PLAN_REPLACEMENT_ACTOR_REQUIRED');
    const observe = async () => {
      const raw = await this.#destination(row, current);
      current();
      if (!raw?.State.Running) refuse('DOCKER_CONTINUATION_DESTINATION_CHANGED_DURING_READ');
      const epoch = z
        .object({
          Pid: z.number().int().positive().max(2147483647),
          StartedAt: z
            .string()
            .datetime()
            .refine((value) => Date.parse(value) > 0),
        })
        .safeParse(raw.State);
      if (!epoch.success) refuse('DOCKER_CONTINUATION_DESTINATION_CHANGED_DURING_READ');
      if (!isDeepStrictEqual(boxedOriginal(raw, rowSubject(row), this.deployment, true), row.destination))
        refuse('DOCKER_CONTINUATION_DESTINATION_CHANGED_DURING_READ');
      return containerReadState(raw);
    };
    const before = await observe();
    current();
    parseDockerPlanProtocol(
      await this.command.run([
        'exec',
        row.destination.containerId,
        '/opt/reverie-worker-client/bin/reverie',
        'worker-client',
        'plan-protocol',
        '--expected-digest',
        row.workerImage.clientManifestDigest,
      ])
    );
    current();
    const after = await observe();
    current();
    if (!isDeepStrictEqual(before, after)) refuse('DOCKER_CONTINUATION_DESTINATION_CHANGED_DURING_READ');
  }
  /** Inert target observation never consults legacy global identity or claims
   * that a provider exists. Canonical paid views remain a separate reader. */
  async observePlanReplacementWork(input:DockerEmployeePlanReplacementWorkRecord,current:()=>void):Promise<DockerContainerObservation|null>{
    const row=DockerEmployeePlanReplacementWorkRecord.parse(input);current();const raw=await this.#destination(row,current);current();if(!raw)return null;
    const original=boxedOriginal(raw,rowSubject(row),this.deployment,true);if(row.destination&&!isDeepStrictEqual(original,row.destination))refuse('DOCKER_CONTINUATION_DESTINATION_CHANGED');let resources:DockerEmployeeResourcePolicy|null=null;let provider:DockerContainerObservation['provider']={kind:'unknown'};
    if(raw.State.Running){parseDockerPlanProtocol(await this.command.run(['exec',raw.Id,'/opt/reverie-worker-client/bin/reverie','worker-client','plan-protocol','--expected-digest',row.workerImage.clientManifestDigest]));current();await this.#storage.verifyDestination(row);current();await this.#ephemeral?.verifyDestination(row);current();if(row.tasks?.some(t=>t.role==='leaf-helper'&&t.phase==='completed')){resources=await this.resources.read(row);current();}}
    if(raw.State.Running){provider=await this.#provider(original,row);current();}
    const after=await this.#destination(row,current);current();if(!after||!isDeepStrictEqual(raw.State,after.State)||!isDeepStrictEqual(boxedOriginal(after,rowSubject(row),this.deployment,true),original))refuse('DOCKER_CONTINUATION_DESTINATION_CHANGED_DURING_READ');return{original,state:raw.State.Running?'running':'stopped',provider,resources,credentialDigest:null};
  }
  async installPlanReplacement(input:DockerEmployeePlanReplacementWorkRecord,payload:string,contextSource:string|undefined,current:()=>void):Promise<DockerPlanInitialReceipt>{
    const row=DockerEmployeePlanReplacementWorkRecord.parse(input);current();if(row.phase!=='identity-issued')refuse('DOCKER_PLAN_REPLACEMENT_ACTOR_REQUIRED');const raw=await this.#destination(row,current);current();if(!raw?.State.Running)refuse('DOCKER_CONTINUATION_CONTAINER_STOPPED');return this.#planInstaller.provision(row,payload,contextSource,current);
  }
  /** Ordinary completion only; generic live views keep historical and observed auth distinct. */
  async verifyPlanReplacementCanonicalAccount(input:DockerEmployeeContinuationRecord,canonicalAuthDigest:string,current:()=>void):Promise<void>{
    const row=DockerEmployeeContinuationRecord.parse(input);current();if(row.version!==3)refuse('DOCKER_PLAN_REPLACEMENT_ACTOR_REQUIRED');
    const raw=await this.#destination(row,current,true);current();if(!raw?.State.Running)refuse('DOCKER_CONTINUATION_CONTAINER_STOPPED');
    await this.#observePlanInstaller(row,current,canonicalAuthDigest);current();
  }
  async initialPlanReplacementInstallation(input:DockerEmployeePlanReplacementWorkRecord,current:()=>void):Promise<Readonly<DockerPlanInitialReceipt>>{const row=DockerEmployeePlanReplacementWorkRecord.parse(input);current();if(row.phase!=='identity-ready')refuse('DOCKER_PLAN_REPLACEMENT_ACTOR_REQUIRED');const raw=await this.#destination(row,current);current();if(!raw?.State.Running)refuse('DOCKER_CONTINUATION_CONTAINER_STOPPED');await this.#storage.verifyDestination(row);current();await this.#ephemeral?.verifyDestination(row);current();return this.#planInstaller.initialWork(row,current);}
  /** Re-read the exact completed initial install immediately before admitting
   * paid dispatch. A completed cursor cannot create or START a helper. */
  async observePlanReplacementInstallation(input:DockerEmployeePlanReplacementWorkRecord,payload:string,contextSource:string|undefined,current:()=>void):Promise<DockerPlanInitialReceipt>{
    const row=DockerEmployeePlanReplacementWorkRecord.parse(input);current();if(row.phase!=='identity-ready'||row.tasks?.find(t=>t.role==='identity-helper')?.phase!=='completed')refuse('DOCKER_PLAN_REPLACEMENT_ACTOR_REQUIRED');const raw=await this.#destination(row,current);current();if(!raw?.State.Running)refuse('DOCKER_CONTINUATION_CONTAINER_STOPPED');return this.#planInstaller.provision(row,payload,contextSource,current);
  }
  async #createDestination(row: DockerEmployeeContinuationRecord, current: () => void, plan:boolean): Promise<void> {
    if (row.version === 3 && !row.planReplacement.source.networkIds) refuse('DOCKER_PLAN_NETWORKS_REQUIRED');
    const source = await this.#source(row);
    if(plan){const selected=await this.replacementTargetImage(row.original,current);current();if(!isDeepStrictEqual(selected,row.workerImage))refuse('DOCKER_CONTINUATION_WORKER_IMAGE_CHANGED');}else await this.image(row.original);
    current();
    const pool = await this.resources.observePool(row);
    current();
    if (!pool || !isDeepStrictEqual(pool, row.pool)) refuse('DOCKER_CONTINUATION_POOL_CHANGED');
    let actualSource = source,
      sourceNetworks: readonly string[] | undefined;
    if (row.version === 3) {
      actualSource = networkStopped(await this.#source(row));
      current();
      sourceNetworks = await this.#networkIds(actualSource, current, true);
      current();
      const after = networkStopped(await this.#source(row));
      current();
      const afterNetworks = await this.#networkIds(after, current, true);
      current();
      if (!isDeepStrictEqual(actualSource.State, after.State) || !isDeepStrictEqual(sourceNetworks, afterNetworks))
        refuse('DOCKER_PLAN_NETWORK_SOURCE_CHANGED');
    }
    // The deployment's GPU, unless the engine refused it a moment ago (docker-worker-gpu-availability.ts).
    const withGpu = !!this.workerImage.workerGpu && this.gpu.forNewLaptop();
    const config = this.#configuration(row, actualSource, false, sourceNetworks, withGpu);
    await this.#ephemeral?.require(row);
    current();
    if (row.version === 3) {
      const latest = networkStopped(await this.#source(row));
      current();
      const ids = await this.#networkIds(latest, current, true);
      current();
      if (!isDeepStrictEqual(ids, row.planReplacement.source.networkIds)) refuse('DOCKER_PLAN_NETWORK_SOURCE_CHANGED');
    }
    try {
      await this.command.create(
        'reverie-boxed-' + dockerContinuationDigest([this.boxId, 'destination', row.request.operationId]),
        config,
        current
      );
    } catch (error) {
      if (withGpu) this.#gpuRefusal(row, error, this.#missingDriverFiles(error));
      throw error;
    }
  }
  /** A refusal to create a laptop because a GPU driver folder it would bind is gone from the host. */
  #missingDriverFiles(error: unknown): string | undefined {
    const target = (error as { cause?: { missingMountTarget?: unknown } } | null)?.cause?.missingMountTarget;
    return error instanceof DockerEmployeeContinuationError &&
      error.code === 'DOCKER_CONTINUATION_CREATE_BIND_SOURCE_MISSING' &&
      typeof target === 'string' &&
      this.workerImage.workerGpu?.driverStorePaths.includes(target)
      ? 'a GPU driver folder is gone from the host'
      : undefined;
  }
  /** A refusal of the laptop's GPU is recorded and thrown as such. Any other error is left to the caller. */
  #gpuRefusal(
    row: DockerEmployeeContinuationRecord,
    error: unknown,
    reason = dockerGpuRefusal(error instanceof Error ? error.message : '')
  ): void {
    if (!reason) return;
    this.gpu.refused(row.request.operationId, reason);
    throw new DockerEmployeeContinuationError('DOCKER_CONTINUATION_GPU_UNAVAILABLE');
  }
  /** The engine refused this set-up's laptop for its GPU, in this office process. */
  gpuRefused(row: DockerEmployeeContinuationRecord): boolean {
    return this.gpu.refusedOperation(row.request.operationId);
  }
  async #destination(
    row: DockerEmployeeContinuationRecord,
    current: () => void = () => {},
    publishedRead = false
  ): Promise<DockerEmployeeInspect | null> {
    current();
    if (publishedRead && this.#publishedRead(row))
      return this.#publishedDestination(row, current);
    const selected = await this.command.run([
      'container',
      'ls',
      '--all',
      '--no-trunc',
      '--filter',
      'label=reverie.boxed.instance=' + this.deployment,
      '--filter',
      'label=reverie.boxed.operation=' + row.request.operationId,
      '--filter',
      'label=reverie.boxed.box=' + this.boxId,
      '--format',
      '{{.ID}}',
    ]);
    current();
    if (selected.trim() === '') return null;
    if (!/^[a-f0-9]{64}$/.test(selected.trim())) refuse('DOCKER_CONTINUATION_DESTINATION_AMBIGUOUS');
    const inspected = await this.#inspect(selected.trim());
    const raw = row.destination
      ? historicalBoxedInspect(inspected, rowSubject(row), this.deployment, row.destination)
      : inspected;
    current();
    const source = await this.#source(row);
    current();
    const labels = raw.Config.Labels;
    const gpuProfile = labels?.[workerGpuLabel];
    if (gpuProfile !== undefined &&
      (!this.workerImage.workerGpu || gpuProfile !== dockerContinuationDigest(this.workerImage.workerGpu)))
      refuse('DOCKER_CONTINUATION_GPU_PROFILE_CHANGED');
    const desired = this.#configuration(row, source, true, undefined, gpuProfile !== undefined);
    if (row.version === 3 && row.planReplacement.source.networkIds) {
      const pending = ['destination-issued', 'destination-ready', 'start-issued'].includes(row.phase);
      const actual = await this.#networkIds(raw, current, pending);
      current();
      if (
        !isDeepStrictEqual(actual, row.planReplacement.source.networkIds) ||
        raw.HostConfig.NetworkMode !== (desired.HostConfig as Record<string, unknown>).NetworkMode
      )
        refuse('DOCKER_PLAN_NETWORK_DESTINATION_CHANGED');
      if (networkEntries(raw).some(([, id]) => id === '')) {
        const after = await this.#inspect(raw.Id);
        current();
        if (
          !isDeepStrictEqual(raw.Config, after.Config) ||
          !isDeepStrictEqual(raw.HostConfig, after.HostConfig) ||
          // Inspect enumerates mounts from a map. Reuse the full canonical
          // mount fingerprint, including duplicate-destination refusal.
          boxedOriginal(raw, rowSubject(row), this.deployment, true).mountDigest !==
            boxedOriginal(after, rowSubject(row), this.deployment, true).mountDigest ||
          !isDeepStrictEqual(raw.State, after.State) ||
          !isDeepStrictEqual(raw.NetworkSettings, after.NetworkSettings)
        )
          refuse('DOCKER_PLAN_NETWORK_DESTINATION_CHANGED');
      }
    }
    this.#requireCapsuleMounts(raw);
    if (
      raw.Image !== row.workerImage.imageId ||
      labels?.['reverie.boxed.box'] !== this.boxId ||
      raw.Config.User !== source.Config.User ||
      !isDeepStrictEqual(raw.Config.Env, desired.Env) ||
      labels?.['reverie.boxed.source'] !== row.original.containerId ||
      labels['reverie.boxed.generation'] !== String(row.request.sessionGeneration) ||
      !isDeepStrictEqual(raw.Config.Entrypoint, desired.Entrypoint) ||
      (raw.Config.Cmd?.length ?? 0) !== 0 ||
      raw.HostConfig.Memory !== row.policy.memoryMaxBytes ||
      raw.HostConfig.MemorySwap !== row.policy.memoryMaxBytes + row.policy.swapMaxBytes ||
      raw.HostConfig.PidsLimit !== row.policy.pidsMax ||
      raw.HostConfig.CgroupParent !== row.pool?.cgroupParent ||
      (gpuProfile !== undefined &&
        !isDeepStrictEqual(raw.HostConfig.DeviceRequests, (desired.HostConfig as Record<string, unknown>).DeviceRequests)) ||
      !isDeepStrictEqual(raw.HostConfig.Mounts, (desired.HostConfig as Record<string, unknown>).Mounts) ||
      dockerContinuationDigest(boxedStorageMounts(raw)) !== row.original.storageDigest
    )
      refuse('DOCKER_CONTINUATION_DESTINATION_CHANGED');
    if (row.destination && raw.Id !== row.destination.containerId) refuse('DOCKER_CONTINUATION_DESTINATION_CHANGED');
    return raw;
  }
  /** Fixed metadata bracket for owner leaf revisions, not provider/paid admission. */
  async verifyResourceDestination(row: DockerEmployeeContinuationRecord, current: () => void): Promise<void> {
    current();
    if (!row.destination || !['provider-issued', 'ready'].includes(row.phase))
      refuse('DOCKER_RESOURCE_REVISION_CHANGED');
    const raw = await this.#destination(row, () => {}, true);
    current();
    if (
      !raw?.State.Running ||
      !isDeepStrictEqual(boxedOriginal(raw, rowSubject(row), this.deployment, true), row.destination)
    )
      refuse('DOCKER_RESOURCE_REVISION_DESTINATION_CHANGED');
  }
  async observeDestination(row: DockerEmployeeContinuationRecord): Promise<DockerContainerObservation | null> {
    const raw = await this.#destination(row, () => {}, true);
    if (!raw) return null;
    const original = boxedOriginal(raw, rowSubject(row), this.deployment, true);
    if (row.destination && !isDeepStrictEqual(original, row.destination))
      refuse('DOCKER_CONTINUATION_DESTINATION_CHANGED');
    const provider = raw.State.Running ? await this.#provider(original, row) : { kind: 'absent' as const };
    let credentialDigest: string | null = null;
    let recoveredCredential = false;
    if (raw.State.Running) {
      // Read-only self verification of the fixed capsule outside private /nix.
      // This is not a provider launch, native grant or callback readiness claim.
      await this.command.run([
        'exec',
        raw.Id,
        '/opt/reverie-worker-client/bin/reverie',
        'worker-client',
        'status',
        '--expected-digest',
        row.workerImage.clientManifestDigest,
      ]);
      if (row.version === 3) {
        // Initial installation belongs to the private PlanMoves actor. Existing
        // provider observations re-earn its retained helper and guest receipt;
        // the old global credential file is never a replacement fallback.
        if (['provider-issued', 'ready'].includes(row.phase)) {
          const digest = dockerContinuationDigest(row);
          const current = () => {
            if (dockerContinuationDigest(row) !== digest) refuse('DOCKER_PLAN_INSTALL_BINDING_CHANGED');
          };
          credentialDigest = (await this.#observePlanInstaller(row, current)).live.tokenDigest;
        }
      } else if (['identity-issued', 'identity-ready', 'provider-issued', 'ready'].includes(row.phase)) {
        const retainedRead =
          ['provider-issued', 'ready'].includes(row.phase) &&
          !!this.verifyExistingCredential && await this.#credentials.originalInstallerAbsent(row);
        const installed = retainedRead ? null : await this.#credentials.observe(row);
        if (installed !== null || retainedRead) {
          const readback = parseWorkerCredentialReadback(
            await this.command.run([
              'exec',
              '--env',
              'REVERIE_SESSION_ID=' + row.request.sessionId,
              '--env',
              'REVERIE_WORKER_IDENTITY_FILE=/home/agent/.reverie/docker-worker-identity',
              raw.Id,
              '/opt/reverie-worker-client/bin/reverie',
              'worker-client',
              'credential-status',
              '--expected-digest',
              row.workerImage.clientManifestDigest,
            ]),
            row.workerImage.clientManifestDigest,
            row.request.sessionId
          );
          if (retainedRead) {
            if (!this.verifyExistingCredential!(row, readback.tokenDigest) ||
              !await this.#credentials.originalInstallerAbsent(row))
              refuse('DOCKER_CONTINUATION_IDENTITY_READBACK_CHANGED');
          } else if (readback.tokenDigest !== installed) refuse('DOCKER_CONTINUATION_IDENTITY_READBACK_CHANGED');
          credentialDigest = readback.tokenDigest;
          recoveredCredential = retainedRead;
        }
      }
      if (row.destination) {
        await this.#storage.verifyDestination(row);
        await this.#ephemeral?.verifyDestination(row);
      }
    }
    const resources = raw.State.Running ? await this.resources.read(row) : null;
    const after = await this.#destination(row, () => {}, true);
    if (!after || !isDeepStrictEqual(containerReadState(after), containerReadState(raw)))
      refuse('DOCKER_CONTINUATION_DESTINATION_CHANGED_DURING_READ');
    if (recoveredCredential && (!await this.#credentials.originalInstallerAbsent(row) ||
      !this.verifyExistingCredential!(row, credentialDigest!)))
      refuse('DOCKER_CONTINUATION_IDENTITY_READBACK_CHANGED');
    return {
      original,
      state: raw.State.Running ? 'running' : 'stopped',
      provider,
      resources,
      credentialDigest,
      // Engine inspect DATA for the launch preflight: whether this laptop was
      // created with the shared model socket directory at all.
      modelSocketMounted: raw.Mounts.some((mount) => mount.Destination === BOXED_MODEL_SOCKET_DIRECTORY),
      // Made without the deployment's GPU, after the engine refused it (docker-worker-gpu-availability.ts).
      ...(this.workerImage.workerGpu && raw.Config.Labels?.[workerGpuWithheldLabel] !== undefined
        ? { gpuWithheld: true }
        : {}),
    };
  }
  async start(row: DockerEmployeeContinuationRecord, current: () => void): Promise<void> {
    const raw = await this.#destination(row);
    current();
    if (!raw || !row.destination || raw.State.Running) refuse('DOCKER_CONTINUATION_STOPPED_DESTINATION_REQUIRED');
    await this.#ephemeral?.require(row);
    current();
    this.assertPreparationCurrent(row);
    const withGpu = raw.Config.Labels?.[workerGpuLabel] !== undefined;
    try {
      await this.command.run(['container', 'start', raw.Id]);
    } catch (error) {
      if (withGpu) this.#gpuRefusal(row, error);
      this.#seccompRefusal(raw, error);
      throw error;
    }
    if (withGpu) this.gpu.attached();
  }
  /**
   * The engine would not start a laptop that carries the perf profile, and its own words name seccomp (a daemon or
   * kernel without seccomp, a profile it cannot load). No laptop is kept down for its profiler: from here on this
   * office process makes laptops with the engine's default filter. The refused laptop stays held and is rebuilt by
   * the ordinary ladder, without the profile. A new office process tries the profile again.
   */
  #seccompRefusal(raw: DockerEmployeeInspect, error: unknown): void {
    if (
      this.#seccompRefused ||
      raw.Config.Labels?.[laptopSeccompLabel] === undefined ||
      !/seccomp/i.test(error instanceof Error ? error.message : '')
    )
      return;
    this.#seccompRefused = true;
    console.warn(
      '[docker] the container engine refused to start a laptop with its perf profile; until this office restarts, new laptops get the engine default filter'
    );
  }
  async observeCodexWorkspace(
    row: DockerEmployeeContinuationRecord,
    workingDir: string,
    current: () => void
  ): Promise<DockerCodexWorkspace> {
    if (
      !workingDir.startsWith('/') ||
      /[\0\r\n]/.test(workingDir) ||
      workingDir.split('/').includes('..') ||
      workingDir.length > 4096
    )
      refuse('DOCKER_CONTINUATION_WORKSPACE_CHANGED');
    const checked = DockerEmployeeContinuationRecord.parse(row),
      digest = dockerContinuationDigest(checked);
    const inspect = async () => {
      current();
      if (dockerContinuationDigest(row) !== digest || checked.phase !== 'provider-issued' || !checked.destination)
        refuse('DOCKER_CONTINUATION_WORKSPACE_CHANGED');
      const raw = await this.#destination(checked);
      current();
      if (
        !raw?.State.Running ||
        !isDeepStrictEqual(boxedOriginal(raw, rowSubject(checked), this.deployment, true), checked.destination)
      )
        refuse('DOCKER_CONTINUATION_WORKSPACE_CHANGED');
      return raw;
    };
    const before = await inspect();
    const mounts = before.Mounts.filter(
      (m) => workingDir === m.Destination || workingDir.startsWith(m.Destination + '/')
    ).sort((a, b) => b.Destination.length - a.Destination.length);
    const mount = mounts[0];
    if (
      !mount ||
      mount.Type !== 'bind' ||
      !mount.Source ||
      mount.Destination === '/' ||
      mount.Destination.startsWith('/proc')
    )
      refuse('DOCKER_CONTINUATION_WORKSPACE_MOUNT_REQUIRED');
    current();
    const text = await this.command.run([
      'exec',
      ...DOCKER_PROVIDER_VIEW_ENV,
      checked.destination!.containerId,
      '/opt/reverie-worker-client/bin/node',
      '--input-type=commonjs',
      '-e',
      DOCKER_CODEX_WORKSPACE_PROGRAM,
      '--',
      'observe',
      workingDir,
      mount.Destination,
    ]);
    current();
    if (Buffer.byteLength(text) > 2 * 1024 * 1024) refuse('DOCKER_CONTINUATION_WORKSPACE_CHANGED');
    const result = z
      .object({
        realPath: z.string().max(4096),
        dev: z.string().regex(/^[0-9]{1,20}$/),
        ino: z.string().regex(/^[1-9][0-9]{0,19}$/),
        hooksText: z
          .string()
          .max(1024 * 1024)
          .nullable(),
      })
      .strict()
      .parse(JSON.parse(text));
    if (
      !(result.realPath === mount.Destination || result.realPath.startsWith(mount.Destination + '/')) ||
      /[\0\r\n]/.test(result.realPath)
    )
      refuse('DOCKER_CONTINUATION_WORKSPACE_CHANGED');
    await inspect();
    current();
    return Object.freeze(result);
  }
  /** Metadata/kernel reads only: no resources, credentials, helpers or provider effects. */
  async captureProviderHealth(
    row: DockerEmployeeContinuationRecord,
    binding: DockerEmployeeBinding,
    current: () => void
  ): Promise<DockerEmployeeProviderHealthProof> {
    const checked = DockerEmployeeContinuationRecord.parse(row),
      b = DockerEmployeeBinding.parse(binding),
      digest = dockerContinuationDigest(checked),
      hooks = this.providerHooks(checked);
    let revoked = false,
      livePreparation = false;
    const requireCurrent = () => {
      if (revoked) refuse('DOCKER_CONTINUATION_PROVIDER_HEALTH_CHANGED');
      try {
        current();
        this.#publishedRead(checked);
        if (livePreparation) this.assertPreparationCurrent(checked);
        if (dockerContinuationDigest(row) !== digest || !isDeepStrictEqual(this.providerHooks(checked), hooks))
          refuse('DOCKER_CONTINUATION_PROVIDER_HEALTH_CHANGED');
      } catch (error) {
        revoked = true;
        throw error;
      }
    };
    requireCurrent();
    if (
      !checked.destination ||
      b.containerId !== checked.destination.containerId ||
      b.imageId !== checked.workerImage.imageId ||
      b.operationId !== checked.request.operationId ||
      b.sessionId !== checked.request.sessionId ||
      b.sessionGeneration !== checked.request.sessionGeneration ||
      b.credentialId !== checked.credentialId ||
      b.originalDigest !== dockerContinuationDigest(checked.destination) ||
      b.policyDigest !== dockerContinuationDigest(checked.policy)
    )
      refuse('DOCKER_CONTINUATION_PROVIDER_HEALTH_CHANGED');
    if (checked.phase !== 'provider-issued' && checked.phase !== 'ready')
      refuse('DOCKER_CONTINUATION_READY_PROVIDER_REQUIRED');
    const sameRow = this.#reattached.get(checked.employeeId);
    const reattached = sameRow?.row === digest ? sameRow : undefined;
    let initialState: ReturnType<typeof containerReadState> | undefined;
    const inspect = async () => {
      requireCurrent();
      const raw = reattached
        ? await this.#boundDestination(checked, requireCurrent, true)
        : await this.#destination(checked, requireCurrent, true);
      requireCurrent();
      if (
        !raw ||
        !boundDestinationMatches(raw, checked, this.deployment, !!reattached) ||
        raw.State.Paused ||
        raw.State.Restarting ||
        raw.State.Dead
      )
        refuse('DOCKER_CONTINUATION_PROVIDER_HEALTH_CHANGED');
      if (initialState && !isDeepStrictEqual(initialState, containerReadState(raw)))
        refuse('DOCKER_CONTINUATION_PROVIDER_HEALTH_CHANGED');
      initialState ??= containerReadState(raw);
      if (reattached && raw.State.Running && !isDeepStrictEqual(initialState, reattached.state))
        refuse('DOCKER_CONTINUATION_PROVIDER_HEALTH_CHANGED');
      return raw;
    };
    const firstContainer = await inspect();
    if (!firstContainer.State.Running) {
      const second = await inspect();
      if (second.State.Running || firstContainer.State.Pid !== 0 || second.State.Pid !== 0)
        refuse('DOCKER_CONTINUATION_PROVIDER_HEALTH_CHANGED');
      return new DockerEmployeeProviderHealthProof(
        healthOrigin,
        b,
        checked.employeeId,
        checked.owner,
        'stopped',
        requireCurrent
      );
    }
    const pane = async () => {
      requireCurrent();
      const text = await this.command.run([
        'exec',
        ...DOCKER_PROVIDER_VIEW_ENV,
        b.containerId,
        '/opt/reverie-worker-client/bin/node',
        '--input-type=commonjs',
        '-e',
        DOCKER_PROVIDER_VIEW_PROGRAM,
        '--',
        ...dockerProviderRuntimeArguments(checked.version === 3 ? checked.planReplacement.runtimeNamespace : undefined),
        'presence',
        b.sessionId,
        b.operationId,
        hooks.kind,
      ]);
      requireCurrent();
      if (text === DOCKER_PROVIDER_VIEW_NO_TOOLS) this.#withoutTools(b.imageId);
      // The retained pane of an exited provider hosts no provider process.
      if (text === 'ABSENT\n' || exitedProvider(text)) {
        this.#toolsAnswered(b.imageId, checked.workerImage.clientManifestDigest);
        return null;
      }
      if (Buffer.byteLength(text) > 1024) refuse('DOCKER_CONTINUATION_PROVIDER_HEALTH_CHANGED');
      const value = providerPane.parse(JSON.parse(text));
      if (value.hooks.kind !== hooks.kind) refuse('DOCKER_CONTINUATION_PROVIDER_HEALTH_CHANGED');
      this.#toolsAnswered(b.imageId, checked.workerImage.clientManifestDigest);
      return value;
    };
    const first = await pane(),
      middle = await inspect();
    if (!middle.State.Running) refuse('DOCKER_CONTINUATION_PROVIDER_HEALTH_CHANGED');
    const second = await pane(),
      last = await inspect();
    if (!last.State.Running || !isDeepStrictEqual(first, second)) refuse('DOCKER_CONTINUATION_PROVIDER_HEALTH_CHANGED');
    requireCurrent();
    if (first === null)
      return new DockerEmployeeProviderHealthProof(
        healthOrigin,
        b,
        checked.employeeId,
        checked.owner,
        'absent',
        requireCurrent
      );
    if (reattached) {
      await this.#ephemeral!.verifyExistingDestination(checked, last, requireCurrent);
      requireCurrent();
    } else if (this.#ephemeral) {
      // LIVE may expose a retained private view. Re-earn actual leaf custody
      // read-only after restart; no preparation or helper effect is allowed.
      await this.#ephemeral.verifyDestination(checked);
      livePreparation = true;
      requireCurrent();
    }
    if (checked.version === 3 && !reattached) {
      await this.#observePlanInstaller(checked, requireCurrent);
      requireCurrent();
    }
    if (this.#ephemeral || checked.version === 3) {
      // The added metadata await must not turn an earlier Native observation
      // into a stale live proof. Bind the same current provider again.
      const confirmed = await pane(),
        container = await inspect();
      requireCurrent();
      if (!container.State.Running || !isDeepStrictEqual(first, confirmed))
        refuse('DOCKER_CONTINUATION_PROVIDER_HEALTH_CHANGED');
    }
    const view = new DockerEmployeeProviderView(
      providerViewOrigin,
      {
        ...first,
        mode: hooks.mode,
        hooks: first.hooks.kind === 'none' ? { kind: 'none', mode: hooks.mode } : first.hooks,
        employeeId: checked.employeeId,
        containerId: b.containerId,
        imageId: b.imageId,
        operationId: b.operationId,
        sessionId: b.sessionId,
        sessionGeneration: b.sessionGeneration,
        clientManifestDigest: checked.workerImage.clientManifestDigest,
        ...(checked.version === 3
          ? {
              planReplacement: dockerPlanProviderSelection(checked.planReplacement),
            }
          : {}),
      },
      requireCurrent
    );
    return new DockerEmployeeProviderHealthProof(
      healthOrigin,
      b,
      checked.employeeId,
      checked.owner,
      'live',
      requireCurrent,
      view
    );
  }
  /** Existing provider reads only. Never configure, begin, identity or paid launch authority. */
  existingResourcePolicyCurrent(
    row: DockerEmployeeContinuationRecord,
    actual: DockerEmployeeResourcePolicy | null
  ): boolean {
    if (!actual) return false;
    if (isDeepStrictEqual(actual, row.policy)) return true;
    requireDockerEffectiveResourceProof(this.resources.existingPolicy?.(row, actual), row, actual);
    return true;
  }
  /** Canonical mode chooses only the hook requirement; it grants no native/view authority. */
  private providerHooks(row: DockerEmployeeContinuationRecord): {
    mode: string;
    kind: 'none' | 'generation';
    capability: 'none' | 'always' | 'supervised';
  } {
    const policy = dockerProviderHookPolicy(this.providerMode(row));
    if (!policy) refuse('DOCKER_CONTINUATION_PROVIDER_VIEW_CHANGED');
    return policy;
  }
  async #reattachCredential(
    row: DockerEmployeeContinuationRecord,
    home: DockerCredentialHome & { readonly originalHomeDev: string },
    current: () => void,
    canonicalAuthDigest?: string
  ): Promise<string> {
    const task = this.journal.read(row, 'identity-helper');
    if (!row.destination || task?.phase !== 'completed' || task.imageId !== row.workerImage.imageId ||
      task.name !== 'reverie-boxed-identity-' + dockerContinuationDigest([this.boxId, 'identity-helper', row.request.operationId]))
      refuse('DOCKER_CONTINUATION_REATTACH_IDENTITY_UNCONFIRMED');
    const cid = row.destination.containerId, manifest = row.workerImage.clientManifestDigest;
    const client = ['/opt/reverie-worker-client/bin/reverie', 'worker-client'];
    current();
    await this.command.run(['exec', cid, ...client, 'status', '--expected-digest', manifest]);
    current();
    if (row.version === 3) {
      const account = row.planReplacement.account;
      const body = await this.command.run([
        'exec', cid, ...client, 'plan-status', '--expected-digest', manifest,
        '--projection-digest', account.projectionDigest, '--operation', row.request.operationId,
        '--container-id', cid, '--read-mode', 'live', '--home-dev', home.dev, '--home-ino', home.ino,
      ]);
      current();
      if (Buffer.byteLength(body) > 8192) refuse('DOCKER_CONTINUATION_REATTACH_IDENTITY_UNCONFIRMED');
      const live = DockerPlanLiveReceipt.parse(parseBoxedConfigurationJson(body));
      if (live.operationId !== row.request.operationId || live.sessionId !== row.request.sessionId ||
        live.containerId !== cid || live.projectionDigest !== account.projectionDigest ||
        live.accountId !== account.id || live.provider !== account.provider ||
        live.contextInputDigest !== account.contextDigest || live.homeDev !== home.dev ||
        live.homeIno !== home.ino || live.configDev !== home.dev)
        refuse('DOCKER_CONTINUATION_REATTACH_IDENTITY_UNCONFIRMED');
      // The installer ran on the held HOME filesystem. Recover its exact
      // recorded digest from the current capsule metadata and original device.
      const initial = DockerPlanInitialReceipt.parse({
        ...live, purpose: 'reverie-plan-installed-v1', readMode: 'initial',
        homeDev: home.originalHomeDev, configDev: home.originalHomeDev,
        observedAuthDigest: live.installedAuthDigest, observedContextDigest: live.contextDigest,
      });
      if (task.resultDigest !== dockerContinuationDigest(initial))
        refuse('DOCKER_CONTINUATION_REATTACH_IDENTITY_UNCONFIRMED');
      if (canonicalAuthDigest !== undefined &&
          (live.installedAuthDigest !== canonicalAuthDigest || live.observedAuthDigest !== canonicalAuthDigest))
        refuse('DOCKER_PLAN_ACCOUNT_AUTH_CHANGED');
      return live.tokenDigest;
    }
    const live = parseWorkerCredentialReadback(await this.command.run([
      'exec', '--env', 'REVERIE_SESSION_ID=' + row.request.sessionId,
      '--env', 'REVERIE_WORKER_IDENTITY_FILE=/home/agent/.reverie/docker-worker-identity',
      cid, ...client, 'credential-status', '--expected-digest', manifest,
    ]), manifest, row.request.sessionId);
    current();
    if (task.resultDigest !== dockerContinuationDigest({
      version: 1, purpose: 'reverie-worker-credential-installed-v1',
      manifestDigest: manifest, sessionId: row.request.sessionId, tokenDigest: live.tokenDigest,
      homeDev: home.originalHomeDev, homeIno: home.ino,
    })) refuse('DOCKER_CONTINUATION_REATTACH_IDENTITY_UNCONFIRMED');
    return live.tokenDigest;
  }
  /** Reobserve one canonically bound, already running pane after a lost
   * storage-holder process. This never resolves or replays a prior effect. */
  async captureReattachedProviderView(
    row: DockerEmployeeContinuationRecord,
    policy: DockerEmployeeResourcePolicy,
    helper: DockerWorkerReattachHelper,
    current: () => void,
    canonicalAuthDigest?: string
  ): Promise<DockerEmployeeProviderView | 'stopped' | undefined> {
    current();
    const checked = DockerEmployeeContinuationRecord.parse(row);
    if (!checked.destination || !['ready', 'provider-issued'].includes(checked.phase)) return;
    const raw = await this.#boundDestination(checked, current, true);
    if (!raw.State.Running) {
      current();
      return raw.State.Status === 'exited' && raw.State.Pid === 0 &&
        !raw.State.Restarting && !raw.State.Paused && !raw.State.Dead ? 'stopped' : undefined;
    }
    const state = containerReadState(raw);
    const home = await this.#storage.readExistingReference(checked, raw, (destination, seen) =>
      helper.storage(destination, seen, current), current);
    if (!home) return;
    if (!this.resources.readExistingAfterHostRestart || !this.#ephemeral ||
      this.journal.read(checked, 'leaf-helper')?.phase !== 'completed')
      refuse('DOCKER_CONTINUATION_REATTACH_POLICY_UNCONFIRMED');
    const tokenDigest = await this.#reattachCredential(checked, home, current, canonicalAuthDigest);
    await helper.credential(checked, tokenDigest, current);
    await this.#ephemeral.verifyExistingDestination(checked, raw, current);
    current();
    const limits = await this.resources.readExistingAfterHostRestart(checked, policy, current);
    current();
    if (!isDeepStrictEqual(limits, policy)) refuse('DOCKER_CONTINUATION_REATTACH_POLICY_UNCONFIRMED');
    const view = await this.#captureProviderView(row, current, state);
    current();
    this.#reattached.set(checked.employeeId, { row: dockerContinuationDigest(checked), state });
    return view;
  }
  captureProviderView(row: DockerEmployeeContinuationRecord, current: () => void): Promise<DockerEmployeeProviderView> {
    return this.#captureProviderView(row, current);
  }
  async #captureProviderView(
    row: DockerEmployeeContinuationRecord,
    current: () => void,
    reattached?: ReturnType<typeof containerReadState>
  ): Promise<DockerEmployeeProviderView> {
    const checked = DockerEmployeeContinuationRecord.parse(row);
    const digest = dockerContinuationDigest(checked),
      hooks = this.providerHooks(checked);
    let revoked = false;
    const requireCurrent = () => {
      if (revoked) refuse('DOCKER_CONTINUATION_PROVIDER_VIEW_CHANGED');
      try {
        current();
        this.#publishedRead(checked);
        this.assertPreparationCurrent(checked);
        if (dockerContinuationDigest(row) !== digest || !isDeepStrictEqual(this.providerHooks(checked), hooks))
          refuse('DOCKER_CONTINUATION_PROVIDER_VIEW_CHANGED');
      } catch (cause) {
        revoked = true;
        throw cause;
      }
    };
    requireCurrent();
    if (!['ready', 'provider-issued'].includes(checked.phase) || !checked.destination)
      refuse('DOCKER_CONTINUATION_READY_PROVIDER_REQUIRED');
    if (!reattached && checked.version === 3) {
      await this.#observePlanInstaller(checked, requireCurrent);
      requireCurrent();
    }
    if (!reattached && checked.phase === 'provider-issued') {
      // A retained dispatch fence grants no attachment. Earn every original
      // storage/credential/resource observation before the private native view.
      const seen = await DockerEmployeeEngine.prototype.observeDestination.call(this, checked);
      requireCurrent();
      if (
        !seen ||
        seen.state !== 'running' ||
        seen.provider.kind !== 'running' ||
        seen.provider.sessionId !== checked.request.sessionId ||
        seen.provider.operationId !== checked.request.operationId ||
        !this.existingResourcePolicyCurrent(checked, seen.resources) ||
        !/^[a-f0-9]{64}$/.test(seen.credentialDigest ?? '')
      )
        refuse('DOCKER_CONTINUATION_EXISTING_PROVIDER_UNCONFIRMED');
    }
    let initialState = reattached;
    const inspect = async () => {
      requireCurrent();
      const raw = reattached
        ? await this.#boundDestination(checked, requireCurrent, true)
        : await this.#destination(checked, requireCurrent, true);
      requireCurrent();
      if (
        !raw?.State.Running ||
        !boundDestinationMatches(raw, checked, this.deployment, !!reattached)
      )
        refuse('DOCKER_CONTINUATION_PROVIDER_VIEW_CHANGED');
      if (initialState && !isDeepStrictEqual(initialState, containerReadState(raw)))
        refuse('DOCKER_CONTINUATION_PROVIDER_VIEW_CHANGED');
      initialState ??= containerReadState(raw);
      return raw;
    };
    const pane = async () => {
      requireCurrent();
      const raw = await this.command.run([
        'exec',
        ...DOCKER_PROVIDER_VIEW_ENV,
        checked.destination!.containerId,
        '/opt/reverie-worker-client/bin/node',
        '--input-type=commonjs',
        '-e',
        DOCKER_PROVIDER_VIEW_PROGRAM,
        '--',
        ...dockerProviderRuntimeArguments(checked.version === 3 ? checked.planReplacement.runtimeNamespace : undefined),
        'observe',
        checked.request.sessionId,
        checked.request.operationId,
        hooks.kind,
      ]);
      requireCurrent();
      if (Buffer.byteLength(raw) > 1024) refuse('DOCKER_CONTINUATION_PROVIDER_VIEW_CHANGED');
      const value = providerPane.parse(JSON.parse(raw));
      if (value.hooks.kind !== hooks.kind) refuse('DOCKER_CONTINUATION_PROVIDER_VIEW_CHANGED');
      return value;
    };
    if (!reattached) await this.#ephemeral?.verifyDestination(checked);
    requireCurrent();
    await inspect();
    const first = await pane();
    await inspect();
    const second = await pane();
    await inspect();
    requireCurrent();
    if (!isDeepStrictEqual(first, second)) refuse('DOCKER_CONTINUATION_PROVIDER_VIEW_CHANGED');
    return new DockerEmployeeProviderView(
      providerViewOrigin,
      {
        ...first,
        mode: hooks.mode,
        hooks: first.hooks.kind === 'none' ? { kind: 'none', mode: hooks.mode } : first.hooks,
        employeeId: checked.employeeId,
        containerId: checked.destination.containerId,
        imageId: checked.workerImage.imageId,
        operationId: checked.request.operationId,
        sessionId: checked.request.sessionId,
        sessionGeneration: checked.request.sessionGeneration,
        clientManifestDigest: checked.workerImage.clientManifestDigest,
        ...(checked.version === 3
          ? {
              planReplacement: dockerPlanProviderSelection(checked.planReplacement),
            }
          : {}),
      },
      requireCurrent
    );
  }
  async configureResources(row: DockerEmployeeContinuationRecord, current: () => void): Promise<void> {
    const raw = await this.#destination(row);
    current();
    if (!raw?.State.Running) refuse('DOCKER_CONTINUATION_CONTAINER_STOPPED');
    await this.resources.configure(row, current);
  }
  /** Journal metadata only: this operation's started pool writer proved terminal and failed. */
  async settlePoolWriter(row: DockerEmployeeContinuationRecord, current: () => void): Promise<void> {
    await this.resources.settleFailedWriter?.(row, current);
  }
  /** Re-applies the approved limits of one published, running laptop in place.
   * The laptop is never stopped, started or recreated here. */
  async repairResources(row: DockerEmployeeContinuationRecord, current: () => void): Promise<void> {
    await this.restoreResources(row, current);
  }
  /** The same repair, saying whether the approved limits were already in place (`unchanged`) or were written again
   * and read back (`restored`). */
  async restoreResources(row: DockerEmployeeContinuationRecord, current: () => void): Promise<'unchanged' | 'restored'> {
    const raw = await this.#destination(row, current, true);
    current();
    if (!raw?.State.Running) refuse('DOCKER_CONTINUATION_CONTAINER_STOPPED');
    if (!this.resources.repairLeaf) refuse('DOCKER_RESOURCE_REPAIR_UNAVAILABLE');
    return this.resources.repairLeaf(row, current);
  }
  /** Journal metadata only: a started resource writer proved terminal and failed. */
  async settleResourceWriter(row: DockerEmployeeContinuationRecord, current: () => void): Promise<void> {
    const raw = await this.#destination(row);
    current();
    if (!raw?.State.Running) refuse('DOCKER_CONTINUATION_CONTAINER_STOPPED');
    await this.resources.settleFailedWriter?.(row, current);
  }
  async provisionIdentity(row: DockerEmployeeContinuationRecord, token: string, current: () => void): Promise<void> {
    const raw = await this.#destination(row);
    current();
    if (!raw?.State.Running) refuse('DOCKER_CONTINUATION_CONTAINER_STOPPED');
    if (token.length > 2048 || /[\r\n\0]/.test(token)) refuse('DOCKER_CONTINUATION_IDENTITY_INVALID');
    await this.#credentials.provision(row, token, current);
  }

  /**
   * The laptop itself answered that its image carries no worker tools (`DOCKER_PROVIDER_VIEW_NO_TOOLS`). No agent can
   * run in it and no read of it will ever succeed, so this is named instead of being left as a read that failed.
   * A laptop of the image this office makes laptops from today says the office's own image is at fault: a rebuild
   * would make the same laptop again. One of an earlier image is a laptop of an image this office no longer uses.
   */
  #withoutTools(imageId: string): never {
    // The laptop's own answer overrules whatever the image's label or a probe of it said. Where the office can make
    // laptops from another image (docker-laptop-image-selection.ts) it does so from the next ask on, and this laptop
    // is then one of an image no longer in use, which is rebuilt. Only while it has no other image is this held.
    try {
      this.workerImage.withoutTools?.(imageId);
    } catch {
      // Recording the answer is never part of the read.
    }
    return refuse(
      imageId === this.workerImage.imageId
        ? 'DOCKER_CONTINUATION_WORKER_TOOLS_MISSING'
        : 'DOCKER_CONTINUATION_WORKER_IMAGE_CHANGED'
    );
  }
  /** A presence read of a laptop of this image answered: recorded as an image in which an agent can run. */
  #toolsAnswered(imageId: string, clientManifestDigest: string): void {
    try {
      this.workerImage.confirmed?.({ imageId, clientManifestDigest });
    } catch {
      // Recording the answer is never part of the read.
    }
  }
  async #provider(
    original: DockerEmployeeOriginal,
    row: DockerEmployeeContinuationRecord
  ): Promise<DockerContainerObservation['provider']> {
    const hooks = this.providerHooks(row);
    const output = await this.command.run([
      'exec',
      ...DOCKER_PROVIDER_VIEW_ENV,
      original.containerId,
      '/opt/reverie-worker-client/bin/node',
      '--input-type=commonjs',
      '-e',
      DOCKER_PROVIDER_VIEW_PROGRAM,
      '--',
      ...dockerProviderRuntimeArguments(row.version === 3 ? row.planReplacement.runtimeNamespace : undefined),
      'presence',
      original.sessionId,
      row.request.operationId,
      hooks.kind,
    ]);
    if (!isDeepStrictEqual(this.providerHooks(row), hooks)) refuse('DOCKER_CONTINUATION_PROVIDER_VIEW_CHANGED');
    if (output === DOCKER_PROVIDER_VIEW_NO_TOOLS) this.#withoutTools(original.imageId);
    // Every other answer the read gives comes after it found the image's tmux: an agent can run in this image.
    const answered = () =>
      this.#toolsAnswered(original.imageId, row.workerImage.clientManifestDigest);
    if (output === 'ABSENT\n') {
      answered();
      return { kind: 'absent' };
    }
    const exit = exitedProvider(output);
    if (exit) {
      answered();
      return { kind: 'exited', exit };
    }
    if (Buffer.byteLength(output) > 1024) refuse('DOCKER_CONTINUATION_PROVIDER_VIEW_CHANGED');
    if (providerPane.parse(JSON.parse(output)).hooks.kind !== hooks.kind)
      refuse('DOCKER_CONTINUATION_PROVIDER_VIEW_CHANGED');
    answered();
    return {
      kind: 'running',
      operationId: row.request.operationId,
      sessionId: original.sessionId,
    };
  }
}
