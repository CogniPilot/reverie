import { realpathSync } from 'node:fs';
import type { SessionFileLocations } from '../session-files.js';
import { createRequire } from 'node:module';
import { delimiter, dirname, join, resolve } from 'node:path';
import { isExecutableRegularFile } from '../utils/executable-file.js';
import { ownerNativeBinary } from './native-store.js';
import type {
  AssignmentGoal, ContextResetCause, GoalBilling, GoalIndicator, GoalPlan, GoalPlanInput, GoalResumeRecord, GoalStallInput,
} from '../assignment-goal-policy.js';
import type { AssignmentCard } from '../board-types.js';
import type { BoardPermissionFlags, EffectiveBoardPermissions } from '../board-permissions.js';
import type { DockerAbsentSessionScope } from '../docker-absent-reprovision-proof.js';
import type { FullAccessCheck } from '../full-access-default.js';
import type { NativePendingDeliveries } from '../chatroom-pending-delivery.js';
import type { ActiveBashTool, BackgroundTask, BackgroundTaskStats } from '../types/tools.js';
import type { RebootAdmission, RebootObservations, RebootRestoreRejection } from '../reboot-restore.js';
import type { NativeSavedSessions, NativeTabLayouts, NativeUsageHistory } from '../state-store.js';
import type { ProviderLaunchTransport } from '../provider-launch-publication.js';
import type { NativeRebootPlan } from '../web/reboot-restore-registry.js';
import type { NativeDeletionDispatch, NativeDeletionReview, NativeLiveSessions } from '../rust-front/live-session-map.js';
import type { NativeModelCheck, SessionModelTarget } from '../rust-front/session-models.js';
import type { NativeEffectDriver, NativeEffectTurn } from '../rust-front/session-effects.js';
import type { NativeRunSummaries } from '../run-summary.js';
import type { NativeRuntimeFlights, RestartEvidence } from '../session-restart-policy.js';
import type { NativeViewerRepairs } from '../worker-viewer-reconnect.js';
import type { NativeSubagentBatch, NativeSubagentReadClaim, NativeSubagentSources, SubagentDirectory } from '../subagent-watcher.js';
import type { NativeLaunchFlights } from '../web/session-launch-claims.js';
import type { NativeCreationAdmission } from './session-create-admission.js';
import type { ChatMessage, ChatRoom } from '../chatroom-store.js';
import type { AttachmentDetectedType, ImageDetectedEvent, NiceConfig, PaneExit, SessionColor, SessionNameSource } from '../types/index.js';
import type { ClaudeMode, CustomModelBookkeeping, DisplayModel, SessionAttachmentHistoryItem } from '../types/index.js';
import type { PaneLiveness } from '../signal-target.js';
import type { ModelLimitReading, PaneRefusal } from '../employee-model-policy.js';
import type { SubscriptionProfile } from '../subscription-profiles.js';
import type { SessionContextReset } from '../session.js';
import type { SessionMode, SessionStatus } from '../types/index.js';
import type { DockerPlanCandidateRelease } from '../docker-plan-candidate-release.js';
import type { OwedHandoffState, OwedHandoffResult } from '../plan-move-owed-handoff.js';
import type { PaneTurn } from '../pane-turn-outcome.js';
import type { PlanMovePhase, PlanMoveSourceViewRetirement, PlanMoveOwedHandoff } from '../plan-move.js';
import type { MuxWorkerCommand, NativeWorkerViewerEndpoint, PtyWorkerCommand, PtyWorkerRequest, WorkerSettings } from '../worker-execution.js';
import type { NativeDirectPty } from '../rust-front/direct-pty.js';
import type { ScreenLimit } from '../plan-limit-policy.js';
import type { MuxSession } from '../mux-interface.js';
import type { DecisionAge, FirstRunScanEnd, FirstRunScanLimits, FirstRunScanStep, StartupScreenStatus } from '../session-first-run-screens.js';
import type { DockerWorkerGpu } from '../docker-worker-gpu.js';
import type { DockerTaskFailure } from '../docker-continuation-task.js';
import type { NativeSessionWaits, NativeWaitPaneWatches, ParsedWaitSignals, WaitPaneScope, WaitSignal } from '../web/session-wait-registry.js';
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

export interface NativeClaudeDeliveryMark {
  readonly offset: number;
  find(line: string, consumed: number[]): Promise<number | null | undefined>;
}

export interface NativeCodexHistoryRow {
  sessionId: string;
  originator?: string;
  workingDir: string;
  sizeBytes: number;
  modifiedMs: number;
  firstPrompt?: string;
  lastPrompt?: string;
}

export interface NativeCodexHistory {
  scan(root: string, previews: boolean): Promise<NativeCodexHistoryRow[]>;
}

interface NativeScreenOptions {
  composerMark?: string;
  composerGlyph?: string;
  askCrossAccount: boolean;
}

export interface NativePromptLine {
  clean: string;
  message: boolean;
  visible: boolean;
  alias?: string | null;
  text: string[];
  usage?: { input?: number | null; output?: number | null } | null;
  resultCost?: number | null;
  rawFallback: boolean;
  taskTicket?: number | null;
}

interface NativeTaskTransitions {
  tasks: BackgroundTask[];
  malformed: boolean;
}

export type MaintenanceMode = 'compact' | 'clear';

export interface NativeAutomationTurn {
  command(working: boolean): string | null | undefined;
  writeCurrent(): boolean;
  retire(): void;
}

export interface NativeResumeReport {
  take(): { attempt?: number | null; reason?: 'working' | 'input-not-confirmed' | null } | null | undefined;
}

export interface NativeResumeSchedule {
  at: number;
  delayMs: number;
  attempt: {
    listen(dispatch: (turn: NativeAutomationTurn) => Promise<boolean>, completed: (report: NativeResumeReport) => void): void;
  };
  resetAt: number;
  matched: string;
}

export interface NativeMaintenanceOutcome {
  generation: number;
  mode: MaintenanceMode;
  tokens: number;
  threshold: number;
  prompt?: string | null;
}

export interface RestoredSessionAutomation {
  thresholdWarnings: Array<{ mode: MaintenanceMode; threshold: number }>;
  resume?: NativeResumeSchedule | null;
  usageWarning?: string | null;
}

interface NativePromptSettlement {
  kind: 'complete' | 'failed' | 'plain';
  resultWire?: string | null;
  cost?: number | null;
}

export interface NativePaneDeadline {
  readonly id: number;
  readonly delayMs: number;
  listen(onElapsed: () => void): void;
}

export interface NativeBashObserver {
  workingDir: string;
  enabled: boolean;
  feed(data: string, clean: boolean, now: number, monotonic: number): ActiveBashTool[];
  nextDeadline(monotonic: number): NativePaneDeadline | null | undefined;
  finishDeadline(id: number, monotonic: number): ActiveBashTool[] | null | undefined;
  normalize(path: string): string;
  inside(path: string): boolean;
  equivalent(left: string, right: string): boolean;
  deduplicate(paths: string[]): string[];
  tracks(path: string): boolean;
  tracked(): { raw: string; normalized: string }[];
  tools(): ActiveBashTool[];
  clear(): void;
  stop(): void;
}

export interface NativeSessionArtifacts {
  ignores(path: string): boolean;
  schedule(path: string): NativePaneDeadline | null | undefined;
  finish(path: string, generation: number, timestamp: number): (ImageDetectedEvent & {
    extension?: string | null;
    attachmentType?: AttachmentDetectedType | null;
  }) | null | undefined;
  close(): void;
}

interface NativePaneIdleStep {
  readonly action: 'read' | 'recheck' | 'working' | 'announce-idle' | 'already-idle';
  readonly next?: NativePaneDeadline;
}

export interface NativePaneActivity {
  readonly working: boolean;
  readonly watching?: string | null;
  readonly probeWorking?: boolean | null;
  readonly probeInFlight: boolean;
  noteWorking(): boolean;
  noteIdle(): void;
  clearWatching(): void;
  beginProbe(now: number): number | null | undefined;
  joinProbe(): Promise<boolean | null | undefined> | null | undefined;
  shareProbe(id: number): Promise<boolean | null | undefined> | null | undefined;
  completeProbe(id: number, working?: boolean, watching?: string): boolean | null | undefined;
  cancelProbe(id: number): void;
  resolveProbe(id: number, current: boolean, working?: boolean): void;
  rejectProbe(id: number, error: unknown): void;
  composerSeen(): NativePaneDeadline | null | undefined;
  elapsed(id: number, lastActivityAt: number, now: number): NativePaneIdleStep | null | undefined;
  observed(id: number, currentObservation: boolean, working: boolean | undefined, lastActivityAt: number, now: number,
    starting: boolean): NativePaneIdleStep | null | undefined;
  discardReads(): void;
}

interface NativeFirstRunScan {
  readonly retryDelayMs: number;
  readonly captureUnits: number;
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
  nextRetry(): NativePaneDeadline | null | undefined;
  claimRead(now: number, inputHeld: boolean, retry?: number): number | null | undefined;
  discardRead(claim: number): void;
  answering(id: string, now: number): boolean;
  read(now: number, screen: string, options: NativeScreenOptions): FirstRunScanStep;
  readClaimed(claim: number, now: number, screen: string, options: NativeScreenOptions): FirstRunScanStep;
  claimKey(claim: number): boolean;
  keyCurrent(claim: number): boolean;
  startup(now: number, screen: string, options: NativeScreenOptions): StartupScreenStatus | null | undefined;
  observeDecision(now: number, scope: string | undefined, screen: string | undefined,
    options: NativeScreenOptions, boxedReport?: string): DecisionAge | null | undefined;
  refund(id: string): void;
  settleKey(claim: number, confirmedRefused: boolean): void;
}

/** A failure of the Rust experts store in the console's words. `uncertain`: the write may have reached the disk. */
export interface NativeExpertsProblem {
  status: number;
  message: string;
  uncertain: boolean;
}

export interface NativeConsolePty {
  current(): boolean;
  reaped(): boolean;
  observeExit(): void;
  exitConfirmed(): boolean;
  stop(admitted: () => boolean, requireExit?: boolean): Promise<boolean>;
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
  phase: PlanMovePhase;
}

export interface NativePlanAbandonmentKey {
  id: string;
  employee: string;
  owner: string | undefined;
}

export interface NativePlanAbandonmentRecord {
  key: NativePlanAbandonmentKey;
  requestDigest: string | undefined;
  phase: PlanMovePhase;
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
  phase?: PlanMovePhase | null;
  mode?: NativePlanMoveMode | null;
  refusal?: { message: string; status: number } | null;
}

type NativePlanRetryStep =
  | { action: 'run'; mode: NativePlanMoveMode }
  | { action: 'wait'; delayMs: number }
  | { action: 'read' };

type NativePlanRetryResult =
  | { kind: 'attempt'; attempt: {
    phase: PlanMovePhase;
    error?: string;
    retirement?: PlanMoveSourceViewRetirement;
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
  phase?: PlanMovePhase | null;
}

type NativePlanMoveEffectReply =
  | { kind: 'observed'; observation: NativePlanMoveCursor }
  | { kind: 'retired'; retirement?: PlanMoveSourceViewRetirement }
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
  useMux: boolean;
  docker: boolean;
  remote: boolean;
  workerSocket?: string;
  remoteViewer: boolean;
  resourceLaunch: boolean;
  discovered: boolean;
  dockerContinuation: boolean;
  restoredHold: boolean;
  restoredUnconfirmedInput?: boolean;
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

interface UsageLimitDetection {
  resetAt: number;
  matched: string;
}

export interface NativeSessionEdit {
  current(): boolean;
  takeTitle(source: NativeSessionSource, tab: NativeSessionTab, conversation: NativeSessionConversation,
    runtime: NativeSessionRuntime): NativeSessionTitle | null | undefined;
}

export interface NativeSessionTitle {
  current(): boolean;
  append(path: string, conversation: string): Promise<boolean>;
}

export interface NativeSessionTab {
  readonly name: string;
  readonly nameSource: SessionNameSource;
  rename(name: string): void;
  renameIfChanged(name: string): boolean;
  autoNameTitle(title: string, maxUnits: number): boolean;
  readonly color: SessionColor;
  setColor(color: string): boolean;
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

export type NativeRuntimeThread =
  | { key: string; thread: string; legacyJson?: null }
  | { key: string; thread?: null; legacyJson: string };

interface NativeLaunchAliases {
  sessionId: string;
  explicitResume?: string;
  ompResume?: string;
  codexResume?: string;
  configuredResume?: string;
}

export interface NativeSessionConversation {
  readonly id: string | null;
  readonly pending: boolean;
  readonly firstHand: boolean;
  readonly chain: readonly string[];
  beginSelection(): void;
  cancelSelection(): void;
  useLaunchAlias(id: string): void;
  completeInteractiveLaunch(launch: {
    aliases: NativeLaunchAliases;
    mux?: { restored: boolean; respawned: boolean; actualResume?: string };
    resumeSource: 'configured' | 'runtime-selected' | 'legacy-chain';
    remote: boolean;
  }): void;
  launchCandidates(sessionId: string, explicitResume?: string): string[];
  observe(id: string, firstHand: boolean): ConversationChange;
  observeProviderHook(terminal: NativeSessionTerminal, event: string, now: number, monotonic: number, id?: string): {
    idChanged: boolean;
    recordChanged: boolean;
    recordSummary: boolean;
  };
  observeRecovery(id: string, previous?: string): ConversationChange;
  restorePromptCache(json: string): void;
  promptCacheJson(): string | null | undefined;
  reportPromptCache(json: string, now: number): boolean;
  runtimeThreads(): NativeRuntimeThread[];
}

export interface NativeRuntimeChange {
  replaceRecipe(runtime: NativeSessionRuntime, environment: NativeSessionEnvironment, conversation: NativeSessionConversation, recipe: {
    mode: SessionMode;
    acceptsPrompts: boolean;
    source: string;
    previousLegacyField?: string;
    legacy?: { field: string; threadKey: 'continue-session' | 'resume-session-id' };
    subscription?: string;
    customModel?: string;
    model?: string;
    effort?: string;
    effortField?: string;
    environment: NativeEnvEntry[];
  }): void;
  refreshAccount(runtime: NativeSessionRuntime, environment: NativeSessionEnvironment, request: {
    mode: SessionMode;
    source: string;
    subscription?: string;
    environment: NativeEnvEntry[];
  }): void;
  rollback(runtime: NativeSessionRuntime, environment: NativeSessionEnvironment, conversation: NativeSessionConversation): boolean;
}

export interface NativeEmployeeRecoveryDispatch {
  readonly phase: 'staged' | 'armed' | 'observed' | 'held' | 'refused';
  readonly issued: boolean;
  readonly acknowledged: boolean;
  readonly retainedObservation: boolean;
  acknowledgePublication(): boolean;
  armRetainedObservation(): boolean;
  allowsContinuation(observation: boolean): boolean;
  armContinuation(parent: NativeEmployeeRecoveryDispatch, observation: boolean): boolean;
  claimDispatch(observation: boolean): boolean;
  markObserved(): boolean;
  refuseUnissued(): boolean;
  hold(): void;
}

export type NativeStoppedEmployeeRecovery = 'capture' | 'current' | 'fence' | 'can-release' | 'release' | 'released';

interface NativeRecoveryRequest {
  forceRestart?: boolean;
  confirmSessionId?: string;
}

export interface NativeRuntimeRequest extends NativeRecoveryRequest {
  mode: string;
  source: { kind: 'subscription'; profileId: string } | { kind: 'local'; endpointId: string };
  model?: string;
  effort?: string;
}

export type WakeObservation = 'local-running' | 'local-stopped' | 'healthy' | 'dead' | 'unknown' | 'docker';
export type RestoreWakeOutcome = 'restored' | 'refused' | 'unconfirmed';
type WakeAdmission = 'record-running' | 'native-health-unconfirmed' | 'changed-or-stopping'
  | 'disabled-or-retry-limited' | 'wake-failed' | 'start-unconfirmed';
type WakePublication = 'announce' | 'prompt' | 'wake-failed' | 'start-unconfirmed' | 'terminal-ended' | 'docker-destination-stopped';
interface NativeWakeDispatch {
  prepare(observed: WakeObservation): 'claim' | WakeAdmission;
  claimed(current: boolean, observed?: WakeObservation): 'attach' | 'restore' | WakeAdmission;
  started(current: boolean, reply: RestoreWakeOutcome | 'attached' | 'stopped'): 'inspect' | WakePublication;
  inspected(current: boolean, result: PaneEndResult): WakePublication;
  interrupt(): 'wake-failed' | 'start-unconfirmed';
}

export interface NativeEmployeeRuntimeClaim {
  readonly __nativeEmployeeRuntimeClaim: unique symbol;
  readonly restart: boolean;
}

interface NativeEmployeeRuntimeFlights {
  beginRestart(session: string, desiredRunning?: boolean): NativeEmployeeRuntimeClaim | null | undefined;
  beginWake(session: string): NativeEmployeeRuntimeClaim | null | undefined;
  capture(session: string): NativeEmployeeRuntimeClaim | null | undefined;
  occupied(session: string): boolean;
  hasRestart(session: string): boolean;
  current(claim: NativeEmployeeRuntimeClaim): boolean;
  cancel(claim: NativeEmployeeRuntimeClaim): void;
  cancelSession(session: string): void;
  cancelForRebind(session: string, keep?: NativeEmployeeRuntimeClaim): void;
  finish(claim: NativeEmployeeRuntimeClaim): boolean;
  restartCurrent(claim: NativeEmployeeRuntimeClaim, running?: boolean): boolean;
  beginRestartPublication(claim: NativeEmployeeRuntimeClaim): boolean;
  restartPublicationCurrent(claim: NativeEmployeeRuntimeClaim, running?: boolean): boolean;
  acknowledgeRestartPublication(claim: NativeEmployeeRuntimeClaim): boolean;
  restartRollbackReady(claim: NativeEmployeeRuntimeClaim): boolean;
  beginRestartRollback(claim: NativeEmployeeRuntimeClaim, running?: boolean): { desiredRunning?: boolean } | null | undefined;
  restartRollbackCurrent(claim: NativeEmployeeRuntimeClaim, running?: boolean): boolean;
}

interface NativeRuntimeGeneration {
  readonly __nativeRuntimeGeneration: unique symbol;
}

export interface NativeVersionProbe {
  readonly __nativeVersionProbe: unique symbol;
  listen(elapsed: () => void): void;
}

interface NativeLaunchInspection {
  readonly __nativeLaunchInspection: unique symbol;
  run(read: (pid: number) => Promise<FullAccessCheck | undefined>):
    Promise<FullAccessCheck | null | undefined>;
}

interface NativeDisplayConfigRead {
  readonly __nativeDisplayConfigRead: unique symbol;
}

export interface NativeModeSwitch {
  readonly original: SessionMode;
  admit(facts: { local: boolean; pinned: boolean; enabled: boolean; occupied: boolean; busy: boolean }):
    'placement' | 'unpinned' | 'unchanged' | 'disabled' | 'occupied' | 'busy' | 'stale' | null | undefined;
  begin(original: boolean, busy: boolean): 'select' | 'busy' | 'stale';
  select(original: boolean, acceptsPrompts: boolean): boolean;
  restore(original: boolean, acceptsPrompts: boolean): boolean;
  current(): boolean;
  settle(original: boolean, observed: 'restarted' | 'refused' | 'unconfirmed'): 'publish' | 'restore' | 'hold' | 'stale';
}

export interface NativeSessionRuntime {
  readonly mode: SessionMode;
  readonly acceptsPrompts: boolean;
  readonly resumeId: string | null | undefined;
  readonly version: string | null | undefined;
  readonly priority: NiceConfig;
  readonly cliBanner: { model: string; accountType: string; latestVersion: string };
  readonly needsCliBanner: boolean;
  observeCliBanner(output: string): boolean;
  updatePriority(enabled?: boolean, niceValue?: number): void;
  setResumeId(id?: string): void;
  select(mode: SessionMode, acceptsPrompts: boolean): void;
  modeSwitch(target: SessionMode): NativeModeSwitch;
  launchText(field: NativeLaunchText): string | null | undefined;
  setLaunchText(field: NativeLaunchText, value?: string): void;
  providerOptions(field: string): string | null | undefined;
  providerLaunchOptions(useCustomModel: boolean, field?: string): string;
  setProviderOptions(field: string, value?: string): void;
  readonly customModelOptions: string | null | undefined;
  replaceCustomModel(environment: NativeSessionEnvironment, value: string | undefined, assign: NativeEnvEntry[]):
    { removedEnvKeys: string[]; previousConfigDir?: string | null };
  readonly subscriptionProfile: string | null | undefined;
  setSubscriptionProfile(value?: string): void;
  beginAssignedRuntimeChange(source: NativeSessionSource, environment: NativeSessionEnvironment, conversation: NativeSessionConversation): NativeRuntimeChange;
  generation(): NativeRuntimeGeneration;
  generationCurrent(generation: NativeRuntimeGeneration): boolean;
  versionProbe(docker: boolean): NativeVersionProbe | null | undefined;
  cancelVersionProbe(): void;
  versionProbeCurrent(probe: NativeVersionProbe): boolean;
  observeVersion(version: string, probe?: NativeVersionProbe): boolean;
  launchInspection(pid: number, delayMs: number, retries: number): NativeLaunchInspection;
  launchInspectionCurrent(inspection: NativeLaunchInspection): boolean;
  cancelLaunchInspection(): void;
  noteModelReport(source: string, model: string): boolean;
  displayModel(custom?: string, launch?: string): DisplayModel | null | undefined;
  beginDisplayConfig(): NativeDisplayConfigRead;
  observeDisplayConfig(read: NativeDisplayConfigRead, model?: string): boolean;
  cancelDisplayConfig(): void;
}

type NativeLaunchText = 'model' | 'claude-mode' | 'allowed-tools' | 'effort' | 'advisor-model';

export type NativeCompactionReport = 'started' | 'finished' | 'interrupted';

declare const paneOperation: unique symbol;
export interface NativePaneOperation {
  readonly [paneOperation]: true;
}

export type NativeMuxStartupPane = 'live' | 'dead' | 'missing' | 'unknown';
export type NativeRestoreTarget = 'surviving-pane' | 'launch';
export type NativeMuxStartupRefusal = 'unconfirmed-pane' | 'provider-held' | 'owner-stop-held' |
  'viewer-endpoint' | 'unconfirmed-respawn' | 'changed';
type NativeMuxStartupEffect = 'attach' | 'confirm-held-viewer' | 'respawn' | 'create' | 'recreate' |
  NativeMuxStartupRefusal;
declare const muxStartup: unique symbol;
export interface NativeMuxStartup {
  readonly [muxStartup]: true;
  run(effect: (action: NativeMuxStartupEffect) => Promise<boolean>): Promise<boolean>;
}

declare const historyRefresh: unique symbol;
interface NativeHistoryRefresh {
  readonly [historyRefresh]: true;
}

export interface NativeHistoryIndex {
  replace(rows: string, now: number): void;
  snapshot(): string;
  isStale(now: number, ttlMs?: number): boolean;
  beginRefresh(now: number): NativeHistoryRefresh | null | undefined;
  finishRefresh(refresh: NativeHistoryRefresh): void;
}

export type NativeMuxRestartKind = 'force' | 'automatic-dead' | 'owner-dead';

type ProviderPreparationEffect = 'full-access-default' | 'claude-profile' | 'codex-workspace-trust'
  | 'workspace-summary-hooks' | 'codex-hook-trust';
export type NativeProviderPreparation = NativeEffectDriver<ProviderPreparationEffect>;
export type NativeProviderPreparationTurn = NativeEffectTurn<ProviderPreparationEffect>;
declare const muxRestart: unique symbol;
export interface NativeMuxRestart {
  readonly [muxRestart]: true;
  readonly action: 'force' | 'dead-only' | 'live' | 'refused';
}

declare const muxRestartTurn: unique symbol;
interface NativeMuxRestartTurn {
  readonly [muxRestartTurn]: true;
  readonly dispatching: boolean;
}

interface NativeMuxRestartDriver {
  run(effect: (turn: NativeMuxRestartTurn) => Promise<boolean>): Promise<boolean>;
}

type NativeRestartCommand = 'force' | 'dead-only' | 'confirm-pane' | 'publish-hooks' | 'refuse-hooks' | 'continue';

declare const viewerProbe: unique symbol;
interface NativeViewerReconnect {
  readonly _viewerReconnect: unique symbol;
}

interface NativePaneScreenRead {
  readonly _paneScreenRead: unique symbol;
}

interface NativePaneInspection {
  readonly _paneInspection: unique symbol;
}

interface NativePaneEndObservation {
  readonly _paneEndObservation: unique symbol;
  waitForExit(budgetMs: number, observe: () => Promise<boolean | undefined>): Promise<boolean>;
}

export type PaneEndResult = 'changed' | 'ended' | 'no-exit';
export type PaneInspectionResult = 'outer-pane-responsive' | 'pane-observation-unconfirmed' | 'viewer-subject-changed';

export interface NativeViewerProbe {
  readonly [viewerProbe]: true;
}

declare const boxedViewerProof: unique symbol;
export interface NativeBoxedViewerProof {
  readonly [boxedViewerProof]: true;
  waitForCensus(read: () => boolean): Promise<boolean>;
}

export interface NativeViewerProbeRetry {
  readonly delayMs: number;
  wait(): Promise<boolean>;
}

interface NativeCandidateStop {
  admit(terminal: NativeSessionTerminal, observed: {
    admitted: boolean;
    client: 'absent' | 'viewer' | 'verified-console' | 'unverified';
    multiplexed: boolean;
    hasSlot: boolean;
    pane?: {
      sessionId: string; owner?: string; sameRecord: boolean; guarded: boolean;
      remote: boolean; docker: boolean; discovered: boolean;
    };
  }): NativeSessionStop;
}

export type NativeStopMuxEffect = 'none' | 'detach' | 'end' | 'end-candidate' | 'verify-empty';

export type NativeMuxEndReply = 'not-issued' | 'acknowledged' | 'refused';

export interface NativeSessionStop {
  readonly failure: string;
  current(terminal: NativeSessionTerminal): boolean;
  beginWithProvider(terminal: NativeSessionTerminal, hooks: NativeHookAuthority,
    client: 'absent' | 'viewer' | 'console' | 'direct', original?: NativeConsolePty): void;
  takeClient(terminal: NativeSessionTerminal): 'none' | 'end-viewer' | 'stop-console' | 'require-console-exit' | 'detach-console';
  settleClient(terminal: NativeSessionTerminal): NativeStopMuxEffect;
  settleRegistration(terminal: NativeSessionTerminal, reply: NativeMuxEndReply, registered: boolean): void;
  finish(terminal: NativeSessionTerminal): boolean;
}

declare const muxWrite: unique symbol;
export interface NativeComposerHold { readonly __composerHold: unique symbol }
interface NativeCapacityComposerWrite { readonly __capacityComposerWrite: unique symbol }
interface NativeSubmitVerification { readonly __submitVerification: unique symbol }

export interface NativeMuxWrite {
  readonly [muxWrite]: true;
}

declare const launchSettle: unique symbol;
export interface NativeLaunchSettle {
  readonly [launchSettle]: true;
  wait(): Promise<boolean>;
}

declare const compactionExpiry: unique symbol;
export interface NativeCompactionExpiry {
  readonly [compactionExpiry]: true;
  listen(onElapsed: () => void): void;
}

export interface NativeSessionClock {
  readonly observedAt: number;
  readonly publishedAt: number;
  readonly outputAt?: number | null;
  recordActivity(now: number, explicitAction: boolean): void;
  recordOutput(now: number): void;
}

export interface NativeUsageUpdate {
  updated: boolean;
  warning?: string | null;
}

export interface NativeSessionSource {
  readonly _sessionSource: unique symbol;
}

interface NativeSessionOrigin {
  id: string;
  workingDir?: string;
  remote: boolean;
  dockerHooks?: boolean;
  workerAttachOnly: boolean;
  historyLimit: number;
  createdAt: number;
  parentSessionId?: string;
  owner?: string;
}

export interface NativeSessionCreation {
  launch?: {
    subscription?: string;
    configContentEnv: boolean;
    contentKey?: string;
    model?: string; claudeMode?: string; allowedTools?: string;
    providers: Array<{ field: string; json?: string }>;
    overrides: Array<{ key: string; value?: string }>;
    effort?: string; advisorModel?: string;
  };
  identity: NativeSessionOrigin;
  runtime: { mode: SessionMode; acceptsPrompts: boolean; resumeId?: string; priority?: NiceConfig };
  placement: SessionPlacement;
  tab: { name: string; source?: SessionNameSource };
  conversation: {
    ompResume?: string;
    codexResume?: string;
    configuredResume?: string;
    chain: readonly string[];
    pending: boolean;
    threads?: NativeRuntimeThread[];
  };
}

export interface NativeSessionState {
  identity: NativeSessionIdentity;
  runtime: NativeSessionRuntime;
  controls: { terminal: NativeSessionTerminal; hooks: NativeHookAuthority };
  tab: NativeSessionTab;
  environment: NativeSessionEnvironment;
  conversation: NativeSessionConversation;
}

export interface NativeSessionIdentity {
  readonly id: string;
  readonly workingDir: string;
  readonly createdAt: number;
  readonly workerAttachOnly: boolean;
  readonly historyLimit: number;
  readonly parentSessionId?: string | null;
  readonly owner?: string | null;
  readonly parentAgentId?: string | null;
  readonly childAgentIds: string[];
  source(): NativeSessionSource;
  assignOwner(owner?: string): void;
  assignParentAgent(id?: string): void;
  addChild(id: string): void;
  removeChild(id: string): void;
}

export interface NativeSessionUsage {
  readonly totals: { inputTokens: number; outputTokens: number; totalCost: number };
  readonly totalTokens: number;
  pendingDailyDelta(): { inputTokens: number; outputTokens: number } | null;
  clearTokens(): void;
  observeTranscript(input?: number, output?: number): void;
  observeResultCost(cost: number): void;
  finishPrompt(cost?: number): number;
  observeStatus(text: string): NativeUsageUpdate;
}

interface NativeTerminalClientObservation {
  readonly _terminalClientObservation: unique symbol;
}

interface NativeTerminalClientSlot {
  readonly _terminalClientSlot: unique symbol;
}

interface NativeTerminalMuxSlot {
  readonly _terminalMuxSlot: unique symbol;
}

interface NativeTerminalBinding {
  readonly _terminalBinding: unique symbol;
}

interface NativeStartupClear {
  readonly _startupClear: unique symbol;
}

interface NativeDirectPtyVacancy {
  readonly _directPtyVacancy: unique symbol;
}

export type NativeTerminalClientKind = 'interactive' | 'shell' | 'prompt';
export type NativeSessionStartKind = 'interactive' | 'shell';
interface NativeSessionStartObservation {
  admitted: boolean; muxAvailable: boolean; pane: boolean; client: boolean;
  ownerStop: boolean;
}
export type NativeSessionStartRefusal = 'changed' | 'boxed-mux-required' |
  'local-mux-required' | 'closing' | 'owner-stop-held' | 'respawn-blocked' | 'running';

interface NativeSessionPersistence {
  kind: 'ordinary' | 'stopped-employee';
  privateFields: {
    __envOverrides: Record<string, string> | undefined;
    __attachmentHistory: SessionAttachmentHistoryItem[] | undefined;
    __customModel: CustomModelBookkeeping | undefined;
  };
  permissions: { claudeMode: ClaudeMode; allowedTools: string | undefined };
  planReplacement: boolean;
  anthropicAccount: boolean;
}

export interface NativeLaunchRetention {
  current(): boolean;
  sameResource(terminal: NativeSessionTerminal): boolean;
}

export interface NativeSessionTerminal {
  readonly usesMux: boolean;
  bindBoxedViewer(hooks: NativeHookAuthority): boolean;
  captureLaunchRetention(): NativeLaunchRetention;
  readonly pendingProviderLaunch?: number | null;
  readonly issuedProviderLaunch?: number | null;
  retainProviderLaunch(launch: NativeProviderLaunch, pendingUnresolved: boolean): number | undefined | null;
  readonly inputRecoveryHeld: boolean;
  retainEmployeeRecovery(original: NativeEmployeeRecoveryDispatch): boolean;
  ownsEmployeeRecovery(original: NativeEmployeeRecoveryDispatch): boolean;
  releaseRefusedEmployeeRecovery(original: NativeEmployeeRecoveryDispatch): boolean;
  stoppedEmployeeRecovery(original: NativeEmployeeRecoveryDispatch, action: NativeStoppedEmployeeRecovery): boolean;
  maintenanceSettings(mode: MaintenanceMode): { threshold: number; enabled: boolean; running: boolean };
  readonly maintenancePrompt: string;
  configureMaintenance(mode: MaintenanceMode, enabled: boolean, threshold?: number, prompt?: string): boolean;
  startMaintenance(tokens: number, dispatch: (turn: NativeAutomationTurn) => Promise<boolean>,
    completed: (outcome: NativeMaintenanceOutcome) => void): MaintenanceMode | null | undefined;
  maintenanceCooling(generation: number): boolean;
  readonly resumeEnabled: boolean;
  readonly resumeAt?: number | null;
  configureResume(enabled: boolean): boolean;
  observeResume(screen: string, source: 'output' | 'scrollback', now: number): NativeResumeSchedule | null | undefined;
  restoreResume(enabled: boolean, at: number | undefined, now: number): NativeResumeSchedule | null | undefined;
  cancelResume(working: boolean): boolean;
  stopAutomation(): void;
  claimAttachmentRequest(key: string): boolean;
  upsertAttachment(row: string): void;
  restoreAttachments(saved: string): void;
  publicAttachmentHistory(): string;
  savedAttachmentHistory(): string | null | undefined;
  retainPermissionRecipe(): void;
  persistedSnapshot<State extends object>(state: State, facts: NativeSessionPersistence): State;
  directPtyVacancy(): NativeDirectPtyVacancy | null | undefined;
  directPtyVacancyCurrent(vacancy: NativeDirectPtyVacancy): boolean;
  readonly clientSlot: NativeTerminalClientSlot | null | undefined;
  captureBinding(): NativeTerminalBinding;
  bindingCurrent(original: NativeTerminalBinding): boolean;
  stageClient(): NativeTerminalClientSlot;
  reconnectClient(slot: NativeTerminalClientSlot): NativeTerminalClientSlot;
  bindClient(kind: NativeTerminalClientKind, slot: NativeTerminalClientSlot, original?: NativeConsolePty): NativeTerminalClientObservation;
  clearClient(slot: NativeTerminalClientSlot): void;
  armStartupClear(): NativeStartupClear | null | undefined;
  finishStartupClear(ticket: NativeStartupClear, ready: boolean): boolean | null | undefined;
  cancelStartupClear(): void;
  retireInteractiveObserver(): void;
  clientOutputCurrent(claim: NativeTerminalClientObservation): boolean;
  platformOutput(claim: NativeTerminalClientObservation, text: string): string | null | undefined;
  beginClientExit(claim: NativeTerminalClientObservation): { tail: string } | null | undefined;
  clientExitCurrent(claim: NativeTerminalClientObservation): boolean;
  finishClientExit(claim: NativeTerminalClientObservation, dockerContinuation: boolean, hasPane: boolean,
    exitCode: number, monotonic: number): { breakerCount?: number | null } | null | undefined;
  readonly status: SessionStatus;
  updateStatus(status: SessionStatus): void;
  concludeIdle(at: number): void;
  readonly lastPromptTime: number;
  readonly clientPid: number | null | undefined;
  updateClientPid(pid?: number): void;
  readonly task: string | null | undefined;
  assignTask(task: string): void;
  finishTask(): string | null | undefined;
  readonly contextReset: NativeSessionContextReset;
  noteContextReset(cause: Exclude<NativeSessionContextReset['cause'], 'none'>, now: number): void;
  readonly compactingSince: number | null | undefined;
  noteCompaction(report: NativeCompactionReport, now: number, monotonic: number): boolean;
  armCompactionExpiry(monotonic: number): NativeCompactionExpiry | null | undefined;
  expireCompaction(expiry: NativeCompactionExpiry, monotonic: number): boolean;
  readonly lastSubmitAt: number;
  restoreSubmission(at: number): void;
  recordSubmission(at: number, monotonic: number): void;
  submissionSettling(monotonic: number): boolean;
  armLaunchSettle(restored: boolean, external: boolean, detectsWork: boolean,
    now: number, monotonic: number): NativeLaunchSettle | null | undefined;
  armShellSettle(monotonic: number): NativeLaunchSettle | null | undefined;
  cancelLaunchSettle(): void;
  finishLaunchSettle(attempt: NativeLaunchSettle, busy: boolean, working: boolean, detectsWork: boolean,
    monotonic: number): { announceIdle: boolean; refresh: boolean } | null | undefined;
  readonly workerBacked: boolean;
  readonly healthScope: 'provider' | 'terminal';
  readonly health: 'dead' | 'disconnected' | 'unknown';
  readonly paneExit: PaneExit | null;
  readonly inputHeld: boolean;
  readonly unconfirmedInputHeld: boolean;
  holdUnconfirmedInput(): boolean;
  readonly clientLost: boolean;
  readonly inspectionRequested: boolean;
  readonly closing: boolean;
  readonly lifecycleInFlight: boolean;
  readonly muxWriting: boolean;
  beginMuxWrite(): NativeMuxWrite;
  finishMuxWrite(write: NativeMuxWrite): void;
  hasOtherMuxWrites(original?: NativeMuxWrite, enter?: NativeMuxWrite): boolean;
  readonly composerHeldByMove: boolean;
  readonly composerHeldForRecovery: boolean;
  holdComposerForMove(): NativeComposerHold;
  holdComposerForRecovery(): NativeComposerHold | null | undefined;
  releaseComposerHold(hold: NativeComposerHold): boolean;
  composerWakeBlocked(working: boolean, workerPaneEnded: boolean, original?: NativeMuxWrite, enter?: NativeMuxWrite): boolean;
  readonly capacityComposerHeld: boolean;
  readonly capacityComposerNeedsScreen: boolean;
  beginCapacityComposerWrite(): NativeCapacityComposerWrite | null | undefined;
  finishCapacityComposerWrite(write: NativeCapacityComposerWrite, sent: boolean, typedUnsent: boolean): void;
  reconcileCapacityComposer(glyph: string, screen?: string): boolean;
  recordPersonInput(monotonic: number): void;
  personTypedWithin(monotonic: number, limitMs: number): boolean;
  reserveSubmitVerification(): NativeSubmitVerification | null | undefined;
  submitVerificationCurrent(verification: NativeSubmitVerification): boolean;
  armSubmitVerification(verification: NativeSubmitVerification): boolean;
  readonly submitVerificationArmed: boolean;
  finishSubmitVerification(verification: NativeSubmitVerification): boolean;
  discardSubmitVerification(): void;
  officeComposerWakeRefusal(glyph: string, requireEmpty: boolean, now: number, screen?: string): 'busy' | 'composer_text' | null | undefined;
  readonly officeComposerResubmitBlocked: boolean;
  officeComposerStrandedTarget(text: string, screen: string, glyph: string): string | null | undefined;
  officeComposerCount(now: number): number;
  armFirstRunScan(now: number): void;
  firstRunViewerAttached(): void;
  carryFirstRunLaunch(): boolean;
  readonly firstRunShortOfComposer: boolean;
  readonly firstRunCaptureUnits: number;
  disarmFirstRunScan(): void;
  nextFirstRunRetry(): NativePaneDeadline | null | undefined;
  claimFirstRunRead(now: number, retry?: number): number | null | undefined;
  discardFirstRunRead(claim: number): void;
  observeFirstRunRead(claim: number, now: number, screen: string, options: NativeScreenOptions): FirstRunScanStep;
  claimFirstRunKey(claim: number): boolean;
  firstRunKeyCurrent(claim: number): boolean;
  settleFirstRunKey(claim: number, confirmedRefused: boolean): void;
  firstRunStatus(now: number, screen: string, options: NativeScreenOptions): StartupScreenStatus | null | undefined;
  claimFirstRunShape(id: string): boolean;
  observeFirstRunDecision(now: number, scope: string | undefined, screen: string | undefined,
    options: NativeScreenOptions, boxedReport?: string): DecisionAge | null | undefined;
  noteOfficeComposerText(text: string, seen: boolean, now: number): NativePaneDeadline | null | undefined;
  noteOfficeComposerOutcome(text: string, submitted: boolean, now: number): NativePaneDeadline | null | undefined;
  beginOfficeComposerSweep(id: number, now: number): { candidate?: string | null } | null | undefined;
  finishOfficeComposerSweep(id: number, attempted: boolean, now: number): NativePaneDeadline | null | undefined;
  cancelOfficeComposerSweep(): void;
  readonly startedAt: number;
  readonly mouseTracking: boolean;
  readonly providerHoldKind: 'loaded-intent' | 'intrinsic' | null | undefined;
  readonly canCheckProviderPolicy: boolean;
  providerEffect(initialAllowed: boolean, boxedRecovery: boolean):
    'admitted' | 'boxed-recovery' | 'provider' | 'input' | 'employee-recovery' | 'initial-launch';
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
  takeProviderRecheck(now: number, inputHeld: boolean): boolean | null | undefined;
  beginProviderCheck(claim: ProviderHoldClaim, engineView: boolean,
    identity?: NativeInputIdentity): ProviderHoldReconciliation | NativeProviderCheck;
  beginAutomaticProviderCheck(engineView: boolean, identity?: NativeInputIdentity):
    ProviderHoldReconciliation | { capture?: NativeProviderCheck | null; result: Promise<ProviderHoldReconciliation> };
  finishProviderCheck(check: NativeProviderCheck, identity?: NativeInputIdentity,
    reading?: NativeProviderReading): ProviderHoldReconciliation;
  rejectProviderCheck(check: NativeProviderCheck, error: unknown): void;
  filterOutput(text: string, alternateScreen: string | undefined): {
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
  readonly respawnBlocked: boolean;
  resetRespawnBreaker(): void;
  resetPane(holdInput: boolean): void;
  markClosing(closing: boolean): void;
  readonly stopped: boolean;
  markStopped(): void;
  beginLifecycle(): NativePaneOperation | null | undefined;
  finishLifecycle(operation: NativePaneOperation, at: number): boolean;
  lifecycleCurrent(operation: NativePaneOperation): boolean;
  planMuxRestart(operation: NativePaneOperation, kind: NativeMuxRestartKind, pane: NativeMuxStartupPane,
    ownerStop: boolean): NativeMuxRestart | null | undefined;
  canDispatchMuxRestart(plan: NativeMuxRestart, ownerStop: boolean): boolean;
  reserveMuxRestartPreparation(plan: NativeMuxRestart, ownerStop: boolean): NativeProviderPreparation | null | undefined;
  authorizeMuxRestartPreparation(plan: NativeMuxRestart, turn: NativeProviderPreparationTurn,
    ownerStop: boolean, admitted: boolean): boolean;
  reserveMuxRestartExecution(plan: NativeMuxRestart, ownerStop: boolean): NativeMuxRestartDriver | null | undefined;
  authorizeMuxRestartTurn(plan: NativeMuxRestart, turn: NativeMuxRestartTurn,
    observation: { current: boolean; mayDispatch: boolean; ownerStop: boolean }): NativeRestartCommand | null | undefined;
  observeMuxRestart(plan: NativeMuxRestart, pid: number | undefined, attempted: boolean,
    confirmPane: boolean, originalCurrent: boolean): void;
  confirmMuxRestartPane(plan: NativeMuxRestart, originalCurrent: boolean): void;
  settleMuxRestartPublication(plan: NativeMuxRestart, published: boolean, originalCurrent: boolean): void;
  muxRestartOutcome(plan: NativeMuxRestart): 'confirmed' | 'refused' | 'unconfirmed' | null | undefined;
  abortMuxRestart(plan: NativeMuxRestart, pid: number | undefined, attempted: boolean): 'refused' | 'unconfirmed';
  planMuxStartup(operation: NativePaneOperation, request: {
    pane: NativeMuxStartupPane | undefined; provider: boolean; boxedViewer: boolean; ownerStop: boolean; attachOnly: boolean;
  }): NativeMuxStartup | null | undefined;
  confirmMuxStartupView(plan: NativeMuxStartup, pane: NativeMuxStartupPane): boolean;
  takeMuxStartupRespawn(plan: NativeMuxStartup, ownerStop: boolean): boolean;
  settleMuxStartupRespawn(plan: NativeMuxStartup, pid: number | undefined, attempted: boolean): boolean | null | undefined;
  takeMuxStartupCreation(plan: NativeMuxStartup, pane: NativeMuxStartupPane | undefined,
    ownerStop: boolean): 'unconfirmed-pane' | 'owner-stop-held' | 'changed' | null | undefined;
  takeMuxStartupFallback(plan: NativeMuxStartup, evidence: {
    target: NativeMuxStartupPane; original: NativeMuxStartupPane | undefined; provider: boolean;
    ownerStop: boolean; originalTransportRequired: boolean; dispatchAttempted: boolean;
  }): 'direct' | 'refused' | 'unconfirmed-pane';
  readonly muxSlot: NativeTerminalMuxSlot | null | undefined;
  replaceMuxSlot(original: NativeTerminalMuxSlot | null | undefined, creation?: NativeMuxStartup): NativeTerminalMuxSlot;
  takeMuxStartupAttachment(plan: NativeMuxStartup): { restored: boolean; respawned: boolean } | null | undefined;
  acknowledgeMuxStartupAttachment(plan: NativeMuxStartup): boolean;
  takeMuxStartupDelivery(plan: NativeMuxStartup, client: 'original' | 'vacant' | 'changed'):
    | { kind: 'attached'; restored: boolean; respawned: boolean }
    | { kind: 'direct' }
    | { kind: 'changed' };
  beginViewerReconnect(operation: NativePaneOperation, requiresRegistration: boolean): NativeViewerReconnect | null | undefined;
  observeViewerReconnect(reconnect: NativeViewerReconnect, state: string,
    pid?: number): 'attach-current' | 'respawn-ended' | null | undefined;
  acknowledgeViewerRespawn(reconnect: NativeViewerReconnect, pid?: number): boolean;
  claimViewerReconnectAttachment(reconnect: NativeViewerReconnect, registeredPid?: number): boolean;
  finishViewerReconnectAttachment(reconnect: NativeViewerReconnect, request: {
    diagnosticStartedAt?: number; composer?: string; monotonic: number;
  }): NativeViewerProbe | null | undefined;
  viewerProbeCanRead(probe: NativeViewerProbe, observedPid: number | undefined, monotonic: number): boolean;
  observeViewerProbe(probe: NativeViewerProbe, observedPid: number, screen: string | undefined,
    working: boolean, monotonic: number): 'refused' | 'revalidate' | NativeViewerProbeRetry;
  finishViewerProbe(probe: NativeViewerProbe, observedPid: number | undefined,
    monotonic: number): 'inspection' | 'ready' | 'working' | null | undefined;
  beginBoxedViewerProof(operation: NativePaneOperation, mayRespawn: boolean): NativeBoxedViewerProof | null | undefined;
  selectBoxedViewerPane(proof: NativeBoxedViewerProof, state: string, pid?: number): 'attach' | 'respawn-ended' | null | undefined;
  acknowledgeBoxedViewerRespawn(proof: NativeBoxedViewerProof, pid?: number): boolean;
  boxedViewerPaneMatches(proof: NativeBoxedViewerProof, pid: number): boolean;
  claimBoxedViewerAttachment(proof: NativeBoxedViewerProof, pid: number): boolean;
  acknowledgeBoxedViewerClient(proof: NativeBoxedViewerProof, pid: number): boolean;
  observeBoxedViewer(proof: NativeBoxedViewerProof, pid: number | undefined, clientPid: number): boolean;
  claimBoxedViewerPublication(proof: NativeBoxedViewerProof): boolean;
  finishBoxedViewerPublication(proof: NativeBoxedViewerProof, clientPid: number): boolean;
  sharedPaneScreen(styled: boolean): { id: number; current: () => boolean } | null | undefined;
  beginPaneScreenRead(share: boolean, styled: boolean, currentShared?: number): {
    capture?: NativePaneScreenRead | null;
    result?: Promise<string | null | undefined> | null;
  } | null | undefined;
  awaitPaneScreenRead(
    read: NativePaneScreenRead,
    current?: () => boolean,
  ): Promise<string | null | undefined> | null | undefined;
  finishPaneScreenRead(read: NativePaneScreenRead, transportCurrent: boolean): boolean;
  publishPaneScreenRead(read: NativePaneScreenRead, transportCurrent: boolean, frame?: string): void;
  rejectPaneScreenRead(read: NativePaneScreenRead, error: unknown): void;
  discardPaneScreenReads(): void;
  beginPaneInspection(expectedPid: number): NativePaneInspection | null | undefined;
  paneInspectionCurrent(inspection: NativePaneInspection): boolean;
  finishPaneInspection(inspection: NativePaneInspection, transportCurrent: boolean, state: string,
    pid?: number): PaneInspectionResult;
  beginPaneEndObservation(): NativePaneEndObservation | null | undefined;
  paneEndObservationCurrent(observation: NativePaneEndObservation): boolean;
  finishPaneEndObservation(observation: NativePaneEndObservation, transportCurrent: boolean, state: string): PaneEndResult;
  takeCleanClose(confirmingReads: number, closing: boolean): boolean;
  lastInputSeq(clientId: string): number;
  inputSeqSpent(clientId: string, seq: number): boolean;
  claimInputSeq(clientId: string, seq: number): boolean;
  forgetInputSeq(clientId: string, seq: number): void;
  captureInput(identity: NativeInputIdentity): NativeInputSubject;
  admitsInput(original: NativeInputSubject, identity: NativeInputIdentity): boolean;
}

export interface NativeEnvEntry {
  key: string;
  value: string;
}

declare const environmentLaunchCheck: unique symbol;
interface NativeEnvironmentLaunchCheck {
  readonly [environmentLaunchCheck]: true;
}

declare const environmentRemovals: unique symbol;
interface NativeEnvironmentRemovals {
  readonly [environmentRemovals]: true;
  readonly keys?: string[] | null;
}

export interface NativeSessionEnvironment {
  entries(): NativeEnvEntry[] | null | undefined;
  get(key: string): string | null | undefined;
  update(remove: string[], assign: NativeEnvEntry[]): void;
  selectAccount(assign: NativeEnvEntry[]): void;
  persisted(subscription: boolean): NativeEnvEntry[] | null | undefined;
  mergeLaunch(assign: NativeEnvEntry[], subscription: boolean): string[];
  captureLaunch(recipe: string): NativeEnvironmentLaunchCheck;
  launchCurrent(check: NativeEnvironmentLaunchCheck, recipe: string): boolean;
  pendingRemovals(): string[] | null | undefined;
  captureRemovals(): NativeEnvironmentRemovals;
  acknowledgeRemovals(sent: NativeEnvironmentRemovals): void;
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

export interface TerminalStartupWatch {
  wait(): Promise<boolean>;
  cancel(): void;
}

export interface NativeTerminalBuffer {
  readonly length: number;
  readonly value: string;
  tail(units: number): string;
  append(text: string): void;
  replace(text: string): void;
  watchClaudeStartup(): TerminalStartupWatch | null | undefined;
  clear(): void;
}

export type NativeTerminalCommand =
  | { kind: 'literal'; text: string }
  | { kind: 'enter' | 'escape' }
  | { kind: 'stage'; buffer: string; text: string }
  | { kind: 'paste' | 'discard'; buffer: string };

export interface CapacityObservation {
  stopped: boolean;
  working: boolean;
  screen?: string;
  glyph: string;
}

export interface NativeCapacityRetry {
  pause(): number;
  release(hold: number): boolean;
  noteOutput(text: string): NativePaneDeadline | null | undefined;
  canObserve(stopped: boolean, working: boolean, firing: boolean, timer?: number): boolean;
  check(observation: CapacityObservation, timer?: number):
    { line: string; attempt: number; deadline?: NativePaneDeadline | null } | null | undefined;
  fire(observation: CapacityObservation, timer: number):
    { id: number; attempt: number; prompt: string } | null | undefined;
  attemptCurrent(id: number): boolean;
  finishAttempt(id: number, written: boolean): { retried: boolean; recheck: boolean } | null | undefined;
  limit(): number;
  destroy(): void;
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
  attachmentHeld(viaMux: boolean, current: boolean): void;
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
  finishConfirmed(sessionId: string, fence: string, retryMs: number): Promise<void> | null | undefined;
  settle(
    sessionId: string,
    fence: string,
    retryMs: number,
    observe: () => Promise<string>
  ): Promise<void>;
}

export interface NativeOwnerStopReply {
  kind: 'stopped' | 'refused' | 'unknown';
  message?: string;
}

export type NativeSubmitOutcome = 'submitted' | 'stranded' | 'unverified';

export type HookAdmission = 'refused' | 'legacy-attachment' | 'preparing' | 'current' | 'supervised';
type HookConfiguration = 'prepared' | 'opted-out' | 'unknown';
type HookCapability = 'always' | 'supervised' | 'none';
declare const nativeWorkspaceStart: unique symbol;
export interface NativeWorkspaceStart {
  readonly [nativeWorkspaceStart]: never;
}

export type NativeWorkspaceStartStep = 'complete' | 'observe-pane' | 'publish' | 'stopped' | 'changed' |
  'provider-unconfirmed' | 'attachment-unconfirmed';
export type NativeWorkspaceStartFailure = 'stopped' | 'provider-unconfirmed' | 'refused';
type WorkspaceLaunchEffect = 'prepare' | 'direct' | 'mux' | 'retained-pane';

declare const workspaceCompletionTurn: unique symbol;
export interface NativeWorkspaceCompletionTurn {
  readonly [workspaceCompletionTurn]: never;
}

export interface NativeWorkspaceCompletion {
  step: NativeWorkspaceStartStep;
  driver?: { run(effect: (turn: NativeWorkspaceCompletionTurn) => Promise<boolean>): Promise<boolean> } | null;
}

declare const nativeHookDispatch: unique symbol;
interface HookStartObservation {
  dockerLaunch: boolean;
  workerSocket?: string;
}

export interface NativeHookDispatch {
  readonly [nativeHookDispatch]: never;
  readonly transport?: ProviderLaunchTransport | null;
  readonly workerPaneRequired: boolean;
  readonly generation?: string | null;
  readonly staged: boolean;
  readonly dispatched: boolean;
  bindPublication(publication: NativeProviderLaunch): boolean;
  refuse(): void;
  attempted(publicationFenced: boolean, providerOnly: boolean): boolean;
}

export interface NativeManagedPollLease {
  readonly generation: string;
}

export type NativeManagedPollAdmission =
  | { status: 'closed' | 'wait'; lease?: null }
  | { status: 'open'; lease: NativeManagedPollLease };

interface NativeHookContextScripts {
  memory: string;
  start: string;
  submit: string;
  postTool: string;
}

interface NativeHookPublication {
  readonly _hookPublication: unique symbol;
}

export interface NativeStoppedHookPublication {
  readonly _stoppedHookPublication: unique symbol;
}

export interface NativeWorkspaceHookPreparation {
  readonly _workspaceHookPreparation: unique symbol;
  consume(workspace: string): HookConfiguration;
}

interface NativeClaudeWorkspaceHookRecipe {
  readonly _workspaceHookRecipe: unique symbol;
}

export interface NativeWorkspaceSettingsResult {
  state: 'completed' | 'opted-out' | 'refused' | 'unconfirmed';
  reason?: string;
  malformed: boolean;
  detail?: string;
  errno?: number;
  preparation?: NativeWorkspaceHookPreparation;
}

export interface NativeHookApproval {
  readonly _hookApproval: unique symbol;
  readonly owner?: string | null;
  sameEpoch(other: NativeHookApproval): boolean;
}

export interface NativeHookAuthority {
  readonly epoch: number;
  readonly initialLaunchBound: boolean;
  readonly configuration: HookConfiguration;
  readonly generation?: string | null;
  fence(): void;
  capturePublication(followStopped: boolean): NativeHookPublication;
  publicationCurrent(publication: NativeHookPublication, transportCurrent: boolean): boolean;
  fenceStoppedPublication(): NativeStoppedHookPublication;
  stoppedPublicationCurrent(stopped: NativeStoppedHookPublication): boolean;
  restoreAttachment(): void;
  attachVerifiedWorker(generation?: string): void;
  admit(live: boolean, capability: HookCapability | undefined, presented?: string): HookAdmission;
  acceptReport(input: {
    live: boolean;
    modeCapability?: HookCapability;
    presented?: string;
    event: string;
    source?: string;
    sequence?: number;
    reporting: boolean;
    reachable: boolean;
  }): {
    approval: NativeHookApproval;
    answerInTerminal: boolean;
    signal?: 'stop' | 'blocked' | null;
    prompt?: 'permission' | 'question' | 'idle' | null;
    clearsPrompt: boolean;
    compaction?: NativeCompactionReport | null;
  } | null | undefined;
  captureApproval(live: boolean, capability?: HookCapability): NativeHookApproval | null | undefined;
  approvalCurrent(approval: NativeHookApproval, live: boolean, capability?: HookCapability): boolean;
  admitManagedPoll(live: boolean, capability: HookCapability | undefined, presented?: string): NativeManagedPollAdmission;
  managedPollCurrent(lease: NativeManagedPollLease, live: boolean, capability?: HookCapability): boolean;
  retainWorkspacePreparation(preparation?: NativeWorkspaceHookPreparation): void;
  beginWorkspaceStart(kind: NativeSessionStartKind): NativeWorkspaceStart | null | undefined;
  configureWorkspaceStart(start: NativeWorkspaceStart, configuration: HookConfiguration): boolean;
  configurePreparedWorkspaceStart(start: NativeWorkspaceStart, workspace: string): boolean;
  reserveTerminalLaunch(start: NativeWorkspaceStart, terminal: NativeSessionTerminal,
    observed: NativeSessionStartObservation): NativeEffectDriver<WorkspaceLaunchEffect> | NativeSessionStartRefusal;
  authorizeTerminalLaunch(start: NativeWorkspaceStart, turn: NativeEffectTurn<WorkspaceLaunchEffect>,
    terminal: NativeSessionTerminal, observed?: NativeSessionStartObservation): boolean | NativeSessionStartRefusal;
  reserveWorkspacePreparation(start: NativeWorkspaceStart): NativeProviderPreparation | null | undefined;
  authorizeWorkspacePreparation(start: NativeWorkspaceStart, turn: NativeProviderPreparationTurn,
    terminal: NativeSessionTerminal, admitted: boolean): boolean;
  workspaceStartCurrent(start: NativeWorkspaceStart, preparing: boolean): boolean;
  finishWorkspaceStart(start: NativeWorkspaceStart): boolean;
  reserveWorkspaceCompletion(start: NativeWorkspaceStart,
    ticket?: NativeHookDispatch, publication?: NativeProviderLaunch): NativeWorkspaceCompletion;
  authorizeWorkspaceCompletion(start: NativeWorkspaceStart, ticket: NativeHookDispatch,
    turn: NativeWorkspaceCompletionTurn, publication?: NativeProviderLaunch): NativeWorkspaceStartStep;
  abortWorkspaceCompletion(start: NativeWorkspaceStart, ticket?: NativeHookDispatch,
    publication?: NativeProviderLaunch): NativeWorkspaceStartFailure;
  workspaceStartRetirementCurrent(start?: NativeWorkspaceStart): boolean;
  retireWorkspaceStart(start: NativeWorkspaceStart): boolean;
  stage(start: NativeWorkspaceStart, observed: HookStartObservation, terminal: NativeSessionTerminal): NativeHookDispatch;
  stagePrompt(socket?: string): NativeHookDispatch;
  stagePreparedWorkspace(workspace: string, preparation: NativeWorkspaceHookPreparation | undefined,
    observed: HookStartObservation, terminal: NativeSessionTerminal): NativeHookDispatch;
  current(ticket: NativeHookDispatch): boolean;
  claimDispatch(ticket: NativeHookDispatch, acknowledged: boolean, publication?: NativeProviderLaunch): boolean;
  prepareDispatch(ticket: NativeHookDispatch, current: boolean, publication?: NativeProviderLaunch): boolean;
  canAdopt(ticket: NativeHookDispatch): boolean;
  adopt(ticket: NativeHookDispatch): boolean;
  beginWorkerPaneCheck(ticket: NativeHookDispatch, pid: number, returnedPid?: number): boolean;
  observeWorkerPane(ticket: NativeHookDispatch, livePid: number | undefined, current: boolean): boolean;
  bindInitialLaunch(original: NativeHookPublication): boolean;
  checkInitialLaunch(protocolCurrent: boolean): boolean;
  settle(ticket: NativeHookDispatch, success: boolean, currentTransport: boolean, publication?: NativeProviderLaunch, transportPid?: number): {
    succeeded: boolean;
    fenced: boolean;
    published?: { initial: boolean; localMux: boolean } | null;
  };
}

export interface NativeSubmitCheck {
  nextDeadline(): NativePaneDeadline | null | undefined;
  observe(id: number, screen: string | null | undefined, glyph: string): { log: string } | {
    outcome: NativeSubmitOutcome;
    log?: string;
  } | null | undefined;
  beginEnter(): boolean;
  enterFinished(): void;
  cancel(): boolean;
}

export type NativeSubmitFlowOutcome = 'started' | 'started-after-retry' | 'not-started' | 'unverified' | 'not-written';

type NativeSubmitEffect = { logs: readonly string[]; delayMs: number } & (
  | { action: 'capture' | 'watch' | 'check-gate' | 'type-text' | 'sleep' | 'press-enter' }
  | { action: 'done'; finish: { outcome: NativeSubmitFlowOutcome; typedUnsent: boolean; typedSeen: boolean } }
);

interface NativeSubmitFlow {
  start(): NativeSubmitEffect;
  screen(screen: string | null): NativeSubmitEffect;
  gate(open: boolean): NativeSubmitEffect;
  typed(present: boolean): NativeSubmitEffect;
  slept(): NativeSubmitEffect;
  enterSent(): NativeSubmitEffect;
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


export interface NativeSaveWake {
  listen(onElapsed: () => void): void;
  consume(): boolean;
  readonly delayMs: number;
  readonly retry: boolean;
}

export interface NativeProviderLaunchHistory {
  readonly observed: boolean;
  hold(): void;
  contains(id: string): boolean;
  canClearAbsent(id: string, boxed: boolean, owner?: string): boolean;
  setRow(id: string, wire: string): void;
  removeRow(id: string): void;
  observeSaved(wire: string | undefined, backup: boolean): Array<{ id: string; wire: string }>;
}

export interface NativeMainStateImport {
  readonly sessions: NativeSavedSessions;
  readonly layouts: NativeTabLayouts;
  readonly usage: NativeUsageHistory;
  readonly metadata: string;
  readonly history?: string | null;
  readonly origin: 'new' | 'main' | 'backup' | 'held-backup' | 'held';
}

export interface NativeStoppedRevision { readonly stoppedRevision: unique symbol }
export interface NativeStateSubmission { readonly submission: unique symbol; readonly acknowledged: boolean }
export interface NativeProviderWrite { readonly providerWrite: unique symbol }
export interface NativeProjectedSubmission { readonly ticket: NativeStateSubmission; readonly attempted: string }
export type CheckedStatePurpose = 'watcher' | 'config' | 'boxed-adoption';
export type NativePlanCompanyPublication = ReturnType<OfficeModule['officePlanCompanyPublication']>;

export interface NativeMainWriteTurn {
  readonly mainWriteTurn: unique symbol;
  release(): void;
}

export interface NativeMainStatePublication {
  tryWrite(): NativeMainWriteTurn | null | undefined;
  queueWrite(): NativeMainWriteTurn | Promise<NativeMainWriteTurn>;
  pendingWrites(): number;
  open(defaults: string): NativeMainStateImport;
  prepareDirectory(): number | null | undefined;
  fresh(turn: NativeMainWriteTurn, defaults: string): NativeMainStateImport;
  importBackup(turn: NativeMainWriteTurn, defaults: string, retained: NativeSavedSessions): NativeMainStateImport;
  checkLaunch(id: string, expected?: string): void;
  checkRetiredLaunch(id: string): void;
  selectStoppedRevision(id: string, original?: string, previous?: NativeStoppedRevision): NativeStoppedRevision;
  checkStoppedRevision(revision?: NativeStoppedRevision): void;
  publicationHeld(): boolean;
  allowsRecovery(previous?: NativeStoppedRevision): boolean;
  submit(json: string, purpose: CheckedStatePurpose | 'ordinary'): NativeStateSubmission;
  submitPlanTarget(issued: NativePlanCompanyPublication, base: string, saved: string): NativeProjectedSubmission;
  submitLaunch(write: NativeProviderWrite, base: string, id: string, snapshot: string, previous?: string): NativeProjectedSubmission;
  submitUnused(launch: NativeProviderLaunch, base: string, id: string, expectedPrior?: string): NativeProjectedSubmission;
  submitStopped(recovery: NativeStoppedRevision, base: string, snapshot: string, launch?: NativeProviderLaunch): NativeProjectedSubmission;
  submitAbsent(base: string, scope: DockerAbsentSessionScope):
    { readonly submission: NativeProjectedSubmission; readonly saved: string };
  confirmBoxed(ticket: NativeStateSubmission): boolean;
  acknowledge(ticket: NativeStateSubmission): boolean;
  rejectSubmission(uncertain: boolean, ticket?: NativeStateSubmission): boolean;
  recordFailure(nowMs: number): { wake: NativeSaveWake; opened: boolean };
  requestSave(nowMs: number): NativeSaveWake | null | undefined;
  takeSave(nowMs: number, timer: boolean): 'idle' | 'write' | NativeSaveWake;
  stageChecked(recovery?: NativeStoppedRevision): void;
  declineChecked(nowMs: number): NativeSaveWake | null | undefined;
  cancelSaves(): void;
  nextSave(nowMs: number): NativeSaveWake | null | undefined;
  resetRetry(nowMs: number): NativeSaveWake | null | undefined;
}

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

declare const directPtyDispatch: unique symbol;
export interface NativeDirectPtyDispatch {
  readonly [directPtyDispatch]: never;
}

export interface NativeProviderLaunch {
  readonly fenced: boolean;
  readonly claimed: boolean;
  readonly retiredStopped: boolean;
  readonly permitsNextLocal: boolean;
  nativeEndpoint(): { attemptId: string; socket: string } | null | undefined;
  directPtyExecution(settings: WorkerSettings, recipe: {
    binary: string;
    args: string[];
    environment: string;
    overrides: Array<{ key: string; value?: string }>;
  }): string;
  matchesRetainedSocket(configured: string): boolean;
  checkOpen(): void;
  checkCurrent(current: boolean): void;
  checkBinding(original: boolean, wire: string): void;
  checkPrepare(original: boolean, wire: string): void;
  prepare(original: boolean, wire: string): string;
  admitWriter(original: boolean, current: boolean, writer: NativeMainStatePublication): NativeProviderWrite;
  acknowledge(current: boolean): void;
  failPreparation(): void;
  checkArmed(): void;
  claim(current: boolean): void;
  requireClaimed(wire: string): void;
  reserveDirectPty(original: boolean, wire: string): NativeDirectPtyDispatch;
  consumeConsoleDirectPty(wire: string, dispatch: NativeDirectPtyDispatch): void;
  takeMuxDispatch(original: boolean, wire: string): void;
  settle(returned: boolean): void;
  readonly acknowledgedUnused: boolean;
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
  ): Promise<PlanMoveSourceViewRetirement | null | undefined>;
  drivePlanRetries(
    original: string,
    mode: NativePlanMoveMode,
    effect: (step: NativePlanRetryStep) => Promise<NativePlanRetryResult>
  ): Promise<PlanMoveSourceViewRetirement | null | undefined>;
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

export interface NativeSubagentProcess {
  readonly session: string;
  readonly pid: number;
}

export interface NativeSubagentDirectoryChange {
  files: string[];
  rescan: boolean;
  error?: string | null;
}

export interface NativeSubagentDirectoryWatch {
  readonly current: boolean;
}

export type NativeSubagentFileView = 'facts' | 'opening' | 'sidecar';

export interface NativeSubagentFileObservation {
  size: number;
  modifiedAt: number;
  bornAt: number;
  text?: string | null;
}

interface OfficeModule {
  OfficeDockerCreate: new (name: string, configuration: Buffer, officeModel: boolean) => {
    issue(): Promise<{ containerId?: string; code?: string; missingMountTarget?: string }>;
  };
  OfficeDockerRun: new (args: readonly string[], input: string | undefined, timeoutMs?: number) => {
    result(): Promise<NativeDockerRunResult>;
  };
  officeDockerHelperFailure(container: string): Promise<DockerTaskFailure>;
  officeResourceHelperFailure(stderr: string): DockerTaskFailure;
  OwnerSessions: new () => { dispatch(request: string): string };
  OfficeBackgroundTasks: new () => {
    observeMessage(wire: string, now: number): NativeTaskTransitions;
    terminal(text: string, now: number): BackgroundTask[];
    get(id: string): BackgroundTask | null | undefined;
    rows(rootsOnly: boolean, includeOutput: boolean): BackgroundTask[];
    stats(): BackgroundTaskStats;
    clear(): void;
  };
  OfficeBashObserver: new (sessionId: string, workingDir: string, homeDir: string, enabled?: boolean) => NativeBashObserver;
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
  OfficeHookAuthority: { readonly prototype: NativeHookAuthority };
  OfficeWorkspaceHookPreparation: {
    readonly prototype: NativeWorkspaceHookPreparation;
    [Symbol.hasInstance](value: unknown): boolean;
    withoutPublication(workspace: string, optedOut: boolean): NativeWorkspaceHookPreparation;
  };
  officeHooksAvailable(reporting: boolean, reachable: boolean, capability?: HookCapability, workspace?: HookConfiguration): boolean;
  officeBoxedClaudeHookSettings(): string;
  officeClaudeHookRecipe(context: NativeHookContextScripts, scripts: {
    subagentStop: string;
    rmScope: string;
    backgroundWake: string;
    backgroundWakeTimeout: number;
  }): string;
  officeCodexHookRecipe(context: NativeHookContextScripts): string;
  officeClaudeWorkspaceHookRecipe(context: NativeHookContextScripts, scripts: {
    subagentStop: string;
    rmScope: string;
    backgroundWake: string;
    backgroundWakeTimeout: number;
  }): NativeClaudeWorkspaceHookRecipe;
  officeEditWorkspaceSettings(workspace: string, request: string): Promise<NativeWorkspaceSettingsResult>;
  officeSessionModelDirectory(roots: SessionFileLocations, id: string): string;
  officeRetireSessionModelDirectory(roots: SessionFileLocations, id: string, reported: string): Promise<void>;
  officeSeedAgentPreamble(cache: string, id: string, source: string): Promise<void>;
  officePruneAgentPreambles(cache: string, keep: string[]): Promise<number>;
  officeReadCodexWorkspaceHooks(workspace: string): Promise<{ text: string; realRoot?: string } | null | undefined>;
  officeClassifyCodexHookTrust(text: string, paths: string[], context: NativeHookContextScripts): string;
  officeCodexHookTrustArgument(trust: string): string | null | undefined;
  officeCodexWorkspaceTrustArgument(workingDir: string): string;
  officePrepareSelectedClaudeProfile(profile: string, workingDir: string, bypassAlreadySelected: boolean): Promise<void>;
  officePrepareClaudeWorkspaceHooks(workspace: string, install: boolean,
    recipe: NativeClaudeWorkspaceHookRecipe): Promise<NativeWorkspaceSettingsResult>;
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
  officeOwnerStopReply(wire: string, sessionId: string, fence: string): NativeOwnerStopReply;
  officeBoxedRecoveryPending(root: string, session: string): boolean;
  officeBoxedRecoveryAdoption(root: string, session: string): string | null | undefined;
  officeProjectBoxedRecoveryAdoption(root: string, session: string, original: string, offer: string): string;
  officeCaptureWorkerViewer(settings: WorkerSettings, sessionId: string):
    NativeWorkerViewerEndpoint | null | undefined;
  officeWorkerMuxCommand(
    settings: WorkerSettings,
    command: MuxWorkerCommand,
    attachOnly: boolean,
    recorded?: { attemptId: string; socket: string },
    bind?: () => string
  ): string;
  officeWorkerPtyCommand(
    settings: WorkerSettings,
    command: PtyWorkerRequest,
    recorded?: { attemptId: string; socket: string }
  ): PtyWorkerCommand;
  OfficeProviderLaunch: new (terminal: NativeSessionTerminal, transport: string, brokerSocket?: string) => NativeProviderLaunch;
  OfficeStateSessions: { new (): NativeSavedSessions; readonly prototype: NativeSavedSessions };
  OfficeTabLayouts: new (order: string | undefined, layouts: string | undefined) => NativeTabLayouts;
  officeTabLayoutLimits(): { groups: number; nameUnits: number; refs: number };
  officeValidateTabLayout(json: string, repairDuplicates: boolean): string;
  officeReconcileTabLayout(layout: string, metadata: string): string;
  officeMaterializeTabOrphans(layout: string, metadata: string, removedParents: string[]): string;
  officeRankSessionTabs(layout: string, metadata: string, requested: string[], appendUnlisted: boolean): string;
  officePrepareOwnerTabLayout(snapshot: string): string;
  officePreviewTabLayoutOrder(order: string, publication: string): string;
  officeReviewTabLayoutEdit(current: string, baseVersion: number, desired: string, metadata: string): string;
  officeStageTabLayoutVersion(next: string, updatedAt: string, baseVersion?: number): string;
  officeMoveTab(layout: string, metadata: string, kind: string, id: string, index: number, group?: string): string;
  officeFollowTabParent(layout: string, metadata: string, kind: string, id: string): string;
  officePlaceCreatedTab(layout: string, metadata: string, id: string, follow: boolean, group?: string): string;
  officeTabLayoutHttp(): { path: string; orderPath: string; bodyLimit: number; selection: string; project: string };
  officePrepareLegacySessionOrder(request: string): string;
  officeDecodeLegacySessionOrder(body: string): string;
  officeDecodeTabLayoutWrite(body: string): string;
  officeSessionSettingsHttp(): {
    routes: { setting: string; method: 'PUT' | 'POST'; path: string }[];
    selection: string;
    project: string;
  };
  officeDecodeSessionSetting(setting: string, body: string): string | null | undefined;
  officeSessionSettingReply(setting: string, outcome: string, payload: string): string;
  officeSessionNameLimit(): number;
  officeTabLayoutReply(outcome: string, payload: string): { status: number; body: string };
  OfficeSaveWake: { readonly prototype: NativeSaveWake };
  OfficeMainStatePublication: {
    new (path: string): NativeMainStatePublication;
    readonly prototype: NativeMainStatePublication;
  };
  officePublishMainState(
    path: string, ticket: NativeStateSubmission, publication: NativeMainStatePublication,
    guard?: () => boolean
  ): MainStateProblem | null | undefined;
  officeSaveMainState(
    path: string, ticket: NativeStateSubmission, publication: NativeMainStatePublication
  ): Promise<MainStateProblem | null | undefined>;
  OfficeProviderLaunchHistory: { new (): NativeProviderLaunchHistory; readonly prototype: NativeProviderLaunchHistory };
  officeProviderScreenEvidence(text: string, mark: string | undefined, working: boolean): ProviderScreenEvidence;
  OfficeTerminalReplay: new (
    query: { full?: string; lines?: string; tail?: string; alt?: string },
    historyLimit: number,
    maxUnits: number,
  ) => NativeTerminalReplay;
  OfficeSessionTab: new (name: string, source?: SessionNameSource) => NativeSessionTab;
  OfficeDeletionReview: { readonly prototype: NativeDeletionReview };
  OfficeDeletionDispatch: { readonly prototype: NativeDeletionDispatch };
  officeSelectCandidateStop(terminal: NativeSessionTerminal): NativeCandidateStop;
  OfficeSessionStop: {
    new (terminal: NativeSessionTerminal, killing: boolean, multiplexed: boolean): NativeSessionStop;
    readonly prototype: NativeSessionStop;
  };
  OfficeSettingsRestore: new (
    saved: string, target: NativeRestoreTarget, tab: NativeSessionTab,
    terminal: NativeSessionTerminal, environment: NativeSessionEnvironment
  ) => {
    current(terminal: NativeSessionTerminal, environment: NativeSessionEnvironment): boolean;
    prepare(terminal: NativeSessionTerminal, environment: NativeSessionEnvironment): string | null | undefined;
    confirmModel(terminal: NativeSessionTerminal, environment: NativeSessionEnvironment, assign: NativeEnvEntry[]): boolean;
    complete(now: number, terminal: NativeSessionTerminal): RestoredSessionAutomation | null | undefined;
  };
  OfficeSessionArtifacts: {
    new (sessionId: string, workingDir: string): NativeSessionArtifacts;
    uploadDirectoryNames(): [string, string];
    uploadDirectories(workingDir: string, dataDir: string): Promise<string[]>;
  };
  OfficeSubmittedPromptTracker: new () => { feed(input: string): string[] };
  officeDeriveSessionTitle(prompt: string): string | null | undefined;
  officeMergeUnifiedSessions(sources: string): string;
  officeFilterUnifiedSessions(rows: string, query?: string, offset?: number, limit?: number): string;
  officeProjectHistoryIndex(rows: string, owners: string, live: string): string;
  OfficeHistoryIndex: new () => NativeHistoryIndex;
  OfficeSessionConversation: new (aliases: NativeLaunchAliases, chain: readonly string[], pending: boolean,
    threads?: NativeRuntimeThread[]) => NativeSessionConversation;
  OfficeSessionRuntime: new (
    mode: SessionMode, acceptsPrompts: boolean, resumeId?: string, priority?: NiceConfig
  ) => NativeSessionRuntime;
  officeSessionMode(body: string): SessionMode | null | undefined;
  officeDecodeRecoveryRequest(body: string): NativeRecoveryRequest | string;
  officeDecodeRuntimeRequest(body: string): NativeRuntimeRequest | string;
  officeDecodeInteractiveStart(body: string): boolean | null | undefined;
  OfficeLiveSessions: new () => NativeLiveSessions;
  officeCheckSessionModel(
    caller: ReturnType<typeof import('../rust-front/session-reads.js').sessionCaller>,
    target: SessionModelTarget, session: string, context?: number,
  ): NativeModelCheck;
  OfficeModelWatch: new (check: () => Promise<void>) => { readonly active: boolean; stop(): void };
  OfficeRunSummaries: new () => NativeRunSummaries;
  officeAllowsOwned(caller: ReturnType<typeof import('../rust-front/session-reads.js').sessionCaller>, owner?: string): boolean;
  officeLightSessionRead<State extends object, Observation extends SessionReadObservation>(
    state: State, observation: Observation, buffers: SessionReadBuffers
  ): State & Observation & {
    messageCount: number;
    bufferStats: SessionReadBuffers;
    tokens: { input: number; output: number; total: number };
    autoClear: { enabled: boolean; threshold: number };
    nice: { enabled: boolean; niceValue: number };
  };
  OfficeRuntimeFlights: new () => NativeRuntimeFlights;
  OfficeCreationAdmission: new (deferred: boolean, owner?: string) => NativeCreationAdmission;
  OfficeLaunchFlights: new () => NativeLaunchFlights;
  OfficeEmployeeRuntimeFlights: new () => NativeEmployeeRuntimeFlights;
  OfficeWakeDispatch: new (automatic: boolean) => NativeWakeDispatch;
  officeEmployeeWakePlan(
    employees: Array<{ id: string; owner?: string; reportsTo?: string }>,
    settings: Array<{ owner?: string; coordinatorEmployeeId?: string; crashWakeEmployeeId?: string; autoWakeEnabled?: boolean }>,
  ): { roots: number[]; blocked: number[]; automatic: number[] };
  officeEmployeeWakeAttempt(history: number[], now: number, automatic: boolean, enabled?: boolean): number[] | null | undefined;
  OfficeViewerRepairs: new () => NativeViewerRepairs;
  OfficeStartupViewerRestore: new () => {
    start(attempt: (delayMs: number) => Promise<'settled' | 'retry' | 'retired'>): Promise<void> | null | undefined;
    close(): void;
  };
  officeRestartEligibility(evidence: RestartEvidence, now: number): { blocked: boolean; recoverable: boolean };
  OfficeSubagentSources: {
    new (): NativeSubagentSources;
    readonly prototype: NativeSubagentSources;
  };
  officeDiscoverSubagentDirectories(root: string): Promise<SubagentDirectory[]>;
  officeReadSubagentTranscript(claim: NativeSubagentReadClaim): Promise<NativeSubagentBatch>;
  officeReadClaudeResponse(path: string, context: 'latest' | 'turn' | 'full'): Promise<string>;
  officeResponseSource(mode: string, local: boolean, transcript?: string): 'codex' | 'claude' | 'deepseek' | 'pane';
  officeReadPaneResponse(full: boolean, text?: string, recording?: NativeTerminalBuffer): Promise<string>;
  OfficeCodexHistory: new () => NativeCodexHistory;
  officeCodexThreadAliases(rows: ReadonlyArray<{ sessionId: string; originator?: string }>):
    Array<{ session: string; thread: string }>;
  officeLocateClaudeDelivery(projects: string, conversation: string): Promise<string | null | undefined>;
  officeMarkClaudeDelivery(path: string): Promise<NativeClaudeDeliveryMark | null | undefined>;
  officeSelectLegacyClaudeResume(projects: string, candidates: string[], pattern?: string):
    Promise<{ pinned?: string | null; rejected: string[] }>;
  officeInspectClaudeResume(id: string, target: string,
    roots: ReadonlyArray<{ account: string; projects: string }>, stamp?: string): Promise<string>;
  officeMangleOmpDirectory(home: string, workingDir: string): string;
  officeLatestOmpSession(home: string, workingDir: string): string | null | undefined;
  officeClaimOmpSession(home: string, workingDir: string): string | null | undefined;
  officeOmpHistory(home: string): Promise<Array<{
    sessionId: string; workingDir: string; sizeBytes: number; modifiedMs: number;
    firstPrompt?: string; lastPrompt?: string;
  }>>;
  officeClaudeHistory(projects: string, home: string, projectKey?: string): Promise<Array<{
    sessionId: string; projectKey: string; workingDir: string; workingDirExact: boolean;
    sizeBytes: number; modifiedMs: number; firstPrompt?: string; lastPrompt?: string;
    gitBranch?: string; worktreeName?: string; worktreeRepo?: string;
  }>>;
  officeFindClaudeTranscript(projects: string, conversation: string, session: string):
    Promise<{ sessionId: string; path: string } | null | undefined>;
  officeCorrelateClaudeTranscript(history: string, projects: string, observation: {
    current: string; workingDir: string; timestamp: number;
    siblingConversations: string[]; siblingTimestamps: number[];
  }): Promise<string | null | undefined>;
  officeReadSubagentHistory(path: string, limit?: number): Promise<string>;
  officeSubagentPromptTitle(text: string): string;
  officeInspectSubagentFile(path: string, view: NativeSubagentFileView): Promise<NativeSubagentFileObservation>;
  officeListSubagentFiles(path: string): Promise<string[]>;
  officeScanSubagentProcesses(sessions: string[]): Promise<NativeSubagentProcess[]>;
  officeSubagentFile(name: string): { id: string; metadata: boolean } | null | undefined;
  OfficeSessionTerminal: { readonly prototype: NativeSessionTerminal };
  officeCreateSessionControls(config: SessionPlacement, source: NativeSessionSource, runtime: NativeSessionRuntime): { terminal: NativeSessionTerminal; hooks: NativeHookAuthority };
  officeCreateInitializedSession(config: NativeSessionCreation, usage: NativeSessionUsage): NativeSessionState;
  OfficeEmployeeRecoveryDispatch: new () => NativeEmployeeRecoveryDispatch;
  officeExternalAttachmentId(path: string, name: string): string;
  officePublicAttachmentRow(row: string): string;
  OfficeSessionIdentity: new (config: NativeSessionOrigin, usage?: NativeSessionUsage) => NativeSessionIdentity;
  OfficeSessionClock: new (now: number, restoredActivity?: number) => NativeSessionClock;
  OfficeSessionUsage: new () => NativeSessionUsage;
  OfficeUsageHistory: new (global: string, history?: string) => NativeUsageHistory;
  OfficeSessionEnvironment: new () => NativeSessionEnvironment;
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
  OfficeWaitPaneWatches: new () => NativeWaitPaneWatches;
  OfficeWaitPaneReads: new () => {
    recent(pane: WaitPaneScope): boolean | null | undefined;
    remember(pane: WaitPaneScope, dead: boolean): void;
  };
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
  OfficeSessionOutput: new (maxMessages?: number) => {
    pushInteractive(text: string, now: number): {
      text?: string | null;
      deadline?: NativePaneDeadline | null;
    } | null | undefined;
    flushInteractive(id: number, now: number): string | null | undefined;
    discardInteractive(): void;
    beginPromptRun(): { run: number; result: Promise<{ result: string; cost: number }> } | null | undefined;
    settlePromptRun(run: number, exitCode: number): NativePromptSettlement | null | undefined;
    completePromptRun(run: number, result: string, cost: number): boolean;
    rejectPromptRun(run: number, error: unknown): boolean;
    cancelPromptRun(): void;
    observePromptLine(run: number, line: string): NativePromptLine | null | undefined;
    observePromptTasks(run: number, ticket: number, now: number): NativeTaskTransitions | null | undefined;
    backgroundTaskRows(includeOutput: boolean): BackgroundTask[];
    backgroundTaskStats(): BackgroundTaskStats;
    clearBackgroundTasks(): void;
    stopBackgroundTasks(): void;
    readonly promptMessageCount: number;
    promptMessages(): string[];
    clearPromptMessages(): void;
    pushPrompt(text: string): {
      lines: string[];
      overflow?: string | null;
      deadline?: NativePaneDeadline | null;
    };
    flushPrompt(id: number): string | null | undefined;
    finishPrompt(): string | null | undefined;
    discard(): void;
  };
  OfficeMuxRegistry: new () => NativeMuxRegistry;
  OfficeMuxPublication: new (file: string) => NativeMuxPublication;
  officePublishMuxMetadata(root: string, json: string, current?: () => boolean): Promise<MainStateProblem | null | undefined>;
  officeComposerGlyphVerified(glyph: string): boolean;
  officePaneSignedOut(screen: string): boolean;
  officeCliScreenPatternError(entry: string): string | undefined;
  officeCliLaunchArguments(definition: string, values: string, engine: string, gates: string[],
    freshClaudeConversation?: string, claudeResumeCandidates?: readonly string[]): string;
  officeCliLegacyParameters(definition: string, raw: string): string;
  officeCliLaunchModelOptions(model: string, field?: string, saved?: string): string;
  officeCliConfigEnvironment(definition: string, raw: string, mappings: string): string;
  officeCliConfigContent(configured: string | undefined, selected: string | undefined, allowTools: boolean,
    model?: string): string | null | undefined;
  officeClaudeLaunchPlan(plan: string): string;
  officeMuxStartupProgram(command: string, priority?: number, local?: string): string;
  officeMuxPaneProgram(command: string, directory?: string): string;
  officeDirectEnvironment(inherited: string, launch: string): string;
  officeDirectClaudeArguments(launch: string): string[];
  officeClaudePreferences(effort: string | undefined, advisor: string | undefined, statusLine: string | undefined,
    boxed: boolean): { effortLevel?: string | null; settingsJson?: string | null };
  officeSanitizeCliSessionName(name: string): string | null | undefined;
  officeCliTokenMatches(pattern: string, token: string): boolean;
  officeMergeCliDefinition(stock: string, patch: string): string;
  officeSameLaunchProtocol(first: string, second: string): boolean;
  OfficeLaunchProtocolAdmission: new (protocol?: string) => { check(observation?: string): boolean };
  OfficePaneRules: new (entry?: string) => {
    read(screen: string | undefined, cwd: string): { working?: boolean; watching?: string; model?: string };
    workingLine(text: string): boolean;
  };
  OfficeActivityStreak: new () => {
    record(now: number): boolean;
    canMarkWorking(lastActivityAt: number, now: number, working?: boolean): boolean;
    clear(): void;
  };
  OfficePaneActivity: new () => NativePaneActivity;
  OfficePaneDialogWatch: new () => {
    readonly footer?: string | null;
    scheduleScan(): NativePaneDeadline | null | undefined;
    scheduleAfterInput(): NativePaneDeadline | null | undefined;
    poll(id: number, working: boolean): { next?: NativePaneDeadline | null; capture?: number | null } | null | undefined;
    beginCapture(): number | null | undefined;
    completeCapture(id: number, screen: string | undefined, working: boolean): boolean;
    noteWorking(): boolean;
    discardCapture(): void;
    stop(): void;
  };
  OfficeFirstRunScan: new (limits?: FirstRunScanLimits) => NativeFirstRunScan;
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
  OfficeCapacityRetry: new (delays?: number[]) => NativeCapacityRetry;
  officeComposerBody(screen: string, glyph: string): string | null;
  officeClaudeBackgroundComposer(screen: string): boolean;
  /** The provider's live status shows a turn running, whatever its composer holds. */
  officeComposerTurnRunning(screen: string, glyph: string): boolean;
  officeComposerLimitSurface(screen: string): 'menu' | 'footer' | null | undefined;
  officeComposerIdleRefusal(
    screen: string | undefined,
    glyph: string
  ): PaneRefusal | null | undefined;
  officeClaudeChipHoldsPrompt(composer: string, prompt: string, allowOpaque: boolean): boolean | null;
  officePlaceholderHoldsPrompt(composer: string, prompt: string, allowOpaque: boolean): boolean;
  officePromptStillInComposer(screen: string, prompt: string, glyph: string, allowOpaque: boolean): boolean | null;
  OfficeSubmitCheck: new (prompt: string, fromEmptyComposer: boolean, delaysMs?: readonly number[]) => NativeSubmitCheck;
  officeSubmitVerificationDelays(): number[];
  OfficePasteSettle: new (units: number, floorMs?: number) => {
    advance(screen: string | null): { delayMs: number; readPane: boolean } | null | undefined;
    readonly waitedMs: number;
  };
  officePasteSettleBudget(units: number, floorMs?: number): number;
  officeOpenCodePasteFloor(): number;
  officeTerminalDeliverySleep(delayMs: number): Promise<void>;
  officeGuardOpenCodeText(text: string, keepLeading: boolean): string;
  officeOpenCodeShellFooter(screen?: string | null): boolean;
  OfficeOpenCodeShellGuard: new (text: string, person: boolean) => {
    readonly needsFooter: boolean;
    observe(screen: string | null): { action: 'read-again' | 'escape' | 'ready' | 'blocked'; delayMs: number };
  };
  OfficeSubmitFlow: new (options: {
    text: string;
    glyph?: string;
    workingLine?: string;
    requireEmpty: boolean;
    stillIdle: boolean;
    gated: boolean;
    fromEmpty?: boolean;
  }) => NativeSubmitFlow;
  officePastesInsteadOfKeys(text: string, limit?: number): boolean;
  OfficeInputSubject: new () => NativeInputSubject;
  OfficeInputObject: new () => NativeInputObject;
  OfficeInputReceipts: new (perOwner: number, total: number) => NativeInputReceipts;
  officeInputReceiptQuery(json: string): { clientId: string; seq: number; fingerprint: string } | null | undefined;
  OfficeInputAttempt: new () => NativeInputAttempt;
  officePlainTerminalPrompt(input: string): boolean;
  officeTerminalInputCompatibility(): { version: string; header: string; query: string };
  officeTerminalInputFingerprint(input: string, rawInput: string | undefined, useMux: boolean | undefined,
    ifIdle: boolean, agentInput: boolean): string;
  officeValidLocalMuxName(name: string): boolean;
  officeTmuxPrepareViewerWindow(socket: string, name: string): { cols: number; rows: number } | null;
  officeTmuxAvailable(): boolean;
  officeMuxInputIntent(input: string, opencode: boolean, idleOnly: boolean, gated: boolean):
    { text: string; enter: boolean } | null | undefined;
  officeTmuxSource(commands: readonly (readonly string[])[]): string;
  officeDockerPaneBinding(id: string, employee: boolean, previous?: string): {
    key: string; target: string; environment: string; record: string[]; exitEvidence: string[][];
  };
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
  officePublishCliModes(root: string, expected: Buffer | undefined, custom: string[]): void;
  officeReplaceCliRegistry(root: string, expected: Buffer | undefined, next: string): Promise<boolean>;
  officeReadCliRegistry(root: string, quarantine: boolean):
    | { kind: 'missing' }
    | { kind: 'ready'; raw: Buffer }
    | { kind: 'malformed'; quarantined?: string };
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
  officeLocalPlanViewerExited(pid?: number): boolean;
  officeAwaitPlanSourceViewerExit(observe: () => Promise<boolean>): Promise<boolean>;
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
  officeRebootSessionConfig(saved: string): string;
  OfficeRebootPlan: {
    new (): NativeRebootPlan;
    readonly prototype: NativeRebootPlan;
  };
  officePlanRebootRestore(
    ids: readonly string[],
    allowMissingPid: boolean,
    read: (id: string) => { record: string; protocol: string } | undefined,
    workspaceExists: (directory: string) => boolean,
  ): { restore: string[]; skipped: RebootRestoreRejection[] };
  officeAdmitRebootRequest(entry: string, observations: RebootObservations): RebootAdmission;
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
  officePaneTurns(screen: string | null | undefined, glyph: string): PaneTurn[];
  officePaneAccountRefusal(text: string): string | null | undefined;
  officePaneFailedAtOnce(acted: boolean, hasErrors: boolean): boolean;
  officeUsageLimitPause(cleanData: string, now: number): UsageLimitDetection | null | undefined;
  officeProviderModelFamily(word: string): string | null | undefined;
  officeProviderModelLimit(screen: string, now: number):
    (Omit<ModelLimitReading, 'resetAt'> & { resetAt?: number | null }) | null | undefined;
  officeProviderAccountLimit(screen: string, now: number): ScreenLimit | null | undefined;
  officeProviderScreenUsage(screen: string, now: number): 'limit' | 'extra-usage' | 'clear';
  officePlanExtraUsageHoldMs(): number;
  OfficePlanMoveWatch: new (phase: PlanMovePhase, overrides?: string) => {
    readonly checkMs: number;
    progress(elapsedMs: number): void;
    check(phase: PlanMovePhase, elapsedMs: number, overrides?: string): {
      action: 'wait' | 'interrupt' | 'release';
      reason: string;
      graceMs: number;
    };
  };
  officePlanMoveView(facts: {
    phase: PlanMovePhase;
    inFlight: boolean;
    resourceIntent: boolean;
    adoptingExisting: boolean;
    docker?: { companyPublished: boolean; handoffSubmitted?: boolean; retirementPending: boolean; canAbandon: boolean };
  }): {
    phase?: 'checking';
    resourcePhase?: 'verifying';
    backend?: 'docker';
    handoffState?: 'owed' | 'unconfirmed' | 'delivered';
    automaticInputHeld: boolean;
    allowedActions?: ('continue-original' | 'abandon')[];
  };
  officePlanMoveComposerWait(elapsedMs: number, answeringFirstRun: boolean): boolean;
  officePlanMoveRecipe(wire: string): string;
  officePlanMoveBinding(wire: string): string | null | undefined;
  officePlanMoveSourceCurrent(before: string, actual: string): boolean;
  officePlanCompanyPublication(wire: string): {
    requireSource(company: string): void;
    requireSession(saved: string): void;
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
  officeCaptureConsolePty(pid: number): NativeConsolePty | undefined | null;
  officeSpawnDirectPty(wire: string, publication: NativeProviderLaunch,
    dispatch?: NativeDirectPtyDispatch): NativeDirectPty;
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
      candidates: readonly PlanMoveOwedHandoff[],
      employee: string, session: string, now: number
    ): OwedHandoffState | null | undefined;
    deliver(
      candidates: readonly PlanMoveOwedHandoff[],
      request: { moveId: string; employeeId: string; sessionId: string; now: number },
      effect: (step: NativeOwedHandoffEffect) => Promise<NativeOwedHandoffEvidence>
    ): Promise<OwedHandoffResult>;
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
  officeLockWorkerRecoveryNonce(path: string, dev: string, ino: string): { close(): void };
  officePlanApprovalNonceMatches(expected: string, nonce: string): boolean;
  officeReadPlanResourceAttempts(file: string, owner: string | undefined, id?: string): Promise<string>;
  officeStartPlanResourceAttempt(
    file: string, id: string, employee: string, owner: string | undefined, completed: string[]
  ): Promise<void>;
  officeSetPlanResourceAttemptPhase(
    file: string, id: string, owner: string | undefined, phase: 'dispatching' | 'not-started'
  ): Promise<void>;
  officePlanMoveFailureAction(mode: NativePlanMoveMode, failure: {
    phase: PlanMovePhase;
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
  }) => Promise<NativePlanCandidateEvidence>): Promise<DockerPlanCandidateRelease>;
  officeReconcilePlanRequest(
    phase: 'executing' | 'recovery-required',
    request: NativePlanRequestMoveIdentity,
    observed?: {
      identity: NativePlanRequestMoveIdentity;
      phase: PlanMovePhase;
      adoptedExisting: boolean;
      originalHandoffSubmitted: boolean;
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
    changes: { index: number; phase: PlanMovePhase; reason?: string | null }[];
  }>;
  officePlanMoveRestartPhases(
    observed: { phase: PlanMovePhase; resource: boolean }[]
  ): { phase: PlanMovePhase; reason?: string | null }[];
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
    observe(employee: string, session: string, reset: SessionContextReset): void;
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
  officeLifecycleAppend(file: string, record: string): Promise<string>;
  officeLifecycleQuery(file: string, query: { sessionId?: string; event?: string; since?: number; limit?: number }): Promise<string>;
  officeLifecycleTrim(file: string): Promise<string>;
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

function requireNativeMethods<T>(binding: { readonly prototype: T } | undefined, methods: readonly (keyof T)[]): void {
  for (const method of methods) {
    if (typeof binding?.prototype?.[method] !== 'function')
      throw new Error('Invalid native Office authority module');
  }
}

export function nativeOffice(): OfficeModule {
  if (binding) return binding;
  const candidate = requireAddon(officeModulePath()) as Partial<OfficeModule>;
  for (const name of [
    'OwnerSessions', 'OfficeBackgroundTasks', 'OfficeBashObserver', 'OfficeStateSessions', 'OfficeMainStatePublication', 'OfficeSaveWake',
    'officePublishMainState', 'officeSaveMainState', 'admitOfficeRequest', 'admitLimitedRequest', 'classifyOfficeRoute',
    'OfficeTabLayouts', 'officeTabLayoutLimits', 'officeValidateTabLayout',
    'officeReconcileTabLayout', 'officeMaterializeTabOrphans', 'officeRankSessionTabs', 'officePrepareOwnerTabLayout',
    'officePreviewTabLayoutOrder', 'officeReviewTabLayoutEdit', 'officeStageTabLayoutVersion',
    'officeMoveTab', 'officeFollowTabParent', 'officePlaceCreatedTab',
    'officeTabLayoutHttp', 'officeDecodeTabLayoutWrite', 'officeTabLayoutReply',
    'officePrepareLegacySessionOrder', 'officeDecodeLegacySessionOrder',
    'officeSessionSettingsHttp', 'officeDecodeSessionSetting', 'officeSessionSettingReply', 'officeSessionNameLimit',
    'isOfficeAppPage', 'officeRouteMatches', 'officeAdminRoutes', 'officeStatusPage', 'officeCaller',
    'officeRelated', 'officeCoordinated', 'officeUpward', 'officeEmployeeListed', 'officeSessionAccess',
    'officeBoardCoordinator', 'officeBoardPermissions',
    'OfficeWorkerCredentials', 'OfficeWorkerRequest', 'OfficeWorkerKey', 'officeDockerDigest', 'officeHasBoxedPublication', 'OfficeDockerCreate',
    'OfficePlanSourceCapture', 'officePlanEvidenceFresh',
    'officeLocalPlanViewerExited', 'officeAwaitPlanSourceViewerExit',
    'officeBoxedStorageMounts', 'officeBoxedMountConfiguration', 'officeBoxedOriginal', 'officeBoxedHistoricalDns',
    'officeStorageHolderConfiguration', 'officeInspectStorageHolder', 'officeBoxedStorageProbeArguments',
    'officeDecodeBoxedStorage', 'officeBoxedStorageMatchesDestination', 'officeReadStorageHolder',
    'officeDockerHelperFailure', 'officeResourceHelperFailure', 'OfficeDockerRun',
    'OfficeBoxedCompany', 'OfficeBoxedConfiguration', 'officeParseBoxedConfiguration', 'officeValidateBoxedJson',
    'officeDockerRecipeFields', 'officeDockerSource', 'officeDockerRecipeDigest', 'officeNativeThreadRead',
    'officeNativeThreadLaunch', 'officeNativeRebootSelection',
    'officePlanRebootRestore', 'OfficeRebootPlan',
    'officeAdmitRebootRequest',
    'officeRebootSessionConfig',
    'OfficeBoardIssues', 'officeLoadBoard', 'officeLoadBoardNow', 'officeBoardIssue', 'officeBoardTrack', 'officeBoardDecision', 'officeBoardEntry', 'officeBoardIdentity', 'officeBoardCapabilities', 'officeBoardDecisionExact', 'officeBoardNote',
    'officeBoardWaiting', 'officeBoardImport',
    'officeValidLocalMuxName', 'officeCanObservePaneExit',
    'OfficeTerminalReplay', 'officeParseBrowserTerminalFrame', 'OfficeTerminalOutputBatch',
    'officeMuxInputIntent',
    'officeTmuxSource', 'officeDockerPaneBinding', 'officeResolveLocalShell', 'officeShellLoginArgs',
    'officeComposerGlyphVerified', 'officeComposerBody', 'officeClaudeBackgroundComposer', 'officePaneSignedOut',
    'officeCliScreenPatternError', 'officeCliLaunchArguments', 'officeClaudeLaunchPlan', 'officeCliTokenMatches', 'officeMergeCliDefinition',
    'officeCliLegacyParameters', 'officeCliLaunchModelOptions', 'officeCliConfigEnvironment', 'officeCliConfigContent',
    'officeSameLaunchProtocol', 'OfficeLaunchProtocolAdmission',
    'officeMuxStartupProgram', 'officeMuxPaneProgram', 'officeDirectEnvironment', 'officeDirectClaudeArguments',
    'officeClaudePreferences', 'officeSanitizeCliSessionName',
    'OfficePaneRules', 'OfficeActivityStreak', 'OfficePaneActivity', 'OfficePaneDialogWatch',
    'OfficeFirstRunScan', 'officeNamedStartupScreen', 'officeStartupScreenShape', 'officeDecisionInputRefused', 'officeCrossAccountCopyStep',
    'officeCapacityStallLine', 'OfficeCapacityRetry',
    'officeNormalizeSessionOrder', 'officeMergeSessionOrder', 'officeRecomposeSessionOrder',
    'officeComposerLimitSurface', 'officeComposerTurnRunning',
    'officeComposerIdleRefusal', 'officeClaudeChipHoldsPrompt', 'officePlaceholderHoldsPrompt',
    'officePromptStillInComposer', 'OfficeSubmitCheck', 'officeSubmitVerificationDelays',
    'OfficePasteSettle', 'officePasteSettleBudget', 'officeOpenCodePasteFloor', 'officeTerminalDeliverySleep',
    'officeGuardOpenCodeText', 'officeOpenCodeShellFooter', 'OfficeOpenCodeShellGuard',
    'OfficeSubmitFlow', 'officePastesInsteadOfKeys',
    'OfficeHookAuthority', 'OfficeWorkspaceHookPreparation', 'OfficeHookCredential', 'officeBoxedClaudeHookSettings',
    'officeClaudeHookRecipe', 'officeCodexHookRecipe', 'officeEditWorkspaceSettings',
    'officeSessionModelDirectory', 'officeRetireSessionModelDirectory', 'officeSeedAgentPreamble', 'officePruneAgentPreambles',
    'officeReadCodexWorkspaceHooks', 'officeClassifyCodexHookTrust', 'officeCodexHookTrustArgument',
    'officeCodexWorkspaceTrustArgument',
    'officeClaudeWorkspaceHookRecipe', 'officePrepareClaudeWorkspaceHooks', 'officePrepareSelectedClaudeProfile',
    'officeHooksAvailable', 'officeProviderHookDisplay', 'officeProviderCallbackError', 'officeStatusTelemetryReport',
    'OfficeApprovalInbox', 'officeApprovalCapture', 'officeApprovalChoices', 'officeInspectApprovalCapture',
    'OfficeBoxedProviderObservation', 'officeBoxedLaptopWork', 'officeBoxedProviderExit',
    'officeBoxedProviderEnvironment', 'officeBoxedProviderArguments', 'officeBoxedContainerIncarnation', 'officeBoxedRecoveryPending',
    'officeBoxedRecoveryAdoption', 'officeProjectBoxedRecoveryAdoption',
    'officeBoxedProviderExitLines', 'officeRedactBoxedProviderOutput',
    'OfficeLiveSessions', 'OfficeRunSummaries', 'officeLightSessionRead', 'officeAllowsOwned',
    'officeCheckSessionModel', 'OfficeModelWatch',
    'OfficeRuntimeFlights', 'OfficeCreationAdmission', 'OfficeLaunchFlights', 'OfficeEmployeeRuntimeFlights', 'OfficeWakeDispatch', 'officeEmployeeWakePlan', 'officeEmployeeWakeAttempt',
    'officeRestartEligibility', 'OfficeViewerRepairs', 'OfficeStartupViewerRestore',
    'OfficeSubagentSources', 'officeSubagentFile', 'officeDiscoverSubagentDirectories', 'officeReadSubagentTranscript',
    'officeReadClaudeResponse', 'officeResponseSource', 'officeReadPaneResponse',
    'officeLocateClaudeDelivery', 'officeMarkClaudeDelivery',
    'officeSelectLegacyClaudeResume',
    'officeInspectClaudeResume',
    'OfficeCodexHistory', 'officeCodexThreadAliases',
    'officeMangleOmpDirectory', 'officeLatestOmpSession', 'officeClaimOmpSession', 'officeOmpHistory',
    'officeClaudeHistory',
    'officeFindClaudeTranscript', 'officeCorrelateClaudeTranscript',
    'officeReadSubagentHistory', 'officeSubagentPromptTitle',
    'officeInspectSubagentFile', 'officeListSubagentFiles',
    'officeScanSubagentProcesses',
    'OfficeSessionTab', 'OfficeSessionStop', 'officeSelectCandidateStop', 'OfficeDeletionReview', 'OfficeDeletionDispatch', 'OfficeSettingsRestore', 'OfficeSessionArtifacts', 'OfficeSessionConversation', 'OfficeSessionRuntime',
    'officeSessionMode', 'officeDecodeRecoveryRequest', 'officeDecodeRuntimeRequest', 'officeDecodeInteractiveStart',
    'OfficeSubmittedPromptTracker', 'officeDeriveSessionTitle',
    'officeMergeUnifiedSessions', 'officeFilterUnifiedSessions', 'officeProjectHistoryIndex', 'OfficeHistoryIndex',
    'OfficeSessionIdentity', 'OfficeSessionClock', 'OfficeSessionUsage', 'OfficeUsageHistory',
    'OfficeSessionTerminal', 'officeCreateSessionControls', 'officeCreateInitializedSession', 'OfficeEmployeeRecoveryDispatch', 'OfficeSessionEnvironment', 'OfficeTerminalConnections', 'OfficeSessionWaits', 'officeTerminalControlPolicy', 'OfficeTerminalBuffer', 'OfficeMuxRegistry',
    'officeExternalAttachmentId', 'officePublicAttachmentRow',
    'OfficeSessionOutput',
    'OfficeMuxPublication', 'officePublishMuxMetadata',
    'officeParseWaitSignals', 'officeResolveWaitSignals', 'officeNormalizeTerminalMatchText',
    'OfficeWaitPaneWatches', 'OfficeWaitPaneReads',
    'officeRecoveryComposerReady', 'officeDeliverRecoveryPrompt',
    'OfficeInputSubject', 'OfficeInputObject', 'OfficeInputReceipts', 'officeInputReceiptQuery', 'OfficeInputAttempt', 'OfficeOwnerStops', 'officeOwnerStopReply',
    'officeCaptureWorkerViewer', 'officeWorkerMuxCommand', 'officeWorkerPtyCommand',
    'OfficeProviderLaunch', 'OfficeProviderLaunchHistory',
    'officeProviderScreenEvidence',
    'officePlainTerminalPrompt', 'officeTerminalInputFingerprint', 'officeTerminalInputCompatibility',
    'officeReadPaneLiveness', 'officeCaptureConsolePty', 'officeSpawnDirectPty',
    'officeTmuxPrepareViewerWindow', 'officeTmuxAvailable',
    'officeIsCleanPaneExit',
    'officeChatRoomAccess', 'officeChatRoomCommand', 'officeReadChatRetirement', 'officePublishChatRetirement',
    'officeChatPreparePost', 'officeChatAppendAudit', 'officeChatMutateMessage',
    'officeChatMentionsName', 'officeChatBriefing', 'officePaneQuote', 'officeChatWakesByMention', 'officeChatRecipients', 'officeChatWaking',
    'officeChatDeliverySelect', 'officeChatVoiceTurn', 'officeChatUniqueName', 'officeChatPhoneDecision', 'officeChatWake',
    'OfficeManagedHookWake', 'officeChatDeliveryReady',
    'officeOwnerAppendAudit', 'officeLifecycleAppend', 'officeLifecycleQuery', 'officeLifecycleTrim',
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
    'officeLockWorkerRecoveryNonce',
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
    'officeExpertsRead', 'officeExpertsReplace', 'officePublishCliModes', 'officeReplaceCliRegistry', 'officeReadCliRegistry',
    'OfficeChatDatabase', 'officeChatDatabaseCheck', 'officeChatDatabaseBackup',
    'officeChatDatabaseImport', 'officeChatDatabaseRebuild', 'officeChatJournalAudit',
    'officeJournalDraft', 'officeJournalRequest', 'officeAdmitEmployee', 'OfficeEmployeeJournal',
    'OfficeChatArchive', 'officeChatCalendar', 'OfficeChatRegistry', 'OfficeChatReads', 'OfficeChatCursors', 'OfficeChatNotices',
  ] as const) {
    if (typeof candidate[name] !== 'function') throw new Error('Invalid native Office authority module');
  }
  requireNativeMethods(candidate.OfficeHookAuthority, [
    'beginWorkspaceStart', 'reserveTerminalLaunch', 'authorizeTerminalLaunch', 'authorizeWorkspacePreparation',
    'claimDispatch', 'prepareDispatch',
  ]);
  requireNativeMethods(candidate.OfficeSessionTerminal, [
    'captureLaunchRetention', 'retainProviderLaunch',
    'takeMuxStartupDelivery', 'directPtyVacancy', 'directPtyVacancyCurrent',
    'stageClient', 'reconnectClient', 'bindClient', 'clearClient', 'retireInteractiveObserver',
    'platformOutput', 'clientOutputCurrent', 'beginClientExit', 'clientExitCurrent', 'finishClientExit',
  ]);
  requireNativeMethods(candidate.OfficeSaveWake, ['listen', 'consume']);
  requireNativeMethods(candidate.OfficeMainStatePublication, [
    'requestSave', 'cancelSaves', 'takeSave', 'nextSave', 'recordFailure', 'resetRetry', 'declineChecked',
    'tryWrite', 'queueWrite', 'pendingWrites',
    'open', 'fresh', 'importBackup', 'prepareDirectory', 'checkLaunch', 'checkRetiredLaunch', 'selectStoppedRevision', 'checkStoppedRevision',
    'stageChecked', 'publicationHeld', 'allowsRecovery', 'submit', 'submitLaunch', 'submitUnused', 'submitStopped',
    'submitAbsent', 'submitPlanTarget', 'acknowledge', 'rejectSubmission', 'confirmBoxed',
  ]);
  requireNativeMethods(candidate.OfficeProviderLaunchHistory, [
    'hold', 'contains', 'canClearAbsent', 'setRow', 'removeRow', 'observeSaved',
  ]);
  requireNativeMethods(candidate.OfficeStateSessions, [
    'captureBootOffer', 'captureRebootPanes',
    'readField', 'selectField', 'patchField', 'checkpointFields', 'sealFields', 'rollbackFields', 'snapshot',
  ]);
  requireNativeMethods(candidate.OfficeSessionStop, ['settleRegistration']);
  requireNativeMethods(candidate.OfficeRuntimeFlights, [
    'claimPrompt', 'authorizePrompt', 'observeStart', 'release',
    'claimSelection', 'claimRecipe', 'reserveRecipeDriver', 'rollbackRecipe', 'retainRecipeDispatch', 'authorizeRecipeTurn',
  ]);
  requireNativeMethods(candidate.OfficeModelWatch, ['stop']);
  requireNativeMethods(candidate.OfficeDeletionReview, ['dispatch']);
  requireNativeMethods(candidate.OfficeDeletionDispatch, ['finish']);
  requireNativeMethods(candidate.OfficeLiveSessions, [
    'beginPaneRecovery', 'authorizePaneRecovery', 'finishPaneRecovery', 'selectedPaneRestore',
    'recoveryHookWorkspaces', 'recoveryWorkspaceCurrent',
    'reservePaneAdoption', 'authorizePaneAdoptionTurn', 'paneAdoptionUnregistered',
    'paneAdoptionRegistered', 'publishPaneAdoption',
    'beginModelSweep', 'finishModelSweep',
    'captureRegistration', 'publishRegisteredSnapshot', 'scheduleSnapshot', 'cancelSnapshot', 'flushSnapshots',
    'admitRebuildWorkspace', 'rebuildWorkspaceCurrent',
    'inspectSessionFiles', 'retireSessionFiles',
    'selectSessionRequest', 'sessionRequestCurrent', 'waitRegistration', 'selectSessionList', 'publishSessionList', 'clearSessionList',
    'selectSessionSetting', 'allowsStoppedPin',
    'selectResponse', 'responseCurrent', 'knownClaudeResponse', 'rememberClaudeResponse', 'readCodexResponse',
    'settleRebuild', 'finishRebuildDiscard', 'reviewSessionDeletion', 'retireSavedDeletion', 'reviewBulkDeletion', 'bindDeletion',
  ]);
  requireNativeMethods(candidate.OfficeRebootPlan, [
    'beginBoot', 'installBoot', 'admitRebuild',
    'review', 'settle', 'selected', 'automaticPass', 'nextAutomatic', 'laptopAttachments', 'laptopConnected',
  ]);
  // Older builds expose the same constructor but acknowledge a signal before exit.
  requireNativeMethods(candidate.OfficeSubagentSources, [
    'parentDescription', 'watchDirectory', 'unwatchDirectory', 'admitDiscovery',
    'stopAgent', 'stopSessionAgents', 'dispatchAgentStop', 'finishAgentStop', 'beginRead', 'finishRead', 'observeEntry',
  ]);
  binding = candidate as OfficeModule;
  return binding;
}
