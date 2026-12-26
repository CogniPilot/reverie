/** The native move owns its own journal and effects. The legacy session
 * cleanup/rebind path is never a fallback for a boxed worker. */
import { randomUUID } from 'node:crypto';
import { setTimeout as delay } from 'node:timers/promises';
import { DockerEmployeeContinuationError, dockerContinuationDigest } from './docker-employee-continuation.js';
import { dockerRecoveryGuidance } from './docker-recovery-guidance.js';
import { planMoveErrorCode } from './plan-move-error-code.js';
import {
  nativeOffice,
  type NativePlanMoveAction,
  type NativePlanMoveLease,
  type NativePlanMoveMode,
} from './owner-auth/native-module.js';
import { DockerPlanMoveJournalState } from './docker-plan-move-data.js';
import type { PlanMoveDockerJournal, PlanMoveDockerJournalStore } from './plan-move-docker.js';
import {
  PlanMoveAccountSnapshotChanged,
  PlanMoveComposerNotReady,
  PlanMoveError,
  PlanMoveStepTimedOut,
  planMoveComposerWaitContinues,
  type PlanMoveInput,
  type PlanMoveRecord,
  type PlanMoveExecutor,
  type PlanMoveSourceViewRetirement,
} from './plan-move.js';
/** Why a move is held. A held resource step is told in a sentence, with what
 * the owner can do about it on a plan move; its code stays in the text. */
export function dockerPlanMoveFailureMessage(error: unknown): string {
  if (
    error instanceof DockerEmployeeContinuationError &&
    (error.code.startsWith('DOCKER_RESOURCE_HELPER_') ||
      error.code.startsWith('DOCKER_STORAGE_HOLDER_STATUS_') ||
      error.code === 'DOCKER_RESOURCE_LEAF_WRITER_IMAGE_UNAVAILABLE')
  ) {
    const guidance = dockerRecoveryGuidance(error.code);
    // A failed holder read also says how it ended: an exit status and, when the helper refused, its own code.
    const detail = error.cause as { exitCode?: unknown; helper?: unknown } | undefined,
      ended = [
        ...(Number.isInteger(detail?.exitCode) ? [`exit ${detail!.exitCode as number}`] : []),
        ...(typeof detail?.helper === 'string' && /^BOXED_[A-Z0-9_]{1,64}$/.test(detail.helper) ? [detail.helper] : []),
      ];
    if (guidance)
      return (
        `${guidance.message} This step belongs to a plan move: ` +
        (guidance.allowedActions.includes('retry')
          ? 'continue the move to try again, or abandon it.'
          : 'abandon the move first.') +
        ` (${[error.code, ...ended].join(', ')})`
      );
  }
  return error instanceof Error ? error.message : 'Docker plan move failed';
}
function frozen<T>(value: T): Readonly<T> {
  if (value && typeof value === 'object') {
    Object.values(value).forEach((child) => frozen(child));
    Object.freeze(value);
  }
  return value;
}
export async function prepareDockerPlanSeed(
  input: PlanMoveInput,
  owner: string | undefined,
  requestDigest: string,
  executor: PlanMoveExecutor,
  store: PlanMoveDockerJournalStore | undefined
) {
  const actor = executor.dockerReplacement;
  if (!actor || !store) throw new PlanMoveError('The Docker plan transaction is unavailable', 503);
  const seed = await actor.reserve(frozen(structuredClone(input)), owner, requestDigest);
  return { kind: 'reserved' as const, seed: JSON.stringify(seed), epoch: randomUUID() };
}
export interface DockerPlanMoveFlight {
  /** Effects require the current owner. A published journal view can outlive the lease. */
  current(publishedRead?: boolean): void;
  lease: NativePlanMoveLease;
  signal: AbortSignal;
  /** The move was taken from this flight because its step never returned. It must not touch the record any more:
   * the move is held by its owner, and may already be in another flight's hands. */
  released?(): boolean;
}
function checkedFence(fence: unknown): () => void {
  if (typeof fence !== 'function') throw new PlanMoveError('Native plan verification is unavailable');
  return () => {
    const result: unknown = fence();
    if (result !== undefined) {
      if (result instanceof Promise) void result.catch(() => {});
      throw new PlanMoveError('Native plan verification requires a synchronous fence');
    }
  };
}
export async function runDockerPlanMove(
  record: PlanMoveRecord,
  executor: PlanMoveExecutor,
  store: PlanMoveDockerJournalStore,
  flight: DockerPlanMoveFlight,
  mode: NativePlanMoveMode = 'new'
): Promise<PlanMoveSourceViewRetirement | undefined> {
  const actor = executor.dockerReplacement;
  if (!actor || !record.dockerReplacement) throw new PlanMoveError('The original Docker actor is unavailable', 503);
  let cursor = DockerPlanMoveJournalState.parse(record.dockerReplacement);
  const seedDigest = dockerContinuationDigest(cursor.seed);
  let publication: PlanMoveDockerJournal['publication'] = 'admitting';
  const completedBefore = record.phase === 'completed';
  const stable = (readOnly = false) => {
    if (publication === 'failed') throw new PlanMoveError('The Docker move requires original recovery');
    flight.current(readOnly && publication === 'published');
    if (dockerContinuationDigest(cursor.seed) !== seedDigest)
      throw new PlanMoveError('The original Docker seed changed');
    if (publication === 'admitting') actor.current(record, cursor);
  };
  const adopt = (next: Readonly<PlanMoveRecord>) => {
    if (
      !next.dockerReplacement ||
      next.id !== record.id ||
      next.requestDigest !== record.requestDigest ||
      dockerContinuationDigest(next.dockerReplacement.seed) !== seedDigest
    )
      throw new PlanMoveError('The original Docker journal changed');
    for (const key of [
      'error',
      'recoveryAction',
      'recoveredAt',
      'sourceStopRequested',
      'sourceCleanupVerified',
      'backend',
      'allowedActions',
    ] as const)
      if (!Object.hasOwn(next, key)) delete record[key];
    Object.assign(record, structuredClone(next));
    cursor = DockerPlanMoveJournalState.parse(next.dockerReplacement);
  };
  const journal: PlanMoveDockerJournal = Object.freeze({
    moveId: record.id,
    get epoch() {
      return cursor.epoch;
    },
    get publication() {
      return publication;
    },
    current: () => {
      stable(true);
      if (publication === 'admitting') {
        if (mode === 'reconcile') store.readCurrent(record.id, cursor.epoch, seedDigest);
        else store.current(record.id, cursor.epoch, seedDigest);
      }
    },
    read: () => frozen(structuredClone(cursor)),
    publish: async (before, next) => {
      if (mode === 'reconcile') throw new PlanMoveError('Terminal Docker recovery is read-only');
      journal.current();
      if (dockerContinuationDigest(before) !== dockerContinuationDigest(cursor))
        throw new PlanMoveError('The native cursor changed');
      adopt(await store.publish(record.id, before, next, stable));
      journal.current();
    },
  } satisfies PlanMoveDockerJournal);
  const phase = async (value: PlanMoveRecord['phase']) => {
    if (mode === 'reconcile') throw new PlanMoveError('Terminal Docker history is immutable');
    journal.current();
    // The store itself rechecks the original cursor under its checked lock.
    // Stable authority must survive this call's own final phase publication.
    const result = await store.phase(record.id, cursor, { phase: value }, stable);
    adopt(result);
    if (value === 'completed') publication = 'published';
    stable();
  };
  // Only a genuine, positively observed pending composer permits another read.
  // Unknown native outcomes never retry STOP, CREATE, START or the work handoff.
  // A candidate the office is still walking through its provider's first-run
  // screens is starting, not failed: it gets a bounded grace, and the refusal
  // that finally ends a wait names the screen it stopped on.
  const readyRead = async <T>(read: () => Promise<T>): Promise<T> => {
    const started = performance.now();
    for (;;) {
      journal.current();
      flight.signal.throwIfAborted();
      try {
        const result = await read();
        journal.current();
        flight.signal.throwIfAborted();
        return result;
      } catch (error) {
        if (
          !(error instanceof PlanMoveComposerNotReady) ||
          !planMoveComposerWaitContinues(error, performance.now() - started)
        )
          throw error;
        journal.current();
        await delay(1000, undefined, { signal: flight.signal });
      }
    }
  };
  const retireSource = async (): Promise<PlanMoveSourceViewRetirement | undefined> => {
    if (!actor.retireSource) return undefined;
    try {
      if (publication !== 'published' || record.phase !== 'completed')
        throw new PlanMoveError('Source view retirement requires confirmed move completion');
      journal.current();
      await actor.retireSource(record, journal);
      journal.current();
      return { state: 'completed' };
    } catch (error) {
      // Completion is already durable and the target remains published. Local
      // viewer cleanup never rolls back that success or fences the target API.
      return {
        state: 'unconfirmed',
        error: (error instanceof Error ? error.message : 'Previous terminal cleanup unavailable').slice(0, 4000),
      };
    }
  };
  let originalProof: unknown;
  const publishPhase = (next: PlanMoveRecord['phase'] | null | undefined) => {
    if (!next) throw new PlanMoveError('The Docker plan step requires its journal phase');
    return phase(next);
  };
  const stopSource = async (checkSource: boolean, next?: PlanMoveRecord['phase'] | null) => {
    // Invoke the last source gate in the same turn as the phase publication.
    if (checkSource) executor.beforeSourceStop?.(record);
    await publishPhase(next);
    await actor.stopSource(record, journal);
    journal.current();
  };
  const actions: Record<Exclude<NativePlanMoveAction, 'retire-source'>,
    (next?: PlanMoveRecord['phase'] | null) => void | Promise<void>> = {
    'inspect-original': async () => {
      flight.current();
      flight.signal.throwIfAborted();
      await actor.bindOriginalRequester?.(record);
      flight.current();
      flight.signal.throwIfAborted();
      originalProof = await readyRead(() => actor.inspectForContinuation(record, journal));
    },
    'claim-unissued': async () => {
      actor.requireContinuation(originalProof, cursor);
      adopt(await store.claim(record.id, cursor, randomUUID(), () => actor.requireContinuation(originalProof, cursor), stable));
    },
    fence: () => journal.current(),
    'wait-for-idle': () => actor.idle(record, journal, flight.signal),
    prepare: async (next) => {
      flight.signal.throwIfAborted();
      await publishPhase(next);
      await actor.prepare(record, journal);
      journal.current();
      await executor.audit({ ...record, phase: 'stopping' });
      journal.current();
      flight.signal.throwIfAborted();
    },
    'stop-with-gate': (next) => stopSource(true, next),
    'stop-with-receipt': (next) => stopSource(false, next),
    launch: async (next) => {
      await publishPhase(next);
      await actor.start(record, journal);
      journal.current();
    },
    verify: async (next) => {
      await publishPhase(next);
      checkedFence(await readyRead(() => actor.verify(record, journal)))();
    },
    'publish-handoff': async () => {
      await actor.finalize(record, journal);
      journal.current();
    },
    commit: async (next) => {
      const fence = checkedFence(await readyRead(() => actor.verify(record, journal)));
      fence();
      await executor.audit({ ...record, phase: 'completed' });
      journal.current();
      fence();
      await publishPhase(next);
    },
    'confirm-completed': async () => {
      checkedFence(await readyRead(() => actor.verify(record, journal)))();
      journal.current();
      record.phase = 'completed';
      delete record.error;
      publication = 'published';
      stable();
    },
  };
  const observe = () => ({
    forceBusy: cursor.seed.forceBusy,
    sourceStop: cursor.sourceStop !== undefined,
    paidDispatch: cursor.paidDispatch !== undefined,
    destinationReady: cursor.work?.phase === 'ready',
    companyPublished: cursor.companyPublication?.phase === 'published',
    handoffSubmitted: cursor.handoff?.phase === 'submitted',
  });
  let effectFailure: { error: unknown } | undefined;
  try {
    const retirement = await flight.lease.drivePlanMove(mode, observe(), async (step) => {
      try {
        if (!flight.lease.current()) throw new PlanMoveError('The original Docker move flight changed');
        if (step.action === 'retire-source') {
          const retired = await retireSource();
          return retired ? { kind: 'retired', retirement: retired } : { kind: 'retired' };
        }
        await actions[step.action](step.phase);
        return { kind: 'observed', observation: observe() };
      } catch (error) {
        effectFailure = { error };
        return { kind: 'refused' };
      }
    });
    return retirement ?? undefined;
  } catch (failure) {
    const error = effectFailure ? effectFailure.error : failure;
    publication = 'failed';
    // A changed credential snapshot cannot satisfy the original reservation.
    // Release it only after the store's exact-cursor CAS confirms nothing was issued.
    // A step the watch told to stop is not a cancellation: the move stays held, as an office restart would leave it.
    // A wait that was cut short reports only that it was aborted, so the watch's own sentence is recorded instead.
    const reason: unknown = flight.signal.aborted ? flight.signal.reason : undefined,
      timedOut = reason instanceof PlanMoveStepTimedOut ? reason : undefined,
      cancelled = flight.signal.aborted && !timedOut,
      cut = error === timedOut || (error instanceof Error && error.name === 'AbortError');
    const disposition = nativeOffice().officePlanMoveFailureAction(mode, {
      phase: record.phase,
      released: flight.released?.() ?? false,
      completedBefore,
      ownerCancelled: cancelled,
      accountChanged: error instanceof PlanMoveAccountSnapshotChanged,
      recordedEffects: Boolean(cursor.material || cursor.sourceStop || cursor.sourceReader || cursor.work ||
        cursor.paidDispatch || cursor.companyPublication || cursor.handoff),
    });
    if (disposition === 'released') return undefined;
    if (disposition === 'retain-completion') {
      record.phase = 'completed';
      return {
        state: 'unconfirmed',
        error: (error instanceof Error ? error.message : 'Previous terminal cleanup unavailable').slice(0, 4000),
      };
    }
    const reasonToKeep = timedOut && cut ? timedOut : error,
      message = dockerPlanMoveFailureMessage(reasonToKeep).slice(0, 4000),
      errorCode = planMoveErrorCode(reasonToKeep);
    record.phase = 'recovery-required';
    record.error = message;
    if (errorCode === undefined) delete record.errorCode;
    else record.errorCode = errorCode;
    try {
      // Denial-only settlement does not revive a revoked requester or authorize
      // further effects. Exact-before CAS still excludes another actor's cursor.
      adopt(
        await store.phase(
          record.id,
          cursor,
          {
            phase: disposition,
            error: message,
            ...(errorCode ? { errorCode } : {}),
          },
          () => flight.current()
        )
      );
    } catch {
      /* the original disk outcome is uncertain; keep the in-memory hold */
    }
    return undefined;
  }
}
