import { setTimeout as delay } from 'node:timers/promises';
import { CompanyService } from './company-service.js';
import type { PlanService } from './plan-accounts.js';
import type { ChatroomService } from './chatroom-service.js';
import type { SessionPort } from './web/ports/session-port.js';
import type { TerminalMultiplexer } from './mux-interface.js';
import {
  PlanMoveError,
  PlanMoveUnconfirmed,
  PlanMoveComposerNotReady,
  type PlanMoveExecutor,
  type PlanMoveInput,
  type PlanMoveRecord,
  type PlanMoveWaitingAt,
} from './plan-move.js';
import { describeStartupScreen, nameProviderScreen, startupScreenStatus } from './session-first-run-screens.js';
import { planMoveHarness, planMoveLaunch, runtimeRefreshDigest } from './plan-move-launch.js';
import { composerReadyMark } from './cli-agent.js';
import { claudeComposerIsReady } from './plan-move-composer.js';
import { accountReplacementProfile, accountReplacementRefusal } from './utils/account-replacement-profile.js';
import { fullAccessAlertRoom } from './full-access-default.js';
import { capturePlanProcesses, survivingPlanProcesses } from './plan-move-processes.js';
import { submitRecoveryPrompt } from './company-recovery-prompt.js';
import { assertResourceOperation, type ResourceOwnerBinding } from './resource-owner-authority.js';
import type { PlanMoveDockerActor } from './plan-move-docker.js';
import type { DockerPlanMoveRequesterTarget } from './docker-plan-move-requester.js';
import { dockerPlanMoveExecutor } from './plan-move-docker-executor.js';

/** Fixed server-private resource actor. Request references and launchKey are not
 * authorization: each method must check the durable owner/capacity/profile claim.
 * reserve must durably preselect the SID and install a launch fence BEFORE making
 * metadata visible. It must not change host config, stop or launch a laptop.
 * start must enforce that same fence through actual broker admission/creation;
 * public session creation/interactive endpoints are not a resource fallback.
 * An unavailable/uncertain provider must refuse and preserve its operation claim.
 */
export interface PlanMoveResourceRuntime {
  readonly ownerAuthority?: ResourceOwnerBinding;
  reserve(
    input: Readonly<PlanMoveInput>,
    owner: string | undefined,
    launch: Readonly<ReturnType<typeof planMoveLaunch>>
  ): Promise<{ sessionId: string; launchKey: object }>;
  prepare(launchKey: object, record: Readonly<PlanMoveRecord>): Promise<void>;
  /** Concrete native providers must stop the exact claimed old incarnation.
   * An omitted legacy adapter remains representable, but cannot stop a source
   * through an ordinary Session cleanup fallback. */
  stopSource?(launchKey: object, record: Readonly<PlanMoveRecord>): Promise<void>;
  start(launchKey: object, record: Readonly<PlanMoveRecord>): Promise<void>;
  verify(launchKey: object, record: Readonly<PlanMoveRecord>): Promise<() => unknown>;
  finalize?(launchKey: object, record: Readonly<PlanMoveRecord>): Promise<void>;
}

export interface PlanMoveRuntime {
  company: Pick<CompanyService, 'view' | 'rebind'>;
  plans: Pick<PlanService, 'allocations' | 'account'>;
  chat: Pick<ChatroomService, 'rooms' | 'post' | 'auditEntry'> & {
    delivery?: Pick<ChatroomService['delivery'], 'pauseForMigration'>;
  };
  sessions: SessionPort['sessions'];
  mux: Pick<TerminalMultiplexer, 'getSession' | 'isPaneDead'> & Partial<Pick<TerminalMultiplexer, 'capturePaneText'>>;
  cleanup: SessionPort['cleanupSession'];
  authorized(): boolean;
  actor?: string;
  request(method: 'GET' | 'POST', url: string, payload?: unknown): Promise<unknown>;
  /** Installer-owned dependency, never populated from route JSON/parent headers. */
  resourceReplacement?: PlanMoveResourceRuntime;
  dockerReplacement?: PlanMoveDockerActor;
  verifyBoxedLegacyTarget?(record: Readonly<PlanMoveRecord>, current: () => void): Promise<() => void>;
  dockerRequester?: (target: DockerPlanMoveRequesterTarget) => unknown;
  dockerOriginalRequester?: (moveId: string) => Promise<unknown>;
  dockerDecision?: unknown;
  capture?: typeof capturePlanProcesses;
  survivors?: typeof survivingPlanProcesses;
  /** The executor's `beforeSourceStop` (plan-move.ts). Installer-owned, the same for every executor of the office. */
  sourceStopFence?: (record: Readonly<PlanMoveRecord>) => void;
}

/** Shared normal-API boundary. Recovery telemetry may only add a hold, never supply forward/cleanup authority. */
export function planMoveSessionResponse(status: number, body: unknown): unknown {
  const response =
    body && typeof body === 'object' && !Array.isArray(body) ? (body as Record<string, unknown>) : undefined;
  if (response?.recoveryRequired === true)
    throw new PlanMoveUnconfirmed(
      'The normal session operation requires recovery. Do not replay or clean up its candidate.'
    );
  if (status >= 400 || response?.success === false)
    throw new PlanMoveError(
      typeof response?.error === 'string' ? response.error : 'The normal session launch path refused the move',
      status >= 400 ? status : 409
    );
  return body;
}

/** Preserve the configured marker; add only the strict native composer shape. */
function nativeComposerReady(mode: string, text: string, mark: string): boolean {
  return (
    text.includes(mark) || accountReplacementProfile(mode)?.composerReadyFallback(text, claudeComposerIsReady) === true
  );
}

export function planMoveExecutor(runtime: PlanMoveRuntime, owner?: string): PlanMoveExecutor {
  const docker = dockerPlanMoveExecutor(runtime, owner);
  // Capture the fixed implementation once; later object mutation cannot replace
  // one method halfway through a resource operation.
  const supplied = runtime.resourceReplacement;
  const ownerAuthority = supplied?.ownerAuthority;
  const resources =
    supplied &&
    ['reserve', 'prepare', 'start', 'verify'].every(
      (key) => typeof supplied[key as keyof PlanMoveResourceRuntime] === 'function'
    )
      ? Object.freeze({
          reserve: supplied.reserve.bind(supplied),
          prepare: supplied.prepare.bind(supplied),
          stopSource: supplied.stopSource?.bind(supplied),
          start: supplied.start.bind(supplied),
          verify: supplied.verify.bind(supplied),
          finalize: supplied.finalize?.bind(supplied),
        })
      : undefined;
  const resourceCandidates = new Map<
    string,
    {
      launchKey: object;
      input: Readonly<PlanMoveInput>;
      candidate: ReturnType<PlanMoveRuntime['sessions']['get']>;
      prepared?: Readonly<PlanMoveRecord>;
      prepareRequested?: boolean;
      startRequested?: boolean;
      stopRequested?: boolean;
      started?: boolean;
      verified?: boolean;
    }
  >();
  const candidates = new Map<string, string>();
  const createdCandidates = new Set<string>();
  const releases: Array<() => void> = [];
  const refreshCandidates = new Map<string, { source: string; digest: string; account: string }>();
  const releaseDelivery = () => {
    releases.splice(0).forEach((release) => release());
  };
  const session = (id: string) => {
    const current = runtime.sessions.get(id);
    if (!current || current.owner !== owner) throw new PlanMoveError('The owned session is no longer available');
    return current;
  };
  const assertAuthorized = () => {
    if (!runtime.authorized()) throw new PlanMoveError('The owner sign-in expired; sign in and retry', 403);
  };
  const assertAlive = (id: string) => {
    const current = session(id);
    if (!current.pid || !current.muxName || runtime.mux.isPaneDead(current.muxName))
      throw new PlanMoveError('The candidate pane exited or never became ready');
    return current;
  };
  const binding = (employeeId: string) =>
    runtime.company.view(owner).employees.find((employee) => employee.id === employeeId)?.sessionId;
  /** Description only: the provider start-up screen a pane capture of a candidate short of its composer shows, if the
   * office can name one. It is read from a capture the caller already took; it is no readiness or authority evidence. */
  const waitingAt = (
    mode: string,
    text: unknown,
    employee: (row: { id: string; sessionId?: string }) => boolean
  ): PlanMoveWaitingAt | undefined => {
    if (typeof text !== 'string') return undefined;
    const reading = nameProviderScreen(text, { composerMark: composerReadyMark(mode) });
    if (!reading) return undefined;
    const name = runtime.company.view(owner).employees.find(employee)?.name;
    // This path reads the pane itself and does not ask the session whether its scan is still running.
    return { who: name ? `${name}'s new session` : 'The new session', ...startupScreenStatus(reading, false) };
  };
  const policy = (current: ReturnType<typeof session>) => ({
    claudeMode: current.claudeMode,
    allowedTools: current.allowedTools,
    niceConfig: current.niceConfig,
    envOverrides: current.getEnvOverridesForPersist?.(),
  });
  const checkRefreshCandidate = async (id: string) => {
    const expected = refreshCandidates.get(id);
    if (!expected) return;
    const account = await runtime.plans.account(expected.account);
    const state = session(id).toState();
    if (state.resumeSessionId || state.codexConfig?.resumeSessionId)
      throw new PlanMoveError('A refreshed replacement must start without provider resume linkage');
    if (!account || runtimeRefreshDigest(state, account, policy(session(id))) !== expected.digest)
      throw new PlanMoveError('The replacement would change the approved runtime settings');
  };

  const verifyRecoveryBinding = async (record: Readonly<PlanMoveRecord>, requireViewer: boolean) => {
    assertAuthorized();
    if (!record.newSession || record.sourceCleanupVerified !== true || record.sourceStopRequested !== true)
      throw new PlanMoveError('Source cleanup was not durably confirmed; inspect before recovery');
    const candidate = requireViewer ? assertAlive(record.newSession) : session(record.newSession);
    const candidateState = candidate.toState();
    const boxedProof = requireViewer && candidateState.docker?.continuation
      ? runtime.verifyBoxedLegacyTarget
      : undefined;
    if (candidateState.remote || (candidateState.docker && !boxedProof) || candidateState.customModel)
      throw new PlanMoveError(
        'Remote, container and custom-model runtimes cannot be adopted as moved subscription sessions'
      );
    const selected = () => {
      const state = candidate.toState(),
        env = candidate.getEnvOverridesForPersist?.() ?? {};
      return JSON.stringify([
        state.mode,
        state.workingDir,
        candidate.subscriptionProfile?.id,
        env.CODEX_HOME,
        env.CLAUDE_CONFIG_DIR,
        state.remote,
        state.docker,
        state.customModel,
      ]);
    };
    const selection = selected();
    const employee = runtime.company.view(owner).employees.find((row) => row.id === record.employeeId);
    const generation = employee?.sessionGeneration;
    const currentBinding = () => {
      assertAuthorized();
      const now = runtime.company.view(owner).employees.find((row) => row.id === record.employeeId);
      if (
        !now ||
        now.sessionId !== record.newSession ||
        now.sessionGeneration !== generation ||
        now.desiredRunning === false ||
        now.onVacation ||
        now.bindingMigration
      )
        throw new PlanMoveError('The employee binding or running intent changed during recovery');
      const old = runtime.sessions.get(record.oldSession);
      if (old && old.pid && old.muxName && !runtime.mux.isPaneDead(old.muxName))
        throw new PlanMoveError('The original source is still running; recovery will not stop it');
      if (runtime.sessions.get(record.newSession!) !== candidate || selected() !== selection)
        throw new PlanMoveError('The candidate runtime or account selection changed during recovery');
    };
    currentBinding();
    const account = await runtime.plans.account(record.toAccount);
    currentBinding();
    if (!account || candidate.mode !== planMoveHarness(account))
      throw new PlanMoveError('The candidate harness or destination plan changed');
    const allocations = await runtime.plans.allocations();
    currentBinding();
    if (!allocations.accounts.some((row) => row.id === record.toAccount && row.sessionIds.includes(record.newSession!)))
      throw new PlanMoveError('The candidate is not allocated to the recorded destination plan');
    if (boxedProof) {
      const requireNative = await boxedProof(record, currentBinding);
      const fence = () => {
        currentBinding();
        requireNative();
        currentBinding();
      };
      fence();
      return fence;
    }
    const mark = composerReadyMark(candidate.mode);
    const fence = () => {
      currentBinding();
      if (
        record.purpose === 'runtime-refresh' &&
        (candidate.toState().resumeSessionId ||
          candidate.toState().codexConfig?.resumeSessionId ||
          runtimeRefreshDigest(candidate.toState(), account, policy(candidate)) !== record.runtimeDigest)
      )
        throw new PlanMoveError('The approved refresh runtime changed during recovery');
      if (!requireViewer) return;
      assertAlive(record.newSession!);
      if (!mark || typeof runtime.mux.capturePaneText !== 'function')
        throw new PlanMoveError('This runtime does not support verified composer observation');
      if (candidate.isWorking) throw new PlanMoveComposerNotReady();
      const text = runtime.mux.capturePaneText(candidate.muxName!);
      const named = () => waitingAt(candidate.mode, text, (row) => row.id === record.employeeId);
      if (candidate.paneDialog) throw new PlanMoveComposerNotReady(named());
      if (typeof text !== 'string') throw new PlanMoveError('The candidate composer observation is unavailable');
      if (!nativeComposerReady(candidate.mode, text, mark)) throw new PlanMoveComposerNotReady(named());
    };
    fence();
    return fence;
  };

  const resourceTarget = (record: Readonly<PlanMoveRecord>) => {
    assertAuthorized();
    if (
      record.resourceOwnerScope !== undefined &&
      (!ownerAuthority || assertResourceOperation(ownerAuthority, owner, record) !== record.resourceOwnerScope)
    )
      throw new PlanMoveError('The current private resource owner context changed', 403);
    const state = record.newSession ? resourceCandidates.get(record.newSession) : undefined;
    const expected = state?.input,
      actual = record.resourceIntent,
      intent = expected?.resourceIntent;
    if (
      !resources ||
      !state ||
      !expected ||
      !actual ||
      !intent ||
      record.owner !== owner ||
      record.id !== expected.id ||
      record.employeeId !== expected.employeeId ||
      record.oldSession !== expected.sessionId ||
      record.fromAccount !== expected.fromAccount ||
      record.toAccount !== expected.toAccount ||
      record.purpose !== 'runtime-refresh' ||
      record.resourceOwnerScope !== expected.resourceOwnerScope ||
      Object.keys(intent).some((key) => actual[key as keyof typeof actual] !== intent[key as keyof typeof intent]) ||
      runtime.sessions.get(record.newSession!) !== state.candidate ||
      binding(record.employeeId) !== record.newSession
    )
      throw new PlanMoveError('The private resource replacement binding is unavailable or changed');
    session(record.newSession!);
    return state;
  };

  const fence = runtime.sourceStopFence;
  return {
    ...(fence ? { beforeSourceStop: (record: Readonly<PlanMoveRecord>) => fence(record) } : {}),
    ...(docker
      ? {
          dockerReplacement: docker,
          withDecisionAuthority: (proof: unknown) => planMoveExecutor({ ...runtime, dockerDecision: proof }, owner),
        }
      : {}),
    ...(resources
      ? {
          prepareResources: async (record: Readonly<PlanMoveRecord>) => {
            const state = resourceTarget(record);
            if (state.prepareRequested)
              throw new PlanMoveError('Resource preparation already attempted; inspect the operation');
            state.prepareRequested = true; // Retain uncertain attempts; never retry a possibly committed reload.
            await resources.prepare(state.launchKey, record);
            resourceTarget(record); // Recheck owner/session after the host adapter ACK.
            state.prepared = Object.freeze({ ...record, resourceIntent: Object.freeze({ ...record.resourceIntent! }) });
          },
          verifyResources: async (record: Readonly<PlanMoveRecord>) => {
            const state = resourceTarget(record);
            if (!state.prepared || !state.started) throw new PlanMoveError('Resource start was not acknowledged');
            const fence = await resources.verify(state.launchKey, record);
            resourceTarget(record);
            if (typeof fence !== 'function') throw new PlanMoveError('Resource native verification has no final fence');
            return () => {
              resourceTarget(record);
              const result = fence();
              if (result === undefined) state.verified = true;
              return result;
            };
          },
          ...(resources.finalize
            ? {
                completeResources: async (record: Readonly<PlanMoveRecord>) => {
                  const state = resourceTarget(record);
                  if (
                    !state.verified ||
                    !state.started ||
                    record.phase !== 'completed' ||
                    record.resourcePhase !== 'verified'
                  )
                    throw new PlanMoveError('Resource verification must precede protected native settlement');
                  await resources.finalize!(state.launchKey, record);
                },
              }
            : {}),
        }
      : {}),
    verifyRecovery: (record) => verifyRecoveryBinding(record, true),
    verifyViewerRepair: (record) => verifyRecoveryBinding(record, false),
    snapshot: async (employeeId, _owner, purpose) => {
      const employee = runtime.company.view(owner).employees.find((row) => row.id === employeeId);
      if (employee?.dockerBinding) {
        if (!docker) throw new PlanMoveError('The Docker plan actor is unavailable', 503);
        return docker.snapshot(employeeId, owner, purpose);
      }
      if (runtime.company instanceof CompanyService)
        CompanyService.prototype.assertEmployeeRecoveryAvailable.call(runtime.company, employeeId, owner);
      const id = binding(employeeId);
      if (!id) throw new PlanMoveError('Unknown current employee', 404);
      const current = session(id);
      const saved = current.toState();
      if (saved.docker) {
        if (!docker) throw new PlanMoveError('The Docker plan actor is unavailable', 503);
        return docker.snapshot(employeeId, owner, purpose);
      }
      assertAuthorized();
      const profile = accountReplacementProfile(saved.mode);
      if (!profile)
        throw new PlanMoveError(
          accountReplacementRefusal(saved.mode) ?? 'Custom harnesses cannot move plans in this version'
        );
      if (saved.remote || saved.docker || saved.customModel)
        throw new PlanMoveError('This session type cannot move plans');
      if (!current.pid || !current.muxName || runtime.mux.isPaneDead(current.muxName))
        throw new PlanMoveError('The source pane is not running');
      const allocations = await runtime.plans.allocations();
      const account = allocations.accounts.find((row) => row.sessionIds.includes(id));
      if (!account) throw new PlanMoveError('The current plan allocation is unknown');
      let runtimeDigest: string | undefined;
      if (purpose === 'runtime-refresh') {
        const selected = await runtime.plans.account(account.id);
        if (!selected || planMoveHarness(selected) !== saved.mode)
          throw new PlanMoveError('The current runtime and account do not match');
        runtimeDigest = runtimeRefreshDigest(saved, selected, policy(current));
      }
      return {
        sessionId: id,
        name: current.name,
        account: account.id,
        working: current.isWorking,
        mode: saved.mode,
        model: profile.model(saved),
        ...(runtimeDigest ? { runtimeDigest } : {}),
      };
    },
    idle: async (id, signal) => {
      const deadline = Date.now() + 5 * 60_000;
      while (session(id).isWorking) {
        assertAuthorized();
        if (Date.now() >= deadline)
          throw new PlanMoveError('Still working after five minutes; move cancelled, retry when idle');
        await delay(500, undefined, { signal });
      }
      signal.throwIfAborted();
    },
    create: async (input, requestedOwner) => {
      assertAuthorized();
      if (input.resourceIntent) {
        if (!resources) throw new PlanMoveError('The private resource reservation/launch actor is unavailable', 503);
        if (
          (input.resourceOwnerScope === undefined
            ? !owner
            : !ownerAuthority || assertResourceOperation(ownerAuthority, owner, input) !== input.resourceOwnerScope) ||
          requestedOwner !== owner ||
          input.purpose !== 'runtime-refresh' ||
          input.fromAccount !== input.toAccount ||
          input.forceBusy
        )
          throw new PlanMoveError('Resource replacement requires its verified owner and same-account handoff', 403);
        input = Object.freeze({ ...input, resourceIntent: Object.freeze({ ...input.resourceIntent }) });
      }
      const account = await runtime.plans.account(input.toAccount);
      if (!account) throw new PlanMoveError('The destination plan no longer exists', 404);
      const source = session(input.sessionId);
      const payload = planMoveLaunch(source.toState(), account, input, policy(source));
      const pauseSource = runtime.chat.delivery?.pauseForMigration(input.sessionId);
      if (pauseSource) releases.push(pauseSource);
      // The capacity auto-resume (capacity-stall.ts) must not type "continue" into a composer the move owns.
      const holdSourceRetry = source.pauseCapacityRetry?.();
      if (holdSourceRetry) releases.push(holdSourceRetry);
      try {
        let id: string;
        if (input.resourceIntent) {
          assertAuthorized();
          if (
            binding(input.employeeId) !== input.sessionId ||
            runtime.sessions.get(input.sessionId) !== source ||
            source.isWorking
          )
            throw new PlanMoveError('The checkpointed resource source changed before reservation');
          const reserved = await resources!.reserve(input, owner, Object.freeze(payload));
          assertAuthorized();
          if (
            !reserved ||
            typeof reserved.sessionId !== 'string' ||
            !/^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/.test(reserved.sessionId) ||
            reserved.sessionId === input.sessionId ||
            !reserved.launchKey ||
            typeof reserved.launchKey !== 'object' ||
            Array.isArray(reserved.launchKey)
          )
            throw new PlanMoveError('The private resource reservation has no exact replacement identity');
          id = reserved.sessionId;
          const candidate = session(id);
          if (
            candidate.pid ||
            (candidate.muxName && !runtime.mux.isPaneDead(candidate.muxName)) ||
            binding(input.employeeId) !== id ||
            resourceCandidates.has(id)
          )
            throw new PlanMoveError('Resource reservation must expose only fenced owned replacement metadata');
          resourceCandidates.set(id, { launchKey: reserved.launchKey, input, candidate });
        } else {
          const response = (await runtime.request('POST', '/api/sessions', payload)) as {
            session?: { id?: unknown };
            data?: { session?: { id?: unknown } };
          };
          const selected = response?.data?.session?.id ?? response?.session?.id;
          if (typeof selected !== 'string')
            throw new PlanMoveError('The replacement response has no session identifier');
          id = selected;
        }
        candidates.set(id, input.handoff);
        createdCandidates.add(id);
        if (input.purpose === 'runtime-refresh')
          refreshCandidates.set(id, {
            source: input.sessionId,
            digest: input.runtimeDigest!,
            account: input.toAccount,
          });
        const pauseCandidate = runtime.chat.delivery?.pauseForMigration(id);
        if (pauseCandidate) releases.push(pauseCandidate);
        const holdCandidateRetry = runtime.sessions.get(id)?.pauseCapacityRetry?.();
        if (holdCandidateRetry) releases.push(holdCandidateRetry);
        return id;
      } catch (error) {
        releaseDelivery();
        throw error;
      }
    },
    start: async (id) => {
      assertAuthorized();
      const resource = resourceCandidates.get(id);
      if (resource) {
        if (!resources || !resource.prepared) throw new PlanMoveError('The resource launch fence is not prepared');
        resourceTarget(resource.prepared);
        if (resource.startRequested) throw new PlanMoveError('Resource start already attempted; inspect the operation');
        const old = runtime.sessions.get(resource.prepared.oldSession);
        if (old?.pid && old.muxName && !runtime.mux.isPaneDead(old.muxName))
          throw new PlanMoveError('The source still appears live; the resource actor must verify actual release');
        resource.startRequested = true;
        // This record is the captured binding, not proof of source cleanup. The
        // private provider must read its durable operation and actual host state.
        await resources.start(resource.launchKey, resource.prepared);
        resourceTarget(resource.prepared);
        resource.started = true;
      } else await runtime.request('POST', `/api/sessions/${encodeURIComponent(id)}/interactive`);
    },
    ready: async (id) => {
      assertAuthorized();
      await checkRefreshCandidate(id);
      const current = session(id);
      const mark = composerReadyMark(current.mode);
      if (!mark) throw new PlanMoveError('This CLI has no verified readiness marker');
      if (runtime.mux.capturePaneText && current.muxName) {
        const deadline = Date.now() + 90000;
        const stillCurrent = () => runtime.authorized() && runtime.sessions.get(id) === current;
        while (true) {
          assertAuthorized();
          // A worker-backed candidate's pane is only a disposable viewer of the laptop's own
          // terminal, so a dropped viewer is reattached rather than failing a move whose agent
          // is still starting. The automatic reconnector stays fenced while this move holds the employee.
          if (
            current.workerViewerReconnect === true &&
            Date.now() < deadline &&
            (!current.pid || runtime.mux.isPaneDead(current.muxName))
          ) {
            await current.reconnectWorkerViewer(stillCurrent);
            // The repair may outlast the deadline or race a session replacement; never accept either.
            assertAuthorized();
            if (runtime.sessions.get(id) !== current)
              throw new PlanMoveError('The candidate session changed during readiness');
            if (Date.now() >= deadline)
              throw new PlanMoveError('The replacement did not reach its composer before the deadline');
            if (!current.pid || runtime.mux.isPaneDead(current.muxName)) {
              await delay(500);
              continue;
            }
          }
          assertAlive(id);
          const text = runtime.mux.capturePaneText(current.muxName);
          if (
            !current.isWorking &&
            !current.paneDialog &&
            typeof text === 'string' &&
            nativeComposerReady(current.mode, text, mark)
          )
            break;
          if (Date.now() >= deadline) {
            // Say where it stopped when that is a screen the office can name (a sign-in prompt, a first-run screen).
            const named = waitingAt(current.mode, text, (row) => row.sessionId === id);
            throw new PlanMoveError(
              named
                ? describeStartupScreen(named.who, named)
                : 'The replacement did not reach its composer before the deadline'
            );
          }
          await delay(500);
        }
      } else {
        const result = (await runtime.request(
          'GET',
          `/api/sessions/${encodeURIComponent(id)}/wait-output?from=buffer&timeout=90000&match=${encodeURIComponent(mark)}`
        )) as { data?: { wait?: { matched?: boolean } } };
        if (!result.data?.wait?.matched)
          throw new PlanMoveError('The replacement did not reach its composer before the deadline');
      }
      assertAuthorized();
      assertAlive(id);
      await delay(500);
      assertAlive(id);
      const handoff = candidates.get(id);
      if (!handoff) throw new PlanMoveError('The replacement has no handoff');
      assertAuthorized();
      await checkRefreshCandidate(id);
      await submitRecoveryPrompt(
        current,
        handoff,
        () => runtime.authorized() && runtime.sessions.get(id) === current,
        undefined,
        { fromUser: true }
      );
      assertAlive(id);
      candidates.delete(id);
      refreshCandidates.delete(id);
      releaseDelivery();
    },
    beforeStop: async (input) => {
      assertAuthorized();
      assertAlive(input.sessionId);
      if (!input.forceBusy && session(input.sessionId).isWorking)
        throw new PlanMoveError('The old session became busy before the replacement started; move rolled back');
      if (input.purpose === 'runtime-refresh') {
        const account = await runtime.plans.account(input.fromAccount);
        const source = session(input.sessionId);
        if (!account || runtimeRefreshDigest(source.toState(), account, policy(source)) !== input.runtimeDigest)
          throw new PlanMoveError('The approved source runtime changed before refresh');
        const candidate = [...refreshCandidates].find(([, expected]) => expected.source === input.sessionId)?.[0];
        if (!candidate) throw new PlanMoveError('The refresh candidate is not registered');
        await checkRefreshCandidate(candidate);
      }
    },
    binding: (employeeId) => binding(employeeId),
    exists: (id) => {
      const current = runtime.sessions.get(id);
      return (
        !!current &&
        current.owner === owner &&
        !!current.pid &&
        !!current.muxName &&
        !runtime.mux.isPaneDead(current.muxName)
      );
    },
    rebind: async (employeeId, id) => {
      await runtime.company.rebind(employeeId, owner, id, owner ?? 'owner');
    },
    stop: async (id) => {
      if (resourceCandidates.has(id))
        throw new PlanMoveError('Resource candidate cleanup requires its protected native recovery operation');
      // Rollback may still clean our candidate after logout; stopping the original always needs live owner authority.
      if (!createdCandidates.has(id)) assertAuthorized();
      const current = session(id);
      const roots = [...new Set([current.pid, runtime.mux.getSession(id)?.pid].filter((pid): pid is number => !!pid))];
      const identities = roots.length ? await (runtime.capture ?? capturePlanProcesses)(roots) : [];
      if (!identities.length && !candidates.has(id))
        throw new PlanMoveError('Cannot verify the old process before cleanup');
      if (!createdCandidates.has(id)) assertAuthorized();
      const resource = [...resourceCandidates.values()].find((state) => state.input.sessionId === id);
      if (resource) {
        if (!resources?.stopSource || !resource.prepared || resource.stopRequested)
          throw new PlanMoveError('The protected resource source-stop operation is unavailable or already attempted');
        resourceTarget(resource.prepared);
        resource.stopRequested = true;
        await resources.stopSource(resource.launchKey, resource.prepared);
        resourceTarget(resource.prepared);
        if (runtime.sessions.get(id) !== current)
          throw new PlanMoveError('The original session incarnation changed during protected source stop');
      }
      try {
        await runtime.cleanup(id, true, 'plan_move');
      } finally {
        if (createdCandidates.has(id)) releaseDelivery();
      }
      candidates.delete(id);
      createdCandidates.delete(id);
      refreshCandidates.delete(id);
      return (runtime.survivors ?? survivingPlanProcesses)(identities);
    },
    audit: async (record) => {
      if (record.owner !== owner) throw new PlanMoveError('The move belongs to another owner', 403);
      // This private append is mandatory before stopping the source. Owner-scoped move history is also persisted by PlanMoves.
      await runtime.chat.auditEntry({
        event: 'plan_move',
        owner,
        actor: runtime.actor ?? owner ?? 'owner',
        moveId: record.id,
        employeeId: record.employeeId,
        name: record.name,
        oldSession: record.oldSession,
        newSession: record.newSession,
        fromAccount: record.fromAccount,
        toAccount: record.toAccount,
        phase: record.phase,
        error: record.error,
        ...(record.purpose ? { purpose: record.purpose } : {}),
      });
      // A channel mirror is optional. Never pick another channel, another owner or a DM when the conventional room is absent.
      try {
        const room = fullAccessAlertRoom(runtime.chat.rooms(), owner);
        if (!room || room.archivedAt) return;
        const from = await runtime.plans.account(record.fromAccount);
        const to = await runtime.plans.account(record.toAccount);
        runtime.chat.post(
          room.id,
          { kind: 'system', name: 'Plans' },
          record.purpose === 'runtime-refresh'
            ? `AUDIT runtime refresh ${record.phase}: ${runtime.actor ?? owner ?? 'Owner'} refreshed ${record.name} on ${from?.label ?? record.fromAccount}${record.error ? `; ${record.error}` : ''}`
            : `AUDIT plan move ${record.phase}: ${runtime.actor ?? owner ?? 'Owner'} moved ${record.name} from ${from?.label ?? record.fromAccount} to ${to?.label ?? record.toAccount}${record.error ? `; ${record.error}` : ''}`
        );
      } catch {
        console.warn(`[plans] move ${record.id} was audited privately; its optional channel mirror was unavailable`);
      }
    },
  };
}
