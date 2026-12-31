/** Map-compatible access to native live session registrations. */
import { nativeOffice, type NativeSessionEdit, type NativeSessionSource, type NativeSessionTerminal, type NativeSessionStop, type NativeUsageUpdate } from '../owner-auth/native-module.js';
import type { Session } from '../session.js';
import type { MuxSession } from '../mux-interface.js';
import type { NativeSubagentRoster } from '../subagent-watcher.js';
import { observeModels, type ModelDisplacement, type ModelReading, type ModelUse, type NativeModelSweep } from './session-models.js';
import type { RebootAdmission, RebootRestoreEntry } from '../reboot-restore.js';
import { sessionFileLocations, type SessionFileLocations } from '../session-files.js';
import { sessionCaller, type SessionAccess, type SessionReadObservation, type SessionResponseRead } from './session-reads.js';
import type { AuthUser } from '../types/user.js';
import type { NativeSavedPaneRestore, NativeSavedSessions, NativeUsageHistory } from '../state-store.js';
import { runSessionEffects, type NativeEffectDriver, type NativeEffectTurn, type SessionEffects } from './session-effects.js';
import {
  registrationSource, sessionOwnerLimit, SessionCapacityError,
  type SessionCapacityScope, type SessionCapacityState,
} from '../session-capacity.js';

declare const sessionCleanup: unique symbol;
type NativeSessionCleanup = { readonly [sessionCleanup]: true };
declare const deletionSelection: unique symbol;
type NativeSelectedDeletion = { readonly [deletionSelection]: true };
type InternalDeletion = 'delete' | 'detach' | 'bulk-delete' | 'replace-employee';
declare const reviewedDeletion: unique symbol;
export interface NativeDeletionTicket {
  readonly [reviewedDeletion]: true;
  readonly id: string;
  readonly killing: boolean;
  readonly reason: string;
}
export type DeletionIntent = InternalDeletion | NativeDeletionTicket;
declare const savedDeletion: unique symbol;
export interface NativeSavedDeletion {
  readonly [savedDeletion]: true;
  readonly id: string;
}
export type DeletionEndpoint = { kind: 'single'; id: string } | { kind: 'bulk' };
type SessionCaller = ReturnType<typeof sessionCaller>;
export type DeletionInput = SessionCaller & { query: string; body?: string };
export interface NativeDeletionReview {
  dispatch(
    capture: (ticket: NativeDeletionTicket) => () => Promise<boolean>,
    retire: (ticket: NativeSavedDeletion) => void,
    announce: (id: string) => void,
  ): NativeDeletionDispatch;
}
export interface NativeDeletionDispatch {
  finish(): Promise<string>;
}
type NativeDeletionSelection = { selected: NativeSelectedDeletion; killing: boolean } | null | undefined;

export interface DeletionTransport {
  require(): void;
  stop(admitted: () => boolean): Promise<void>;
}

interface NativeDeletionClaim {
  cleanup: NativeSessionCleanup;
  killing: boolean;
  reason: string;
}

export interface CapturedDeletion extends NativeDeletionClaim {
  transport: DeletionTransport;
}

export interface SelectedCleanup {
  claim: LiveSessionCleanup;
  reason: string;
  killMux: boolean;
  transport: DeletionTransport;
}

declare const sessionVacancy: unique symbol;
type NativeSessionVacancy = { readonly [sessionVacancy]: true };
type RebuildSettlement = 'restored' | 'retain-held' | 'unconfirmed' | 'discard' | 'retry';
declare const paneAdoption: unique symbol;
type NativePaneAdoption = { readonly [paneAdoption]: true };
declare const fileInspection: unique symbol;
type NativeFileInspection = { readonly [fileInspection]: true };
declare const sessionRegistration: unique symbol;
type NativeSessionRegistration = { readonly [sessionRegistration]: true; current(): boolean };
interface DueSnapshot {
  slot: number;
  registration: NativeSessionRegistration;
}
type PublishSnapshot = (session: Session, registration: LiveSessionSnapshotRegistration) => void;
declare const sessionRead: unique symbol;
type NativeSessionRead = { readonly [sessionRead]: true; readonly slot: number };
declare const sessionResponse: unique symbol;
type NativeSessionResponse = { readonly [sessionResponse]: true; readonly slot: number };
interface ResponseObservation {
  id: string;
  owner?: string;
  mode: string;
  workingDir?: string;
  submitted?: number;
  resumeId?: string;
}
interface NativeStoppedPin {
  readonly _stoppedPin: unique symbol;
}
type SettingSelection =
  | { kind: 'missing' }
  | { kind: 'stopped'; pin: NativeStoppedPin }
  | { kind: 'live'; slot: number; edit: NativeSessionEdit };
type SettingTarget =
  | { kind: 'missing' }
  | { kind: 'stopped'; allowed(owner: string | undefined): boolean }
  | { kind: 'live'; session: Session; edit: NativeSessionEdit };
declare const listObservation: unique symbol;
type NativeListObservation = { readonly [listObservation]: true };
type ListRequest = { kind: 'cached'; json: string }
  | { kind: 'observe'; slots: number[]; observation: NativeListObservation };
declare const sessionListeners: unique symbol;
type NativeSessionListeners = {
  readonly [sessionListeners]: true;
  current(): boolean;
};

export type DetachedSessionRetirement = 'preserved' | 'removed' | 'absent' | 'held' | 'changed';

export interface LiveSessionListeners {
  current(): boolean;
  authorizeInstall(): boolean;
  release(): boolean;
}

export interface SessionSnapshot {
  owner: string | undefined;
  json: string;
  supplied: string[];
}

export interface LiveSessionSnapshotRegistration {
  current(): boolean;
  publishSnapshot(saved: NativeSavedSessions, snapshot: SessionSnapshot): boolean;
}

export type TranscriptObservation =
  | { kind: 'complete' | 'planMode' }
  | { kind: 'toolStart'; tool: string }
  | { kind: 'toolEnd'; tool: string; failed: boolean }
  | { kind: 'userPrompt'; text: string }
  | { kind: 'readError'; message: string };

interface TranscriptUpdate {
  watch: number;
  eventsJson: string;
}

type SessionRebuildEffect = 'register' | 'prepare' | 'listen' | 'start' | 'restore-history'
  | 'persist' | 'install-hooks' | 'seed-preamble' | 'announce';
type PaneAdoptionEffect = 'restore-saved' | 'publish' | 'listen' | 'attach' | 'record-recovery';
type SessionRemovalEffect = 'stop-guarded' | 'stop-subagents' | 'stop-session'
  | 'detach-observers' | 'remove-session-files' | 'retire' | 'remove-slot'
  | 'resolve-waits';
type CleanupLifecycleEffect = 'prepare-cleanup' | 'clear-running-intent' | 'remove-with-layout' | 'announce-removal';
type PartialSessionCleanupEffect = 'stop-guarded' | 'save-snapshot' | 'remove-slot';

interface UsageSubscription {
  readonly _usageSubscription: unique symbol;
}

interface UsageTick {
  readonly _usageTick: unique symbol;
}

interface SessionRetirement {
  changed: boolean;
  globalWarning?: string | null;
  dailyWarning?: string | null;
}

export interface NativeLiveSessions {
  beginModelSweep(rows: ModelUse[]): NativeModelSweep;
  finishModelSweep(sweep: NativeModelSweep, readings: ModelReading[], current: ModelUse[]): ModelDisplacement[];
  readonly size: number;
  get(id: string): number | null | undefined;
  selectSessionRequest(id: string, caller: SessionCaller): NativeSessionRead | null | undefined;
  selectSessionSetting(id: string, caller: SessionCaller, setting: string): SettingSelection;
  allowsStoppedPin(pin: NativeStoppedPin, owner?: string): boolean;
  sessionRequestCurrent(
    read: NativeSessionRead, caller: SessionCaller, id: string, write: boolean, owner?: string,
  ): boolean;
  waitRegistration(read: NativeSessionRead): number | null | undefined;
  selectResponse(id: string, caller: SessionCaller): NativeSessionResponse | null | undefined;
  responseCurrent(read: NativeSessionResponse, caller: SessionCaller, row: ResponseObservation): boolean;
  knownClaudeResponse(read: NativeSessionResponse, projects: string): string | null | undefined;
  rememberClaudeResponse(read: NativeSessionResponse, projects: string, conversation: string): boolean;
  readCodexResponse(read: NativeSessionResponse, home: string, siblingSubmits: number[], full: boolean): Promise<string | null | undefined>;
  selectSessionList(caller: SessionCaller): ListRequest;
  publishSessionList(observation: NativeListObservation, rows: string): string | null | undefined;
  clearSessionList(): void;
  captureRegistration(id: string): NativeSessionRegistration | null | undefined;
  scheduleSnapshot(id: string, elapsed: () => void): { take(): DueSnapshot | null | undefined } | null | undefined;
  cancelSnapshot(id: string): void;
  flushSnapshots(): DueSnapshot[];
  publishRegisteredSnapshot(
    registration: NativeSessionRegistration, saved: NativeSavedSessions, snapshot: SessionSnapshot,
  ): boolean;
  capacity(owner?: string, configuredLimit?: number): SessionCapacityState;
  register(id: string, replacing: boolean, source: NativeSessionSource): number;
  startUsageSampling(listener: (tick: UsageTick) => void): UsageSubscription;
  stopUsageSampling(subscription: UsageSubscription): void;
  recordUsageSample(tick: UsageTick, history: NativeUsageHistory, now: number): NativeUsageUpdate | null | undefined;
  remove(id: string): number | null | undefined;
  claimVacancy(id: string): NativeSessionVacancy | null | undefined;
  admitRebuildWorkspace(vacancy: NativeSessionVacancy, entry: string, limit?: number): RebootAdmission;
  rebuildWorkspaceCurrent(vacancy: NativeSessionVacancy): boolean;
  rebuildCurrent(vacancy: NativeSessionVacancy, ownerCurrent: boolean, offerCurrent: boolean): boolean;
  reserveRebuild(vacancy: NativeSessionVacancy): NativeEffectDriver<SessionRebuildEffect> | null | undefined;
  authorizeRebuildTurn(
    vacancy: NativeSessionVacancy, turn: NativeEffectTurn<SessionRebuildEffect>, ownerCurrent: boolean, offerCurrent: boolean,
  ): boolean;
  settleRebuild(vacancy: NativeSessionVacancy, providerHeld: boolean, ownerCurrent: boolean | undefined): RebuildSettlement;
  finishRebuildDiscard(vacancy: NativeSessionVacancy, confirmed: boolean): 'retry' | 'unconfirmed';
  vacancyCurrent(vacancy: NativeSessionVacancy): boolean;
  vacancyPublished(vacancy: NativeSessionVacancy): boolean;
  publishVacancy(vacancy: NativeSessionVacancy, source: NativeSessionSource): number | null | undefined;
  publishNew(vacancy: NativeSessionVacancy, configuredLimit: number | undefined, source: NativeSessionSource):
    { slot?: number; refusal?: SessionCapacityState };
  releaseVacancy(vacancy: NativeSessionVacancy): boolean;
  selectPaneRestores(survivors: string[], registered: string[]): number[] | null | undefined;
  claimPaneAdoption(saved: NativeSavedSessions, plan: NativeSavedPaneRestore): NativePaneAdoption | null | undefined;
  paneAdoptionUnregistered(adoption: NativePaneAdoption, saved: NativeSavedSessions, admitted: boolean): boolean;
  paneAdoptionRegistered(adoption: NativePaneAdoption, paneCurrent: boolean): boolean;
  reservePaneAdoption(adoption: NativePaneAdoption): NativeEffectDriver<PaneAdoptionEffect> | null | undefined;
  authorizePaneAdoptionTurn(
    adoption: NativePaneAdoption, saved: NativeSavedSessions,
    turn: NativeEffectTurn<PaneAdoptionEffect>, paneCurrent: boolean,
  ): boolean;
  publishPaneAdoption(adoption: NativePaneAdoption, saved: NativeSavedSessions, admitted: boolean, source: NativeSessionSource): number | null | undefined;
  releasePaneAdoption(adoption: NativePaneAdoption): boolean;
  beginListenerSetup(id: string): { id: number; claim?: NativeSessionListeners } | null | undefined;
  authorizeListenerInstall(listeners: NativeSessionListeners): boolean;
  finishListenerSetup(listeners: NativeSessionListeners, installed: boolean): void;
  listenerSetupOpen(): boolean;
  stopListenerSetup(): void;
  releaseListeners(listeners: NativeSessionListeners): boolean;
  cleanupPending(id: string): boolean;
  protectsSavedRecord(id: string): boolean;
  inspectSessionFiles(
    claim: NativeSessionCleanup,
    saved: NativeSavedSessions,
    roots: SessionFileLocations,
    probed?: string
  ): Promise<NativeFileInspection>;
  retireSessionFiles(
    claim: NativeSessionCleanup,
    saved: NativeSavedSessions,
    inspection: NativeFileInspection
  ): Promise<void>;
  claimCleanup(id: string, killing: boolean): NativeSessionCleanup | null | undefined;
  reviewSessionDeletion(id: string, input: DeletionInput, saved: NativeSavedSessions): NativeDeletionReview;
  reviewBulkDeletion(input: DeletionInput): NativeDeletionReview;
  bindDeletion(ticket: NativeDeletionTicket, terminal: NativeSessionTerminal, multiplexed: boolean): NativeDeletionSelection;
  selectDeletion(
    terminal: NativeSessionTerminal,
    intent: InternalDeletion, multiplexed: boolean,
  ): NativeDeletionSelection;
  claimDeletion(selected: NativeSelectedDeletion, terminal: NativeSessionTerminal, admitted: boolean):
    (NativeDeletionClaim & { stop: NativeSessionStop }) | null | undefined;
  cleanupCurrent(claim: NativeSessionCleanup): boolean;
  cleanupPublished(claim: NativeSessionCleanup): boolean;
  beginRemoval(claim: NativeSessionCleanup, guarded: boolean, pinned: boolean): boolean | null | undefined;
  reserveCleanupLifecycle(claim: NativeSessionCleanup): NativeEffectDriver<CleanupLifecycleEffect> | null | undefined;
  authorizeCleanupTurn(claim: NativeSessionCleanup, turn: NativeEffectTurn<CleanupLifecycleEffect>): boolean;
  reservePartialCleanupDriver(claim: NativeSessionCleanup, saved: boolean):
    NativeEffectDriver<PartialSessionCleanupEffect> | null | undefined;
  reserveRemovalDriver(claim: NativeSessionCleanup): NativeEffectDriver<SessionRemovalEffect> | null | undefined;
  authorizeRemovalTurn(
    claim: NativeSessionCleanup, turn: NativeEffectTurn<SessionRemovalEffect | PartialSessionCleanupEffect>, roster?: NativeSubagentRoster,
  ): boolean;
  publishCleanup(claim: NativeSessionCleanup): { removedSlot?: number | null } | null | undefined;
  publishRetiringCleanup(claim: NativeSessionCleanup, saved: NativeSavedSessions, history: NativeUsageHistory, now: number):
    (SessionRetirement & { removedSlot?: number | null }) | null | undefined;
  retireSavedDeletion(ticket: NativeSavedDeletion, saved: NativeSavedSessions): DetachedSessionRetirement;
  publishCleanupSnapshot(claim: NativeSessionCleanup, saved: NativeSavedSessions, snapshot: SessionSnapshot, stopped: boolean):
    { removedSlot?: number | null } | null | undefined;
  releaseCleanup(claim: NativeSessionCleanup): boolean;
  clearCleanups(): void;
  watchTranscript(id: string, path: string, listener: (update: TranscriptUpdate) => void): void;
  transcriptWatchCurrent(id: string, watch: number): boolean;
  transcriptPath(id: string): string | null | undefined;
  stopTranscript(id: string): void;
  stopTranscriptWatches(): void;
  clear(): void;
  next(slot: number): { id: string; slot: number } | null | undefined;
}

export interface LiveSessionCleanup {
  current(): boolean;
  published(): boolean;
  beginRemoval(guarded: boolean, pinned: boolean): boolean | null | undefined;
  runLifecycle(assertCurrent: () => void, effects: SessionEffects<CleanupLifecycleEffect>): Promise<boolean>;
  runPartialCleanup(saved: boolean, assertCurrent: () => void, effects: SessionEffects<PartialSessionCleanupEffect>):
    Promise<boolean>;
  runRemoval(assertCurrent: () => void, effects: SessionEffects<SessionRemovalEffect>, roster: NativeSubagentRoster): Promise<boolean>;
  publish(): boolean;
  retireFiles(currentSaved: () => NativeSavedSessions, probed: string | undefined): Promise<void>;
  retire(saved: NativeSavedSessions, history: NativeUsageHistory): SessionRetirement | undefined;
  publishSnapshot(saved: NativeSavedSessions, snapshot: SessionSnapshot, stopped: boolean): boolean;
  release(): boolean;
}

export interface LiveSessionVacancy {
  current(): boolean;
  published(): boolean;
  admitRebuildWorkspace(entry: RebootRestoreEntry): RebootAdmission;
  rebuildWorkspaceCurrent(): boolean;
  rebuildCurrent(ownerCurrent: boolean, offerCurrent: boolean): boolean;
  runRebuild(ownerCurrent: () => boolean, offerCurrent: () => boolean, effects: SessionEffects<SessionRebuildEffect>): Promise<boolean>;
  settleRebuild(providerHeld: boolean, ownerCurrent: boolean | undefined): RebuildSettlement;
  finishRebuildDiscard(confirmed: boolean): 'retry' | 'unconfirmed';
  publish(session: Session, capacity?: SessionCapacityScope): boolean;
  release(): boolean;
}

export class LiveSessionMap implements Map<string, Session> {
  readonly [Symbol.toStringTag] = 'Map';
  private readonly records = new (nativeOffice().OfficeLiveSessions)();
  // Keep Session objects in the JavaScript heap so collection can see their
  // references back to the WebServer. Slots and their lifetime come from Rust.
  private readonly projections = new Map<number, Session>();
  private readonly listenerEffects = new Map<number, Promise<void>>();

  capacity(owner?: string): SessionCapacityState {
    return this.records.capacity(owner, sessionOwnerLimit());
  }

  get size(): number {
    return this.records.size;
  }

  get(id: string): Session | undefined {
    const slot = this.records.get(id);
    return slot == null ? undefined : this.projections.get(slot);
  }

  has(id: string): boolean {
    return this.records.get(id) != null;
  }

  private projection(slot: number): Session {
    const session = this.projections.get(slot);
    if (!session) throw new Error('Live session registration has no console projection');
    return session;
  }

  private selectRequest(id: string, user: () => AuthUser) {
    const read = this.records.selectSessionRequest(id, sessionCaller(user()));
    if (!read) return;
    const session = this.projection(read.slot);
    // All observations run before Rust checks the registration for this turn.
    const check = (write: boolean) =>
      this.records.sessionRequestCurrent(read, sessionCaller(user()), session.id, write, session.owner);
    if (!check(false)) return;
    return { read, session, current: () => check(false), writable: () => check(true) };
  }

  captureRead(id: string, user: () => AuthUser): SessionAccess | undefined {
    const selected = this.selectRequest(id, user);
    if (!selected) return;
    const { session, current, writable, read } = selected;
    return {
      session, current, writable,
      waitRegistration: () => current() ? this.records.waitRegistration(read) ?? undefined : undefined,
    };
  }

  readSession<T>(id: string, user: AuthUser, observe: (session: Session) => T): T | undefined {
    const read = this.captureRead(id, () => user);
    if (!read) return;
    const row = observe(read.session);
    return read.current() ? row : undefined;
  }

  selectSetting(id: string, user: AuthUser, setting: string): SettingTarget {
    const target = this.records.selectSessionSetting(id, sessionCaller(user), setting);
    switch (target.kind) {
      case 'missing': return target;
      case 'stopped': return { kind: 'stopped', allowed: owner => this.records.allowsStoppedPin(target.pin, owner) };
      case 'live': return { kind: 'live', session: this.projection(target.slot), edit: target.edit };
    }
  }

  readResponse(id: string, user: () => AuthUser): SessionResponseRead | undefined {
    const read = this.records.selectResponse(id, sessionCaller(user()));
    if (!read) return;
    const session = this.projection(read.slot);
    const current = () => {
      const row = {
        id: session.id, owner: session.owner, mode: session.mode, workingDir: session.workingDir,
        submitted: session.lastSubmitAt, resumeId: session.codexConfig?.resumeSessionId,
      };
      return this.records.responseCurrent(read, sessionCaller(user()), row);
    };
    if (!current()) return;
    return {
      session,
      current,
      known: projects => current() ? this.records.knownClaudeResponse(read, projects) : undefined,
      remember: (projects, conversation) => current() && this.records.rememberClaudeResponse(read, projects, conversation),
      codex: (home, siblingSubmits, full) => current()
        ? this.records.readCodexResponse(read, home, siblingSubmits, full) : Promise.resolve(undefined),
    };
  }

  readList(user: AuthUser | undefined, observe: (session: Session) => SessionReadObservation): string {
    // Internal snapshots have no HTTP identity and include the whole Office.
    const caller = user ? sessionCaller(user) : { username: '', admin: false, multiUser: false };
    // An observer can synchronously invalidate a selection. Re-read once
    // with the current registration set and never return a partial list.
    for (let attempt = 0; attempt < 2; attempt++) {
      const selected = this.records.selectSessionList(caller);
      if (selected.kind === 'cached') return selected.json;
      const sessions = selected.slots.map(slot => this.projection(slot));
      const rows = sessions.map(session => observe(session));
      const json = this.records.publishSessionList(selected.observation, JSON.stringify(rows));
      if (json != null) return json;
    }
    throw new Error('The session list changed during projection');
  }

  clearSessionList(): void {
    this.records.clearSessionList();
  }

  watchTranscript(id: string, path: string, publish: (event: TranscriptObservation, current: () => boolean) => void): void {
    this.records.watchTranscript(id, path, ({ watch, eventsJson }) => {
      const current = () => this.records.transcriptWatchCurrent(id, watch);
      const events: TranscriptObservation[] = JSON.parse(eventsJson);
      for (const event of events) {
        if (!current()) break;
        publish(event, current);
      }
    });
  }

  transcriptPath(id: string): string | null {
    return this.records.transcriptPath(id) ?? null;
  }

  stopTranscript(id: string): void {
    this.records.stopTranscript(id);
  }

  stopTranscriptWatches(): void {
    this.records.stopTranscriptWatches();
  }

  async observeWakeTerminal(id: string) {
    const session = this.get(id);
    if (!session) return () => 'changed' as const;
    return session.observeWakeTerminal(this.captureRegistration(session));
  }

  captureRegistration(session: Session): () => boolean {
    const registration = this.registrationOf(session);
    return () => registration?.current() === true;
  }

  captureSnapshotRegistration(session: Session): LiveSessionSnapshotRegistration | undefined {
    const registration = this.registrationOf(session);
    return registration == null ? undefined : this.snapshotBinding(session, registration);
  }

  private snapshotBinding(session: Session, registration: NativeSessionRegistration): LiveSessionSnapshotRegistration {
    const owner = session.owner;
    return {
      current: () => session.owner === owner && registration.current(),
      publishSnapshot: (saved, snapshot) => session.owner === owner && snapshot.owner === owner
        && this.records.publishRegisteredSnapshot(registration, saved, snapshot),
    };
  }

  scheduleSnapshot(session: Session, publish: PublishSnapshot): void {
    const id = session.id;
    if (this.get(id) !== session) return;
    const alarm = this.records.scheduleSnapshot(id, () => {
      const due = alarm?.take();
      if (due) this.publishSnapshot(due, publish);
    });
  }

  cancelSnapshot(id: string): void {
    this.records.cancelSnapshot(id);
  }

  flushSnapshots(publish: PublishSnapshot): void {
    for (const due of this.records.flushSnapshots()) this.publishSnapshot(due, publish);
  }

  private publishSnapshot({ slot, registration }: DueSnapshot, publish: PublishSnapshot): void {
    if (!registration.current()) return;
    const session = this.projection(slot);
    const binding = this.snapshotBinding(session, registration);
    if (binding.current()) publish(session, binding);
  }

  private registrationOf(session: Session) {
    const id = session.id;
    return this.get(id) === session ? this.records.captureRegistration(id) : undefined;
  }

  inspectModels() {
    const { rows, sources } = observeModels(this.values());
    const sweep = this.records.beginModelSweep(rows);
    const selections = new Map(sources.map(session => [session, session.captureRuntimeSelection()]));
    return {
      endpoints: sweep.endpoints,
      finish: (readings: ModelReading[], publish: (notice: ModelDisplacement & { sessionName: string }) => void) => {
        const sameRuntime = (session: Session) => selections.get(session)?.() && this.get(session.id) === session;
        const current = observeModels(sources.filter(sameRuntime));
        for (const notice of this.records.finishModelSweep(sweep, readings, current.rows)) {
          const session = this.get(notice.sessionId);
          if (session && sameRuntime(session)) publish({ ...notice, sessionName: session.name });
        }
      },
    };
  }

  startUsageSampling(history: () => NativeUsageHistory, save: (update: NativeUsageUpdate) => void): () => void {
    const subscription = this.records.startUsageSampling(tick => {
      try {
        const update = this.records.recordUsageSample(tick, history(), Date.now());
        if (update) save(update);
      } catch (error) {
        console.error('[sessions] Failed to record daily usage', error);
      }
    });
    return () => this.records.stopUsageSampling(subscription);
  }

  set(id: string, session: Session): this {
    const previous = this.get(id);
    const slot = this.records.register(id, previous !== undefined && previous !== session, registrationSource(id, session));
    this.projections.set(slot, session);
    return this;
  }

  claimVacancy(id: string): LiveSessionVacancy | undefined {
    const vacancy = this.records.claimVacancy(id);
    if (!vacancy) return;
    return {
      current: () => this.records.vacancyCurrent(vacancy),
      published: () => this.records.vacancyPublished(vacancy),
      admitRebuildWorkspace: entry => this.records.admitRebuildWorkspace(vacancy, JSON.stringify(entry), sessionOwnerLimit()),
      rebuildWorkspaceCurrent: () => this.records.rebuildWorkspaceCurrent(vacancy),
      rebuildCurrent: (ownerCurrent, offerCurrent) => this.records.rebuildCurrent(vacancy, ownerCurrent, offerCurrent),
      runRebuild: (ownerCurrent, offerCurrent, effects) => runSessionEffects(
        this.records.reserveRebuild(vacancy),
        turn => this.records.authorizeRebuildTurn(vacancy, turn, ownerCurrent(), offerCurrent()),
        effects,
      ),
      settleRebuild: (providerHeld, ownerCurrent) => this.records.settleRebuild(vacancy, providerHeld, ownerCurrent),
      finishRebuildDiscard: confirmed => this.records.finishRebuildDiscard(vacancy, confirmed),
      publish: (session, capacity) => {
        if (session.id !== id) return false;
        const source = registrationSource(id, session);
        const publication = capacity
          ? this.records.publishNew(vacancy, capacity === 'owner' ? sessionOwnerLimit() : undefined, source)
          : { slot: this.records.publishVacancy(vacancy, source) };
        if ('refusal' in publication && publication.refusal) throw new SessionCapacityError(publication.refusal);
        const slot = publication.slot;
        if (slot == null) return false;
        this.projections.set(slot, session);
        return true;
      },
      release: () => this.records.releaseVacancy(vacancy),
    };
  }

  selectPaneRestores(survivors: string[], registered: MuxSession[]): MuxSession[] {
    const selected = this.records.selectPaneRestores(survivors, registered.map(pane => pane.sessionId));
    if (!selected) throw new Error('The mux registry changed during reconciliation');
    return selected.map(index => registered[index]!);
  }

  claimPaneAdoption(id: string, saved: () => NativeSavedSessions, plan: NativeSavedPaneRestore) {
    const adoption = this.records.claimPaneAdoption(saved(), plan);
    if (!adoption) return;
    return {
      unregistered: (admitted: boolean) => this.records.paneAdoptionUnregistered(adoption, saved(), admitted),
      registered: (paneCurrent: boolean) => this.records.paneAdoptionRegistered(adoption, paneCurrent),
      run: (paneCurrent: () => boolean, effects: SessionEffects<PaneAdoptionEffect>) =>
        runSessionEffects(this.records.reservePaneAdoption(adoption),
          turn => this.records.authorizePaneAdoptionTurn(adoption, saved(), turn, paneCurrent()), effects),
      publish: (session: Session, admitted: boolean) => {
        if (session.id !== id) return false;
        const slot = this.records.publishPaneAdoption(adoption, saved(), admitted, registrationSource(id, session));
        if (slot == null) return false;
        this.projections.set(slot, session);
        return true;
      },
      release: () => this.records.releasePaneAdoption(adoption),
    };
  }

  cleanupPending(id: string): boolean {
    return this.records.cleanupPending(id);
  }

  protectsSavedRecord(id: string): boolean {
    return this.records.protectsSavedRecord(id);
  }

  retireDetached(ticket: NativeSavedDeletion, saved: NativeSavedSessions): DetachedSessionRetirement {
    return this.records.retireSavedDeletion(ticket, saved);
  }

  async wireListeners(session: Session, install: (claim: LiveSessionListeners) => Promise<boolean>): Promise<void> {
    if (this.get(session.id) !== session) return;
    const setup = this.records.beginListenerSetup(session.id);
    if (!setup) return;
    const { id, claim } = setup;
    if (!claim) return this.listenerEffects.get(id);
    const listeners = {
      current: () => claim.current(),
      authorizeInstall: () => this.records.authorizeListenerInstall(claim),
      release: () => this.records.releaseListeners(claim),
    };
    const ready = Promise.resolve().then(async () => {
      let installed = false;
      try {
        installed = claim.current() && await install(listeners);
      } finally {
        this.records.finishListenerSetup(claim, installed);
        this.listenerEffects.delete(id);
      }
    });
    this.listenerEffects.set(id, ready);
    return ready;
  }

  listenerSetupOpen(): boolean {
    return this.records.listenerSetupOpen();
  }

  stopListenerSetup(): void {
    this.records.stopListenerSetup();
    this.listenerEffects.clear();
  }

  claimCleanup(id: string, killing: boolean): LiveSessionCleanup | undefined {
    return this.bindCleanup(this.records.claimCleanup(id, killing));
  }

  reviewDeletion(endpoint: DeletionEndpoint, input: DeletionInput, saved: NativeSavedSessions): NativeDeletionReview {
    return endpoint.kind === 'bulk'
      ? this.records.reviewBulkDeletion(input)
      : this.records.reviewSessionDeletion(endpoint.id, input, saved);
  }

  selectDeletion(session: Session, intent: DeletionIntent): (admitted: boolean) => SelectedCleanup | undefined {
    const select = session.captureDeletion(this.records, intent);
    return (admitted) => {
      const selected = select(admitted);
      if (!selected) return;
      const claim = this.bindCleanup(selected.cleanup);
      if (!claim) throw new Error('Session cleanup required: native reservation is unavailable');
      return { claim, reason: selected.reason, killMux: selected.killing, transport: selected.transport };
    };
  }

  private bindCleanup(claim: NativeSessionCleanup | null | undefined): LiveSessionCleanup | undefined {
    if (!claim) return;
    return {
      current: () => this.records.cleanupCurrent(claim),
      published: () => this.records.cleanupPublished(claim),
      beginRemoval: (guarded, pinned) => this.records.beginRemoval(claim, guarded, pinned),
      runLifecycle: (assertCurrent, effects) => runSessionEffects(this.records.reserveCleanupLifecycle(claim), turn => {
        assertCurrent();
        return this.records.authorizeCleanupTurn(claim, turn);
      }, effects),
      runPartialCleanup: (saved, assertCurrent, effects) => runSessionEffects(
        this.records.reservePartialCleanupDriver(claim, saved),
        turn => {
          assertCurrent();
          return this.records.authorizeRemovalTurn(claim, turn);
        },
        effects,
      ),
      runRemoval: (assertCurrent, effects, roster) => runSessionEffects(this.records.reserveRemovalDriver(claim), turn => {
        assertCurrent();
        return this.records.authorizeRemovalTurn(claim, turn, roster);
      }, effects),
      publish: () => {
        const publication = this.records.publishCleanup(claim);
        if (!publication) return false;
        if (publication.removedSlot != null) this.projections.delete(publication.removedSlot);
        return true;
      },
      retireFiles: async (currentSaved, probed) => {
        const roots = sessionFileLocations();
        const inspection = await this.records.inspectSessionFiles(claim, currentSaved(), roots, probed);
        return this.records.retireSessionFiles(claim, currentSaved(), inspection);
      },
      retire: (saved, history) => {
        const publication = this.records.publishRetiringCleanup(claim, saved, history, Date.now());
        if (!publication) return undefined;
        if (publication.removedSlot != null) this.projections.delete(publication.removedSlot);
        return publication;
      },
      publishSnapshot: (saved, snapshot, stopped) => {
        const publication = this.records.publishCleanupSnapshot(claim, saved, snapshot, stopped);
        if (!publication) return false;
        if (publication.removedSlot != null) this.projections.delete(publication.removedSlot);
        return true;
      },
      release: () => this.records.releaseCleanup(claim),
    };
  }

  clearCleanups(): void {
    this.records.clearCleanups();
  }

  delete(id: string): boolean {
    const slot = this.records.remove(id);
    if (slot == null) return false;
    this.projections.delete(slot);
    return true;
  }

  clear(): void {
    this.records.clear();
    this.projections.clear();
  }

  *entries(): MapIterator<[string, Session]> {
    let cursor = 0;
    for (;;) {
      const row = this.records.next(cursor);
      if (!row) return;
      cursor = row.slot;
      yield [row.id, this.projection(row.slot)];
    }
  }

  *keys(): MapIterator<string> {
    for (const [id] of this.entries()) yield id;
  }

  *values(): MapIterator<Session> {
    for (const [, session] of this.entries()) yield session;
  }

  [Symbol.iterator](): MapIterator<[string, Session]> {
    return this.entries();
  }

  forEach(callback: (session: Session, id: string, map: Map<string, Session>) => void, thisArg?: unknown): void {
    for (const [id, session] of this) callback.call(thisArg, session, id, this);
  }
}
