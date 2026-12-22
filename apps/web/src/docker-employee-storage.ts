/** An original read-only Docker namespace retains HOME/Nix directory owners.
 * Named host paths are never substituted for the held FD/inode observations.
 */
import { isDeepStrictEqual } from 'node:util';
import { z } from 'zod';
import { dockerContinuationDigest, DockerEmployeeContinuationError } from './docker-employee-continuation.js';
import type { DockerEmployeeContinuationRecord } from './docker-employee-continuation-data.js';
import type { DockerContinuationTask, DockerContinuationTaskJournal } from './docker-continuation-task.js';
import type { DockerCredentialHome } from './docker-employee-credential-installer.js';
import type { DockerEngineCommand } from './docker-engine-command.js';
import { DockerEmployeeInspect } from './docker-employee-engine-data.js';
import { nativeOffice } from './owner-auth/native-module.js';
import {
  classifyDockerExecFailure,
  describeDockerExecFailure,
  dockerExecFailureCode,
  type DockerExecFailure,
} from './docker-exec-failure.js';
const cid = z.string().regex(/^[a-f0-9]{64}$/);
interface Directory {
  dev: string;
  ino: string;
  uid: number;
  gid: number;
  mode: number;
}
export interface DockerEmployeeStorageObservation {
  version: 1;
  purpose: 'reverie-boxed-storage-observation-v1';
  holderStartTicks: string | null;
  home: Directory;
  nix: Directory;
}
type Storage = DockerEmployeeStorageObservation;
type Reference = Omit<Storage, 'purpose' | 'holderStartTicks'> & {
  purpose: 'reverie-boxed-storage-reference-v1'; holderStartTicks: null;
};
const endedHolder = z
  .object({
    Running: z.literal(false),
    Paused: z.literal(false),
    Restarting: z.literal(false),
    Dead: z.literal(false),
    Pid: z.literal(0),
    Status: z.literal('exited'),
  })
  .passthrough();
function refuse(code: string): never {
  throw new DockerEmployeeContinuationError(code);
}
function nativeStorageError(error: unknown): never {
  return refuse(error instanceof Error ? error.message : 'DOCKER_STORAGE_HOLDER_UNCONFIRMED');
}
function readStorage(wire: string): Storage {
  try {
    return JSON.parse(nativeOffice().officeDecodeBoxedStorage(wire, false)) as Storage;
  } catch (error) {
    return nativeStorageError(error);
  }
}
function readReference(value: unknown): Reference {
  try {
    return JSON.parse(nativeOffice().officeDecodeBoxedStorage(JSON.stringify(value), true)) as Reference;
  } catch (error) {
    return nativeStorageError(error);
  }
}
function matchesDestination(held: Storage | Reference, destination: Storage | Reference, acrossRestart = false): boolean {
  return nativeOffice().officeBoxedStorageMatchesDestination(JSON.stringify(held), JSON.stringify(destination), acrossRestart);
}
export async function probeDockerEmployeeStorage(command: DockerEngineCommand, containerId: string): Promise<Storage> {
  return readStorage(await command.run(nativeOffice().officeBoxedStorageProbeArguments(containerId)));
}
export class DockerEmployeeStorage {
  constructor(
    private readonly command: DockerEngineCommand,
    private readonly journal: DockerContinuationTaskJournal,
    private readonly helperImageId: string,
    private readonly source: (row: DockerEmployeeContinuationRecord) => Promise<DockerEmployeeInspect>,
    private readonly boxId: string,
    private readonly readSource: (row: DockerEmployeeContinuationRecord) => Promise<DockerEmployeeInspect> = source,
    private readonly sleep: (ms: number) => Promise<void> = (ms) => new Promise((resolve) => setTimeout(resolve, ms))
  ) {
    if (!/^[a-f0-9]{64}$/.test(boxId)) throw Error('Fixed boxed namespace required');
    if (!/^sha256:[a-f0-9]{64}$/.test(helperImageId)) throw Error('Fixed qualified storage helper required');
  }
  #configuration(row: DockerEmployeeContinuationRecord, source: DockerEmployeeInspect): Record<string, unknown> {
    try {
      const wire = nativeOffice().officeStorageHolderConfiguration(JSON.stringify({
        Config: { User: source.Config.User }, Mounts: source.Mounts,
      }), {
        image: this.helperImageId, operation: row.request.operationId,
        employee: row.employeeId, boxId: this.boxId,
      });
      return JSON.parse(wire) as Record<string, unknown>;
    } catch (error) {
      return nativeStorageError(error);
    }
  }
  async #inspect(id: string, expected: Record<string, unknown>): Promise<Record<string, unknown>> {
    cid.parse(id);
    const output = await this.command.run(['container', 'inspect', id]);
    try {
      return JSON.parse(nativeOffice().officeInspectStorageHolder(output, id, JSON.stringify(expected))) as Record<string, unknown>;
    } catch (error) {
      return nativeStorageError(error);
    }
  }
  async prepare(row: DockerEmployeeContinuationRecord, current: () => void): Promise<void> {
    const source = await this.source(row);
    current();
    const config = this.#configuration(row, source),
      name =
        'reverie-boxed-storage-' + dockerContinuationDigest([this.boxId, 'storage-holder', row.request.operationId]);
    const base = {
      role: 'storage-holder' as const,
      name,
      imageId: this.helperImageId,
      configurationDigest: dockerContinuationDigest(config),
    };
    let task = this.journal.read(row, 'storage-holder'),
      fresh = task === undefined;
    if (!task) {
      await this.journal.publish(row, undefined, { ...base, phase: 'create-issued' }, current);
      task = this.journal.read(row, 'storage-holder')!;
    }
    if (
      task.configurationDigest !== base.configurationDigest ||
      task.imageId !== this.helperImageId ||
      task.name !== name
    )
      refuse('DOCKER_STORAGE_ORIGINAL_CHANGED');
    if (task.phase === 'create-issued') {
      const selected = (
        await this.command.run([
          'container',
          'ls',
          '--all',
          '--no-trunc',
          '--filter',
          'label=reverie.box.storage.operation=' + row.request.operationId,
          '--filter',
          'label=reverie.box.storage.box=' + this.boxId,
          '--format',
          '{{.ID}}',
        ])
      ).trim();
      current();
      if (!selected && !fresh) refuse('DOCKER_STORAGE_CREATE_UNCONFIRMED');
      const id = selected ? cid.parse(selected) : await this.command.create(name, config, current);
      current();
      await this.#inspect(id, config);
      current();
      await this.journal.publish(row, task, { ...base, phase: 'created', containerId: id }, current);
      task = this.journal.read(row, 'storage-holder')!;
      fresh = false;
    }
    if (!('containerId' in task)) refuse('DOCKER_STORAGE_CREATE_UNCONFIRMED');
    const raw = await this.#inspect(task.containerId, config);
    current();
    const state = z.object({ Running: z.boolean(), Status: z.string() }).parse(raw.State);
    if (task.phase === 'created') {
      if (state.Running || state.Status !== 'created') refuse('DOCKER_STORAGE_START_UNCONFIRMED');
      await this.journal.publish(row, task, { ...base, phase: 'start-issued', containerId: task.containerId }, current);
      current();
      await this.command.run(['container', 'start', task.containerId]);
      current();
    }
    const observed = await this.#held(row, config);
    current();
    task = this.journal.read(row, 'storage-holder');
    if (!observed || !task || !('containerId' in task)) refuse('DOCKER_STORAGE_HOLDER_UNCONFIRMED');
    if (task.phase === 'start-issued')
      await this.journal.publish(
        row,
        task,
        {
          ...base,
          phase: 'running',
          containerId: task.containerId,
          initPid: observed.pid,
          initStartTicks: observed.value.holderStartTicks!,
        },
        current
      );
  }
  async #held(
    row: DockerEmployeeContinuationRecord,
    config: Record<string, unknown>
  ): Promise<{ pid: number; value: Storage } | null> {
    const task = structuredClone(this.journal.read(row, 'storage-holder'));
    if (!task || !('containerId' in task)) return null;
    const expected = task.phase === 'running' ? { pid: task.initPid, birth: task.initStartTicks } : undefined;
    let lastStatusFailure: DockerExecFailure | undefined;
    let failure: { error: unknown } | undefined;
    try {
      const proof = await nativeOffice().officeReadStorageHolder(task.containerId, JSON.stringify(config), expected, async (effect) => {
        try {
          if (effect.action === 'wait') {
            await this.sleep(effect.delay);
            return { kind: 'waited' };
          }
          return { kind: 'output', output: await this.command.run(effect.arguments) };
        } catch (error) {
          if (effect.action !== 'status') {
            failure = { error };
            return { kind: 'refused' };
          }
          lastStatusFailure = classifyDockerExecFailure(error);
          console.warn(
            `[docker-storage] storage-status read of holder ${task.containerId.slice(0, 12)} failed ` +
              `(attempt ${effect.attempt}/${effect.limit}): ${describeDockerExecFailure(lastStatusFailure)}`
          );
          return { kind: 'status-failure', failure: lastStatusFailure.kind, helper: lastStatusFailure.helper };
        }
      });
      if (!isDeepStrictEqual(this.journal.read(row, 'storage-holder'), task)) refuse('DOCKER_STORAGE_HOLDER_REPLACED');
      return proof ? { pid: proof.pid, value: JSON.parse(proof.value) as Storage } : null;
    } catch (error) {
      if (failure) throw failure.error;
      if (error instanceof DockerEmployeeContinuationError) throw error;
      if (lastStatusFailure && error instanceof Error && error.message === 'DOCKER_STORAGE_HOLDER_STATUS') {
        throw new DockerEmployeeContinuationError(dockerExecFailureCode(error.message, lastStatusFailure), 409, {
          cause: lastStatusFailure,
        });
      }
      return nativeStorageError(error);
    }
  }
  /** Settle an already observed live holder cursor; never create or START.
   * Monotone task publication and the owning epoch keep this exact cursor. */
  async settleObserved(row: DockerEmployeeContinuationRecord, current: () => void): Promise<void> {
    current();
    const task = this.journal.read(row, 'storage-holder');
    if (!task || !['start-issued', 'running'].includes(task.phase)) return;
    if ((await this.observe(row)) !== 'ready') refuse('DOCKER_STORAGE_HOLDER_UNCONFIRMED');
    current();
    // prepare has no effect branch for these two retained task phases. It
    // re-reads the same fixed holder and publishes its actual init once.
    await this.prepare(row, current);
    current();
  }
  async observe(row: DockerEmployeeContinuationRecord): Promise<'ready' | 'unissued' | 'unknown'> {
    const source = await this.readSource(row),
      config = this.#configuration(row, source),
      task = this.journal.read(row, 'storage-holder');
    if (!task) return 'unissued';
    if (task.phase === 'create-issued' || task.phase === 'created') {
      const id =
        task.phase === 'created'
          ? task.containerId
          : (
              await this.command.run([
                'container',
                'ls',
                '--all',
                '--no-trunc',
                '--filter',
                'label=reverie.box.storage.operation=' + row.request.operationId,
                '--filter',
                'label=reverie.box.storage.box=' + this.boxId,
                '--format',
                '{{.ID}}',
              ])
            ).trim();
      if (!id) return 'unknown';
      const raw = await this.#inspect(cid.parse(id), config),
        state = z.object({ Running: z.boolean(), Status: z.string() }).parse(raw.State);
      // Only actual unchanged never-started state is known pre-effect. A
      // running/exited original is not permission to replay its START.
      return !state.Running && state.Status === 'created' ? 'unissued' : 'unknown';
    }
    const held = await this.#held(row, config);
    return held ? 'ready' : 'unknown';
  }
  async credentialHome(row: DockerEmployeeContinuationRecord) {
    return this.#home(row, await this.source(row));
  }
  async observedCredentialHome(row: DockerEmployeeContinuationRecord) {
    return this.#home(row, await this.readSource(row));
  }
  async #home(row: DockerEmployeeContinuationRecord, source: DockerEmployeeInspect) {
    const held = await this.#held(row, this.#configuration(row, source));
    if (!held) refuse('DOCKER_STORAGE_HOLDER_UNCONFIRMED');
    return {
      source: source.Mounts.find((m) => m.Destination === '/home/agent')!.Source,
      user: source.Config.User,
      dev: held.value.home.dev,
      ino: held.value.home.ino,
    };
  }
  async protectedDirectories(row: DockerEmployeeContinuationRecord) {
    const source = await this.readSource(row),
      held = await this.#held(row, this.#configuration(row, source));
    if (!held) refuse('DOCKER_STORAGE_HOLDER_UNCONFIRMED');
    return [held.value.home, held.value.nix].map(({ dev, ino }) => ({ dev, ino }));
  }
  #readEndedHolder(raw: Record<string, unknown>, name: string, config: Record<string, unknown>) {
    const desired = config.HostConfig as { Mounts: Array<{ Source: string; Target: string }> };
    const mounts = z
      .array(z.object({ Type: z.literal('bind'), Source: z.string(), Destination: z.string(), RW: z.literal(false) }))
      .length(2)
      .parse(raw.Mounts);
    if (
      raw.Name !== '/' + name ||
      !desired.Mounts.every((expected) =>
        mounts.some((mount) => mount.Destination === expected.Target && mount.Source === expected.Source)
      )
    )
      refuse('DOCKER_STORAGE_HOLDER_CHANGED');
    return endedHolder.parse(raw.State);
  }
  async #originalReceipt(task: Extract<DockerContinuationTask, { phase: 'running' }>): Promise<Storage> {
    const log = (await this.command.run(['logs', task.containerId])).replace(/\n$/, '');
    if (!log || log.length > 4096 || /[\r\n]/.test(log)) refuse('DOCKER_STORAGE_ORIGINAL_HEADER_UNKNOWN');
    const receipt = readStorage(log);
    if (
      !receipt.holderStartTicks ||
      receipt.holderStartTicks === '0' ||
      receipt.holderStartTicks !== task.initStartTicks
    )
      refuse('DOCKER_STORAGE_ORIGINAL_HEADER_UNKNOWN');
    return receipt;
  }
  #checkExistingDestination(row: DockerEmployeeContinuationRecord, destination: DockerEmployeeInspect, running: boolean): void {
    if (
      (row.phase !== 'ready' && row.phase !== 'provider-issued') ||
      destination.Id !== row.destination?.containerId ||
      destination.State.Running !== running ||
      destination.State.Paused ||
      destination.State.Restarting ||
      destination.State.Dead
    )
      refuse('DOCKER_STORAGE_DESTINATION_UNKNOWN');
  }
  /**
   * Reobserve an existing placement after the original read-only holder has
   * exited. This does not settle its journal or confer any new write authority.
   */
  async readExistingReference(
    row: DockerEmployeeContinuationRecord,
    destination: DockerEmployeeInspect,
    verify: (destination: DockerEmployeeInspect, observation: Storage, filesystemId?: string) => Promise<unknown>,
    current: () => void,
    stoppedObservation?: Storage | 'original-reference',
    migrate?: (
      original: Storage,
      destination: DockerEmployeeInspect
    ) => Promise<{ observation: Storage; filesystemId?: string }> | { observation: Storage; filesystemId?: string }
  ): Promise<(DockerCredentialHome & { readonly originalHomeDev: string }) | undefined> {
    current();
    this.#checkExistingDestination(row, destination, !stoppedObservation);
    const config = this.#configuration(row, destination);
    const retained = this.journal.read(row, 'storage-holder');
    const name =
      'reverie-boxed-storage-' + dockerContinuationDigest([this.boxId, 'storage-holder', row.request.operationId]);
    if (
      !retained ||
      !('containerId' in retained) ||
      retained.role !== 'storage-holder' ||
      retained.name !== name ||
      retained.imageId !== this.helperImageId ||
      retained.configurationDigest !== dockerContinuationDigest(config)
    )
      refuse('DOCKER_STORAGE_ORIGINAL_CHANGED');
    const task = { ...retained };
    const holder = await this.#inspect(task.containerId, config);
    current();
    if (z.object({ Running: z.boolean() }).parse(holder.State).Running) return undefined;
    if (task.phase !== 'running') refuse('DOCKER_STORAGE_ORIGINAL_CHANGED');

    const ended = this.#readEndedHolder(holder, name, config);
    const historical = await this.#originalReceipt(task);
    current();
    // A stopped worker cannot probe its own mounts. Without a previous live
    // observation the verifier must match even the original device numbers.
    const original = { ...historical, holderStartTicks: null };
    const migration = stoppedObservation === 'original-reference' ? await migrate?.(original, destination) : undefined;
    current();
    const seen = stoppedObservation === 'original-reference'
      ? migration?.observation ?? original
      : stoppedObservation ?? await probeDockerEmployeeStorage(this.command, destination.Id);
    current();
    if (!matchesDestination(historical, seen, true))
      refuse('DOCKER_STORAGE_DESTINATION_REPLACED');
    const independentlyObserved = readReference(await verify(destination, seen, migration?.filesystemId));
    current();
    if (!matchesDestination(seen, independentlyObserved))
      refuse('DOCKER_STORAGE_DESTINATION_REPLACED');

    const after = await this.#inspect(task.containerId, config);
    current();
    if (!isDeepStrictEqual(this.#readEndedHolder(after, name, config), ended)) refuse('DOCKER_STORAGE_HOLDER_CHANGED');
    const repeated = await this.#originalReceipt(task);
    current();
    const destinationAfter = stoppedObservation
      ? readReference(await verify(destination, seen, migration?.filesystemId))
      : await probeDockerEmployeeStorage(this.command, destination.Id);
    current();
    if (
      !isDeepStrictEqual(repeated, historical) ||
      !matchesDestination(seen, destinationAfter) ||
      !isDeepStrictEqual(this.journal.read(row, 'storage-holder'), task)
    )
      refuse('DOCKER_STORAGE_DESTINATION_REPLACED');
    return Object.freeze({
      source: destination.Mounts.find((m) => m.Destination === '/home/agent')!.Source,
      user: destination.Config.User,
      dev: seen.home.dev,
      ino: seen.home.ino,
      originalHomeDev: historical.home.dev,
    });
  }
  async verifyDestination(row: DockerEmployeeContinuationRecord): Promise<void> {
    if (!row.destination) refuse('DOCKER_STORAGE_DESTINATION_UNKNOWN');
    const source = await this.readSource(row),
      held = await this.#held(row, this.#configuration(row, source));
    if (!held) refuse('DOCKER_STORAGE_HOLDER_UNCONFIRMED');
    const seen = await probeDockerEmployeeStorage(this.command, row.destination.containerId);
    if (!matchesDestination(held.value, seen))
      refuse('DOCKER_STORAGE_DESTINATION_REPLACED');
  }
}
