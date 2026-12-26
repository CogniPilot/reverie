import { captureDockerPlanSourceRetirement } from './docker-plan-source-retirement.js';
import { releaseAbandonedPlanCandidate, type DockerPlanCandidateRelease } from './docker-plan-candidate-release.js';
import { captureDockerPlanDisjointGeneration } from './docker-plan-disjoint-generation.js';
/** The one PlanMoves native actor. Request DATA cannot construct its captured
 * requester, native source observation or provider-dispatch admission. */
import { randomUUID } from 'node:crypto';
import { dirname } from 'node:path';
import { z } from 'zod';
import {
  DockerEmployeeBinding as Binding,
  DockerEmployeeContinuationRecord as Published,
  DockerEmployeePlanReplacementWorkRecord as WorkRecord,
} from './docker-employee-continuation-data.js';
import { dockerEmployeeSourceDigest, dockerEmployeeProviderSourceDigest } from './docker-employee-store.js';
import { DockerEmployeeProviderView } from './docker-employee-engine.js';
import { DockerEmployeeInspect } from './docker-employee-engine-data.js';
import { ephemeralRetainedProjection } from './docker-ephemeral-data.js';
import { DockerPlanMoveWork } from './docker-plan-move-work.js';
import { DockerPlanSourceHolder, type DockerPlanSourceCandidate } from './docker-plan-source-holder.js';
import {
  dockerPlanHistoryNarrowName,
  dockerPlanSourceConfigPath,
  dockerPlanSourceConfigRelative,
  narrowDockerPlanSourceHistory,
} from './docker-plan-source-history.js';
import { dockerPlanMaterial, dockerPlanPayload, dockerPlanAuthDigest } from './docker-plan-material.js';
import { nativeThreadProfile } from './utils/native-thread-profile.js';
import { submitRecoveryPrompt, recoveryComposerReady } from './company-recovery-prompt.js';
import { planMoveComposerReadable, planMoveComposerReady } from './plan-move-composer.js';
import { getCli } from './config/cli-registry/registry.js';
import type { DockerResourceRevisionStore } from './docker-resource-revisions.js';
import type { DockerResourceRepairJournal } from './docker-resource-repair-journal.js';
import type { RuntimeRecipe } from './expert-runtime-recipe.js';
import { Session } from './session.js';
import type { DockerPlanSourceContext } from './docker-plan-source-data.js';

import { setTimeout as delay } from 'node:timers/promises';
import { isDeepStrictEqual } from 'node:util';
import type { CompanyService } from './company-service.js';
import type { DockerEmployeeBinding } from './docker-employee-continuation-data.js';
import type { DockerContinuationSubject } from './docker-employee-continuation.js';
import type { RuntimeRefreshPolicy } from './account-replacement-policy.js';
import { resolveClaudeModeForUsername } from './user-store.js';
import { dockerPlanMoveTargetRecipe } from './docker-plan-move-recipe.js';
import { planMoveRecipeInputs } from './plan-move-launch.js';
import { requireDockerPlanProtocol } from './docker-plan-protocol.js';
import type { CompanyEmployee, CompanyState } from './company-types.js';
import type { SessionPort, ConfigPort, InfraPort } from './web/ports/index.js';
import type { ChatroomService } from './chatroom-service.js';
import type { PlanService, PlanAccount } from './plan-accounts.js';
import type { PlanMoveStore } from './plan-move-store.js';
import {
  PlanMoveAccountSnapshotChanged,
  PlanMoveComposerNotReady,
  PlanMoveError,
  type PlanMoveWaitingAt,
  type PlanMoveInput,
  type PlanMoveRecord,
  type PlanMoveSnapshot,
} from './plan-move.js';
import type { PlanMoveDockerActor, PlanMoveDockerJournal } from './plan-move-docker.js';
import { canSettleRestoredPlanSource } from './plan-move-docker.js';
import { DockerPlanMoveSeed, DockerPlanMoveJournalState } from './docker-plan-move-data.js';
import {
  requireDockerPlanMoveRequesterSource,
  requireDockerPlanMoveRequesterReservation,
  requireDockerPlanMoveRequesterCurrent,
} from './docker-plan-move-requester.js';
import { requireDockerPlanDecisionScope } from './docker-plan-request-decision.js';
import { DockerPlanSourceReader } from './docker-plan-source.js';
import { DockerPlanAccountSnapshot } from './docker-plan-account.js';
import { dockerProviderRuntimeRecipeDigest } from './docker-employee-source-correlation.js';
import type { DockerEmployeeEngine } from './docker-employee-engine.js';
import type { DockerWorkerReattachHelper } from './docker-worker-reattach-helper.js';
import type { DockerEmployeeStorageObservation } from './docker-employee-storage.js';
import { probeDockerEmployeeStorage } from './docker-employee-storage.js';
import type { CompanyDockerContinuationStore } from './docker-employee-store.js';
import { DockerEmployeeContinuationError, dockerContinuationDigest } from './docker-employee-continuation.js';
import { PackagedDockerEngineCommand } from './docker-engine-command.js';
import type { DockerEmployeeContinuationRecord } from './docker-employee-continuation-data.js';
import type { DockerEmployeeSessionProvider } from './docker-employee-session-provider.js';
import type { DockerWorkerIdentityAuthentication } from './docker-worker-identity.js';
import type { DockerRuntimeConfiguration } from './docker-employee-runtime.js';

import type { SessionState } from './types.js';
import { accountReplacementProfile } from './utils/account-replacement-profile.js';
import { dockerReplacementKeepsLimits } from './docker-cpu-reservation-data.js';
import { runTargetFlow, writeTargetCursor } from './docker-plan-target-effects.js';
import {
  nativeOffice,
  type NativePlanIdentityEffect,
  type NativePlanTargetDispatchStep,
  type NativePlanTargetHandoffStep,
  type NativePlanTargetIdentityStep,
  type NativePlanTargetReply,
  type NativePlanTargetVerifyStep,
} from './owner-auth/native-module.js';

type Context = SessionPort &
  ConfigPort &
  Pick<InfraPort, 'mux'> & { retireDockerPlanSource?(proof: unknown): Promise<void> };
export interface DockerPlanMoveComposition {
  readonly company: CompanyService;
  readonly ctx: Context;
  readonly plans: PlanService;
  readonly moves: PlanMoveStore;
  readonly chat: ChatroomService;
  readonly store: CompanyDockerContinuationStore;
  readonly engine: DockerEmployeeEngine;
  readonly recoveryHelper?: DockerWorkerReattachHelper;
  readonly recoverPublishedPlanView?: (
    row: DockerEmployeeContinuationRecord, authDigest: string, current: () => void
  ) => Promise<DockerEmployeeProviderView | undefined>;
  readonly provider: DockerEmployeeSessionProvider;
  readonly configuration: Readonly<DockerRuntimeConfiguration>;
  /** The image the office makes laptops from at this moment, where it selects one
   * (docker-laptop-image-selection.ts). Absent: the configured image. */
  readonly laptopImage?: () => { readonly imageId: string; readonly clientManifestDigest: string };
  readonly boxId: string;
  /** Group CPU ceilings the owner approved, as the office's own pool checks accept them. */
  readonly approvedPoolCpuMax?: () => readonly string[];
  readonly authentication: DockerWorkerIdentityAuthentication;
  readonly current: () => void;
  readonly revisions: DockerResourceRevisionStore;
  /** The office's in-place limit repairs: their pool writers are part of every closed-writer census. */
  readonly repairs?: DockerResourceRepairJournal;
  readonly renewPublishedView?: (row: DockerEmployeeContinuationRecord, session: Session, current: () => void) => Promise<void>;
  readonly requireReconciledSourcePool?: (row: DockerEmployeeContinuationRecord, current: () => void) => Promise<void>;
  readonly retain: (actor: DockerPlanMoveActor) => void;
}
interface SourceSelection {
  scope: ReturnType<typeof requireDockerPlanMoveRequesterSource>;
  employee: CompanyEmployee;
  row: DockerEmployeeContinuationRecord;
  binding: DockerEmployeeBinding;
  saved: SessionState;
  subject: DockerContinuationSubject;
}
function unavailable(message = 'The protected Docker plan transaction is not available'): never {
  throw new PlanMoveError(message, 503);
}
function same(a: unknown, b: unknown): boolean {
  return isDeepStrictEqual(a, b);
}
/** Comparison DATA only. The exact published tuple remains separately earned. */
export function dockerPlanSourceRecordCurrent(
  before: DockerEmployeeContinuationRecord,
  actual: DockerEmployeeContinuationRecord | undefined
): boolean {
  return !!actual && nativeOffice().officePlanMoveSourceCurrent(JSON.stringify(before), JSON.stringify(actual));
}
function publicationEffect<T>(effect: () => T): T {
  try {
    return effect();
  } catch (error) {
    throw new PlanMoveError(error instanceof Error ? error.message : 'The original company publication changed', 409);
  }
}
function companyPublication(state: Readonly<DockerPlanMoveJournalState>) {
  return publicationEffect(() => nativeOffice().officePlanCompanyPublication(JSON.stringify(state)));
}
function companyMoveWire({ employees, dockerEmployeeContinuations }: CompanyState): string {
  return JSON.stringify({ employees, dockerEmployeeContinuations });
}
function applyCompanyMove(company: CompanyState, wire: string): void {
  const patch = JSON.parse(wire) as {
    continuationIndex: number;
    continuation: DockerEmployeeContinuationRecord;
  } & ({ employeeIndex: number; employee: CompanyEmployee } | { employee?: undefined });
  if (patch.employee) company.employees[patch.employeeIndex] = patch.employee;
  company.dockerEmployeeContinuations![patch.continuationIndex] = patch.continuation;
}
function publishedWork(input: unknown): WorkRecord {
  const row = WorkRecord.parse(input);
  Published.parse(row);
  return row;
}
interface HeldTargetViewer {
  view: DockerEmployeeProviderView;
  session: Session;
}
interface TargetHandoffInput {
  session: Session;
  admission: () => boolean;
}
interface TargetIdentityMaterial {
  selection: Parameters<typeof dockerPlanPayload>[0];
  auth: string;
  contextSource: string | undefined;
  closeReader: () => Promise<void>;
}
/** Cached login metadata and file digests cannot identify a refreshed OAuth
 * principal. Ordinary moves use the freshly selected canonical account. */
const NO_CONVERSATION = 'The stopped source native conversation is unconfirmed';
/** The old conversation cannot be read or found. It says nothing against the home, the source or the authority. */
function conversationUnreadable(error: unknown): boolean {
  return (
    (error instanceof PlanMoveError && error.message === NO_CONVERSATION) ||
    (error instanceof DockerEmployeeContinuationError &&
      /^DOCKER_PLAN_(?:SOURCE_READ|HISTORY_NARROW)_|^DOCKER_PLAN_SOURCE_CONVERSATION_CHANGED$/.test(error.code))
  );
}
export class DockerPlanAccountPrincipalUnconfirmed extends PlanMoveError {
  readonly code = 'DOCKER_PLAN_ACCOUNT_PRINCIPAL_UNCONFIRMED';
  constructor() {
    super('Refreshed account identity requires verified account and organization proof', 409);
  }
}
function requireCanonicalAccountSource(state: Readonly<DockerPlanMoveJournalState>): void {
  if (state.seed.target.accountSource.kind !== 'canonical') throw new DockerPlanAccountPrincipalUnconfirmed();
}
export class DockerPlanMoveActor implements PlanMoveDockerActor {
  #registered = false;
  readonly #work = new Map<string, DockerPlanMoveWork>();
  readonly #views = new Map<string, HeldTargetViewer>();
  readonly #holders = new Map<string, DockerPlanSourceHolder>();
  readonly #sourceStorage = new Map<string, {
    helper: DockerWorkerReattachHelper;
    observed?: DockerEmployeeStorageObservation;
  }>();
  readonly #d: DockerPlanMoveComposition;
  readonly #requester: unknown;
  readonly #decision: unknown;
  readonly #command = new PackagedDockerEngineCommand();
  readonly #source: DockerPlanSourceReader;
  constructor(deps: DockerPlanMoveComposition, requester?: unknown, decision?: unknown) {
    this.#d = Object.freeze({
      ...deps,
      configuration: Object.freeze({ ...deps.configuration, sourceImageIds: [...deps.configuration.sourceImageIds] }),
    });
    this.#requester = requester;
    this.#decision = decision;
    this.#source = new DockerPlanSourceReader(
      this.#command,
      deps.configuration.deployment,
      deps.boxId,
      deps.configuration.apiUrl,
      (row, current) => deps.engine.captureProviderView(row, current),
      async (row, current) => {
        await deps.engine.existingPlanSourceImage(row, current);
        current();
      }
    );
    Object.freeze(this);
  }
  withRequesterAuthority(proof: unknown): PlanMoveDockerActor {
    return new DockerPlanMoveActor(this.#d, proof, this.#decision);
  }
  withDecisionAuthority(proof: unknown): PlanMoveDockerActor {
    const scope = requireDockerPlanDecisionScope(proof);
    return new DockerPlanMoveActor(this.#d, this.#requester, new NativeCooperation(scope));
  }
  current(record: Readonly<PlanMoveRecord>, state: Readonly<DockerPlanMoveJournalState>): void {
    this.#d.current();
    if (!this.#requester) unavailable();
    requireDockerPlanMoveRequesterCurrent(this.#requester, record, state);
    const employee = this.#d.company.store.snapshot().employees.find((e) => e.id === record.employeeId);
    if (
      employee &&
      same(employee.dockerBinding, state.seed.source.binding) &&
      !dockerPlanSourceRecordCurrent(state.seed.source.record, this.#d.store.record(record.employeeId))
    )
      throw new PlanMoveError('The original source continuation changed', 409);
    this.#d.current();
  }
  async verifyRestoredSource(record: Readonly<PlanMoveRecord>) {
    const state = DockerPlanMoveJournalState.parse(record.dockerReplacement);
    const { record: source, binding } = state.seed.source;
    const scope = requireDockerPlanMoveRequesterSource(this.#requester, record.employeeId, record.owner);
    if (scope.requester.kind !== 'owner' || scope.purpose !== 'original')
      throw new PlanMoveError('Restored source settlement requires the signed-in owner', 403);
    const check = () => {
      this.current(record, state);
      const employee = this.#d.company.store.snapshot().employees.find((item) => item.id === record.employeeId);
      if (!employee || !same(employee.dockerBinding, binding) ||
          employee.onVacation !== true || employee.desiredRunning !== false)
        throw new PlanMoveError('Restored source settlement requires the original out-of-office employee');
    };
    check();
    const list = ['container', 'ls', '--all', '--quiet', '--no-trunc', '--filter'];
    for (const label of [
      'reverie.boxed.operation=' + state.seed.target.operationId,
      'reverie.boxed.session=' + state.seed.target.sessionId,
    ]) {
      const containers = await this.#command.run([...list, 'label=' + label]);
      check();
      if (containers.trim()) throw new PlanMoveError('The original destination exists and requires recovery');
    }
    const proof = await this.#source.capture(source, binding, check, true);
    const observed = proof.observation(source, binding);
    if (observed.kind !== 'running' || !canSettleRestoredPlanSource(state, observed.init))
      throw new PlanMoveError('The original live source was not restored before target work');
    return { init: observed.init, current: () => proof.require(source, binding) };
  }
  #selection(employeeId: string, owner: string | undefined): SourceSelection {
    this.#d.current();
    if (!this.#requester) unavailable();
    const scope = requireDockerPlanMoveRequesterSource(this.#requester, employeeId, owner),
      state = this.#d.company.store.snapshot(),
      employees = state.employees.filter((e) => e.id === employeeId),
      employee = employees[0],
      rows = state.dockerEmployeeContinuations?.filter((r) => r.employeeId === employeeId) ?? [],
      row = rows[0];
    if (
      employees.length !== 1 ||
      rows.length !== 1 ||
      !employee ||
      !row ||
      employee.owner !== owner ||
      employee.sessionId !== scope.sessionId ||
      employee.sessionGeneration !== scope.sessionGeneration ||
      !employee.dockerBinding ||
      employee.dockerBinding.containerId !== scope.containerId ||
      !row.destination
    )
      throw new PlanMoveError('The current employee plan binding is unavailable', 409);
    const saved = this.#d.ctx.store.getSession(scope.sessionId);
    if (
      !saved ||
      saved.owner !== owner ||
      saved.id !== scope.sessionId ||
      saved.remote ||
      saved.customModel ||
      !accountReplacementProfile(saved.mode) ||
      !nativeThreadProfile(saved.mode ?? 'claude')
    )
      throw new PlanMoveError('The current native account recipe is unavailable', 409);
    const subject = this.#d.store.existingSubject(employeeId, row);
    const actualSession = this.#d.ctx.sessions.get(saved.id);
    if (
      actualSession &&
      dockerEmployeeProviderSourceDigest(employee, { ...saved, ...actualSession.providerRecipeState() }) !==
        subject?.providerSourceDigest
    )
      throw new PlanMoveError('The actual source permission or recipe changed', 409);
    if (!subject) throw new PlanMoveError('The source recipe changed', 409);
    return {
      scope,
      subject,
      employee: structuredClone(employee),
      row: structuredClone(row),
      binding: structuredClone(employee.dockerBinding),
      saved: structuredClone(saved),
    };
  }
  #sourceCurrent(selection: SourceSelection): () => void {
    return () => {
      this.#d.current();
      const actual = this.#selection(selection.employee.id, selection.employee.owner);
      if (
        !same(actual.binding, selection.binding) ||
        !dockerPlanSourceRecordCurrent(selection.row, actual.row) ||
        actual.subject.providerSourceDigest !== selection.subject.providerSourceDigest
      )
        throw new PlanMoveError('The original Docker source changed', 409);
    };
  }
  async #sourceAccount(saved: SessionState, current: () => void): Promise<PlanAccount> {
    current();
    const account = await this.#d.plans.accountForSavedState(saved);
    current();
    if (!account) throw new PlanMoveError('The original selected account is unavailable', 409);
    return account;
  }
  async admitDisjointGeneration(
    employeeId: string,
    owner: string | undefined,
    rows: readonly Readonly<PlanMoveRecord>[]
  ): Promise<unknown> {
    const selected = this.#selection(employeeId, owner),
      current = this.#sourceCurrent(selected);
    const native = await this.#source.capture(selected.row, selected.binding, current, true);
    return captureDockerPlanDisjointGeneration(this.#requester, native, selected.row, selected.binding, rows, current);
  }
  async snapshot(
    employeeId: string,
    owner: string | undefined,
    purpose?: 'runtime-refresh'
  ): Promise<PlanMoveSnapshot> {
    if (purpose) throw new PlanMoveError('Docker runtime refresh uses its separate resource operation', 409);
    const selected = this.#selection(employeeId, owner),
      current = this.#sourceCurrent(selected),
      account = await this.#sourceAccount(selected.saved, current),
      proof = await this.#source.capture(selected.row, selected.binding, current, true);
    current();
    const observed = proof.observation(selected.row, selected.binding),
      session = this.#d.ctx.sessions.get(selected.saved.id),
      profile = accountReplacementProfile(selected.saved.mode)!;
    const snapshot = {
      backend: 'docker' as const,
      sessionId: selected.saved.id,
      sessionGeneration: selected.binding.sessionGeneration,
      name: selected.saved.name ?? selected.employee.name,
      account: account.id,
      working: observed.kind === 'running' ? (session?.isWorking ?? true) : false,
      mode: selected.saved.mode,
      model: profile.model(selected.saved),
    };
    current();
    return snapshot;
  }
  async reserve(
    originalInput: Readonly<PlanMoveInput>,
    owner: string | undefined,
    requestDigest: string
  ): Promise<DockerPlanMoveSeed> {
    const input = structuredClone(originalInput);
    this.#d.current();
    if (!this.#requester) unavailable();
    requireDockerPlanMoveRequesterReservation(this.#requester, input, owner);
    const selected = this.#selection(input.employeeId, owner),
      current = this.#sourceCurrent(selected),
      account = await this.#d.plans.account(input.toAccount);
    current();
    if (!account) throw new PlanMoveError('The destination plan is unavailable', 404);
    const snapshot = await DockerPlanAccountSnapshot.capture(this.#d.plans, account.id, current);
    try {
      snapshot.selected(account);
      // Immutable target eligibility is setup. Sample the final native source
      // facts after it, retaining the same scope checks and five-second proof.
      const workerImage = await this.#d.engine.replacementTargetImage(selected.row.destination!, current);
      current();
      if (input.forceBusy && input.fromAccount === input.toAccount) {
        // A cold worker cannot supply a live storage observation after reservation.
        // Check its retained mounts before taking the employee's move lock.
        const helper = this.#d.recoveryHelper;
        await this.#d.engine.planReplacementHome(selected.row, current, 'stopped', helper ? { helper } : undefined);
        current();
      }
      const policy = await this.#policy(selected, current);
      const native = await this.#source.capture(selected.row, selected.binding, current, input.forceBusy);
      current();
      const observation = native.observation(selected.row, selected.binding);
      const intent = nativeOffice().OfficePlanMoveIntent.parse(JSON.stringify(input));
      const { source, registry } = planMoveRecipeInputs(selected.saved, account, policy);
      const evidence = JSON.stringify({
        source: {
          record: selected.row,
          binding: selected.binding,
          providerSourceDigest: selected.subject.providerSourceDigest,
          observation,
        },
        recipe: { source, registry, policy },
        target: { sessionId: randomUUID(), operationId: randomUUID(), credentialId: randomUUID(), at: Date.now() },
        workerImage,
      });
      let seed: string;
      try {
        seed = snapshot.prepareSeed(intent, requestDigest, evidence);
      } catch (error) {
        if (!(error instanceof Error) || error instanceof DockerEmployeeContinuationError ||
            error instanceof PlanMoveError) throw error;
        throw new PlanMoveError(error.message);
      }
      native.require(selected.row, selected.binding);
      current();
      return DockerPlanMoveSeed.parse(JSON.parse(seed));
    } finally {
      snapshot.close();
    }
  }
  async #policy(
    source: Pick<SourceSelection, 'employee' | 'saved'>,
    current: () => void
  ): Promise<RuntimeRefreshPolicy> {
    current();
    const session = this.#d.ctx.sessions.get(source.saved.id),
      global = await this.#d.ctx.getClaudeModeConfig();
    current();
    const mode = await resolveClaudeModeForUsername(
      session?.claudeMode ?? source.saved.claudeMode ?? global.claudeMode,
      source.employee.owner
    );
    current();
    return {
      claudeMode: mode,
      allowedTools: session?.allowedTools ?? source.saved.allowedTools,
      niceConfig: session?.niceConfig,
    };
  }
  async #requireSourcePool(row: DockerEmployeeContinuationRecord, current: () => void): Promise<void> {
    let observed;
    try {
      observed = await this.#d.engine.observePool(row);
    } catch (error) {
      current();
      if (!(error instanceof DockerEmployeeContinuationError) || error.code !== 'DOCKER_RESOURCE_ANCHOR_REPLACED' ||
          !this.#d.requireReconciledSourcePool) throw error;
    }
    current();
    if (observed && same(observed, row.pool)) return;
    // Reconciliation can establish a new kernel epoch of the original pool.
    // A positive observation of a different placement or policy remains a conflict.
    if (!this.#d.requireReconciledSourcePool || !row.pool ||
        (observed && !same({ ...observed, physicalDigest: row.pool.physicalDigest }, row.pool)))
      throw new PlanMoveError('The original shared pool must be reconciled first', 409);
    await this.#d.requireReconciledSourcePool(row, current);
    current();
  }
  async prepare(record: Readonly<PlanMoveRecord>, journal: PlanMoveDockerJournal): Promise<void> {
    journal.current();
    requireCanonicalAccountSource(journal.read());
    this.current(record, journal.read());
    const state = journal.read();
    const preparation = nativeOffice().OfficePlanImagePreparation.parse(JSON.stringify(state));
    const protocolDigest = preparation.protocolDigest(this.#d.configuration.clientManifestDigest);
    await requireDockerPlanProtocol(protocolDigest, () => journal.current());
    if (!nativeThreadProfile(state.seed.target.provider === 'anthropic' ? 'claude' : 'codex'))
      throw new PlanMoveError('The selected target protocol changed', 409);
    const policy = this.#d.store.newOperationPolicy(record.employeeId);
    if (!dockerReplacementKeepsLimits(policy, state.seed.source.record.policy))
      throw new PlanMoveError(
        'Plan moves cannot change shared pool or resource limits other than memory and CPU set',
        409
      );
    await this.#requireSourcePool(state.seed.source.record, () => journal.current());
    const target = await this.#snapshot(record, journal);
    try {
      target.snapshot.selected(target.account);
      const selected = await this.#d.engine.replacementTargetImage(state.seed.source.record.destination!, () =>
        journal.current()
      );
      journal.current();
      // The image the candidate laptop would be made from, as the office decided it while the engine was asked
      // above. Still in the preflight: the source runs, and nothing has been stopped or created.
      const configuredManifest = this.#d.configuration.clientManifestDigest;
      const laptop = this.#d.laptopImage?.() ?? {
        imageId: this.#d.configuration.workerImageId,
        clientManifestDigest: configuredManifest,
      };
      let action: ReturnType<typeof preparation.requireImage>;
      try {
        action = preparation.requireImage(JSON.stringify(selected), JSON.stringify(laptop), configuredManifest);
      } catch (error) {
        throw new PlanMoveError(error instanceof Error ? error.message : 'The selected target image changed', 409);
      }
      if (action === 'inspect-installed') {
        await this.#workFor(record, journal).engine.inspectPlanReplacementProtocol(state.work!, () => journal.current());
      } else if (action === 'qualify-reservation') {
        await this.#d.engine.qualifyPlanReplacementImage(
          state.seed.source.record.destination!,
          state.seed.target.workerImage,
          () => journal.current()
        );
      }
      journal.current();
    } finally {
      target.snapshot.close();
    }
  }
  async idle(record: Readonly<PlanMoveRecord>, journal: PlanMoveDockerJournal, signal: AbortSignal): Promise<void> {
    const deadline = performance.now() + 300000;
    for (;;) {
      signal.throwIfAborted();
      journal.current();
      const state = journal.read();
      this.current(record, state);
      if (state.seed.forceBusy) return;
      const scope =
        this.#decision instanceof NativeCooperation
          ? NativeCooperation.prototype.scope.call(this.#decision)
          : requireDockerPlanMoveRequesterSource(this.#requester, record.employeeId, record.owner);
      if (this.#decision instanceof NativeCooperation) {
        if (!('requestId' in scope) || scope.requestId !== record.id)
          throw new PlanMoveError('The cooperative decision changed', 403);
      } else if (!('purpose' in scope) || scope.purpose !== 'original')
        throw new PlanMoveError('A genuine approved original plan choice is required', 403);
      if (
        scope.employeeId !== record.employeeId ||
        scope.sessionId !== state.seed.source.binding.sessionId ||
        scope.sessionGeneration !== state.seed.source.binding.sessionGeneration ||
        scope.containerId !== state.seed.source.binding.containerId
      )
        throw new PlanMoveError('The cooperative source scope changed', 403);
      const session = this.#d.ctx.sessions.get(record.oldSession);
      if (!session) throw new PlanMoveError('The cooperative source viewer is unavailable', 409);
      const proof = await this.#source.capture(
        state.seed.source.record,
        state.seed.source.binding,
        () => journal.current(),
        false
      );
      journal.current();
      proof.require(state.seed.source.record, state.seed.source.binding);
      const mark = getCli(session.mode)?.capabilities.composerReadyMark;
      if (!mark) throw new PlanMoveError('The cooperative source has no protected composer', 409);
      if (session.pid !== null && recoveryComposerReady(session, mark)) return;
      if (performance.now() >= deadline) throw new PlanMoveError('The employee did not yield before the deadline', 409);
      await delay(100, undefined, { signal });
    }
  }
  async stopSource(record: Readonly<PlanMoveRecord>, journal: PlanMoveDockerJournal): Promise<void> {
    journal.current();
    requireCanonicalAccountSource(journal.read());
    const state = journal.read();
    this.current(record, state);
    await this.#source.stopOriginal(state, () => journal.current(), async (effect, requireCurrent) => {
      switch (effect.action) {
        case 'retain-storage':
          await this.#d.engine.planReplacementHome(
            state.seed.source.record, requireCurrent, 'running', this.#retainedStorage(journal)
          );
          break;
        case 'publish':
          requireCurrent();
          await journal.publish(JSON.parse(effect.before), JSON.parse(effect.after));
          break;
        case 'stop':
          requireCurrent();
          try {
            await this.#command.run(effect.arguments);
          } catch {
            journal.current();
            throw new PlanMoveError('The original source STOP reply is unconfirmed', 409);
          }
        }
    });
  }
  /** Retain original work FD custody for the lifetime of published views. */
  close(): void {
    for (const work of this.#work.values()) work.close();
    this.#work.clear();
    this.#views.clear();
    this.#holders.clear();
    this.#sourceStorage.clear();
  }
  #sourceSaved(record: Readonly<PlanMoveRecord>, journal: PlanMoveDockerJournal): SessionState {
    journal.current();
    const seed = journal.read().seed,
      saved = this.#d.ctx.store.getSession(seed.source.binding.sessionId),
      employee = this.#d.company.store.snapshot().employees.find((e) => e.id === record.employeeId);
    const actualSession = this.#d.ctx.sessions.get(seed.source.binding.sessionId);
    if (
      actualSession &&
      employee &&
      saved &&
      dockerEmployeeProviderSourceDigest(employee, { ...saved, ...actualSession.providerRecipeState() }) !==
        seed.source.providerSourceDigest
    )
      throw new PlanMoveError('The actual source permission or recipe changed', 409);
    if (
      !saved ||
      saved.owner !== record.owner ||
      !employee ||
      !same(employee.dockerBinding, seed.source.binding) ||
      !nativeThreadProfile(saved.mode ?? 'claude') ||
      dockerEmployeeProviderSourceDigest(employee, saved) !== seed.source.providerSourceDigest
    )
      throw new PlanMoveError('The stopped source recipe changed', 409);
    return structuredClone(saved);
  }
  async #snapshot(record: Readonly<PlanMoveRecord>, journal: PlanMoveDockerJournal) {
    journal.current();
    const seed = journal.read().seed;
    if (seed.moveId !== record.id) throw new PlanMoveError('The selected operation changed', 409);
    const account = await this.#d.plans.account(seed.target.accountId);
    journal.current();
    if (!account || account.provider !== seed.target.provider)
      throw new PlanMoveError('The selected account changed', 409);
    const snapshot = await DockerPlanAccountSnapshot.capture(this.#d.plans, account.id, () => journal.current());
    if (snapshot.descriptor.canonicalSnapshotDigest !== seed.target.accountSnapshotDigest) {
      snapshot.close();
      journal.current();
      throw new PlanMoveAccountSnapshotChanged();
    }
    return { account, snapshot };
  }
  #originalRow(record: Readonly<PlanMoveRecord>, journal: PlanMoveDockerJournal) {
    journal.current();
    const state = journal.read();
    if (
      record.id !== state.seed.moveId ||
      record.employeeId !== state.seed.source.record.employeeId ||
      record.owner !== state.seed.source.record.owner
    )
      throw new PlanMoveError('Original plan operation changed', 409);
    return state;
  }
  #retain(): void {
    if (!this.#registered) {
      this.#registered = true;
      this.#d.retain(this);
    }
  }
  #workFor(record: Readonly<PlanMoveRecord>, journal: PlanMoveDockerJournal) {
    const state = this.#originalRow(record, journal),
      key = record.id + ':' + journal.epoch;
    let work = this.#work.get(key);
    if (!work) {
      this.#retain();
      work = new DockerPlanMoveWork(
        {
          command: this.#command,
          deployment: this.#d.configuration.deployment,
          boxId: this.#d.boxId,
          helperImageId: this.#d.configuration.helperImageId,
          memoryHighHelperImageId: this.#d.configuration.memoryHighHelperImageId,
          poolRestoreHelperImageId: this.#d.configuration.poolRestoreHelperImageId,
          leafWriterHelperImageId: this.#d.configuration.leafWriterHelperImageId,
          previousLeafWriterHelperImageIds: this.#d.configuration.previousLeafWriterHelperImageIds,
          approvedPoolCpuMax: this.#d.approvedPoolCpuMax,
          target: {
            imageId: state.seed.target.workerImage.imageId,
            clientManifestDigest: state.seed.target.workerImage.clientManifestDigest,
            sourceImageIds: this.#d.configuration.sourceImageIds,
            ...(this.#d.configuration.workerGpu ? { workerGpu: this.#d.configuration.workerGpu } : {}),
          },
          canonical: this.#d.store,
          moves: this.#d.moves,
          revisions: this.#d.revisions,
          repairs: this.#d.repairs,
          providerMode: state.seed.target.provider === 'anthropic' ? 'claude' : 'codex',
          gpu: this.#d.engine.gpu,
        },
        journal
      );
      this.#work.set(key, work);
    }
    return work;
  }
  #holder(record: Readonly<PlanMoveRecord>, journal: PlanMoveDockerJournal) {
    const key = record.id + ':' + journal.epoch;
    let holder = this.#holders.get(key);
    if (!holder) {
      this.#retain();
      holder = new DockerPlanSourceHolder(this.#command, this.#d.boxId, this.#source, (row, current) =>
        this.#d.engine.planReplacementHome(row, current, 'stopped',
          same(row, journal.read().seed.source.record) ? this.#retainedStorage(journal) : undefined)
      );
      this.#holders.set(key, holder);
    }
    return holder;
  }
  #retainedStorage(journal: PlanMoveDockerJournal) {
    if (!this.#d.recoveryHelper) return;
    const key = journal.moveId;
    const retained = this.#sourceStorage.get(key) ?? { helper: this.#d.recoveryHelper };
    this.#sourceStorage.set(key, retained);
    return retained;
  }
  async #closed(record: Readonly<PlanMoveRecord>, row: DockerEmployeeContinuationRecord, journal: PlanMoveDockerJournal): Promise<void> {
    const binding = this.#binding(row),
      proof = await this.#source.capture(row, binding, () => journal.current(), true);
    journal.current();
    if (proof.observation(row, binding).kind !== 'stopped')
      throw new PlanMoveError('The retained account generation is not closed', 409);
    const actualRow = journal.read().seed.source.record;
    const retained = same(row, actualRow) ? this.#retainedStorage(journal) : undefined;
    const work = journal.read().work;
    if (retained && !retained.observed && work?.destination) {
      // A resumed move may have lost the source's live observation. Only its
      // own verified target can supply fresh facts for the independent bind check.
      const target = await this.#workFor(record, journal).engine
        .observePlanReplacementWork(work, () => journal.current());
      journal.current();
      if (target?.state === 'running') {
        retained.observed = await probeDockerEmployeeStorage(this.#command, target.original.containerId);
        journal.current();
      }
    }
    const home = await this.#d.engine.planReplacementHome(row, () => journal.current(), 'stopped', retained);
    journal.current();
    const actual = await this.#d.engine.planReplacementHome(actualRow, () => journal.current(), 'stopped', retained);
    journal.current();
    if (!same(home, actual)) throw new PlanMoveError('The retained account HOME changed', 409);
  }
  #binding(row: DockerEmployeeContinuationRecord): DockerEmployeeBinding {
    const wire = nativeOffice().officePlanMoveBinding(JSON.stringify(row));
    if (!wire) throw new PlanMoveError('Original target is unavailable', 409);
    return Binding.parse(JSON.parse(wire));
  }
  async #retained(record: Readonly<PlanMoveRecord>, journal: PlanMoveDockerJournal) {
    const selected = journal.read().seed.target.accountSource;
    if (selected.kind !== 'retained-generation') return;
    const historical = await this.#d.moves.dockerRecord(selected.moveId);
    journal.current();
    const row = historical.dockerReplacement?.work;
    if (
      !row ||
      row.version !== 3 ||
      row.employeeId !== record.employeeId ||
      row.owner !== record.owner ||
      row.request.operationId !== selected.operationId ||
      row.destination?.containerId !== selected.containerId ||
      row.planReplacement.account.projectionDigest !== selected.projectionDigest
    )
      throw new PlanMoveError('The retained account lineage changed', 409);
    const published = Published.parse(row);
    if (published.version !== 3) throw new PlanMoveError('The retained generation is unavailable', 409);
    await this.#closed(record, published, journal);
    const initial = await this.#d.engine.planReplacementOriginal(published, () => journal.current());
    journal.current();
    return { row: published, initial };
  }
  async #context(
    record: Readonly<PlanMoveRecord>,
    journal: PlanMoveDockerJournal,
    source: SessionState,
    holder: DockerPlanSourceHolder
  ): Promise<{
    context: DockerPlanSourceContext;
    contextSource?: string;
    candidateSnapshot?: DockerPlanAccountSnapshot;
  }> {
    const { seed, material } = journal.read(),
      sameProvider = accountReplacementProfile(source.mode)?.provider === seed.target.provider,
      fresh = { context: { source: { kind: 'none' as const }, roles: [], conversation: null } };
    if (!sameProvider) {
      await holder.open(record, journal);
      return fresh;
    }
    const candidate = await this.#candidate(record, journal, source);
    try {
      // A forced move that already started fresh stays fresh: its material is on record.
      if (material?.context.source.kind === 'none') {
        await holder.open(record, journal, candidate);
        return { ...fresh, candidateSnapshot: candidate?.snapshot };
      }
      try {
        const carried = await this.#carried(record, journal, source, holder, candidate);
        return { ...carried, candidateSnapshot: candidate?.snapshot };
      } catch (error) {
        if (!seed.forceBusy || material || !conversationUnreadable(error)) throw error;
        // The owner forced this move: it goes through without the old conversation, which stays where it is. The
        // holder is opened (again) first, so the home and the stopped source are proven all the same.
        journal.current();
        await holder.open(record, journal, candidate);
        console.warn(
          `[plans] forced move ${record.id}: the conversation could not be carried over ` +
            `(${(error as Error).message}); it starts fresh and the history is kept`
        );
        return { ...fresh, candidateSnapshot: candidate?.snapshot };
      }
    } catch (error) {
      candidate?.snapshot.close();
      throw error;
    }
  }
  async #carried(
    record: Readonly<PlanMoveRecord>,
    journal: PlanMoveDockerJournal,
    source: SessionState,
    holder: DockerPlanSourceHolder,
    candidate: DockerPlanSourceCandidate | undefined
  ): Promise<{ context: DockerPlanSourceContext; contextSource?: string }> {
    const seed = journal.read().seed,
      nativeId = nativeThreadProfile(source.mode ?? 'claude')?.read(source);
    if (!nativeId) throw new PlanMoveError(NO_CONVERSATION, 409);
    const relative = await this.#configRelative(record, journal);
    if (relative) await this.#narrowHistory(record, journal, relative);
    await holder.open(record, journal, candidate);
    if (seed.source.record.version === 3) {
      const initial = await this.#d.engine.planReplacementOriginal(seed.source.record, () => journal.current());
      journal.current();
      return holder.context(record, journal, { kind: 'generation', row: seed.source.record, initial, nativeId });
    }
    // A provider folder inside the home is read through the home, also when a bind (a sign-in seat) shows it to
    // the laptop elsewhere. Only a folder outside the home is an external account intake.
    const result = await holder.context(
      record,
      journal,
      relative
        ? { kind: 'legacy', provider: seed.target.provider, nativeId, relative }
        : { kind: candidate ? 'account' : 'legacy', provider: seed.target.provider, nativeId }
    );
    journal.current();
    const actual = this.#d.ctx.store.getSession(source.id);
    if (!actual || nativeThreadProfile(actual.mode ?? 'claude')?.read(actual) !== nativeId)
      throw new PlanMoveError('The stopped source conversation changed during its read', 409);
    return result;
  }
  /** The stopped source's provider folder as a path inside the employee's home, or undefined when it lies outside
   * the home (`dockerPlanSourceConfigRelative`). It is read from the laptop's own environment and mounts. */
  async #configRelative(record: Readonly<PlanMoveRecord>, journal: PlanMoveDockerJournal) {
    const seed = this.#originalRow(record, journal).seed,
      provider = seed.target.provider,
      key = provider === 'anthropic' ? 'CLAUDE_CONFIG_DIR' : 'CODEX_HOME';
    const text = await this.#command.run(['container', 'inspect', seed.source.binding.containerId]);
    journal.current();
    const raw = z.array(DockerEmployeeInspect).length(1).parse(JSON.parse(text))[0]!,
      entries = raw.Config.Env.filter((e) => e.startsWith(key + '='));
    if (entries.length > 1) throw new PlanMoveError('The source account projection is ambiguous', 409);
    const path = dockerPlanSourceConfigPath(
      provider,
      entries[0]?.slice(key.length + 1),
      raw.Mounts,
      record.fromAccount
    );
    return dockerPlanSourceConfigRelative(path, raw.Mounts, seed.source.record.destination!.home.source);
  }
  /** Makes the stopped source's history readable under the read's custody (`DOCKER_PLAN_HISTORY_NARROW_PROGRAM`).
   * It runs only while the source is stopped and before any target work exists. It only takes write access away
   * from others, so an attempt whose outcome was lost is settled by running it again.
   *
   * A move resumed after its target work was recorded has done this already: the work is recorded only after the
   * history was read, which needs it prepared. The source has stayed stopped since, so it is not run again. (It
   * used to refuse here, and a resumed move was refused at every retry: Burt, 2026-12-06.) */
  async #narrowHistory(record: Readonly<PlanMoveRecord>, journal: PlanMoveDockerJournal, relative: string[]) {
    const state = journal.read(),
      seed = state.seed,
      current = () => journal.current();
    if (state.sourceStop?.phase !== 'closed')
      throw new PlanMoveError('The source history is prepared only while the source is stopped', 409);
    if (state.work || state.paidDispatch) return;
    const home = await this.#d.engine.planReplacementHome(
      seed.source.record,
      current,
      'stopped',
      this.#retainedStorage(journal)
    );
    current();
    const receipt = await narrowDockerPlanSourceHistory(
      this.#command,
      dockerPlanHistoryNarrowName(this.#d.boxId, record.id),
      {
        imageId: seed.target.workerImage.imageId,
        user: home.user,
        homeSource: home.source,
        relative,
        provider: seed.target.provider,
      },
      current
    );
    if (receipt.home.dev !== home.dev || receipt.home.ino !== home.ino)
      throw new PlanMoveError('The source home changed while its history was prepared', 409);
  }
  async #candidate(record: Readonly<PlanMoveRecord>, journal: PlanMoveDockerJournal, source: SessionState) {
    const seed = this.#originalRow(record, journal).seed;
    if (seed.source.record.version === 3 || accountReplacementProfile(source.mode)?.provider !== seed.target.provider)
      return;
    const account = await this.#sourceAccount(source, () => journal.current());
    const text = await this.#command.run(['container', 'inspect', seed.source.binding.containerId]);
    journal.current();
    const raw = z.array(DockerEmployeeInspect).length(1).parse(JSON.parse(text))[0]!,
      key = account.provider === 'anthropic' ? 'CLAUDE_CONFIG_DIR' : 'CODEX_HOME',
      entries = raw.Config.Env.filter((e) => e.startsWith(key + '='));
    if (entries.length > 1) throw new PlanMoveError('The source account projection is ambiguous', 409);
    const path = dockerPlanSourceConfigPath(
      account.provider,
      entries[0]?.slice(key.length + 1),
      raw.Mounts,
      account.id
    );
    const external =
      raw.Mounts.some(
        (m) =>
          m.Type === 'bind' &&
          m.Destination !== '/home/agent' &&
          (path === m.Destination || path.startsWith(m.Destination + '/'))
      ) || !path.startsWith('/home/agent/');
    if (!external) return;
    const snapshot = await DockerPlanAccountSnapshot.capture(this.#d.plans, account.id, () => journal.current());
    return { account, snapshot };
  }
  async #compose(
    record: Readonly<PlanMoveRecord>,
    journal: PlanMoveDockerJournal,
    source: SessionState,
    account: PlanAccount,
    authDigest: string,
    context: import('./docker-plan-source-data.js').DockerPlanSourceContext
  ) {
    const state = journal.read(),
      seed = state.seed,
      selection = {
        operationId: seed.target.operationId,
        sessionId: seed.target.sessionId,
        provider: seed.target.provider,
        accountId: seed.target.accountId,
        context,
      },
      material = dockerPlanMaterial(selection, authDigest);
    const input: PlanMoveInput = {
      id: record.id,
      employeeId: record.employeeId,
      sessionId: record.oldSession,
      fromAccount: record.fromAccount,
      toAccount: record.toAccount,
      model: seed.target.model,
      forceBusy: seed.forceBusy,
      handoff: seed.handoff,
    };
    const employee = this.#d.company.store.snapshot().employees.find((e) => e.id === record.employeeId);
    if (!employee || !same(employee.dockerBinding, seed.source.binding))
      throw new PlanMoveError('The original employee binding changed', 409);
    const policy = await this.#policy({ employee, saved: source }, () => journal.current());
    journal.current();
    const target = dockerPlanMoveTargetRecipe(
      source,
      account,
      input,
      { sessionId: seed.target.sessionId, owner: record.owner, at: record.at, expectedTemplateDigest: seed.target.templateDigest },
      policy,
      { kind: 'resolved', nativeId: context.conversation?.nativeId ?? null }
    );
    journal.current();
    const startsFresh = seed.forceBusy && context.source.kind === 'none';
    if (accountReplacementProfile(source.mode)?.provider === seed.target.provider && !startsFresh) {
      const actual = this.#d.ctx.store.getSession(source.id);
      if (!actual || nativeThreadProfile(actual.mode ?? 'claude')?.read(actual) !== context.conversation?.nativeId)
        throw new PlanMoveError('The stopped source conversation changed', 409);
    }
    const targetEmployee = {
        ...employee,
        sessionId: seed.target.sessionId,
        sessionGeneration: seed.target.sessionGeneration,
        runtimeRecipe: target.recipe,
      ...(seed.returnToOffice ? { onVacation: false, desiredRunning: true } : {}),
      },
      resourcePolicy = this.#d.store.newOperationPolicy(record.employeeId),
      raw = z
        .array(DockerEmployeeInspect)
        .length(1)
        .parse(JSON.parse(await this.#command.run(['container', 'inspect', seed.source.binding.containerId])))[0]!;
    journal.current();
    if (!dockerReplacementKeepsLimits(resourcePolicy, seed.source.record.policy))
      throw new PlanMoveError(
        'Plan moves cannot change shared pool or resource limits other than memory and CPU set',
        409
      );
    const ephemeral = ephemeralRetainedProjection(raw, seed.source.record.destination!);
    const networkIds = await this.#d.engine.planReplacementNetworkIds(seed.source.record, () => journal.current());
    journal.current();
    const row = WorkRecord.parse({
      version: 3,
      purpose: 'docker-employee-plan-replacement-v3',
      employeeId: record.employeeId,
      ...(record.owner === undefined ? {} : { owner: record.owner }),
      request: {
        operationId: seed.target.operationId,
        sessionId: seed.target.sessionId,
        sessionGeneration: seed.target.sessionGeneration,
        containerId: seed.source.binding.containerId,
        imageId: seed.source.binding.imageId,
        expectedPolicyDigest: dockerContinuationDigest(resourcePolicy),
        expectedDestinationImageId: seed.target.workerImage.imageId,
        enterOffice: false,
      },
      sourceDigest: dockerEmployeeSourceDigest(targetEmployee, target.saved),
      providerSourceDigest: dockerEmployeeProviderSourceDigest(targetEmployee, target.saved),
      original: seed.source.record.destination,
      workerImage: seed.target.workerImage,
      policy: resourcePolicy,
      credentialId: seed.target.credentialId,
      phase: 'staged',
      planReplacement: {
        version: 1,
        purpose: 'docker-plan-replacement-provenance-v1',
        ...(seed.target.runtimeNamespace ? { runtimeNamespace: seed.target.runtimeNamespace } : {}),
        moveId: record.id,
        source: {
          binding: seed.source.binding,
          continuationDigest: dockerContinuationDigest(seed.source.record),
          providerSourceDigest: seed.source.providerSourceDigest,
          ...(ephemeral && ephemeral.layout !== 'employees' ? { ephemeralSessionId: ephemeral.identity } : {}),
          networkIds,
        },
        account: {
          id: account.id,
          provider: account.provider,
          projectionDigest: material.projectionDigest,
          contextDigest: material.contextInputDigest,
        },
      },
    });
    return { row, saved: target.saved, recipe: target.recipe, selection };
  }
  #sameWork(before: WorkRecord, next: WorkRecord): boolean {
    const fixed = ({
      phase: _phase,
      tasks: _tasks,
      pool: _pool,
      destination: _destination,
      ephemeralRestoration: _ephemeral,
      ...rest
    }: WorkRecord) => rest;
    return same(fixed(before), fixed(next));
  }
  async start(record: Readonly<PlanMoveRecord>, journal: PlanMoveDockerJournal): Promise<void> {
    journal.current();
    requireCanonicalAccountSource(journal.read());
    let state = this.#originalRow(record, journal);
    if (state.paidDispatch)
      throw new PlanMoveError('The original paid dispatch is issued; inspect without replay', 409);
    if (state.sourceStop?.phase !== 'closed') throw new PlanMoveError('The original source is not closed', 409);
    const source = this.#sourceSaved(record, journal),
      target = await this.#snapshot(record, journal),
      holder = this.#holder(record, journal);
    let candidateSnapshot: DockerPlanAccountSnapshot | undefined;
    try {
      if (state.work?.phase === 'identity-ready' && state.sourceReader?.phase === 'closed') {
        if (!state.material) throw new PlanMoveError('The original resolved material is unavailable', 409);
        const candidate = await this.#candidate(record, journal, source);
        candidateSnapshot = candidate?.snapshot;
        await holder.inspect(record, journal, candidate);
        journal.current();
        const composed = await this.#compose(
          record,
          journal,
          source,
          target.account,
          state.material.authDigest,
          state.material.context
        );
        journal.current();
        if (!this.#sameWork(state.work, composed.row)) throw new PlanMoveError('The held target material changed', 409);
        const transaction = this.#workFor(record, journal);
        await transaction.prepareNative();
        journal.current();
        await this.#installTargetIdentity(journal, transaction);
        await this.#dispatch(record, journal, composed, transaction);
        return;
      }
      const selected = await this.#context(record, journal, source, holder);
      candidateSnapshot = selected.candidateSnapshot;
      const retained = await this.#retained(record, journal),
        auth = retained ? (await holder.auth(record, journal, retained)).auth : target.snapshot.authText();
      journal.current();
      target.snapshot.require();
      const authDigest = dockerPlanAuthDigest(auth),
        composed = await this.#compose(record, journal, source, target.account, authDigest, selected.context);
      journal.current();
      state = journal.read();
      if (state.work) {
        if (
          !state.material ||
          !this.#sameWork(state.work, composed.row) ||
          !same(state.material, { context: selected.context, authDigest })
        )
          throw new PlanMoveError('The held target material changed', 409);
      } else
        await journal.publish(state, {
          ...state,
          material: { context: selected.context, authDigest },
          work: composed.row,
        });
      const transaction = this.#workFor(record, journal);
      await transaction.prepareNative();
      journal.current();
      await this.#installTargetIdentity(journal, transaction, {
        selection: composed.selection,
        auth,
        contextSource: selected.contextSource,
        closeReader: () => holder.close(record, journal),
      });
      await this.#dispatch(record, journal, composed, transaction);
    } finally {
      candidateSnapshot?.close();
      target.snapshot.close();
    }
  }

  async #installTargetIdentity(
    journal: PlanMoveDockerJournal, transaction: DockerPlanMoveWork, material?: TargetIdentityMaterial
  ): Promise<void> {
    const current = () => journal.current(), engine = transaction.engine;
    let exactPayload: string | undefined;
    const payload = (row: WorkRecord) => exactPayload ??= this.#targetIdentityPayload(row, current, material);
    await runTargetFlow<NativePlanTargetIdentityStep>(nativeOffice().officeInstallPlanTargetIdentity, journal, async (step) => {
      if (step.action === 'write-cursor') return writeTargetCursor(journal, step);
      const row = transaction.row();
      const observed = await this.#targetIdentityEffect(step.effect, row, engine, current, material, payload);
      journal.current();
      return { kind: 'provisioned', cursor: JSON.stringify(journal.read()), observed: JSON.stringify(observed) };
    });
  }

  async #targetIdentityEffect(
    effect: NativePlanIdentityEffect,
    row: WorkRecord,
    engine: DockerEmployeeEngine,
    current: () => void,
    material: TargetIdentityMaterial | undefined,
    payload: (row: WorkRecord) => string
  ): Promise<unknown> {
    switch (effect) {
      case 'install': return engine.installPlanReplacement(row, payload(row), material?.contextSource, current);
      case 'read-prepared': return engine.observePlanReplacementInstallation(row, payload(row), material?.contextSource, current);
      case 'read-retained': return engine.initialPlanReplacementInstallation(row, current);
      case 'check-account': return this.#accountProbe(row, current);
      case 'close-reader':
        if (!material) throw new PlanMoveError('The original source reader is unavailable', 409);
        return material.closeReader();
    }
  }

  #targetIdentityPayload(row: WorkRecord, current: () => void, material?: TargetIdentityMaterial): string {
    if (!row.destination || !material) throw new PlanMoveError('The original target install is unavailable', 409);
    const token = this.#d.authentication.issue({
      employeeId: row.employeeId,
      owner: row.owner,
      sessionId: row.request.sessionId,
      sessionGeneration: row.request.sessionGeneration,
      containerId: row.destination.containerId,
      credentialId: row.credentialId,
    }, () => {
      current();
      return true;
    });
    return dockerPlanPayload(material.selection, row.destination.containerId, material.auth, token);
  }

  async #dispatch(
    record: Readonly<PlanMoveRecord>,
    journal: PlanMoveDockerJournal,
    composed: { saved: SessionState; recipe: RuntimeRecipe },
    transaction: DockerPlanMoveWork
  ): Promise<void> {
    journal.current();
    const row = transaction.row();
    await runTargetFlow<NativePlanTargetDispatchStep>(nativeOffice().officeDispatchPlanTarget, journal, async (step) => {
      switch (step.action) {
        case 'observe': {
          const target = await transaction.engine.observePlanReplacementWork(row, () => journal.current());
          journal.current();
          return { kind: 'observation', wire: JSON.stringify(target) };
        }
        case 'write-cursor':
          return writeTargetCursor(journal, step);
        case 'validate-company':
          this.#validateTargetPublication(journal, composed.saved, composed.recipe);
          return { kind: 'acknowledged' };
        case 'commit-session':
          await this.#saveTargetSession(journal, composed.saved);
          return { kind: 'acknowledged' };
        case 'replace-rooms':
          await this.#replaceTargetRooms(record, journal, composed.saved.id);
          return { kind: 'acknowledged' };
        case 'commit-company':
          await this.#saveTargetCompany(journal, composed.recipe);
          return { kind: 'acknowledged' };
        case 'launch':
          await this.#launchIssued(record, journal, row, transaction, publishedWork(JSON.parse(step.work)));
          return { kind: 'acknowledged' };
      }
    });
  }

  async #launchIssued(
    record: Readonly<PlanMoveRecord>,
    journal: PlanMoveDockerJournal,
    row: WorkRecord,
    transaction: DockerPlanMoveWork,
    published: WorkRecord
  ): Promise<void> {
    const binding = this.#binding(published);
    const material = journal.read().material;
    const freshClaudeConversation = published.planReplacement.account.provider === 'anthropic' &&
      material?.context.conversation === null ? binding.operationId : undefined;
    const current = this.#targetCurrent(record, journal),
      admission = new NativePlanDispatch(published, binding, () => {
        if (journal.publication === 'failed') throw new PlanMoveError('The target publication failed', 409);
        if (journal.publication === 'admitting') {
          journal.current();
          transaction.engine.assertPreparationCurrent(row);
        }
        current();
      }, freshClaudeConversation);
    await this.#d.provider.launchPlanReplacement(admission, published, binding, () =>
      admission.require(published, binding)
    );
    journal.current();
  }
  async #accountProbe(row: WorkRecord, current: () => void): Promise<void> {
    current();
    if (!row.destination) throw new PlanMoveError('The selected account target is unavailable', 409);
    const provider = row.planReplacement.account.provider;
    const native = nativeOffice();
    let text: string;
    try {
      text = await this.#command.run(
        native.officePlanAccountStatusArguments(JSON.stringify({
          clientManifestDigest: row.workerImage.clientManifestDigest,
          operationId: row.request.operationId,
          projectionDigest: row.planReplacement.account.projectionDigest,
          provider,
          containerId: row.destination.containerId,
        }))
      );
    } catch {
      current();
      throw new PlanMoveError('The target account status is unconfirmed', 409);
    }
    current();
    if (!native.officeVerifyPlanAccountStatus(text, provider))
      throw new PlanMoveError('The selected account is not authenticated', 409);
  }
  async #canonicalAccount(journal: PlanMoveDockerJournal, current: () => void): Promise<void> {
    journal.current();
    const state = journal.read();
    requireCanonicalAccountSource(state);
    if (!state.material) throw new PlanMoveError('The installed canonical account digest is unavailable', 409);
    const row = publishedWork(state.work);
    const check = () => {
      journal.current();
      current();
    };
    try {
      await this.#d.engine.verifyPlanReplacementCanonicalAccount(row, state.material.authDigest, check);
    } catch (cause) {
      check();
      if (!await this.#recoverPublishedPlanView(row, journal, check)) throw cause;
    }
    journal.current();
    current();
  }
  async #recoverPublishedPlanView(row: WorkRecord, journal: PlanMoveDockerJournal, current: () => void) {
    const state = journal.read();
    if (!this.#d.recoverPublishedPlanView || state.sourceStop?.phase !== 'closed' ||
        !state.paidDispatch || state.companyPublication?.phase !== 'published' || !state.material)
      return undefined;
    current();
    return this.#d.recoverPublishedPlanView(publishedWork(row), state.material.authDigest, current);
  }
  async #publishedPlanView(row: WorkRecord, journal: PlanMoveDockerJournal, current: () => void) {
    try {
      return await this.#d.engine.captureProviderView(row, current);
    } catch (cause) {
      current();
      const recovered = await this.#recoverPublishedPlanView(row, journal, current);
      if (!recovered) throw cause;
      return recovered;
    }
  }
  #targetCurrent(record: Readonly<PlanMoveRecord>, journal: PlanMoveDockerJournal): () => void {
    const captured = journal.read().work;
    if (!captured?.destination || !['provider-issued', 'ready'].includes(captured.phase))
      throw new PlanMoveError('The original target publication is unavailable', 409);
    return () => {
      this.#d.current();
      if (journal.publication === 'failed') throw new PlanMoveError('The original target publication failed', 409);
      const state = this.#d.company.store.snapshot(),
        employees = state.employees.filter((e) => e.id === record.employeeId),
        employee = employees[0],
        rows = state.dockerEmployeeContinuations?.filter((r) => r.employeeId === record.employeeId) ?? [],
        row = rows[0],
        saved = this.#d.ctx.store.getSession(captured.request.sessionId);
      if (
        employees.length !== 1 ||
        rows.length !== 1 ||
        !employee ||
        !row ||
        !saved ||
        employee.owner !== record.owner ||
        employee.bindingMigration ||
        employee.onVacation ||
        !employee.desiredRunning ||
        !same(employee.dockerBinding, this.#binding(captured)) ||
        !same({ ...row, phase: captured.phase }, captured) ||
        (captured.phase === 'ready' && row.phase !== 'ready') ||
        dockerProviderRuntimeRecipeDigest(employee.runtimeRecipe) !== journal.read().seed.target.templateDigest ||
        dockerEmployeeProviderSourceDigest(employee, saved) !== captured.providerSourceDigest
      )
        throw new PlanMoveError('The original target binding or recipe changed', 409);
    };
  }
  /** Description only, for a target read short of its composer: the provider start-up screen it shows, if the office
   * can name one. One read-only pane capture; it types nothing and is no readiness or authority evidence. */
  #waitingAt(record: Readonly<PlanMoveRecord>, session: Session): PlanMoveWaitingAt | undefined {
    const screen = session.startupScreen();
    if (!screen) return undefined;
    return { who: this.#newSessionName(record), ...screen };
  }
  /** Description only: the refusal for a target that is not at its composer, naming what it showed instead. An
   * agent read working on a turn, with no start-up screen named, is up, and the refusal says so. */
  #notAtComposer(record: Readonly<PlanMoveRecord>, session: Session): PlanMoveComposerNotReady {
    const waitingAt = this.#waitingAt(record, session);
    return waitingAt || !session.isWorking
      ? new PlanMoveComposerNotReady(waitingAt)
      : new PlanMoveComposerNotReady(undefined, this.#newSessionName(record));
  }
  #newSessionName(record: Readonly<PlanMoveRecord>): string {
    const name = this.#d.company.store.view().employees.find((e) => e.id === record.employeeId)?.name;
    return name ? `${name}'s new session` : 'The new session';
  }
  /**
   * The target's composer is ready to take the handoff. Claude drops its `(shift+tab to cycle)` hint, the
   * configured mark, from the footer while it runs a background shell (`⏵⏵ bypass permissions on · 1 shell`), so
   * an agent that left a build running in the background was never at a "verified composer". For Claude the strict
   * framed-composer shape the retired runtime already accepts (`claudeComposerIsReady`) is read from the pane
   * instead, with the same working and dialog fences. Reads only; types nothing.
   */
  #composerReady(session: Session, mark: string): boolean {
    if (recoveryComposerReady(session, mark)) return true;
    if (!planMoveComposerReadable(session.mode) || session.isWorking || session.paneDialog || !session.muxName)
      return false;
    const screen = this.#d.ctx.mux?.capturePaneText?.(session.muxName, undefined, { escapes: true });
    return planMoveComposerReady(session.mode, screen);
  }
  #validateTargetPublication(journal: PlanMoveDockerJournal, saved: SessionState, recipe: RuntimeRecipe): void {
    const publication = companyPublication(journal.read());
    publicationEffect(() => {
      publication.requireRecipe(JSON.stringify(recipe), nativeThreadProfile(recipe.mode)?.name);
      publication.requireSession(JSON.stringify(saved));
    });
  }

  async #saveTargetSession(journal: PlanMoveDockerJournal, saved: SessionState): Promise<void> {
    const issued = companyPublication(journal.read()), savedWire = JSON.stringify(saved);
    await this.#d.ctx.store.commitDockerPlanTarget(
      saved,
      (before) => publicationEffect(() => issued.projectSession(before, savedWire)),
      () => journal.current()
    );
  }

  async #replaceTargetRooms(
    record: Readonly<PlanMoveRecord>, journal: PlanMoveDockerJournal, targetSession: string
  ): Promise<void> {
    const state = journal.read();
    publicationEffect(() => companyPublication(state).requireSource(companyMoveWire(this.#d.company.store.view())));
    requireDockerPlanMoveRequesterCurrent(this.#requester, record, state);
    const by = record.owner ?? 'plan-move';
    await this.#d.chat.replaceSession(record.oldSession, targetSession, by, (room) => room.owner === record.owner);
  }

  async #saveTargetCompany(journal: PlanMoveDockerJournal, recipe: RuntimeRecipe): Promise<void> {
    const issued = companyPublication(journal.read()), recipeWire = JSON.stringify(recipe);
    const profile = nativeThreadProfile(recipe.mode)?.name;
    await this.#d.company.store.updatePlanMove(
      (company) => {
        journal.current();
        applyCompanyMove(company, publicationEffect(() => issued.publish(companyMoveWire(company), recipeWire, profile)));
      },
      () => journal.current()
    );
  }
  async verify(record: Readonly<PlanMoveRecord>, journal: PlanMoveDockerJournal): Promise<() => void> {
    journal.current();
    this.#views.delete(record.id);
    const row = publishedWork(journal.read().work);
    const current = this.#targetCurrent(record, journal);
    const checked = () => {
      journal.current();
      current();
    };
    const companyTarget = (): NativePlanTargetReply => ({
      kind: 'company-target', wire: JSON.stringify(this.#d.store.record(record.employeeId)),
    });
    let viewer: HeldTargetViewer | undefined;
    await runTargetFlow<NativePlanTargetVerifyStep>(nativeOffice().officeVerifyPlanTarget, journal, async (step) => {
      switch (step.action) {
        case 'read-company-target':
          return companyTarget();
        case 'check-account':
          await this.#accountProbe(row, checked);
          if (viewer) this.#requireTargetViewer(viewer, checked);
          break;
        case 'observe-original-viewer':
          await this.#observeOriginalViewer(row, checked);
          break;
        case 'observe-viewer':
          viewer = await this.#observeTargetViewer(row, journal, checked);
          break;
        case 'require-composer':
          this.#requireTargetComposer(record, this.#requireTargetViewer(viewer, checked).session);
          break;
        case 'commit-ready':
          await this.#publishReady(journal);
          journal.current();
          return companyTarget();
        case 'verify-canonical-account':
          await this.#canonicalAccount(journal, current);
          break;
        case 'renew-viewer':
          await this.#renewTargetViewer(journal, this.#requireTargetViewer(viewer, checked), checked);
          break;
        case 'write-cursor':
          return writeTargetCursor(journal, step);
      }
      return { kind: 'acknowledged' };
    });
    const verified = this.#requireTargetViewer(viewer, checked);
    this.#views.set(record.id, verified);
    return () => { this.#requireTargetViewer(verified, current); };
  }

  async #observeOriginalViewer(row: WorkRecord, current: () => void): Promise<void> {
    current();
    const view = await this.#d.engine.captureProviderView(row, current);
    const session = this.#d.ctx.sessions.get(row.request.sessionId);
    if (!session?.docker) throw new PlanMoveError('The published target viewer is unavailable', 409);
    this.#requireTargetViewer({ view, session }, current);
  }

  async #observeTargetViewer(
    row: WorkRecord, journal: PlanMoveDockerJournal, current: () => void
  ): Promise<HeldTargetViewer> {
    current();
    const view = await this.#publishedPlanView(row, journal, current);
    const session = this.#d.ctx.sessions.get(row.request.sessionId);
    if (!session?.docker) throw new PlanMoveError('The target application viewer is unavailable', 409);
    const held = this.#requireTargetViewer({ view, session }, current);
    if (!getCli(session.mode)?.capabilities.composerReadyMark)
      throw new PlanMoveError('The target provider has no protected composer', 409);
    return held;
  }

  #requireTargetComposer(record: Readonly<PlanMoveRecord>, session: Session): void {
    const mark = getCli(session.mode)?.capabilities.composerReadyMark;
    if (!mark) throw new PlanMoveError('The target provider has no protected composer', 409);
    if (nativeOffice().officeBoxedRecoveryPending(dirname(this.#d.company.store.file), session.id) ||
        !this.#composerReady(session, mark) || session.pid === null)
      throw this.#notAtComposer(record, session);
  }

  #requireTargetViewer(held: HeldTargetViewer | undefined, current: () => void): HeldTargetViewer {
    current();
    if (!held?.session.docker || this.#d.ctx.sessions.get(held.session.id) !== held.session)
      throw new PlanMoveError('The verified target viewer changed', 409);
    held.view.require(held.session.id, held.session.docker);
    return held;
  }

  async #renewTargetViewer(journal: PlanMoveDockerJournal, held: HeldTargetViewer, current: () => void): Promise<void> {
    const { session } = held;
    if (session.providerDispatchHoldKind === 'loaded-intent' && !session.dockerContinuationViewCurrent) {
      if (!this.#d.renewPublishedView) throw new PlanMoveError('The original published target reader cannot be renewed', 409);
      await this.#d.renewPublishedView(publishedWork(journal.read().work), session, () => {
        this.#requireTargetViewer(held, current);
      });
      this.#requireTargetViewer(held, current);
    }
  }
  async #publishReady(journal: PlanMoveDockerJournal): Promise<void> {
    const publication = companyPublication(journal.read());
    await this.#d.company.store.updatePlanMove(
      (company) => {
        journal.current();
        applyCompanyMove(company, publicationEffect(() => publication.ready(companyMoveWire(company))));
      },
      () => journal.current()
    );
  }
  async finalize(record: Readonly<PlanMoveRecord>, journal: PlanMoveDockerJournal): Promise<void> {
    journal.current();
    let input: TargetHandoffInput | undefined;
    await runTargetFlow<NativePlanTargetHandoffStep>(nativeOffice().officeFinalizePlanTarget, journal, async (step) => {
      switch (step.action) {
        case 'prepare-handoff':
          input = await this.#prepareTargetHandoff(record, journal);
          break;
        case 'submit-handoff':
          if (!input) throw new PlanMoveError('A fresh target view is required before handoff', 409);
          await submitRecoveryPrompt(input.session, JSON.parse(step.prompt), input.admission, undefined, { fromUser: true });
          journal.current();
          break;
        case 'write-cursor':
          return writeTargetCursor(journal, step);
      }
      return { kind: 'acknowledged' };
    });
  }

  async #prepareTargetHandoff(
    record: Readonly<PlanMoveRecord>, journal: PlanMoveDockerJournal
  ): Promise<TargetHandoffInput> {
    const held = this.#views.get(record.id);
    if (!held || !held.session.docker) throw new PlanMoveError('A fresh target view is required before handoff', 409);
    const current = this.#targetCurrent(record, journal);
    this.#requireTargetViewer(held, current);
    await this.#canonicalAccount(journal, current);
    this.#requireTargetViewer(held, current);
    const inputCurrent = () => {
      try {
        journal.current();
        this.#requireTargetViewer(held, current);
        return true;
      } catch { return false; }
    };
    const inputAdmission = Session.prototype.captureInputAdmission.call(held.session, inputCurrent),
      mark = getCli(held.session.mode)?.capabilities.composerReadyMark;
    if (!mark || held.session.pid === null || !held.session.muxName || !inputAdmission() || !this.#composerReady(held.session, mark) ||
        !Session.prototype.composerProvablyIdle.call(held.session))
      throw new PlanMoveComposerNotReady();
    return { session: held.session, admission: inputAdmission };
  }
  async inspectForContinuation(record: Readonly<PlanMoveRecord>, journal: PlanMoveDockerJournal): Promise<unknown> {
    journal.current();
    let state = journal.read();
    this.current(record, state);
    if (state.paidDispatch) {
      await this.verify(record, journal);
      return new NativeContinuation(this, state, () => journal.current(), true);
    }
    await this.prepare(record, journal);
    if (state.sourceStop?.phase === 'issued') {
      await this.stopSource(record, journal);
      journal.current();
      state = journal.read();
    }
    if (state.sourceStop?.phase === 'closed') await this.#closed(record, state.seed.source.record, journal);
    if (state.work) {
      await this.#workFor(record, journal).inspect();
      journal.current();
    }
    if (state.sourceReader) {
      const source = this.#sourceSaved(record, journal),
        candidate = await this.#candidate(record, journal, source);
      try {
        await this.#holder(record, journal).inspect(record, journal, candidate);
        journal.current();
      } finally {
        candidate?.snapshot.close();
      }
    }
    return new NativeContinuation(this, journal.read(), () => journal.current(), false);
  }
  /**
   * Before a held move is abandoned: the candidate laptop it created is stopped when nothing runs in it
   * (docker-plan-candidate-release.ts), so that closing the move never leaves a container in the shared pool that
   * no record names. It needs no requester and launches, installs and reads nothing of a plan: one labelled
   * container of this move's own journal is read and, when it is empty, stopped. Never the employee's recorded
   * laptop, never one in which an agent runs, never by force.
   */
  async releaseAbandonedCandidate(
    record: Readonly<PlanMoveRecord>,
    current: () => void
  ): Promise<DockerPlanCandidateRelease> {
    const admitted = () => {
      current();
      this.#d.current();
    };
    admitted();
    return releaseAbandonedPlanCandidate(
      {
        command: this.#command,
        engine: this.#d.engine,
        deployment: this.#d.configuration.deployment,
        boxId: this.#d.boxId,
        recorded: (employeeId) => this.#d.store.record(employeeId)?.destination?.containerId,
      },
      record,
      admitted
    );
  }
  /** Core calls only after its checked completed ACK. Failure affects local
   * cleanup status only; no business cursor/provider input is replayed. */
  async retireSource(record: Readonly<PlanMoveRecord>, journal: PlanMoveDockerJournal): Promise<void> {
    journal.current();
    if (record.phase !== 'completed' || journal.publication !== 'published' || !this.#d.ctx.retireDockerPlanSource)
      throw new PlanMoveError('Published source-view retirement is unavailable', 409);
    const state = journal.read(),
      row = publishedWork(state.work),
      current = this.#targetCurrent(record, journal),
      target = this.#d.ctx.sessions.get(row.request.sessionId),
      old = this.#d.ctx.sessions.get(record.oldSession);
    if (!target) throw new PlanMoveError('The genuine current target viewer is required', 409);
    const check = () => {
      journal.current();
      current();
      if (
        this.#d.ctx.sessions.get(target.id) !== target ||
        (this.#d.ctx.sessions.get(record.oldSession) !== old &&
          this.#d.ctx.sessions.get(record.oldSession) !== undefined)
      )
        throw new PlanMoveError('The retirement Session references changed', 409);
    };
    const source = await this.#source.capture(state.seed.source.record, state.seed.source.binding, check, true);
    check();
    const view = await this.#d.engine.captureProviderView(row, check);
    check();
    const proof = captureDockerPlanSourceRetirement(record, state, source, view, old, target, check);
    await this.#d.ctx.retireDockerPlanSource(proof);
    // The server deliberately removes the old slot. Only target/runtime/native
    // currency remains relevant after its acknowledged metadata retirement.
    journal.current();
    current();
    if (this.#d.ctx.sessions.get(target.id) !== target)
      throw new PlanMoveError('The completed target Session changed', 409);
  }
  requireContinuation(proof: unknown, state: Readonly<DockerPlanMoveJournalState>): void {
    if (!(proof instanceof NativeContinuation))
      throw new PlanMoveError('A genuine original transaction inspection is required', 409);
    NativeContinuation.prototype.require.call(proof, this, state);
  }
}
/** Initial decision is captured while its short HTTP proof is current. The
 * journal/requester/native checks own every later wait; no stale decision grants
 * another choice or bypasses fresh permissions. */
class NativeCooperation {
  readonly #scope: ReturnType<typeof requireDockerPlanDecisionScope>;
  constructor(scope: ReturnType<typeof requireDockerPlanDecisionScope>) {
    this.#scope = Object.freeze({ ...scope });
    Object.freeze(this);
  }
  scope() {
    return this.#scope;
  }
}
Object.freeze(NativeCooperation.prototype);
class NativePlanDispatch {
  readonly #row: DockerEmployeeContinuationRecord;
  readonly #binding: DockerEmployeeBinding;
  readonly #current: () => void;
  readonly #freshClaudeConversation?: string;
  constructor(row: DockerEmployeeContinuationRecord, binding: DockerEmployeeBinding, current: () => void, freshClaudeConversation?: string) {
    this.#row = structuredClone(row);
    this.#binding = structuredClone(binding);
    this.#current = current;
    this.#freshClaudeConversation = freshClaudeConversation;
    Object.freeze(this);
  }
  require(row: DockerEmployeeContinuationRecord, binding: DockerEmployeeBinding): string | undefined {
    this.#current();
    if (!same(row, this.#row) || !same(binding, this.#binding))
      throw new PlanMoveError('The original paid target changed', 409);
    this.#current();
    return this.#freshClaudeConversation;
  }
}
export function requireDockerPlanPaidDispatch(
  proof: unknown,
  row: DockerEmployeeContinuationRecord,
  binding: DockerEmployeeBinding
): string | undefined {
  if (!(proof instanceof NativePlanDispatch))
    throw new PlanMoveError('The original native paid-dispatch actor is required', 409);
  return NativePlanDispatch.prototype.require.call(proof, row, binding);
}
class NativeContinuation {
  readonly #at = performance.now();
  readonly #actor: DockerPlanMoveActor;
  readonly #digest: string;
  readonly #current: () => void;
  readonly #paid: boolean;
  constructor(
    actor: DockerPlanMoveActor,
    state: Readonly<DockerPlanMoveJournalState>,
    current: () => void,
    paid: boolean
  ) {
    this.#actor = actor;
    this.#digest = dockerContinuationDigest(state);
    this.#current = current;
    this.#paid = paid;
    Object.freeze(this);
  }
  require(actor: DockerPlanMoveActor, state: Readonly<DockerPlanMoveJournalState>): void {
    this.#current();
    if (
      this.#paid ||
      state.paidDispatch ||
      actor !== this.#actor ||
      !nativeOffice().officePlanEvidenceFresh(this.#at, performance.now()) ||
      dockerContinuationDigest(state) !== this.#digest
    )
      throw new PlanMoveError('The original pre-paid inspection changed', 409);
  }
}
Object.freeze(NativePlanDispatch.prototype);
Object.freeze(NativeContinuation.prototype);
Object.freeze(DockerPlanMoveActor.prototype);
