import { createHash } from 'node:crypto';
/** Private read-only source holder. All native effect intents share PlanMoves.
 * Raw paths/JSON cannot authorize reads; the installed reader, held account FD,
 * exact original source and current actor jointly constrain every operation. */
import { z } from 'zod';
import { isDeepStrictEqual } from 'node:util';
import { nativeOffice, type NativePlanReaderConfiguration, type NativePlanReaderEffect } from './owner-auth/native-module.js';
import { DockerEmployeeContinuationError, dockerContinuationDigest as digest } from './docker-employee-continuation.js';
import type { DockerEngineCommand } from './docker-engine-command.js';
import type { DockerCredentialHome } from './docker-employee-credential-installer.js';
import { DockerPlanSourceReader, DockerPlanSourceProof } from './docker-plan-source.js';
import { DockerPlanAccountSnapshot } from './docker-plan-account.js';
import type { PlanAccount } from './plan-accounts.js';
import { readDockerPlanReceipt, type DockerPlanInitialReceipt } from './docker-plan-install-data.js';
import type { DockerEmployeeContinuationRecord } from './docker-employee-continuation-data.js';
import { DockerPlanMoveJournalState } from './docker-plan-move-data.js';
import type { PlanMoveRecord } from './plan-move.js';
import type { PlanMoveDockerJournal } from './plan-move-docker.js';
import { dockerPlanContextForProvider, type DockerPlanSourceContext } from './docker-plan-source-data.js';
const hash = z.string().regex(/^[a-f0-9]{64}$/),
  decimal = z.string().regex(/^(0|[1-9][0-9]{0,19})$/);
// A provider folder inside the home, as the read program walks it: plain names, at most 32 of them.
const configRelative = z
  .array(
    z
      .string()
      .min(1)
      .refine(
        (v) =>
          Buffer.byteLength(v) <= 255 &&
          v !== '.' &&
          v !== '..' &&
          ![...v].some((c) => c.charCodeAt(0) < 32 || c.charCodeAt(0) === 127 || c === '/' || c === '\\')
      )
  )
  .min(1)
  .max(32);
type V3 = Extract<DockerEmployeeContinuationRecord, { version: 3 }>;
export type DockerPlanSourceCandidate = Readonly<{ snapshot: DockerPlanAccountSnapshot; account: PlanAccount }>;
export type DockerPlanSourceContextSelection =
  | Readonly<{
      kind: 'legacy' | 'account';
      provider: 'anthropic' | 'openai';
      nativeId: string;
      /** The provider folder inside the home, when it is not the default one (`dockerPlanSourceConfigRelative`). */
      relative?: readonly string[];
    }>
  | Readonly<{ kind: 'generation'; row: V3; initial: DockerPlanInitialReceipt; nativeId: string }>;
type Scope = {
  home: DockerCredentialHome;
  engine: NativePlanReaderConfiguration;
  externalSource?: string;
  candidate?: DockerPlanSourceCandidate;
};
/** Every refusal names the check that failed, so a held move says what holds it. */
function refuse(code: `DOCKER_PLAN_SOURCE_${string}`): never {
  throw new DockerEmployeeContinuationError(code);
}
/** The reason the Rust reader printed for its own refusal, as a code.
 * Only the fixed word on the program's own line is taken; nothing else of the Engine's reply is kept. */
export function dockerPlanSourceReadRefusal(error: unknown): `DOCKER_PLAN_SOURCE_${string}` | undefined {
  const text = error instanceof Error ? error.message : '',
    reason = [...text.matchAll(/^Source metadata refused: ([a-z][a-z0-9-]{0,63})$/gm)].at(-1)?.[1];
  return reason ? `DOCKER_PLAN_SOURCE_READ_${reason.toUpperCase().replaceAll('-', '_')}` : undefined;
}
export class DockerPlanSourceHolder {
  readonly #run: DockerEngineCommand['run'];
  readonly #create: DockerEngineCommand['create'];
  readonly #box: string;
  readonly #source: DockerPlanSourceReader;
  readonly #home: (row: DockerEmployeeContinuationRecord, current: () => void) => Promise<DockerCredentialHome>;
  readonly #scopes = new Map<string, Scope>();
  readonly #flights = new Set<string>();
  constructor(
    command: DockerEngineCommand,
    boxId: string,
    source: DockerPlanSourceReader,
    home: (row: DockerEmployeeContinuationRecord, current: () => void) => Promise<DockerCredentialHome>
  ) {
    hash.parse(boxId);
    this.#box = boxId;
    this.#source = source;
    this.#home = home;
    this.#run = command.run.bind(command);
    this.#create = command.create.bind(command);
    Object.freeze(this);
  }
  #state(record: Readonly<PlanMoveRecord>, journal: PlanMoveDockerJournal): DockerPlanMoveJournalState {
    journal.current();
    const state = DockerPlanMoveJournalState.parse(journal.read());
    if (
      record.id !== journal.moveId ||
      record.id !== state.seed.moveId ||
      state.epoch !== journal.epoch ||
      record.employeeId !== state.seed.source.record.employeeId ||
      record.owner !== state.seed.source.record.owner ||
      state.sourceStop?.phase !== 'closed'
    )
      refuse('DOCKER_PLAN_SOURCE_HOLDER_JOURNAL_MISMATCH');
    return state;
  }
  async #native(args: readonly string[], current: () => void): Promise<string> {
    current();
    try {
      const text = await this.#run(args);
      current();
      return text;
    } catch (error) {
      current();
      refuse(dockerPlanSourceReadRefusal(error) ?? 'DOCKER_PLAN_SOURCE_HOLDER_ENGINE_FAILED');
    }
  }
  async #capture(record: Readonly<PlanMoveRecord>, journal: PlanMoveDockerJournal): Promise<DockerCredentialHome> {
    const state = this.#state(record, journal),
      current = () => journal.current(),
      seed = state.seed;
    if (state.sourceStop?.phase !== 'closed') refuse('DOCKER_PLAN_SOURCE_HOLDER_SOURCE_NOT_CLOSED');
    const proof = await DockerPlanSourceReader.prototype.capture.call(
      this.#source,
      seed.source.record,
      seed.source.binding,
      current,
      true
    );
    current();
    const seen = DockerPlanSourceProof.prototype.observation.call(proof, seed.source.record, seed.source.binding);
    if (seen.kind !== 'stopped' || seen.terminalStateDigest !== state.sourceStop!.terminalStateDigest)
      refuse('DOCKER_PLAN_SOURCE_CHANGED');
    const home = await this.#home(seed.source.record, current);
    current();
    if (
      home.source !== seed.source.record.destination!.home.source ||
      !/^([1-9][0-9]*):([0-9]+)$/.test(home.user) ||
      !decimal.safeParse(home.dev).success ||
      !decimal.safeParse(home.ino).success
    )
      refuse('DOCKER_PLAN_SOURCE_HOME_CHANGED');
    return Object.freeze({ ...home });
  }
  async #external(
    state: DockerPlanMoveJournalState,
    candidate: DockerPlanSourceCandidate,
    current: () => void
  ): Promise<string> {
    DockerPlanAccountSnapshot.prototype.selected.call(candidate.snapshot, candidate.account);
    const root = DockerPlanAccountSnapshot.prototype.rootIdentity.call(candidate.snapshot);
    if (root.uid !== Number((await this.#home(state.seed.source.record, current)).user.split(':')[0]))
      refuse('DOCKER_PLAN_SOURCE_ACCOUNT_OWNER_CHANGED');
    const id = state.seed.source.binding.containerId;
    const wire = await this.#native(['container', 'inspect', id], current);
    const source = nativeOffice().officePlanRetainedAccountMount(id, candidate.account.provider, wire);
    DockerPlanAccountSnapshot.prototype.require.call(candidate.snapshot);
    current();
    return source;
  }
  async #configuration(
    record: Readonly<PlanMoveRecord>,
    journal: PlanMoveDockerJournal,
    candidate?: DockerPlanSourceCandidate
  ): Promise<Scope> {
    const state = this.#state(record, journal),
      current = () => journal.current(),
      home = await this.#capture(record, journal);
    const workerImage = state.seed.target.workerImage;
    const image = await this.#native(['image', 'inspect', workerImage.imageId], current);
    const externalSource = candidate ? await this.#external(state, candidate, current) : undefined;
    const engine = new (nativeOffice().OfficePlanReaderConfiguration)(
      JSON.stringify({
        image: workerImage.imageId,
        manifest: workerImage.clientManifestDigest,
        boxId: this.#box,
        moveId: record.id,
        employee: record.employeeId,
        original: state.seed.source.binding.containerId,
        user: home.user,
        home: home.source,
        account: externalSource,
      }),
      image
    );
    current();
    return {
      home,
      engine,
      ...(externalSource ? { externalSource, candidate } : {}),
    };
  }
  #drive(
    action: 'open' | 'inspect' | 'close',
    record: Readonly<PlanMoveRecord>,
    journal: PlanMoveDockerJournal,
    scope: Scope,
    state: DockerPlanMoveJournalState
  ): Promise<boolean> {
    return this.#withReader(record, journal, scope, state, (cursor, effect) =>
      scope.engine.drive(action, cursor, effect)
    );
  }
  #withReader<T>(
    record: Readonly<PlanMoveRecord>,
    journal: PlanMoveDockerJournal,
    scope: Scope,
    state: DockerPlanMoveJournalState,
    operation: (cursor: string, effect: (event: NativePlanReaderEffect) => Promise<string | null>) => Promise<T>
  ): Promise<T> {
    let expected = digest(state.sourceReader ?? null);
    const current = () => {
      journal.current();
      if (digest(journal.read().sourceReader ?? null) !== expected) refuse('DOCKER_PLAN_SOURCE_CURSOR_CHANGED');
    };
    let failure: { error: unknown } | undefined;
    current();
    return operation(JSON.stringify(state), async (effect) => {
      try {
        current();
        switch (effect.action) {
          case 'create':
            return await this.#create(effect.target, JSON.parse(effect.configuration), current);
          case 'run':
            return await this.#native(effect.arguments, current);
          case 'check-home': {
            const home = await this.#capture(record, journal);
            if (!isDeepStrictEqual(home, scope.home)) refuse('DOCKER_PLAN_SOURCE_HOME_CHANGED');
            current();
            return null;
          }
          case 'check-account':
            if (scope.candidate) DockerPlanAccountSnapshot.prototype.require.call(scope.candidate.snapshot);
            return null;
          case 'publish': {
            const next = DockerPlanMoveJournalState.parse(JSON.parse(effect.after));
            await journal.publish(JSON.parse(effect.before), next);
            expected = digest(next.sourceReader ?? null);
            current();
            return null;
          }
        }
      } catch (error) {
        failure = { error };
        throw error;
      }
    }).then((result) => {
      current();
      return result;
    }).catch((error: unknown) => {
      throw failure ? failure.error : error;
    });
  }
  #flight<T>(record: Readonly<PlanMoveRecord>, work: () => Promise<T>): Promise<T> {
    if (this.#flights.has(record.id))
      return Promise.reject(new DockerEmployeeContinuationError('DOCKER_PLAN_SOURCE_HOLDER_BUSY'));
    this.#flights.add(record.id);
    return work()
      .catch((error) => {
        if (error instanceof DockerEmployeeContinuationError) throw error;
        if (
          error instanceof Error &&
          (error.message === 'DOCKER_PLAN_INIT_PROBE_UNSUPPORTED' ||
            /^DOCKER_(?:PLAN_SOURCE|IDENTITY_HELPER)_[A-Z0-9_]+$/.test(error.message))
        )
          throw new DockerEmployeeContinuationError(error.message);
        return refuse('DOCKER_PLAN_SOURCE_HOLDER_UNEXPECTED');
      })
      .finally(() => {
        this.#flights.delete(record.id);
      });
  }
  /** Re-earn only the original holder's metadata before an actor-epoch claim.
   * No task publication, CREATE, START, STOP or private context/auth read occurs. */
  inspect(
    record: Readonly<PlanMoveRecord>,
    journal: PlanMoveDockerJournal,
    candidate?: DockerPlanSourceCandidate
  ): Promise<void> {
    const captured = Object.freeze(structuredClone(record));
    const selected = candidate
      ? Object.freeze({ snapshot: candidate.snapshot, account: structuredClone(candidate.account) })
      : undefined;
    return this.#flight(captured, () => this.#inspect(captured, journal, selected));
  }
  open(
    record: Readonly<PlanMoveRecord>,
    journal: PlanMoveDockerJournal,
    candidate?: DockerPlanSourceCandidate
  ): Promise<void> {
    const captured = Object.freeze(structuredClone(record));
    const selected = candidate
      ? Object.freeze({ snapshot: candidate.snapshot, account: structuredClone(candidate.account) })
      : undefined;
    return this.#flight(captured, () => this.#open(captured, journal, selected));
  }
  context(
    record: Readonly<PlanMoveRecord>,
    journal: PlanMoveDockerJournal,
    selector: DockerPlanSourceContextSelection
  ): Promise<Readonly<{ context: DockerPlanSourceContext; contextSource?: string }>> {
    const captured = Object.freeze(structuredClone(record)),
      selected = structuredClone(selector);
    return this.#flight(captured, () => this.#context(captured, journal, selected));
  }
  auth(
    record: Readonly<PlanMoveRecord>,
    journal: PlanMoveDockerJournal,
    selection: Readonly<{ row: V3; initial: DockerPlanInitialReceipt }>
  ): Promise<Readonly<{ auth: string; installedAuthDigest: string; observedAuthDigest: string }>> {
    const captured = Object.freeze(structuredClone(record)),
      selected = structuredClone(selection);
    return this.#flight(captured, () => this.#auth(captured, journal, selected));
  }
  close(record: Readonly<PlanMoveRecord>, journal: PlanMoveDockerJournal): Promise<void> {
    const captured = Object.freeze(structuredClone(record));
    return this.#flight(captured, () => this.#close(captured, journal));
  }
  async #inspect(
    record: Readonly<PlanMoveRecord>,
    journal: PlanMoveDockerJournal,
    candidate?: DockerPlanSourceCandidate
  ): Promise<void> {
    const state = this.#state(record, journal);
    if (!state.sourceReader) return;
    const expected = digest(state.sourceReader);
    const scope = await this.#configuration(record, journal, candidate);
    if (digest(journal.read().sourceReader) !== expected) refuse('DOCKER_PLAN_SOURCE_CURSOR_CHANGED');
    await this.#drive('inspect', record, journal, scope, state);
    const home = await this.#capture(record, journal);
    if (!isDeepStrictEqual(home, scope.home)) refuse('DOCKER_PLAN_SOURCE_HOME_CHANGED');
    if (candidate) DockerPlanAccountSnapshot.prototype.require.call(candidate.snapshot);
    journal.current();
    if (digest(journal.read().sourceReader) !== expected) refuse('DOCKER_PLAN_SOURCE_CURSOR_CHANGED');
  }
  async #open(
    record: Readonly<PlanMoveRecord>,
    journal: PlanMoveDockerJournal,
    candidate?: DockerPlanSourceCandidate
  ): Promise<void> {
    const scope = await this.#configuration(record, journal, candidate);
    const state = this.#state(record, journal);
    const phase = state.sourceReader?.phase;
    if (phase === 'closed' || phase === 'close-issued') this.#scopes.set(record.id, scope);
    const running = await this.#drive('open', record, journal, scope, state);
    this.#scopes.set(record.id, scope);
    if (!running) return;
    const value = await this.#read(
      record,
      journal,
      'home',
      state.seed.target.provider,
      'legacy',
      '',
      '',
      '',
      '',
      '',
      '',
      '',
      ''
    );
    z
      .object({
        version: z.literal(1),
        purpose: z.literal('reverie-plan-source-home-v1'),
        homeDev: z.literal(scope.home.dev),
        homeIno: z.literal(scope.home.ino),
        uid: z.literal(Number(scope.home.user.split(':')[0])),
        gid: z.literal(Number(scope.home.user.split(':')[1])),
      })
      .strict()
      .parse(value);
    if (candidate) DockerPlanAccountSnapshot.prototype.require.call(candidate.snapshot);
  }
  async #read(
    record: Readonly<PlanMoveRecord>,
    journal: PlanMoveDockerJournal,
    mode: string,
    provider: string,
    kind: string,
    operation: string,
    projection: string,
    accountId: string,
    nativeId: string,
    accountDev: string,
    accountIno: string,
    historical: string,
    configRelative: string
  ): Promise<unknown> {
    const state = this.#state(record, journal);
    const scope = this.#scopes.get(record.id);
    if (!scope || state.sourceReader?.phase !== 'running') refuse('DOCKER_PLAN_SOURCE_HOLDER_NOT_OPEN');
    const args = [
      mode, scope.home.dev, scope.home.ino, provider, kind,
      operation, projection, accountId, nativeId, accountDev, accountIno, historical, configRelative,
    ];
    const wire = await this.#withReader(record, journal, scope, state, (cursor, effect) =>
      scope.engine.read(cursor, args, effect)
    );
    return JSON.parse(wire);
  }
  #relative(value: readonly string[]): string {
    const parsed = configRelative.safeParse(value);
    return parsed.success ? JSON.stringify(parsed.data) : refuse('DOCKER_PLAN_SOURCE_CONFIG_PATH_INVALID');
  }
  #generation(row: V3, initial: DockerPlanInitialReceipt): void {
    let receipt: DockerPlanInitialReceipt;
    try {
      receipt = readDockerPlanReceipt(JSON.stringify(initial), false, row);
    } catch {
      return refuse('DOCKER_PLAN_SOURCE_GENERATION_MISMATCH');
    }
    const task = row.tasks?.find((t) => t.role === 'identity-helper');
    if (
      !task ||
      task.phase !== 'completed' ||
      task.imageId !== row.workerImage.imageId ||
      task.resultDigest !== digest(receipt)
    )
      refuse('DOCKER_PLAN_SOURCE_GENERATION_MISMATCH');
  }
  async #context(
    record: Readonly<PlanMoveRecord>,
    journal: PlanMoveDockerJournal,
    selector: DockerPlanSourceContextSelection
  ): Promise<Readonly<{ context: DockerPlanSourceContext; contextSource?: string }>> {
    const scope = this.#scopes.get(record.id);
    if (!scope) refuse('DOCKER_PLAN_SOURCE_HOLDER_NOT_OPEN');
    let provider: 'anthropic' | 'openai',
      operation = '',
      projection = '',
      accountId = '',
      historical = '',
      configDev = '',
      configIno = '';
    if (selector.kind === 'generation') {
      if (digest(selector.row) !== digest(journal.read().seed.source.record))
        refuse('DOCKER_PLAN_SOURCE_GENERATION_MISMATCH');
      this.#generation(selector.row, selector.initial);
      provider = selector.row.planReplacement.account.provider;
      operation = selector.row.request.operationId;
      projection = selector.row.planReplacement.account.projectionDigest;
      accountId = selector.row.planReplacement.account.id;
      historical = selector.initial.contextDigest;
      configDev = selector.initial.configDev;
      configIno = selector.initial.configIno;
    } else provider = selector.provider;
    const relative = selector.kind === 'legacy' && selector.relative ? this.#relative(selector.relative) : '';
    if (selector.kind === 'account' && (!scope.candidate || scope.candidate.account.provider !== provider))
      refuse('DOCKER_PLAN_SOURCE_ACCOUNT_UNCONFIRMED');
    const root =
      selector.kind === 'account'
        ? DockerPlanAccountSnapshot.prototype.rootIdentity.call(scope.candidate!.snapshot)
        : undefined;
    const result = z
      .object({
        version: z.literal(1),
        purpose: z.literal('reverie-plan-source-context-v1'),
        provider: z.literal(provider),
        context: z.unknown(),
      })
      .strict()
      .parse(
        await this.#read(
          record,
          journal,
          'context',
          provider,
          selector.kind,
          operation,
          projection,
          accountId,
          selector.nativeId,
          root?.dev ?? configDev,
          root?.ino ?? configIno,
          historical,
          relative
        )
      );
    const context = dockerPlanContextForProvider(result.context, provider);
    if (context.conversation?.nativeId !== selector.nativeId) refuse('DOCKER_PLAN_SOURCE_CONVERSATION_CHANGED');
    if (
      selector.kind === 'account' &&
      (context.source.kind !== 'intake' || context.source.dev !== root!.dev || context.source.ino !== root!.ino)
    )
      refuse('DOCKER_PLAN_SOURCE_ACCOUNT_CHANGED');
    return Object.freeze({ context, ...(selector.kind === 'account' ? { contextSource: scope.externalSource! } : {}) });
  }
  async #auth(
    record: Readonly<PlanMoveRecord>,
    journal: PlanMoveDockerJournal,
    selection: Readonly<{ row: V3; initial: DockerPlanInitialReceipt }>
  ): Promise<Readonly<{ auth: string; installedAuthDigest: string; observedAuthDigest: string }>> {
    const seed = journal.read().seed,
      source = seed.target.accountSource,
      row = selection.row,
      scope = this.#scopes.get(record.id);
    if (
      !scope ||
      row.employeeId !== record.employeeId ||
      row.owner !== record.owner ||
      row.destination?.home.source !== scope.home.source
    )
      refuse('DOCKER_PLAN_SOURCE_AUTH_LINEAGE_MISMATCH');
    if (
      source.kind !== 'retained-generation' ||
      row.planReplacement.moveId !== source.moveId ||
      row.request.operationId !== source.operationId ||
      row.destination?.containerId !== source.containerId ||
      row.planReplacement.account.projectionDigest !== source.projectionDigest ||
      row.planReplacement.account.id !== seed.target.accountId ||
      row.planReplacement.account.provider !== seed.target.provider
    )
      refuse('DOCKER_PLAN_SOURCE_AUTH_LINEAGE_MISMATCH');
    this.#generation(row, selection.initial);
    if (selection.initial.homeDev !== scope.home.dev || selection.initial.homeIno !== scope.home.ino)
      refuse('DOCKER_PLAN_SOURCE_HOME_CHANGED');
    const result = z
      .object({
        version: z.literal(1),
        purpose: z.literal('reverie-plan-source-auth-v1'),
        operationId: z.literal(source.operationId),
        projectionDigest: z.literal(source.projectionDigest),
        accountId: z.literal(seed.target.accountId),
        provider: z.literal(seed.target.provider),
        installedAuthDigest: hash,
        observedAuthDigest: hash,
        auth: z
          .string()
          .min(2)
          .max(128 * 1024),
      })
      .strict()
      .parse(
        await this.#read(
          record,
          journal,
          'auth',
          seed.target.provider,
          'generation',
          source.operationId,
          source.projectionDigest,
          seed.target.accountId,
          '',
          selection.initial.configDev,
          selection.initial.configIno,
          selection.initial.contextDigest,
          ''
        )
      );
    if (
      result.installedAuthDigest !== selection.initial.installedAuthDigest ||
      digestText(result.auth) !== result.observedAuthDigest
    )
      refuse('DOCKER_PLAN_SOURCE_AUTH_CHANGED');
    return Object.freeze({
      auth: result.auth,
      installedAuthDigest: result.installedAuthDigest,
      observedAuthDigest: result.observedAuthDigest,
    });
  }
  async #close(record: Readonly<PlanMoveRecord>, journal: PlanMoveDockerJournal): Promise<void> {
    const state = this.#state(record, journal);
    const scope = this.#scopes.get(record.id);
    if (!scope || !state.sourceReader)
      refuse('DOCKER_PLAN_SOURCE_HOLDER_NOT_OPEN');
    await this.#drive('close', record, journal, scope, state);
  }
}
function digestText(text: string): string {
  return createHash('sha256').update(text).digest('hex');
}

Object.freeze(DockerPlanSourceHolder.prototype);
