import type { DockerWorkerGpuAvailability } from './docker-worker-gpu-availability.js';
import { dockerPlanWorkerContainerIds } from './docker-plan-worker-inventory.js';
/** One original target's existing Engine/helper tasks in the SAME PlanMoves
 * journal. No independent task writer or replacement effect retry exists. */
import { isDeepStrictEqual } from 'node:util';
import { DockerEmployeeEngine, type DockerEmployeeImageConfiguration } from './docker-employee-engine.js';
import { DockerContainedResources } from './docker-contained-resource-controller.js';
import type { DockerResourceRevisionStore } from './docker-resource-revisions.js';
import type { DockerResourceRepairJournal } from './docker-resource-repair-journal.js';
import type { CompanyDockerContinuationStore } from './docker-employee-store.js';
import type { PlanMoveStore } from './plan-move-store.js';
import type { DockerEngineCommand } from './docker-engine-command.js';
import {
  DockerEmployeePlanReplacementWorkRecord,
  type DockerEmployeeContinuationRecord,
} from './docker-employee-continuation-data.js';
import { allowedDockerTaskTransition, type DockerContinuationTaskJournal } from './docker-continuation-task.js';
import { allowedEphemeralTransition, type EphemeralJournal } from './docker-ephemeral-data.js';
import type { PlanMoveDockerJournal } from './plan-move-docker.js';
import { PlanMoveError } from './plan-move.js';
import { runTargetFlow, writeTargetCursor } from './docker-plan-target-effects.js';
import { nativeOffice, type NativePlanProvisionEffect, type NativePlanTargetProvisionStep } from './owner-auth/native-module.js';
function same(a: unknown, b: unknown) {
  return isDeepStrictEqual(a, b);
}
function stable(row: DockerEmployeeContinuationRecord) {
  const {
    phase: _phase,
    tasks: _tasks,
    pool: _pool,
    destination: _destination,
    ephemeralRestoration: _ephemeral,
    ...fixed
  } = row;
  return fixed;
}
export interface DockerPlanWorkComposition {
  readonly command: DockerEngineCommand;
  readonly deployment: string;
  readonly boxId: string;
  readonly helperImageId: string;
  readonly memoryHighHelperImageId?: string;
  readonly poolRestoreHelperImageId?: string;
  readonly leafWriterHelperImageId?: string;
  readonly previousLeafWriterHelperImageIds?: readonly string[];
  /** Group CPU ceilings the owner approved. Without them a pool that carries one reads as changed. */
  readonly approvedPoolCpuMax?: () => readonly string[];
  readonly target: DockerEmployeeImageConfiguration;
  readonly canonical: CompanyDockerContinuationStore;
  readonly moves: PlanMoveStore;
  readonly revisions: DockerResourceRevisionStore;
  readonly repairs?: DockerResourceRepairJournal;
  readonly providerMode: string;
  /** The office-wide record of whether the laptop GPU can be attached (docker-worker-gpu-availability.ts). */
  readonly gpu?: DockerWorkerGpuAvailability;
}
export class DockerPlanMoveWork {
  readonly engine: DockerEmployeeEngine;
  readonly resources: DockerContainedResources;
  readonly #journal: PlanMoveDockerJournal;
  constructor(d: DockerPlanWorkComposition, journal: PlanMoveDockerJournal) {
    this.#journal = journal;
    const checked = (input: DockerEmployeeContinuationRecord) => {
      journal.current();
      const row = journal.read().work;
      if (!row || !same(stable(input), stable(row))) throw new PlanMoveError('The original target work changed', 409);
      return row;
    };
    const port: DockerContinuationTaskJournal & EphemeralJournal = {
      read: (row, role) => structuredClone(checked(row).tasks?.find((t) => t.role === role)),
      publish: async (input, before, next, current) => {
        current();
        const row = checked(input),
          actual = row.tasks?.find((t) => t.role === next.role);
        if (!same(before, actual) || !allowedDockerTaskTransition(actual, next))
          throw new PlanMoveError('The original native task changed', 409);
        const state = journal.read(),
          work = { ...row, tasks: [...(row.tasks ?? []).filter((t) => t.role !== next.role), structuredClone(next)] };
        await journal.publish(state, { ...state, work });
        current();
        return checked(input);
      },
      readEphemeral: (row) => structuredClone(checked(row).ephemeralRestoration),
      publishEphemeral: async (input, before, next, current) => {
        current();
        const row = checked(input);
        if (!same(before, row.ephemeralRestoration) || !allowedEphemeralTransition(before, next))
          throw new PlanMoveError('The original ephemeral task changed', 409);
        const state = journal.read();
        await journal.publish(state, { ...state, work: { ...row, ephemeralRestoration: structuredClone(next) } });
        current();
        checked(input);
      },
    };
    this.resources = new DockerContainedResources(
      d.command,
      port,
      {
        boxId: d.boxId,
        deployment: d.deployment,
        helperImageId: d.helperImageId,
        memoryHighHelperImageId: d.memoryHighHelperImageId,
        poolRestoreHelperImageId: d.poolRestoreHelperImageId,
        leafWriterHelperImageId: d.leafWriterHelperImageId,
        previousLeafWriterHelperImageIds: d.previousLeafWriterHelperImageIds,
        ...(d.approvedPoolCpuMax ? { approvedPoolCpuMax: d.approvedPoolCpuMax } : {}),
        selectedWorkerContainerIds: () =>
          dockerPlanWorkerContainerIds(
            () => d.canonical.resourceInventory(),
            d.moves,
            () => journal.current()
          ),
        retainedPoolConfigurationTasks: () =>
          d.canonical.retainedPoolConfigurationTasks(
            'reverie-boxed-anchor-' + d.boxId.slice(0, 32),
            d.helperImageId,
            d.boxId
          ),
        ...(d.repairs ? { repairs: d.repairs } : {}),
      },
      d.revisions
    );
    this.engine = new DockerEmployeeEngine(
      d.command,
      d.deployment,
      this.resources,
      d.target,
      port,
      d.helperImageId,
      d.boxId,
      () => d.providerMode,
      undefined,
      undefined,
      d.gpu
    );
  }
  row() {
    this.#journal.current();
    const row = this.#journal.read().work;
    if (!row) throw new PlanMoveError('Original target work is unavailable', 409);
    return DockerEmployeePlanReplacementWorkRecord.parse(row);
  }
  async prepareNative() {
    this.#journal.current();
    await runTargetFlow<NativePlanTargetProvisionStep>(nativeOffice().officeProvisionPlanTarget, this.#journal, async (step) => {
      if (step.action === 'write-cursor') return writeTargetCursor(this.#journal, step);
      const observed = await this.#provisionEffect(step.effect);
      this.#journal.current();
      return { kind: 'provisioned', cursor: JSON.stringify(this.#journal.read()), observed: JSON.stringify(observed) };
    });
  }
  async #provisionEffect(effect: NativePlanProvisionEffect): Promise<unknown> {
    const row = this.row(), current = () => this.#journal.current();
    switch (effect) {
      case 'validate': return this.engine.validatePlanReplacement(row, current);
      case 'prepare-storage': return this.engine.prepareStorage(row, current);
      case 'prepare-pool': return this.resources.prepareRetainedPool(row, current);
      case 'observe-pool': return this.engine.observePool(row);
      case 'create': return this.engine.createPlanReplacementDestination(row, current);
      case 'observe-target': return this.engine.observePlanReplacementWork(row, current);
      case 'start': return this.engine.start(row, current);
      case 'configure-resources': return this.engine.configureResources(row, current);
    }
  }
  /** Inspect/settle only original native metadata before epoch replacement. */
  async inspect(): Promise<void> {
    const current = () => this.#journal.current();
    let row = this.row();
    await this.engine.settlePlanReplacementStorage(row, current);
    current();
    await this.resources.settleObservedHelpers(this.row(), current);
    current();
    row = this.row();
    if (row.tasks?.some((t) => t.role === 'storage-holder')) {
      if ((await this.engine.observeStorage(row)) !== 'ready')
        throw new PlanMoveError('The original storage holder is unconfirmed', 409);
      current();
    }
    if (row.tasks?.some((t) => t.role === 'anchor' || t.role === 'pool-helper')) {
      const pool = await this.engine.observePool(row);
      current();
      if (!pool || (row.pool && !same(pool, row.pool)))
        throw new PlanMoveError('The original anchor or pool is unconfirmed', 409);
    }
    if (row.destination) {
      const destination = await this.engine.observePlanReplacementWork(row, current);
      current();
      if (!destination) throw new PlanMoveError('The original destination is unconfirmed', 409);
    }
    if (
      this.row().tasks?.some(
        (t) =>
          ['create-issued', 'start-issued', 'running'].includes(t.phase) &&
          !(t.phase === 'running' && ['anchor', 'storage-holder'].includes(t.role))
      )
    )
      throw new PlanMoveError('An original writer outcome is unconfirmed', 409);
  }
  close() {
    this.engine.close();
  }
}
