/** Real contained installer observation. Loaded task DATA is deny-only until
 * fixed image/config, terminal helper ACK and fresh guest reads all agree. */
import { z } from 'zod';
import { createHash } from 'node:crypto';
import { isDeepStrictEqual } from 'node:util';
import {
  DockerEmployeePlanReplacementWorkRecord,
  DockerEmployeeContinuationRecord,
} from './docker-employee-continuation-data.js';
import { DockerEmployeeContinuationError, dockerContinuationDigest } from './docker-employee-continuation.js';
import { DockerContinuationTask, type DockerContinuationTaskJournal } from './docker-continuation-task.js';
import type { DockerEngineCommand } from './docker-engine-command.js';
import type { DockerCredentialHome } from './docker-employee-credential-installer.js';
import {
  identityHelperConfiguration,
  inspectIdentityHelper,
  readRecordedPlanHelperMaterial,
} from './docker-identity-helper.js';
import { dockerPlanReceiptScope, readDockerPlanReceipt, type DockerPlanInitialReceipt, type DockerPlanLiveReceipt } from './docker-plan-install-data.js';
import { nativeOffice } from './owner-auth/native-module.js';
const hash = z.string().regex(/^[a-f0-9]{64}$/);
function refuse(code = 'DOCKER_PLAN_INSTALL_UNCONFIRMED'): never {
  throw new DockerEmployeeContinuationError(code);
}
type Row = Extract<DockerEmployeeContinuationRecord, { version: 3 }>;

type InstallStep =
  | { action: 'write'; before: DockerContinuationTask | null; after: DockerContinuationTask }
  | { action: 'find' | 'create' }
  | { action: 'verify-fixed' | 'verify-created' | 'start'; containerId: string }
  | { action: 'read-initial'; containerId: string; resultDigest: string | null };
type InstallResult = { receipt: DockerPlanInitialReceipt } | { error: string };
export class DockerPlanInstaller {
  readonly #command: DockerEngineCommand;
  readonly #journal: DockerContinuationTaskJournal;
  readonly #home: (row: DockerEmployeeContinuationRecord) => Promise<DockerCredentialHome>;
  readonly #box: string;
  readonly #readHome: (row: DockerEmployeeContinuationRecord) => Promise<DockerCredentialHome>;
  constructor(
    command: DockerEngineCommand,
    journal: DockerContinuationTaskJournal,
    home: (row: DockerEmployeeContinuationRecord) => Promise<DockerCredentialHome>,
    boxId: string,
    readHome: (row: DockerEmployeeContinuationRecord) => Promise<DockerCredentialHome> = home
  ) {
    hash.parse(boxId);
    this.#command = command;
    this.#journal = journal;
    this.#home = home;
    this.#readHome = readHome;
    this.#box = boxId;
    Object.freeze(this);
  }
  /** Only the owning PlanMoves actor may supply this private payload. The
   * native role rechecks the material digest before any generation write. */
  async provision(
    input: DockerEmployeePlanReplacementWorkRecord,
    payload: string,
    contextSource: string | undefined,
    current: () => void
  ): Promise<DockerPlanInitialReceipt> {
    let row = DockerEmployeePlanReplacementWorkRecord.parse(input);
    current();
    if (!row.destination || Buffer.byteLength(payload) > 1024 * 1024 || !payload.length) refuse();
    const home = await this.#home(row);
    current();
    this.#correlateHome(row, home);
    const action = {
      projectionDigest: row.planReplacement.account.projectionDigest,
      payloadDigest: createHash('sha256').update(payload).digest('hex'),
      attempt: row.request.operationId,
      ...(contextSource ? { contextSource } : {}),
    };
    const config = await identityHelperConfiguration(this.#command, row, home, this.#box, action);
    current();
    const base = {
      role: 'identity-helper' as const,
      name:
        'reverie-boxed-identity-' + dockerContinuationDigest([this.#box, 'identity-helper', row.request.operationId]),
      imageId: row.workerImage.imageId,
      configurationDigest: dockerContinuationDigest(config),
    };
    const request = {
      pending: { ...base, phase: 'create-issued' },
      retained: this.#journal.read(row, 'identity-helper'),
      scope: JSON.parse(dockerPlanReceiptScope(row)) as unknown,
      homeDev: home.dev,
      homeIno: home.ino,
    };
    const result = await nativeOffice().officeRunPlanIdentityHelper(JSON.stringify(request), async (wire) => {
      current();
      const step = JSON.parse(wire) as InstallStep;
      switch (step.action) {
        case 'write': {
          const before = step.before ? DockerContinuationTask.parse(step.before) : undefined;
          row = DockerEmployeePlanReplacementWorkRecord.parse(
            await this.#journal.publish(row, before, DockerContinuationTask.parse(step.after), current)
          );
          current();
          return JSON.stringify({ kind: 'written', task: this.#journal.read(row, 'identity-helper') });
        }
        case 'find': {
          const id = await this.#findOriginalHelper(row, current);
          return JSON.stringify(id ? { kind: 'container', id } : { kind: 'absent' });
        }
        case 'create': {
          const id = await this.#command.create(base.name, config, current);
          current();
          return JSON.stringify({ kind: 'container', id });
        }
        case 'verify-fixed':
          await this.#fixed(row, home, step.containerId, config, current);
          break;
        case 'verify-created':
          await this.#verifyCreated(row, home, step.containerId, config, current);
          break;
        case 'start':
          await this.#command.run(['container', 'start', '--interactive', step.containerId], payload);
          current();
          break;
        case 'read-initial': {
          const initial = await this.#initialAck(row, home, step.containerId, config, step.resultDigest ?? undefined, current);
          return JSON.stringify({ kind: 'observed', wire: JSON.stringify(initial) });
        }
      }
      return JSON.stringify({ kind: 'acknowledged' });
    });
    current();
    const observed = JSON.parse(result) as InstallResult;
    if ('error' in observed) refuse(observed.error);
    return Object.freeze(observed.receipt);
  }
  async #findOriginalHelper(row: Row, current: () => void): Promise<string> {
    const found = await this.#command.run([
      'container',
      'ls',
      '--all',
      '--no-trunc',
      '--filter',
      'label=reverie.box.identity.operation=' + row.request.operationId,
      '--filter',
      'label=reverie.box.identity.box=' + this.#box,
      '--format',
      '{{.ID}}',
    ]);
    current();
    return found.trim();
  }
  async #verifyCreated(
    row: Row,
    home: DockerCredentialHome,
    id: string,
    config: Record<string, unknown>,
    current: () => void
  ): Promise<void> {
    await this.#fixed(row, home, id, config, current, 'created');
    if (!isDeepStrictEqual(await this.#home(row), home)) refuse('DOCKER_PLAN_INSTALL_HOME_CHANGED');
    current();
  }
  async #initialAck(
    row: Row,
    home: DockerCredentialHome,
    id: string,
    config: Record<string, unknown>,
    resultDigest: string | undefined,
    current: () => void
  ): Promise<DockerPlanInitialReceipt> {
    const before = await this.#fixed(row, home, id, config, current, 'successful-exit');
    const text = await this.#command.run(['logs', id]);
    current();
    const initial = readDockerPlanReceipt(text, false, row, home);
    if (resultDigest !== undefined && resultDigest !== dockerContinuationDigest(initial))
      refuse('DOCKER_PLAN_INSTALL_ACK_CHANGED');
    const guest = await this.#command.run([
      'exec',
      row.destination!.containerId,
      '/opt/reverie-worker-client/bin/reverie',
      'worker-client',
      'plan-status',
      '--expected-digest',
      row.workerImage.clientManifestDigest,
      '--projection-digest',
      row.planReplacement.account.projectionDigest,
      '--operation',
      row.request.operationId,
      '--container-id',
      row.destination!.containerId,
      '--read-mode',
      'initial',
      '--home-dev',
      home.dev,
      '--home-ino',
      home.ino,
    ]);
    current();
    if (!isDeepStrictEqual(readDockerPlanReceipt(guest, false), initial))
      refuse('DOCKER_PLAN_INSTALL_GUEST_CHANGED');
    const after = await this.#fixed(row, home, id, config, current, 'successful-exit');
    if (!isDeepStrictEqual(before.State, after.State) || !isDeepStrictEqual(await this.#home(row), home))
      refuse('DOCKER_PLAN_INSTALL_ORIGINAL_CHANGED');
    current();
    return Object.freeze(initial);
  }
  async #fixed(
    row: Row,
    home: DockerCredentialHome,
    helperId: string,
    config: Record<string, unknown>,
    current: () => void,
    state?: 'created' | 'successful-exit'
  ): Promise<Record<string, unknown>> {
    current();
    const raw = await inspectIdentityHelper(this.#command, helperId, config, state);
    current();
    this.#correlateHome(row, home);
    return raw;
  }
  #correlateHome(row: Row, home: DockerCredentialHome): void {
    if (
      row.original.home.type !== 'bind' ||
      home.source !== row.original.home.source ||
      !home.user ||
      Number(home.user.split(':')[0]) === 0
    )
      refuse('DOCKER_PLAN_INSTALL_HOME_CHANGED');
  }
  async observe(
    input: DockerEmployeeContinuationRecord,
    current: () => void,
    canonicalAuthDigest?: string
  ): Promise<Readonly<{ initial: DockerPlanInitialReceipt; live: DockerPlanLiveReceipt }>> {
    return this.#observeChecked(input, current, this.#home, canonicalAuthDigest);
  }
  /** Completed receipt and current guest reads only; never provision. */
  async observePublished(input: DockerEmployeeContinuationRecord, current: () => void, canonicalAuthDigest?: string) {
    return this.#observeChecked(input, current, this.#readHome, canonicalAuthDigest);
  }
  async #observeChecked(
    input: DockerEmployeeContinuationRecord,
    current: () => void,
    home: (row: DockerEmployeeContinuationRecord) => Promise<DockerCredentialHome>,
    canonicalAuthDigest?: string
  ): Promise<Readonly<{ initial: DockerPlanInitialReceipt; live: DockerPlanLiveReceipt }>> {
    if (canonicalAuthDigest !== undefined && !hash.safeParse(canonicalAuthDigest).success)
      refuse('DOCKER_PLAN_ACCOUNT_AUTH_UNCONFIRMED');
    return this.#checked(input, current, async (row, check) => {
      const observed = await this.#observe(row, check, home);
      check();
      if (
        canonicalAuthDigest !== undefined &&
        (observed.initial.installedAuthDigest !== canonicalAuthDigest ||
          observed.live.observedAuthDigest !== canonicalAuthDigest)
      )
        refuse('DOCKER_PLAN_ACCOUNT_AUTH_CHANGED');
      return observed;
    });
  }
  /** Historical installer DATA only. The prior provider may be stopped, so
   * this deliberately earns no fresh guest/account/provider observation. */
  async original(
    input: DockerEmployeeContinuationRecord,
    current: () => void
  ): Promise<Readonly<DockerPlanInitialReceipt>> {
    return this.#checked(input, current, async (row, check) =>
      Object.freeze((await this.#historical(row, check)).initial)
    );
  }
  /** Existing completed install in an inert WorkRecord. No payload, helper
   * CREATE or START is used to recover a closed-source-reader crash gap. */
  async initialWork(
    input: DockerEmployeePlanReplacementWorkRecord,
    current: () => void
  ): Promise<Readonly<DockerPlanInitialReceipt>> {
    return this.#checked(
      input,
      current,
      async (row, check) => {
        if (row.phase !== 'identity-ready') refuse();
        const historical = await this.#historical(row, check);
        check();
        const initial = await this.#initialAck(
          row,
          historical.home,
          historical.helperId,
          historical.config,
          dockerContinuationDigest(historical.initial),
          check
        );
        check();
        return Object.freeze(initial);
      },
      false
    );
  }
  async #checked<T>(
    input: DockerEmployeeContinuationRecord,
    current: () => void,
    read: (row: Row, check: () => void) => Promise<T>,
    published = true
  ): Promise<T> {
    current();
    let row: Row;
    try {
      const parsed = published
        ? DockerEmployeeContinuationRecord.parse(input)
        : DockerEmployeePlanReplacementWorkRecord.parse(input);
      if (parsed.version !== 3) refuse('DOCKER_PLAN_INSTALL_PROTOCOL_REQUIRED');
      row = parsed;
    } catch (error) {
      if (error instanceof DockerEmployeeContinuationError) throw error;
      refuse();
    }
    const key = dockerContinuationDigest(row);
    let revoked = false;
    const check = () => {
      if (revoked) refuse();
      try {
        current();
        if (dockerContinuationDigest(input) !== key) refuse();
      } catch (error) {
        revoked = true;
        throw error;
      }
    };
    try {
      return await read(row, check);
    } catch (error) {
      if (error instanceof z.ZodError || error instanceof SyntaxError) refuse();
      throw error;
    }
  }
  async #historical(
    row: Row,
    current: () => void,
    readHome: (row: DockerEmployeeContinuationRecord) => Promise<DockerCredentialHome> = this.#home
  ) {
    if (!row.destination) refuse();
    const task = this.#journal.read(row, 'identity-helper');
    if (
      !task ||
      task.phase !== 'completed' ||
      task.imageId !== row.workerImage.imageId ||
      task.name !==
        'reverie-boxed-identity-' + dockerContinuationDigest([this.#box, 'identity-helper', row.request.operationId])
    )
      refuse();
    const home = await readHome(row);
    current();
    this.#correlateHome(row, home);
    const material = await readRecordedPlanHelperMaterial(this.#command, task.containerId);
    current();
    const config = await identityHelperConfiguration(this.#command, row, home, this.#box, {
      ...material,
      projectionDigest: row.planReplacement.account.projectionDigest,
      attempt: row.request.operationId,
    });
    current();
    if (task.configurationDigest !== dockerContinuationDigest(config)) refuse('DOCKER_PLAN_INSTALL_TASK_CHANGED');
    const before = await this.#fixed(row, home, task.containerId, config, current, 'successful-exit');
    const text = await this.#command.run(['logs', task.containerId]);
    current();
    const initial = readDockerPlanReceipt(text, false, row, home);
    if (task.resultDigest !== dockerContinuationDigest(initial)) refuse('DOCKER_PLAN_INSTALL_ACK_CHANGED');
    const after = await this.#fixed(row, home, task.containerId, config, current, 'successful-exit');
    if (!isDeepStrictEqual(before.State, after.State) || !isDeepStrictEqual(await readHome(row), home))
      refuse('DOCKER_PLAN_INSTALL_ORIGINAL_CHANGED');
    current();
    return { initial, home, helperId: task.containerId, config, state: after.State };
  }
  async #observe(
    row: Row,
    current: () => void,
    readHome: (row: DockerEmployeeContinuationRecord) => Promise<DockerCredentialHome>
  ): Promise<Readonly<{ initial: DockerPlanInitialReceipt; live: DockerPlanLiveReceipt }>> {
    const { initial, home, helperId, config, state } = await this.#historical(row, current, readHome);
    current();
    const body = await this.#command.run([
      'exec',
      row.destination!.containerId,
      '/opt/reverie-worker-client/bin/reverie',
      'worker-client',
      'plan-status',
      '--expected-digest',
      row.workerImage.clientManifestDigest,
      '--projection-digest',
      row.planReplacement.account.projectionDigest,
      '--operation',
      row.request.operationId,
      '--container-id',
      row.destination!.containerId,
      '--read-mode',
      'live',
      '--home-dev',
      home.dev,
      '--home-ino',
      home.ino,
    ]);
    current();
    const live = readDockerPlanReceipt(body, true, row, home);
    if (!nativeOffice().officePlanReceiptMatchesInstallation(JSON.stringify(initial), body))
      refuse('DOCKER_PLAN_INSTALL_GUEST_CHANGED');
    const final = await this.#fixed(row, home, helperId, config, current, 'successful-exit');
    if (!isDeepStrictEqual(final.State, state) || !isDeepStrictEqual(await readHome(row), home))
      refuse('DOCKER_PLAN_INSTALL_ORIGINAL_CHANGED');
    current();
    return Object.freeze({ initial: Object.freeze(initial), live: Object.freeze(live) });
  }
}
Object.freeze(DockerPlanInstaller.prototype);
