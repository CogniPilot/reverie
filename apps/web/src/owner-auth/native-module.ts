import { realpathSync } from 'node:fs';
import { createRequire } from 'node:module';
import { delimiter, dirname, join, resolve } from 'node:path';
import { isExecutableRegularFile } from '../utils/executable-file.js';
import { ownerNativeBinary } from './native-store.js';
import type {
  AssignmentGoal, ContextResetCause, GoalBilling, GoalIndicator, GoalPlan, GoalPlanInput, GoalResumeRecord, GoalStallInput,
} from '../assignment-goal-policy.js';
import type { AssignmentCard } from '../board-types.js';
import type { BoardPermissionFlags, EffectiveBoardPermissions } from '../board-permissions.js';
import type { NativePendingDeliveries } from '../chatroom-pending-delivery.js';
import type { NativeBackgroundTasks } from '../task-tracker.js';
import type { NativeBashObserver } from '../bash-tool-parser.js';
import type { RebootEvidence, RebootRestoreRejection } from '../reboot-restore.js';
import type { NativeSavedSessions, NativeTabLayouts } from '../state-store.js';
import type { NativeRebootPlan } from '../web/reboot-restore-registry.js';
import type { NativeLiveSessions } from '../rust-front/live-session-map.js';
import type { NativeLimitResume, NativeTokenMaintenance } from '../session-auto-ops.js';
import type { NativeRuntimeFlights, RestartEvidence } from '../session-restart-policy.js';
import type { NativeSubagentSources, SubagentDirectory } from '../subagent-watcher.js';
import type { ChatMessage, ChatRoom } from '../chatroom-store.js';
import type { PaneExit, SessionColor, SessionNameSource } from '../types/index.js';
import type { PaneLiveness } from '../signal-target.js';
import type { UsageLimitDetection } from '../usage-limit-patterns.js';
import type { ModelLimitReading } from '../employee-model-policy.js';
import type { SubscriptionProfile } from '../subscription-profiles.js';
import type { ScreenLimit } from '../plan-limit-policy.js';
import type { MuxSession } from '../mux-interface.js';
import type { FirstRunScanEnd, FirstRunScanLimits, FirstRunScanStep, StartupScreenStatus } from '../session-first-run-screens.js';
import type { DockerWorkerGpu } from '../docker-worker-gpu.js';
import type { DockerTaskFailure } from '../docker-continuation-task.js';
import type { NativeSessionWaits, ParsedWaitSignals, WaitSignal } from '../web/session-wait-registry.js';
import type { ApprovalItem, ApprovalResolution } from '../web/approval-inbox.js';
import type {
  ProviderHoldClaim, ProviderHoldReconciliation, ProviderPresenceSource,
  ProviderScreenEvidence,
} from '../provider-hold-reconcile.js';

export interface SessionReadBuffers {
  terminalBufferSize: number;
  textOutputSize: number;
  messageCount: number;
  maxTerminalBuffer: number;
  maxTextOutput: number;
  maxMessages: number;
}

interface SessionReadObservation {
  claudeSessionId: string | null;
  isWorking: boolean;
  watching: string | null;
  paneDialog: string | null;
  lastPromptTime: number;
  taskStats: object;
  taskTree: object[];
}

type NativeUsageProfile = Pick<SubscriptionProfile, 'id' | 'provider' | 'configDir'>;

interface NativeScreenOptions {
  composerMark?: string;
  composerGlyph?: string;
  askCrossAccount: boolean;
}

interface NativeFirstRunScan {
  arm(now: number): void;
  attached(): void;
  carried(): boolean;
  readonly shortOfComposer: boolean;
  composerSeen(): void;
  claimShape(id: string): boolean;
  readonly active: boolean;
  readonly endReason: FirstRunScanEnd | null | undefined;
  disarm(): void;
  due(now: number): boolean;
  answering(id: string, now: number): boolean;
  read(now: number, screen: string, options: NativeScreenOptions): FirstRunScanStep;
  startup(now: number, screen: string, options: NativeScreenOptions): StartupScreenStatus | null | undefined;
  observeDecision(now: number, scope: string | undefined, screen: string | undefined,
    options: NativeScreenOptions, boxedReport?: string): import('../session-first-run-screens.js').DecisionAge | null | undefined;
  refund(id: string): void;
}

/** A failure of the Rust experts store in the console's words. `uncertain`: the write may have reached the disk. */
export interface NativeExpertsProblem {
  status: number;
  message: string;
  uncertain: boolean;
}

export interface NativePlanMoveJournalLock {
  tryAcquire(): boolean;
  check(): void;
  read(): Promise<NativePlanMoveJournalRevision>;
  readCompany(): Promise<NativePlanMoveJournalRevision>;
  archiveSettled(
    observed: readonly NativePlanMoveRetentionObservation[], activity: NativePlanMoveActivity
  ): Promise<string[]>;
  close(): void;
}

export interface NativePlanMoveJournalRevision {
  wire(): string | null | undefined;
  reserveDocker(wire: string, capacity: NativePlanMoveCapacity): Promise<{
    requiresDisjointAdmission(): boolean;
    stage(): Promise<NativePlanMoveJournalDraft | null | undefined>;
  }>;
  stageDockerEdit(
    id: string, expected: string, command: string, capacity: NativePlanMoveCapacity
  ): Promise<NativePlanMoveJournalDraft | null | undefined>;
  prepare(wire: string): Promise<NativePlanMoveJournalDraft>;
}

export interface NativePlanMoveJournalDraft {
  wire(): string;
  reservedRow(): string | null | undefined;
  publish(lock: NativePlanMoveJournalLock): Promise<void>;
  issued(): boolean;
  discard(): Promise<void> | null | undefined;
}

export interface NativeCrossAccountCopyStep {
  screen: string;
  label: string;
  selection: string;
  key: string;
}

export interface NativePlanSourceProof {
  wire(): string;
  check(row: string, binding: string, now: number): { current: boolean; expiredAgeMs?: number | null };
  revoke(): void;
  revoked(): boolean;
}

export interface NativePlanSourceRead {
  action: 'inspect' | 'worker-client' | 'native-init' | 'provider';
  arguments: string[];
}

export interface NativePlanSourceCapture {
  matches(row: string, binding: string): boolean;
  observe(force: boolean, started: number, read: (command: NativePlanSourceRead) => Promise<string | null>): Promise<NativePlanSourceProof>;
}

export type NativePlanStopEffect =
  | { action: 'retain-storage' }
  | { action: 'publish'; before: string; after: string; deadline: number }
  | { action: 'stop'; arguments: string[]; deadline: number };

export interface NativePlanMoveCapacity {
  budget(wire: string): string | null | undefined;
}

export interface NativePlanMoveIntent {
  digest(): string;
  matchesRecord(wire: string, owner?: string): boolean;
  purposeRefusal(): string | null | undefined;
  sourceMatchesBeforeLaunch(snapshot: string): boolean;
  prepareSeed(requestDigest: string, evidence: string, account: NativePlanAccountSnapshot): string;
}

export interface NativePlanAccountSnapshot {
  available(): boolean;
  revoke(): void;
  require(): void;
  matchesSelection(wire: string): boolean;
  rootIdentity(): string;
  descriptor(): string;
  authText(): string;
  close(): void;
}

export interface NativePlanMoveRetentionObservation {
  id: string;
  phase: import('../plan-move.js').PlanMovePhase;
}

export interface NativePlanAbandonmentKey {
  id: string;
  employee: string;
  owner: string | undefined;
}

export interface NativePlanAbandonmentRecord {
  key: NativePlanAbandonmentKey;
  requestDigest: string | undefined;
  phase: import('../plan-move.js').PlanMovePhase;
  docker: boolean;
  resource: boolean;
  ownerAbandoned: boolean;
}

interface NativePlanContinuationTarget {
  oldSession: string;
  newSession?: string;
  account: string;
}

interface NativePlanContinuationRequest {
  id: string;
  owner?: string;
  target: NativePlanContinuationTarget;
  retirementPending: boolean;
  actorAvailable: boolean;
}

interface NativePlanContinuationResult {
  lease?: NativePlanMoveLease | null;
  phase?: import('../plan-move.js').PlanMovePhase | null;
  mode?: NativePlanMoveMode | null;
  refusal?: { message: string; status: number } | null;
}

type NativePlanRetryStep =
  | { action: 'run'; mode: NativePlanMoveMode }
  | { action: 'wait'; delayMs: number }
  | { action: 'read' };

type NativePlanRetryResult =
  | { kind: 'attempt'; attempt: {
    phase: import('../plan-move.js').PlanMovePhase;
    error?: string;
    retirement?: import('../plan-move.js').PlanMoveSourceViewRetirement;
  } }
  | { kind: 'waited' }
  | { kind: 'journal'; journal: string }
  | { kind: 'refused' };

export interface NativePlanMoveActivity {
  abandonHeld(
    key: NativePlanAbandonmentKey,
    record: NativePlanAbandonmentRecord | null,
    journalAvailable: boolean,
    effect: (step: { action: 'read' | 'release-candidate' | 'commit' | 'publish' }) => Promise<NativePlanAbandonmentRecord | null>
  ): Promise<{ message: string; status: number } | null | undefined>;
  continueOriginal(
    request: NativePlanContinuationRequest,
    observed: string | null,
    read: () => Promise<string>
  ): Promise<NativePlanContinuationResult>;
  reserve(id: string, employeeId: string, preparing: boolean): NativePlanMoveLease | null | undefined;
  busy(id: string): boolean;
  running(id: string): boolean;
  any(): boolean;
  takingLaptop(employeeId: string, ownPreparation?: string): boolean;
}

export type NativePlanMoveMode = 'new' | 'continue' | 'adopt' | 'reconcile';
export type NativePlanCursorWrite = { action: 'write-cursor'; before: string; after: string };
export type NativePlanTargetDispatchStep =
  | { action: 'observe' }
  | NativePlanCursorWrite
  | { action: 'validate-company' | 'commit-session' | 'replace-rooms' | 'commit-company' }
  | { action: 'launch'; work: string };
export type NativePlanTargetVerifyStep =
  | NativePlanCursorWrite
  | { action: 'read-company-target' | 'check-account' | 'observe-original-viewer' | 'observe-viewer'
      | 'require-composer' | 'commit-ready' | 'verify-canonical-account' | 'renew-viewer' };
export type NativePlanTargetHandoffStep =
  | NativePlanCursorWrite
  | { action: 'prepare-handoff' }
  | { action: 'submit-handoff'; prompt: string };
export type NativePlanProvisionEffect = 'validate' | 'prepare-storage' | 'prepare-pool' | 'observe-pool'
  | 'create' | 'observe-target' | 'start' | 'configure-resources';
export type NativePlanTargetProvisionStep = NativePlanCursorWrite | { action: 'provision'; effect: NativePlanProvisionEffect };
export type NativePlanIdentityEffect = 'install' | 'read-prepared' | 'read-retained' | 'close-reader' | 'check-account';
export type NativePlanTargetIdentityStep = NativePlanCursorWrite | { action: 'install-identity'; effect: NativePlanIdentityEffect };
export type NativePlanTargetReply =
  | { kind: 'observation'; wire: string }
  | { kind: 'committed'; wire: string }
  | { kind: 'company-target'; wire?: string }
  | { kind: 'provisioned'; cursor: string; observed?: string }
  | { kind: 'acknowledged' };
export type NativePlanTargetFlow = (cursor: string, effect: (step: string) => Promise<string>) => Promise<void>;
export type NativePlanMoveAction =
  | 'inspect-original'
  | 'claim-unissued'
  | 'fence'
  | 'wait-for-idle'
  | 'prepare'
  | 'stop-with-gate'
  | 'stop-with-receipt'
  | 'launch'
  | 'verify'
  | 'publish-handoff'
  | 'commit'
  | 'confirm-completed'
  | 'retire-source';

interface NativePlanMoveCursor {
  forceBusy: boolean;
  sourceStop: boolean;
  paidDispatch: boolean;
  destinationReady: boolean;
  companyPublished: boolean;
  handoffSubmitted: boolean;
}

interface NativePlanMoveStep {
  action: NativePlanMoveAction;
  phase?: import('../plan-move.js').PlanMovePhase | null;
}

type NativePlanMoveEffectReply =
  | { kind: 'observed'; observation: NativePlanMoveCursor }
  | { kind: 'retired'; retirement?: import('../plan-move.js').PlanMoveSourceViewRetirement }
  | { kind: 'refused' };

export interface NativeRecoveryComposer {
  contents: string;
  working: boolean;
  dialogOpen: boolean;
}

type NativeRecoveryEffect =
  | { action: 'observe-composer' }
  | { action: 'submit'; text: string }
  | { action: 'observe-submission'; checkAdmission: boolean }
  | { action: 'sleep'; delayMs: number };

type NativeRecoveryEvidence =
  | { kind: 'composer'; composer: NativeRecoveryComposer }
  | { kind: 'unavailable' | 'accepted' | 'refused' | 'pending' | 'submitted' | 'unconfirmed' | 'elapsed' };

export type NativeOwedHandoffEffect = { kind: 'prepare' } | { kind: 'submit'; text: string };
export type NativeOwedHandoffEvidence =
  | { kind: 'missing' | 'busy' | 'unconfirmed' }
  | { kind: 'ready' | 'submitted'; at: number };

interface SessionPlacement {
  docker: boolean;
  remote: boolean;
  workerSocket: boolean;
  discovered: boolean;
  dockerContinuation: boolean;
  restoredHold: boolean;
}

export interface NativeApprovalPrompt {
  readonly id: string;
  readonly state: 'pending' | 'dispatching' | 'answered' | 'unconfirmed' | 'unbound';
  expired(now: number): boolean;
}

export interface NativeApprovalInbox {
  create(session: string, now: number): NativeApprovalPrompt | null | undefined;
  unbound(session: string, id: string, createdAt: number): NativeApprovalPrompt;
  current(session: string): ApprovalItem | null | undefined;
  answering(session: string): ApprovalItem | null | undefined;
  values(): ApprovalItem[];
  sessions(): string[];
  publish(prompt: NativeApprovalPrompt, item: ApprovalItem): boolean;
  restore(prompt: NativeApprovalPrompt, item: ApprovalItem): boolean;
  begin(prompt: NativeApprovalPrompt, item: ApprovalItem): boolean;
  settle(prompt: NativeApprovalPrompt, confirmed: boolean): boolean;
  remove(prompt: NativeApprovalPrompt, resolution: ApprovalResolution): void;
  stop(): void;
}

type NativeApprovalChoice = { n: number; label: string };

export interface NativeManagedHookWake {
  begin(now: number): boolean;
  nextCheck(): number | null | undefined;
  canOffer(now: number): boolean;
  offer(now: number): boolean;
  readonly offeredAt: number | null | undefined;
  end(): void;
  unavailable(now: number): boolean;
}

export interface NativeDeliveryMessage {
  kind: string;
  sessionId?: string;
  ownerMark?: string;
  to?: string[];
  text: string;
  replyAuthor?: string;
  deleted: boolean;
  poll: boolean;
}

export interface NativeDeliverySeat {
  id: string;
  name: string;
  coordinator: boolean;
  mentionsOnly: boolean;
  voice: boolean;
  postOnly: boolean;
  running: boolean;
  paneAcceptsChat: boolean;
  pollsChat: boolean;
}

interface NativeBriefingSeat {
  sessionId: string;
  name: string;
  goal: string;
  coordinator: boolean;
}

interface NativeBriefingRequest {
  name: string;
  direct?: { group: boolean; withUser: boolean };
  recipient: NativeBriefingSeat;
  members: NativeBriefingSeat[];
  pins: Array<{ text: string; at: number; deleted: boolean; coordinatorName?: string }>;
  wakesByMention: boolean;
  notifyMentions: boolean;
  employeeContext: string;
}

export interface NativeBoxedRuntimeValue {
  version: 1;
  purpose: 'reverie-boxed-runtime-v1';
  deployment: string;
  workerImageId: string;
  clientManifestDigest: string;
  sourceImageIds: string[];
  helperImageId: string;
  goalMountHelperImageId?: string;
  memoryHighHelperImageId?: string;
  poolRestoreHelperImageId?: string;
  poolCpuHelperImageId?: string;
  leafWriterHelperImageId?: string;
  previousLeafWriterHelperImageIds?: string[];
  recoveryHelperImageId?: string;
  apiUrl: string;
  workerGpu?: DockerWorkerGpu;
}

interface NativeBoxedConfiguration {
  projection(): string;
  current(selectedUrl?: string): boolean;
  stamp(): string;
  close(): void;
}

declare const providerCheck: unique symbol;
export interface NativeProviderCheck { readonly [providerCheck]: never }
export interface NativeProviderReading {
  before: PaneLiveness;
  after: PaneLiveness;
  screen: ProviderScreenEvidence;
}

export interface NativeSessionTab {
  readonly name: string;
  readonly nameSource: SessionNameSource;
  rename(name: string): void;
  autoName(name: string): boolean;
  readonly color: SessionColor;
  setColor(color: SessionColor): void;
  readonly pinnedAt: number | null | undefined;
  setPin(pinned: boolean, at: number): void;
  imageWatcher: boolean;
  flickerFilter: boolean;
}

export interface ConversationChange {
  idChanged: boolean;
  tailChanged: boolean;
  recordChanged: boolean;
}

export interface NativeSessionConversation {
  readonly id: string | null;
  readonly pending: boolean;
  readonly firstHand: boolean;
  readonly chain: readonly string[];
  beginSelection(): void;
  cancelSelection(): void;
  useLaunchAlias(id: string): void;
  observe(id: string, firstHand: boolean): ConversationChange;
  capture(): NativeSessionConversation;
}

export type NativeCompactionReport = 'started' | 'finished' | 'interrupted';

export interface NativeSessionTerminal {
  readonly contextReset: NativeSessionContextReset;
  noteContextReset(cause: Exclude<NativeSessionContextReset['cause'], 'none'>, now: number): void;
  readonly compactingSince: number | null | undefined;
  noteCompaction(report: NativeCompactionReport, now: number, monotonic: number): boolean;
  compactionRemaining(monotonic: number): number | null | undefined;
  expireCompaction(monotonic: number): boolean;
  readonly lastSubmitAt: number;
  restoreSubmission(at: number): void;
  recordSubmission(at: number, monotonic: number): void;
  submissionSettling(monotonic: number): boolean;
  readonly workerBacked: boolean;
  readonly healthScope: 'provider' | 'terminal';
  readonly health: 'dead' | 'disconnected' | 'unknown';
  readonly paneExit: PaneExit | null;
  readonly inputHeld: boolean;
  readonly clientLost: boolean;
  readonly inspectionRequested: boolean;
  readonly closing: boolean;
  readonly lifecycleInFlight: boolean;
  readonly startedAt: number;
  readonly mouseTracking: boolean;
  readonly providerHoldKind: 'loaded-intent' | 'intrinsic' | null | undefined;
  readonly hasProviderPresence: boolean;
  readonly lastProviderCheck: ProviderHoldReconciliation | null | undefined;
  desktopSizingConnected(connection: string, now: number): void;
  desktopSizingDisconnected(connection: string): void;
  clearDesktopSizingClaims(): void;
  desktopSizingActivity(now: number): { cols: number; rows: number } | null | undefined;
  readonly ptySize: { cols: number; rows: number };
  recordPtySize(cols: number, rows: number): void;
  resizeConsolePty(master: number, pid: number, cols: number, rows: number): void;
  shouldResize(observation: {
    requested: { cols: number; rows: number };
    attached: boolean;
    viewport?: 'desktop' | 'mobile' | 'tablet';
    force: boolean;
    now: number;
  }): boolean;
  replaceProviderHold(kind?: 'loaded-intent' | 'intrinsic'): void;
  providerPresence(identity?: NativeInputIdentity): ProviderPresenceSource | null | undefined;
  admitsProviderInput(engineView: boolean, identity?: NativeInputIdentity): boolean;
  beginProviderCheck(claim: ProviderHoldClaim, engineView: boolean, stopped: boolean,
    identity?: NativeInputIdentity): ProviderHoldReconciliation | NativeProviderCheck;
  finishProviderCheck(check: NativeProviderCheck, identity?: NativeInputIdentity,
    reading?: NativeProviderReading): ProviderHoldReconciliation;
  filterOutput(text: string, alternateScreen: string | undefined, useMux: boolean): {
    text?: string | null;
    deferred: boolean;
    mouseTrackingChanges: boolean[];
  };
  resetOutputFilter(): boolean;
  canObserveExit(hasPane: boolean): boolean;
  recordExit(hasPane: boolean, next: PaneExit | undefined): boolean;
  holdViewer(): void;
  requestInspection(): void;
  viewerAttached(): void;
  recordClientExit(dockerContinuation: boolean, hasPane: boolean, stopped: boolean): void;
  resetPane(holdInput: boolean): void;
  markClosing(closing: boolean): void;
  beginLifecycle(): void;
  finishLifecycle(at: number): void;
  observation(): number | null;
  confirmsEnded(observation: number, dead: boolean): boolean;
  takeCleanClose(confirmingReads: number, closing: boolean): boolean;
  lastInputSeq(clientId: string): number;
  inputSeqSpent(clientId: string, seq: number): boolean;
  claimInputSeq(clientId: string, seq: number): boolean;
  forgetInputSeq(clientId: string, seq: number): void;
  captureInput(identity: NativeInputIdentity): NativeInputSubject;
  admitsInput(original: NativeInputSubject, identity: NativeInputIdentity): boolean;
}

export interface NativeSessionContextReset {
  readonly count: number;
  readonly at: number;
  readonly cause: 'none' | 'compaction' | 'new-conversation' | 'session-start';
  readonly conversationAt: number;
}

export interface NativePaneRow {
  sessionName: string;
  pid: number;
  dead?: boolean;
  exitStatus?: number;
  exitSignal?: number;
}

export interface NativePaneExits {
  get(name: string): PaneExit | null;
  count(name: string): number;
  beginRead(): number | null;
  finishRead(ticket: number, output: string, now: number): void;
  invalidateRead(): void;
  observe(output: string, now: number): NativePaneRow[];
  reconcile(ticket: number, output: string | null, now: number, saved: { sessionId: string; muxName: string }[]): {
    tracked: { sessionId: string; pid?: number }[];
    discovered: { sessionId: string; muxName: string; pid: number }[];
    unsafeNames: string[];
  } | null;
  clear(name: string): void;
  reset(): void;
}

export interface OfficeRoute {
  method: string;
  matched?: string;
  path?: string;
  acceptsHtml: boolean;
}

export interface OfficeRequest {
  route: OfficeRoute;
  caller: string;
  capability: boolean;
  sameOrigin: boolean;
  upgrade: boolean;
  adminGrant: boolean;
  delegatedHire: boolean;
}

export interface OfficeRoomObservation {
  members: { sessionId: string; role: string; agentAdded: boolean }[];
  archived: boolean;
}

export type SessionObservation = 'known' | 'related' | 'coordinated' | 'keeper' | 'upward';

export type CredentialSource = 'worker' | 'browser' | 'service' | 'parent';

export type CredentialEvidence =
  | { kind: 'absent' | 'refused' }
  | { kind: 'session' | 'service'; subject: string }
  | { kind: 'browser'; limited: boolean; restricted: boolean };

type ReadSessionId = (id: string) => string | undefined;

export interface OfficeChatSender {
  kind: string;
  id?: string;
}

export interface OfficeChatMessage {
  id: string;
  at: number;
  from: OfficeChatSender;
  deleted: boolean;
}

export interface OfficeChatCursor {
  messageId: string;
  at: number;
}

export interface NativeChatCursors {
  load(): Promise<void>;
  flush(): Promise<void>;
  get(session: string, room: string): OfficeChatCursor | null | undefined;
  board(session: string): { at: number; versions: string[] } | null | undefined;
  seen(session: string, room: string, timeline: { id: string; at: number }[], received: string[]): boolean;
  digestRoom(session: string, room: string, mark: OfficeChatCursor, tiedAfter?: string): boolean;
  digestBoard(session: string, at: number, versions: string[]): boolean;
  forget(session?: string, room?: string): void;
}

export interface OfficeHistoryFacts {
  verified: boolean;
  agent: boolean;
  parentHeader: boolean;
  serviceHeader: boolean;
  ownRoom: boolean;
  personalDm: boolean;
}

export interface NativeChatWindow {
  live: string[];
  limit: number;
  selected: Array<{ id: string; data: string; week?: string; messageIds: string[]; messageRows: Uint8Array; visibleIds?: string[] }>;
}

export interface NativeRoomRetirement {
  file: string;
  expected?: string;
  wire: string;
}

export interface NativeChatDatabase {
  dispatch(request: string): string;
  syncWindow(window: NativeChatWindow): string;
  commitJournaled(archive: NativeChatArchive, window: NativeChatWindow, at: number, defaultWeek: string, retirement?: NativeRoomRetirement): string;
  recoverRoomRetirement(archive: NativeChatArchive, file: string, at: number, defaultWeek: string): string | null | undefined;
  recoverJournal(archive: NativeChatArchive, week: string, at: number): Promise<string>;
  close(): void;
}

export interface NativeChatArchive {
  append(week: string, lines: string[]): void;
  appendLegacy(batches: string): Promise<string>;
  sweep(day: string, week: string): Promise<string>;
}

export interface NativeChatRegistry {
  get(id: string): ChatRoom | undefined | null;
  values(): ChatRoom[];
  insert(room: ChatRoom): void;
  remove(id: string): boolean;
  reconcile(rooms: ChatRoom[]): Array<[ChatRoom, ChatRoom]>;
  directory(request: string): unknown;
  exact(key: ExactReadKey, session: object | undefined, history: () => ChatMessage | undefined): unknown;
  historyPage(roomId: string, request: ChatHistoryRequest): NativeChatHistoryPage;
}

export interface ChatHistoryRequest {
  unread: boolean;
  exactSession: boolean;
  sinceProvided: boolean;
  since?: number;
  limit?: number;
  reader?: string;
  seen?: OfficeChatCursor;
  historyAfter?: number;
}

export type NativeChatHistoryPage =
  | { kind: 'page'; messages: ChatMessage[]; more: boolean }
  | { kind: 'exact-session-required' | 'invalid-unread-limit' };

export interface ExactReadKey {
  sessionId: string;
  roomId: string;
  messageId: string;
}

export interface ExactReadBinding {
  session?: object;
  employeeId?: string;
}

type ExactReadPurpose = 'notice' | 'begin' | 'finish';
type ExactReadVerdict = 'verified' | 'missing' | 'binding' | 'changed';

export interface NativeChatNotices {
  readonly available: boolean;
  forSource(recipient: string, roomId: string, messageId: string): string;
  commit(record: string, current: () => boolean): string;
}

interface NativeChatReads {
  issue(key: ExactReadKey, binding: ExactReadBinding, content: string, now: number): string | null | undefined;
  check(request: { key: ExactReadKey; token: string; purpose: ExactReadPurpose; now: number },
    binding: ExactReadBinding, snapshot: () => string, clock: () => number): ExactReadVerdict;
  releaseAck(token: string): void;
  clear(): void;
}

export interface NativeEmployeeCaller { readonly index: number }
export interface NativeJournalReply { status: number; body: string }
export interface NativeJournalRequest { refusal(): NativeJournalReply | null | undefined }

interface NativeWorkerRequest {
  binding(): string;
  matches(binding: string): boolean;
  current(selected: () => string | undefined, observe: () => string | undefined): boolean;
  currentIssuer(observe: () => string | undefined): boolean;
}

export interface NativeSelectedWorker {
  binding(): {
    employeeId: string;
    sessionId: string;
    sessionGeneration: number;
    owner: undefined;
    containerId: string;
    credentialId: string;
  };
  live(terminal: {
    sessionId: string;
    ownerPresent: boolean;
    containerId?: string;
    operationId?: string;
    dispatchHeld: boolean;
    continuationCurrent: boolean;
    inputHeld: boolean;
    paneExited: boolean;
    originalPreparing: boolean;
    hasProcess: boolean;
    stopped: boolean;
  }): boolean;
}

type ObserveWorkerHolds = (session: string) => { recoveryAvailable: boolean; stopPending: boolean };
type ObserveSavedWorker = (session: string) => { saved: string; protocol: string } | undefined;

export interface NativeBoxedCompany {
  subject(employeeId: string, holds: ObserveWorkerHolds, saved: ObserveSavedWorker): string | null | undefined;
  existingProvider(employeeId: string, expected: string | undefined, holds: ObserveWorkerHolds, saved: ObserveSavedWorker): {
    subject(): string;
    selectedWorker(): NativeSelectedWorker | null | undefined;
    rowIndex(): number;
  } | null | undefined;
}

export interface NativeDockerSource {
  launchDigest(): string;
  providerDigest(): string;
  legacyMatches(original: string): boolean;
}

export interface NativeBoardRead {
  status: number;
  body: string;
}

export interface NativeBoardDecision {
  fields(): NativeBoardRead;
  apply(decisions: string, actor: string): NativeBoardRead;
}

export interface NativeBoardEntry {
  idPrefix(): string | null | undefined;
  describe(id: string): NativeBoardRead;
  authorize(admission: { current: boolean; mayEdit: boolean; mayPlan: boolean; name: string }): NativeBoardRead;
  apply(current: string, id: string, at: number): NativeBoardRead;
}

export type BoardNoteTarget = { targetExists: boolean } | { roomMembers?: readonly string[] };

export interface NativeBoardNote {
  describe(): NativeBoardRead;
  authorize(admission: BoardNoteTarget & {
    current: boolean; member?: string; session?: string; mayEdit: boolean; mayPlan: boolean; mayDecide: boolean;
  }, write: boolean): NativeBoardRead;
  checkPoll(options?: string, expected?: string): NativeBoardRead;
  apply(current: string, actor: string, options?: string): NativeBoardRead;
  read(current: string, revision: number): NativeBoardRead;
}

export interface BoardImportAuthority {
  current: boolean;
  mayPlan: boolean;
  mayDecide: boolean;
  structured: boolean;
}

export interface NativeBoardImport {
  describe(): NativeBoardRead;
  authorize(context: string, authority: BoardImportAuthority): NativeBoardRead;
  preview(current: string): NativeBoardRead;
  apply(current: string): NativeBoardRead;
}

export interface NativeBoardCardCommand {
  fields(): NativeBoardRead;
  detail(id: string): NativeBoardRead;
  authorize(observations: string): NativeBoardRead;
  apply(current: string, observations: string): NativeBoardRead;
}

export interface NativeBoardIssues {
  projection(roster: string, now: number): string;
  view(observation: string, rooms: string, stored: () => string, messages: (index: number) => string): NativeBoardRead;
  openAssignments(employee: string): string;
  resumeAssignment(employee: string): string;
  issue(id: string): string | null | undefined;
  exact(id: string): NativeBoardRead;
  list(query: string, roster: string, member?: string): NativeBoardRead;
  ownerIds(roster: string): string;
}

export interface NativeBoardRevision {
  takeLoadedView(): string | null | undefined;
  /** Whether board.json is still the file this revision read or published: false once another writer replaced it. */
  current(): boolean;
  next(expected?: number): { revision?: number; error?: string };
  prepare(wire: string): Promise<NativeBoardDraft>;
}

interface NativeBoardDraft {
  problem(): { status: number; message: string } | null | undefined;
  publish(): Promise<NativeBoardRevision>;
}

export interface NativeWorkerCredentials {
  issue(binding: string): string;
  present(request: string): NativeWorkerRequest | null | undefined;
  matchesDigest(binding: string, digest: string): boolean;
  close(): void;
}

export interface NativeWorkerKey {
  readonly instanceId: string;
  credentials(): NativeWorkerCredentials;
  recoveryKey(): { instanceId: string; key: string };
  current(): boolean;
  sameOnDisk(): boolean;
  stamp(): string;
  close(): void;
}

interface EmployeeObservation {
  id: string;
  session: string;
  owner?: string;
  stopped: boolean;
  vacation: boolean;
  migrating: boolean;
}

export interface NativeEmployeeJournal {
  close(): void;
  save(encoded: string, read: (encodedTarget: string) => string | undefined): string;
  importLegacy(encoded: string): string;
  read(encoded: string, observe: (encodedTarget: string) => string | undefined): string;
  agent(caller: NativeEmployeeCaller, request: NativeJournalRequest, now: number,
    observe: (encodedTarget: string) => string | undefined): NativeJournalReply;
  agentBrief(caller: NativeEmployeeCaller, request: NativeJournalRequest, name: string, now: number,
    renderedAt: number, resume: () => string | undefined): NativeJournalReply;
}

export interface NativeReplayInput {
  recording?: string;
  capture?: { text: string; cols?: number; rows?: number; historyLines?: number };
  remote: boolean;
  usesMux: boolean;
  alternateScreen?: string;
  collapseRedraws: boolean;
}

export interface NativeReplayResponse {
  terminalBuffer: string;
  source: 'history' | 'mux-visible' | 'mux-full-history';
  fullSize: number;
  retainedBytes: number;
  truncated: boolean;
  truncationReason: 'tail' | 'capped' | null;
  historyLinesCut: boolean;
  captureCols?: number;
  captureRows?: number;
  paneHistoryLines?: number;
}

export interface NativeTerminalReplay {
  readonly historyLines?: number | null;
  switchToRecording(alternateOn: boolean, remoteHistory: boolean): boolean;
  compose(input: NativeReplayInput, recording?: NativeTerminalBuffer): Promise<NativeReplayResponse>;
  usesRecording(paneHasOutput: boolean): boolean;
}

export interface NativeTerminalBuffer {
  readonly length: number;
  readonly value: string;
  tail(units: number): string;
  append(text: string): void;
  replace(text: string): void;
  clear(): void;
}

export type NativeTerminalCommand =
  | { kind: 'literal'; text: string }
  | { kind: 'enter' | 'escape' }
  | { kind: 'stage'; buffer: string; text: string }
  | { kind: 'paste' | 'discard'; buffer: string };

interface CapacityObservation {
  stopped: boolean;
  working: boolean;
  screen?: string;
  glyph: string;
}

declare const inputSubjectBrand: unique symbol;
export interface NativeInputSubject {
  readonly [inputSubjectBrand]: true;
}

declare const inputObjectBrand: unique symbol;
export interface NativeInputObject {
  readonly [inputObjectBrand]: true;
}

export interface NativeInputIdentity {
  workspaceEpoch: number;
  mode: string;
  owner?: string;
  protocol: { requiresEmptyComposer: boolean; shellKeyGuard: boolean; keyBurstMaxChars?: number };
  mux?: NativeInputObject;
  pane?: {
    row: NativeInputObject;
    registration?: NativeMuxRegistration;
    sessionId: string;
    muxName: string;
    pid: number;
    owner?: string;
  };
  pty?: NativeInputObject;
  registered: boolean;
}

interface NativeInputIntent {
  owner: string | undefined;
  session: string;
  key: string;
  fingerprint: string;
}

export type NativeInputReceiptState = 'pending' | 'confirmed' | 'unconfirmed' | 'typed-unsent';

export interface NativeInputReservation {
  deliveryState(): 'reserved' | 'in-flight' | 'refused' | 'held' | 'released' |
    'confirmed' | 'typed-unsent' | 'unconfirmed';
  admitted(): boolean;
  pending(): boolean;
  canStart(viaMux: boolean): boolean;
  start(viaMux: boolean): boolean;
  needsConfirmation(viaMux: boolean, delivered: boolean, typedUnsent: boolean): boolean;
  settle(viaMux: boolean, delivered: boolean, typedUnsent: boolean, authorized: boolean):
    'confirmed' | 'refused' | 'unconfirmed' | 'dispatch-changed' | 'authority-changed';
  unconfirmed(): void;
  canRefuse(): boolean;
  refuse(authorized: boolean): boolean;
}

export type NativeInputAttemptFault = 'unconfirmed' | 'authority-changed' | 'repeated' | 'unissued';

interface NativeInputAttempt {
  continuing(): boolean;
  beforeEffect(): NativeInputAttemptFault | null;
  fail(): boolean;
  finish(accepted: boolean, admitted: boolean): NativeInputAttemptFault | null;
  finishTypedUnsent(admitted: boolean): NativeInputAttemptFault | null;
}

export interface NativeInputReceipts {
  lookup(intent: NativeInputIntent, subject: NativeInputSubject): NativeInputReceiptState | 'held' | null;
  replay(intent: NativeInputIntent, subject: NativeInputSubject): 'duplicate' | 'pending' | 'typed-unsent' | 'held' | null;
  reserve(intent: NativeInputIntent, subject: NativeInputSubject): NativeInputReservation | null;
}

declare const muxRegistrationBrand: unique symbol;
export interface NativeMuxRegistration {
  readonly [muxRegistrationBrand]: true;
}

declare const paneMutationBrand: unique symbol;
interface NativePaneMutation {
  readonly [paneMutationBrand]: true;
}

interface NativeMuxRegistry {
  readonly size: number;
  readonly hasMutations: boolean;
  has(id: string): boolean;
  get(id: string): MuxSession | undefined;
  set(id: string, row: MuxSession): void;
  delete(id: string): boolean;
  keys(): string[];
  values(): MuxSession[];
  observe(id: string, name: string | undefined, pid: number | undefined): NativeMuxRegistration | null;
  current(registration: NativeMuxRegistration, name: string | undefined, pid: number | undefined): boolean;
  beginMutation(id: string): NativePaneMutation | null;
  mutating(id: string): boolean;
  ownsMutation(mutation: NativePaneMutation): boolean;
  publishCreated(mutation: NativePaneMutation, row: MuxSession): boolean;
  publishRespawned(mutation: NativePaneMutation): boolean;
  releaseMutation(mutation: NativePaneMutation): void;
}

export interface NativeOwnerStops {
  pending(sessionId: string): boolean;
  records(): Array<{ sessionId: string; fence: string; notAfter: number }>;
  record(sessionId: string, fence: string, notAfter: number): void;
  clear(sessionId: string, fence: string): boolean;
}

export type NativeSubmitOutcome = 'submitted' | 'stranded' | 'unverified';

export type HookAdmission = 'refused' | 'legacy-attachment' | 'preparing' | 'current' | 'supervised';
type HookConfiguration = 'prepared' | 'opted-out' | 'unknown';
type HookCapability = 'always' | 'supervised' | 'none';
declare const nativeHookDispatch: unique symbol;
interface NativeHookDispatch {
  readonly [nativeHookDispatch]: never;
  readonly generation?: string | null;
  readonly staged: boolean;
  readonly dispatched: boolean;
  refuse(): void;
  attempted(publicationFenced: boolean, providerOnly: boolean): boolean;
}

interface NativeHookAuthority {
  readonly epoch: number;
  readonly configuration: HookConfiguration;
  readonly generation?: string | null;
  fence(): void;
  restoreAttachment(): void;
  attachVerifiedWorker(generation?: string): void;
  admit(live: boolean, capability: HookCapability | undefined, presented?: string): HookAdmission;
  permitsObservation(live: boolean, capability?: HookCapability): boolean;
  stage(configuration: HookConfiguration, viewerOnly: boolean, exportable: boolean): NativeHookDispatch;
  current(ticket: NativeHookDispatch): boolean;
  begin(ticket: NativeHookDispatch): boolean | null | undefined;
  prepare(ticket: NativeHookDispatch): boolean;
  canAdopt(ticket: NativeHookDispatch): boolean;
  adopt(ticket: NativeHookDispatch): boolean;
  settle(ticket: NativeHookDispatch, success: boolean, currentTransport: boolean): { succeeded: boolean; fenced: boolean };
}

export interface NativeSubmitCheck {
  nextDelayMs(): number | null;
  observe(screen: string | null | undefined, glyph: string): { log: string } | {
    outcome: NativeSubmitOutcome;
    log?: string;
  } | null;
  beginEnter(): boolean;
  enterFinished(): void;
  cancel(): boolean;
}

export interface NativeBoxedProviderExit {
  status?: number | null;
  signal?: number | null;
  lines: string[];
}

export interface NativeBoxedProviderObservation {
  readonly kind: 'no-tools' | 'absent' | 'exited' | 'live';
  samePresence(other: NativeBoxedProviderObservation): boolean;
  decisionArguments(container: string, session: string, operation: string, namespace?: string): string[] | null | undefined;
  pane(): {
    paneId: string;
    panePid: number;
    paneStartTicks: string;
    hooks: { kind: 'none' } | { kind: 'generation'; generation: string };
  } | null | undefined;
  exit(): NativeBoxedProviderExit | null | undefined;
}

export type ProviderWriterCheck = 'prepare' | 'claim' | 'unused' | 'retire-unused';

export interface MainStateProblem {
  code: string;
  uncertain: boolean;
  cleanup: string[];
}

export interface NativeMuxTransition {
  notice?: string;
  diagnostic?: string;
  retry?: { ticket: string; delayMs: number };
}

export interface NativeMuxPublication {
  readonly resourceId: string;
  status(): string;
  failure(): MainStateProblem | null | undefined;
  request(snapshot?: string): NativeMuxTransition;
  nextWrite(): { ticket: string; json: string } | null | undefined;
  settle(ticket: string, failure?: MainStateProblem): NativeMuxTransition;
  wake(ticket: string): boolean;
  beginRepair(writer: string, incident: string, admitted: boolean): string;
  captureRepair(ticket: string, admitted: boolean): boolean;
  prepareRepair(ticket: string, snapshot: string, admitted: boolean): boolean;
  repairCurrent(ticket: string, snapshot: string, admitted: boolean): boolean;
  settleRepair(ticket: string, confirmed: boolean, refused: boolean, failure?: MainStateProblem): {
    receipt?: string;
    problem?: MainStateProblem;
  };
}

interface NativeProviderLaunch {
  readonly fenced: boolean;
  readonly claimed: boolean;
  readonly retiredStopped: boolean;
  readonly permitsNextLocal: boolean;
  nativeEndpoint(): { attemptId: string; socket: string } | null | undefined;
  matchesRetainedSocket(configured: string): boolean;
  checkOpen(): void;
  checkCurrent(current: boolean): void;
  checkBinding(original: boolean, wire: string): void;
  checkPrepare(original: boolean, wire: string): void;
  prepare(original: boolean, wire: string): string;
  acknowledge(confirmed: boolean): void;
  failPreparation(): void;
  checkArmed(): void;
  claim(consumed: boolean): void;
  requireClaimed(wire: string): void;
  settle(returned: boolean): void;
  retireUnused(acknowledged: boolean): void;
  retireStopped(acknowledged: boolean): void;
}

export interface NativeDockerRunResult {
  status: 'exited' | 'spawn-error' | 'deadline' | 'stdout-overflow' | 'stderr-overflow' | 'io';
  stdout?: string;
  stderr?: string;
  exitCode?: number;
  signal?: string;
  errno?: string;
  lostResourceProcess: boolean;
}

export type NativePlanMovePreparationStep =
  | { action: 'source' }
  | { action: 'archive' }
  | { action: 'reserve'; requestDigest: string }
  | { action: 'publish'; record: string };

export type NativePlanMovePreparationReply =
  | { kind: 'source'; snapshot: string; stockReplacement: boolean }
  | { kind: 'archived'; count: number }
  | { kind: 'reserved'; seed: string; epoch: string }
  | { kind: 'published' };

export interface NativePlanMoveLease {
  revoked(): boolean;
  current(): boolean;
  start(): NativePlanMoveLease | null | undefined;
  prepareMove(wire: string, owner: string | undefined, effect: (step: string) => Promise<string>): Promise<NativePlanMoveLease>;
  drivePlanMove(
    mode: NativePlanMoveMode,
    initial: NativePlanMoveCursor,
    effect: (step: NativePlanMoveStep) => Promise<NativePlanMoveEffectReply>
  ): Promise<import('../plan-move.js').PlanMoveSourceViewRetirement | null | undefined>;
  drivePlanRetries(
    original: string,
    mode: NativePlanMoveMode,
    effect: (step: NativePlanRetryStep) => Promise<NativePlanRetryResult>
  ): Promise<import('../plan-move.js').PlanMoveSourceViewRetirement | null | undefined>;
  settle(): NativePlanMoveLease | null | undefined;
  close(): void;
}

interface NativePlanRequestMoveIdentity {
  id: string;
  employee: string;
  sourceSession: string;
  targetSession?: string;
  sourceAccount: string;
  targetAccount: string;
}

type NativePlanCandidateEvidence =
  | { kind: 'engine'; output: string }
  | { kind: 'provider'; running: boolean; provider?: string }
  | { kind: 'tools'; missingTools: boolean }
  | { kind: 'provider-unavailable' | 'refused' };

export type NativePlanReaderEffect =
  | { action: 'create'; target: string; configuration: string }
  | { action: 'run'; arguments: string[] }
  | { action: 'check-home' | 'check-account' }
  | { action: 'publish'; before: string; after: string };

type NativePlanReaderTransport = (event: NativePlanReaderEffect) => Promise<string | null>;

export interface NativePlanReaderConfiguration {
  drive(action: 'open' | 'inspect' | 'close', cursor: string, effect: NativePlanReaderTransport): Promise<boolean>;
  read(cursor: string, arguments_: string[], effect: NativePlanReaderTransport): Promise<string>;
}

interface OfficeModule {
  OfficeDockerCreate: new (name: string, configuration: Buffer, officeModel: boolean) => {
    issue(): Promise<{ containerId?: string; code?: string; missingMountTarget?: string }>;
  };
  OfficeDockerRun: new (args: readonly string[], input: string | undefined, timeoutMs: number) => {
    result(): Promise<NativeDockerRunResult>;
  };
  officeDockerHelperFailure(container: string): Promise<DockerTaskFailure>;
  officeResourceHelperFailure(stderr: string): DockerTaskFailure;
  OwnerSessions: new () => { dispatch(request: string): string };
  OfficeBackgroundTasks: new () => NativeBackgroundTasks;
  OfficeBashObserver: new (workingDir: string, homeDir: string) => NativeBashObserver;
  OfficeBoxedProviderObservation: new (
    wire: string, hooks: 'none' | 'generation'
  ) => NativeBoxedProviderObservation;
  officeBoxedLaptopWork(wire: string): {
    otherWork: boolean;
    processes: number;
    names: string[];
    agent: boolean;
    cpuUsedMs?: number;
  };
  officeBoxedProviderExit(wire: string): NativeBoxedProviderExit | null | undefined;
  officeBoxedProviderEnvironment(): string[];
  officeBoxedProviderArguments(mode: string, session: string, operation: string, hooks: string, namespace?: string): string[];
  officeBoxedContainerIncarnation(wire: string): string;
  officeBoxedProviderExitLines(lines: string[]): string[];
  officeRedactBoxedProviderOutput(line: string): string;
  OfficeHookCredential: new (root: string) => { readonly value: string; matches(presented?: string): boolean };
  OfficeHookAuthority: new () => NativeHookAuthority;
  OfficeSupervisedHookReports: new () => { admit(session: string, seq: number, nowMs: number): boolean };
  officeBoxedClaudeHookSettings(): string;
  officeProviderHookEffects(admission: HookAdmission, event: string, hooksAvailable: boolean): {
    signal?: 'stop' | 'blocked' | null;
    prompt?: 'permission' | 'question' | 'idle' | null;
    clearsPrompt: boolean;
    compaction?: NativeCompactionReport | null;
  };
  officeProviderHookDisplay(payload: string): string;
  OfficeApprovalInbox: new () => NativeApprovalInbox;
  officeApprovalCapture(raw: string): string | null | undefined;
  officeApprovalChoices(context: string): NativeApprovalChoice[] | null | undefined;
  officeInspectApprovalCapture(raw: string, sawChoices: boolean): {
    gone: boolean;
    context?: string | null;
    choices?: NativeApprovalChoice[] | null;
  };
  officeStatusTelemetryReport(payload: string): string | null | undefined;
  officeProviderCallbackError(event: string | undefined, hasSession: boolean, validData: boolean): string | undefined;
  OfficeOwnerStops: new (path: string) => NativeOwnerStops;
  officeBoxedRecoveryPending(root: string, session: string): boolean;
  officeBoxedRecoveryAdoption(root: string, session: string): string | null | undefined;
  officeProjectBoxedRecoveryAdoption(root: string, session: string, original: string, offer: string): string;
  OfficeProviderLaunch: new (wire: string) => NativeProviderLaunch;
  OfficeStateSessions: new () => NativeSavedSessions;
  OfficeTabLayouts: new (order: string | undefined, layouts: string | undefined) => NativeTabLayouts;
  officeTabLayoutLimits(): { groups: number; nameUnits: number; refs: number };
  officeValidateTabLayout(json: string, repairDuplicates: boolean): string;
  officePublishMainState(
    path: string, json: string, expected: string | undefined, guard?: () => boolean
  ): MainStateProblem | null | undefined;
  officeConfirmMainStateRevision(root: string, expected: string): boolean;
  officeSaveMainState(path: string, json: string, expected?: string): Promise<MainStateProblem | null | undefined>;
  OfficeProviderLaunchAcknowledgement: new () => { verify(stage: ProviderWriterCheck, current: boolean): boolean };
  officeProviderLaunchHistory(wire: string | undefined): string;
  officeProjectProviderState(base: string, edit: {
    sessionId: string;
    kind: 'launch' | 'retire-unused' | 'retire-stopped';
    previous?: string;
    next?: string;
    snapshot?: string;
  }): string;
  officeProviderScreenEvidence(text: string, mark: string | undefined, working: boolean): ProviderScreenEvidence;
  OfficeTerminalReplay: new (
    query: { full?: string; lines?: string; tail?: string; alt?: string },
    historyLimit: number,
    maxUnits: number,
  ) => NativeTerminalReplay;
  OfficeSessionTab: new (name: string, source?: SessionNameSource) => NativeSessionTab;
  OfficeSessionConversation: new (launchId: string, chain: readonly string[], pending: boolean) => NativeSessionConversation;
  OfficeLiveSessions: new () => NativeLiveSessions;
  officeLightSessionRead<State extends object, Observation extends SessionReadObservation>(
    state: State, observation: Observation, buffers: SessionReadBuffers
  ): State & Observation & {
    messageCount: number;
    bufferStats: SessionReadBuffers;
    tokens: { input: number; output: number; total: number };
    autoClear: { enabled: boolean; threshold: number };
    nice: { enabled: boolean; niceValue: number };
  };
  OfficeLimitResume: new () => NativeLimitResume;
  OfficeTokenMaintenance: new (compact?: number, clear?: number) => NativeTokenMaintenance;
  OfficeRuntimeFlights: new () => NativeRuntimeFlights;
  OfficeSessionCleanupFlights: new () => {
    readonly size: number;
    has(id: string): boolean;
    killing(id: string): boolean;
    claim(id: string, killing: boolean): number | null | undefined;
    release(id: string, generation: number): boolean;
    clear(): void;
  };
  officeRestartEligibility(evidence: RestartEvidence, now: number): { blocked: boolean; recoverable: boolean };
  OfficeSubagentSources: new () => NativeSubagentSources;
  officeDiscoverSubagentDirectories(root: string): Promise<SubagentDirectory[]>;
  officeSubagentFile(name: string): { id: string; metadata: boolean } | null | undefined;
  officeGeneratedSessionName(name: string): boolean;
  OfficeSessionTerminal: new (config: SessionPlacement) => NativeSessionTerminal;
  officeParseBrowserTerminalFrame(message: string):
    | { kind: 'input'; data: string; clientId?: string; seq?: number; useMux?: boolean }
    | { kind: 'held'; seq?: number }
    | { kind: 'too-large'; seq?: number; max: number }
    | { kind: 'resize'; cols: number; rows: number; viewportType?: 'desktop' | 'mobile' | 'tablet'; force: boolean }
    | null | undefined;
  OfficeTerminalOutputBatch: new () => {
    readonly intervalMs: number;
    append(output: string): string | null | undefined;
    flush(): string | null | undefined;
    discard(): void;
  };
  OfficeTerminalConnections: new () => {
    register(session: string, client?: string): { id: string; replaced?: string } | null | undefined;
    unregister(session: string, id: string): void;
    count(session: string): number;
  };
  OfficeSessionWaits: new (total: number, owner: number, session: number) => NativeSessionWaits;
  officeParseWaitSignals(parts: string[]): ParsedWaitSignals;
  officeResolveWaitSignals(parts: string[], hasHooks: boolean): {
    until: WaitSignal[];
    invalid: string[];
    unsupported: WaitSignal[];
  };
  officeNormalizeTerminalMatchText(text: string): string;
  officeRecoveryComposerReady(composer: NativeRecoveryComposer, marker: string): boolean;
  officeDeliverRecoveryPrompt(
    prompt: string,
    waitForMarker: string | undefined,
    effects: (effect: NativeRecoveryEffect) => Promise<NativeRecoveryEvidence>
  ): Promise<void>;
  officeTerminalControlPolicy(alternateScreen: string | undefined, useMux: boolean):
    'preserve' | 'alternate-screen' | 'alternate-screen-and-mouse' | 'full';
  OfficeTerminalBuffer: new (maxUnits: number, trimUnits: number) => NativeTerminalBuffer;
  OfficeMuxRegistry: new () => NativeMuxRegistry;
  OfficeMuxPublication: new (file: string) => NativeMuxPublication;
  officePublishMuxMetadata(root: string, json: string, current?: () => boolean): Promise<MainStateProblem | null | undefined>;
  officeComposerGlyphVerified(glyph: string): boolean;
  officePaneSignedOut(screen: string): boolean;
  officeCliScreenPatternError(entry: string): string | undefined;
  officeCliLaunchArguments(definition: string, values: string, engine: string, gates: string[], freshClaudeConversation?: string): string;
  officeCliTokenMatches(pattern: string, token: string): boolean;
  officeMergeCliDefinition(stock: string, patch: string): string;
  OfficePaneRules: new (entry?: string) => {
    read(screen: string | undefined, cwd: string): { working?: boolean; watching?: string; model?: string };
    workingLine(text: string): boolean;
  };
  OfficeActivityStreak: new () => {
    record(now: number): boolean;
    canMarkWorking(lastActivityAt: number, now: number, working?: boolean): boolean;
    clear(): void;
  };
  officePaneQuiet(lastActivityAt: number, now: number): boolean;
  officeConfirmPaneIdle(
    lastActivityAt: number, now: number, currentObservation: boolean, working: boolean | undefined, needsIdleEvent: boolean
  ): 'recheck' | 'working' | 'announce-idle' | 'already-idle';
  OfficeFirstRunScan: new (limits: FirstRunScanLimits) => NativeFirstRunScan;
  officeNamedStartupScreen(screen: string, options: NativeScreenOptions): StartupScreenStatus | undefined;
  officeStartupScreenShape(screen: string): string;
  officeDecisionInputRefused(screen: string, input: string, glyph: string): boolean;
  officeCrossAccountCopyStep(screen: string, options: NativeScreenOptions): NativeCrossAccountCopyStep | null | undefined;
  officeCapacityStallLine(screen: string | undefined, glyph: string): string | undefined;
  officeNormalizeSessionOrder(order: string[]): string[];
  officeMergeSessionOrder(preferred: string[], existing: string[]): string[];
  officeRecomposeSessionOrder(
    current: string[],
    projections: { ownedIds: string[]; order: string[] }[],
    preferred?: string[]
  ): string[];
  OfficeCapacityRetry: new (delays?: number[]) => {
    paused(): boolean;
    pause(): number;
    release(hold: number): boolean;
    noteOutput(text: string): number | undefined;
    canObserve(stopped: boolean, working: boolean, firing: boolean): boolean;
    check(observation: CapacityObservation, timer: boolean): { line: string; attempt: number; delayMs?: number } | undefined;
    fire(observation: CapacityObservation): { attempt: number; prompt: string } | undefined;
    limit(): number;
    destroy(): void;
  };
  OfficeComposerLedger: new () => {
    typed(text: string, seen: boolean, now: number): void;
    observe(empty: boolean | undefined, running: boolean, now: number): void;
    holding(now: number): boolean;
    count(now: number): number;
    latest(): string | null | undefined;
    clear(): void;
    matchBody(body: string): string | null | undefined;
  };
  officeComposerBody(screen: string, glyph: string): string | null;
  officeClaudeBackgroundComposer(screen: string): boolean;
  /** The provider's live status shows a turn running, whatever its composer holds. */
  officeComposerTurnRunning(screen: string, glyph: string): boolean;
  officeComposerLimitSurface(screen: string): 'menu' | 'footer' | null | undefined;
  officeComposerDialogFooter(screen: string, tailLines?: number): string | null | undefined;
  officeComposerIdleRefusal(
    screen: string | undefined,
    glyph: string
  ): import('../employee-model-policy.js').PaneRefusal | null | undefined;
  officeClaudeChipHoldsPrompt(composer: string, prompt: string, allowOpaque: boolean): boolean | null;
  officePlaceholderHoldsPrompt(composer: string, prompt: string, allowOpaque: boolean): boolean;
  officePromptStillInComposer(screen: string, prompt: string, glyph: string, allowOpaque: boolean): boolean | null;
  OfficeSubmitCheck: new (prompt: string, fromEmptyComposer: boolean, delaysMs?: readonly number[]) => NativeSubmitCheck;
  officeSubmitVerificationDelays(): number[];
  OfficeInputSubject: new () => NativeInputSubject;
  OfficeInputObject: new () => NativeInputObject;
  OfficeInputReceipts: new (perOwner: number, total: number) => NativeInputReceipts;
  officeInputReceiptQuery(json: string): { clientId: string; seq: number; fingerprint: string } | null | undefined;
  OfficeInputAttempt: new () => NativeInputAttempt;
  officePlainTerminalPrompt(input: string): boolean;
  officeTerminalInputFingerprint(input: string, rawInput: string | undefined, useMux: boolean | undefined,
    ifIdle: boolean, agentInput: boolean): string;
  officeValidLocalMuxName(name: string): boolean;
  officeTmuxPrepareViewerWindow(socket: string, name: string): { cols: number; rows: number } | null;
  officeTmuxAvailable(): boolean;
  officeMuxInputIntent(input: string, opencode: boolean, idleOnly: boolean, gated: boolean):
    { text: string; enter: boolean } | null | undefined;
  officeTmuxSource(commands: readonly (readonly string[])[]): string;
  officeResolveLocalShell(configured?: string): string;
  officeShellLoginArgs(shell: string): string[];
  officeReadPaneLiveness(output: string | null, session: string): PaneLiveness;
  officeCanObservePaneExit(hasPane: boolean, discovered: boolean, remote: boolean, docker: boolean): boolean;
  officeIsCleanPaneExit(status: number | undefined, signaled: boolean): boolean;
  OfficeChatRegistry: new () => NativeChatRegistry;
  OfficeChatCursors: new (file?: string, digest?: boolean) => NativeChatCursors;
  OfficeChatReads: new () => NativeChatReads;
  OfficeChatNotices: new (file?: string) => NativeChatNotices;
  OfficeChatArchive: new (directory: string) => NativeChatArchive;
  officeChatCalendar(at: number, timeZone?: string): { day: string; week: string };
  OfficeChatDatabase: { open(file: string): NativeChatDatabase };
  officeChatDatabaseImport(json: string, archive: string, destination: string): string;
  officeChatDatabaseRebuild(archive: string, destination: string): string;
  officeChatJournalAudit(directory: string, plainOnly: boolean, standingOnly: boolean): string;
  officeJournalDraft(encoded: string): string | undefined;
  officeJournalRequest(encoded: string): NativeJournalRequest;
  officeAdmitEmployee(request: {
    session?: string; parent?: string; servicePresent: boolean; owner?: string;
    separateWorkspace: boolean; username: string; admin: boolean;
  }, terminal: { id: string; owner?: string; pid?: number; exited: boolean },
    company: readonly EmployeeObservation[]): NativeEmployeeCaller | null | undefined;
  OfficeEmployeeJournal: { open(file: string): NativeEmployeeJournal };
  officeChatDatabaseCheck(file: string): Promise<string>;
  officeChatDatabaseBackup(source: string, destination: string): Promise<string>;
  OfficePendingDeliveries: { open(file: string, recover: boolean): NativePendingDeliveries };
  /** The checked state of `experts.json` now on disk (seeded when missing), as JSON. */
  officeExpertsRead(root: string, seedDirectory: string | undefined, now: number): {
    state?: string | null; problem?: NativeExpertsProblem | null;
  };
  /** Replace the state read as `expected`; `replaced` is false when the file moved on since. */
  officeExpertsReplace(root: string, seedDirectory: string | undefined, now: number, expected: string, next: string): {
    replaced: boolean; problem?: NativeExpertsProblem | null;
  };
  /** The registry's verdict on the `clis.json` whose bytes hash to `registry`, for the Office's expert mode check. */
  officePublishCliModes(root: string, registry: string | undefined, custom: string[]): void;
  officeReplaceCliRegistry(root: string, expected: Buffer | undefined, next: string): Promise<boolean>;
  OfficePhoneModes: new (directory?: string) => {
    readonly held: boolean;
    reload(now: number): void;
    status(id: string, fallback: string, now: number): string;
    set(id: string, mode: string, duration: number, now: number): void;
    prefer(id: string, mode: string, now: number): void;
  };
  OfficeWorkerCredentials: new (instanceId: string, key: Uint8Array) => NativeWorkerCredentials;
  OfficeBoxedCompany: { open(wire: string): NativeBoxedCompany };
  OfficeBoxedConfiguration: { open(path: string, selectedUrl?: string): NativeBoxedConfiguration };
  officeParseBoxedConfiguration(text: string): string;
  officeValidateBoxedJson(text: string): void;
  officeDockerDigest(wire: string): string;
  officeDockerTaskTransition(after: string, before?: string): boolean;
  officeDockerEphemeralTransition(after: string, before?: string): boolean;
  officePlanMoveTransition(before: string, after: string): string | null | undefined;
  officePlanReceiptFields(): string[];
  officeVerifyPlanProtocol(wire: string): boolean;
  officeVerifyInstalledPlanProtocol(digest: string): Promise<boolean>;
  officeInspectWorkerClient(root: string, digest: string, nodeMajor: number): string;
  officeParseWorkerClient(wire: string, digest: string): string;
  officeParseWorkerClientCredential(wire: string, digest: string, session: string): string;
  officePlanAccountStatusArguments(selection: string): string[];
  officeVerifyPlanAccountStatus(wire: string, provider: 'anthropic' | 'openai'): boolean;
  officePlanGenerationPaths(selection: string): string;
  officePlanSourceContext(wire: string, provider?: 'anthropic' | 'openai'): string;
  officeProjectPlanMaterial(selection: string, authDigest: string): string;
  officeEncodePlanPayload(selection: string, containerId: string, auth: string, identity: string): string;
  officePlanAuthDigest(auth: string): string;
  officePlanDestinationEnvironment(selection: string, inherited: string): string;
  officePlanReceiptScope(work: string): string;
  officeReadPlanReceipt(wire: string, live: boolean, scope?: string, home?: { dev: string; ino: string }): string;
  officePlanReceiptMatchesInstallation(initial: string, live: string): boolean;
  officeReattachedPlanToken(wire: string, expected: {
    scope: string; homeDev: string; homeIno: string; originalDevice: string; resultDigest: string; authDigest?: string;
  }): string;
  officeHasBoxedPublication(employee: string, row: string): boolean;
  officeBoxedStorageMounts(wire: string): string;
  officeBoxedMountConfiguration(wire: string): string;
  officeBoxedOriginal(wire: string, scope: { employee: string; session: string; deployment: string; boxed: boolean }): string;
  officeBoxedHistoricalDns(wire: string, scope: { employee: string; session: string; deployment: string; boxed: boolean }, expected: string): string[];
  OfficePlanSourceCapture: {
    bind(row: string, binding: string, deployment: string, boxId: string): NativePlanSourceCapture;
  };
  officePlanEvidenceFresh(started: number, now: number): boolean;
  officeStorageHolderConfiguration(source: string, scope: {
    image: string;
    operation: string;
    employee: string;
    boxId: string;
  }): string;
  officeInspectStorageHolder(output: string, id: string, expected: string): string;
  officeBoxedStorageProbeArguments(id: string): string[];
  officeDecodeBoxedStorage(output: string, reference: boolean): string;
  officeBoxedStorageMatchesDestination(held: string, destination: string, acrossRestart: boolean): boolean;
  officeReadStorageHolder(
    id: string,
    expected: string,
    recorded: { pid: number; birth: string } | undefined,
    effect: (event:
      | { action: 'read'; arguments: string[] }
      | { action: 'status'; arguments: string[]; attempt: number; limit: number }
      | { action: 'wait'; delay: number }
    ) => Promise<
      | { kind: 'output'; output: string }
      | { kind: 'status-failure'; failure: string; helper?: string }
      | { kind: 'waited' | 'refused' }
    >
  ): Promise<{ pid: number; value: string } | null | undefined>;
  officeDockerRecipeFields(): string[];
  officeDockerSource(employee: string, saved: string, protocol: string): NativeDockerSource;
  officeDockerRecipeDigest(wire: string, profile?: string): string;
  officeNativeThreadRead(profile: string, state: string): string | null | undefined;
  officeNativeThreadLaunch(profile: string, state: string, target: string): string;
  officeNativeRebootSelection(state: string, protocol: string): string | null | undefined;
  officeSuggestsReboot(evidence: RebootEvidence): boolean;
  OfficeRebootPlan: new () => NativeRebootPlan;
  officeRebootOffer(id: string, record: string, protocol: string, allowMissingPid: boolean):
    { workingDir: string; target: string } | RebootRestoreRejection['reason'];
  OfficeBoardIssues: { open(wire: string): NativeBoardIssues };
  officeLoadBoard(path: string): Promise<NativeBoardRevision>;
  officeLoadBoardNow(path: string): NativeBoardRevision;
  officeBoardIssue(operation: 'create' | 'edit', body: string, mayPlan: boolean): NativeBoardCardCommand;
  officeBoardTrack(body: string): NativeBoardCardCommand;
  officeBoardDecision(operation: string, body: string): NativeBoardDecision;
  officeBoardEntry(operation: string, body: string, actor: { by: string; name: string; owner: boolean; mayPlan: boolean }): NativeBoardEntry;
  officeBoardIdentity(caller: string): NativeBoardRead;
  officeBoardCapabilities(observation: string): NativeBoardRead;
  officeBoardWaiting(rooms: string, decisions: string, session: string | undefined, now: number,
    messages: (index: number) => string): string;
  officeBoardDecisionExact(decisions: string, id: string, revision: number, owner: boolean): NativeBoardRead;
  officeBoardNote(id: string, message: string | undefined, body: string): NativeBoardNote;
  officeBoardImport(body: string, context: string, by: string, at: number, authority: BoardImportAuthority): NativeBoardImport;
  OfficeWorkerRequest: abstract new (...args: never[]) => NativeWorkerRequest;
  OfficeWorkerKey: { open(path: string): NativeWorkerKey; readonly prototype: NativeWorkerKey };
  admitOfficeRequest(input: OfficeRequest): unknown;
  admitLimitedRequest(route: OfficeRoute, restricted: boolean, mixedIdentity: boolean, sameOrigin: boolean, upgrade: boolean): unknown;
  classifyOfficeRoute(route: OfficeRoute): unknown;
  isOfficeAppPage(route: OfficeRoute): boolean;
  officeRouteMatches(group: string, method: string, route?: string): boolean;
  officeAdminRoutes(): string[];
  officeStatusPage(): string;
  officeChatRoomAccess(canSeeCompany: boolean, agent: boolean, joined: boolean, publicRoom: boolean): unknown;
  officeChatRoomCommand(request: string): string;
  officeReadChatRetirement(path: string): string | null | undefined;
  officePublishChatRetirement(path: string, wire: string, expected?: string): MainStateProblem | null | undefined;
  officeChatInteraction(request: string): string;
  officeChatPollOpen(closed: boolean, expires: number | undefined, now: number): boolean;
  officeChatWindowSize(): number;
  officeChatPinnedIndices(times: Array<number | null>): number[];
  OfficeAssignmentGoals: new (root?: string) => {
    get(employee: string): string | null | undefined;
    update(employee: string, wire?: string): void;
  };
  officeEmptyPlanFallbackState(): string;
  OfficePlanFallbackStore: new (file: string) => {
    load(): string | null | undefined;
    readable(): boolean;
    save(wire: string): Promise<void>;
  };
  OfficePlanCost: new (root: string) => {
    record(session: string, cost: number, at?: number): Promise<void>;
    snapshot(): Promise<string>;
    flush(): Promise<void>;
  };
  OfficePlanHistory: new (root: string, startedAt?: number) => {
    refresh(wire: string): Promise<string>;
    rows(wire: string): Promise<string>;
    settled(): Promise<void>;
  };
  officePlanAllocationGroups(accounts: number, sessions: number, bindings: Array<number | null>): number[][];
  officePlanTerminalReport(wire: string): Promise<string>;
  officeSubscriptionBinding(provider: string, relocation?: string, openCodeEnv?: string): 'native' | 'opencode' | null | undefined;
  OfficePlanMoney: new () => {
    note(account: string, signal: 'extra-usage' | 'limit', now: number, extraUsageAt?: number): number | null | undefined;
    limitAt(account: string): number | null | undefined;
  };
  officeAssignmentGoalPlan(input: Omit<GoalPlanInput, 'desired'> & { desired: AssignmentGoal | undefined }): GoalPlan;
  officeAssignmentGoalText(cards: readonly AssignmentCard[]): AssignmentGoal | null | undefined;
  officeAssignmentGoalResumeLine(): string;
  officeAssignmentGoalBilling(input: Omit<GoalBilling, 'extraUsageAt'> & {
    extraUsageAt?: number;
    extraUsageKnown: boolean;
    permitExtraUsage: boolean;
    screen?: 'extra-usage' | 'limit';
    now: number;
  }): string | null | undefined;
  officeProviderBottomRows(screen: string): string;
  officePaneTurns(screen: string | null | undefined, glyph: string): import('../pane-turn-outcome.js').PaneTurn[];
  officePaneAccountRefusal(text: string): string | null | undefined;
  officePaneFailedAtOnce(acted: boolean, hasErrors: boolean): boolean;
  officeUsageLimitPause(cleanData: string, now: number): UsageLimitDetection | null | undefined;
  officeProviderModelFamily(word: string): string | null | undefined;
  officeProviderModelLimit(screen: string, now: number):
    (Omit<ModelLimitReading, 'resetAt'> & { resetAt?: number | null }) | null | undefined;
  officeProviderAccountLimit(screen: string, now: number): ScreenLimit | null | undefined;
  officeProviderScreenUsage(screen: string, now: number): 'limit' | 'extra-usage' | 'clear';
  officePlanExtraUsageHoldMs(): number;
  OfficePlanMoveWatch: new (phase: import('../plan-move.js').PlanMovePhase, overrides?: string) => {
    readonly checkMs: number;
    progress(elapsedMs: number): void;
    check(phase: import('../plan-move.js').PlanMovePhase, elapsedMs: number, overrides?: string): {
      action: 'wait' | 'interrupt' | 'release';
      reason: string;
      graceMs: number;
    };
  };
  officePlanMoveView(facts: {
    phase: import('../plan-move.js').PlanMovePhase;
    inFlight: boolean;
    resourceIntent: boolean;
    adoptingExisting: boolean;
    docker?: { companyPublished: boolean; handoffSubmitted?: boolean; retirementPending: boolean; canAbandon: boolean };
  }): {
    phase?: 'checking';
    resourcePhase?: 'verifying';
    backend?: 'docker';
    handoffState?: 'owed' | 'unconfirmed' | 'delivered';
    allowedActions?: ('continue-original' | 'abandon')[];
  };
  officePlanMoveComposerWait(elapsedMs: number, answeringFirstRun: boolean): boolean;
  officePlanMoveRecipe(wire: string): string;
  officePlanMoveBinding(wire: string): string | null | undefined;
  officePlanMoveSourceCurrent(before: string, actual: string): boolean;
  officePlanCompanyPublication(wire: string): {
    requireSource(company: string): void;
    requireSession(saved: string): void;
    projectSession(state: string, saved: string): string;
    requireRecipe(recipe: string, profile?: string): void;
    publish(company: string, recipe: string, profile?: string): string;
    ready(company: string): string;
  };
  officeBlockedLaunchEnvironmentKeys(): string[];
  officePlanMoveMaximumStates(seed: string, epoch: string): string;
  officePlanMoveJournalFits(wire: string): Promise<boolean>;
  OfficePlanMoveIntent: { parse(wire: string): NativePlanMoveIntent };
  OfficePlanImagePreparation: { parse(cursor: string): {
    protocolDigest(configured: string): string;
    requireImage(observed: string, active: string, configured: string):
      'inspect-installed' | 'qualify-reservation' | 'confirm-selection';
  } };
  officePlanMoveSeedScope(wire: string): boolean;
  officePlanMoveContainers(cursor: string): string;
  officePlanMoveRestoredCompatible(cursor: string, observed: string): boolean;
  OfficePlanMoveJournalLock: new (file: string) => NativePlanMoveJournalLock;
  OfficePlanMoveCapacity: new () => NativePlanMoveCapacity;
  OfficePlanMoveActivity: new () => NativePlanMoveActivity;
  OfficePlanAccountSnapshot: {
    capture(wire: string): NativePlanAccountSnapshot;
  };
  officeReadCodexUsage(binary: string, version: string): Promise<string | null>;
  OfficeSubscriptionUsageReader: new (version: string) => {
    read(profile: NativeUsageProfile, binary: string | undefined, cached: boolean): Promise<string>;
    refresh(profiles: NativeUsageProfile[], binary: string | undefined): Promise<string>;
  };
  officeCheckPlanDestination(wire: string, binary?: string): Promise<{
    seal(wire?: string): {
      mode(): 'claude' | 'codex';
      requireSelection(wire?: string): void;
      requireReservation(account: string, provider: string, digest: string): void;
    };
  }>;
  OfficePlanMoveRequesterEvidence: new (wire: string) => {
    matchesSubject(wire: string): boolean;
    matchesReservation(wire: string): boolean;
    matchesJournal(wire: string): boolean;
    matchesSourceBinding(wire: string): boolean;
    matchesPublishedBinding(current: string, publication: string): boolean;
    attendanceRefusal(wire: string, published: boolean): string | null | undefined;
    delegatePermission(wire: string): 'granted' | 'escalation' | null | undefined;
  };
  OfficePlanForceRequest: {
    parse(body?: string): {
      input(): string;
      permitsActor(ownerBrowser: boolean): boolean;
      sourceRefusal(boxed: boolean, session: string, generation?: number): string | null | undefined;
      prepareMove(source: string, mode: 'claude' | 'codex'): string;
    };
  };
  officePlanMoveRetentionNeeded(count: number): boolean;
  OfficePlanMoveHandoffs: new (file: string) => {
    initialize(now: number): void;
    owed(
      candidates: readonly import('../plan-move.js').PlanMoveOwedHandoff[],
      employee: string, session: string, now: number
    ): import('../plan-move-owed-handoff.js').OwedHandoffState | null | undefined;
    deliver(
      candidates: readonly import('../plan-move.js').PlanMoveOwedHandoff[],
      request: { moveId: string; employeeId: string; sessionId: string; now: number },
      effect: (step: NativeOwedHandoffEffect) => Promise<NativeOwedHandoffEvidence>
    ): Promise<import('../plan-move-owed-handoff.js').OwedHandoffResult>;
  };
  officePlanMoveHandoffDigest(text: string): string;
  /** When the Plans page's sign-in of `accountId` last ended signed in, as the Rust Office recorded it under `root`. */
  officePlanSignedInAt(root: string, accountId: string): number | null | undefined;
  OfficePlanCapabilities: new (root: string) => {
    write(wire: string): Promise<string>;
    read(session: string, request: string): Promise<string>;
    remove(session: string, request: string): Promise<void>;
  };
  OfficePlanRequestJournal: new (path: string) => {
    load(): Promise<string>;
    save(wire: string): Promise<void>;
  };
  officeValidatePlanRequest(wire: string): void;
  officeRestorePlanRequests(wire: string): string;
  officeIssuePlanApprovalNonce(): { nonce: string; nonceHash: string };
  officePlanApprovalNonceMatches(expected: string, nonce: string): boolean;
  officeReadPlanResourceAttempts(file: string, owner: string | undefined, id?: string): Promise<string>;
  officeStartPlanResourceAttempt(
    file: string, id: string, employee: string, owner: string | undefined, completed: string[]
  ): Promise<void>;
  officeSetPlanResourceAttemptPhase(
    file: string, id: string, owner: string | undefined, phase: 'dispatching' | 'not-started'
  ): Promise<void>;
  officePlanMoveFailureAction(mode: NativePlanMoveMode, failure: {
    phase: import('../plan-move.js').PlanMovePhase;
    released: boolean;
    completedBefore: boolean;
    ownerCancelled: boolean;
    accountChanged: boolean;
    recordedEffects: boolean;
  }): 'released' | 'retain-completion' | 'failed' | 'recovery-required';
  officeReleasePlanCandidate(candidate: {
    employee: string;
    candidateEmployee?: string;
    container?: string;
    recordedContainer?: string;
    deployment: string;
    boxId: string;
  }, effect: (event: {
    action: 'list' | 'inspect' | 'stop' | 'provider' | 'check-tools';
    arguments?: string[] | null;
  }) => Promise<NativePlanCandidateEvidence>): Promise<import('../docker-plan-candidate-release.js').DockerPlanCandidateRelease>;
  officeReconcilePlanRequest(
    phase: 'executing' | 'recovery-required',
    request: NativePlanRequestMoveIdentity,
    observed?: {
      identity: NativePlanRequestMoveIdentity;
      phase: import('../plan-move.js').PlanMovePhase;
      adoptedExisting: boolean;
      sourceCleanupVerified: boolean;
      progressChanged: boolean;
    }
  ): {
    follow: boolean;
    phase?: 'completed' | 'failed' | 'recovery-required' | null;
    error?: string | null;
    persist: boolean;
  } | null | undefined;
  officeQualifyWorkerImage(selection: string, inspect: (args: string[]) => Promise<string>): Promise<string>;
  officeObserveLaptopImage(image: string, read: (args: string[]) => Promise<string>): Promise<string>;
  officeSelectLaptopImage(configured: string, effects: (wire: string) => Promise<string>): Promise<string>;
  OfficeLaptopImageHistory: new (root: string) => {
    readable(): boolean;
    snapshot(): string;
    update(wire: string): boolean;
  };
  OfficeWorkerToolsProbe: new (image: string, legacy?: string) => {
    name(): string;
    configuration(): string;
    run(effects: (wire: string) => Promise<string>): Promise<string>;
  };
  officeWorkerToolsProbeReport(output: string): string;
  OfficePlanReaderConfiguration: new (scope: string, image: string) => NativePlanReaderConfiguration;
  officePlanRetainedAccountMount(id: string, provider: string, inspection: string): string;
  officeStopOriginalPlanSource(
    source: string,
    deployment: string,
    box: string,
    effect: (event: NativePlanStopEffect | { action: 'qualify-image' } | { action: 'read'; read: NativePlanSourceRead }) =>
      Promise<{ kind: 'read'; output?: string } | { kind: 'acknowledged' | 'refused' }>
  ): Promise<void>;
  officePlanStopObservationCurrent(deadline: number): boolean;
  officeDispatchPlanTarget: NativePlanTargetFlow;
  officeProvisionPlanTarget: NativePlanTargetFlow;
  officeInstallPlanTargetIdentity: NativePlanTargetFlow;
  officeIdentityHelperConfiguration(selection: string, image: string): string;
  officeIdentityHelperInspectArguments(id: string): string[];
  officeInspectIdentityHelper(id: string, configuration: string, observation: string, state?: 'created' | 'successful-exit'): string;
  officeRecordedPlanHelperMaterial(id: string, observation: string): string;
  officeRunPlanIdentityHelper(request: string, effect: (step: string) => Promise<string>): Promise<string>;
  officeVerifyPlanTarget: NativePlanTargetFlow;
  officeFinalizePlanTarget: NativePlanTargetFlow;
  officeReadPlanMoveJournal(file: string): Promise<Buffer | null | undefined>;
  officeLoadPlanMoveStartup(file: string): Promise<{
    wire: string;
    changes: { index: number; phase: import('../plan-move.js').PlanMovePhase; reason?: string | null }[];
  }>;
  officePlanMoveRestartPhases(
    observed: { phase: import('../plan-move.js').PlanMovePhase; resource: boolean }[]
  ): { phase: import('../plan-move.js').PlanMovePhase; reason?: string | null }[];
  officePlanRecoveryReceipt(file: string, id: string, action: 'pending' | 'confirm', record?: string): Promise<boolean>;
  OfficePlanMoveJournal: new (file: string, capacity: NativePlanMoveCapacity) => {
    requireCurrent(id: string, epoch: string, seedDigest: string, readCompleted: boolean, validate: (wire: string) => void): void;
  };
  officeRedactDiagnostic(text: string, maxUnits: number): string;
  officeAssignmentGoalIndicator(screen: string): GoalIndicator;
  officeAssignmentGoalLostToSignIn(screen: string): boolean;
  officeAssignmentGoalResumeDue(input: GoalStallInput): number | null | undefined;
  officeAssignmentGoalResumeSent(now: number, publishedAt: number, previous?: GoalResumeRecord): GoalResumeRecord;
  officeRulesReminder(cause: ContextResetCause, messages: number, hasPins: boolean): string;
  officeRulesRoom(room: { name: string; owner?: string; direct: boolean; archived: boolean }, owner?: string): boolean;
  officeRulesContent(messages: { kind: string; deleted: boolean; pinned: boolean }[]): { messages: number; hasPins: boolean };
  OfficeRulesReminders: new () => {
    observe(employee: string, session: string, reset: import('../session.js').SessionContextReset): void;
    pending(employee: string): boolean;
    conversationAt(employee: string): number;
    due(employee: string, eligible: boolean, now: number): { cause: ContextResetCause; at: number; revision: number } | null | undefined;
    sent(employee: string, revision: number, at: number): boolean;
  };
  officeChatNormalizeIcon(raw: string): string | null | undefined;
  officeAgentAvatarUrl(raw: string): boolean;
  officeChatPreparePost(request: string, text: string, observe: (encodedTarget: string) => string | undefined):
    { envelope: string; text?: string };
  officeChatMentionsName(body: string, name: string): boolean;
  officeChatBriefing(request: NativeBriefingRequest): string;
  officePaneQuote(text: string, max: number): string;
  officeChatWakesByMention(room?: boolean, office?: boolean): boolean;
  officeChatWake(pointers: Array<{ roomId: string; messageId: string }>): string;
  OfficeManagedHookWake: new () => NativeManagedHookWake;
  officeChatDeliveryReady(elapsedMs: number): boolean;
  officeChatRecipients(members: string[], to: string[] | undefined, sendingSession: string | undefined, system: boolean): string[];
  officeChatWaking(members: NativeDeliverySeat[], candidates: string[], message: NativeDeliveryMessage,
    directRoom: boolean, onlyMentions: boolean, reachable: string[]): string[];
  officeChatDeliverySelect(members: NativeDeliverySeat[], message: NativeDeliveryMessage, directRoom: boolean,
    onlyMentions: boolean, pollingPhones: boolean): { recipients: string[]; awake: string[] };
  officeChatVoiceTurn(members: NativeDeliverySeat[], message: NativeDeliveryMessage, session: string): boolean;
  officeChatUniqueName(members: string[], name: string): boolean;
  officeChatPhoneDecision(mode: string, message: NativeDeliveryMessage | undefined,
    session: string, name: string, unique: boolean): { allows: boolean; forcesWake: boolean };
  officeChatAppendAudit(file: string, record: string): Promise<string>;
  officeOwnerAppendAudit(file: string, request: string): Promise<string>;
  officeChatMutateMessage(file: string, request: string): Promise<string>;
  officeChatOwnerHistory(facts: OfficeHistoryFacts): boolean;
  officeChatHistoryAfter(previous?: number, latest?: number): number;
  officeChatRecent(times: number[], since?: number, limit?: number): number[];
  officeChatUnread(messages: OfficeChatMessage[], session: string, cursor?: OfficeChatCursor, limit?: number): { indices: number[]; more: boolean };
  officeChatCrossing(messages: OfficeChatMessage[], cursor: string, from: OfficeChatSender, after?: number):
    { count: number; latest: number[] } | null | undefined;
  officeCaller(read: (source: CredentialSource) => CredentialEvidence): unknown;
  officeRelated(caller: string, target: string, recorded: ReadSessionId): boolean;
  officeCoordinated(caller: string, target: string, rooms: OfficeRoomObservation[]): boolean;
  officeUpward(caller: string, target: string, recorded: ReadSessionId, predecessor: ReadSessionId,
    rooms: () => OfficeRoomObservation[]): boolean;
  officeEmployeeListed(employee: string | undefined, eligible: readonly string[]): boolean;
  officeSessionAccess(caller: string, target: string | undefined, input: boolean,
    observe: (observation: SessionObservation, id: string) => boolean): unknown;
  officeBoardCoordinator(session: string, rooms: OfficeRoomObservation[]): boolean;
  officeBoardPermissions(flags: BoardPermissionFlags | undefined, coordinator: boolean): EffectiveBoardPermissions;
}

const requireAddon = createRequire(import.meta.url);
let binding: OfficeModule | undefined;

interface BoxedClaudeSettings {
  attribution: { commit: string; pr: string };
  hooks: Record<string, { matcher?: string; hooks: { command: string; timeout: number }[] }[]>;
  statusLine: { command: string };
}

export function boxedClaudeHookSettings(): BoxedClaudeSettings {
  return JSON.parse(nativeOffice().officeBoxedClaudeHookSettings()) as BoxedClaudeSettings;
}

/**
 * The agent client in a laptop runs its own Node from its capsule, which carries the module at this path
 * (nix/worker-client-capsule.nix). A laptop has no office backend whose module could be found from PATH.
 */
const WORKER_CLIENT_NODE = '/opt/reverie-worker-client/bin/node';
export const WORKER_CLIENT_OFFICE_MODULE = '/opt/reverie-worker-client/lib/owner-sessions.node';

/** Where the module is: the client capsule's own copy, or the one beside the installed office backend. */
export function officeModulePath(execPath: string = process.execPath): string {
  if (execPath === WORKER_CLIENT_NODE) return WORKER_CLIENT_OFFICE_MODULE;
  const backend = ownerNativeBinary();
  const executable = backend.includes('/') ? resolve(backend) : (process.env.PATH ?? '').split(delimiter)
    .map(directory => resolve(directory, backend)).find(isExecutableRegularFile);
  if (!executable) throw new Error('The installed Office authority module is unavailable');
  return join(dirname(dirname(realpathSync(executable))), 'lib', 'owner-sessions.node');
}

export function nativeOffice(): OfficeModule {
  if (binding) return binding;
  const candidate = requireAddon(officeModulePath()) as Partial<OfficeModule>;
  for (const name of [
    'OwnerSessions', 'OfficeBackgroundTasks', 'OfficeBashObserver', 'OfficeStateSessions', 'officePublishMainState', 'officeConfirmMainStateRevision', 'officeSaveMainState', 'admitOfficeRequest', 'admitLimitedRequest', 'classifyOfficeRoute',
    'OfficeTabLayouts', 'officeTabLayoutLimits', 'officeValidateTabLayout',
    'isOfficeAppPage', 'officeRouteMatches', 'officeAdminRoutes', 'officeStatusPage', 'officeCaller',
    'officeRelated', 'officeCoordinated', 'officeUpward', 'officeEmployeeListed', 'officeSessionAccess',
    'officeBoardCoordinator', 'officeBoardPermissions',
    'OfficeWorkerCredentials', 'OfficeWorkerRequest', 'OfficeWorkerKey', 'officeDockerDigest', 'officeHasBoxedPublication', 'OfficeDockerCreate',
    'OfficePlanSourceCapture', 'officePlanEvidenceFresh',
    'officeBoxedStorageMounts', 'officeBoxedMountConfiguration', 'officeBoxedOriginal', 'officeBoxedHistoricalDns',
    'officeStorageHolderConfiguration', 'officeInspectStorageHolder', 'officeBoxedStorageProbeArguments',
    'officeDecodeBoxedStorage', 'officeBoxedStorageMatchesDestination', 'officeReadStorageHolder',
    'officeDockerHelperFailure', 'officeResourceHelperFailure', 'OfficeDockerRun',
    'OfficeBoxedCompany', 'OfficeBoxedConfiguration', 'officeParseBoxedConfiguration', 'officeValidateBoxedJson',
    'officeDockerRecipeFields', 'officeDockerSource', 'officeDockerRecipeDigest', 'officeNativeThreadRead',
    'officeNativeThreadLaunch', 'officeNativeRebootSelection',
    'officeSuggestsReboot', 'officeRebootOffer', 'OfficeRebootPlan',
    'OfficeBoardIssues', 'officeLoadBoard', 'officeLoadBoardNow', 'officeBoardIssue', 'officeBoardTrack', 'officeBoardDecision', 'officeBoardEntry', 'officeBoardIdentity', 'officeBoardCapabilities', 'officeBoardDecisionExact', 'officeBoardNote',
    'officeBoardWaiting', 'officeBoardImport',
    'officeValidLocalMuxName', 'officeCanObservePaneExit',
    'OfficeTerminalReplay', 'officeParseBrowserTerminalFrame', 'OfficeTerminalOutputBatch',
    'officeMuxInputIntent',
    'officeTmuxSource', 'officeResolveLocalShell', 'officeShellLoginArgs',
    'officeComposerGlyphVerified', 'officeComposerBody', 'officeClaudeBackgroundComposer', 'officePaneSignedOut', 'OfficeComposerLedger',
    'officeCliScreenPatternError', 'officeCliLaunchArguments', 'officeCliTokenMatches', 'officeMergeCliDefinition',
    'OfficePaneRules', 'OfficeActivityStreak', 'officePaneQuiet', 'officeConfirmPaneIdle',
    'OfficeFirstRunScan', 'officeNamedStartupScreen', 'officeStartupScreenShape', 'officeDecisionInputRefused', 'officeCrossAccountCopyStep',
    'officeCapacityStallLine', 'OfficeCapacityRetry',
    'officeNormalizeSessionOrder', 'officeMergeSessionOrder', 'officeRecomposeSessionOrder',
    'officeComposerLimitSurface', 'officeComposerDialogFooter', 'officeComposerTurnRunning',
    'officeComposerIdleRefusal', 'officeClaudeChipHoldsPrompt', 'officePlaceholderHoldsPrompt',
    'officePromptStillInComposer', 'OfficeSubmitCheck', 'officeSubmitVerificationDelays',
    'OfficeHookAuthority', 'OfficeHookCredential', 'OfficeSupervisedHookReports', 'officeBoxedClaudeHookSettings',
    'officeProviderHookEffects', 'officeProviderHookDisplay', 'officeProviderCallbackError', 'officeStatusTelemetryReport',
    'OfficeApprovalInbox', 'officeApprovalCapture', 'officeApprovalChoices', 'officeInspectApprovalCapture',
    'OfficeBoxedProviderObservation', 'officeBoxedLaptopWork', 'officeBoxedProviderExit',
    'officeBoxedProviderEnvironment', 'officeBoxedProviderArguments', 'officeBoxedContainerIncarnation', 'officeBoxedRecoveryPending',
    'officeBoxedRecoveryAdoption', 'officeProjectBoxedRecoveryAdoption',
    'officeBoxedProviderExitLines', 'officeRedactBoxedProviderOutput',
    'OfficeLiveSessions', 'officeLightSessionRead', 'OfficeLimitResume', 'OfficeTokenMaintenance',
    'OfficeRuntimeFlights', 'OfficeSessionCleanupFlights', 'officeRestartEligibility',
    'OfficeSubagentSources', 'officeSubagentFile', 'officeDiscoverSubagentDirectories',
    'OfficeSessionTab', 'OfficeSessionConversation', 'officeGeneratedSessionName', 'OfficeSessionTerminal', 'OfficeTerminalConnections', 'OfficeSessionWaits', 'officeTerminalControlPolicy', 'OfficeTerminalBuffer', 'OfficeMuxRegistry',
    'OfficeMuxPublication', 'officePublishMuxMetadata',
    'officeParseWaitSignals', 'officeResolveWaitSignals', 'officeNormalizeTerminalMatchText',
    'officeRecoveryComposerReady', 'officeDeliverRecoveryPrompt',
    'OfficeInputSubject', 'OfficeInputObject', 'OfficeInputReceipts', 'officeInputReceiptQuery', 'OfficeInputAttempt', 'OfficeOwnerStops',
    'OfficeProviderLaunch', 'OfficeProviderLaunchAcknowledgement', 'officeProviderLaunchHistory', 'officeProjectProviderState',
    'officeProviderScreenEvidence',
    'officePlainTerminalPrompt', 'officeTerminalInputFingerprint',
    'officeReadPaneLiveness',
    'officeTmuxPrepareViewerWindow', 'officeTmuxAvailable',
    'officeIsCleanPaneExit',
    'officeChatRoomAccess', 'officeChatRoomCommand', 'officeReadChatRetirement', 'officePublishChatRetirement',
    'officeChatPreparePost', 'officeChatAppendAudit', 'officeChatMutateMessage',
    'officeChatMentionsName', 'officeChatBriefing', 'officePaneQuote', 'officeChatWakesByMention', 'officeChatRecipients', 'officeChatWaking',
    'officeChatDeliverySelect', 'officeChatVoiceTurn', 'officeChatUniqueName', 'officeChatPhoneDecision', 'officeChatWake',
    'OfficeManagedHookWake', 'officeChatDeliveryReady',
    'officeOwnerAppendAudit',
    'officeChatInteraction', 'officeChatPollOpen', 'officeChatPinnedIndices', 'officeChatWindowSize',
    'officeAssignmentGoalPlan', 'officeAssignmentGoalIndicator', 'officeAssignmentGoalLostToSignIn',
    'OfficeAssignmentGoals', 'officeAssignmentGoalText', 'officeAssignmentGoalResumeLine', 'officeAssignmentGoalBilling',
    'officeEmptyPlanFallbackState', 'OfficePlanFallbackStore', 'OfficePlanCost', 'OfficePlanHistory', 'officePlanAllocationGroups', 'officePlanTerminalReport', 'officeSubscriptionBinding', 'OfficePlanMoney',
    'officeProviderBottomRows', 'officeUsageLimitPause', 'officePlanExtraUsageHoldMs', 'officeRedactDiagnostic',
    'OfficePlanMoveWatch', 'officePlanMoveComposerWait', 'OfficePlanMoveCapacity', 'officePlanMoveMaximumStates',
    'officePlanMoveRecipe', 'officeBlockedLaunchEnvironmentKeys',
    'officePlanMoveBinding', 'officePlanMoveSourceCurrent', 'officePlanCompanyPublication',
    'officePlanMoveJournalFits', 'officePlanMoveView',
    'OfficePlanMoveJournalLock', 'OfficePlanMoveJournal', 'OfficePlanMoveHandoffs', 'OfficePlanMoveActivity',
    'OfficePlanForceRequest', 'OfficePlanMoveIntent', 'OfficePlanImagePreparation', 'officePlanMoveSeedScope', 'OfficePlanMoveRequesterEvidence', 'OfficePlanAccountSnapshot',
    'officeReadCodexUsage', 'OfficeSubscriptionUsageReader', 'officeCheckPlanDestination',
    'officePlanMoveRetentionNeeded',
    'officePlanMoveHandoffDigest',
    'officePlanSignedInAt', 'OfficePlanCapabilities', 'OfficePlanRequestJournal', 'officeValidatePlanRequest',
    'officeRestorePlanRequests', 'officeIssuePlanApprovalNonce', 'officePlanApprovalNonceMatches',
    'officePlanMoveContainers', 'officePlanMoveRestoredCompatible',
    'officeReadPlanResourceAttempts', 'officeStartPlanResourceAttempt', 'officeSetPlanResourceAttemptPhase',
    'officePlanMoveFailureAction', 'officeReconcilePlanRequest', 'officeReleasePlanCandidate',
    'officeStopOriginalPlanSource', 'officePlanStopObservationCurrent', 'officeDispatchPlanTarget', 'officeProvisionPlanTarget',
    'officeInstallPlanTargetIdentity', 'officeRunPlanIdentityHelper',
    'officeIdentityHelperConfiguration', 'officeIdentityHelperInspectArguments', 'officeInspectIdentityHelper',
    'officeRecordedPlanHelperMaterial',
    'officeVerifyPlanTarget', 'officeFinalizePlanTarget', 'OfficePlanReaderConfiguration', 'officePlanRetainedAccountMount', 'officeQualifyWorkerImage', 'officeObserveLaptopImage', 'officeSelectLaptopImage',
    'OfficeWorkerToolsProbe', 'officeWorkerToolsProbeReport', 'OfficeLaptopImageHistory',
    'officeReadPlanMoveJournal',
    'officeLoadPlanMoveStartup', 'officePlanMoveRestartPhases',
    'officePlanRecoveryReceipt',
    'officePlanMoveTransition', 'officeDockerTaskTransition', 'officeDockerEphemeralTransition',
    'officePlanReceiptFields', 'officeVerifyPlanProtocol', 'officeVerifyInstalledPlanProtocol', 'officePlanReceiptScope', 'officeReadPlanReceipt',
    'officeInspectWorkerClient', 'officeParseWorkerClient', 'officeParseWorkerClientCredential',
    'officePlanAccountStatusArguments', 'officeVerifyPlanAccountStatus',
    'officePlanReceiptMatchesInstallation', 'officeReattachedPlanToken',
    'officePlanGenerationPaths', 'officePlanDestinationEnvironment', 'officePlanSourceContext',
    'officeProjectPlanMaterial', 'officeEncodePlanPayload', 'officePlanAuthDigest',
    'officePaneTurns', 'officePaneAccountRefusal', 'officePaneFailedAtOnce',
    'officeProviderModelFamily', 'officeProviderModelLimit', 'officeProviderAccountLimit', 'officeProviderScreenUsage',
    'officeAssignmentGoalResumeDue', 'officeAssignmentGoalResumeSent',
    'officeRulesReminder', 'officeRulesRoom', 'officeRulesContent', 'OfficeRulesReminders',
    'officeChatNormalizeIcon', 'officeAgentAvatarUrl',
    'officeChatOwnerHistory', 'officeChatHistoryAfter',
    'officeChatRecent', 'officeChatUnread', 'officeChatCrossing',
    'OfficePendingDeliveries', 'OfficePhoneModes',
    'officeExpertsRead', 'officeExpertsReplace', 'officePublishCliModes', 'officeReplaceCliRegistry',
    'OfficeChatDatabase', 'officeChatDatabaseCheck', 'officeChatDatabaseBackup',
    'officeChatDatabaseImport', 'officeChatDatabaseRebuild', 'officeChatJournalAudit',
    'officeJournalDraft', 'officeJournalRequest', 'officeAdmitEmployee', 'OfficeEmployeeJournal',
    'OfficeChatArchive', 'officeChatCalendar', 'OfficeChatRegistry', 'OfficeChatReads', 'OfficeChatCursors', 'OfficeChatNotices',
  ] as const) {
    if (typeof candidate[name] !== 'function') throw new Error('Invalid native Office authority module');
  }
  binding = candidate as OfficeModule;
  return binding;
}
