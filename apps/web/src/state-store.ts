/**
 * @fileoverview Persistent JSON state storage for Reverie.
 *
 * Persists application state with debounced writes (500ms) to prevent excessive disk I/O.
 * State lives in `~/.reverie/state.json` (sessions, config, global stats).
 *
 * Data of retired features is kept as saved (SPEC_0007): the `tasks` and `ralphLoop`
 * keys, `respawn` and `ralphEnabled` inside `config`, and the per-session fields in
 * Retired session fields are written back with the values the file holds. The
 * neighbouring `state-inner.json` (per-session Ralph data) is no longer opened.
 *
 * Key exports:
 * - `StateStore` class — singleton store with circuit breaker for save failures
 * - `getStore(filePath?)` — factory/singleton accessor
 *
 * Key methods: `getState()`, `getSessions()`, `setSession()`, `getConfig()`,
 * `setConfig()`, `getGlobalStats()`, `getAggregateStats()`, `getTokenStats()`,
 * `getDailyStats()`, `save()`, `saveNow()`
 *
 * Reverie uses its own state directory and leaves historical installations untouched.
 *
 * @dependencies types (AppState, GlobalStats, TokenStats),
 *   utils (Debouncer)
 * @consumedby web/server, hooks-config, and most subsystems
 *
 * @module state-store
 */

import { readFileSync, existsSync, mkdirSync } from 'node:fs';
import { basename, dirname, resolve } from 'node:path';
import {
  AppState,
  createInitialState,
  GlobalStats,
  createInitialGlobalStats,
  TokenStats,
  TokenUsageEntry,
} from './types.js';
import { Debouncer } from './utils/index.js';
import type { DetachedSessionRetirement, LiveSessionMap } from './rust-front/live-session-map.js';
import { dataPath } from './config/instance.js';
import type { TabLayout } from './tab-layout.js';
import type { TabLayoutOrderProjection, TabLayoutPublication } from './tab-layout-persistence.js';
import { Session, NativeProviderRetirementRequiredError, ProviderDispatchUnconfirmedError } from './session.js';
import { legacyThreadBinding } from './legacy-thread-binding.js';
import type { MuxSession } from './mux-interface.js';
import type { NativeSavedBootOffer } from './reboot-restore.js';
import { dockerPlanSourceRetirementMatches, requireDockerPlanSourceRetirement } from './docker-plan-source-retirement.js';
import { EmployeeRecoveryAttempt } from './employee-recovery-attempt.js';
import {
  dockerAbsentSessionReference,
  requireDockerAbsentSessionRetirement,
} from './docker-absent-reprovision-proof.js';
import { DockerEmployeeContinuationError } from './docker-employee-continuation.js';
import { nativeOffice, type NativeMainStatePublication, type ProviderWriterCheck } from './owner-auth/native-module.js';
import { publishStateFile, saveStateFile, StateFileWriteError } from './state-file-publication.js';
/** A local denial was written inside an office container. It may be cleared
 * only together with a saved boxed view of a container proven absent: that
 * office incarnation, and any process it launched, no longer exists. */
const DOCKER_ABSENT_LAUNCH_TRANSPORTS: readonly string[] = ['docker', 'local-mux', 'local-pty'];
import { PROVIDER_LAUNCH_DISK_KEY, projectProviderState, stageProviderLaunch, type ProviderLaunchSource, type ProviderLaunchIntent, ProviderLaunchHistory, ProviderLaunchPublication } from './provider-launch-publication.js';

/** Debounce delay for batching state writes (ms) */
const SAVE_DEBOUNCE_MS = 500;

/**
 * Persistent JSON state storage with debounced writes.
 *
 * State is automatically loaded on construction and saved with 500ms
 * debouncing to batch rapid updates into single disk writes.
 *
 * @example
 * ```typescript
 * const store = new StateStore();
 *
 * // Read state
 * const sessions = store.getState().sessions;
 *
 * // Modify and save
 * store.setSession(id, sessionState);
 * store.save();  // Debounced - won't write immediately
 *
 * // Force immediate write
 * store.saveNow();
 * ```
 */
/** A main-state publication may have reached disk. Retrying this cached writer is unsafe. */
export class StatePublicationUnconfirmedError extends Error {
  readonly code = 'STATE_PUBLICATION_UNCONFIRMED';
  readonly #evidence: unknown;
  constructor(evidence?: unknown) {
    super('State publication is unconfirmed; this writer is held for reconciliation.');
    this.#evidence = evidence;
    this.name = 'StatePublicationUnconfirmedError';
  }
  /** Trusted backend inspection only. Private state must never enter an API response or automatic error log. */
  getPrivateEvidenceForReconciliation(): unknown { return this.#evidence; }
}

/** Acknowledgement authority stays in this canonical writer module. */
const providerAcknowledgements = new WeakMap<object, {
  operation: ProviderLaunchPublication; subject: object; row: ProviderLaunchIntent;
  native: InstanceType<ReturnType<typeof nativeOffice>['OfficeProviderLaunchAcknowledgement']>;
  current(): boolean;
}>();
/** Read/consume only: no exported mint exists, and caller data cannot register an entry. */
export function verifyProviderLaunchAcknowledgement(ack: unknown, operation: ProviderLaunchPublication,
  subject: object, row: ProviderLaunchIntent, stage: ProviderWriterCheck): boolean {
  if (!ack || typeof ack !== 'object') return false;
  const entry = providerAcknowledgements.get(ack);
  if (!entry || entry.operation !== operation || entry.subject !== subject || entry.row !== row) return false;
  return entry.native.verify(stage, stage === 'unused' || stage === 'retire-unused' || entry.current());
}

/** Serialized state/effect evidence is never an ordinary Error cause or enumerable field. */
export class AcknowledgedStateWriteError extends Error {
  readonly #evidence: unknown;
  constructor(message: string, evidence: unknown) {
    super(message);
    this.name = 'AcknowledgedStateWriteError';
    this.#evidence = evidence;
  }
  getPrivateEvidenceForReconciliation(): unknown { return this.#evidence; }
}
/** Diagnostic only: no-hold-observed is not disk health or permission to retry. */
export type StatePublicationStatus = Readonly<{
  version: 1;
  kind: 'unconfirmed' | 'no-hold-observed';
}>;

export type ConfigPatch = Partial<AppState['config']>;

/** A saved object completed with the defaults it lacks. Saved keys keep their order. */
function withMissingDefaults<T extends object>(defaults: T, saved: Partial<T> | undefined): T {
  const complete = { ...saved } as T;
  for (const key of Object.keys(defaults) as Array<keyof T>) {
    if (!Object.hasOwn(complete, key)) complete[key] = defaults[key];
  }
  return complete;
}

interface StoppedProviderWrite {
  owner: EmployeeRecoveryAttempt;
  session: Session;
  row: ProviderLaunchIntent | undefined;
  publication: ProviderLaunchPublication | undefined;
  acknowledged: boolean;
  beforeCaptured: boolean;
  before: string | undefined;
  attempted: string | undefined;
  uncertainty: StatePublicationUnconfirmedError | undefined;
  snapshot: import('./types.js').SessionState | undefined;
}

export interface NativeTabLayouts {
  order(): string | null | undefined;
  tabs(): string | null | undefined;
  owner(owner: string): string | null | undefined;
  replaceOrder(order?: string): void;
  replaceTabs(layouts?: string): void;
  insert(owner: string, layout: string): void;
  commit(layouts: string, publication: string): string;
}

export interface NativeSavedSessions {
  set(id: string, json: string): void;
  setFromOwner(id: string, owner: string | undefined, snapshot: string, supplied: string[]): void;
  delete(id: string): void;
  captureBootOffer(ids: string[]): NativeSavedBootOffer;
  setPin(id: string, observed: string, pinnedAt?: number): boolean;
  planSurvivingPane(id: string, mux: string, nestedResume: boolean): NativeSavedPaneRestore | null | undefined;
  survivingPaneRestoreCurrent(plan: NativeSavedPaneRestore): boolean;
  captureCodexThreadRepair(id: string): NativeSavedCodexThreadRepair | null | undefined;
  commitCodexThreadRepair(repair: NativeSavedCodexThreadRepair, profileId: string | undefined, thread: string): boolean;
  planStale(excluded: string[]): StaleSessionSweep;
  confirmStale(sweep: StaleSessionSweep, excluded: string[]): StaleSessionSweep;
  commitStale(
    sweep: StaleSessionSweep,
    excluded: string[],
    layouts?: NativeTabLayouts,
    publication?: { layouts: string; projection: string }
  ): { cleaned: StaleSession[]; projection?: string };
  get(id: string): string | null | undefined;
  sessionsJson(): string;
  snapshot(metadata: string): string;
}

export interface NativeSavedPaneRestore {
  readonly config: string;
  readonly saved: string | null | undefined;
}

declare const codexThreadRepair: unique symbol;
interface NativeSavedCodexThreadRepair {
  readonly [codexThreadRepair]: true;
  readonly id: string;
  readonly profileId?: string | null;
}

export interface StaleSession {
  id: string;
  name?: string;
  layoutOwner: string;
}

export interface StaleSessionSweep {
  summaries(): StaleSession[];
}

export type AppliedTabLayout = TabLayoutOrderProjection & { layouts: Record<string, TabLayout> };

function storedView<T>(wire: string | null | undefined): T | undefined {
  return wire == null ? undefined : JSON.parse(wire) as T;
}

export class StateStore {
  private tabRecords!: NativeTabLayouts;
  #stoppedProviderWrites = new WeakMap<EmployeeRecoveryAttempt, StoppedProviderWrite>();
  #stoppedProviderRetirements = new WeakMap<
    Session,
    {
      owner: EmployeeRecoveryAttempt;
      row: ProviderLaunchIntent | undefined;
      publication: ProviderLaunchPublication | undefined;
    }
  >();
  private stoppedDiskBytes(): Buffer | undefined {
    try {
      return readFileSync(this.filePath);
    } catch (error) {
      if ((error as NodeJS.ErrnoException).code === 'ENOENT') return;
      throw error;
    }
  }
  private assertStoppedDisk(plan: StoppedProviderWrite, disk: string | undefined): void {
    if (plan.beforeCaptured && disk !== plan.before && (plan.attempted === undefined || disk !== plan.attempted))
      throw Error('The original stopped writer revision changed; preserve newer state');
  }
  private assertObservedRevision(bytes: Buffer | undefined): void {
    if (!this.#mainPublication.matchesObserved(bytes))
      throw Error('Original main writer revision changed');
  }
  private assertStoppedDiskIntent(session: Session, row: ProviderLaunchIntent | undefined): void {
    const raw = this.stoppedDiskBytes()?.toString('utf8');
    const value =
      raw === undefined ? undefined : (JSON.parse(raw) as Record<string, unknown>)[PROVIDER_LAUNCH_DISK_KEY];
    const matched = nativeOffice().officeProviderLaunchHistoryMatch(JSON.stringify(value), session.id, JSON.stringify(row));
    if (matched == null) throw Error('Unconfirmed original native intent file');
    if (!matched) throw Error('The current native intent file changed');
  }
  captureStoppedProviderRetirement(session: Session, attempt: EmployeeRecoveryAttempt): void {
    EmployeeRecoveryAttempt.prototype.assertCurrent.call(attempt);
    if (!Session.usesProviderLaunchStore(session, this)) throw Error('Original stopped state-store custody required');
    const root = EmployeeRecoveryAttempt.prototype.stoppedMetadataOwner.call(attempt);
    const publication = Session.prototype.retainedStoppedProviderPublication.call(session, attempt, this);
    const approval = EmployeeRecoveryAttempt.prototype.stoppedApproval.call(attempt);
    const previous = this.#stoppedProviderWrites.get(root),
      row = this.#providerLaunchHistory.get(session.id);
    if (this.#publicationUncertainty && previous?.uncertainty !== this.#publicationUncertainty)
      throw this.#publicationUncertainty;
    if (previous) {
      if (
        previous.session !== session ||
        previous.publication !== publication ||
        (previous.acknowledged
          ? row !== undefined || this.#stoppedProviderRetirements.get(session)?.owner !== root
          : row !== previous.row)
      )
        throw Error('Original stopped main intent changed');
      if (previous.acknowledged) this.assertStoppedDiskIntent(session, undefined);
      else if (previous.uncertainty === this.#publicationUncertainty && previous.uncertainty)
        this.assertStoppedDisk(previous, this.stoppedDiskBytes()?.toString('utf8'));
      else this.assertObservedRevision(this.stoppedDiskBytes());
      return;
    }
    this.assertObservedRevision(this.stoppedDiskBytes());
    this.assertStoppedDiskIntent(session, row);
    if (!this.#providerLaunchHistory.observed) throw Error('Unconfirmed native launch history cannot be retired');
    if (row) {
      if (
        row.transport !== 'native-ordinary' ||
        row.attemptId !== approval.originalAttemptId ||
        row.owner !== (session.owner ?? null) ||
        row.mode !== session.mode ||
        this.#providerLaunchOwners.get(session.id)?.deref() !== publication ||
        (publication && ProviderLaunchPublication.prototype.retainedDenial.call(publication, session) !== row)
      )
        throw Error('The stopped proof does not match the current native intent');
      if (!publication && !EmployeeRecoveryAttempt.prototype.loadedObservationOnly.call(attempt))
        throw Error('Original live publication owner is unavailable');
    } else if (
      publication ||
      (approval.originalAttemptId !== null &&
        (!EmployeeRecoveryAttempt.prototype.loadedObservationOnly.call(attempt) || !attempt.row?.application))
    )
      throw Error('An absent row cannot stand in for an unrelated native intent');
    this.#stoppedProviderWrites.set(root, {
      owner: root,
      session,
      row,
      publication,
      acknowledged: false,
      beforeCaptured: false,
      before: undefined,
      attempted: undefined,
      uncertainty: undefined,
      snapshot: undefined,
    });
  }
  stoppedProviderRetirementKnown(session: Session, attempt: EmployeeRecoveryAttempt): boolean {
    const root = EmployeeRecoveryAttempt.prototype.stoppedMetadataOwner.call(attempt),
      plan = this.#stoppedProviderWrites.get(root);
    return (
      !!plan &&
      plan.session === session &&
      plan.acknowledged &&
      this.#providerLaunchHistory.get(session.id) === undefined &&
      this.#providerLaunchOwners.get(session.id)?.deref() === undefined &&
      this.#stoppedProviderRetirements.get(session)?.owner === root
    );
  }
  retireStoppedProviderLaunch(session: Session, attempt: EmployeeRecoveryAttempt): Promise<void> {
    return this.serializeWrite(() => {
      this.captureStoppedProviderRetirement(session, attempt);
      const root = EmployeeRecoveryAttempt.prototype.stoppedMetadataOwner.call(attempt),
        plan = this.#stoppedProviderWrites.get(root)!;
      if (plan.acknowledged) return;
      const validate = () => {
        EmployeeRecoveryAttempt.prototype.assertCurrent.call(attempt);
        Session.prototype.retainedStoppedProviderPublication.call(session, attempt, this);
        if (
          !this.#providerLaunchHistory.observed ||
          this.#providerLaunchHistory.get(session.id) !== plan.row ||
          this.#providerLaunchOwners.get(session.id)?.deref() !== plan.publication
        )
          throw Error('Original native intent changed');
        this.assertStoppedDisk(plan, this.stoppedDiskBytes()?.toString('utf8'));
      };
      // The strict writer performs the queued-entry authority check after
      // this private projection, and again before publication/after close.
      // Retained bytes establish the exact prior writer revision only.
      // Reconciliation projects CURRENT owned observations, never replays an
      // old whole-file snapshot over newer in-memory observations.
      const disk = this.stoppedDiskBytes();
      const before = disk?.toString('utf8');
      if (plan.uncertainty && plan.uncertainty === this.#publicationUncertainty)
        this.assertStoppedDisk(plan, before);
      else this.assertObservedRevision(disk);
      plan.before = before;
      if (plan.row && plan.before === undefined) throw Error('Original native intent file is unavailable');
      plan.beforeCaptured = true;
      plan.attempted = undefined;
      plan.snapshot = Session.prototype.stoppedEmployeeSnapshot.call(session, attempt);
      this.acknowledgeMainState(
        () => {},
        validate,
        () => {},
        'recovery-stopped',
        (before) => {
          plan.attempted = projectProviderState(before, {
            kind: 'retire-stopped', sessionId: session.id, previous: plan.row, snapshot: plan.snapshot!,
          });
          return plan.attempted;
        },
        plan
      );
      plan.acknowledged = true;
      this.#providerLaunchHistory.remove(session.id);
      this.#providerLaunchOwners.delete(session.id);
      this.#stoppedProviderRetirements.set(session, { owner: root, row: plan.row, publication: plan.publication });
      if (plan.uncertainty && this.#publicationUncertainty === plan.uncertainty)
        this.#publicationUncertainty = undefined;
      this.writeSavedSession(session.id, plan.snapshot);
      this.dirty = this.serializeState() !== plan.attempted;
      if (plan.publication)
        ProviderLaunchPublication.prototype.consumeStoppedRetirement.call(plan.publication, session, attempt);
    });
  }

  private state: AppState;
  readonly #mainPublication: NativeMainStatePublication;
  private filePath: string;
  private saveDeb = new Debouncer(SAVE_DEBOUNCE_MS);
  private dirty: boolean = false;
  private savedSessions!: NativeSavedSessions;

  private breakerRetryTimer: ReturnType<typeof setTimeout> | undefined;

  // Guard against concurrent saveNowAsync() calls (debounce can race with in-flight write)
  private _saveInFlight: Promise<unknown> | null = null;
  // Separate from the retryable circuit breaker. No reset, backup or successful write clears it.
  #publicationUncertainty?: StatePublicationUnconfirmedError;
  // Serialized in the SAME main file, kept out of public AppState and DTOs.
  readonly #providerLaunchHistory = new ProviderLaunchHistory();
  #providerLaunchOwners = new Map<string, WeakRef<ProviderLaunchPublication>>();
  #providerLaunchStaged = new WeakMap<ProviderLaunchPublication, Session>();
  #unusedProviderRetirements = new WeakMap<ProviderLaunchPublication, {
    original: ProviderLaunchIntent; replacement?: ProviderLaunchIntent; owner?: ProviderLaunchPublication;
  }>();
  /** Saved selector DATA only: it supplies no publication/dispatch acknowledgement. */
  providerLaunchDenialSelector(
    session: Session
  ): Readonly<{ attemptId: string; transport: ProviderLaunchIntent['transport'] }> | undefined {
    if (!Session.usesProviderLaunchStore(session, this)) throw Error('Original Session store custody required');
    const row = this.#providerLaunchHistory.get(session.id);
    return row && row.owner === (session.owner ?? null) && row.mode === session.mode
      ? Object.freeze({ attemptId: row.attemptId, transport: row.transport })
      : undefined;
  }
  /** Existing rows/history only deny an in-place restart. No absence, idle
   * report or adapter return is accepted as native retirement authority. */
  assertProviderRestartPreflight(session: Session): void {
    if (!Session.usesProviderLaunchStore(session, this)) throw Error('Original Session state-store custody required');
    if (this.#providerLaunchHistory.get(session.id)?.transport === 'native-ordinary')
      throw new NativeProviderRetirementRequiredError();
    if (!this.#providerLaunchHistory.observed) throw new ProviderDispatchUnconfirmedError();
  }
  providerLaunchHeldFor(session: Session): boolean {
    if (!Session.usesProviderLaunchStore(session, this)) throw new Error('Original Session state-store custody required');
    return !this.#providerLaunchHistory.observed ||
      !!this.#providerLaunchHistory.get(session.id) && !this.#providerLaunchOwners.get(session.id)?.deref()?.owns(session);
  }

  /** Only the actual live Session is bound; saved IDs and false fields are never receipts. */
  stageProviderLaunch(session: Session, source: Omit<ProviderLaunchSource, 'subject' | 'sessionId' | 'owner' | 'mode' | 'workingDir'>): ProviderLaunchPublication {
    if (!Session.usesProviderLaunchStore(session, this)) throw new Error('Original Session state-store custody required');
    const owner = session.owner, mode = session.mode;
    const publication = stageProviderLaunch({ ...source, subject: session, sessionId: session.id, owner: owner ?? null, mode, workingDir: session.workingDir,
      current: () => !this.statePublicationHeld && this.#providerLaunchHistory.observed && session.owner === owner && session.mode === mode && source.current() },
    (operation, row) => this.commitProviderLaunch(session, operation, row));
    this.#providerLaunchStaged.set(publication, session);
    Session.retainProviderLaunchPublication(session, this, publication);
    return publication;
  }

  ownsProviderLaunchDenial(session: Session, publication: ProviderLaunchPublication): boolean {
    return Session.usesProviderLaunchStore(session, this) && !!this.#providerLaunchHistory.get(session.id) &&
      this.#providerLaunchOwners.get(session.id)?.deref() === publication;
  }
  ownsProviderLaunchStaging(session: Session, publication: ProviderLaunchPublication): boolean {
    return Session.usesProviderLaunchStore(session, this) && this.#providerLaunchStaged.get(publication) === session;
  }
  unusedProviderIntentRetired(session: Session, publication: ProviderLaunchPublication): boolean {
    if (!Session.usesProviderLaunchStore(session, this))
      throw new Error('Original Session state-store custody required');
    return this.#unusedProviderRetirements.has(publication) && publication.owns(session);
  }
  /** Original private row/object join, deliberately independent of old execution currentness. */
  captureProviderLaunchRetention(session: Session): () => boolean {
    if (!Session.usesProviderLaunchStore(session, this))
      throw new Error('Original Session state-store custody required');
    const row = this.#providerLaunchHistory.get(session.id);
    const publication = this.#providerLaunchOwners.get(session.id)?.deref();
    return () => {
      const replacement = publication && this.#unusedProviderRetirements.get(publication);
      const stopped = this.#stoppedProviderRetirements.get(session);
      const stoppedRow = stopped && stopped.row === row && stopped.publication === publication;
      const expectedRow = stoppedRow
        ? undefined
        : replacement && replacement.original === row
          ? replacement.replacement
          : row;
      const expectedOwner = stoppedRow
        ? undefined
        : replacement && replacement.original === row
          ? replacement.owner
          : publication;
      return (
        this.#providerLaunchHistory.get(session.id) === expectedRow &&
        this.#providerLaunchOwners.get(session.id)?.deref() === expectedOwner &&
        (expectedRow ? expectedOwner?.owns(session) === true : expectedOwner === undefined)
      );
    };
  }
  /** Loaded denial continuity for read-only recovery. Saved rows never supply
   * a publication owner, execution acknowledgement or retirement permission. */
  captureLoadedProviderLaunchDenial(session: Session): () => boolean {
    if (!Session.usesProviderLaunchStore(session, this))
      throw new Error('Original Session state-store custody required');
    const row = this.#providerLaunchHistory.get(session.id),
      historyObserved = this.#providerLaunchHistory.observed;
    if (this.#providerLaunchOwners.get(session.id)?.deref())
      throw new Error('Loaded provider denial requires no live publication owner');
    return () =>
      Session.usesProviderLaunchStore(session, this) &&
      this.#providerLaunchHistory.get(session.id) ===
        (this.#stoppedProviderRetirements.get(session)?.row === row ? undefined : row) &&
      this.#providerLaunchHistory.observed === historyObserved &&
      this.#providerLaunchOwners.get(session.id)?.deref() === undefined;
  }

  /** Retire ONLY the original genuinely acknowledged but never-claimed intent.
   * The older provider row is restored as a denial, not execution authority. */
  retireUnusedProviderLaunch(session: Session, attempt: import('./employee-recovery-attempt.js').EmployeeRecoveryAttempt,
    pending: ProviderLaunchPublication, last?: ProviderLaunchPublication): Promise<void> {
    return this.serializeWrite(() => {
      const original = ProviderLaunchPublication.prototype.retainedDenial.call(pending,session);
      const replacement = last ? ProviderLaunchPublication.prototype.retainedDenial.call(last,session) : undefined;
      const validate = () => {
        Session.prototype.assertUnusedProviderRetirement.call(session, attempt, this, pending, last);
        if (!this.#providerLaunchHistory.observed || !this.ownsProviderLaunchStaging(session,pending) ||
          !ProviderLaunchPublication.prototype.acknowledgedNeverClaimed.call(pending,session) || this.#providerLaunchHistory.get(session.id) !== original ||
          this.#providerLaunchOwners.get(session.id)?.deref() !== pending ||
          (last && (last === pending || !this.ownsProviderLaunchStaging(session,last))))
          throw new Error('Original unused provider intent changed');
      };
      validate();
      // Keep all live identity checks on the original state until the actual
      // writer acknowledges the projected replacement, including consuming close.
      this.acknowledgeMainState(() => {}, validate, () => {}, 'provider', before =>
        projectProviderState(before, {
          kind: 'retire-unused', sessionId: session.id, previous: original, next: replacement,
        })
      );
      ProviderLaunchPublication.prototype.consumeUnusedRetirement.call(pending,session);
      if (replacement && last) {
        this.#providerLaunchHistory.set(session.id, replacement);
        this.#providerLaunchOwners.set(session.id,new WeakRef(last));
      } else {
        this.#providerLaunchHistory.remove(session.id);
        this.#providerLaunchOwners.delete(session.id);
      }
      this.#unusedProviderRetirements.set(pending,{original,replacement,owner:last});
    });
  }

  private commitProviderLaunch(session: Session, operation: ProviderLaunchPublication, row: ProviderLaunchIntent): Promise<object> {
    return this.serializeWrite(() => {
      const requireOwner = () => {
        if (!Session.ownsPendingProviderLaunch(session, this, operation))
          throw new Error('An earlier provider launch intent remains unresolved');
        if (!operation.owns(session) || !this.#providerLaunchHistory.observed)
          throw new Error('Original provider publication owner is unavailable');
      };
      const validate = () => {
        requireOwner();
        operation.assertCurrent();
      };
      requireOwner();
      const old = this.#providerLaunchHistory.get(session.id);
      if (old && (old.owner !== row.owner || !this.#providerLaunchOwners.get(session.id)?.deref()?.permitsNextLocal(session)))
        throw new Error('An earlier provider launch intent remains unresolved');
      operation.admitWriter(session, row);
      let staged = false;
      const retain = () => {
        if (!staged) return;
        this.#providerLaunchHistory.set(session.id, row);
        this.#providerLaunchOwners.set(session.id, new WeakRef(operation));
      };
      this.acknowledgeMainState(() => {
        validate();
        staged = true;
        this.setSessionFromOwner(session, operation.snapshot());
      }, validate, retain, 'provider', () => {
        const latest = this.serializeState();
        if (latest === null) return null;
        return projectProviderState(latest, {
          kind: 'launch', sessionId: session.id, previous: old, next: row, snapshot: this.getSession(session.id)!,
        });
      });
      retain();
      // This is the only mint: every write/fsync/consuming close and final guard above succeeded.
      const acknowledgement = Object.freeze({});
      providerAcknowledgements.set(acknowledgement, { operation, subject: session, row,
        native: new (nativeOffice().OfficeProviderLaunchAcknowledgement)(),
        current: () => !this.statePublicationHeld && this.#providerLaunchHistory.observed &&
          this.#providerLaunchHistory.get(session.id) === row && this.#providerLaunchOwners.get(session.id)?.deref() === operation &&
          (session.owner ?? null) === row.owner && session.mode === row.mode });
      return acknowledgement;
    });
  }

  private loadProviderState(parsed: unknown, backup: boolean): void {
    try {
      this.#providerLaunchHistory.observeSaved((parsed as Record<string, unknown>)[PROVIDER_LAUNCH_DISK_KEY], backup);
    } catch {
      this.#providerLaunchHistory.hold();
    }
  }


  #publicationSubscribers = new Set<(status: StatePublicationStatus) => void>();

  get statePublicationHeld(): boolean { return this.#publicationUncertainty !== undefined; }

  getStatePublicationStatus(): StatePublicationStatus {
    return Object.freeze({ version: 1, kind: this.statePublicationHeld ? 'unconfirmed' : 'no-hold-observed' });
  }

  onStatePublicationHold(listener: (status: StatePublicationStatus) => void): () => void {
    this.#publicationSubscribers.add(listener);
    return () => {
      this.#publicationSubscribers.delete(listener);
    };
  }

  private assertMainPublication(): void {
    if (this.#publicationUncertainty) throw this.#publicationUncertainty;
  }
  private holdMainPublication(cause: unknown): StatePublicationUnconfirmedError {
    if (!this.#publicationUncertainty) {
      this.#publicationUncertainty = new StatePublicationUnconfirmedError(cause);
      this.saveDeb.cancel();
      const diagnostic = (message: string) => {
        // A failed diagnostic cannot replace the original private evidence or skip notices.
        try {
          console.error(message);
        } catch {
          /* original failure retained */
        }
      };
      diagnostic('[StateStore] STATE_PUBLICATION_UNCONFIRMED: main-state writes held; reconciliation required');
      const status = this.getStatePublicationStatus();
      const observerFailed = () => diagnostic('[StateStore] Publication-hold observer failed');
      for (const listener of [...this.#publicationSubscribers]) {
        try {
          void Promise.resolve(listener(status)).catch(observerFailed);
        } catch {
          observerFailed();
        }
      }
    }
    return this.#publicationUncertainty;
  }
  constructor(filePath?: string) {
    // Reverie never relocates or adopts another product's state automatically.
    this.filePath = filePath || dataPath('state.json');
    this.#mainPublication = new (nativeOffice().OfficeMainStatePublication)(resolve(this.filePath));
    this.state = this.withSessionRecords(this.load());
    this.state.config.stateFilePath = this.filePath;
  }

  /** Project native session records through the existing AppState view. */
  private withSessionRecords(state: AppState): AppState {
    const sessions = new (nativeOffice().OfficeStateSessions)();
    for (const [id, session] of Object.entries(state.sessions)) {
      sessions.set(id, JSON.stringify(session));
    }
    const records = new (nativeOffice().OfficeTabLayouts)(
      JSON.stringify(state.sessionOrder), JSON.stringify(state.tabLayouts),
    );
    this.tabRecords = records;
    Object.defineProperties(state, {
      sessions: {
        configurable: true,
        enumerable: true,
        get: () => JSON.parse(sessions.sessionsJson()) as AppState['sessions'],
      },
      sessionOrder: {
        configurable: true,
        enumerable: true,
        get: () => storedView<AppState['sessionOrder']>(records.order()),
        set: (value: AppState['sessionOrder']) => records.replaceOrder(JSON.stringify(value)),
      },
      tabLayouts: {
        configurable: true,
        enumerable: true,
        get: () => storedView<AppState['tabLayouts']>(records.tabs()),
        set: (value: AppState['tabLayouts']) => records.replaceTabs(JSON.stringify(value)),
      },
    });
    this.savedSessions = sessions;
    return state;
  }

  private _mergeWithInitialState(parsed: Partial<AppState>): AppState {
    const initial = createInitialState();
    const publicState = { ...parsed };
    Reflect.deleteProperty(publicState, PROVIDER_LAUNCH_DISK_KEY);
    return {
      ...initial,
      ...publicState,
      sessions: { ...parsed.sessions },
      tasks: { ...parsed.tasks },
      // A file is written back as it was read; a default it lacks is added last.
      config: withMissingDefaults(initial.config, parsed.config),
    };
  }

  private cancelBreakerRetry(closed: boolean): void {
    if (this.breakerRetryTimer) clearTimeout(this.breakerRetryTimer);
    this.breakerRetryTimer = undefined;
    if (closed) console.log('[StateStore] Circuit breaker CLOSED - save succeeded');
  }

  /** Count one failed save; at the threshold open the breaker and schedule its next try. */
  private recordSaveFailure(what: 'writes' | 'serialization'): void {
    const retry = this.#mainPublication.recordFailure(Date.now());
    if (!retry) return;
    if (retry.opened) {
      try {
        console.error(`[StateStore] Circuit breaker OPEN - ${what} failing repeatedly; trying again with backoff`);
      } catch {
        /* Denial remains installed. */
      }
    }
    this.scheduleBreakerRetry(retry.delayMs);
  }

  /** Unsaved state is written by itself once space returns, even when nothing else asks for a save. */
  private scheduleBreakerRetry(delayMs: number): void {
    if (this.breakerRetryTimer) clearTimeout(this.breakerRetryTimer);
    this.breakerRetryTimer = setTimeout(() => {
      this.breakerRetryTimer = undefined;
      if (!this.dirty || this.#publicationUncertainty) return;
      this.saveNowAsync().catch((err) => {
        console.error('[StateStore] Breaker retry save failed:', err);
      });
    }, delayMs);
    this.breakerRetryTimer.unref?.();
  }

  private ensureDir(): void {
    const dir = dirname(this.filePath);
    if (!existsSync(dir)) {
      // Use restrictive permissions (0o700) - owner only can read/write/traverse
      // State files may contain sensitive session data
      mkdirSync(dir, { recursive: true, mode: 0o700 });
    }
  }

  private load(): AppState {
    // Try main file first, then .bak fallback
    for (const path of [this.filePath, this.filePath + '.bak']) {
      try {
        let data: Buffer;
        try {
          data = readFileSync(path);
        } catch (error) {
          if ((error as NodeJS.ErrnoException).code !== 'ENOENT') throw error;
          if (path === this.filePath) this.#mainPublication.observeInitial();
          continue;
        }
        // Record the bytes even if parsing fails and the backup supplies the view.
        // A later read could accidentally authorize old memory over a newer writer.
        if (path === this.filePath) this.#mainPublication.observeInitial(data);
        const parsed = JSON.parse(data.toString('utf8')) as Partial<AppState>;
        this.loadProviderState(parsed, path !== this.filePath);
        const result = this._mergeWithInitialState(parsed);
        if (path !== this.filePath) {
          console.warn(`[StateStore] Recovered state from backup: ${path}`);
          this.fenceBackupCronJobs(result);
        }
        return result;
      } catch (err) {
        this.#providerLaunchHistory.hold();
        console.error(`Failed to load state from ${path}:`, err);
      }
    }
    return createInitialState();
  }

  /** Every backup restoration is uncertain. Keep current jobs/run evidence even if the backup omits them. */
  private fenceBackupCronJobs(recovered: AppState, retained?: AppState): void {
    for (const job of Object.values(retained?.cronJobs ?? {})) {
      recovered.cronJobs ??= {};
      recovered.cronJobs[job.id] = { ...job };
      for (const run of Object.values(retained?.cronJobRuns ?? {})) {
        if (run.cronJobId !== job.id) continue;
        recovered.cronJobRuns ??= {};
        recovered.cronJobRuns[run.id] = run;
      }
    }
    for (const job of Object.values(recovered.cronJobs ?? {})) {
      job.enabled = false;
      job.nextRunAt = null;
      job.recoveryUncertain = true;
      delete job.watchGeneration;
    }
  }

  /**
   * Schedules a debounced save.
   * Multiple calls within 500ms are batched into a single disk write.
   * Uses async I/O to avoid blocking the event loop.
   */
  save(): void {
    this.dirty = true;
    if (this.#publicationUncertainty) return;
    if (this.saveDeb.isPending) return; // Already scheduled
    this.saveDeb.schedule(() => {
      this.saveNowAsync().catch((err) => {
        console.error('[StateStore] Async save failed:', err);
      });
    });
  }

  /**
   * Async version of saveNow — used by the debounced save() path.
   * Uses non-blocking fs.promises to avoid blocking the event loop during
   * the debounced write cycle. For synchronous shutdown flush, use saveNow().
   *
   * Guards against concurrent execution: if a save is already in flight,
   * waits for it to complete then re-checks dirty flag before starting another.
   */
  async saveNowAsync(): Promise<void> {
    return this.serializeWrite(() => this._doSaveAsync());
  }

  /** All main-state writers share this queue, including acknowledged watcher intents. */
  private async serializeWrite<T>(write: () => T | Promise<T>): Promise<T> {
    const task = (this._saveInFlight ?? Promise.resolve()).catch(() => undefined).then(write);
    this._saveInFlight = task;
    try { return await task; }
    finally { if (this._saveInFlight === task) this._saveInFlight = null; }
  }
  /** Existing state file, not a second ledger. The callback fences current job generation at commit. */
  async commitCronWatch(mutate: () => void): Promise<void> {
    return this.serializeWrite(() =>
      this.acknowledgeMainState(
        mutate,
        () => {},
        (before) => {
          const previous = JSON.parse(before) as AppState;
          this.state.cronJobs = previous.cronJobs;
          this.state.cronJobRuns = previous.cronJobRuns;
        },
        'watcher'
      )
    );
  }
  async commitDockerPlanTarget(
    saved: AppState['sessions'][string],
    project: (before: string) => string,
    current: () => void
  ): Promise<void> {
    return this.serializeWrite(() =>
      this.acknowledgeMainState(
        () => {
          this.writeSavedSession(saved.id, saved);
        },
        current,
        (before) => {
          const previous = (JSON.parse(before) as AppState).sessions[saved.id];
          this.writeSavedSession(saved.id, previous);
        },
        'plan-target',
        project
      )
    );
  }
  /** Use the acknowledged saved-session writer for the verified replacement and its receipt. */
  async commitBoxedRecoveryAdoption(session: Session, offer: string, install: () => void, current: () => void): Promise<void> {
    return this.serializeWrite(() => {
      const root = resolve(dirname(this.filePath));
      const native = nativeOffice();
      const validate = () => {
        current();
        if (!Session.usesProviderLaunchStore(session, this) || native.officeBoxedRecoveryAdoption(root, session.id) !== offer)
          throw Error('Original boxed recovery publication changed');
      };
      validate();
      const original = this.savedSessions.get(session.id);
      if (original == null) throw Error('Original boxed recovery session is unavailable');
      const projected = native.officeProjectBoxedRecoveryAdoption(root, session.id, original, offer);
      this.acknowledgeMainState(() => {
        install();
        if (JSON.stringify(session.claudeSessionChain) !== JSON.stringify(JSON.parse(projected).claudeSessionChain))
          throw Error('The boxed recovery conversation history changed before publication');
        this.savedSessions.set(session.id, projected);
      }, validate, () => this.savedSessions.set(session.id, original), 'boxed-adoption');
    });
  }
  /** Same strict main writer as other acknowledgements. Preserve all history;
   * only deny the stopped old runtime and acknowledge its local view cleanup. */
  async commitDockerPlanSourceRetirement(
    proof: unknown,
    original: Session | undefined,
    complete: boolean,
    current: () => void
  ): Promise<void> {
    return this.serializeWrite(() => {
      const scope = requireDockerPlanSourceRetirement(proof, original);
      const validate = () => {
        requireDockerPlanSourceRetirement(proof, original);
        current();
        const saved = this.getSession(scope.oldSession);
        if (
          !saved ||
          saved.id !== scope.oldSession ||
          saved.owner !== scope.owner ||
          !dockerPlanSourceRetirementMatches(saved.docker, scope) ||
          (saved.nativePlanRetiredBy !== undefined && saved.nativePlanRetiredBy !== scope.moveId)
        )
          throw Error('The original saved source view changed');
      };
      this.acknowledgeMainState(
        () => {
          validate();
          this.writeSavedSession(scope.oldSession, {
            ...this.getSession(scope.oldSession)!,
            status: 'stopped',
            pid: null,
            providerDispatchHeld: true,
            terminalInputHeld: true,
            ...(complete ? { nativePlanRetiredBy: scope.moveId } : {}),
          });
        },
        validate,
        (before) => {
          const saved = (JSON.parse(before) as AppState).sessions[scope.oldSession];
          this.writeSavedSession(scope.oldSession, saved);
        },
        'config'
      );
    });
  }
  /** Same strict main writer. Removes ONLY a saved boxed view of a container
   * the Engine positively reported absent, the holds that view carried, and its
   * unowned `docker` launch denial. Conversation and recipe fields are kept, so
   * a later first launch resumes the same thread. The proof re-reads the
   * canonical retirement before and after publication. */
  /** Denial DATA for the preview: why this writer could not later remove the
   * session's launch denial. Reveals no row and grants nothing. */
  dockerAbsentReprovisionBlocker(
    sessionId: string,
    owner: string | undefined,
    /** The live boxed viewer that the owner's confirmed rebuild will discard.
     * Its own launch is not foreign to that rebuild; any other live launch is. */
    discardedViewer?: object
  ): string | undefined {
    const row = this.#providerLaunchHistory.get(sessionId);
    if (this.#publicationUncertainty) return 'DOCKER_REPROVISION_STATE_PUBLICATION_UNCONFIRMED';
    if (!this.#providerLaunchHistory.observed) return 'DOCKER_REPROVISION_LAUNCH_HISTORY_UNCONFIRMED';
    const live = this.#providerLaunchOwners.get(sessionId)?.deref();
    if (
      row &&
      (!DOCKER_ABSENT_LAUNCH_TRANSPORTS.includes(row.transport) ||
        (row.transport !== 'docker' && !this.getSession(sessionId)?.docker) ||
        row.owner !== (owner ?? null) ||
        (live && !(discardedViewer && live.owns(discardedViewer))))
    )
      return 'DOCKER_REPROVISION_LAUNCH_INTENT_FOREIGN';
    return undefined;
  }
  /** Whether the live launch recorded for this session is this very viewer's. */
  absentLaptopViewOwnsLaunch(viewer: { readonly id: string }): boolean {
    return this.#providerLaunchOwners.get(viewer.id)?.deref()?.owns(viewer) === true;
  }
  /** The office-side viewer of a laptop whose container the Engine positively
   * reports absent has been stopped and is being forgotten: the launch it owned
   * can no longer be in flight. Only the in-memory owner link is dropped, in
   * the same synchronous step that forgets the viewer, so no state exists in
   * which the viewer is gone and its launch still looks live. The row itself
   * stays as an unowned denial, exactly what a restarted office would load, and
   * only the canonical retirement removes it (`commitDockerAbsentReprovision`).
   * A live launch that is not this viewer's is refused and left alone. */
  releaseAbsentLaptopViewLaunch(viewer: { readonly id: string }): void {
    const live = this.#providerLaunchOwners.get(viewer.id)?.deref();
    if (!live) return;
    if (!live.owns(viewer)) throw new Error('Laptop viewer discard refused: another launch owns this session');
    this.#providerLaunchOwners.delete(viewer.id);
  }
  async commitDockerAbsentReprovision(proof: unknown): Promise<'cleared' | 'unchanged'> {
    return this.serializeWrite(() => {
      const scope = requireDockerAbsentSessionRetirement(proof);
      const refuse = (code: string): never => {
        throw new DockerEmployeeContinuationError(code);
      };
      const validate = () => {
        requireDockerAbsentSessionRetirement(proof);
        const saved = this.getSession(scope.sessionId),
          row = this.#providerLaunchHistory.get(scope.sessionId);
        if (!saved || saved.id !== scope.sessionId || saved.owner !== scope.owner || saved.remote)
          refuse('DOCKER_REPROVISION_SAVED_SESSION_REQUIRED');
        if (saved!.nativePlanRetiredBy !== undefined) refuse('DOCKER_REPROVISION_SESSION_RETIRED');
        const stale = dockerAbsentSessionReference(saved!.docker, scope);
        if (saved!.docker && !stale) refuse('DOCKER_REPROVISION_SESSION_VIEW_FOREIGN');
        if (!stale && (saved!.providerDispatchHeld || saved!.terminalInputHeld))
          refuse('DOCKER_REPROVISION_SESSION_HELD');
        if (!this.#providerLaunchHistory.observed) refuse('DOCKER_REPROVISION_LAUNCH_HISTORY_UNCONFIRMED');
        if (
          row &&
          (!DOCKER_ABSENT_LAUNCH_TRANSPORTS.includes(row.transport) ||
            (row.transport !== 'docker' && !stale) ||
            row.owner !== (scope.owner ?? null) ||
            this.#providerLaunchOwners.get(scope.sessionId)?.deref())
        )
          refuse('DOCKER_REPROVISION_LAUNCH_INTENT_FOREIGN');
      };
      validate();
      const before = this.getSession(scope.sessionId)!,
        row = this.#providerLaunchHistory.get(scope.sessionId);
      if (!before.docker && !row) return 'unchanged';
      this.acknowledgeMainState(
        () => {
          validate();
          const next = { ...this.getSession(scope.sessionId)!, status: 'stopped' as const, pid: null };
          if (next.docker) {
            delete next.docker;
            delete next.providerDispatchHeld;
            delete next.terminalInputHeld;
            delete next.viewerInputHeld;
          }
          this.writeSavedSession(scope.sessionId, next);
          this.#providerLaunchHistory.remove(scope.sessionId);
          this.#providerLaunchOwners.delete(scope.sessionId);
        },
        // After mutation only the canonical retirement remains to re-check.
        () => void requireDockerAbsentSessionRetirement(proof),
        (serialized) => {
          const saved = (JSON.parse(serialized) as AppState).sessions[scope.sessionId];
          this.writeSavedSession(scope.sessionId, saved);
          if (row) this.#providerLaunchHistory.set(scope.sessionId, row);
        },
        'config'
      );
      return 'cleared';
    });
  }
  /** Sole strict acknowledged writer, under the existing main-state queue. */
  private acknowledgeMainState(
    mutate: () => void,
    validate: () => void,
    restore: (before: string) => void,
    purpose: 'watcher' | 'provider' | 'config' | 'recovery-stopped' | 'plan-target' | 'boxed-adoption',
    projection?: (before: string) => string | null,
    recovery?: StoppedProviderWrite
  ): void {
    if (this.#publicationUncertainty) {
      if (!recovery || recovery.uncertainty !== this.#publicationUncertainty) throw this.#publicationUncertainty;
      this.assertStoppedDisk(recovery, this.stoppedDiskBytes()?.toString('utf8'));
    } else this.assertMainPublication();
    // An acknowledged write is never refused by the save breaker: it is rare, it reports its own failure to its
    // caller, and its success is the first proof that space has returned, which closes the breaker.
    validate();
    this.saveDeb.cancel();
    const before = this.serializeState();
    if (before === null) throw new Error('Acknowledged state publication unavailable');
    let published = false;
    let attempted: string | null = null;
    try {
      mutate();
      this.saveDeb.cancel();
      this.dirty = true;
      this.ensureDir();
      const json = projection ? projection(before) : this.serializeState();
      if (json === null) throw new Error('Acknowledged state publication unavailable');
      attempted = json;
      try {
        const revision = recovery?.uncertainty ? { before: recovery.before } : undefined;
        publishStateFile(this.filePath, json, this.#mainPublication, validate, revision);
      } catch (error) {
        if (purpose !== 'boxed-adoption' || !this.confirmUncertainBoxedAdoption(error, json)) throw error;
      }
      published = true;
      validate();
      this.dirty = false;
      this.confirmMainState(json);
    } catch (error) {
      restore(before);
      this.dirty = true;
      const failure = error instanceof StateFileWriteError ? error : undefined;
      const cause = Object.freeze({
        error: failure ? failure.detail : error,
        cleanupErrors: Object.freeze(failure?.cleanupErrors ?? []),
        [purpose + 'Publication']: Object.freeze({ before, attempted }),
      });
      if (published || failure?.uncertain) {
        const held = this.holdMainPublication(cause);
        if (recovery) recovery.uncertainty ??= held;
        throw held;
      }
      const message = {
        watcher: 'Watcher state commit unconfirmed; delivery held',
        provider: 'Provider launch publication unconfirmed; dispatch refused',
        config: 'Configuration publication unconfirmed; save not acknowledged',
        'recovery-stopped': 'Configuration publication unconfirmed; save not acknowledged',
        'plan-target': 'Target saved session publication unconfirmed; plan move held',
        'boxed-adoption': 'Boxed recovery publication unconfirmed; input held',
      }[purpose];
      throw new AcknowledgedStateWriteError(message, cause);
    }
  }

  /** The native worker can read the new row after a lost reply. Confirm the
   * same complete revision before restoring the console's cached old row. */
  private confirmUncertainBoxedAdoption(error: unknown, attempted: string): boolean {
    if (!(error instanceof StateFileWriteError) || !error.uncertain) return false;
    const file = resolve(this.filePath);
    if (basename(file) !== 'state.json') return false;
    try {
      return nativeOffice().officeConfirmMainStateRevision(dirname(file), attempted);
    } catch (confirmationError) {
      throw new StateFileWriteError(true, error.detail, [...error.cleanupErrors, confirmationError]);
    }
  }

  /** Compose the native saved session table with the remaining console state. */
  private assembleStateJson(): string {
    const state = this.state;
    const metadata = {
      tasks: state.tasks,
      ralphLoop: state.ralphLoop,
      config: state.config,
      [PROVIDER_LAUNCH_DISK_KEY]: this.#providerLaunchHistory.snapshot(),
      globalStats: state.globalStats || undefined,
      tokenStats: state.tokenStats || undefined,
      cronJobs: state.cronJobs || undefined,
      cronJobRuns: state.cronJobRuns || undefined,
      sessionOrder: state.sessionOrder || undefined,
      tabLayouts: state.tabLayouts,
    };
    const retainedFields = Object.fromEntries(
      Object.keys(state)
        .filter(key => key !== 'sessions' && !Object.hasOwn(metadata, key))
        .map(key => [key, Reflect.get(state, key)])
    );
    return this.savedSessions.snapshot(JSON.stringify({ ...metadata, ...retainedFields }));
  }

  private serializeState(): string | null {
    try {
      return this.assembleStateJson();
    } catch (error) {
      console.error('[StateStore] Failed to assemble main state:', error);
      this.recordSaveFailure('serialization');
      return null;
    }
  }
  private prepareOrdinarySave(): string | null {
    this.assertMainPublication();
    this.saveDeb.cancel();
    if (!this.dirty) return null;
    if (this.#mainPublication.retryHolds(Date.now())) {
      console.warn('[StateStore] Circuit breaker open - skipping save (too many consecutive failures)');
      return null;
    }
    this.ensureDir();
    return this.serializeState();
  }

  private confirmMainState(json: string): void {
    this.cancelBreakerRetry(this.#mainPublication.recordAcknowledged(json));
  }

  private failedMainSave(error: unknown): void {
    this.dirty = true;
    const failure = error instanceof StateFileWriteError ? error : undefined;
    if (failure?.uncertain) {
      throw this.holdMainPublication(Object.freeze({
        error: failure.detail,
        cleanupErrors: Object.freeze(failure.cleanupErrors),
      }));
    }
    try {
      console.error('[StateStore] Failed to write state file:', error);
    } catch {
      /* Logging cannot replace the original write outcome. */
    }
    this.recordSaveFailure('writes');
  }

  private async _doSaveAsync(): Promise<void> {
    const json = this.prepareOrdinarySave();
    if (json === null) return;
    // Clear before dispatch so edits during the native write schedule another save.
    this.dirty = false;
    try {
      await saveStateFile(this.filePath, json, this.#mainPublication);
      this.confirmMainState(json);
    } catch (error) {
      this.failedMainSave(error);
    }
  }

  /** Immediate shutdown flush with the same native transaction as a scheduled save. */
  saveNow(): void {
    this.assertMainPublication();
    // A synchronous flush must not overtake an older queued snapshot.
    if (this._saveInFlight) {
      this.save();
      return;
    }
    const json = this.prepareOrdinarySave();
    if (json === null) return;
    try {
      publishStateFile(this.filePath, json, this.#mainPublication);
      this.dirty = false;
      this.confirmMainState(json);
    } catch (error) {
      this.failedMainSave(error);
    }
  }

  /**
   * Attempt to recover state from backup file.
   * Call this if main state file is corrupt.
   */
  recoverFromBackup(): boolean {
    // This synchronous API cannot await the shared writer. Refuse rather than let an old snapshot
    // or a queued intent race the restore. A later explicit retry uses the same fence below.
    if (this._saveInFlight || this.#publicationUncertainty) return false;
    const backupPath = this.filePath + '.bak';
    try {
      if (existsSync(backupPath)) {
        const backupContent = readFileSync(backupPath, 'utf-8');
        const parsed = JSON.parse(backupContent) as Partial<AppState>;
        this.loadProviderState(parsed, true);
        const recovered = this._mergeWithInitialState(parsed);
        this.fenceBackupCronJobs(recovered, this.state);
        recovered.config.stateFilePath = this.filePath;
        this.saveDeb.cancel();
        this.state = this.withSessionRecords(recovered);
        console.log('[StateStore] Successfully recovered state from backup');
        // Reset circuit breaker after successful recovery
        this.cancelBreakerRetry(this.#mainPublication.resetRetry());
        this.save();
        return true;
      }
    } catch (err) {
      console.error('[StateStore] Failed to recover from backup:', err);
    }
    return false;
  }

  /**
   * Reset the circuit breaker (for manual intervention).
   */
  resetCircuitBreaker(): void {
    this.assertMainPublication();
    this.cancelBreakerRetry(this.#mainPublication.resetRetry());
    console.log('[StateStore] Circuit breaker manually reset');
  }

  /** Flushes any pending main state save. Call before shutdown. */
  flush(): void {
    this.saveNow();
  }

  /** Returns the full application state object. */
  getState(): AppState {
    return this.state;
  }

  /** Returns a snapshot of all saved session states keyed by session ID. */
  getSessions() {
    return this.state.sessions;
  }

  /** Returns a session state by ID, or null if not found. */
  getSession(id: string) {
    return storedView<AppState['sessions'][string]>(this.savedSessions.get(id)) ?? null;
  }

  captureBootOffer(ids: string[]): NativeSavedBootOffer {
    return this.savedSessions.captureBootOffer(ids);
  }

  planSurvivingPane(mux: MuxSession) {
    const plan = this.savedSessions.planSurvivingPane(
      mux.sessionId, JSON.stringify(mux), legacyThreadBinding(mux.mode)?.kind === 'nested-resume',
    );
    if (!plan) return;
    return {
      config: JSON.parse(plan.config) as ConstructorParameters<typeof Session>[0],
      saved: storedView<AppState['sessions'][string]>(plan.saved),
      claim: (live: LiveSessionMap) => live.claimPaneAdoption(mux.sessionId, () => this.savedSessions, plan),
    };
  }

  private writeSavedSession(id: string, session?: AppState['sessions'][string]): void {
    if (session === undefined) this.savedSessions.delete(id);
    else this.savedSessions.set(id, JSON.stringify(session));
  }

  /** Carry ONLY the retired features' saved fields forward, never stale Session private fields. */
  setSessionFromOwner(session: Session, snapshot: AppState['sessions'][string]): void {
    this.savedSessions.setFromOwner(session.id, session.owner, JSON.stringify(snapshot), Object.keys(snapshot));
    this.save();
  }

  /** The captured live registration authorizes this snapshot at the native writer. */
  publishRegisteredSnapshot(
    registration: import('./rust-front/live-session-map.js').LiveSessionSnapshotRegistration,
    session: Session,
  ): boolean {
    const saved = registration.publishSnapshot(this.savedSessions, this.snapshotForPublication(session));
    if (saved) this.save();
    return saved;
  }

  /** Sets a session state and triggers a debounced save. */
  setSession(id: string, session: AppState['sessions'][string]) {
    this.writeSavedSession(id, session);
    this.save();
  }

  captureCodexThreadRepair(id: string) {
    return this.savedSessions.captureCodexThreadRepair(id);
  }

  commitCodexThreadRepair(
    repair: NativeSavedCodexThreadRepair, profileId: string | undefined, thread: string,
  ): void {
    if (!this.statePublicationHeld && this.savedSessions.commitCodexThreadRepair(repair, profileId, thread)) {
      this.save();
    }
  }

  /** Update the pin on the same saved row used for the ownership check. */
  setSavedSessionPin(
    id: string, pinned: boolean, mayAccess: (owner: string | undefined) => boolean
  ): { pinned: boolean; pinnedAt?: number } | null {
    const observed = this.savedSessions.get(id);
    const row = storedView<AppState['sessions'][string]>(observed);
    if (observed == null || !row || !mayAccess(row.owner)) return null;
    const pinnedAt = pinned ? Date.now() : undefined;
    if (!this.savedSessions.setPin(id, observed, pinnedAt)) return null;
    this.save();
    return { pinned, pinnedAt };
  }

  /** Removes a session state and triggers a debounced save. */
  removeSession(id: string) {
    this.writeSavedSession(id);
    this.save();
  }

  /** A detached delete authorizes the same row that Rust demotes or removes. */
  retireDetachedSession(
    live: Pick<LiveSessionMap, 'retireDetached'>, id: string, mayAccess: (owner: string | undefined) => boolean
  ): DetachedSessionRetirement {
    const observed = this.savedSessions.get(id);
    const row = storedView<AppState['sessions'][string]>(observed);
    if (observed == null || !row || !mayAccess(row.owner)) return 'absent';
    this.assertMainPublication();
    const retired = live.retireDetached(id, observed, this.savedSessions);
    if (retired === 'preserved' || retired === 'removed') this.save();
    return retired;
  }

  /** Commit saved retirement together with the original live registry removal. */
  publishSessionRetirement(cleanup: import('./rust-front/live-session-map.js').LiveSessionCleanup): boolean {
    this.assertMainPublication();
    const savedChanged = cleanup.retire(this.savedSessions);
    if (savedChanged) this.save();
    return savedChanged !== undefined;
  }

  /** Publish the saved snapshot and remove the original live registration together. */
  publishCleanupSnapshot(
    cleanup: import('./rust-front/live-session-map.js').LiveSessionCleanup,
    session: Session,
    stopped: boolean,
  ): boolean {
    const saved = cleanup.publishSnapshot(this.savedSessions, this.snapshotForPublication(session), stopped);
    if (saved) this.save();
    return saved;
  }

  private snapshotForPublication(session: Session) {
    const snapshot = session.toPersistedState();
    return {
      owner: session.owner,
      json: JSON.stringify(snapshot),
      supplied: Object.keys(snapshot),
    };
  }

  planStaleSessionCleanup(excluded: ReadonlySet<string>): StaleSessionSweep {
    return this.savedSessions.planStale([...excluded]);
  }

  confirmStaleSessionCleanup(sweep: StaleSessionSweep, excluded: ReadonlySet<string>): StaleSessionSweep {
    return this.savedSessions.confirmStale(sweep, [...excluded]);
  }

  /** Delete the confirmed rows and publish the corresponding layouts in one native call. */
  commitStaleSessionCleanup(
    sweep: StaleSessionSweep,
    excluded: ReadonlySet<string>,
    layout?: { updates: Readonly<Record<string, TabLayout>>; publication: TabLayoutPublication }
  ): { cleaned: StaleSession[]; projection?: AppliedTabLayout } {
    const { cleaned, projection } = this.savedSessions.commitStale(
      sweep,
      [...excluded],
      layout ? this.tabRecords : undefined,
      layout && { layouts: JSON.stringify(layout.updates), projection: JSON.stringify(layout.publication) }
    );
    if (cleaned.length > 0) {
      console.log(`[StateStore] Cleaned up ${cleaned.length} stale session(s) from state`);
      this.save();
    }

    return { cleaned, projection: storedView<AppliedTabLayout>(projection) };
  }

  // ========== Cron Job Methods ==========

  /** Returns all scheduled jobs keyed by job ID. */
  getCronJobs(): Record<string, import('./types/cron.js').CronJob> {
    if (!this.state.cronJobs) this.state.cronJobs = {};
    return this.state.cronJobs;
  }

  /** Returns a scheduled job by ID, or null if not found. */
  getCronJob(id: string): import('./types/cron.js').CronJob | null {
    return this.state.cronJobs?.[id] ?? null;
  }

  /** Sets a scheduled job and triggers a debounced save. */
  setCronJob(id: string, job: import('./types/cron.js').CronJob): void {
    if (!this.state.cronJobs) this.state.cronJobs = {};
    this.state.cronJobs[id] = job;
    this.save();
  }

  /** Removes a scheduled job and triggers a debounced save. */
  removeCronJob(id: string): void {
    if (this.state.cronJobs) delete this.state.cronJobs[id];
    this.save();
  }

  /** Returns all scheduled job runs keyed by run ID. */
  getCronJobRuns(): Record<string, import('./types/cron.js').CronJobRun> {
    if (!this.state.cronJobRuns) this.state.cronJobRuns = {};
    return this.state.cronJobRuns;
  }

  /** Sets a scheduled job run (history record) and triggers a debounced save. */
  setCronJobRun(id: string, run: import('./types/cron.js').CronJobRun): void {
    if (!this.state.cronJobRuns) this.state.cronJobRuns = {};
    this.state.cronJobRuns[id] = run;
    this.save();
  }

  /** Removes a scheduled job run and triggers a debounced save. */
  removeCronJobRun(id: string): void {
    if (this.state.cronJobRuns) delete this.state.cronJobRuns[id];
    this.save();
  }

  /** Returns the application configuration. */
  getConfig() {
    return this.state.config;
  }

  /** Explicit configuration saves join the canonical writer and acknowledge only checked publication. */
  commitConfig(config: ConfigPatch): Promise<AppState['config']> {
    const patch = structuredClone(config);
    return this.serializeWrite(() => {
      const previous = this.state.config;
      this.acknowledgeMainState(
        () => {
          this.state.config = { ...previous, ...patch };
        },
        () => {},
        () => {
          this.state.config = previous;
        },
        'config'
      );
      // A later observer/configuration update cannot alter this acknowledgement.
      return structuredClone(this.state.config);
    });
  }

  /** Updates configuration (partial merge) and triggers a debounced save. */
  setConfig(config: Partial<AppState['config']>) {
    this.state.config = { ...this.state.config, ...config };
    this.save();
  }

  /** Returns the global tab order (ordered sessionIds), [] if unset. COD-131. */
  getSessionOrder(): string[] {
    return this.state.sessionOrder ?? [];
  }

  /** Persists the global tab order (ordered sessionIds) and triggers a debounced save. COD-131. */
  setSessionOrder(order: string[]): void {
    this.state.sessionOrder = order;
    this.save();
  }

  /** Returns an owner layout, or null before that owner has been migrated. */
  getTabLayout(owner: string): TabLayout | null {
    return storedView<TabLayout>(this.tabRecords.owner(owner)) ?? null;
  }

  /** Returns a defensive snapshot of every stored owner layout. */
  getTabLayouts(): Record<string, TabLayout> {
    return this.state.tabLayouts ?? {};
  }

  /** Validates and atomically persists one owner layout. */
  setTabLayout(owner: string, layout: TabLayout): void {
    this.tabRecords.insert(owner, JSON.stringify(layout));
    this.save();
  }

  /** Atomically publishes validated owner layouts and their latest global compatibility projection. */
  commitTabLayoutProjection(
    layouts: Readonly<Record<string, TabLayout>>,
    publication: TabLayoutPublication
  ): AppliedTabLayout {
    const savedLayouts = JSON.stringify(layouts);
    const observations = JSON.stringify(publication);
    const result = this.tabRecords.commit(savedLayouts, observations);
    this.save();
    return JSON.parse(result) as AppliedTabLayout;
  }

  /** Resets all state to initial values and saves immediately. */
  reset(): void {
    this.assertMainPublication();
    if (this._saveInFlight) throw new Error('State write is in progress; reset refused');
    this.state = this.withSessionRecords(createInitialState());
    this.state.config.stateFilePath = this.filePath;
    this.dirty = true;
    this.saveNow(); // Immediate save for reset operations
  }

  // ========== Global Stats Methods ==========

  /** Returns global stats, creating initial stats if needed. */
  getGlobalStats(): GlobalStats {
    if (!this.state.globalStats) {
      this.state.globalStats = createInitialGlobalStats();
    }
    return this.state.globalStats;
  }

  /**
   * Adds tokens and cost to global stats.
   * Call when a session is deleted to preserve its usage in lifetime stats.
   */
  addToGlobalStats(inputTokens: number, outputTokens: number, cost: number): void {
    const warning = nativeOffice().officeCheckRetiredSessionUsage(inputTokens, outputTokens, cost);
    if (warning) {
      console.warn(`[StateStore] Rejected global stats: ${warning}`);
      return;
    }

    const stats = this.getGlobalStats();
    stats.totalInputTokens += inputTokens;
    stats.totalOutputTokens += outputTokens;
    stats.totalCost += cost;
    stats.lastUpdatedAt = Date.now();
    this.save();
  }

  /** Increments the total sessions created counter. */
  incrementSessionsCreated(): void {
    const stats = this.getGlobalStats();
    stats.totalSessionsCreated += 1;
    stats.lastUpdatedAt = Date.now();
    this.save();
  }

  /**
   * Returns aggregate stats combining global (deleted sessions) + active sessions.
   * @param activeSessions Map of active session states
   */
  getAggregateStats(
    activeSessions: Record<string, { inputTokens?: number; outputTokens?: number; totalCost?: number }>
  ): {
    totalInputTokens: number;
    totalOutputTokens: number;
    totalCost: number;
    totalSessionsCreated: number;
    activeSessionsCount: number;
  } {
    const global = this.getGlobalStats();
    let activeInput = 0;
    let activeOutput = 0;
    let activeCost = 0;
    let activeCount = 0;

    for (const session of Object.values(activeSessions)) {
      activeInput += session.inputTokens ?? 0;
      activeOutput += session.outputTokens ?? 0;
      activeCost += session.totalCost ?? 0;
      activeCount++;
    }

    return {
      totalInputTokens: global.totalInputTokens + activeInput,
      totalOutputTokens: global.totalOutputTokens + activeOutput,
      totalCost: global.totalCost + activeCost,
      totalSessionsCreated: global.totalSessionsCreated,
      activeSessionsCount: activeCount,
    };
  }

  // ========== Token Stats Methods (Daily Tracking) ==========

  /** Maximum days to keep in daily history */
  private static readonly MAX_DAILY_HISTORY = 30;

  /**
   * Get or initialize token stats from state.
   */
  getTokenStats(): TokenStats {
    if (!this.state.tokenStats) {
      this.state.tokenStats = {
        daily: [],
        lastUpdated: Date.now(),
      };
    }
    return this.state.tokenStats;
  }

  /**
   * Get today's date string in YYYY-MM-DD format.
   */
  private getTodayDateString(): string {
    const now = new Date();
    return now.toISOString().split('T')[0];
  }

  /**
   * Calculate estimated cost from tokens using Claude Opus pricing.
   * Input: $15/M tokens, Output: $75/M tokens
   */
  private calculateEstimatedCost(inputTokens: number, outputTokens: number): number {
    const inputCost = (inputTokens / 1000000) * 15;
    const outputCost = (outputTokens / 1000000) * 75;
    return inputCost + outputCost;
  }

  // Track unique sessions per day for accurate session count
  private dailySessionIds: Set<string> = new Set();
  private dailySessionDate: string = '';

  /**
   * Record token usage for today.
   * Accumulates tokens to today's entry, creating it if needed.
   * @param inputTokens Input tokens to add
   * @param outputTokens Output tokens to add
   * @param sessionId Optional session ID for unique session counting
   */
  recordDailyUsage(inputTokens: number, outputTokens: number, sessionId?: string): void {
    if (inputTokens <= 0 && outputTokens <= 0) return;

    // Sanity check: reject absurdly large values (max 1M tokens per recording)
    // Claude's context window is ~200k, so 1M per recording is already very generous
    const MAX_TOKENS_PER_RECORDING = 1_000_000;
    if (inputTokens > MAX_TOKENS_PER_RECORDING || outputTokens > MAX_TOKENS_PER_RECORDING) {
      console.warn(`[StateStore] Rejected absurd token values: input=${inputTokens}, output=${outputTokens}`);
      return;
    }

    const stats = this.getTokenStats();
    const today = this.getTodayDateString();

    // Reset daily session tracking on date change
    if (this.dailySessionDate !== today) {
      this.dailySessionIds.clear();
      this.dailySessionDate = today;
    }

    // Find or create today's entry
    let todayEntry = stats.daily.find((e) => e.date === today);
    if (!todayEntry) {
      todayEntry = {
        date: today,
        inputTokens: 0,
        outputTokens: 0,
        estimatedCost: 0,
        sessions: 0,
      };
      stats.daily.unshift(todayEntry); // Add to front (most recent first)
    }

    // Accumulate tokens
    todayEntry.inputTokens += inputTokens;
    todayEntry.outputTokens += outputTokens;
    todayEntry.estimatedCost = this.calculateEstimatedCost(todayEntry.inputTokens, todayEntry.outputTokens);

    // Only increment session count for unique sessions
    if (sessionId && !this.dailySessionIds.has(sessionId)) {
      this.dailySessionIds.add(sessionId);
      todayEntry.sessions = this.dailySessionIds.size;
    }

    // Prune old entries (keep last 30 days)
    if (stats.daily.length > StateStore.MAX_DAILY_HISTORY) {
      stats.daily = stats.daily.slice(0, StateStore.MAX_DAILY_HISTORY);
    }

    stats.lastUpdated = Date.now();
    this.save();
  }

  /**
   * Get daily stats for display.
   * @param days Number of days to return (default: 30)
   * @returns Array of daily entries, most recent first
   */
  getDailyStats(days: number = 30): TokenUsageEntry[] {
    const stats = this.getTokenStats();
    return stats.daily.slice(0, days);
  }

  /** Flushes the pending save. Call before shutdown. */
  flushAll(): void {
    try {
      this.saveNow();
    } catch (err) {
      console.error('[StateStore] Error flushing main state:', err);
      console.warn('[StateStore] flushAll completed with errors - some state may not be persisted');
    }
  }
}

// Singleton instance
let storeInstance: StateStore | null = null;

/**
 * Gets or creates the singleton StateStore instance.
 * @param filePath Optional custom file path (only used on first call).
 */
export function getStore(filePath?: string): StateStore {
  if (!storeInstance) {
    storeInstance = new StateStore(filePath);
  }
  return storeInstance;
}
