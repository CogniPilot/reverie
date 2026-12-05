/** Owner decision, status and application of the employee group CPU ceiling.
 * Approving records the owner's value. Applying writes exactly the approved
 * value through the resource controller's fixed writer, and the status reports
 * what a fresh pool observation shows. Nothing here chooses a value. */
import type { CompanyService } from './company-service.js';
import type { DockerEmployeeResourcePolicy } from './docker-employee-continuation-data.js';
import { DockerEmployeeContinuationError, dockerContinuationDigest } from './docker-employee-continuation.js';
import {
  DockerPoolCpuCeilingApproval,
  dockerPoolCpuCeilingDefault,
  dockerPoolCpuCeilingObserved,
  dockerPoolCpuCeilingState,
  dockerPoolCpuMax,
  type DockerPoolCpuCeilingState,
} from './docker-pool-cpu-ceiling-data.js';
import type { DockerPoolCpuCeilingStore } from './docker-pool-cpu-ceiling-store.js';

export interface DockerPoolCpuObserver {
  /** Fresh native pool observation. Read-only. */
  observePoolCpu(current: () => void): Promise<{ cpuMax: string; cpus: number }>;
  /** Whether this office can write a ceiling at all (a writer image is selected). */
  canWritePoolCpuMax?(): boolean;
  /** Writes the ceiling to the pool and reads the kernel back. Every laptop keeps running. */
  writePoolCpuMax?(
    pool: DockerEmployeeResourcePolicy['pool'],
    cpuCores: number | null,
    current: () => void
  ): Promise<'unchanged' | 'written'>;
}
export interface DockerPoolCpuCeilingStatus {
  readonly boxId: string;
  readonly scope: 'all-employees';
  readonly approved: { revision: string; cpuCores: number | null; cpuMax: string } | null;
  /** Suggested value for the approved pool CPU set. Never applied by itself. */
  readonly proposed: { cpuCores: number; poolCpus: number } | null;
  /** What a fresh pool observation shows: the kernel value and the CPUs the pool runs on. */
  readonly effective: { cpuMax: string; cpuCores: number | null; poolCpus: number } | null;
  readonly state: DockerPoolCpuCeilingState;
  readonly code?: string;
  readonly enforcement: 'observed' | 'not-observed';
  /** Whether this office can write a ceiling. False: an approval is recorded and stays pending. */
  readonly writable: boolean;
  readonly allowedActions: readonly ('approve' | 'apply')[];
}
/** What applying the approved ceiling did, as the kernel showed it afterwards. */
export interface DockerPoolCpuCeilingApplied {
  readonly result: 'unchanged' | 'written';
  readonly approved: { revision: string; cpuCores: number | null; cpuMax: string };
  readonly effective: { cpuMax: string; cpuCores: number | null; poolCpus: number };
  readonly state: 'applied';
  readonly enforcement: 'observed';
}
function refuse(code: string): never {
  throw new DockerEmployeeContinuationError(code);
}
function approvedView(value: DockerPoolCpuCeilingApproval | undefined) {
  return value
    ? { revision: value.revision, cpuCores: value.cpuCores, cpuMax: dockerPoolCpuMax(value.cpuCores) }
    : null;
}
export class DockerPoolCpuCeiling {
  constructor(
    private readonly company: Pick<CompanyService, 'store'>,
    private readonly store: DockerPoolCpuCeilingStore,
    private readonly resources: DockerPoolCpuObserver,
    private readonly boxId: string,
    private readonly runtimeCurrent: () => void
  ) {}

  /** The one pool policy the owner approved for the employees. Undefined before any resource policy is approved. */
  #pool(): DockerEmployeeResourcePolicy['pool'] | undefined {
    const pools = this.company.store
      .snapshot()
      .employees.flatMap((employee) => (employee.dockerResourcePolicy ? [employee.dockerResourcePolicy.pool] : []));
    if (!pools.length) return undefined;
    const first = dockerContinuationDigest(pools[0]);
    if (pools.some((pool) => dockerContinuationDigest(pool) !== first))
      refuse('DOCKER_POOL_CPU_CEILING_POOL_POLICY_CHANGED');
    return pools[0]!;
  }
  /** Kernel cpu.max values of the ceilings the owner approved, for every pool check of this box: a plan move
   * reads the pool with its own controller and must accept the same ceilings. Approves nothing by itself. */
  acceptedCpuMax(): readonly string[] {
    return this.store.acceptedCpuMax();
  }
  /** CPUs in that pool's CPU set. */
  #poolCpus(): number | undefined {
    return this.#pool()?.allowedCpus.length;
  }
  #writable(): boolean {
    return !!this.resources.writePoolCpuMax && this.resources.canWritePoolCpuMax?.() === true;
  }

  async status(authority: () => void): Promise<DockerPoolCpuCeilingStatus> {
    const current = () => {
      this.runtimeCurrent();
      authority();
    };
    current();
    const approved = this.store.approved(),
      earlier = this.store.recentCpuMax();
    let poolCpus: number | undefined, code: string | undefined;
    try {
      poolCpus = this.#poolCpus();
    } catch (cause) {
      if (!(cause instanceof DockerEmployeeContinuationError)) throw cause;
      code = cause.code;
    }
    let effective: DockerPoolCpuCeilingStatus['effective'] = null;
    try {
      const seen = await this.resources.observePoolCpu(current);
      effective = { ...dockerPoolCpuCeilingObserved(seen.cpuMax), poolCpus: seen.cpus };
    } catch (cause) {
      // Revoked authority is never reported as a failed native read.
      current();
      code ??=
        cause instanceof DockerEmployeeContinuationError ? cause.code : 'DOCKER_POOL_CPU_OBSERVATION_UNCONFIRMED';
    }
    current();
    return {
      boxId: this.boxId,
      scope: 'all-employees',
      approved: approvedView(approved),
      proposed: poolCpus === undefined ? null : { cpuCores: dockerPoolCpuCeilingDefault(poolCpus), poolCpus },
      effective,
      state: dockerPoolCpuCeilingState(approved, earlier, effective?.cpuMax),
      ...(code ? { code } : {}),
      enforcement: effective ? 'observed' : 'not-observed',
      writable: this.#writable(),
      allowedActions:
        poolCpus === undefined
          ? []
          : approved && this.#writable() && effective?.cpuMax !== dockerPoolCpuMax(approved.cpuCores)
            ? ['approve', 'apply']
            : ['approve'],
    };
  }

  /** Durable owner decision. The caller has already proven a human owner. */
  async approve(
    input: { revision: string; expectedRevision: string | null; cpuCores: number | null },
    owner: string | undefined,
    authority: () => void
  ) {
    const current = () => {
      this.runtimeCurrent();
      authority();
    };
    current();
    const poolCpus = this.#poolCpus();
    if (poolCpus === undefined) refuse('DOCKER_POOL_CPU_CEILING_POOL_POLICY_REQUIRED');
    if (input.cpuCores !== null && input.cpuCores > poolCpus) refuse('DOCKER_POOL_CPU_CEILING_EXCEEDS_POOL');
    const saved = await this.store.approve(
      DockerPoolCpuCeilingApproval.parse({
        version: 1,
        purpose: 'reverie-boxed-pool-cpu-ceiling-v1',
        revision: input.revision,
        owner: owner ?? null,
        boxId: this.boxId,
        scope: 'all-employees',
        cpuCores: input.cpuCores,
        poolCpus,
      }),
      input.expectedRevision,
      current
    );
    current();
    return { approved: approvedView(saved)!, state: 'approval-saved' as const, enforcement: 'not-observed' as const };
  }

  /** Writes the approved ceiling to the pool. `current` is the caller's standing: the owner's request, or the
   * runtime alone when the office puts an already approved ceiling back. */
  async #write(current: () => void): Promise<DockerPoolCpuCeilingApplied> {
    current();
    const approved = this.store.approved();
    if (!approved) refuse('DOCKER_POOL_CPU_CEILING_NOT_APPROVED');
    const pool = this.#pool();
    if (!pool) refuse('DOCKER_POOL_CPU_CEILING_POOL_POLICY_REQUIRED');
    if (!this.#writable()) refuse('DOCKER_POOL_CPU_HELPER_REQUIRED');
    if (approved.cpuCores !== null && approved.cpuCores > pool.allowedCpus.length)
      refuse('DOCKER_POOL_CPU_CEILING_EXCEEDS_POOL');
    const result = await this.resources.writePoolCpuMax!(pool, approved.cpuCores, current);
    current();
    const view = approvedView(approved)!;
    return {
      result,
      approved: view,
      effective: { ...dockerPoolCpuCeilingObserved(view.cpuMax), poolCpus: pool.allowedCpus.length },
      state: 'applied',
      enforcement: 'observed',
    };
  }

  /** The owner applies the ceiling they approved. Every laptop keeps running. */
  apply(authority: () => void): Promise<DockerPoolCpuCeilingApplied> {
    return this.#write(() => {
      this.runtimeCurrent();
      authority();
    });
  }

  /** After the owner's decision is saved: apply it at once where this office can. A refusal leaves the decision
   * saved and pending, with its code; an office that cannot write reports the saved decision alone. */
  async applySaved<T extends { approved: unknown }>(
    saved: T,
    authority: () => void
  ): Promise<T | DockerPoolCpuCeilingApplied | (T & { state: 'pending'; code: string })> {
    if (!this.#writable()) return saved;
    try {
      return await this.apply(authority);
    } catch (cause) {
      if (!(cause instanceof DockerEmployeeContinuationError)) throw cause;
      authority();
      return { ...saved, state: 'pending', code: cause.code };
    }
  }

  /** The office puts the approved ceiling back when the kernel no longer shows it, for example after the host
   * restarted and the pool was made again without one. It never chooses a value and does nothing without an
   * approval or without a writer. */
  async reconcile(): Promise<'skipped' | 'applied' | 'written'> {
    const current = () => this.runtimeCurrent();
    current();
    const approved = this.store.approved();
    if (!approved || !this.#writable()) return 'skipped';
    const seen = await this.resources.observePoolCpu(current);
    if (seen.cpuMax === dockerPoolCpuMax(approved.cpuCores)) return 'applied';
    await this.#write(current);
    return 'written';
  }
}
