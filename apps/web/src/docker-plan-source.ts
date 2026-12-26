/** Read-only native source admission, independent of the disposable viewer.
 * A private source observation never grants STOP, CREATE or paid dispatch. */
import { z } from 'zod';
import { nativeOffice, type NativePlanSourceCapture, type NativePlanSourceProof, type NativePlanStopEffect } from './owner-auth/native-module.js';
import { DockerEmployeeBinding, DockerEmployeeContinuationRecord } from './docker-employee-continuation-data.js';
import { DockerEmployeeContinuationError } from './docker-employee-continuation.js';
import { dockerPlanProviderSelection } from './docker-employee-provider-view-native.js';
import { requireDockerEmployeeProviderView, type DockerEmployeeProviderView } from './docker-employee-engine.js';
import type { SessionDocker } from './types/session.js';
import type { DockerEngineCommand } from './docker-engine-command.js';
import type { DockerPlanMoveJournalState, DockerPlanMoveSeed } from './docker-plan-move-data.js';
import { PlanMoveError } from './plan-move.js';

const origin = Symbol('actual Docker plan source observation');
const digest = z.string().regex(/^[a-f0-9]{64}$/);
const SOURCE_UNCONFIRMED = 'DOCKER_PLAN_SOURCE_UNCONFIRMED';
function refuse(): never {
  throw new DockerEmployeeContinuationError(SOURCE_UNCONFIRMED);
}
export class DockerPlanSourceProof {
  readonly #proof: NativePlanSourceProof;
  readonly #current: () => void;
  constructor(token: symbol, proof: NativePlanSourceProof, current: () => void) {
    if (token !== origin) refuse();
    this.#proof = proof;
    this.#current = current;
    Object.freeze(this);
  }
  require(row: DockerEmployeeContinuationRecord, binding: DockerEmployeeBinding): void {
    if (this.#proof.revoked()) refuse();
    try {
      this.#current();
      const { current, expiredAgeMs } = this.#proof.check(JSON.stringify(row), JSON.stringify(binding), performance.now());
      if (expiredAgeMs != null) {
        // Static, bounded provenance only: never log row/binding, command,
        // environment, credentials or an arbitrary caught error. Revocation
        // below makes this a once-per-proof diagnostic, not a retry signal.
        try {
          console.warn('[docker-plan-source] proof expired', {
            ageMs: expiredAgeMs,
            stack: (new Error('[docker-plan-source] proof expired').stack ?? '')
              .split('\n')
              .slice(0, 9)
              .join('\n')
              .slice(0, 4096),
          });
        } catch {
          // Diagnostic transport failure must not replace the original refusal.
        }
      }
      if (!current) refuse();
      this.#current();
    } catch (error) {
      this.#proof.revoke();
      throw error;
    }
  }
  observation(
    row: DockerEmployeeContinuationRecord,
    binding: DockerEmployeeBinding
  ): DockerPlanMoveSeed['source']['observation'] {
    this.require(row, binding);
    return JSON.parse(this.#proof.wire());
  }
}
Object.freeze(DockerPlanSourceProof.prototype);
export class DockerPlanSourceReader {
  readonly #run: DockerEngineCommand['run'];
  readonly #deployment: string;
  readonly #box: string;
  readonly #apiUrl: string;
  readonly #view: (row: DockerEmployeeContinuationRecord, current: () => void) => Promise<DockerEmployeeProviderView>;
  readonly #image: (row: DockerEmployeeContinuationRecord, current: () => void) => Promise<void>;
  constructor(
    command: DockerEngineCommand,
    deployment: string,
    box: string,
    apiUrl: string,
    view: (row: DockerEmployeeContinuationRecord, current: () => void) => Promise<DockerEmployeeProviderView>,
    image: (row: DockerEmployeeContinuationRecord, current: () => void) => Promise<void>
  ) {
    if (!/^[A-Za-z0-9][A-Za-z0-9_.-]{0,99}$/.test(deployment) || !digest.safeParse(box).success) refuse();
    this.#run = command.run.bind(command);
    this.#deployment = deployment;
    this.#box = box;
    this.#apiUrl = z.string().url().max(2048).parse(apiUrl);
    this.#view = view;
    this.#image = image;
    Object.freeze(this);
  }
  async #native(args: readonly string[]): Promise<string> {
    try {
      return await this.#run(args);
    } catch {
      refuse();
    }
  }
  #checked(row: DockerEmployeeContinuationRecord, binding: DockerEmployeeBinding): NativePlanSourceCapture {
    try {
      DockerEmployeeContinuationRecord.parse(row);
      DockerEmployeeBinding.parse(binding);
      return nativeOffice().OfficePlanSourceCapture.bind(JSON.stringify(row), JSON.stringify(binding), this.#deployment, this.#box);
    } catch {
      refuse();
    }
  }
  async #provider(row: DockerEmployeeContinuationRecord, binding: DockerEmployeeBinding, check: () => void): Promise<string> {
    const view = await this.#view(row, check);
    check();
    requireDockerEmployeeProviderView(view, binding.sessionId, {
      engine: 'docker',
      containerName: binding.containerId,
      image: binding.imageId,
      owned: false,
      daemonHost: 'unix:///run/reverie-engine/docker.sock',
      continuation: {
        apiUrl: this.#apiUrl,
        operationId: binding.operationId,
        employeeId: row.employeeId,
        sessionGeneration: binding.sessionGeneration,
        clientManifestDigest: row.workerImage.clientManifestDigest,
        ...(row.version === 3 ? { planReplacement: dockerPlanProviderSelection(row.planReplacement) } : {}),
      },
    } as SessionDocker);
    check();
    return JSON.stringify(view.descriptor);
  }

  async capture(
    row: DockerEmployeeContinuationRecord,
    binding: DockerEmployeeBinding,
    current: () => void,
    force: boolean
  ): Promise<DockerPlanSourceProof> {
    current();
    const source = this.#checked(row, binding);
    const check = () => {
      current();
      if (!source.matches(JSON.stringify(row), JSON.stringify(binding))) refuse();
    };
    await this.#image(row, check);
    check();
    const observed = await this.#observe(source, row, binding, check, force);
    const proof = new DockerPlanSourceProof(origin, observed, current);
    proof.require(row, binding);
    return proof;
  }

  async stopOriginal(
    state: Readonly<DockerPlanMoveJournalState>,
    current: () => void,
    effect: (step: NativePlanStopEffect, requireCurrent: () => void) => Promise<void>
  ): Promise<void> {
    const { record, binding } = state.seed.source;
    let failure: { cause: unknown } | undefined;
    await nativeOffice().officeStopOriginalPlanSource(JSON.stringify(state), this.#deployment, this.#box, async (step) => {
      try {
        current();
        if (step.action === 'read') {
          const { action, arguments: args } = step.read;
          const output = action === 'provider'
            ? await this.#provider(record, binding, current).catch(() => {
              current();
              return null;
            })
            : await this.#readCurrent(args, current);
          return output === null ? { kind: 'read' } : { kind: 'read', output };
        }
        if (step.action === 'qualify-image') {
          await this.#image(record, current);
        } else {
          const requireCurrent = () => {
            current();
            if ('deadline' in step && !nativeOffice().officePlanStopObservationCurrent(step.deadline)) refuse();
          };
          requireCurrent();
          await effect(step, requireCurrent);
        }
        current();
        return { kind: 'acknowledged' };
      } catch (cause) {
        failure = { cause };
        return { kind: 'refused' };
      }
    }).catch((error: unknown) => {
      if (failure) throw failure.cause;
      if (error instanceof Error && [SOURCE_UNCONFIRMED, 'DOCKER_PLAN_INIT_PROBE_UNSUPPORTED'].includes(error.message))
        throw new DockerEmployeeContinuationError(error.message);
      throw new PlanMoveError(error instanceof Error ? error.message : 'The original source stop is unconfirmed', 409);
    });
  }

  async #observe(
    source: NativePlanSourceCapture,
    row: DockerEmployeeContinuationRecord,
    binding: DockerEmployeeBinding,
    check: () => void,
    force: boolean
  ): Promise<NativePlanSourceProof> {
    let providerError: unknown;
    let effectFailure: { cause: unknown } | undefined;
    const proof = await source.observe(force, performance.now(), async ({ action, arguments: args }) => {
      try {
        check();
        switch (action) {
          case 'inspect':
          case 'native-init':
          case 'worker-client': return await this.#readCurrent(args, check);
          case 'provider':
            try {
              return await this.#provider(row, binding, check);
            } catch (error) {
              check();
              providerError = error;
              return null;
            }
        }
      } catch (cause) {
        effectFailure = { cause };
        throw cause;
      }
    }).catch((error: unknown) => {
      if (effectFailure) throw effectFailure.cause;
      if (error instanceof Error && [SOURCE_UNCONFIRMED, 'DOCKER_PLAN_INIT_PROBE_UNSUPPORTED'].includes(error.message))
        throw new DockerEmployeeContinuationError(error.message);
      throw error;
    });
    const observation: { kind: string } = JSON.parse(proof.wire());
    if (observation.kind === 'provider-unavailable') throw providerError;
    return proof;
  }

  async #readCurrent(args: readonly string[], check: () => void): Promise<string> {
    const wire = await this.#native(args);
    check();
    return wire;
  }
}
Object.freeze(DockerPlanSourceReader.prototype);
