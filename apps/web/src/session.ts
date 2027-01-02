import type { CapturedDeletion, DeletionIntent, DeletionTransport, NativeLiveSessions } from './rust-front/live-session-map.js';
import { sameCopyStep, type CrossAccountCopyDecision } from './cross-account-decision.js';
import { nativeOffice, type ConversationChange, type HookAdmission, type NativeHookAuthority, type NativeHookDispatch, type NativeManagedPollLease, type NativeCompactionReport, type NativeConsolePty, type NativeInputIdentity, type NativeMuxRestartKind, type NativeMuxStartup, type NativeMuxStartupPane, type NativeMuxStartupRefusal, type NativeMuxWrite, type NativePaneDeadline, type NativePaneOperation, type NativeProviderCheck, type NativeReplayInput, type NativeRuntimeThread, type NativeSessionClock, type NativeSessionIdentity, type NativeSessionContextReset, type NativeSessionConversation, type NativeSessionTab, type NativeSessionTerminal, type NativeTerminalReplay, type NativeTerminalClientKind, type NativeViewerProbe, type NativeWorkspaceStart } from './owner-auth/native-module.js';
import type { NativePaneActivity, NativeProviderLaunch, NativeSessionStop, NativePromptLine, NativeSessionRuntime, NativeStopMuxEffect, NativeMuxEndReply, NativeVersionProbe, NativeWorkspaceStartFailure, NativeWorkspaceStartStep } from './owner-auth/native-module.js';
import type { NativeProviderPreparation, NativeProviderPreparationTurn } from './owner-auth/native-module.js';
import type { NativeSessionStartKind, NativeSessionStartRefusal, NativeLaunchRetention, NativeStoppedHookPublication, PaneEndResult, PaneInspectionResult, NativeWorkspaceCompletion, NativeWorkspaceCompletionTurn } from './owner-auth/native-module.js';
import type { CapacityObservation, NativeCapacityRetry, NativeComposerHold } from './owner-auth/native-module.js';
import type { MaintenanceMode, NativeAutomationTurn, NativeResumeSchedule } from './owner-auth/native-module.js';
import { runNativeTurns, runSessionEffects } from './rust-front/session-effects.js';
import { FrontTerminalRecording, stageReplayCapture, terminalRecording } from './rust-front/terminal-recording.js';
import { sessionActivity, type ActivityStreak, type SubmittedPromptTracker } from './rust-front/session-activity.js';
import type { DialogWatch } from './rust-front/session-dialogs.js';
import { DirectConsolePty, directPtyExecution, spawnDirectPty } from './rust-front/direct-pty.js';
import type { PersistedSessionRestore, SessionRestoreOptions } from './web/ports/session-port.js';
import { environmentEntries, sessionRestoreEffects, type RestoreModelEnvironment } from './rust-front/session-restore.js';
import { TerminalLaneFault } from './rust-front/terminal-lane-fault.js';
import { terminalStateInFront } from './rust-front/terminal-state.js';
import { FrontAttachment, type AttachmentDisplay, type AttachmentPolicy, type HookSignal, type MuxInputClaim, type MuxInputEnd, type MuxInputTicket, type RawInputOutcome, type RawInputReceiptTag } from './rust-front/terminal-attachments.js';
import type { NewlineSequence } from './config/cli-registry/types.js';
import type { Effected } from './rust-front/tmux-effects.js';
import { DockerPlanLocalClient, FrontDockerPlanLocalClient, type DockerLocalClient } from './docker-plan-local-client.js';
import { dockerProviderHookPolicy } from './docker-employee-provider-hooks.js';
import { DockerEmployeeProviderView } from './docker-employee-engine.js';
import { DockerViewerPane } from './docker-viewer-pane.js';
import { traceViewerCheck } from './docker-viewer-diagnostic.js';
import { dockerPlanSourceRetirementMatches, requireDockerPlanSourceRetirement } from './docker-plan-source-retirement.js';
import {DockerEmployeeProviderLaunch} from './docker-employee-provider-launch.js';
import type { DockerEmployeeBinding } from './docker-employee-continuation-data.js';
import { getStore, type StateStore } from './state-store.js';
import { ProviderLaunchPublication, type DirectPtyExecution, type ProviderLaunchExecution, type ProviderLaunchTransport } from './provider-launch-publication.js';
import { nativeResumeThread } from './reboot-restore.js';
import { captureLaunchProtocolAdmission } from './initial-launch-admission.js';
import {EmployeeRecoveryAttempt} from './employee-recovery-attempt.js';
import { legacySubscriptionThreadKey, legacyThreadBinding } from './legacy-thread-binding.js';
import {inputObjectIdentity, issueInputAdmission, TerminalInputUnconfirmedError, TerminalPaneRefusedError} from './terminal-input-outcome.js';
import type { ProviderHookReport } from './provider-hook-report.js';
import {acceptProviderReport, issueSessionProviderLease, type SessionProviderLease} from './session-provider-lease.js';
import {prepareWorkspaceHooks, workspaceHookPolicy, type WorkspaceHookPreparation, type WorkspaceHookConfiguration} from './workspace-hook-policy.js';
import { prepareWorkspaceSummaryHooks } from './workspace-summary-hooks.js';
import { prepareSelectedClaudeProfile } from './selected-claude-profile.js';
import { managedCodexTrust, managedCodexTrustEligible } from './managed-codex-trust.js';
import { codexHookTrustArgument, reverieCodexHookTrust, reverieCodexHookTrustFromText } from './codex-hook-trust.js';
import type {ResourceWorkerLaunch} from './resource-worker-launch.js';
/**
 * @fileoverview Core PTY session wrapper for Claude CLI interactions.
 *
 * Manages a PTY (pseudo-terminal) process running Claude CLI or OpenCode CLI.
 * Three operation modes:
 * 1. **One-shot** (`runPrompt`): Single prompt → JSON response
 * 2. **Interactive** (`startInteractive`): Persistent interactive session
 * 3. **Shell** (`startShell`): Plain bash shell for debugging
 *
 * Optionally wraps in a tmux session for persistence across disconnects.
 * Tracks tokens, costs, background tasks, and auto-compact/clear.
 *
 * Key exports:
 * - `Session` class — main entity, extends EventEmitter
 * - `ClaudeMessage` interface — parsed JSON messages from Claude output
 * - `SessionEvents` interface — typed event map
 *
 * Key methods: `runPrompt()`, `startInteractive()`, `startShell()`,
 * `writeViaMux()`, `toState()`, `stop()`, `resize()`, `isIdle()`,
 * `setAutoCompact()`, `getTerminalBuffer()`
 *
 * @dependencies native launch renderer (args/env), session-auto-ops (auto-compact/clear),
 *   bash-tool-parser (tool invocation tracking),
 *   native session output (background tasks), mux-interface (tmux abstraction)
 * @consumedby web/server
 * @emits session:terminal, session:idle, session:working, session:completion, session:promptSubmitted, session:exit
 *
 * @module session
 */

import { guardShellKey } from './opencode-input.js';
import { cliInputProtocol } from './cli-input-protocol.js';
import { EventEmitter } from 'node:events';
import { basename, resolve } from 'node:path';
import { isDeepStrictEqual } from 'node:util';
import { execSync } from 'node:child_process';
import { v4 as uuidv4 } from 'uuid';
import * as pty from 'node-pty';
import { WorkerViewerEndpointCustodyError, WorkerViewerProviderLaunchError } from './worker-execution.js';
import {
  SessionState,
  SessionStatus,
  SessionConfig,
  ActiveBashTool,
  NiceConfig,
  ApiErrorCode,
  getErrorMessage,
  type ClaudeMode,
  type SessionMode,
  type OpenCodeConfig,
  type CodexConfig,
  type EffortLevel,
  type CustomModelBookkeeping,
  type CustomModelSelection,
  type GeminiConfig,
  type AntigravityConfig,
  type PiConfig,
  type GrokConfig,
  type HookEventType,
  type DeepSeekConfig,
  type OmpConfig,
  type SessionRemote,
  type SessionDocker,
  type SessionNameSource,
  type SessionWriteOptions,
  type PaneExit,
  type PromptCacheStatus,
} from './types.js';
import { resolveAndClaimOmpSessionId } from './utils/omp-session-resolver.js';
import { claudeProjectsDir } from './utils/claude-transcript.js';
import { locateClaudeTranscript } from './claude-delivery-evidence.js';
import { resumeAlias } from './web/resume-guard.js';
import { probeDockerCliVersion } from './docker-hosts.js';
import type { CapturedMuxEnd, ProviderLaunchOptions, TerminalMultiplexer, MuxSession } from './mux-interface.js';
import { captureMuxPaneIdentity, captureMuxPanePlacement, muxNameForSession, MuxMutationRefusedError, REMOTE_SSH_SESSIONS_RETIRED } from './mux-interface.js';
import type { BackgroundTask, BackgroundTaskStats } from './types/tools.js';
import {
  nativeScreenOptions,
  screenShape,
  SCREEN_KEY_CONFIRM,
  type StartupScreenStatus,
} from './session-first-run-screens.js';
import { crossAccountResumeFor } from './cross-account-resume-policy.js';
import {
  ANSI_ESCAPE_PATTERN_FULL,
  SPINNER_PATTERN,
  getClaudeCliVersion,
  getClaudeBinaryPath,
  spawnPtyWithHelperRepair,
  resolveLocalShell,
} from './utils/index.js';
import {
  MAX_TERMINAL_BUFFER_SIZE,
  TRIM_TERMINAL_TO as TERMINAL_BUFFER_TRIM_SIZE,
  MAX_TEXT_OUTPUT_SIZE,
  TRIM_TEXT_TO as TEXT_OUTPUT_TRIM_SIZE,
  MAX_MESSAGES,
} from './config/buffer-limits.js';
import { DEFAULT_TMUX_HISTORY_LIMIT } from './config/terminal-history.js';
import { EXEC_TIMEOUT_MS } from './config/exec-timeout.js';
import { getCli } from './config/cli-registry/registry.js';
import { shippedCli } from './config/cli-registry/stock.js';
import { getDataDir } from './config/instance.js';
import type { BoxedRecoveryOffer } from './boxed-recovery-adoption.js';
import { accountReplacementProfile } from './utils/account-replacement-profile.js';
import { resolvedStockProtocol } from './utils/resolved-stock-protocol.js';
import { composerGlyphVerified, composerIsEmpty, promptStillInComposer, type SubmitOutcome, SubmitVerifier } from './session-submit-verifier.js';
import { withWriteGate } from './submit-settle.js';
import { resolveSessionCliVersion } from './utils/cli-resolver.js';
import {
  directPtyEnvironmentWire,
  muxAttachEnvironment,
} from './config/cli-registry/startup.js';
import { parseTerminalAttachmentRequests } from './attachment-magic.js';
import type { SessionAttachmentHistoryItem, DisplayModel } from './types/session.js';
import { resolveConfigModel } from './model-config-resolvers.js';
import { legacyConfigForMode } from './session-cli-registry-bridge.js';
import { checkFullAccessFlags, fullAccessByDefault, withFullAccessDefault, type FullAccessCheck } from './full-access-default.js';
import { canUsernameRunPrivilegedCommands } from './user-store.js';
import type { PaneLiveness } from './signal-target.js';
import {
  providerScreenEvidence,
  type ProviderHoldClaim,
  type ProviderHoldReconciliation,
  type ProviderPresenceSource,
} from './provider-hold-reconcile.js';
import { getLifecycleLog } from './session-lifecycle-log.js';
import { ownerStopPending } from './owner-stop-journal.js';
import { runtimeSwitches, type PromptLaunch } from './session-restart-policy.js';
import { launchModelFor, type ReportedModelSource } from './session-display-model.js';

export type { BackgroundTask } from './types/tools.js';
export type { ActiveBashTool } from './types.js';

export type WakeTerminalRead = () => PaneEndResult;
export type ResizeViewportType = 'mobile' | 'tablet' | 'desktop';

// ============================================================================
// Timing Constants
// ============================================================================

/** Delay before declaring session idle after last output (2 seconds) */

// Note: Auto-compact/clear timing constants moved to session-auto-ops.ts

/** Time to join node-pty's exit callback after the native stop wait. */

/** First look for office lines left unsent in an idle composer, and the longest wait between looks (_sweepOfficeText). */

// Conversations kept in a pane's chain. A pane that /clears repeatedly would
// otherwise grow state.json without bound; 32 covers any real session's history
// and the oldest entries are the ones whose transcripts Claude Code has pruned.

/**
 * True for external-CLI run modes (non-Claude) that use their own TUI and output format:
 * no Claude transcript, no hooks, no Claude-format token/BashTool parsing.
 *
 * ⚠️ Reads its OWN capability flag rather than being derived from `hooks` or `kind`, and
 * that independence is load-bearing. `shell` has no hooks but is NOT external, so a
 * predicate derived from hooks would sweep it in here; `deepseek` HAS hooks but IS
 * external. Deriving one of these three predicates from another has already shipped a bug
 * (see CliCapabilities' own doc comment), which is why they are three separate fields.
 *
 * An UNREGISTERED mode is treated as external — the conservative answer, since it disables
 * Claude-specific parsing rather than pointing it at output that was never Claude's.
 */
export function isExternalCliMode(mode: SessionMode): boolean {
  return getCli(mode)?.capabilities.external ?? true;
}

/**
 * Does this CLI take the top-level session `model` (claude's per-session `--model`)?
 *
 * Read off the registry's model-source capability: only a `claude-settings-file` CLI
 * (claude) launches on that field. Every other CLI takes its model in its own config object
 * (`codexConfig.model` and so on), so for them the field is inert, and cron hands the
 * app-wide default (always a Claude id) to any CLI that has a model at all. `toState()`
 * publishes and persists the field only where this holds, so a codex cron session never
 * reports a Claude model it did not run on, and `POST /api/sessions` refuses a `model` for
 * any CLI where it does not.
 */
/** The newest new or shortened context of a session's agent (`Session.contextReset`). */
export type SessionContextReset = NativeSessionContextReset;

export function cliTakesSessionModel(mode: SessionMode): boolean {
  return getCli(mode)?.capabilities.model.source === 'claude-settings-file';
}

/** Display name for a run mode. Falls back to the raw id for an unregistered one. */
function getModeLabel(mode: SessionMode): string {
  return getCli(mode)?.label ?? mode;
}

/**
 * Does this CLI's launch spec gate anything on its own version?
 *
 * Only such a CLI needs its version probed at session start — probing one with no gates
 * would spawn a `--version` subprocess whose answer nothing reads. Today that is claude
 * (the `--name` flag, gated at 2.1.224), which is why the probe used to be written as
 * `mode === 'claude'`.
 */
function cliNeedsVersionProbe(mode: SessionMode): boolean {
  return Object.keys(getCli(mode)?.capabilities.gates ?? {}).length > 0;
}

/**
 * Does this CLI ask for `COLORTERM=truecolor`?
 *
 * Read off the same `env.exports` list the Rust startup renderer emits into the tmux
 * session, so the attach client and the pane cannot disagree about colour depth. These
 * used to be two hand-maintained lists of mode names in two files that had to be edited
 * together, with a comment in each asking the next person to remember.
 */
function cliExportsTruecolor(mode: SessionMode): boolean {
  return (getCli(mode)?.env.exports ?? []).some((entry) => entry.name === 'COLORTERM' && entry.value === 'truecolor');
}

/** Whether the live stream suppresses alternate-screen, mouse, and scrollback controls. */
export function isAltScreenStripMode(mode: SessionMode): boolean {
  return nativeOffice().officeTerminalControlPolicy(getCli(mode)?.capabilities.altScreen, false) === 'full';
}

/** Whether the live stream suppresses only alternate-screen toggles. */
export function isMuxAltScreenOnlyStripMode(mode: SessionMode, useMux: boolean): boolean {
  return nativeOffice().officeTerminalControlPolicy(getCli(mode)?.capabilities.altScreen, useMux) === 'alternate-screen';
}

/** Whether the live stream suppresses alternate-screen and mouse toggles. */
export function isMuxMouseStripMode(mode: SessionMode, useMux: boolean): boolean {
  return nativeOffice().officeTerminalControlPolicy(getCli(mode)?.capabilities.altScreen, useMux) === 'alternate-screen-and-mouse';
}


/** PTY fallback geometry when tmux can't be queried (matches pre-#80 hardcoded values). */
const DEFAULT_PTY_SIZE = { cols: 120, rows: 40 };
const IS_TEST_MODE = !!process.env.VITEST;
/**
 * Echo transport for the test-mode PTY attach. Raw mode disables the tty line
 * discipline, so each input byte flows back exactly once and immediately; without
 * it, tty echo doubles every line and canonical buffering holds bytes until Enter.
 */
const TEST_PTY_SCRIPT = 'if (process.stdin.isTTY) process.stdin.setRawMode(true); process.stdin.pipe(process.stdout);';
export function resolveMuxAttachCwd(workingDir: string, remote?: SessionRemote, docker?: SessionDocker): string {
  // Remote and docker sessions run the CLI elsewhere (ssh / docker exec); the LOCAL
  // wrapper pane never needs the workspace as its cwd, so launch it in /tmp.
  return remote || docker ? '/tmp' : workingDir;
}

/**
 * Represents a JSON message from Claude CLI's stream-json output format.
 * Messages are newline-delimited JSON objects parsed from PTY output.
 */
export interface ClaudeMessage {
  /** Message type indicating the role or purpose */
  type: 'system' | 'assistant' | 'user' | 'result';
  /** Optional subtype for further classification */
  subtype?: string;
  /** Claude's internal session identifier */
  session_id?: string;
  /** Message content with optional token usage */
  message?: {
    content: Array<{ type: string; text?: string }>;
    usage?: {
      input_tokens: number;
      output_tokens: number;
    };
  };
  /** Final result text (on result messages) */
  result?: string;
  /** Whether this message represents an error */
  is_error?: boolean;
  /** Total cost in USD (on result messages) */
  total_cost_usd?: number;
  /** Total duration in milliseconds (on result messages) */
  duration_ms?: number;
}

type PaneScreenFrame = string | null | undefined;

/** Rust retains this guard without keeping the session alive on its own. */
function weakPaneScreenGuard(current: () => boolean): () => boolean {
  const ref = new WeakRef(current);
  return () => ref.deref()?.() === true;
}

function runtimeThreadEntries(saved?: Record<string, string>): NativeRuntimeThread[] {
  return Object.entries(saved ?? {}).flatMap<NativeRuntimeThread>(([key, thread]) => {
    if (typeof thread === 'string') return [{ key, thread }];
    const legacyJson = JSON.stringify(thread);
    return legacyJson === undefined ? [] : [{ key, legacyJson }];
  });
}

/**
 * Event signatures emitted by the Session class.
 * Subscribe using `session.on('eventName', handler)`.
 */

/**
 * Core session class that wraps a PTY process running Claude CLI or a shell.
 *
 * @example
 * ```typescript
 * // Create and start an interactive Claude session
 * const session = new Session({
 *   workingDir: '/path/to/project',
 *   mux: muxManager,
 *   useMux: true
 * });
 * await session.startInteractive();
 *
 * // Listen for events
 * session.on('terminal', (data) => console.log(data));
 * session.on('message', (msg) => console.log('Claude:', msg));
 *
 * // Send input
 * session.write('Hello Claude!\r');
 *
 * // Stop when done
 * await session.stop();
 * ```
 *
 * @fires Session#terminal - Raw terminal output
 * @fires Session#message - Parsed Claude JSON message
 * @fires Session#completion - One-shot prompt completed
 * @fires Session#exit - Process exited
 * @fires Session#autoClear - Token threshold reached, clearing context
 * @fires Session#autoCompact - Token threshold reached, compacting context
 */
/** Why a pane was not replaced: an owner stop of this agent is not settled yet. */
const OWNER_STOP_HELD = 'An unsettled owner stop holds this expert; its pane is not replaced until the laptop settles the stop';

const launchRefusals: Record<NativeSessionStartRefusal, string> = {
  'boxed-mux-required': 'Boxed Docker provider requires its original multiplexer',
  'local-mux-required': 'Resource replacement requires the normal local native worker multiplexer',
  closing: 'Session is being closed',
  'owner-stop-held': OWNER_STOP_HELD,
  'respawn-blocked': 'Respawn blocked: interactive PTY exited non-zero too many times in a short window (circuit breaker tripped). Restart the session to clear it.',
  running: 'Session already has a running process',
  changed: 'Session launch authorization changed',
};

function workspaceLaunchResult<T extends object | boolean>(value: T | NativeSessionStartRefusal): T {
  if (typeof value === 'string') throw new Error(launchRefusals[value]);
  return value;
}

/** Denial only: a retained native publication is not an in-place restart permit. */
export class NativeProviderRetirementRequiredError extends Error {
  readonly reason = 'native-provider-retirement-required';
  readonly statusCode = 409;
  readonly body;
  constructor() {
    super('The original native provider has not been retired; in-place restart is unavailable. The session configuration is unchanged.');
    this.name = 'NativeProviderRetirementRequiredError';
    this.body = Object.freeze({success: false as const, errorCode: ApiErrorCode.CONFLICT, error: this.message, reason: this.reason});
  }
}

/** A dispatched provider command may have run; no caller may replay it as a rollback. */
export class ProviderDispatchUnconfirmedError extends Error {
  constructor(cause?: unknown) {
    super('Provider launch outcome is unconfirmed. Input is held. Do not replay it. The office releases the hold by itself once the terminal shows the running agent; otherwise the verified owner settles it with POST /api/sessions/:id/provider-hold ({"observation":"running"} or {"observation":"not-running"}). A new launch stays fenced until the employee is recovered.', {cause});
    this.name = 'ProviderDispatchUnconfirmedError';
  }
}

interface HookProviderDispatch {
  publication?: ProviderLaunchPublication;
  envOverrides: Record<string, string>;
  onDispatch(): void;
  adoptCreatedMuxSession(subject: MuxSession, plan: NativeMuxStartup): void;
  prepareDirectMuxDelivery(): () => void;
  staged(): boolean;
  attempted(): boolean;
  providerAttempted(): boolean;
  current(): boolean;
  confirmPane(stillCurrent: () => boolean, returnedPid?: number): Promise<void>;
  settle(success: boolean): boolean;
  startup?: {
    reserve(): NativeWorkspaceCompletion;
    observe(): Promise<void>;
    authorize(turn: NativeWorkspaceCompletionTurn): NativeWorkspaceStartStep;
    abort(): NativeWorkspaceStartFailure;
  };
}

/** Only the launch that completed preparation may add these arguments. */
interface LaunchTrust {
  readonly codexTrustWorkspace: string;
  readonly codexHookTrust?: string;
}

interface PreparedProvider {
  readonly trust?: LaunchTrust;
}

interface PreparedDirectPty {
  readonly dispatch: HookProviderDispatch;
  readonly execution: DirectPtyExecution;
  requireVacant(): void;
}

type MuxStartupResult = { kind: 'direct' } | { kind: 'observe'; client: SessionClient } | {
  kind: 'attached';
  client: SessionClient;
  isRestored: boolean;
  respawnedResumeId?: string;
  respawnedDeadPane: boolean;
};

interface MuxStartupRespawn {
  resumeId?: string;
  registration?: () => boolean;
}

interface HookStartAttempt {
  lease: NativeWorkspaceStart;
  beforeDispatch?: () => boolean;
  onRespawn?: (current: () => boolean) => void;
  operation?: HookProviderDispatch;
}

type SessionClient = pty.IPty | DirectConsolePty | FrontAttachment;

interface CandidateStop {
  transportCurrent: () => boolean;
  record: MuxSession | undefined;
}

interface StopBinding {
  plan: NativeSessionStop;
  mux: TerminalMultiplexer | null;
  slot: MuxSession | null;
  pty: SessionClient | null;
  admitted?: () => boolean;
}

// An empty slot selected before the first await has no command to send.
type SelectedMuxEnd = CapturedMuxEnd | { current(): boolean; end: null };

type SessionStopOptions = StopBinding & (
  | { expected: CandidateStop; endMux?: never }
  | { expected?: never; endMux?: SelectedMuxEnd }
);

function attachedDisplayPolicy(mode: SessionMode): AttachmentPolicy {
  const policy = nativeOffice().officeTerminalControlPolicy(getCli(mode)?.capabilities.altScreen, true);
  return policy === 'preserve' ? 'alternate-screen' : policy;
}
/** A Docker viewer repair that attached a website client the owner has not yet confirmed. */
type DockerViewerRepair = { client: SessionClient; pane: MuxSession; outer?: DockerViewerPane; descriptor: DockerEmployeeProviderView['descriptor'] };

const legacyProviderFields = [
  'openCodeConfig', 'codexConfig', 'geminiConfig', 'antigravityConfig',
  'piConfig', 'grokConfig', 'deepSeekConfig', 'ompConfig',
] as const satisfies readonly (keyof SessionState)[];
type LegacyProviderField = (typeof legacyProviderFields)[number];
const fullAccessFields: ReadonlySet<string> = new Set<LegacyProviderField>([
  'codexConfig', 'antigravityConfig', 'piConfig', 'grokConfig', 'openCodeConfig', 'deepSeekConfig',
]);

export class Session extends EventEmitter {
  readonly #identity: NativeSessionIdentity;
  get id(): string { return this.#identity.id; }
  get workingDir(): string { return this.#identity.workingDir; }
  get createdAt(): number { return this.#identity.createdAt; }
  readonly #runtime: NativeSessionRuntime;

  private readonly tab: NativeSessionTab;
  /**
   * Reconstructs the composer draft from USER keystrokes so the first real
   * prompt can name the tab. Fed only when a write says `fromUser`, and never
   * for a CLI whose Enter runs a command rather than submitting a prompt
   * (`startMode: 'shell'`), so a shell tab is not renamed after every `ls`.
   */
  private readonly _submittedPromptTracker: SubmittedPromptTracker;
  // Only the native terminal retains the current slot. Scope the handle map
  // to this session so a client listener cannot keep its own session alive.
  readonly #clients = new WeakMap<object, SessionClient>();

  private get ptyProcess(): SessionClient | null {
    const key = this.terminalState.clientSlot;
    return key ? this.#clients.get(key) ?? null : null;
  }

  private set ptyProcess(client: SessionClient | null) {
    const key = this.terminalState.clientSlot;
    if (key ? this.#clients.get(key) === client : !client) return;
    this._endClaudeStartup();
    if (client) this.#clients.set(this.terminalState.stageClient(), client);
    else if (key) this.terminalState.clearClient(key);
  }
  readonly #consolePtys = new WeakMap<pty.IPty, NativeConsolePty>();
  #dockerPlanLocalClient?: DockerPlanLocalClient | FrontDockerPlanLocalClient;

  private readonly _terminalBuffer = terminalRecording(
    MAX_TERMINAL_BUFFER_SIZE, TERMINAL_BUFFER_TRIM_SIZE,
  );
  private readonly _textOutput = terminalRecording(
    MAX_TEXT_OUTPUT_SIZE, TEXT_OUTPUT_TRIM_SIZE,
  );
  readonly #clock: NativeSessionClock;
  get lastOutputAt(): number | undefined { return this.#clock.outputAt ?? undefined; }
  readonly #conversation: NativeSessionConversation;
  readonly #usage = new (nativeOffice().OfficeSessionUsage)();
  private readonly _sessionOutput = new (nativeOffice().OfficeSessionOutput)(MAX_MESSAGES);
  private readonly _paneActivity: NativePaneActivity;
  private readonly _activityStreak: ActivityStreak;
  private readonly _paneDialogWatch: DialogWatch;
  /** Last `prompt_cache` report from the statusline exporter; null until Claude sends one. */
  private _paneRules?: {
    cli: ReturnType<typeof getCli>;
    rules: InstanceType<ReturnType<typeof nativeOffice>['OfficePaneRules']>;
  };
  /** Console callbacks for the native composer verification. */
  private _submitVerifier: SubmitVerifier | null = null;

  /** Native recovery for a Codex turn that ended at model capacity. */
  readonly #capacityRetry: NativeCapacityRetry | null;

  // Claude Code CLI info (parsed from terminal startup)

  // Timer tracking for cleanup (prevents memory leaks)
  private _cancelClaudeStartup?: () => void;

  // The native binding owns the current key. Keep the manager and its
  // selected record together, without rooting their event listeners.
  readonly #muxHandles = new WeakMap<object, { mux: TerminalMultiplexer | null; pane: MuxSession | null }>();
  private get _mux(): TerminalMultiplexer | null {
    const key = this.terminalState.muxSlot;
    return key ? this.#muxHandles.get(key)?.mux ?? null : null;
  }
  private set _mux(mux: TerminalMultiplexer | null) {
    if (mux !== this._mux) this.#bindMux(mux, this._muxSession);
  }
  private get _muxSession(): MuxSession | null {
    const key = this.terminalState.muxSlot;
    return key ? this.#muxHandles.get(key)?.pane ?? null : null;
  }
  private set _muxSession(pane: MuxSession | null) {
    if (pane !== this._muxSession) this.#bindMux(this._mux, pane);
  }
  #bindMux(mux: TerminalMultiplexer | null, pane: MuxSession | null, creation?: NativeMuxStartup): void {
    const key = this.terminalState.replaceMuxSlot(this.terminalState.muxSlot, creation);
    this.#muxHandles.set(key, { mux, pane });
  }
  private readonly terminalState: NativeSessionTerminal;

  // Ephemeral env overrides (e.g., CLAUDE_CODE_EXPERIMENTAL_AGENT_TEAMS). Exported by tmux
  // at spawn, preserved across respawns via persisted state. Not written to .claude/settings.local.json.
  readonly #environment = new (nativeOffice().OfficeSessionEnvironment)();
  #initialLaunchProtocol?: () => boolean;
  // Preserve the original thrown cause for callers. Only the terminal identifies a hold.
  #providerDispatchUncertainty?: ProviderDispatchUnconfirmedError;
  private _replaceProviderHold(error: ProviderDispatchUnconfirmedError, kind: 'loaded-intent' | 'intrinsic'): void {
    this.terminalState.replaceProviderHold(kind);
    this.#providerDispatchUncertainty = error;
  }
  retainEmployeeRecovery(attempt: EmployeeRecoveryAttempt): void {
    if (!EmployeeRecoveryAttempt.prototype.retainSessionRecovery.call(attempt, this, this.terminalState))
      throw Error('An original employee recovery already owns this Session');
  }
  releaseUnissuedEmployeeRecovery(attempt: EmployeeRecoveryAttempt): void {
    if (!EmployeeRecoveryAttempt.prototype.releaseRefusedSessionRecovery.call(attempt, this, this.terminalState))
      throw Error('Original employee recovery owner changed');
  }
  readonly #stoppedRetirementEvidence = new WeakMap<
    EmployeeRecoveryAttempt,
    {
      launch: NativeLaunchRetention;
      start: NativeWorkspaceStart | undefined;
      stoppedPublication?: NativeStoppedHookPublication;
    }
  >();
  captureStoppedEmployeeRetirement(attempt: EmployeeRecoveryAttempt): void {
    EmployeeRecoveryAttempt.prototype.assertSession.call(attempt, this);
    const root = EmployeeRecoveryAttempt.prototype.stoppedMetadataOwner.call(attempt);
    if (!EmployeeRecoveryAttempt.prototype.ownsSessionRecovery.call(root, this, this.terminalState))
      throw Error('Original stopped recovery claim changed');
    const previous = this.#stoppedRetirementEvidence.get(root);
    if (previous) {
      if (!previous.launch.current()) throw Error('Original provider retirement changed');
    } else {
      const launch = this.terminalState.captureLaunchRetention();
      const approval = EmployeeRecoveryAttempt.prototype.stoppedApproval.call(attempt),
        last = this.#lastProviderLaunch;
      if (last) {
        const row = ProviderLaunchPublication.prototype.retainedDenial.call(last, this);
        if (row.transport !== 'native-ordinary' || row.attemptId !== approval.originalAttemptId)
          throw Error('The stopped proof does not own the current native launch intent');
      }
      const pending = this.#pendingProviderLaunch;
      if (pending && pending !== last && !this.#providerLaunchStore.unusedProviderIntentRetired(this, pending))
        throw Error('An independent provider preparation remains unresolved');
      if (!launch.current()) throw Error('Original provider retirement changed');
      this.#stoppedRetirementEvidence.set(root, {
        launch,
        start: this.#hookStartAttempt?.lease,
      });
    }
    if (!EmployeeRecoveryAttempt.prototype.stoppedSessionRecovery.call(attempt, this, this.terminalState, 'capture'))
      throw Error('Original stopped recovery claim changed');
    this.#providerLaunchStore.captureStoppedProviderRetirement(this, attempt);
  }
  retainedStoppedProviderPublication(
    attempt: EmployeeRecoveryAttempt,
    store: StateStore
  ): ProviderLaunchPublication | undefined {
    EmployeeRecoveryAttempt.prototype.assertSession.call(attempt, this);
    const root = EmployeeRecoveryAttempt.prototype.stoppedMetadataOwner.call(attempt),
      plan = this.#stoppedRetirementEvidence.get(root);
    if (
      store !== this.#providerLaunchStore ||
      !EmployeeRecoveryAttempt.prototype.stoppedSessionRecovery.call(attempt, this, this.terminalState, 'current') ||
      !plan ||
      !plan.launch.current() ||
      !this.#hooks.workspaceStartRetirementCurrent(plan.start)
    )
      throw Error('Original stopped Session changed');
    return this.#lastProviderLaunch;
  }
  stoppedEmployeeSnapshot(attempt: EmployeeRecoveryAttempt): import('./types.js').SessionState {
    this.retainedStoppedProviderPublication(attempt, this.#providerLaunchStore);
    return this.#persistedSnapshot('stopped-employee');
  }
  async retireStoppedEmployeeLaunch(attempt: EmployeeRecoveryAttempt): Promise<void> {
    this.retainedStoppedProviderPublication(attempt, this.#providerLaunchStore);
    await this.#providerLaunchStore.retireStoppedProviderLaunch(this, attempt);
  }
  stoppedEmployeeRetirementKnown(attempt: EmployeeRecoveryAttempt): boolean {
    this.retainedStoppedProviderPublication(attempt, this.#providerLaunchStore);
    return this.#providerLaunchStore.stoppedProviderRetirementKnown(this, attempt);
  }
  invalidateStoppedEmployeeEpoch(attempt: EmployeeRecoveryAttempt): void {
    EmployeeRecoveryAttempt.prototype.assertCurrent.call(attempt);
    if (!this.stoppedEmployeeRetirementKnown(attempt))
      throw Error('Original stopped main publication is not acknowledged');
    const root = EmployeeRecoveryAttempt.prototype.stoppedMetadataOwner.call(attempt),
      plan = this.#stoppedRetirementEvidence.get(root)!;
    const stopped = this.#hooks.fenceStoppedPublication();
    plan.stoppedPublication = stopped;
    this._noticeWorkspaceHookFence();
    // Listener code is allowed to run, but cannot turn a changed owner/epoch
    // into a completion acknowledgement or a revived old input lease.
    this.retainedStoppedProviderPublication(attempt, this.#providerLaunchStore);
    EmployeeRecoveryAttempt.prototype.assertCurrent.call(attempt);
    if (!this.#hooks.stoppedPublicationCurrent(stopped) ||
      !EmployeeRecoveryAttempt.prototype.stoppedSessionRecovery.call(attempt, this, this.terminalState, 'fence'))
      throw Error('Stopped lifecycle epoch changed');
  }
  releaseStoppedEmployeeRecovery(
    attempt: EmployeeRecoveryAttempt,
    company: import('./company-service.js').CompanyService
  ): void {
    EmployeeRecoveryAttempt.prototype.assertCurrent.call(attempt);
    const root = EmployeeRecoveryAttempt.prototype.stoppedMetadataOwner.call(attempt),
      plan = this.#stoppedRetirementEvidence.get(root);
    if (
      !plan?.stoppedPublication ||
      !EmployeeRecoveryAttempt.prototype.completedStoppedFor.call(attempt, company) ||
      !this.stoppedEmployeeRetirementKnown(attempt) ||
      !this.#hooks.stoppedPublicationCurrent(plan.stoppedPublication) ||
      !EmployeeRecoveryAttempt.prototype.stoppedSessionRecovery.call(attempt, this, this.terminalState, 'can-release')
    )
      throw Error('Original stopped acknowledgement is unavailable');
    if (plan.start) {
      if (!this.#hooks.retireWorkspaceStart(plan.start)) throw Error('Original stopped acknowledgement is unavailable');
      if (this.#hookStartAttempt?.lease === plan.start) this.#hookStartAttempt = undefined;
    }
    if (!EmployeeRecoveryAttempt.prototype.stoppedSessionRecovery.call(attempt, this, this.terminalState, 'release'))
      throw Error('Original stopped acknowledgement is unavailable');
    this.#providerDispatchUncertainty = undefined;
  }
  stoppedEmployeeRecoveryReleased(attempt: EmployeeRecoveryAttempt): boolean {
    return EmployeeRecoveryAttempt.prototype.stoppedSessionRecovery.call(attempt, this, this.terminalState, 'released');
  }
  readonly #providerLaunchStore: StateStore;
  // Rust selects the launch. Keep only the corresponding console callbacks reachable.
  readonly #launchProjections = new Map<number, ProviderLaunchPublication>();
  #launchProjection(key: number | null | undefined): ProviderLaunchPublication | undefined {
    if (key == null) return undefined;
    const publication = this.#launchProjections.get(key);
    if (!publication) throw new Error('Original provider launch projection is unavailable');
    return publication;
  }
  get #lastProviderLaunch() {
    return this.#launchProjection(this.terminalState.issuedProviderLaunch);
  }
  get #pendingProviderLaunch() {
    return this.#launchProjection(this.terminalState.pendingProviderLaunch);
  }
  #pruneLaunchProjections(): void {
    const { pendingProviderLaunch, issuedProviderLaunch } = this.terminalState;
    for (const key of this.#launchProjections.keys())
      if (key !== pendingProviderLaunch && key !== issuedProviderLaunch) this.#launchProjections.delete(key);
  }
  #dockerContinuationView?: DockerEmployeeProviderView;
  #dockerViewerRepair?: DockerViewerRepair;

  static retainProviderLaunchPublication(subject: Session, store: StateStore, publication: ProviderLaunchPublication): void {
    if (!Session.usesProviderLaunchStore(subject, store) || !store.ownsProviderLaunchStaging(subject, publication) || !publication.owns(subject))
      throw new Error('Original Session publication custody required');
    const pending = subject.#pendingProviderLaunch;
    const unresolved = !!pending && store.ownsProviderLaunchDenial(subject, pending) && !pending.permitsNextLocal(subject);
    const key = ProviderLaunchPublication.retain(subject.terminalState, publication, unresolved);
    if (key == null) return;
    subject.#launchProjections.set(key, publication);
    subject.#pruneLaunchProjections();
  }
  static ownsPendingProviderLaunch(subject: Session, store: StateStore, publication: ProviderLaunchPublication): boolean {
    return Session.usesProviderLaunchStore(subject, store) && subject.#pendingProviderLaunch === publication;
  }
  /** A fresh request can identify an interrupted operation. Only its own lease admits effects. */
  captureEmployeeRecoveryEvidence(origin: 'live' | 'loaded-observe') {
    if (origin === 'loaded-observe' && (this.#pendingProviderLaunch || this.#lastProviderLaunch))
      throw new Error('Loaded observation cannot replace a live provider publication');
    const launch = this.terminalState.captureLaunchRetention();
    const stored = origin === 'live'
      ? this.#providerLaunchStore.captureProviderLaunchRetention(this)
      : this.#providerLaunchStore.captureLoadedProviderLaunchDenial(this);
    return Object.freeze({
      current: () => stored() && launch.current(),
      sameResource: () => stored() && launch.sameResource(this.terminalState),
    });
  }
  captureEmployeeRecoveryRetention(): () => boolean {
    return this.captureEmployeeRecoveryEvidence('live').current;
  }
  /** Read-only selector continuity chooses actual live ownership or loaded denial. */
  captureEmployeeRecoveryReadRetention(): () => boolean {
    return this.#pendingProviderLaunch || this.#lastProviderLaunch
      ? this.captureEmployeeRecoveryRetention() : this.captureEmployeeRecoveryLoadedRetention();
  }
  /** Restart observation only. Never reconstruct private launch ownership from disk. */
  captureEmployeeRecoveryLoadedRetention(): () => boolean {
    return this.captureEmployeeRecoveryEvidence('loaded-observe').current;
  }
  employeeRecoveryIntentSelector(): string | null {
    return (
      this.#providerLaunchStore.providerLaunchDenialSelector(this)?.attemptId ??
      this.#lastProviderLaunch?.retainedDenial(this).attemptId ??
      null
    );
  }
  /** A known retained native launch cannot be retargeted to another endpoint.
   * No retained native endpoint means no comparison proof, never native custody. */
  employeeRecoveryEndpointCompatible(configuredSocket: string | undefined): boolean {
    const original = this.#lastProviderLaunch;
    if (!original || original.retainedDenial(this).transport !== 'native-ordinary') return true;
    return original.matchesRetainedNativeEndpoint(this, configuredSocket);
  }
  /** Sanitized selector DATA, never native prefix acceptance/readiness or an effect permit. */
  employeeRecoverySelectors(): Pick<
    import('./employee-recovery-operation.js').EmployeeRecoverySelection,
    'provider' | 'unusedIntent'
  > & { nativeTarget: boolean } {
    const last = this.#lastProviderLaunch?.retainedDenial(this),
      pending = this.#pendingProviderLaunch;
    const retired = pending && this.#providerLaunchStore.unusedProviderIntentRetired(this, pending);
    const saved = this.#providerLaunchStore.providerLaunchDenialSelector(this);
    return Object.freeze({
      provider: Object.freeze({
        source:
          last?.transport === 'native-ordinary'
            ? 'retained-native-dispatch'
            : saved?.transport === 'native-ordinary'
              ? 'saved-native-denial'
              : 'unavailable',
        originalAttemptId:
          last?.transport === 'native-ordinary'
            ? last.attemptId
            : saved?.transport === 'native-ordinary'
              ? saved.attemptId
              : null,
        providerExecution: 'unproved',
      }),
      unusedIntent: pending?.acknowledgedNeverClaimed(this)
        ? 'acknowledged-never-claimed'
        : pending && pending !== this.#lastProviderLaunch && pending.fenced && !retired
          ? 'unconfirmed'
          : 'none',
      nativeTarget:
        this._workerBacked &&
        !this._remote &&
        !this._docker &&
        !this.#identity.workerAttachOnly &&
        (!last || last.transport === 'native-ordinary' || last.transport === 'protected-resource'),
    });
  }
  assertUnusedProviderRetirement(attempt: EmployeeRecoveryAttempt, store: StateStore,
    pending: ProviderLaunchPublication, last?: ProviderLaunchPublication): void {
    if (store !== this.#providerLaunchStore || pending !== this.#pendingProviderLaunch || last !== this.#lastProviderLaunch)
      throw new Error('Original provider retirement custody changed');
    EmployeeRecoveryAttempt.prototype.assertUnusedLaunchRetirement.call(attempt,this);
  }
  async retireUnusedEmployeeLaunch(attempt: EmployeeRecoveryAttempt): Promise<boolean> {
    EmployeeRecoveryAttempt.prototype.assertUnusedLaunchRetirement.call(attempt,this);
    const pending = this.#pendingProviderLaunch;
    if (!pending?.acknowledgedNeverClaimed(this)) return false;
    await this.#providerLaunchStore.retireUnusedProviderLaunch(this,attempt,pending,this.#lastProviderLaunch);
    return true;
  }
  /** Deny-only brand/store join; property getters and prototype shape cannot supply custody. */
  static usesProviderLaunchStore(subject: unknown, store: StateStore): subject is Session {
    return typeof subject === 'object' && subject !== null && #providerLaunchStore in subject &&
      subject.#providerLaunchStore === store;
  }
  #terminalInputDiagnostic?: TerminalInputUnconfirmedError;
  get terminalInputHeld(): boolean {return this.terminalState.unconfirmedInputHeld;}
  /** Deny-only evidence of a possibly issued input; neither health nor a new client clears it. */
  holdUnconfirmedInput(cause?: unknown): TerminalInputUnconfirmedError {
    const held = this.terminalState.holdUnconfirmedInput();
    const error = this.#terminalInputDiagnostic ??= held && cause instanceof TerminalInputUnconfirmedError
      ? cause : new TerminalInputUnconfirmedError(held ? cause : undefined);
    if (held) {
      this._cancelSubmitVerification();
      this.emit('needsRefresh');
    }
    return error;
  }
  #unconfirmedInputError(): TerminalInputUnconfirmedError | undefined {
    if (!this.terminalInputHeld) return undefined;
    return this.#terminalInputDiagnostic ??= new TerminalInputUnconfirmedError();
  }
  get providerDispatchHeld(): boolean {return this.providerDispatchHoldKind !== undefined;}
  /** Input to a freshly verified existing provider is separate from a new-provider dispatch. */
  get providerDispatchHoldKind(): 'loaded-intent' | 'intrinsic' | undefined { return this.terminalState.providerHoldKind ?? undefined; }
  get providerInputHeld(): boolean { return this.providerDispatchHeld && !this._existingProviderObservationAdmitted(); }
  private _providerPresenceIdentity(): NativeInputIdentity | undefined {
    return !this._isStopped && this.terminalState.hasProviderPresence ? this.inputIdentity() : undefined;
  }
  get providerPresence(): ProviderPresenceSource | undefined {
    return this.terminalState.providerPresence(this._providerPresenceIdentity()) ?? undefined;
  }
  /** The last reconciliation of the CURRENT denial: what an input refusal reports. */
  get providerHoldLastReconciliation(): ProviderHoldReconciliation | undefined {
    return this.terminalState.lastProviderCheck ?? undefined;
  }
  pollProviderHold(now: number): { first: boolean; result: Promise<ProviderHoldReconciliation> } | undefined {
    const first = this.terminalState.takeProviderRecheck(now, this.providerInputHeld);
    if (first == null) return undefined;
    return { first, result: this.reconcileProviderHold() };
  }
  /**
   * Settle whether input may flow while a launch denial stands, from this session's own pane (provider-hold-reconcile.ts).
   * `auto` reads the pane; `running` / `not-running` are the verified owner's reading of the terminal (the caller
   * authenticates). Nothing is typed, replayed, launched or retired here.
   */
  async reconcileProviderHold(claim: ProviderHoldClaim = 'auto'): Promise<ProviderHoldReconciliation> {
    const inspect = claim !== 'not-running' && this.providerDispatchHeld;
    const pane = inspect ? this._captureMuxPaneObservation(() => !this._closing) : undefined;
    const current = () => pane?.current() ? this.inputIdentity() : undefined;
    const engineView = inspect && this._providerEngineViewCurrent();
    const observation = current();
    if (claim === 'auto') {
      const read = this.terminalState.beginAutomaticProviderCheck(engineView, observation);
      if ('outcome' in read) return read;
      const capture = read.capture;
      if (capture) {
        void this._readProviderCheck(capture, true, pane, current).catch(() => undefined);
      }
      return read.result;
    }
    const check = this.terminalState.beginProviderCheck(claim, engineView, observation);
    return 'outcome' in check ? check : this._readProviderCheck(check, false, pane, current);
  }
  private async _readProviderCheck(
    check: NativeProviderCheck,
    captureScreen: boolean,
    pane: ReturnType<Session['_captureMuxPaneObservation']>,
    current: () => NativeInputIdentity | undefined,
  ): Promise<ProviderHoldReconciliation> {
    try {
      if (!pane) return this.terminalState.finishProviderCheck(check);
      const reading = await pane.mux.observeProviderPane?.(pane.subject, captureScreen).catch(() => undefined);
      const identity = current();
      if (!identity || !reading) return this.terminalState.finishProviderCheck(check, identity);
      const cli = getCli(this.mode)?.capabilities;
      return this.terminalState.finishProviderCheck(check, identity, {
        before: reading.before,
        after: reading.after,
        screen: providerScreenEvidence(reading.screen, {
          composerReadyMark: cli?.composerReadyMark,
          workingLine: cli?.workDetect?.workingLine ? (text) => this._paneRulesForMode().workingLine(text) : undefined,
        }),
      });
    } catch (error) {
      this.terminalState.rejectProviderCheck(check, error);
      throw error;
    }
  }
  private _holdUnconfirmedProvider(
    cause?: unknown,
    publication?: ProviderLaunchPublication
  ): ProviderDispatchUnconfirmedError {
    if (publication?.retiredStoppedFor(this)) return new ProviderDispatchUnconfirmedError(cause);
    const error = this.#providerDispatchUncertainty ?? (cause instanceof ProviderDispatchUnconfirmedError ? cause : new ProviderDispatchUnconfirmedError(cause));
    this._replaceProviderHold(error, 'intrinsic');
    return error;
  }
  /** The policy callback can itself put input on hold. Rust decides after the callback. */
  private _providerEffect(explain: boolean) {
    const initial = this.terminalState.canCheckProviderPolicy && this.initialLaunchAdmitted();
    // Only a diagnostic needs the boxed journal when a local hold already denies the effect.
    return this.terminalState.providerEffect(initial, (initial || explain) && this._boxedRecoveryHeld());
  }
  private _providerEffectsAdmitted(): boolean {
    return this._providerEffect(false) === 'admitted';
  }
  private _assertProviderEffectAdmission(): void {
    switch (this._providerEffect(true)) {
      case 'admitted': return;
      case 'boxed-recovery': throw new Error('Boxed provider recovery holds this session until the provider settles');
      case 'provider': throw this.#providerDispatchUncertainty ?? new ProviderDispatchUnconfirmedError();
      case 'input': throw this.#unconfirmedInputError() ?? new TerminalInputUnconfirmedError();
      case 'employee-recovery': throw new Error('Employee recovery requires original settlement before another provider start');
      case 'initial-launch': throw new Error('Initial launch protocol changed; no new provider was admitted');
      default: throw new Error('Unknown provider admission result');
    }
  }
  /** Read-only denial before owner configuration or restart preparation. This
   * never retires an intent or grants another provider dispatch. */
  assertRestartCliPreflight(): void {
    // Keep the original live dispatch failure, including its cause and identity.
    // Saved history is denial data; it cannot relabel an unconfirmed effect.
    if (this.providerDispatchHoldKind === 'intrinsic') throw this.#providerDispatchUncertainty ?? new ProviderDispatchUnconfirmedError();
    const previous = this.#lastProviderLaunch;
    if (previous && previous.retainedDenial(this).transport === 'native-ordinary' &&
      !previous.retiredStoppedFor(this)) throw new NativeProviderRetirementRequiredError();
    this.#providerLaunchStore.assertProviderRestartPreflight(this);
    this._assertProviderLaunchAdmission();
  }
  /** Deny-only preflight; callers still need current authority and final dispatch admission. */
  assertProviderLaunchAdmission(): void {
    this._assertProviderLaunchAdmission();
  }
  private _assertProviderLaunchAdmission(): void {
    this._assertProviderEffectAdmission();
    if (this.#identity.workerAttachOnly) throw new WorkerViewerProviderLaunchError();
  }
  readonly #hooks: NativeHookAuthority;
  #hookStartAttempt?: HookStartAttempt;

  /** Configuration evidence only; no provider-readiness or hook-emission claim. */
  get workspaceHookConfiguration(): WorkspaceHookConfiguration {
    return this.#hooks.configuration;
  }

  get workspaceHookEpoch(): number {
    return this.#hooks.epoch;
  }

  private get providerHooksObservable(): boolean {
    return !this._isStopped && !this._closing && this._existingProviderObservationAdmitted();
  }

  /** Admission precedes every report effect; an unknown owned start is never a legacy attachment. */
  admitHookReport(value: unknown): HookAdmission {
    return this.#hooks.admit(this.providerHooksObservable, getCli(this.mode)?.capabilities.hooks,
      typeof value === 'string' ? value : undefined);
  }

  acceptHookReport(report: ProviderHookReport, presented: unknown, currentOwner: () => boolean) {
    return acceptProviderReport(this, this.#hooks, report, presented, () => currentOwner() && this.providerHooksObservable);
  }

  admitManagedHookPoll(generation: unknown) {
    return this.#hooks.admitManagedPoll(this.providerHooksObservable, getCli(this.mode)?.capabilities.hooks,
      typeof generation === 'string' ? generation : undefined);
  }

  managedHookPollCurrent(lease: NativeManagedPollLease): boolean {
    return this.#hooks.managedPollCurrent(lease, this.providerHooksObservable, getCli(this.mode)?.capabilities.hooks);
  }

  /** A prompt may authorize input only to the same provider epoch and Session object. */
  captureApprovalProviderLease(currentOwner: () => boolean = () => true): SessionProviderLease | undefined {
    const approval = this.#hooks.captureApproval(this.providerHooksObservable, getCli(this.mode)?.capabilities.hooks);
    if (!approval) return;
    return issueSessionProviderLease(this, () => this.#hooks.approvalCurrent(
      approval, currentOwner() && this.providerHooksObservable, getCli(this.mode)?.capabilities.hooks,
    ), approval);
  }

  private _invalidateWorkspaceHooks(): void {
    this.#hooks.fence();
    this._noticeWorkspaceHookFence();
  }

  private _noticeWorkspaceHookFence(): void {
    if (this.ptyProcess instanceof FrontAttachment) {
      try { this.ptyProcess.fenceInput(); }
      catch (cause) { this.holdUnconfirmedInput(cause); }
    }
    if (this._muxSession) this._mux?.clearLocalProviderHooks?.(this._muxSession);
    this.emit('workspaceHookGenerationChanged');
  }

  private _publishLocalWorkspaceHooks(): void {
    const mux = this._mux, pane = this._muxSession, generation = this.#hooks.generation;
    if (!mux?.publishLocalProviderHooks || !pane || !generation || getCli(this.mode)?.capabilities.hooks !== 'always') return;
    const lease = this.#hooks.capturePublication(false);
    void mux.publishLocalProviderHooks(pane, generation, () => this.#hooks.publicationCurrent(lease,
      !this._closing && !this._isStopped && !this.providerDispatchHeld && this._mux === mux && this._muxSession === pane
      && this.#hooks.generation === generation
    )).catch(() => console.warn('[hooks] Local launch evidence could not be published'));
  }

  private _environmentOverrides(): Record<string, string> | undefined {
    const entries = this.#environment.entries();
    return entries ? Object.fromEntries(entries.map(({ key, value }) => [key, value])) : undefined;
  }

  private _launchEnvOverrides(): Record<string, string> {
    // The reserved value outranks caller overrides and is never stored in them.
    return {...this._environmentOverrides(), REVERIE_HOOK_GENERATION: this.#hooks.generation ?? ''};
  }

  private _hookStartCurrent(): boolean {
    const attempt = this.#hookStartAttempt;
    return !this._isStopped && !this._closing && (!attempt ||
      (this.#hooks.workspaceStartCurrent(attempt.lease, !attempt.operation) &&
        (!attempt.operation || attempt.operation.current())));
  }

  /** Stage private env without revoking a provider that is still working during preparation. */
  private _stageProviderHookDispatch(request: 'prompt' | { start: NativeWorkspaceStart } | { preparation?: WorkspaceHookPreparation },
    authority: () => boolean, eligible: () => boolean = authority): HookProviderDispatch {
    const mode = this.mode;
    const socket = process.env.REVERIE_WORKER_SOCKET;
    const dockerLaunch = this._dockerContinuationLaunch;
    const observed = { dockerLaunch: !!dockerLaunch, workerSocket: socket };
    const start = request !== 'prompt' && 'start' in request ? request.start : undefined;
    const ticket = request === 'prompt' ? this.#hooks.stagePrompt(socket)
      : 'start' in request ? this.#hooks.stage(request.start, observed, this.terminalState)
        : this.#hooks.stagePreparedWorkspace(this.workingDir, request.preparation, observed, this.terminalState);
    if (request === 'prompt') this._noticeWorkspaceHookFence();
    const { transport, workerPaneRequired } = ticket;
    const viewerOnly = transport == null;
    const originalMux = this._mux, originalSubject = this._muxSession;
    let binding = this.terminalState.muxSlot;
    let identity = originalSubject ? this._captureMuxSessionIdentity() : undefined;
    let workerPaneCurrent: (() => boolean) | undefined;
    const contextCurrent = () => authority() && (viewerOnly || this._providerEffectsAdmitted()) && !this._closing && !this._isStopped
      && this.terminalState.muxSlot === binding
      && this.#hooks.current(ticket);
    const current = () => contextCurrent() && (identity ? identity.current() : !originalSubject);
    if (this.#lastProviderLaunch && !this.#lastProviderLaunch.owns(this)) throw new Error('Original launch owner changed');
    const resourceLaunch = this._workerResourceLaunch;
    let recipeCurrent = this._captureProviderLaunchRecipe();
    const directRecipeCurrent = this._captureProviderLaunchRecipe(false);
    const protocolCurrent = captureLaunchProtocolAdmission(mode);
    const configurationCurrent = (recipe = recipeCurrent) => protocolCurrent() && recipe()
      && this._dockerContinuationLaunch === dockerLaunch
      && this._workerResourceLaunch === resourceLaunch && socket === process.env.REVERIE_WORKER_SOCKET;
    const admitEffect = () => {
      if (current() && eligible()) return true;
      ticket.refuse();
      return false;
    };
    const publication = viewerOnly ? undefined : this.#providerLaunchStore.stageProviderLaunch(this, {
      transport, brokerSocket: socket,
      admitWrite: start && this.#hookStartAttempt?.beforeDispatch ? admitEffect : undefined,
      current: () => current() && configurationCurrent(),
      snapshot: () => this.toPersistedState(),
    });
    const hooks = publication?.bindHooks(this.#hooks, ticket);
    const confirmPane = async (stillCurrent: () => boolean, returnedPid?: number) => {
      if (workerPaneRequired)
        workerPaneCurrent = await this._confirmWorkerLaunchPane(ticket, () => current() && stillCurrent(), returnedPid);
    };
    return {
      publication,
      envOverrides: {...this._environmentOverrides(), REVERIE_HOOK_GENERATION: ticket.generation ?? ''},
      onDispatch: () => {
        if (!ticket.staged) throw new Error('Session launch dispatch was already settled');
        if (!admitEffect()) throw new Error('Session launch generation changed');
        const fenced = hooks ? hooks.claim() : this.#hooks.claimDispatch(ticket, false);
        if (publication) this.#pruneLaunchProjections();
        if (fenced) this._noticeWorkspaceHookFence();
        const observed = current();
        const prepared = hooks ? hooks.prepare(observed && configurationCurrent())
          : this.#hooks.prepareDispatch(ticket, observed);
        if (!prepared) throw new Error('Session launch generation changed');
      },
      adoptCreatedMuxSession: (subject, plan) => {
        const refused = () => viewerOnly ? new MuxMutationRefusedError('changed')
          : this._holdUnconfirmedProvider(new Error('The original mux creation result was not confirmed'));
        if (!this.#hooks.canAdopt(ticket) || !contextCurrent() || !configurationCurrent()
          || typeof subject !== 'object' || subject === null || this._muxSession !== originalSubject
          || !originalMux || originalMux.getSession?.(this.id) !== subject
          || subject.sessionId !== this.id || subject.owner !== this.owner || subject.mode !== mode
          || subject.workingDir !== this.workingDir || !isDeepStrictEqual(subject.remote, this._remote)
          || !isDeepStrictEqual(subject.docker, this._docker)) throw refused();
        // Only the result of this dispatched creation may replace the selected
        // row. The row itself supplies no native readiness or execution permit.
        if (this.terminalState.muxSlot !== binding) throw refused();
        this.#bindMux(originalMux, subject, plan);
        binding = this.terminalState.muxSlot;
        identity = this._captureMuxSessionIdentity();
        if (!identity?.current() || !this.#hooks.adopt(ticket)) throw refused();
      },
      attempted: () => ticket.attempted(publication?.fenced === true, false),
      prepareDirectMuxDelivery: () => {
        if (!current() || !configurationCurrent() || !ticket.staged)
          throw new MuxMutationRefusedError('changed');
        const previous = binding;
        let consumed = false;
        return () => {
          if (consumed) throw new MuxMutationRefusedError('changed');
          consumed = true;
          if (binding !== previous || this.terminalState.muxSlot === previous
            || this._mux !== originalMux || this._muxSession || this.ptyProcess
            || this.terminalState.usesMux || !authority() || !configurationCurrent(directRecipeCurrent)
            || !ticket.staged || !this.#hooks.current(ticket))
            throw new MuxMutationRefusedError('changed');
          binding = this.terminalState.muxSlot;
          recipeCurrent = directRecipeCurrent;
          identity = undefined;
        };
      },
      providerAttempted: () => ticket.attempted(publication?.fenced === true, true),
      current,
      staged: () => ticket.staged,
      confirmPane,
      startup: start ? {
        reserve: () => hooks ? hooks.reserveCompletion(start)
          : this.#hooks.reserveWorkspaceCompletion(start, ticket),
        observe: () => confirmPane(() => this.#hooks.workspaceStartCurrent(start, false)),
        authorize: turn => hooks ? hooks.authorizeCompletion(start, turn)
          : this.#hooks.authorizeWorkspaceCompletion(start, ticket, turn),
        abort: () => hooks ? hooks.abortCompletion(start) : this.#hooks.abortWorkspaceCompletion(start, ticket),
      } : undefined,
      settle: (success) => {
        const observed = success && ticket.dispatched && current() && (!workerPaneRequired || workerPaneCurrent?.() === true);
        const providerCurrent = !!hooks && observed && configurationCurrent() && (!start || this.initialLaunchAdmitted());
        const result = hooks
          ? hooks.settle(success, providerCurrent, identity?.subject.pid)
          : this.#hooks.settle(ticket, success, observed);
        if (result.published?.initial) this.#initialLaunchProtocol = undefined;
        if (result.fenced) this._noticeWorkspaceHookFence();
        if (result.published?.localMux) this._publishLocalWorkspaceHooks();
        return result.succeeded;
      },
    };
  }

  private _stageStartHookDispatch(): HookProviderDispatch {
    const attempt = this.#hookStartAttempt;
    if (this.#dockerContinuationView) this._requireDockerContinuationView();
    else this._assertProviderEffectAdmission();
    if (!attempt || !this._hookStartCurrent()) throw new Error('Session launch generation changed');
    if (attempt.operation?.attempted()) throw new Error('A provider dispatch is already unsettled');
    const operation = this._stageProviderHookDispatch({ start: attempt.lease },
      () => this.#hooks.workspaceStartCurrent(attempt.lease, false) && (!this.#dockerContinuationView || this.dockerContinuationViewCurrent),
      attempt.beforeDispatch && (() => attempt.beforeDispatch?.() ?? false));
    attempt.operation = operation;
    return operation;
  }
  private _muxDispatchOptions(dispatch: HookProviderDispatch, onAdmitted?: () => void) {
    const notify = () => {
      dispatch.onDispatch();
      onAdmitted?.();
      if (!this.#dockerContinuationView) this._beginClaudeConversationSelection();
    };
    return {
      providerLaunch: dispatch.publication,
      providerSubject: dispatch.publication ? this : undefined,
      envOverrides: dispatch.envOverrides,
      onProviderDispatch: dispatch.publication ? notify : undefined,
      onViewerDispatch: dispatch.publication ? undefined : notify,
    };
  }
  bindInitialLaunchAdmission(admitted: () => boolean): void {
    if (this.#hooks.initialLaunchBound) throw new Error('Initial launch admission was already bound');
    const original = this.#hooks.capturePublication(false);
    if (!admitted() || !this.#hooks.bindInitialLaunch(original)) throw new Error('Initial launch protocol changed before publication');
    this.#initialLaunchProtocol = admitted;
  }

  initialLaunchAdmitted(): boolean {
    if (!this.#hooks.checkInitialLaunch(true)) return false;
    const protocol = this.#initialLaunchProtocol;
    if (!protocol) return true;
    const current = protocol();
    return this.#hooks.checkInitialLaunch(current);
  }

  private async _withWorkspaceHookStart(
    kind: NativeSessionStartKind, admitted?: () => boolean,
    beforeDispatch?: () => boolean,
    onRespawn?: (current: () => boolean) => void,
  ): Promise<void> {
    if (this._isStopped) throw new Error('Session is stopped');
    if (!this.initialLaunchAdmitted()) throw new Error('Initial launch protocol changed; no new provider was admitted');
    const lease = this.#hooks.beginWorkspaceStart(kind);
    if (!lease) throw new Error('Session launch is already in progress');
    let attempt: HookStartAttempt | undefined;
    try {
      let configuration: WorkspaceHookConfiguration | undefined;
      if (this.#dockerContinuationView) {
        this._requireDockerContinuationView();
        configuration = this.#hooks.configuration === 'opted-out' ? 'opted-out' : 'prepared';
      } else if (this._dockerContinuationLaunch && getCli(this.mode)?.capabilities.hooks === 'always') {
        this._dockerContinuationLaunch.requireFor(this);
        configuration = 'prepared';
      }
      if (configuration !== undefined) this.#hooks.retainWorkspacePreparation();
      const configured = configuration === undefined
        ? this.#hooks.configurePreparedWorkspaceStart(lease, this.workingDir)
        : this.#hooks.configureWorkspaceStart(lease, configuration);
      if (!configured) {
        throw new Error(launchRefusals.changed);
      }
      attempt = { lease, beforeDispatch, onRespawn };
      this.#hookStartAttempt = attempt;
      await this._runWorkspaceLaunch(kind, admitted);
      const step = await this._completeWorkspaceHookStart(attempt);
      if (step === 'stopped') throw new Error('Original provider launch was stopped');
      if (step === 'provider-unconfirmed') throw new ProviderDispatchUnconfirmedError();
      if (step === 'attachment-unconfirmed')
        throw new Error('Terminal attachment outcome is unconfirmed');
      if (step !== 'complete') throw new Error(launchRefusals.changed);
    } catch (error) {
      if (!attempt) throw error;
      const operation = attempt.operation;
      const failure = operation?.startup?.abort() ?? this.#hooks.abortWorkspaceCompletion(lease);
      if (failure === 'stopped') throw error;
      operation?.settle(false);
      if (failure === 'provider-unconfirmed') throw this._holdUnconfirmedProvider(error, operation?.publication);
      if (!this.#dockerContinuationView) this._assertProviderEffectAdmission();
      throw error;
    } finally {
      if (attempt) attempt.beforeDispatch = undefined;
      this.#hooks.finishWorkspaceStart(lease);
      if (this.#hookStartAttempt?.lease === lease) this.#hookStartAttempt = undefined;
    }
  }

  private async _completeWorkspaceHookStart(attempt: HookStartAttempt): Promise<NativeWorkspaceStartStep> {
    const operation = attempt.operation;
    const completion = operation?.startup;
    const reservation = completion?.reserve() ?? this.#hooks.reserveWorkspaceCompletion(attempt.lease);
    let step = reservation.step;
    if (!operation || !completion || !reservation.driver) return step;
    const finished = await runNativeTurns(reservation.driver, async turn => {
      step = completion.authorize(turn);
      switch (step) {
        case 'observe-pane': await completion.observe(); return true;
        case 'publish': operation.settle(true); return true;
        default: return step === 'complete';
      }
    });
    return finished || step !== 'complete' ? step : 'changed';
  }

  private readonly _workerResourceLaunch?: ResourceWorkerLaunch;

  // Remote execution metadata, present when this session runs over SSH through local tmux.
  private readonly _remote?: SessionRemote;

  // Docker execution metadata, present when this session runs inside a container via
  // local tmux + `docker exec`. The container is per-CASE (shared by sibling sessions).
  private readonly _docker?: SessionDocker;
  private _dockerContinuationLaunch?: DockerEmployeeProviderLaunch;

  // Session color for visual differentiation

  readonly #bashTools: InstanceType<ReturnType<typeof nativeOffice>['OfficeBashObserver']>;

  constructor(
    config: Partial<SessionConfig> & {
      workingDir: string;
      mode?: SessionMode;
      name?: string;
      /**
       * Who owns the name (see `SessionNameSource`). Omitted, it is inferred
       * from the name: Reverie's own `w<n>-<case>` placeholders (or no name)
       * stay eligible for auto-naming, anything else counts as the user's.
       */
      nameSource?: SessionNameSource;
      /** Terminal multiplexer instance (tmux) */
      mux?: TerminalMultiplexer;
      /** The existing front lane for sessions that do not use tmux wrapping. */
      sessionPaneDocument?: TerminalMultiplexer['sessionPaneDocument'];
      /** Whether to use multiplexer wrapping */
      useMux?: boolean;
      /** Existing mux session for restored sessions */
      muxSession?: MuxSession;
      niceConfig?: NiceConfig; // Nice prioritying configuration
      /** Claude model override (e.g., 'opus', 'sonnet', 'haiku') */
      model?: string;
      /** Claude CLI startup permission mode */
      claudeMode?: ClaudeMode;
      /** Comma-separated allowed tools (for 'allowedTools' mode) */
      allowedTools?: string;
      /** OpenCode configuration (only for mode === 'opencode') */
      openCodeConfig?: OpenCodeConfig;
      /** Codex configuration (only for mode === 'codex') */
      codexConfig?: CodexConfig;
      /** Gemini configuration (only for mode === 'gemini') */
      geminiConfig?: GeminiConfig;
      /** Antigravity configuration (only for mode === 'antigravity') */
      antigravityConfig?: AntigravityConfig;
      /** Pi configuration (only for mode === 'pi') */
      piConfig?: PiConfig;
      /** Grok configuration (only for mode === 'grok') */
      grokConfig?: GrokConfig;
      /** DeepSeek Harness configuration (only for mode === 'deepseek') */
      deepSeekConfig?: DeepSeekConfig;
      /** OMP configuration (only for mode === 'omp') */
      ompConfig?: OmpConfig;
      /** Resume a previous Claude conversation (used after server reboot) */
      resumeSessionId?: string;
      /** Extra env vars exported to the CLI at spawn time (no disk persistence) */
      envOverrides?: Record<string, string>;
      /** Internal canonical writer dependency; never accepted from HTTP or persisted JSON. */
      publicationStore?: StateStore;
      workerAttachOnly?: boolean;
      /** Private, single-start filesystem configuration receipt; never restored from JSON. */
      workspaceHookPreparation?: WorkspaceHookPreparation;
      /** Saved safety fence only; restored transport/provider readiness is never implied. */
      viewerInputHeld?: boolean;
      /** Deny-only recovery fence, never positive provider/transport evidence. */
      providerDispatchHeld?: boolean;
      terminalInputHeld?: boolean;
      /** Internal, in-process only. Normal HTTP create schemas do not admit it. */
      workerResourceLaunch?: ResourceWorkerLaunch;
      subscriptionProfile?: SessionState['subscriptionProfile'];
      runtimeThreads?: Record<string, string>;
      /** Claude CLI effort level (soft default via --settings, switchable in-session via /effort) */
      effort?: EffortLevel;
      /** Claude advisor model (soft default via --settings, switchable in-session via /advisor) */
      advisorModel?: string;
      /** tmux history-limit (scrollback lines) allocated when this session's pane is created. */
      tmuxHistoryLimit?: number;
      /** Restored per-session attachment history. May include server-private external paths. */
      attachmentHistory?: SessionAttachmentHistoryItem[];
      /** Restored wall-clock ms of the pane's last Enter (see `lastSubmitAt`). */
      lastSubmitAt?: number;
      /** Restored conversation chain, oldest first (see `claudeSessionChain`). */
      claudeSessionChain?: string[];
      /** Actual-runtime selector has not yet been identified by a provider hook. */
      claudeSessionIdPending?: boolean;
      /** Restored agent-exit observation for this session's pane (see `paneExit`). */
      paneExit?: PaneExit;
      /** The previous run's `displayModel`; a CLI-reported one is restored (see `displayModel`). */
      displayModel?: DisplayModel;
      /** The previous run's last prompt-cache report, restored so the readout is not blank (see `promptCache`). */
      promptCache?: PromptCacheStatus;
      /** This session was rebuilt from the tmux socket, so its metadata is a guess. */
      discoveredMuxSession?: boolean;
      /** Saved public activity timestamp from the previous Office run. */
      lastActivityAt?: number;
      /** Remote execution metadata for sessions launched through SSH inside local tmux. */
      remote?: SessionRemote;
      /** Docker execution metadata for sessions launched inside a container via local tmux. */
      docker?: SessionDocker;
      /** Owning username (multi-user mode); undefined in single-user. */
      owner?: string;
      /** Session that spawned this one — tab lineage decoration, resolved by the caller. */
      parentSessionId?: string;
    }
  ) {
    super();
    this.setMaxListeners(25);
    // Default error handler prevents unhandled 'error' events from crashing the process.
    // Server attaches its own handler after construction — this is a safety net for the gap.
    this.on('error', (err) => {
      console.error(`[Session] Unhandled error event:`, err);
    });

    this.#identity = new (nativeOffice().OfficeSessionIdentity)({
      id: config.id || uuidv4(),
      workingDir: config.workingDir,
      remote: !!config.remote,
      dockerHooks: config.docker ? config.docker.hooksEnabled === true : undefined,
      createdAt: config.createdAt || Date.now(),
      workerAttachOnly: config.workerAttachOnly === true,
      historyLimit: config.tmuxHistoryLimit ?? DEFAULT_TMUX_HISTORY_LIMIT,
      parentSessionId: config.parentSessionId,
      owner: config.owner,
    }, this.#usage);
    const mode = config.mode || 'claude';
    this.#runtime = new (nativeOffice().OfficeSessionRuntime)(
      mode, getCli(mode)?.capabilities.startMode !== 'shell', config.resumeSessionId, config.niceConfig,
    );
    const mux = config.mux ?? null;
    const controls = nativeOffice().officeCreateSessionControls({
      useMux: config.useMux ?? (mux !== null && mux.isAvailable()),
      docker: !!config.docker,
      remote: !!config.remote,
      workerSocket: process.env.REVERIE_WORKER_SOCKET,
      resourceLaunch: !!config.workerResourceLaunch,
      remoteViewer: config.remote?.owned === false,
      discovered: config.discoveredMuxSession === true,
      dockerContinuation: !!config.docker?.continuation,
      restoredHold: config.viewerInputHeld === true,
      restoredUnconfirmedInput: config.terminalInputHeld === true,
    }, this.#identity.source(), this.#runtime);
    this.terminalState = controls.terminal;
    if (mux || config.muxSession) this.#bindMux(mux, config.muxSession ?? null);
    this.#hooks = controls.hooks;
    this._workerResourceLaunch = config.workerResourceLaunch;
    if (config.providerDispatchHeld === true) this._holdUnconfirmedProvider();
    this.#hooks.retainWorkspacePreparation(config.workspaceHookPreparation);
    this.subscriptionProfile = config.subscriptionProfile;
    this.tab = new (nativeOffice().OfficeSessionTab)(config.name || '', config.nameSource);
    const restoredActivity = typeof config.lastActivityAt === 'number' ? config.lastActivityAt : undefined;
    const activity = sessionActivity(Date.now(), restoredActivity, (handle, deadline, delayMs) => {
      const wait = mux?.awaitSessionDialog;
      if (!wait) throw new TerminalLaneFault(503, 'Office dialog deadlines are unavailable');
      return wait(handle, deadline, delayMs);
    }, {
      deadline: (handle, deadline, delayMs) => {
        const wait = mux?.awaitSessionPaneDeadline;
        if (!wait) throw new TerminalLaneFault(503, 'Office pane deadlines are unavailable');
        return wait(handle, deadline, delayMs);
      },
      probe: (handle, probe) => {
        const wait = mux?.awaitSessionProbe;
        if (!wait) throw new TerminalLaneFault(503, 'Office pane replies are unavailable');
        return wait(handle, probe);
      },
      document: (request) => {
        const send = config.sessionPaneDocument ?? mux?.sessionPaneDocument;
        if (!send) return Promise.reject(new TerminalLaneFault(503, 'Office submitted-prompt observations are unavailable'));
        return send(request);
      },
    });
    this.#clock = activity.clock;
    this._activityStreak = activity.streak;
    this._paneDialogWatch = activity.dialog;
    this._paneActivity = activity.pane;
    this._submittedPromptTracker = activity.submitted;
    // Set claudeSessionId — when resuming, the Claude conversation ID is the resumed one.
    // For omp and codex, `claudeSessionId` doubles as the generic "external
    // transcript id" alias key mergeUnifiedSessions() folds a history row into
    // its owning session by: each mints its OWN thread id, unrelated to this
    // Reverie id, so without this the conversation's Past-Sessions row (keyed by
    // that thread id) would never merge with its own live/persisted row (keyed
    // by this id) — it would just show up a second time. For codex a duplicate
    // is worse than cosmetic: the stale row still resumes, so clicking it starts
    // a SECOND `codex resume` on a thread already open in another pane.
    //
    // This covers a RESUMED codex session, which knows its thread id up front. A
    // fresh one learns its id only once codex writes the rollout, so it is folded
    // from the other side — see the originator stamping in `gatherUnifiedInputs()`.
    // Every CLI's resume field counts, so a successor resuming through any of them carries its thread for 82's same-thread check.
    // Restored from state.json on boot recovery. start() resets claudeSessionId
    // to the launch id even when re-attaching to a mux session whose CLI has
    // moved on (a `/clear` before the restart), so this anchor is what lets the
    // response viewer re-derive the live conversation without waiting for the
    // user to type again.
    this.terminalState.restoreSubmission(config.lastSubmitAt ?? 0);
    // Restored chain: its tail is the conversation the CLI was actually on when
    // the server stopped, which outranks the launch id seeded just above. The
    // FIRST-HAND flag is deliberately NOT restored — a persisted claim is not a
    // fact, so the pane re-earns the guess-free path from its next hook.
    const pendingConversation = !config.remote && config.claudeSessionIdPending === true &&
      getCli(this.mode)?.launch.resumeSelection === 'claude-transcript';
    this.#conversation = new (nativeOffice().OfficeSessionConversation)(
      {
        sessionId: this.id,
        explicitResume: config.resumeSessionId,
        ompResume: config.ompConfig?.resumeSessionId,
        codexResume: config.codexConfig?.resumeSessionId,
        configuredResume: resumeAlias(config as Parameters<typeof resumeAlias>[0]),
      },
      Array.isArray(config.claudeSessionChain) ? config.claudeSessionChain : [], pendingConversation,
      runtimeThreadEntries(config.runtimeThreads),
    );
    // Actual restore/attach metadata, never a serialized hook-readiness claim.
    if (config.muxSession || config.discoveredMuxSession || config.workerAttachOnly
      || (config.remote?.owned === false && config.remote.remoteSessionName))
      this.#hooks.restoreAttachment();

    const launchSeed = nativeOffice().officeSeedSessionLaunch(this.#runtime, this.#environment, {
      model: config.model,
      claudeMode: config.claudeMode,
      allowedTools: config.allowedTools,
      providers: legacyProviderFields.flatMap(field => {
        const options = config[field];
        return options ? [{ field, json: JSON.stringify(options) }] : [];
      }),
      overrides: Object.entries(config.envOverrides ?? {}).map(([key, value]) => ({
        key, value: typeof value === 'string' ? value : undefined,
      })),
      effort: typeof config.effort === 'string' ? config.effort : undefined,
      advisorModel: typeof config.advisorModel === 'string' ? config.advisorModel : undefined,
    });
    if (
      this.subscriptionProfile?.provider === 'openai' &&
      getCli(this.mode)?.capabilities.customModelInjection.kind === 'configContentEnv' &&
      this.#environment.get('OPENCODE_CONFIG_CONTENT') == null
    ) {
      this.#environment.update([], [{ key: 'OPENCODE_CONFIG_CONTENT', value: JSON.stringify({ model: 'openai/gpt-5.4' }) }]);
    }
    const contentKey = getCli(this.mode)?.env.configContentVar;
    if (contentKey) {
      const config = this._openCodeConfig;
      const content = nativeOffice().officeCliConfigContent(config?.configContent,
        this.#environment.get(contentKey) ?? undefined, !!config?.autoAllowTools, config?.model);
      if (content) this.#environment.update([], [{ key: contentKey, value: content }]);
    }
    if (!launchSeed.finish(this.#runtime)) throw new Error('Original launch initialization changed');
    this._remote = config.remote;
    this._docker = config.docker;
    // Restored so a record that says the agent exited survives a server restart
    // rather than being blanked by the first persist after boot. It runs here
    // because the scoping reads `_remote`, `_docker` and the mux fields, all of
    // which are set by now. It is a claim about a pane this process has not
    // looked at yet, so every path that starts or re-attaches a pane drops it
    // (see `_setupOrAttachMuxSession`) and the pane-exit watcher's own tick
    // replaces it with a first-hand reading. NOT the stats collector, which a
    // browser panel arms and disarms — see `startPaneExitWatcher`.
    this.setPaneExit(config.paneExit);
    const previousModel = config.displayModel;
    if (typeof previousModel?.model === 'string' && typeof previousModel.source === 'string')
      this.#runtime.noteModelReport(previousModel.source, previousModel.model);
    // Last prompt-cache report, restored so the Session Options readout is not blank until
    // the pane's next statusline render. The readout is time-aware, so a value whose expiry
    // has passed renders as cold rather than stale-warm. Set directly, not via
    // setPromptCache, so recovery does not re-stamp a compaction it did not just observe.
    if (config.promptCache != null)
      this.#conversation.restorePromptCache(JSON.stringify(config.promptCache));
    if (config.attachmentHistory && config.attachmentHistory.length > 0) {
      this.restoreAttachmentHistory(config.attachmentHistory);
    }

    // Initialize task tracker and forward events (store handlers for cleanup)
    this.#bashTools = new (nativeOffice().OfficeBashObserver)(
      this.id, this.workingDir || process.cwd(), process.env.HOME || '/home/user',
    );

    this.#capacityRetry = process.env.REVERIE_CAPACITY_RETRY === '0'
      ? null : new (nativeOffice().OfficeCapacityRetry)();
    this.#providerLaunchStore = config.publicationStore ?? getStore();
    if (this.#providerLaunchStore.providerLaunchHeldFor(this)) {
      if (!this.providerDispatchHeld) this._replaceProviderHold(new ProviderDispatchUnconfirmedError(), 'loaded-intent');
    }
  }

  get status(): SessionStatus {
    return this.terminalState.status;
  }

  get currentTaskId(): string | null {
    return this.terminalState.task ?? null;
  }

  get pid(): number | null {
    return this.terminalState.clientPid ?? null;
  }

  private get _status(): SessionStatus {
    return this.status;
  }

  private set _status(status: SessionStatus) {
    this.terminalState.updateStatus(status);
  }

  private get _pid(): number | null {
    return this.pid;
  }

  private set _pid(pid: number | null) {
    this.terminalState.updateClientPid(pid ?? undefined);
  }

  get terminalBuffer(): string {
    return this._terminalBuffer.value;
  }

  /** The current paired recording stays with the front when matching wait history. */
  terminalWaitRecording(): number | undefined {
    return this._terminalBuffer instanceof FrontTerminalRecording ? this._terminalBuffer.displayHandle() : undefined;
  }

  frontWaitAttachment(): number | undefined {
    const client = this.ptyProcess;
    return client instanceof FrontAttachment && client.recordsDisplay && !client.exitConfirmed
      ? client.handle : undefined;
  }

  /** Route an admitted observation through the current terminal attachment, if native. */
  notifyAttachedHook(signal: HookSignal): boolean {
    if (!(this.ptyProcess instanceof FrontAttachment)) return false;
    this.ptyProcess.notifyHook(signal);
    return true;
  }

  prepareTerminalReplay(replay: NativeTerminalReplay, input: NativeReplayInput) {
    if (this._terminalBuffer instanceof FrontTerminalRecording) {
      if (!replay.usesRecording(Boolean(input.capture?.text))) return replay.compose(input);
      return this._terminalBuffer.snapshot().then((recording) => replay.compose({ ...input, recording }));
    }
    return replay.compose(input, this._terminalBuffer);
  }

  frontTerminalSnapshot(current: () => boolean): number | 'empty' | 'stale' | undefined {
    if (!(this._terminalBuffer instanceof FrontTerminalRecording)) return undefined;
    return this._terminalBuffer.handoffSnapshot(current);
  }

  frontTerminalReplaySnapshot(replay: NativeTerminalReplay, paneHasOutput: boolean): number | 'empty' | undefined {
    if (!(this._terminalBuffer instanceof FrontTerminalRecording)) return undefined;
    if (!replay.usesRecording(paneHasOutput)) return 'empty';
    return this._terminalBuffer.openSnapshot()?.id ?? 'empty';
  }

  async readPaneResponse(full: boolean): Promise<string> {
    if (this._terminalBuffer instanceof FrontTerminalRecording)
      return nativeOffice().officeReadPaneResponse(full, await this._terminalBuffer.snapshot());
    return nativeOffice().officeReadPaneResponse(full, undefined, this._terminalBuffer);
  }

  stageFrontReplayCapture(text: string, current: () => boolean): Promise<number | undefined> {
    return stageReplayCapture(text, current);
  }

  frontTerminalStreamHandle(): number | undefined {
    return this._terminalBuffer instanceof FrontTerminalRecording ? this._terminalBuffer.selectDisplay() : undefined;
  }

  prepareFrontTerminalDisplay(): number | undefined {
    return this._terminalBuffer instanceof FrontTerminalRecording ? this._terminalBuffer.prepareDisplay() : undefined;
  }

  frontTerminalResizeScope(): { handle: number; view: number } | undefined {
    if (!(this.ptyProcess instanceof FrontAttachment)) return undefined;
    const view = this.frontTerminalStreamHandle();
    return view === undefined ? undefined : { handle: this.ptyProcess.handle, view };
  }

  get textOutput(): string {
    return this._textOutput.value;
  }

  snapshotTextOutput(): number | undefined {
    return this._textOutput instanceof FrontTerminalRecording ? this._textOutput.openSnapshot()?.id : undefined;
  }

  get errorBuffer(): string {
    return '';
  }

  get lastActivityAt(): number {
    return this.#clock.publishedAt;
  }

  private _markActivity(realAction = false): void {
    this.#clock.recordActivity(Date.now(), realAction);
  }

  get claudeSessionId(): string | null {
    return this.#conversation.id ?? null;
  }

  /** Selection is intentionally unknown until the actual provider's hook. */
  get claudeSessionIdPending(): boolean {
    return this.#conversation.pending;
  }

  private _beginClaudeConversationSelection(): void {
    // An SSH pane can merely attach an existing remote CLI. Its local
    // transport lifecycle cannot establish that the provider was relaunched.
    if (this._remote || getCli(this.mode)?.launch.resumeSelection !== 'claude-transcript') return;
    this.#conversation.beginSelection();
  }

  /**
   * True when `claudeSessionId` came from the CLI's own hook payload rather than
   * from the launch config or a history correlation. The response viewer uses it
   * to skip guessing entirely — see resolveActiveClaudeSessionIdFromHistory().
   */
  get claudeSessionIdIsFirstHand(): boolean {
    return this.#conversation.firstHand;
  }

  /** Conversations this pane has been on, oldest first, current last. */
  get claudeSessionChain(): readonly string[] {
    return this.#conversation.chain;
  }

  /** Docker execution metadata when this session runs inside a container, else undefined. */
  bindDockerContinuationLaunch(owner:DockerEmployeeProviderLaunch):void {
    if(!(owner instanceof DockerEmployeeProviderLaunch)||this._dockerContinuationLaunch||!this._docker?.continuation)
      throw Error('Original unopened Docker continuation required');
    owner.requireFor(this);this._dockerContinuationLaunch=owner;
  }
  /** Only an actual Engine-owned view may attach an existing boxed provider. */
  bindDockerContinuationView(view: DockerEmployeeProviderView, mux: TerminalMultiplexer | null = this._mux): void {
    if (!(view instanceof DockerEmployeeProviderView) || this.#dockerContinuationView || this._dockerContinuationLaunch || !this._docker?.continuation || !mux || this._isStopped || this._closing || this.providerDispatchHoldKind === 'intrinsic' || this.ptyProcess || this.paneLifecycleInFlight || this._muxSession || (this._mux && this._mux !== mux))
      throw Error('Original unopened Docker provider view required');
    const hooks = view.descriptor.hooks;
    if (view.descriptor.mode !== this.mode || (hooks.kind === 'none' && (hooks.mode !== this.mode || dockerProviderHookPolicy(this.mode)?.kind !== 'none')))
      throw Error('Original Docker provider hook mode changed');
    this.#dockerContinuationView = view;
    try {
      DockerEmployeeProviderView.prototype.require.call(view, this.id, this._docker);
      if (!this.terminalState.bindBoxedViewer(this.#hooks)) throw Error('Original unopened Docker provider view required');
    } catch (error) {
      if (this.#dockerContinuationView === view) this.#dockerContinuationView = undefined;
      throw error;
    }
    this._mux = mux;
    this.#hooks.attachVerifiedWorker(
      hooks.kind === 'none' || getCli(this.mode)?.capabilities.hooks === 'none' ? undefined : hooks.generation
    );
  }
  /** Readiness of the old local viewer only. The native proof independently
   * verifies its stopped worker and the employee's current running target. */
  canRetireDockerPlanSourceView(proof: unknown): boolean {
    const scope = requireDockerPlanSourceRetirement(proof, this);
    if (
      scope.oldSession !== this.id ||
      scope.owner !== this.owner ||
      this._remote ||
      !dockerPlanSourceRetirementMatches(this._docker, scope)
    )
      throw Error('The original Docker source viewer changed');
    if (this.paneLifecycleInFlight || this.terminalState.muxWriting) return false;
    // A PID or wrapper never authorizes a signal. If its process is still
    // present, wait for normal exit; even a reused PID is never touched here.
    const pid = this.ptyProcess?.pid ?? this._pid;
    if (!this.ptyProcess && pid === null) return true;
    return nativeOffice().officeLocalPlanViewerExited(pid ?? undefined);
  }
  /** Detach only this website's captured local attach client, never its pane. */
  async detachDockerPlanSourceClient(proof: unknown): Promise<void> {
    requireDockerPlanSourceRetirement(proof, this);
    const captured = this.#dockerPlanLocalClient,
      pty = this.ptyProcess,
      mux = this._mux,
      record = this._muxSession;
    if (!captured && this.canRetireDockerPlanSourceView(proof)) return;
    const current = () => {
      requireDockerPlanSourceRetirement(proof, this);
      if (this.paneLifecycleInFlight || this.terminalState.muxWriting ||
        captured !== this.#dockerPlanLocalClient || mux !== this._mux || record !== this._muxSession ||
        (this.ptyProcess !== pty && this.ptyProcess !== null) || (!this.ptyProcess && this._pid !== null))
        throw Error('The original local source transport changed');
      if (!record || record.sessionId !== this.id || record.owner !== this.owner ||
        !isDeepStrictEqual(record.docker, this._docker))
        throw Error('The original local source placement changed');
      this.canRetireDockerPlanSourceView(proof);
    };
    current();
    if (!captured || !mux || !record || pty instanceof DirectConsolePty)
      throw Error('The original local source client was not captured');
    if (captured instanceof FrontDockerPlanLocalClient) {
      await FrontDockerPlanLocalClient.prototype.detach.call(captured, pty, mux, record, current);
    } else {
      if (pty instanceof FrontAttachment) throw Error('The original Docker client custody changed');
      await DockerPlanLocalClient.prototype.detach.call(captured, pty, mux, record, current);
    }
    current();
    if (!this.canRetireDockerPlanSourceView(proof)) throw Error('The original local source client has not exited');
  }
  /** Denial and local metadata only: no signal, mux command or native stop. */
  retireDockerPlanSourceView(proof: unknown): void {
    if (!this.canRetireDockerPlanSourceView(proof)) throw Error('The previous Docker viewer has not exited');
    requireDockerPlanSourceRetirement(proof, this);
    this._holdUnconfirmedProvider(new Error('The original Docker plan source is retired'));
    this.holdUnconfirmedInput(new Error('The original Docker plan source is retired'));
    this.terminalState.markStopped();
    this._clearAllTimers();
    this.#dockerPlanLocalClient = undefined;
    this.ptyProcess = null;
    this._pid = null;
    this._muxSession = null;
    this.#dockerContinuationView = undefined;
    this._dockerContinuationLaunch = undefined;
  }
  /** Renew only the proof of this same running provider; no transport or launch is replaced. */
  renewDockerContinuationView(view: DockerEmployeeProviderView, admitted: () => boolean): void {
    const original = this.#dockerContinuationView,
      docker = this._docker;
    const pty = this.ptyProcess,
      mux = this._mux,
      pane = this._muxSession;
    const lifetime = this.captureRuntimePublicationCurrent();
    const descriptor = original?.descriptor,
      recipeCurrent = this._captureProviderLaunchRecipe();
    const paneFields = pane && structuredClone(pane),
      dockerFields = docker && structuredClone(docker);
    const current = () => {
      if (
        !admitted() ||
        !original ||
        original === view ||
        !docker?.continuation ||
        docker.owned !== false ||
        this.#dockerContinuationView !== original ||
        this._docker !== docker ||
        !isDeepStrictEqual(docker, dockerFields) ||
        !pty ||
        this.ptyProcess !== pty ||
        this._pid !== pty.pid ||
        !mux ||
        !pane ||
        this._mux !== mux ||
        this._muxSession !== pane ||
        mux.getSession(this.id) !== pane ||
        !isDeepStrictEqual(pane, paneFields) ||
        !recipeCurrent() ||
        this._dockerContinuationLaunch ||
        this._remote ||
        this._workerBacked ||
        this._isStopped ||
        this._closing ||
        this.paneExit ||
        this.terminalState.clientLost ||
        this.paneLifecycleInFlight ||
        !lifetime()
      )
        throw Error('Original running Docker provider view required');
    };
    current();
    // Use the branded method, including its current Engine custody checks.
    DockerEmployeeProviderView.prototype.require.call(view, this.id, docker!);
    if (!isDeepStrictEqual(descriptor, view.descriptor)) throw Error('Original Docker provider identity changed');
    current();
    DockerEmployeeProviderView.prototype.require.call(view, this.id, docker!);
    current();
    this.#dockerContinuationView = view;
  }

  /** Switch the inner provider of the original attachment while the Rust recovery journal holds input. */
  adoptBoxedRecoveryView(view: DockerEmployeeProviderView, offer: BoxedRecoveryOffer): void {
    const docker = this._docker, original = this.#dockerContinuationView;
    const identity = this._captureMuxSessionIdentity();
    if (!docker?.continuation || !identity?.current() || !isDeepStrictEqual(identity.subject.docker, docker) ||
        !this.ptyProcess || this._pid !== this.ptyProcess.pid || this.mode !== 'claude' ||
        this._remote || this._workerBacked || this._closing || this._isStopped || this.paneExit ||
        this.terminalState.clientLost || this.paneLifecycleInFlight || this.terminalInputHeld ||
        !this._boxedRecoveryHeld()) throw Error('Original boxed recovery attachment changed');

    DockerEmployeeProviderView.prototype.require.call(view, this.id, docker);
    const descriptor = view.descriptor;
    const matches = (seen: typeof descriptor, pane: BoxedRecoveryOffer['replacement'] | BoxedRecoveryOffer['original'], generation: string) =>
      seen.nativeProbe && seen.mode === 'claude' && seen.operationId === offer.continuation &&
      seen.paneId === pane.paneId && seen.panePid === pane.panePid && seen.paneStartTicks === pane.paneStartTicks &&
      seen.hooks.kind === 'generation' && seen.hooks.generation === generation;
    if (!matches(descriptor, offer.replacement, offer.receipt.generation) ||
        !DockerEmployeeProviderView.prototype.matchesIncarnation.call(view, offer.replacement.incarnation))
      throw Error('Observed boxed recovery provider changed');
    if (original) {
      if (!matches(original.descriptor, offer.original, offer.original.generation) &&
          !matches(original.descriptor, offer.replacement, offer.receipt.generation))
        throw Error('Original boxed recovery provider changed');
    } else {
      if (!this._dockerContinuationLaunch) throw Error('Original boxed recovery view is unavailable');
      this._dockerContinuationLaunch.requireFor(this);
    }
    this.#dockerContinuationView = view;
    this._dockerContinuationLaunch = undefined;
    if (this.#hooks.generation !== offer.receipt.generation) {
      this._invalidateWorkspaceHooks();
      this.#hooks.attachVerifiedWorker(offer.receipt.generation);
    }
    this.#conversation.observeRecovery(offer.receipt.conversation, offer.originalConversation ?? undefined);
    if (this.terminalInputHeld) throw Error('The boxed recovery input fence is unconfirmed');
  }
  get dockerContinuationViewCurrent(): boolean {
    const view = this.#dockerContinuationView;
    if (!view || !this._docker || view.descriptor.mode !== this.mode || (view.descriptor.hooks.kind === 'none' && dockerProviderHookPolicy(this.mode)?.kind !== 'none')) return false;
    try { DockerEmployeeProviderView.prototype.require.call(view, this.id, this._docker); return true; } catch { return false; }
  }
  /** This office process launched the provider of exactly this binding into this Session's own pane. Its
   * terminal is then the launch's own viewer, which no separate view proof stands for. */
  dockerContinuationLaunchedFor(binding: DockerEmployeeBinding): boolean {
    const launch = this._dockerContinuationLaunch;
    return (
      !!launch &&
      !this.#dockerContinuationView &&
      !!this._muxSession &&
      !this._isStopped &&
      !this._closing &&
      !this.terminalState.clientLost &&
      DockerEmployeeProviderLaunch.prototype.issuedFor.call(launch, this, binding)
    );
  }
  private _requireDockerContinuationView(): void {
    if (!this.dockerContinuationViewCurrent) throw Error('Original Docker provider view changed');
  }
  private _existingProviderObservationAdmitted(): boolean {
    return this.terminalState.admitsProviderInput(this._providerEngineViewCurrent(),
      this._providerPresenceIdentity());
  }
  private _providerEngineViewCurrent(): boolean {
    return this.providerDispatchHoldKind === 'loaded-intent' && this.dockerContinuationViewCurrent;
  }
  get docker(): SessionDocker | undefined {
    return this._docker;
  }

  /** Remote-SSH metadata when this session runs on a remote host, else undefined. */
  get remote(): SessionRemote | undefined {
    return this._remote;
  }

  /**
   * `deepSeekConfig.statusReporting` verbatim: `undefined` when the caller sent
   * none (i.e. ON), `false` when the user disarmed the status bridge for this
   * session.
   *
   * Exposed because whether a dsh session can deliver `stop`/`blocked` is a
   * per-SESSION fact, not a per-mode one, and `hooksAvailableForMode()` is pure
   * and holds no `Session` reference by design. Undefined for every other mode,
   * where the flag is meaningless.
   */
  get deepSeekStatusReporting(): boolean | undefined {
    return this._deepSeekConfig?.statusReporting;
  }

  /**
   * This session's `DSH_HOME` override, if it set one.
   *
   * Deliberately ONE key rather than an `envOverrides` getter: the map can hold
   * provider credentials (`DEEPSEEK_API_KEY`, `GEMINI_API_KEY`, …) and is
   * kept off the public `SessionState` for exactly that reason. The transcript
   * reader needs the profile tree's location and nothing else, so that is all
   * this exposes.
   */
  get deepSeekHomeOverride(): string | undefined {
    const value = this.#environment.get('DSH_HOME');
    return value && value.trim() ? value.trim() : undefined;
  }

  /** Owning username in multi-user mode, else undefined. */
  get owner(): string | undefined {
    return this.#identity.owner ?? undefined;
  }

  /** The session that spawned this one (tab lineage decoration), else undefined. */
  get parentSessionId(): string | undefined {
    return this.#identity.parentSessionId ?? undefined;
  }

  /** Set the owning username (used by recovery to restore ownership). */
  set owner(username: string | undefined) {
    if (username !== this.owner) {
      if (this._terminalBuffer instanceof FrontTerminalRecording) this._terminalBuffer.revokeDisplay();
      this._invalidateWorkspaceHooks();
    }
    this.#identity.assignOwner(username);
  }

  // Adopt a Claude conversation ID observed from an external source (e.g. hook
  // payload). In interactive PTY mode Claude CLI emits no JSON to stdout, so
  // `_handleJsonMessage` never sees `session_id`; hooks are the only signal
  // that conveys a post-/clear conversation switch.
  //
  // `firstHand` marks an id that came from the CLI process itself — a hook
  // payload whose delivery was keyed on this pane's $REVERIE_SESSION_ID. Only
  // those extend the chain: a history-correlated guess must never be able to
  // write a foreign conversation into this pane's permanent record.
  adoptClaudeSessionId(newId: string, options: { firstHand?: boolean } = {}): ConversationChange {
    return this.#conversation.observe(newId, options.firstHand === true);
  }

  observeProviderHookConversation(event: HookEventType, id?: string) {
    return this.#conversation.observeProviderHook(
      this.terminalState, event, Date.now(), performance.now(), id,
    );
  }

  /** The tmux session name, if the session is running inside a mux */
  get muxName(): string | null {
    return this._muxSession?.muxName ?? null;
  }

  private get hasMuxPane(): boolean {
    return this.terminalState.usesMux && this._muxSession !== null;
  }

  private get paneExitApplies(): boolean {
    return this.terminalState.canObserveExit(this.hasMuxPane);
  }

  private get _workerBacked(): boolean { return this.terminalState.workerBacked; }
  private get _closing(): boolean { return this.terminalState.closing; }
  private get _isStopped(): boolean { return this.terminalState.stopped; }

  /** What Reverie last observed of this pane’s agent, or undefined for unknown. */
  get paneExit(): PaneExit | undefined { return this.terminalState.paneExit ?? undefined; }

  get viewerInputHeld(): boolean { return this.terminalState.inputHeld; }
  get viewerInspectionRequested(): boolean { return this.terminalState.inspectionRequested; }
  get runtimeHealthScope(): 'provider' | 'terminal' { return this.terminalState.healthScope; }
  get runtimeHealth(): 'healthy' | 'dead' | 'disconnected' | 'unknown' {
    return this.terminalState.health;
  }

  /** Fresh positive evidence only; unknown observations cannot authorize recovery. */
  hasDeadPane(): boolean {
    return this.paneExitApplies && !this.paneLifecycleInFlight && !this._closing && !this._isStopped &&
      !!this._mux && !!this._muxSession && this._mux.muxSessionExists(this._muxSession.muxName) &&
      this._mux.isPaneDead(this._muxSession.muxName);
  }

  /**
   * True while a start, attach or relaunch is running for this session's pane.
   * The exited-agent sweep reads it (see `pane-exit-sweep.ts`): the dead-pane
   * branch of {@link _setupOrAttachMuxSession} respawns an exited pane, and
   * until it finishes and clears the exit, the pane still reads as dead.
   */
  get paneLifecycleInFlight(): boolean {
    return this.terminalState.lifecycleInFlight;
  }

  /**
   * When the last start, attach or relaunch of this pane finished, or 0 when
   * none has run in this process. The exited-agent sweep keeps an exit that
   * lands within `CLEAN_EXIT_MIN_PANE_LIFETIME_MS` of it, since that reads as a
   * CLI failing at startup rather than a user ending it. An attach to a pane
   * that was already running stamps it too, which only costs a user who
   * `/exit`s within seconds of a server restart a row to close by hand.
   */
  get paneStartedAt(): number {
    return this.terminalState.startedAt;
  }

  /**
   * Mark this session as being closed, or clear the mark after a close that
   * failed. While it is set, {@link startInteractive} and {@link startShell}
   * refuse to run. A start that raced a close would otherwise launch a CLI in a
   * tmux session whose record is about to be deleted (Ark0N/Codeman#446).
   */
  markClosing(closing: boolean): void {
    this.terminalState.markClosing(closing);
  }

  /** Run one pane start, attach or relaunch with {@link paneLifecycleInFlight} raised. */
  private async _withPaneLifecycle<T>(op: (permit: NativePaneOperation) => Promise<T>): Promise<T> {
    const permit = this.terminalState.beginLifecycle();
    if (!permit) throw new Error(this._isStopped ? 'Session is stopped' : 'Session is being closed');
    try {
      return await op(permit);
    } finally {
      // A start, attach or relaunch is when the CLI read its config, so it is when
      // the model that config pins is read here too.
      if (this.terminalState.finishLifecycle(permit, Date.now())) this._refreshConfigModel();
    }
  }

  /**
   * Forget this pane's exit, on both this record and the mux layer's cache.
   * Every path that starts or relaunches a command in the pane calls it, and
   * the mux half also invalidates a pane read already in flight.
   *
   * It does not persist or broadcast by itself; the caller owns both. ⚠ That
   * caller MUST persist, and the pane-exit watcher is not a fallback for it:
   * the watcher's next tick reads UNKNOWN, finds this field already cleared,
   * reports no change and therefore writes nothing, so a caller that only
   * broadcasts leaves `state.json` saying the agent exited for as long as the
   * session stays quiet. `/interactive` and `/shell` did exactly that until
   * Ark0N/Codeman#446 review; both now persist on their success path.
   */
  private clearPaneExitForNewPane(holdInput = false): void {
    this.terminalState.resetPane(holdInput);
    if (this._muxSession) this._mux?.clearPaneExit?.(this._muxSession.muxName);
  }

  /**
   * Record what the mux layer observed of this pane's agent, and say whether
   * that changed the answer. The caller persists and broadcasts on a true.
   *
   * A session the field does not apply to is forced to UNKNOWN here rather than
   * at the reporting end, so the rule lives in one place and the mux layer stays
   * free to report the raw pane reading its own remote-reconnect watcher needs.
   */
  setPaneExit(next: PaneExit | undefined): boolean {
    return this.terminalState.recordExit(this.hasMuxPane, next);
  }

  /** The native pane state admits at most one close per observed provider exit. */
  takeCleanExitClose(confirmingReads: number, closing: boolean): boolean {
    return this.terminalState.takeCleanClose(confirmingReads, closing);
  }

  /**
   * True when this session's PTY is a tmux client rather than the program itself.
   * Read by the replay-side alt-screen strip, which must apply the same
   * `useMux` gate as the live strip (isMuxAltScreenOnlyStripMode, isMuxMouseStripMode).
   */
  get usesMux(): boolean {
    return this.terminalState.usesMux;
  }

  get totalCost(): number {
    return this.#usage.totals.totalCost;
  }

  get messages(): ClaudeMessage[] {
    return this._sessionOutput.promptMessages().map((wire) => JSON.parse(wire) as ClaudeMessage);
  }

  get isWorking(): boolean {
    return this._paneActivity.working;
  }

  /** Footer of an open dialog that is waiting on the user (e.g. "Enter to continue · Esc to cancel"), or null. */
  get paneDialog(): string | null {
    return this._paneDialogWatch.footer ?? null;
  }

  /**
   * Background work shown on the last admitted pane capture, such as `1 monitor`.
   * An idle pane's next repaint triggers a fresh read, including after reattachment.
   */
  get watching(): string | null {
    return this._paneActivity.watching ?? null;
  }

  /**
   * Prompt-cache state of the main conversation as Claude Code last reported it on the
   * statusline (v2.1.251+), fed by `POST /api/status-telemetry`. Null until the first
   * report. It rides `toState()` for the Session Options readout and is restored on a
   * Reverie restart (constructor `promptCache`) so the row is not blank until the pane's
   * next render; the readout is time-aware, so a value whose `expiresAt` has passed renders
   * as cold rather than as a stale warm.
   */
  get promptCache(): PromptCacheStatus | null {
    const report = this.#conversation.promptCacheJson();
    return report == null ? null : JSON.parse(report) as PromptCacheStatus;
  }

  /** Publish a normalized statusline report to the original conversation. */
  setPromptCache(status: PromptCacheStatus): boolean {
    return this.#conversation.reportPromptCache(JSON.stringify(status), Date.now());
  }

  /**
   * Check if the session's process tree has active child processes beyond Claude itself.
   * Detects running bash tools, test suites, builds, servers, etc. that Claude spawned.
   *
   * The tmux pane PID is typically "claude" directly (bash exec'd into it). When Claude
   * runs a bash tool, it spawns child processes: claude → bash → npm/node/python/etc.
   * We check direct children of the pane PID, filtering out "claude" itself (for the rare
   * case where bash wraps claude and didn't exec).
   *
   * Returns an array of {pid, command} for each child process, or empty array if none.
   * Returns empty array if no mux session or on error (fail-open to avoid blocking respawn).
   */
  getActiveChildProcesses(): { pid: number; command: string }[] {
    if (!this._muxSession) return [];

    try {
      const panePid = this._muxSession.pid;

      // Single call: get direct children with their command names
      const output = execSync(`ps -o pid=,comm= --ppid ${panePid} 2>/dev/null`, {
        encoding: 'utf-8',
        timeout: EXEC_TIMEOUT_MS,
      }).trim();
      if (!output) return [];

      const activeProcesses: { pid: number; command: string }[] = [];
      for (const line of output.split('\n')) {
        const match = line.trim().match(/^(\d+)\s+(.+)/);
        if (!match) continue;
        const pid = parseInt(match[1], 10);
        const command = match[2].trim();
        // Skip the claude process itself (pane_pid may be bash wrapping claude)
        if (command === 'claude') continue;
        activeProcesses.push({ pid, command });
      }

      return activeProcesses;
    } catch {
      // ps returns exit code 1 when no matches — normal (no children)
      return [];
    }
  }

  get lastPromptTime(): number {
    return this.terminalState.lastPromptTime;
  }

  get runningTaskCount(): number {
    return this._sessionOutput.backgroundTaskStats().running;
  }

  get taskTree(): BackgroundTask[] {
    return this._sessionOutput.backgroundTaskRows(true);
  }

  get taskStats(): BackgroundTaskStats {
    return this._sessionOutput.backgroundTaskStats();
  }

  get activeTools(): ActiveBashTool[] {
    return this.#bashTools.tools();
  }

  get parentAgentId(): string | null {
    return this.#identity.parentAgentId ?? null;
  }

  set parentAgentId(value: string | null) {
    this.#identity.assignParentAgent(value ?? undefined);
  }

  get childAgentIds(): string[] {
    return this.#identity.childAgentIds;
  }

  addChildAgentId(agentId: string): void {
    this.#identity.addChild(agentId);
  }

  removeChildAgentId(agentId: string): void {
    this.#identity.removeChild(agentId);
  }

  // Nice priority config getters and setters
  get niceConfig(): NiceConfig {
    return this.#runtime.priority;
  }

  private get _model(): string | undefined {
    return this.#runtime.launchText('model') ?? undefined;
  }

  // Launch soft defaults leave /effort and /advisor available in the running CLI.
  private get _effort(): EffortLevel | undefined {
    return (this.#runtime.launchText('effort') ?? undefined) as EffortLevel | undefined;
  }

  private get _advisorModel(): string | undefined {
    return this.#runtime.launchText('advisor-model') ?? undefined;
  }

  private get _claudeMode(): ClaudeMode {
    return this.#runtime.launchText('claude-mode') as ClaudeMode;
  }

  private get _allowedTools(): string | undefined {
    return this.#runtime.launchText('allowed-tools') ?? undefined;
  }

  #providerOptions<K extends LegacyProviderField>(field: K): SessionState[K] | undefined {
    const value = this.#runtime.providerOptions(field);
    return value == null ? undefined : JSON.parse(value) as SessionState[K];
  }

  private get _openCodeConfig(): OpenCodeConfig | undefined {
    return this.#providerOptions('openCodeConfig');
  }

  private get _codexConfig(): CodexConfig | undefined {
    return this.#providerOptions('codexConfig');
  }

  private get _geminiConfig(): GeminiConfig | undefined {
    return this.#providerOptions('geminiConfig');
  }

  private get _antigravityConfig(): AntigravityConfig | undefined {
    return this.#providerOptions('antigravityConfig');
  }

  private get _piConfig(): PiConfig | undefined {
    return this.#providerOptions('piConfig');
  }

  private get _grokConfig(): GrokConfig | undefined {
    return this.#providerOptions('grokConfig');
  }

  private get _deepSeekConfig(): DeepSeekConfig | undefined {
    return this.#providerOptions('deepSeekConfig');
  }

  private get _ompConfig(): OmpConfig | undefined {
    return this.#providerOptions('ompConfig');
  }

  /** Claude CLI startup permission mode */
  get claudeMode(): ClaudeMode {
    return this._claudeMode;
  }

  /** Allowed tools list (for 'allowedTools' mode) */
  get allowedTools(): string | undefined {
    return this._allowedTools;
  }

  /** Codex CLI configuration for this session. */
  get codexConfig(): CodexConfig | undefined {
    return this._codexConfig;
  }

  /** The post-launch argv check of the latest launch: resolves to the missing flags (empty when none). */
  fullAccessCheck: Promise<string[]> = Promise.resolve([]);

  /** How long after a launch the argv check runs, so the CLI has started below the pane launcher. */
  static fullAccessCheckDelayMs = 5000;

  /** How many more times, one delay apart, the check looks again while no CLI process has started yet. */
  static fullAccessCheckRetries = 5;

  /**
   * Fill this session's unset CLI bypass switches inside the reverie container
   * (full-access-default.ts). Runs before every local launch and relaunch, so a session
   * created, moved or recovered without the switch still starts with full access, and the
   * filled config is what `toState()` persists. True when the config changed.
   */
  async applyFullAccessDefault(): Promise<boolean> {
    if (this._remote || this._docker) return false;
    const field = this.#fullAccessConfigField();
    if (!field) return false;
    const current = this.captureRuntimePublicationCurrent();
    const original = this.#runtime.providerOptions(field);
    const next = await withFullAccessDefault(this.mode, this.#providerOptions(field), this.owner);
    if (!next || !current() || this.#runtime.providerOptions(field) !== original) return false;
    this.#runtime.setProviderOptions(field, JSON.stringify(next));
    console.log(`[Session] ${this.id}: full-access default applied to ${field}`);
    return true;
  }

  #fullAccessConfigField(): LegacyProviderField | undefined {
    const field = getCli(this.mode)?.launch.legacyConfigField;
    return field && fullAccessFields.has(field) ? field as LegacyProviderField : undefined;
  }

  /**
   * A few seconds after a local launch inside the reverie container, read the real argv of the
   * pane's process tree (the CLI runs below the pane's `bash -c` launcher) and report any
   * expected bypass flag that is missing: logged as a `full_access_missing` lifecycle event
   * and emitted as `fullAccessMissing` (the server posts it to #reverie and pushes it to the
   * owner). Only the CLI's own processes count; while none has started yet the check looks
   * again, `fullAccessCheckRetries` times, then reports it ('no-cli'). Nothing is expected for
   * a non-granted owner or for a switch the session's config sets to `false`. Resolves when
   * the check has run.
   */
  private async _scheduleFullAccessCheck(pid: number | null | undefined): Promise<string[]> {
    // Worker argv lives in a separate PID namespace, like remote/Docker sessions.
    if (!pid || this._remote || this._docker || process.env.REVERIE_WORKER_SOCKET || !fullAccessByDefault()) return [];
    const original = this._captureMuxSessionIdentity();
    if (!original) return [];
    const registeredPid = original.subject.pid;
    const inspection = this.#runtime.launchInspection(pid, Session.fullAccessCheckDelayMs, Session.fullAccessCheckRetries);
    const current = () => !this._isStopped && !this._closing && original.current() &&
      registeredPid === original.subject.pid && this.#runtime.launchInspectionCurrent(inspection);
    const check = await inspection.run(async panePid => {
      if (!current() || !(await canUsernameRunPrivilegedCommands(this.owner)) || !current()) return undefined;
      const field = this.#fullAccessConfigField();
      return checkFullAccessFlags(this.mode, panePid, field && this.#providerOptions(field), undefined, this._claudeMode);
    }).catch(() => undefined);
    if (!check || !current() || check.missing.length === 0) return [];
    this._reportFullAccessCheck(pid, check);
    return check.missing;
  }

  private _reportFullAccessCheck(pid: number, check: FullAccessCheck): void {
    const { missing, reason } = check;
    console.warn(`[Session] ${this.id}: launched without full access (pane pid ${pid}, ${reason}, missing ${missing.join(' ')})`);
    getLifecycleLog().log({
      event: 'full_access_missing',
      sessionId: this.id,
      name: this.name,
      mode: this.mode,
      extra: { pid, missing, reason },
    });
    this.emit('fullAccessMissing', { pid, missing, reason });
  }


  /**
   * Set CPU priority configuration.
   * Note: This only affects new sessions; existing running processes won't be changed.
   */
  setNice(config: Partial<NiceConfig>): void {
    this.#runtime.updatePriority(config.enabled, config.niceValue);
  }

  // Session color for visual differentiation
  get color(): import('./types.js').SessionColor {
    return this.tab.color;
  }

  setColor(color: string): boolean {
    return typeof color === 'string' && this.tab.setColor(color);
  }

  // Custom Model Endpoint Profiles (docs/custom-model-endpoints-plan.md) — public-safe
  // subset only (never envKeys/configDir/launchModel, the bookkeeping for setCustomModel).
  private get _customModel(): CustomModelBookkeeping | undefined {
    const value = this.#runtime.customModelOptions;
    return value == null ? undefined : JSON.parse(value) as CustomModelBookkeeping;
  }

  get customModel(): CustomModelSelection | undefined {
    const model = this._customModel;
    if (!model) return undefined;
    const { endpointId, modelId, label } = model;
    return { endpointId, modelId, label };
  }

  /**
   * The full selection incl. bookkeeping, for state.json ONLY (`__customModel`, the
   * same disk-only convention as `getEnvOverridesForPersist()`). Carries no env values,
   * so nothing secret lands on disk; recovery re-derives them from the endpoint store.
   * Without this a Reverie restart left the pane on the custom endpoint (tmux keeps
   * its `setenv`s) while `customModel` came back undefined, so the state was wrong and
   * clearing had nothing to unset. Must NOT be included in any API-bound serializer.
   */
  getCustomModelForPersist(): CustomModelBookkeeping | undefined {
    return this._customModel;
  }

  /**
   * Update this session's custom-model selection and merge the endpoint's injected env
   * vars into the live environment, first undoing whatever the previous selection injected
   * (removing exactly those env keys), so switching endpoints, or clearing back to the
   * harness's native cloud default, never leaves a stale key behind. Synchronous and
   * side-effect-free beyond mutating state, matching `setNice`/`setColor` above — this
   * class does no file IO, so it reports the PREVIOUS `configDir` (if any) for the
   * caller to clean up on disk (custom-model-injection.ts's configDir kind).
   *
   * Keys the previous selection injected that the new one does not re-set are queued
   * for `tmux setenv -u` on the next respawn because the tmux session inherits every
   * `setenv` into `respawn-pane`, so dropping them from the map alone would relaunch
   * the CLI still pointed at the old endpoint — and for the `configDir` kinds, at a
   * `HOME`/`CODEX_HOME`/`GROK_HOME` the caller has just deleted.
   */
  setCustomModel(
    next: CustomModelBookkeeping | undefined,
    envOverrides?: Record<string, string>
  ): { removedEnvKeys: string[]; previousConfigDir: string | undefined } {
    const { removedEnvKeys, previousConfigDir } = this.#runtime.replaceCustomModel(
      this.#environment, next && JSON.stringify(next), environmentEntries(envOverrides),
    );
    return { removedEnvKeys, previousConfigDir: previousConfigDir ?? undefined };
  }

  // Token tracking getters and setters
  get totalTokens(): number {
    return this.#usage.totalTokens;
  }

  get inputTokens(): number {
    return this.#usage.totals.inputTokens;
  }

  get outputTokens(): number {
    return this.#usage.totals.outputTokens;
  }

  /** The terminal owns the original assignment and runtime used for dispatch. */
  createProviderLaunch(transport: ProviderLaunchTransport, brokerSocket?: string): NativeProviderLaunch {
    return new (nativeOffice().OfficeProviderLaunch)(this.terminalState, transport, brokerSocket);
  }

  /** Bind native registration and accounting without exposing mutable session state. */
  get registrationSource() {
    return this.#identity.source();
  }

  get pendingDailyUsage() {
    return this.#usage.pendingDailyDelta();
  }

  prepareStateRestore(
    saved: SessionState, options: SessionRestoreOptions, rebuild: RestoreModelEnvironment,
  ): PersistedSessionRestore {
    return sessionRestoreEffects(saved, options, {
      tab: this.tab, terminal: this.terminalState, environment: this.#environment,
    }, rebuild, (effects) => {
      for (const { mode, threshold } of effects.thresholdWarnings) this._warnMaintenanceThreshold(mode, threshold);
      if (effects.resume) this._scheduleLimitResume(effects.resume);
      if (effects.usageWarning) console.warn(`[Session ${this.id}] Rejected restored usage: ${effects.usageWarning}`);
    });
  }

  get autoClearThreshold(): number {
    return this.terminalState.maintenanceSettings('clear').threshold;
  }

  get autoClearEnabled(): boolean {
    return this.terminalState.maintenanceSettings('clear').enabled;
  }

  get mode(): SessionMode {
    return this.#runtime.mode;
  }

  get subscriptionProfile(): SessionState['subscriptionProfile'] {
    const profile = this.#runtime.subscriptionProfile;
    return profile == null ? undefined : JSON.parse(profile);
  }

  set subscriptionProfile(profile: SessionState['subscriptionProfile']) {
    this.#runtime.setSubscriptionProfile(JSON.stringify(profile));
  }

  prepareModeSwitch(target: SessionMode) {
    const change = this.#runtime.modeSwitch(target);
    return {
      change,
      select: (current: () => boolean) => current() && this._applyModeSelection(
        target,
        (acceptsPrompts) => change.select(current() && this._providerEffectsAdmitted(), acceptsPrompts),
      ),
      restore: (current: () => boolean) => current() && this._applyModeSelection(
        change.original,
        (acceptsPrompts) => change.restore(current() && this._providerEffectsAdmitted(), acceptsPrompts),
      ),
    };
  }

  captureRuntimeSelection(): () => boolean {
    const generation = this.#runtime.generation();
    return () => this.#runtime.generationCurrent(generation);
  }

  /** Only the launch fields used to select a runtime. Avoid assembling terminal, task and history state. */
  runtimeModelSettings(effortField?: string) {
    const key = getCli(this.mode)?.launch.legacyConfigField;
    const field = legacyProviderFields.find(candidate => candidate === key);
    const options = field ? this.#providerOptions(field) as Record<string, unknown> | undefined : undefined;
    return {
      model: options?.model ?? (cliTakesSessionModel(this.mode) ? this._model : undefined),
      effort: effortField ? options?.[effortField] : this._effort,
    };
  }

  private get _resumeSessionId(): string | undefined {
    return this.#runtime.resumeId ?? undefined;
  }

  private get _cliVersion(): string {
    return this.#runtime.version ?? '';
  }

  /**
   * Point this session at another registered CLI for its NEXT launch. Nothing is restarted here: the caller restarts
   * the pane in place (restartCli) and puts the old mode back if that fails. Everything keyed to the session id
   * (identity, rooms, pin, OpenCode thread) stays, so switching back to `opencode` resumes the same thread.
   */
  setMode(mode: SessionMode): void {
    this._applyModeSelection(mode, (acceptsPrompts) => {
      this.#runtime.select(mode, acceptsPrompts);
      return true;
    });
  }

  private _applyModeSelection(mode: SessionMode, select: (acceptsPrompts: boolean) => boolean): boolean {
    this._assertProviderEffectAdmission();
    const entry = getCli(mode);
    if (!entry) throw new Error(`No CLI registry entry for mode ${mode}`);
    const display = mode !== this.mode && this.ptyProcess instanceof FrontAttachment ? this.ptyProcess : undefined;
    display?.setDisplayPolicy(attachedDisplayPolicy(mode));
    let applied = false;
    try {
      this.#hooks.retainWorkspacePreparation();
      this._invalidateWorkspaceHooks();
      applied = select(entry.capabilities.startMode !== 'shell');
    } finally {
      if (!applied && display && this.ptyProcess === display && this.mode !== mode) {
        display.setDisplayPolicy(attachedDisplayPolicy(this.mode));
      }
    }
    if (!applied) return false;
    if (entry.launch.resumeSelection !== 'claude-transcript') this.#conversation.cancelSelection();
    return true;
  }

  /** Stage an owner-selected runtime. The returned rollback never serializes private environment values. */
  configureRuntime(options: {
    mode: SessionMode; selection?: SessionState['subscriptionProfile']; env: Record<string, string>;
    customModel?: CustomModelBookkeeping;
    sourceKey: string; model?: string; effort?: string; effortField?: string; preserveRecipe?: boolean;
  }, originalCurrent: () => boolean = () => true): () => boolean {
    this._assertProviderEffectAdmission();
    const selection = JSON.stringify(options.selection);
    const change = this.#runtime.beginRuntimeChange(this.#environment, this.#conversation);
    const rollback = () => {
      const replacedMode = this.mode;
      if (!change.rollback(this.#runtime, this.#environment, this.#conversation)) return false;
      if (!options.preserveRecipe && replacedMode !== this.mode && this.ptyProcess instanceof FrontAttachment)
        this.ptyProcess.setDisplayPolicy(attachedDisplayPolicy(this.mode));
      return true;
    };
    if (options.preserveRecipe) {
      if (!originalCurrent()) throw new Error('The original runtime selection changed');
      change.refreshAccount(this.#runtime, this.#environment, {
        mode: options.mode,
        source: options.sourceKey,
        subscription: selection,
        environment: environmentEntries(options.env),
      });
      return rollback;
    }
    const previousLegacyField = getCli(this.mode)?.launch.legacyConfigField;
    const field = getCli(options.mode)?.launch.legacyConfigField;
    try {
      const applied = this._applyModeSelection(options.mode, (acceptsPrompts) => {
        if (!originalCurrent() || !this._providerEffectsAdmitted()) return false;
        change.replaceRecipe(this.#runtime, this.#environment, this.#conversation, {
          sessionId: this.id,
          mode: options.mode,
          acceptsPrompts,
          source: options.sourceKey,
          previousLegacyField,
          legacy: field ? {
            field,
            threadKey: legacySubscriptionThreadKey(options.mode) === 'continueSession' ? 'continue-session' : 'resume-session-id',
          } : undefined,
          subscription: selection,
          customModel: JSON.stringify(options.customModel),
          model: options.model,
          effort: options.effort,
          effortField: options.effortField,
          environment: environmentEntries(options.env),
        });
        return true;
      });
      if (!applied) throw new Error('The original runtime selection changed');
    } catch (error) {
      rollback();
      throw error;
    }
    return rollback;
  }

  get name(): string {
    return this.tab.name;
  }

  /** An explicit rename: the name is the user's from here on and auto-naming never touches it. */
  set name(value: string) {
    this.tab.rename(value);
  }

  renameIfChanged(value: string): boolean {
    return this.tab.renameIfChanged(value);
  }

  takeClaudeTitle(edit: import('./owner-auth/native-module.js').NativeSessionEdit) {
    try {
      if (getCli(this.mode)?.capabilities.transcript !== 'claude-jsonl' || this.remote || this.docker) return;
      return edit.takeTitle(this.registrationSource, this.tab, this.#conversation, this.#runtime);
    } catch (err) {
      console.warn(`[Session] Could not select the Claude title for ${this.id}:`, err);
      return;
    }
  }

  /**
   * Names the tab after its first prompt. Only a placeholder is eligible, and
   * the session stops being one whether or not the string changed: "first
   * prompt" means the first, not "every prompt until a rename". Returns
   * whether the name changed, so the caller knows whether to persist and
   * broadcast.
   */
  applyAutoName(title: string): boolean {
    return this.tab.autoNameTitle(title, nativeOffice().officeSessionNameLimit());
  }

  get nameSource(): SessionNameSource {
    return this.tab.nameSource;
  }

  /**
   * The name to pin on the Claude CLI as `--name`, or undefined to let Claude
   * title the conversation itself. `--name` is the prompt-box label, the
   * `/resume` picker entry and the terminal title all at once, and a pinned
   * title stops Claude generating its own, so only a name the user chose is
   * worth pinning. Pinning the `w1-myapp` placeholder gave every conversation
   * in a case the same `/resume` entry; an auto name is a cut of the first
   * prompt, which Claude's own generated title already beats.
   */
  get cliPinnedName(): string | undefined {
    return this.nameSource === 'manual' ? this.name : undefined;
  }

  setAutoClear(enabled: boolean, threshold?: number): void {
    if (!this.terminalState.configureMaintenance('clear', enabled, threshold)) this._warnMaintenanceThreshold('clear', threshold);
  }

  get autoCompactThreshold(): number {
    return this.terminalState.maintenanceSettings('compact').threshold;
  }

  get autoCompactEnabled(): boolean {
    return this.terminalState.maintenanceSettings('compact').enabled;
  }

  get autoCompactPrompt(): string {
    return this.terminalState.maintenancePrompt;
  }

  setAutoCompact(enabled: boolean, threshold?: number, prompt?: string): void {
    if (!this.terminalState.configureMaintenance('compact', enabled, threshold, prompt)) this._warnMaintenanceThreshold('compact', threshold);
  }

  get autoResumeEnabled(): boolean {
    return this.terminalState.resumeEnabled;
  }

  /** When the scheduled usage-limit auto-resume fires (epoch ms), or null. */
  get autoResumeAt(): number | null {
    return this.terminalState.resumeAt ?? null;
  }

  get compactingSince(): number | null {
    return this.terminalState.compactingSince ?? null;
  }

  /**
   * How often the agent's context was replaced or shortened while this office process watched: a compaction its harness
   * reported finished, a conversation it reported that is not the one it was on (a fresh launch, `/clear`, a switch to
   * another conversation), or a session start its harness reported by reading its memory brief (a CLI without office
   * hooks). Kept in memory only: a count that starts at zero after an office restart reminds nobody of anything.
   * Read by the assignment goal service (assignment-goal-service.ts), which tells the agent to reread the rules room.
   */
  get contextReset(): SessionContextReset {
    return this.terminalState.contextReset;
  }

  /** Record that the agent now works from a new or shortened context. */
  noteContextReset(cause: Exclude<SessionContextReset['cause'], 'none'>): void {
    this.terminalState.noteContextReset(cause, Date.now());
  }

  /** Observe the report and publish any native expiry to the browser. */
  noteCompaction(report: NativeCompactionReport): boolean {
    const changed = this.terminalState.noteCompaction(report, Date.now(), performance.now());
    if (changed && report === 'started') this._watchCompactionExpiry();
    return changed;
  }

  private _watchCompactionExpiry(): void {
    const expiry = this.terminalState.armCompactionExpiry(performance.now());
    if (!expiry) return;
    expiry.listen(() => {
      if (this.terminalState.expireCompaction(expiry, performance.now())) this.emit('compactingChanged');
    });
  }

  /** True while the session is paused on a Claude usage limit (auto-resume armed). */
  get isLimitPaused(): boolean {
    return this.autoResumeAt !== null;
  }

  setAutoResume(enabled: boolean): void {
    // The limit notice may have been displayed before the user enabled auto-resume.
    const scrollback = enabled && !isExternalCliMode(this.mode) ? this._terminalBuffer.tail(8192) : undefined;
    if (this.terminalState.configureResume(enabled)) this.emit('limitResumeCancelled', { reason: 'disabled' });
    if (scrollback !== undefined) {
      const schedule = this.terminalState.observeResume(scrollback, 'scrollback', Date.now());
      if (schedule) this._scheduleLimitResume(schedule);
    }
  }

  private _warnMaintenanceThreshold(mode: MaintenanceMode, threshold?: number): void {
    console.warn(`[Session ${this.id}] Invalid auto-${mode} threshold ${threshold}, using ${this.terminalState.maintenanceSettings(mode).threshold}`);
  }

  private _captureAutomationTransport(): () => boolean {
    return this._muxSession ? this._captureCapacityPane() : this.captureRuntimePublicationCurrent();
  }

  private async _dispatchAutomation(turn: NativeAutomationTurn, admitted: () => boolean): Promise<boolean> {
    if (this._isStopped || !admitted()) {
      turn.retire();
      return false;
    }
    const command = turn.command(this.isWorking);
    if (!command) return false;
    try {
      return await this.writeViaMux(command, {
        admitted,
        effectAdmitted: () => !this.isWorking && !this.composerHeldByMove && turn.writeCurrent(),
      });
    } catch (error) {
      console.warn(`[Session ${this.id}] Automation terminal write did not settle:`, error);
      return false;
    }
  }

  private _checkTokenMaintenance(): void {
    const tokens = this.#usage.totalTokens;
    const admitted = this._captureAutomationTransport();
    const mode = this.terminalState.startMaintenance(
      tokens,
      (turn) => this._dispatchAutomation(turn, admitted),
      (outcome) => {
        if (this._isStopped || !admitted() || !this.terminalState.maintenanceCooling(outcome.generation)) return;
        const { tokens, threshold, prompt } = outcome;
        if (outcome.mode === 'compact') {
          this.emit('autoCompact', { tokens, threshold, prompt: prompt ?? undefined });
        } else {
          this.#usage.clearTokens();
          this.emit('autoClear', { tokens, threshold });
        }
      },
    );
    if (mode) console.log(`[Session ${this.id}] Auto-${mode} triggered at ${tokens} tokens`);
  }

  private _scheduleLimitResume(schedule: NativeResumeSchedule): void {
    const { attempt, delayMs, matched, resetAt, at } = schedule;
    const admitted = this._captureAutomationTransport();
    console.log(`[Session ${this.id}] Usage-limit pause detected ("${matched.slice(0, 60)}"), auto-resume in ${Math.round(delayMs / 60000)}min`);
    attempt.listen(
      (turn) => this._dispatchAutomation(turn, admitted),
      (report) => {
        const event = report.take();
        if (!event || this._isStopped || !admitted()) return;
        if (event.reason) {
          this.emit('limitResumeCancelled', { reason: event.reason });
        } else if (event.attempt != null) {
          this.emit('limitResume', { attempt: event.attempt });
        }
      },
    );
    this.emit('limitPauseScheduled', { resetAt, resumeAt: at, matched });
  }

  get imageWatcherEnabled(): boolean {
    return this.tab.imageWatcher;
  }

  set imageWatcherEnabled(enabled: boolean) {
    this.tab.imageWatcher = enabled;
  }

  /** Whether this session is pinned to the top of the session manager (COD-139). */
  get pinned(): boolean {
    return this.pinnedAt !== null;
  }

  /** When the session was pinned (epoch ms), or null when unpinned. */
  get pinnedAt(): number | null {
    return this.tab.pinnedAt ?? null;
  }

  /**
   * Set pin state (COD-139). Pinning stamps pinnedAt with now so the pinned
   * group orders most-recently-pinned first; unpinning clears it. Idempotent:
   * re-pinning an already-pinned session refreshes its pinnedAt.
   */
  setPinned(pinned: boolean): void {
    this.tab.setPin(pinned, Date.now());
  }

  get flickerFilterEnabled(): boolean {
    return this.tab.flickerFilter;
  }

  set flickerFilterEnabled(enabled: boolean) {
    this.tab.flickerFilter = enabled;
  }

  isIdle(): boolean {
    return this._status === 'idle';
  }

  isBusy(): boolean {
    return this._status === 'busy';
  }

  /** The selected native thread can be visible here before the first saved snapshot. */
  get nativeResumeThread(): string | undefined {
    return nativeResumeThread({
      id: this.id,
      mode: this.mode,
      openCodeConfig: this._openCodeConfig,
      codexConfig: this._codexConfig,
      resumeSessionId: this._resumeSessionId,
    });
  }

  /** The OpenCode thread the next start resumes (`--session`), if any. */
  get openCodeThread(): string | undefined {
    const thread = this._openCodeConfig?.continueSession;
    return typeof thread === 'string' && thread.length > 0 ? thread : undefined;
  }

  /**
   * Point the next start at another OpenCode thread. The running CLI is untouched: the change takes
   * effect on the next start (an in-place restart or a reboot restore). A forking config is refused,
   * because every start would fork the thread again.
   */
  setOpenCodeThread(thread: string): void {
    if (legacyThreadBinding(this.mode)?.kind !== 'forkable-continue') throw new Error('Only an OpenCode-compatible session has a thread');
    if (this._openCodeConfig?.forkSession === true) throw new Error('This session forks its thread on every start');
    this.#runtime.setProviderOptions('openCodeConfig', JSON.stringify({ ...this._openCodeConfig, continueSession: thread }));
  }

  isRunning(): boolean {
    return this._status === 'idle' || this._status === 'busy';
  }

  get attachmentHistory(): SessionAttachmentHistoryItem[] {
    return JSON.parse(this.terminalState.publicAttachmentHistory());
  }

  upsertAttachmentHistory(item: SessionAttachmentHistoryItem): void {
    this.terminalState.upsertAttachment(JSON.stringify(item));
  }

  restoreAttachmentHistory(history: SessionAttachmentHistoryItem[] | undefined): void {
    this.terminalState.restoreAttachments(JSON.stringify(history ?? []));
  }

  getAttachmentHistoryForPersist(): SessionAttachmentHistoryItem[] | undefined {
    const history = this.terminalState.savedAttachmentHistory();
    return history == null ? undefined : JSON.parse(history);
  }

  toState(): SessionState {
    const children = this.childAgentIds;
    const conversationChain = this.claudeSessionChain;
    const { totalCost, inputTokens, outputTokens } = this.#usage.totals;
    const attachmentHistory = this.attachmentHistory;
    const banner = this.#runtime.cliBanner;
    const { enabled: niceEnabled, niceValue } = this.niceConfig;
    const clear = this.terminalState.maintenanceSettings('clear');
    const compact = this.terminalState.maintenanceSettings('compact');
    return {
      id: this.id,
      pid: this.pid,
      status: this._status,
      workingDir: this.workingDir,
      remote: this._remote,
      docker: this._docker,
      owner: this.owner,
      parentSessionId: this.parentSessionId,
      currentTaskId: this.currentTaskId,
      createdAt: this.createdAt,
      lastActivityAt: this.#clock.publishedAt,
      name: this.name,
      nameSource: this.nameSource,
      mode: this.mode,
      ...(this.subscriptionProfile && { subscriptionProfile: this.subscriptionProfile }),
      runtimeThreads: this._runtimeThreadState(),
      autoClearEnabled: clear.enabled,
      autoClearThreshold: clear.threshold,
      autoCompactEnabled: compact.enabled,
      ...(this.compactingSince !== null ? { compactingSince: this.compactingSince } : {}),
      autoCompactThreshold: compact.threshold,
      autoCompactPrompt: this.autoCompactPrompt,
      autoResumeEnabled: this.autoResumeEnabled,
      autoResumeAt: this.autoResumeAt ?? undefined,
      promptCache: this.promptCache ?? undefined,
      statusLineExporter: this._muxSession?.statusLine,
      imageWatcherEnabled: this.imageWatcherEnabled,
      pinned: this.pinned || undefined,
      pinnedAt: this.pinned ? (this.pinnedAt ?? undefined) : undefined,
      totalCost,
      inputTokens,
      outputTokens,
      parentAgentId: this.parentAgentId || undefined,
      childAgentIds: children.length > 0 ? children : undefined,
      niceEnabled,
      niceValue,
      color: this.color,
      flickerFilterEnabled: this.flickerFilterEnabled,
      cliMouseTracking: (this.ptyProcess instanceof FrontAttachment
        ? this.ptyProcess.mouseTracking : this.terminalState.mouseTracking) || undefined,
      cliVersion: this._cliVersion || undefined,
      cliModel: banner.model || undefined,
      cliAccountType: banner.accountType || undefined,
      cliLatestVersion: banner.latestVersion || undefined,
      openCodeConfig: this._openCodeConfig,
      codexConfig: this._codexConfig,
      geminiConfig: this._geminiConfig,
      antigravityConfig: this._antigravityConfig,
      piConfig: this._piConfig,
      grokConfig: this._grokConfig,
      deepSeekConfig: this._deepSeekConfig,
      ompConfig: this._ompConfig,
      resumeSessionId: this._resumeSessionId,
      effort: this._effort,
      // Claude only: for any other CLI `_model` is inert (its model lives in its own config
      // object) and may be the app-wide Claude default cron handed it.
      model: cliTakesSessionModel(this.mode) ? this._model : undefined,
      advisorModel: this._advisorModel,
      customModel: this.customModel,
      displayModel: this.displayModel,
      // COD-118: runtime-only — surfaced so the frontend can require explicit user
      // intent before restarting a crash-looped session. Deliberately NOT restored
      // by the constructor: a Reverie restart starts with a fresh breaker so boot
      // recovery can re-attach.
      respawnBlocked: this.respawnBlocked || undefined,
      // Ark0N/Codeman#446 — the agent in this pane has exited, published here so
      // it rides the existing `session:updated` broadcast and lands in state.json
      // through the same persist. `status` and `pid` above stay untouched by it.
      paneExit: this.paneExit,
      runtimeHealth: this.runtimeHealth,
      runtimeHealthScope: this.runtimeHealthScope,
      workerViewerReconnect: this.workerViewerReconnect,
      viewerInputHeld: this.viewerInputHeld,
      providerDispatchHeld: this.providerDispatchHeld,
      providerDispatchHoldKind: this.providerDispatchHoldKind ?? null,
      providerInputHeld: this.providerInputHeld,
      // Live diagnostics: a pane observation admits input while the launch denial stands.
      providerPresence: this.providerPresence ?? null,
      // Retained private view currency only; never fresh native health or an effect grant.
      ...(this._docker?.continuation ? { dockerProviderViewCurrent: this.dockerContinuationViewCurrent } : {}),
      ...(this.terminalInputHeld ? {terminalInputHeld: true} : {}),
      viewerInspectionRequested: this.viewerInspectionRequested,
      attachmentHistory: attachmentHistory.length > 0 ? attachmentHistory : undefined,
      lastSubmitAt: this.lastSubmitAt || undefined,
      // Only a chain the CLI's own hooks vouched for is persisted, and only when
      // the pane actually moved conversation. Its LAST entry is the live one, so
      // it is also what restores `claudeSessionId` across a restart — `start()`
      // resets that field to the launch id at three separate points, which is
      // why a recovered pane otherwise shows its pre-/clear transcript forever.
      claudeSessionChain: conversationChain.length > 0 ? [...conversationChain] : undefined,
      claudeSessionIdPending: this.claudeSessionIdPending || undefined,
      // envOverrides intentionally NOT on the public SessionState type — they must not
      // leak into SSE / GET /api/sessions broadcasts (schema allows OPENCODE_*, which
      // can carry secrets). For disk persistence, the web server calls
      // getEnvOverridesForPersist() and writes alongside state.
    };
  }

  /** A saved plan-generation recipe that already records its permission mode
   * keeps recording it when a later ordinary continuation relaunches it, so
   * the launch fingerprint taken from that saved state still matches. */
  retainPermissionRecipe(): void {
    this.terminalState.retainPermissionRecipe();
  }
  /** Provider recipe DATA only, without runtime/view getters. Never an API serializer or a grant. */
  providerRecipeState() {
    const persistentRecord = resolvedStockProtocol(this.mode)?.shipped.capabilities.rebootRestore === 'persistent-record';
    const conversationChain = this.claudeSessionChain;
    return {
      mode: this.mode,
      claudeMode: persistentRecord ? undefined : this._claudeMode,
      allowedTools: persistentRecord ? undefined : this._allowedTools,
      workingDir: this.workingDir,
      subscriptionProfile: this.subscriptionProfile,
      model: cliTakesSessionModel(this.mode) ? this._model : undefined,
      effort: this._effort,
      advisorModel: this._advisorModel,
      customModel: this.customModel,
      runtimeThreads: this._runtimeThreadState(),
      openCodeConfig: this._openCodeConfig,
      codexConfig: this._codexConfig,
      geminiConfig: this._geminiConfig,
      antigravityConfig: this._antigravityConfig,
      piConfig: this._piConfig,
      grokConfig: this._grokConfig,
      deepSeekConfig: this._deepSeekConfig,
      ompConfig: this._ompConfig,
      resumeSessionId: this._resumeSessionId,
      claudeSessionChain: conversationChain.length > 0 ? [...conversationChain] : undefined,
      __envOverrides: this.getEnvOverridesForPersist(),
      __customModel: this.getCustomModelForPersist(),
    };
  }
  /** Disk snapshot for the saved-row writer and launch recovery. */
  toPersistedState(): SessionState {
    return this.#persistedSnapshot('ordinary');
  }

  #persistedSnapshot(kind: 'ordinary' | 'stopped-employee'): SessionState {
    return this.terminalState.persistedSnapshot(this.toState(), {
      kind,
      privateFields: {
        __envOverrides: this.getEnvOverridesForPersist(),
        __attachmentHistory: this.getAttachmentHistoryForPersist(),
        __customModel: this.getCustomModelForPersist(),
      },
      permissions: { claudeMode: this._claudeMode, allowedTools: this._allowedTools },
      planReplacement: !!this._docker?.continuation?.planReplacement,
      anthropicAccount: accountReplacementProfile(this.mode)?.name === 'anthropic-account-v1',
    });
  }

  private _runtimeThreadState(): Record<string, string> {
    return Object.fromEntries(this.#conversation.runtimeThreads().map(({ key, thread, legacyJson }) =>
      [key, typeof thread === 'string' ? thread : JSON.parse(legacyJson)]));
  }

  private _captureProviderLaunchRecipe(usesMux?: boolean): () => boolean {
    const check = this.#environment.captureLaunch(this._providerLaunchRecipe(usesMux));
    return () => this.#environment.launchCurrent(check, this._providerLaunchRecipe(usesMux));
  }

  private _providerLaunchRecipe(usesMux = this.terminalState.usesMux): string {
    const state = this.toState();
    const fields = ['mode', 'owner', 'workingDir', 'subscriptionProfile', 'claudeMode', 'model', 'allowedTools',
      'effort', 'advisorModel', 'niceEnabled', 'niceValue', 'resumeSessionId', 'openCodeConfig', 'codexConfig',
      'geminiConfig', 'antigravityConfig', 'piConfig', 'grokConfig', 'deepSeekConfig', 'ompConfig', 'remote', 'docker'];
    return JSON.stringify([fields.map(key => (state as unknown as Record<string, unknown>)[key]),
      this._customModel, this._runtimeThreadState(), usesMux,
      this._claudeMode, this._allowedTools, this._model, this.niceConfig, this._resumeSessionId]);
  }

  /**
   * Returns a subset of env overrides safe for disk persistence (state.json).
   * Only non-sensitive `CLAUDE_CODE_*` keys and named login directories (paths, not
   * secrets — losing them across a restart would silently move a session back
   * to the default Claude account, #255) are included. `OPENCODE_*` keys are
   * filtered out because the schema permits them and they can carry secrets
   * (e.g., OPENCODE_API_KEY); secrets must not land in `~/.reverie/state.json`.
   * Must NOT be included in any API-bound serializer — see toState() comment.
   */
  getEnvOverridesForPersist(): Record<string, string> | undefined {
    const entries = this.#environment.persisted(!!this.subscriptionProfile);
    return entries ? Object.fromEntries(entries.map(({ key, value }) => [key, value])) : undefined;
  }

  /**
   * Environment for the next launch only, derived at launch time from the
   * endpoint store (values that are never saved, such as a local model key).
   * A key that state.json records is recipe data and is left alone here, so
   * this can never change the saved recipe or a launch fingerprint taken from
   * it. Returns the keys it actually merged.
   */
  mergeLaunchEnvironment(environment: Readonly<Record<string, string>>): string[] {
    return this.#environment.mergeLaunch(environmentEntries(environment), !!this.subscriptionProfile);
  }

  toDetailedState() {
    return {
      ...this.toLightDetailedState(),
      textOutput: this._textOutput.value,
      terminalBuffer: this._terminalBuffer.value,
    };
  }

  /**
   * Lightweight detailed state that excludes heavy buffers (textOutput, terminalBuffer).
   * Use for SSE session:updated broadcasts where buffers aren't needed.
   * Full buffers are fetched on-demand via /api/sessions/:id/terminal.
   */
  toLightDetailedState() {
    const { state, observation, buffers } = this.lightReadSnapshot();
    return nativeOffice().officeLightSessionRead(state, observation, buffers);
  }

  /** Public session state and live observations for the front's HTTP projection. */
  lightReadSnapshot() {
    return {
      state: this.toState(),
      observation: {
        claudeSessionId: this.claudeSessionId,
        isWorking: this.isWorking,
        watching: this.watching,
        paneDialog: this.paneDialog,
        lastPromptTime: this.lastPromptTime,
        taskStats: this.taskStats,
        taskTree: this._sessionOutput.backgroundTaskRows(false),
      },
      buffers: {
        terminalBufferSize: this._terminalBuffer.length,
        textOutputSize: this._textOutput.length,
        messageCount: this._sessionOutput.promptMessageCount,
        maxTerminalBuffer: MAX_TERMINAL_BUFFER_SIZE,
        maxTextOutput: MAX_TEXT_OUTPUT_SIZE,
        maxMessages: MAX_MESSAGES,
      },
    };
  }

  /**
   * Starts an interactive Claude CLI session with full terminal support.
   *
   * This spawns Claude CLI in interactive mode with the configured permission
   * mode (default: `--dangerously-skip-permissions`). If mux wrapping is enabled,
   * the session runs inside a tmux session for persistence across disconnects.
   *
   * @throws {Error} If a process is already running in this session
   *
   * @example
   * ```typescript
   * const session = new Session({ workingDir: '/project', useMux: true });
   * await session.startInteractive();
   * session.on('terminal', (data) => process.stdout.write(data));
   * session.write('help me with this code\r');
   * ```
   */
  private async _setupOrAttachMuxSession(options: {
    createSessionOptions: import('./mux-interface.js').CreateSessionOptions;
    trust?: LaunchTrust;
    spawnErrLabel: string;
    admitted?: () => boolean;
  }): Promise<() => MuxStartupResult> {
    return this._withPaneLifecycle(async (permit) => {
      const mux = this._mux!;
      const original = this._muxSession;
      const owner = this.owner;
      const mode = this.mode;
      const terminal = this.terminalState;
      const capture = (pane: MuxSession | null) => pane ? mux.capturePaneRegistration?.(this.id, pane) : undefined;
      const witness = capture(original);
      const registered = (receipt: (() => boolean) | undefined) =>
        !mux.capturePaneRegistration || (receipt ? receipt() : !mux.getSession(this.id));
      const attempt = this.#hookStartAttempt;
      const sameTarget = () => this._mux === mux && this.owner === owner && this.mode === mode;
      const launchSelected = () => (!options.admitted || options.admitted()) && this._hookStartCurrent() && sameTarget();
      const current = () => launchSelected() && terminal.lifecycleCurrent(permit);
      const originalCurrent = () => current() && this._muxSession === original && registered(witness);
      const requireCurrent = (admitted: () => boolean) => {
        if (!admitted()) throw new MuxMutationRefusedError('changed');
      };
      requireCurrent(originalCurrent);
      const pane = original ? await this._observeMuxStartupPane(mux, original.muxName) : undefined;
      requireCurrent(originalCurrent);
      const plan = terminal.planMuxStartup(permit, {
        pane,
        provider: this._providerEffectsAdmitted(),
        boxedViewer: this.dockerContinuationViewCurrent,
        ownerStop: ownerStopPending(this.id),
        attachOnly: this.#identity.workerAttachOnly,
      });
      if (!plan) throw new MuxMutationRefusedError('changed');
      let createdPane: { pane: MuxSession; registration?: () => boolean } | undefined;
      let directDispatch: HookProviderDispatch | undefined;
      const create = async (recreating: boolean) => {
        requireCurrent(originalCurrent);
        const launch = { ...options.createSessionOptions, ...options.trust };
        const pinned = recreating ? await this._buildRespawnPaneOptionsWithResumePin() : undefined;
        requireCurrent(originalCurrent);
        const replacement = recreating && original ? await this._observeMuxStartupPane(mux, original.muxName) : undefined;
        requireCurrent(originalCurrent);
        const refusal = terminal.takeMuxStartupCreation(plan, replacement, ownerStopPending(this.id));
        if (refusal) this._refuseMuxStartup(refusal);
        if (pinned) {
          launch.claudeResumeCandidates = pinned.claudeResumeCandidates;
          if (pinned.resumeSessionId && !pinned.claudeResumeCandidates) {
            launch.resumeSessionId = pinned.resumeSessionId;
            this.#runtime.setResumeId(pinned.resumeSessionId);
          }
        }
        this._requireMuxStartupProcess();
        const dispatch = this._stageStartHookDispatch();
        Object.assign(launch, this._muxDispatchOptions(dispatch,
          () => this.clearPaneExitForNewPane(this.viewerInputHeld)));
        let created: MuxSession;
        try {
          created = await mux.createSession({ ...launch, admitted: () =>
            originalCurrent() && !ownerStopPending(this.id) && (!launch.admitted || launch.admitted()) });
        } catch (error) {
          await this._fallbackAfterMuxCreation(error, plan, dispatch, mux, originalCurrent);
          directDispatch = dispatch;
          return undefined;
        }
        dispatch.adoptCreatedMuxSession(created, plan);
        requireCurrent(current);
        createdPane = { pane: created, registration: capture(created) };
        console.log('[Session] Created mux session:', created.muxName);
      };
      let respawn: MuxStartupRespawn | undefined;
      let viewer: { client: SessionClient; current: () => boolean } | undefined;
      const attach = async () => {
        const attachment = terminal.takeMuxStartupAttachment(plan);
        const selected = attachment?.restored ? original : createdPane?.pane;
        const receipt = attachment?.respawned ? respawn?.registration : attachment?.restored ? witness : createdPane?.registration;
        if (!attachment || !selected || (mux.capturePaneRegistration && !receipt))
          throw new MuxMutationRefusedError('changed');
        const samePane = () => this._muxSession === selected && registered(receipt);
        const selectedCurrent = () => current() && samePane();
        requireCurrent(selectedCurrent);
        if (attachment.restored) this.clearPaneExitForNewPane(this.viewerInputHeld);
        const client = await this._attachExistingMuxClient(options.spawnErrLabel, () => requireCurrent(selectedCurrent), () => {
          if (!terminal.acknowledgeMuxStartupAttachment(plan)) throw new MuxMutationRefusedError('changed');
        });
        viewer = { client, current: () => samePane() && this.ptyProcess === client };
      };
      const complete = await runNativeTurns(plan, async action => {
        switch (action) {
          case 'confirm-held-viewer': {
            requireCurrent(originalCurrent);
            if (!original) throw new MuxMutationRefusedError('changed');
            const confirmed = await this._observeMuxStartupPane(mux, original.muxName);
            requireCurrent(originalCurrent);
            return terminal.confirmMuxStartupView(plan, confirmed);
          }
          case 'respawn':
            requireCurrent(originalCurrent);
            respawn = await this._respawnMuxStartup(plan, mux, originalCurrent, current, options.trust);
            break;
          case 'create':
          case 'recreate':
            await create(action === 'recreate');
            break;
          case 'attach':
            await attach();
            break;
          default:
            this._refuseMuxStartup(action);
        }
        return true;
      });
      if (!complete) throw new MuxMutationRefusedError('changed');
      // Recheck at the consumer, after the pane permit has been released.
      // Never infer permission to spawn from an empty client slot.
      return (): MuxStartupResult => {
        const admitted = launchSelected();
        // A request can lose admission while the original paid process
        // already exists. Keep observing its exact client for recovery.
        const dispatched = attempt && this.#hookStartAttempt === attempt && attempt.operation?.providerAttempted();
        const unchanged = viewer
          ? (admitted || dispatched) && sameTarget() && viewer.current()
          : admitted && this._muxSession === original && registered(witness) && !this.ptyProcess;
        const adoptDirect = unchanged && !viewer ? directDispatch?.prepareDirectMuxDelivery() : undefined;
        const delivery = terminal.takeMuxStartupDelivery(plan,
          !unchanged ? 'changed' : viewer ? 'original' : 'vacant');
        if (delivery.kind === 'direct') {
          const key = terminal.muxSlot;
          if (!key) throw new MuxMutationRefusedError('changed');
          this.#muxHandles.set(key, { mux, pane: null });
          if (!adoptDirect) throw new MuxMutationRefusedError('changed');
          adoptDirect();
          return delivery;
        }
        if (delivery.kind !== 'attached' || !viewer) throw new MuxMutationRefusedError('changed');
        if (!admitted) return { kind: 'observe', client: viewer.client };
        return {
          kind: 'attached',
          client: viewer.client,
          isRestored: delivery.restored || this.#dockerContinuationView !== undefined,
          respawnedResumeId: respawn?.resumeId,
          respawnedDeadPane: delivery.respawned,
        };
      };
    });
  }

  private async _fallbackAfterMuxCreation(error: unknown, plan: NativeMuxStartup,
    dispatch: HookProviderDispatch, mux: TerminalMultiplexer, current: () => boolean): Promise<void> {
    // A refused launch has no authority to fall back to a different transport.
    if (error instanceof MuxMutationRefusedError || !dispatch.staged() || dispatch.attempted()) throw error;
    if (!current()) throw new MuxMutationRefusedError('changed');
    const target = muxNameForSession(this.id);
    const original = this._muxSession?.muxName;
    const observe = (name: string) => this._observeMuxStartupPane(mux, name).catch(() => 'unknown' as const);
    const [targetPane, distinctOriginal] = await Promise.all([
      observe(target),
      original && original !== target ? observe(original) : undefined,
    ]);
    if (!current()) throw new MuxMutationRefusedError('changed');
    const fallback = this.terminalState.takeMuxStartupFallback(plan, {
      target: targetPane,
      original: original === target ? targetPane : distinctOriginal,
      provider: this._providerEffectsAdmitted(),
      ownerStop: ownerStopPending(this.id),
      originalTransportRequired: Boolean(this._docker?.continuation || this._workerResourceLaunch || this._remote?.owned === false),
      dispatchAttempted: dispatch.attempted(),
    });
    if (fallback === 'unconfirmed-pane') throw new MuxMutationRefusedError('unconfirmed');
    if (fallback !== 'direct') throw error;
    this._requireDirectPtyMode();
    console.error('[Session] Failed to create mux session, falling back to direct PTY:', error);
  }

  private async _observeMuxStartupPane(mux: TerminalMultiplexer, name: string): Promise<NativeMuxStartupPane> {
    if (mux.observeStartupPane) return mux.observeStartupPane(name);
    if (!mux.muxSessionExists(name)) return 'missing';
    return mux.isPaneDead(name) ? 'dead' : 'live';
  }

  private _requireDirectPtyMode(): void {
    // Mux-only CLIs depend on socket-scoped environment and status reporting.
    if (getCli(this.mode)?.capabilities.requiresMux) {
      throw new Error(`${getModeLabel(this.mode)} sessions require tmux. Direct PTY fallback is not supported.`);
    }
  }

  private _refuseMuxStartup(action: NativeMuxStartupRefusal): never {
    switch (action) {
      case 'unconfirmed-pane': throw new MuxMutationRefusedError('unconfirmed');
      case 'owner-stop-held': throw new Error(OWNER_STOP_HELD);
      case 'viewer-endpoint': throw new WorkerViewerEndpointCustodyError();
      case 'unconfirmed-respawn': throw new Error('Provider respawn outcome is unconfirmed');
      case 'changed': throw new MuxMutationRefusedError('changed');
      case 'provider-held':
        if (this.#dockerContinuationView) this._requireDockerContinuationView();
        this._assertProviderEffectAdmission();
        throw new MuxMutationRefusedError('changed');
    }
  }

  private _requireMuxStartupProcess(): void {
    if (this.#dockerContinuationView) this._requireDockerContinuationView();
    else this._refuseNewProviderWhileRecoveryHeld();
  }

  private async _respawnMuxStartup(plan: NativeMuxStartup, mux: TerminalMultiplexer,
    originalCurrent: () => boolean, current: () => boolean, trust?: LaunchTrust): Promise<MuxStartupRespawn | undefined> {
    const original = this._muxSession!;
    const attempt = this.#hookStartAttempt;
    const placement = captureMuxPanePlacement(mux, this.id, original);
    const mode = original.mode;
    this._requireMuxStartupProcess();
    this._pinOmpRespawnId();
    const options = await this._buildRespawnPaneOptionsWithResumePin();
    if (!originalCurrent()) throw new MuxMutationRefusedError('changed');
    this._requireMuxStartupProcess();
    if (!this.terminalState.takeMuxStartupRespawn(plan, ownerStopPending(this.id)))
      throw new MuxMutationRefusedError('changed');
    const dispatch = this._stageStartHookDispatch();
    Object.assign(options, this._muxDispatchOptions(dispatch));
    const removals = this.#environment.captureRemovals();
    options.unsetEnvKeys = removals.keys ?? undefined;
    const pid = await mux.respawnPane({ ...options, ...trust, onlyIfDead: true, admitted: () =>
      originalCurrent() && !ownerStopPending(this.id) && (!options.admitted || options.admitted()) });
    const attempted = dispatch.attempted();
    const confirmed = this.terminalState.settleMuxStartupRespawn(plan, pid ?? undefined, attempted);
    if (confirmed == null || this._muxSession !== original) throw new MuxMutationRefusedError('changed');
    if (confirmed && attempt?.onRespawn) {
      if (attempt !== this.#hookStartAttempt || !placement() || original.mode !== mode || original.pid !== pid)
        throw new MuxMutationRefusedError('changed');
      attempt.onRespawn(captureMuxPaneIdentity(mux, this.id, original));
    }
    if (!current()) throw new Error(launchRefusals.changed);
    if (pid == null && !attempted) dispatch.settle(false);
    if (!confirmed) return undefined;
    const registration = mux.capturePaneRegistration?.(this.id, original);
    if (mux.capturePaneRegistration && (!registration || original.pid !== pid))
      throw new MuxMutationRefusedError('changed');
    if (!options.workerAttachOnly && this._remote?.owned !== false) this.#environment.acknowledgeRemovals(removals);
    return {resumeId: options.resumeSessionId, registration};
  }

  /** Attach only to the already selected local mux; never creates or respawns its command. */
  private async _attachExistingMuxClient(
    spawnErrLabel: string, admitted: () => void, acknowledge?: () => void
  ): Promise<SessionClient> {
    const mux = this._mux!;
    const pane = this._muxSession!;
    const truecolor = cliExportsTruecolor(this.mode);
    const testTransport = IS_TEST_MODE && !terminalStateInFront();
    try {
      admitted();
      let owned: FrontAttachment | undefined;
      if (!testTransport && mux.attachClient) {
        const recording = this._terminalBuffer instanceof FrontTerminalRecording
          ? this._terminalBuffer.displayHandle() : undefined;
        owned = await mux.attachClient(pane, DEFAULT_PTY_SIZE.cols, DEFAULT_PTY_SIZE.rows, truecolor, {
          policy: attachedDisplayPolicy(this.mode), recording,
        });
      }
      if (owned) {
        try {
          admitted();
          if (this._mux !== mux || this._muxSession !== pane || mux.getSession(pane.sessionId) !== pane ||
            pane.sessionId !== this.id || pane.owner !== this.owner || this.ptyProcess)
            throw Error('The terminal registration changed during attach');
          if (this._docker?.continuation && !isDeepStrictEqual(pane.docker, this._docker))
            throw Error('The local attach placement changed');
          acknowledge?.();
        } catch (error) {
          await owned.end();
          throw error;
        }
        this.ptyProcess = owned;
        this.#dockerPlanLocalClient = this._docker?.continuation
          ? new FrontDockerPlanLocalClient(owned, mux, pane)
          : undefined;
        return owned;
      }
      if (!testTransport) throw new TerminalLaneFault(503, 'The native terminal attachment is unavailable');

      // Isolated console tests use an echo child without starting a tmux client.
      const { cols: ptyCols, rows: ptyRows } = DEFAULT_PTY_SIZE;
      const client = this.#spawnConsolePty(() =>
        pty.spawn(process.execPath, ['-e', TEST_PTY_SCRIPT], {
          name: 'xterm-256color',
          cols: ptyCols,
          rows: ptyRows,
          cwd: resolveMuxAttachCwd(this.workingDir, this._remote, this._docker),
          // COD-75: a CLI that declares `export COLORTERM=truecolor` gets it on the ATTACH
          // client too. Both sides read the same registry entry, which is what stops the
          // attach client and the tmux session from disagreeing — they used to be two
          // hand-maintained lists of mode names that had to be edited in lockstep.
          env: muxAttachEnvironment(truecolor),
        })
      );
      if (acknowledge) {
        try {
          admitted();
          acknowledge();
        } catch (error) {
          await this.#stopConsolePty(client, this.#stopAuthority(client), () => {}, false);
          throw error;
        }
      }
      this.ptyProcess = client;
      this.#dockerPlanLocalClient = undefined;
      if (this._docker?.continuation) {
        try {
          if (this._muxSession?.sessionId !== this.id || this._muxSession.owner !== this.owner ||
            !isDeepStrictEqual(this._muxSession.docker, this._docker))
            throw Error('The local attach placement changed');
          this.#dockerPlanLocalClient = DockerPlanLocalClient.capture(this.ptyProcess, mux, this._muxSession!);
        } catch {
          // Unknown capture never authorizes late PID adoption or a signal.
        }
      }
      this.terminalState.recordPtySize(ptyCols, ptyRows);
      return this.ptyProcess;
    } catch (spawnErr) {
      console.error(`[Session] Failed to spawn PTY for ${spawnErrLabel}:`, spawnErr);
      this.emit('error', `Failed to attach to mux session: ${spawnErr}`);
      throw spawnErr;
    }
  }

  /**
   * Kill and relaunch this session's CLI process IN PLACE — same pane, same tmux
   * session, fresh env/args from current state. Custom Model Endpoint Profiles
   * (docs/custom-model-endpoints-plan.md) is the first caller: after `setCustomModel()` merges new
   * env vars into the live session environment, the running CLI still has the old env
   * (inherited at its own process start, not live-reloaded), so switching a
   * session's model/endpoint requires this restart to actually take effect.
   *
   * @returns true if the pane was respawned, false otherwise (no mux session, or
   *   the mux session is gone).
   */
  async restartCli(stillCurrent: () => boolean = () => true, admitted: () => boolean = stillCurrent): Promise<boolean> {
    this.assertRestartCliPreflight();
    if (this._remote) return false;
    return this._withPaneLifecycle(permit => this._doRestartCli(permit, 'force', stillCurrent, admitted));
  }

  /** An attach-only viewer is available only for a local isolated worker pane. */
  get workerViewerReconnect(): boolean {
    const boxed = !!this._docker?.continuation && this._docker.owned === false && !!this._muxSession;
    return (boxed || (this._workerBacked && this.paneExitApplies)) && !this._isStopped && !!this._mux?.readPaneLiveness;
  }

  /** Replace only a naturally exited website client of this exact provider.
   * The private Engine view owns native placement/incarnation; no launch owner,
   * provider receipt, composer content or unknown-input history is retired. */
  async reconnectDockerContinuationView(view: DockerEmployeeProviderView, admitted: () => boolean,
    fresh: () => Promise<DockerEmployeeProviderView>, publish?: () => void): Promise<boolean> {
    traceViewerCheck(this.id, 'session');
    const docker = this._docker, mux = this._mux, pane = this._muxSession;
    if (!docker?.continuation || docker.owned !== false || !mux?.readPaneLiveness || !pane ||
      this._remote || this._workerBacked || this._isStopped || this._closing || this.paneLifecycleInFlight ||
      this.terminalState.muxWriting || (!this.ptyProcess && this._pid !== null)) return false;
    const pending = this.#dockerViewerRepair;
    if (!pending && (!this.terminalState.clientLost || this.ptyProcess !== null || this._pid !== null)) return false;
    if (this.ptyProcess && (!pending || pending.client !== this.ptyProcess || pending.pane !== pane)) return false;
    traceViewerCheck(this.id, 'pane-issuance');
    const outer = mux.dockerViewerPane?.(this.id, pane);
    if (!outer || (pending?.outer && pending.outer !== outer)) return false;
    traceViewerCheck(this.id, 'descriptor');
    const recipeCurrent = this._captureProviderLaunchRecipe(), placement = structuredClone(docker), paneName = pane.muxName;
    const oldView = this.#dockerContinuationView, launch = this._dockerContinuationLaunch;
    const descriptor = view.descriptor;
    if ((oldView && !isDeepStrictEqual(oldView.descriptor, descriptor)) ||
      (pending && !isDeepStrictEqual(pending.descriptor, descriptor))) return false;
    let attempt: NativePaneOperation | undefined;
    const current = () => admitted() && !this._isStopped && !this._closing && !this.terminalState.muxWriting &&
      (!attempt || this.terminalState.lifecycleCurrent(attempt)) &&
      this._docker === docker && isDeepStrictEqual(docker, placement) && this._mux === mux &&
      this._muxSession === pane && mux.getSession(this.id) === pane && pane.sessionId === this.id && pane.muxName === paneName &&
      pane.owner === this.owner && isDeepStrictEqual(pane.docker, docker) &&
      this._dockerContinuationLaunch === launch && recipeCurrent();
    const requireView = (selected: DockerEmployeeProviderView) => {
      if (!current() || selected.descriptor.mode !== this.mode || !isDeepStrictEqual(descriptor, selected.descriptor))
        throw Error('Original Docker viewer binding changed');
      DockerEmployeeProviderView.prototype.require.call(selected, this.id, docker);
      if (!current()) throw Error('Original Docker viewer binding changed');
    };
    requireView(view);
    // An attempt that does not end attached gives up the proof it worked under: a later attempt may respawn a dead pane
    // under the original server and take a new proof (review finding 5). The client it attached is adopted by that
    // attempt and checked again against the new proof, so a failure never leaves the viewer waiting for it to exit.
    return this._withPaneLifecycle(async permit => {
      attempt = permit;
      let repaired = false;
      try {
        repaired = await this.#repairDockerViewer(permit, view, fresh, publish, current, requireView, pending, outer);
        return repaired;
      } finally {
        const held = this.#dockerViewerRepair;
        if (!repaired && held) this.#dockerViewerRepair = { ...held, outer: undefined };
      }
    });
  }

  async #repairDockerViewer(permit: NativePaneOperation, view: DockerEmployeeProviderView, fresh: () => Promise<DockerEmployeeProviderView>,
    publish: (() => void) | undefined, current: () => boolean,
    requireView: (selected: DockerEmployeeProviderView) => void,
    pending: DockerViewerRepair | undefined, found: DockerViewerPane): Promise<boolean> {
    const mux = this._mux!, pane = this._muxSession!;
    let outer: DockerViewerPane | undefined = found;
    {
      const terminal = this.terminalState;
      traceViewerCheck(this.id, 'proof');
      const proof = terminal.beginBoxedViewerProof(permit, !pending?.outer);
      if (!proof) return false;
      this._cancelSubmitVerification(); // Unknown Enter is retained, never repeated.
      traceViewerCheck(this.id, 'liveness');
      const before = await mux.readPaneLiveness!(pane.muxName);
      requireView(view);
      const action = terminal.selectBoxedViewerPane(proof, before.state, before.state === 'live' ? before.pid : undefined);
      if (!action) return false;
      const requireOuter = () => {
        if (!outer || mux.dockerViewerPane?.(this.id, pane) !== outer || !terminal.boxedViewerPaneMatches(proof, pane.pid))
          throw Error('Original Docker outer pane changed');
        DockerViewerPane.prototype.require.call(outer, mux, pane, current);
      };
      if (action === 'respawn-ended') {
        if (mux.dockerViewerPane?.(this.id, pane) !== outer) return false;
        // The pane's own proof retired with it; the server it was launched under must still be the original one.
        DockerViewerPane.prototype.requireServer.call(outer, mux, pane, current);
        const options = this._buildRespawnPaneOptions();
        const panePid = await mux.respawnPane({ ...options, dockerContinuationLaunch: undefined,
          dockerContinuationView: view, onlyIfDead: true, stillCurrent: current, admitted: current });
        requireView(view);
        if (!terminal.acknowledgeBoxedViewerRespawn(proof, panePid ?? undefined)) return false;
        outer = mux.dockerViewerPane?.(this.id, pane);
      }
      if (!current()) return false;
      traceViewerCheck(this.id, 'outer');
      requireOuter();
      if (!terminal.claimBoxedViewerAttachment(proof, pane.pid)) return false;
      traceViewerCheck(this.id, 'client-attach');
      if (!this.ptyProcess) {
        const attached = await this._attachExistingMuxClient('Docker existing viewer reconnect', () => requireView(view));
        this._bindInteractivePty('reconnect');
        this.#dockerViewerRepair = { client: attached, pane, outer: outer!, descriptor: view.descriptor };
      }
      const client = this.ptyProcess;
      const local = this.#dockerPlanLocalClient;
      if (!client || !local || client instanceof DirectConsolePty) return false;
      const requireClient = () => {
        requireOuter();
        if (this.ptyProcess !== client || this.#dockerPlanLocalClient !== local) throw Error('Original Docker website client changed');
        const stillAttached = () => {
          if (!current() || this.ptyProcess !== client) throw Error('Original Docker website client changed');
        };
        const confirm = (identity: DockerLocalClient) => DockerViewerPane.prototype.requireClient.call(outer!, identity, current);
        if (local instanceof FrontDockerPlanLocalClient) {
          FrontDockerPlanLocalClient.prototype.requireAttached.call(local, client, mux, pane, stillAttached, confirm);
        } else {
          if (client instanceof FrontAttachment) throw Error('Original Docker website client custody changed');
          DockerPlanLocalClient.prototype.requireAttached.call(local, client, mux, pane, stillAttached, confirm);
        }
        requireOuter();
      };
      const readPane = this._capturePaneRead(mux, pane);
      if (!readPane || !terminal.acknowledgeBoxedViewerClient(proof, client.pid)) return false;
      traceViewerCheck(this.id, 'census');
      let censusError: unknown;
      const counted = await proof.waitForCensus(() => {
        requireView(view); requireOuter();
        try {
          requireClient();
          return true;
        } catch (error) {
          if (!current() || this.ptyProcess !== client) throw error;
          censusError = error;
          return false;
        }
      });
      if (!counted) throw censusError ?? new Error('Original Docker website client census did not settle');
      requireView(view);
      requireOuter();
      const after = await readPane();
      requireView(view);
      requireOuter();
      if (this.ptyProcess !== client || this._pid !== client.pid ||
        !terminal.observeBoxedViewer(proof, after.state === 'live' ? after.pid : undefined, client.pid)) return false;
      const confirmed = await fresh();
      requireView(confirmed);
      const final = await readPane();
      requireView(confirmed);
      requireOuter();
      if (this.ptyProcess !== client || this._pid !== client.pid ||
        !terminal.observeBoxedViewer(proof, final.state === 'live' ? final.pid : undefined, client.pid)) return false;
      requireClient();
      traceViewerCheck(this.id, 'publication');
      if (!terminal.claimBoxedViewerPublication(proof)) return false;
      publish?.(); // Transfer only this fully observed attachment, before releasing its viewer hold.
      if (!current() || this.ptyProcess !== client || this.#dockerPlanLocalClient !== local || this._pid !== client.pid)
        return false;
      requireOuter();
      if (!terminal.finishBoxedViewerPublication(proof, client.pid)) return false;
      this.#dockerContinuationView = confirmed;
      this.#dockerViewerRepair = undefined;
      return true;
    }
  }

  /** Repair only the disposable viewer. Never run provider setup, hooks or normal J. */
  /** Bounded viewer diagnostics; reveals no transport internals or provider authority. */
  get workerViewerReconnectBlocker(): 'viewer-closing' | 'lifecycle-in-progress' | 'input-in-progress' | undefined {
    if (this._closing) return 'viewer-closing';
    if (this.paneLifecycleInFlight) return 'lifecycle-in-progress';
    if (this.terminalState.muxWriting) return 'input-in-progress';
    return undefined;
  }
  /** Original mux row identity; a manager-owned PID handoff is checked separately. */
  private _captureMuxSessionIdentity() {
    const binding = this.terminalState.muxSlot;
    const mux = this._mux,
      subject = this._muxSession,
      owner = this.owner,
      id = this.id;
    if (!mux || !subject || subject.sessionId !== id || subject.owner !== owner || mux.getSession?.(id) !== subject)
      return undefined;
    const name = subject.muxName;
    const current = () =>
      this.owner === owner &&
      mux.getSession?.(id) === subject &&
      subject.sessionId === id &&
      subject.owner === owner &&
      subject.muxName === name &&
      this.terminalState.muxSlot === binding;
    return { mux, subject, name, current };
  }
  /** Denial-only continuity of this original application object. It supplies
   * neither input authority nor native process/readiness/death evidence. */
  private captureLifecyclePublication(followOwnStoppedEpoch: boolean): () => boolean {
    const publication = this.#hooks.capturePublication(followOwnStoppedEpoch);
    const binding = this.terminalState.captureBinding();
    return () => this.#hooks.publicationCurrent(publication,
      !this._closing && this.terminalState.bindingCurrent(binding));
  }
  captureEmployeeRecoveryCurrent(): () => boolean {
    return this.captureLifecyclePublication(true);
  }
  /** Deny-only lease for the SAME saved-runtime callback, never an effect grant. */
  captureRuntimePublicationCurrent(): () => boolean {
    return this.captureLifecyclePublication(false);
  }

  /** Rollback may update mode while the original client and pane stay bound. */
  captureRollbackTransport(): () => boolean {
    const binding = this.terminalState.captureBinding();
    const pid = this._pid;
    const client = () => !this._closing && this._pid === pid && this.terminalState.bindingCurrent(binding);
    if (!this._muxSession) return client;
    const pane = this._captureMuxSessionIdentity();
    if (!pane) return () => false;
    const { pid: panePid, createdAt } = pane.subject;
    const registered = pane.mux.capturePaneRegistration?.(this.id, pane.subject);
    return () => client() && pane.current() && pane.subject.pid === panePid && pane.subject.createdAt === createdAt &&
      (!pane.mux.capturePaneRegistration || registered?.() === true) && client();
  }

  /** Keep observations on the original website-side pane and provider epoch. */
  private _captureMuxPaneObservation(stillCurrent: () => boolean = () => true) {
    const binding = this.terminalState.muxSlot;
    const { _mux: mux, _muxSession: subject, owner, id } = this;
    if (!mux || !subject || subject.owner !== owner || mux.getSession?.(id) !== subject) return undefined;
    const registered = captureMuxPaneIdentity(mux, id, subject);
    const lease = this.#hooks.capturePublication(false);
    const current = () => this.#hooks.publicationCurrent(lease,
      stillCurrent() && !this._isStopped && this.owner === owner && registered() &&
      this.terminalState.muxSlot === binding);
    return { mux, subject, current, pid: subject.pid };
  }

  private _capturePaneRead(mux: TerminalMultiplexer, pane: MuxSession): (() => Promise<PaneLiveness>) | undefined {
    if (mux.captureRegisteredPaneRead) return mux.captureRegisteredPaneRead(pane);
    const { muxName } = pane;
    return mux.readPaneLiveness ? () => mux.readPaneLiveness!(muxName) : undefined;
  }

  /** A dispatched worker command cannot settle successfully with a dead or unconfirmed outer pane.
   * A live pane remains only a point-in-time observation, never native provider readiness. */
  private async _confirmWorkerLaunchPane(ticket: NativeHookDispatch, stillCurrent: () => boolean, returnedPid?: number): Promise<() => boolean> {
    const original = this._captureMuxPaneObservation();
    if (!original) throw new Error('Original worker launch pane is unconfirmed');
    const { current } = original;
    if (!current() || !stillCurrent() || !this.#hooks.beginWorkerPaneCheck(ticket, original.pid, returnedPid))
      throw new Error('Original worker launch pane is unconfirmed');
    const observed = await this._capturePaneRead(original.mux, original.subject)?.();
    if (!this.#hooks.observeWorkerPane(ticket, observed?.state === 'live' ? observed.pid : undefined, current() && stillCurrent()))
      throw new Error('Original worker launch pane is unconfirmed');
    return current;
  }

  /** Read only the original website-side pane. This neither proves native
   * provider readiness nor clears input/stop holds or admits an attachment. */
  async inspectWorkerViewer(stillCurrent: () => boolean, beforeRead: () => Promise<boolean>): Promise<PaneInspectionResult> {
    const original = this._captureMuxPaneObservation(stillCurrent);
    if (!this.workerViewerReconnect || !original)
      return 'pane-observation-unconfirmed';
    const read = this._capturePaneRead(original.mux, original.subject);
    if (!read) return 'pane-observation-unconfirmed';
    if (!original.current()) return 'viewer-subject-changed';
    const terminal = this.terminalState;
    const inspection = terminal.beginPaneInspection(original.pid);
    if (!inspection) return 'pane-observation-unconfirmed';
    const current = () => original.current() && terminal.paneInspectionCurrent(inspection);
    if (!await beforeRead()) return current() ? 'pane-observation-unconfirmed' : 'viewer-subject-changed';
    if (!current()) return 'viewer-subject-changed';

    let seen: PaneLiveness;
    try {
      seen = await read();
    } catch {
      seen = { state: 'unreadable' };
    }
    return terminal.finishPaneInspection(inspection, original.current(), seen.state,
      seen.state === 'live' ? seen.pid : undefined);
  }

  private _capturePaneEndObservation(stillCurrent: () => boolean) {
    const original = this._captureMuxPaneObservation(stillCurrent);
    if (!original) return undefined;
    const read = this._capturePaneRead(original.mux, original.subject);
    const terminal = this.terminalState;
    const observation = terminal.beginPaneEndObservation();
    if (!read || !observation) return undefined;
    const current = () => original.current() && terminal.paneEndObservationCurrent(observation);
    if (!current()) return undefined;
    const finish = (state: PaneLiveness['state']) =>
      terminal.finishPaneEndObservation(observation, original.current(), state);
    return { current, read, observation, finish };
  }

  /** Settle the original pane at publication. An unreadable command supplies no exit
   * evidence. Losing the registration invalidates the attachment itself. */
  async observeWakeTerminal(stillCurrent: () => boolean): Promise<WakeTerminalRead> {
    const pane = this._capturePaneEndObservation(stillCurrent);
    if (!pane) return () => 'changed';
    let state: PaneLiveness['state'];
    try {
      state = (await pane.read()).state;
    } catch {
      state = 'unreadable';
    }
    return () => pane.finish(state);
  }

  /** Bound to the original mux registration until the dead-only respawn takes over. */
  captureRecoveryPane(): () => boolean {
    const pane = this._captureMuxPaneObservation();
    return () => !!pane?.current() && this.paneExitApplies && !this.paneLifecycleInFlight && !this._closing;
  }

  /** Retain the pane that an owner-approved stop is about to target. */
  captureOwnerStopPane(stillCurrent: () => boolean) {
    const pane = this._capturePaneEndObservation(stillCurrent);
    if (!pane) return undefined;
    const { current, read, observation, finish } = pane;
    return {
      current,
      async wait(budgetMs: number): Promise<boolean> {
        const confirmed = await observation.waitForExit(budgetMs, async () => {
          if (!current()) return undefined;
          const seen = await read().catch(() => undefined);
          return current() ? seen?.state === 'dead' : undefined;
        }).catch(() => false);
        return confirmed && finish('dead') === 'ended';
      },
    };
  }

  async reconnectWorkerViewer(stillCurrent: () => boolean, revalidateMove?: () => Promise<boolean>, diagnostic = false): Promise<boolean> {
    const diagnosticStartedAt = diagnostic ? performance.now() : undefined;
    if (this._docker) return false; // Only the private boxed adapter consumes Engine-origin views.
    if (!this.workerViewerReconnect || !stillCurrent() || this._closing || this.paneLifecycleInFlight || this.terminalState.muxWriting) return false;
    if (!this.viewerInputHeld && !this.terminalState.clientLost && !this.hasDeadPane()) return false;
    return this._withPaneLifecycle(async (permit) => {
      const original = this._captureMuxSessionIdentity();
      if (!original) return false;
      const { mux, subject, name } = original;
      if (!mux.readPaneLiveness) return false;
      const mode = this.mode;
      const sameSession = () => stillCurrent() && original.current() && this.mode === mode &&
        this.terminalState.lifecycleCurrent(permit);
      const captureRegistration = () => mux.capturePaneRegistration?.(this.id, subject);
      const registration = captureRegistration();
      if (mux.capturePaneRegistration && !registration) return false;
      const initialCurrent = () => sameSession() && (registration?.() ?? true);
      const options = this._buildRespawnPaneOptions();
      const capabilities = getCli(mode)?.capabilities;
      const composer = capabilities?.composerReadyMark;
      if ((!diagnostic && !composer && capabilities?.workDetect) || !initialCurrent()) return false;
      const terminal = this.terminalState;
      const reconnect = terminal.beginViewerReconnect(permit, !!mux.capturePaneRegistration);
      if (!reconnect) return false;
      // Previous unknown submissions belong to the old viewer.
      this._cancelSubmitVerification();
      const before = await mux.readPaneLiveness(name);
      if (!initialCurrent()) return false;
      const action = terminal.observeViewerReconnect(reconnect, before.state, before.state === 'live' ? before.pid : undefined);
      if (!action) return false;

      let activeRegistration = registration;
      if (action === 'respawn-ended') {
        const pid = await mux.respawnPane({ ...options, workerAttachOnly: true, onlyIfDead: true, stillCurrent: initialCurrent });
        if (!sameSession() || !terminal.acknowledgeViewerRespawn(reconnect, pid ?? undefined)) return false;
        activeRegistration = captureRegistration();
      }
      if (mux.capturePaneRegistration && !activeRegistration) return false;
      const paneCurrent = () => sameSession() && (activeRegistration?.() ?? true);
      if (!paneCurrent() || !terminal.claimViewerReconnectAttachment(reconnect, activeRegistration && subject.pid)) return false;
      if (!this.ptyProcess) {
        await this._attachExistingMuxClient('worker viewer reconnect', () => {
          if (!paneCurrent()) throw Error('The terminal registration changed during attach');
        });
        this._bindInteractivePty('reconnect');
      }
      const client = this.ptyProcess;
      if (!client || this._pid === null || !paneCurrent()) return false;
      const probe = terminal.finishViewerReconnectAttachment(reconnect, { diagnosticStartedAt, composer, monotonic: performance.now() });
      const readPane = this._capturePaneRead(mux, subject);
      const attached = () => paneCurrent() && this.ptyProcess === client && this._pid !== null;
      return probe && readPane
        ? this._confirmWorkerViewer(probe, mux, name, readPane, attached, revalidateMove)
        : false;
    });
  }

  private async _confirmWorkerViewer(probe: NativeViewerProbe, mux: TerminalMultiplexer, name: string,
    readPane: () => Promise<PaneLiveness>, current: () => boolean, revalidateMove?: () => Promise<boolean>): Promise<boolean> {
    const terminal = this.terminalState;
    while (current() && terminal.viewerProbeCanRead(probe, undefined, performance.now())) {
      const pane = await readPane();
      if (!current() || pane.state !== 'live' || !terminal.viewerProbeCanRead(probe, pane.pid, performance.now())) return false;
      const screen = mux.capturePaneText?.(name) ?? undefined;
      const working = !!screen && !!getCli(this.mode)?.capabilities.workDetect?.workingLine &&
        this._paneRulesForMode().workingLine(screen);
      if (!current()) return false;
      const step = terminal.observeViewerProbe(probe, pane.pid, screen, working, performance.now());
      if (step === 'refused') return false;
      if (step !== 'revalidate') {
        if (!await step.wait()) return false;
        continue;
      }
      // The held move still requires its independent account/source check.
      if (revalidateMove && !await revalidateMove()) return false;
      if (!current()) return false;
      const after = await readPane();
      if (!current()) return false;
      const result = terminal.finishViewerProbe(probe, after.state === 'live' ? after.pid : undefined, performance.now());
      if (!result) return false;
      if (result !== 'inspection') {
        if (result === 'working') this._markWorking();
        this.clearPaneExitForNewPane();
        this._armPaneSettle(true);
      }
      this.emit('needsRefresh');
      return true;
    }
    return false;
  }

  /** Explicit owner recovery; tmux atomically refuses a pane that became live. */
  async restartDeadCli(stillCurrent: () => boolean): Promise<boolean> {
    if (!stillCurrent() || !this.paneExitApplies || this.paneLifecycleInFlight || this._closing || this._isStopped)
      return false;
    return this._withPaneLifecycle(permit => this._doRestartCli(permit, 'owner-dead', stillCurrent));
  }

  private async _doRestartCli(permit: NativePaneOperation, kind: NativeMuxRestartKind,
    stillCurrent: () => boolean = () => true, dispatchAdmitted: () => boolean = stillCurrent): Promise<boolean> {
    this.assertRestartCliPreflight();
    const original = this.terminalState.usesMux && this._captureMuxSessionIdentity();
    if (!original || ownerStopPending(this.id)) return false;
    const { mux, subject, name } = original;
    const terminal = this.terminalState;
    const registration = mux.capturePaneRegistration?.(this.id, subject);
    const current = () => stillCurrent() && original.current() && terminal.lifecycleCurrent(permit);
    const originalCurrent = () => current() && (!mux.capturePaneRegistration || registration?.() === true);
    if (!originalCurrent() || !dispatchAdmitted()) return false;
    const evidence = await this._observeMuxStartupPane(mux, name);
    if (!originalCurrent() || !dispatchAdmitted()) return false;
    const plan = terminal.planMuxRestart(permit, kind, evidence, ownerStopPending(this.id));
    if (plan?.action === 'live' && kind === 'automatic-dead')
      throw new Error('Session already has a running process');
    if (!plan || !terminal.canDispatchMuxRestart(plan, ownerStopPending(this.id))) return false;
    const admitted = () => current() && dispatchAdmitted() && terminal.canDispatchMuxRestart(plan, ownerStopPending(this.id));
    const preparation = !this._remote && !this._docker
      ? await prepareWorkspaceHooks(this.workingDir, workspaceHookPolicy(this.mode, 'sessionCreate'), {scaffold: false})
      : undefined;
    // Filesystem preparation cannot authorize a stop of a replacement provider.
    if (!originalCurrent() || !admitted()) return false;
    this._pinOmpRespawnId();
    const prepared = await this._prepareProviderLaunch(
      terminal.reserveMuxRestartPreparation(plan, ownerStopPending(this.id)),
      turn => {
        const current = originalCurrent() && admitted();
        return terminal.authorizeMuxRestartPreparation(plan, turn, ownerStopPending(this.id), current);
      },
    );
    if (!prepared) return false;
    const options = { ...await this._buildRespawnPaneOptionsWithResumePin(), ...prepared.trust };
    if (!originalCurrent() || !admitted()) return false;
    this.#hooks.retainWorkspacePreparation();
    const dispatch = this._stageProviderHookDispatch({preparation}, current, admitted);
    Object.assign(options, this._muxDispatchOptions(dispatch));
    const removals = this.#environment.captureRemovals();
    options.unsetEnvKeys = removals.keys ?? undefined;
    let newPid: number | null = null;
    let outcome: 'confirmed' | 'refused' | 'unconfirmed';
    try {
      const execution = terminal.reserveMuxRestartExecution(plan, ownerStopPending(this.id));
      const completed = await runNativeTurns(execution, async turn => {
        const command = terminal.authorizeMuxRestartTurn(plan, turn, {
          current: current(),
          mayDispatch: turn.dispatching && originalCurrent() && admitted(),
          ownerStop: ownerStopPending(this.id),
        });
        switch (command) {
          case 'force':
          case 'dead-only':
            // The mux follows the original row through the generation published by its own mutation claim.
            this.#runtime.cancelLaunchInspection();
            this.#runtime.cancelDisplayConfig();
            this._endClaudeStartup();
            newPid = await mux.respawnPane(command === 'dead-only'
              ? { ...options, onlyIfDead: true, stillCurrent, admitted }
              : { ...options, admitted });
            terminal.observeMuxRestart(plan, newPid ?? undefined, dispatch.attempted(),
              dispatch.providerAttempted(), current());
            return true;
          case 'confirm-pane':
            await dispatch.confirmPane(admitted, newPid ?? undefined);
            terminal.confirmMuxRestartPane(plan, current());
            return true;
          case 'publish-hooks':
            terminal.settleMuxRestartPublication(plan, dispatch.settle(true), current());
            return true;
          case 'refuse-hooks':
            dispatch.settle(false);
            return true;
          case 'continue':
            return true;
          default:
            return false;
        }
      });
      if (!completed) {
        outcome = terminal.abortMuxRestart(plan, newPid ?? undefined, dispatch.attempted());
        dispatch.settle(false);
      } else {
        outcome = terminal.muxRestartOutcome(plan) ?? 'unconfirmed';
      }
    } catch (error) {
      const result = terminal.abortMuxRestart(plan, newPid ?? undefined, dispatch.attempted());
      dispatch.settle(false);
      if (result === 'unconfirmed') throw this._holdUnconfirmedProvider(error);
      throw error;
    }
    if (outcome === 'unconfirmed') throw this._holdUnconfirmedProvider();
    if (outcome !== 'confirmed' || !current()) return false;
    if (!options.workerAttachOnly && this._remote?.owned !== false) this.#environment.acknowledgeRemovals(removals);
    // A relaunch in the same pane, so any exit observed of the previous command
    // is history. Without this the caller's persist-and-broadcast writes the old
    // exit straight back onto a session that is running again.
    this.clearPaneExitForNewPane();
    // A relaunched CLI starts from its first screen again: a plan change or a profile switch can have pointed it at a
    // config directory it has never seen. A viewer-only respawn started no CLI, so it arms nothing.
    if (newPid && !this.#identity.workerAttachOnly) this._armFirstRunScan();
    this.fullAccessCheck = this._scheduleFullAccessCheck(newPid);
    console.log('[Session] restartCli: restarted CLI for', name, 'pid', newPid);
    return true;
  }

  /**
   * Assemble the {@link RespawnPaneOptions} for this session. Single source of
   * truth shared by interactive start, shell start and {@link restartCli}.
   */
  private _buildRespawnPaneOptions(): import('./mux-interface.js').RespawnPaneOptions {
    // Boot also projects options for live panes. OMP pins only after a respawn is confirmed.
    return {
      ...this._providerLaunchOptions(true),
      ...(this.#identity.workerAttachOnly ? {workerAttachOnly:true,onlyIfDead:true} : {}),
      sessionId: this.id,
      workingDir: this.workingDir,
      mode: this.mode,
      name: this.name,
      cliName: this.cliPinnedName,
      niceConfig: this.niceConfig,
      resumeSessionId: this._resumeSessionId,
      claudeResumeCandidates: this._claudeLaunchCandidates(),
      envOverrides: this._launchEnvOverrides(),
      unsetEnvKeys: this.#environment.pendingRemovals() ?? undefined,
      historyLimit: this.#identity.historyLimit,
      remote: this._remote,
      docker: this._docker,
      dockerContinuationLaunch:this._dockerContinuationLaunch,
      dockerContinuationView:this.#dockerContinuationView,
      owner: this.owner,
    };
  }

  /** Ordered owner-bound candidates; the actual launch runtime decides presence. */
  private _claudeLaunchCandidates(): readonly string[] | undefined {
    if (getCli(this.mode)?.launch.resumeSelection !== 'claude-transcript') return undefined;
    return this.#conversation.launchCandidates(this.id, this._resumeSessionId);
  }

  /** The stock profile never probes website HOME. Explicit legacy custom
   * fallback profiles retain their existing local-only pinning behavior.
   */
  private async _buildRespawnPaneOptionsWithResumePin(): Promise<import('./mux-interface.js').RespawnPaneOptions> {
    const options = this._buildRespawnPaneOptions();
    const entry = getCli(this.mode);
    // The current profile selects inside the actual runtime. Host HOME must not
    // decide worker/remote absence, and no provider failure may select a new ID.
    if (entry?.launch.resumeSelection === 'claude-transcript') return options;
    if (this._remote || this._docker) return options;
    if (entry?.launch.chain !== 'fallback') return options;

    const resumeId = entry.launch.params?.resumeId;
    const selection = await nativeOffice().officeSelectLegacyClaudeResume(
      claudeProjectsDir(this._claudeConfigDir()),
      this.#conversation.launchCandidates(this.id, options.resumeSessionId),
      resumeId?.type === 'token' ? resumeId.pattern : undefined,
    );
    for (const candidate of selection.rejected)
      console.log(`[Session] Not pinning resume id ${candidate} for relaunch: the CLI cannot accept that id shape`);
    if (selection.pinned != null) options.resumeSessionId = selection.pinned;
    return options;
  }

  /** The session's Claude config dir when it has been relocated (#255), else undefined. */
  private _claudeConfigDir(): string | undefined {
    // Trimmed like `claudeProjectsDir()` trims the process-wide override: the
    // envOverrides schema validates keys only, and a whitespace-only value would
    // otherwise resolve to a relative path and read "no transcript" for everything.
    return this.#environment.get('CLAUDE_CONFIG_DIR')?.trim() || undefined;
  }

  private async _prepareProviderLaunch(
    driver: NativeProviderPreparation | null | undefined,
    authorize: (turn: NativeProviderPreparationTurn) => boolean,
  ): Promise<PreparedProvider | undefined> {
    let trust: LaunchTrust | undefined;
    const completed = await runSessionEffects(driver, authorize, {
      'full-access-default': async () => { await this.applyFullAccessDefault(); },
      'claude-profile': () => this._prepareSelectedClaudeProfile(),
      'codex-workspace-trust': async () => { trust = await this._prepareManagedCodexTrust(); },
      'workspace-summary-hooks': () => this._prepareWorkspaceSummaryHooks(),
      'codex-hook-trust': async () => { trust = await this._prepareCodexHookTrust(trust); },
    });
    return completed ? { trust } : undefined;
  }

  private async _prepareSelectedClaudeProfile(): Promise<void> {
    await prepareSelectedClaudeProfile({
      selection: this.subscriptionProfile,
      mode: this.mode,
      configDir: this._claudeConfigDir(),
      workingDir: this.workingDir,
      claudeMode: this._claudeMode,
      remote: this._remote,
      docker: this._docker,
      customModel: this._customModel,
    });
  }

  /**
   * Only where the workspace itself is trusted at launch: Reverie's own hooks, as written to the workspace just before,
   * are trusted by content hash so Codex does not stop on "Hooks need review" for them. Read after the write, so the
   * hashes are of the file Codex will load.
   */
  private async _prepareCodexHookTrust(trust?: LaunchTrust): Promise<LaunchTrust | undefined> {
    if (!trust || this._docker) return trust;
    const codexHookTrust = codexHookTrustArgument(await reverieCodexHookTrust(this.workingDir));
    if (!(await managedCodexTrustEligible(this._codexTrustOptions())))
      throw new Error(launchRefusals.changed);
    return { ...trust, codexHookTrust };
  }

  private async _prepareWorkspaceSummaryHooks(): Promise<void> {
    if (this._remote || this._docker) return;
    await prepareWorkspaceSummaryHooks(this.mode, this.workingDir);
  }

  private _codexTrustOptions() {
    return {
      mode: this.mode,
      fullAccess: this._codexConfig?.dangerouslyBypassApprovals,
      workingDir: this.workingDir,
      owner: this.owner,
      remote: this._remote,
      docker: this._docker,
      customModel: this._customModel,
      discovered: this._muxSession?.discovered,
    };
  }

  private async _prepareManagedCodexTrust(): Promise<LaunchTrust | undefined> {
    const options = this._codexTrustOptions();
    if (this._docker) {
      const launch = this._dockerContinuationLaunch;
      if (!launch || !(await managedCodexTrustEligible(options))) return;
      const workspace = await DockerEmployeeProviderLaunch.prototype.prepareCodexWorkspace.call(launch, this);
      // Native filesystem observations do not preserve a privilege revoked while awaiting them.
      if (!(await managedCodexTrustEligible(options))) return;
      DockerEmployeeProviderLaunch.prototype.requireFor.call(launch, this);
      return {
        codexTrustWorkspace: workspace.realPath,
        codexHookTrust: workspace.hooksText === null ? undefined : codexHookTrustArgument(
          reverieCodexHookTrustFromText(workspace.hooksText, [this.workingDir, workspace.realPath])
        ),
      };
    }
    const codexTrustWorkspace = await managedCodexTrust(options);
    return codexTrustWorkspace ? { codexTrustWorkspace } : undefined;
  }

  private _providerLaunchOptions(respawning: boolean): ProviderLaunchOptions {
    const entry = respawning ? getCli(this.mode) : undefined;
    const wire = this.#runtime.providerLaunchOptions(!!entry, entry?.launch.legacyConfigField);
    return JSON.parse(wire) as ProviderLaunchOptions;
  }

  /**
   * OMP-only: resolve and PIN the exact conversation to continue when
   * respawning a dead pane, so every later respawn reuses the same id
   * instead of re-resolving (and re-risking picking up a DIFFERENT
   * conversation that happened to touch this directory more recently). See
   * the comment at the call site in {@link _buildRespawnPaneOptions} for why
   * "newest file on disk" is safe here specifically. Non-omp modes and a
   * session that already carries an explicit id pass through untouched.
   */
  private _pinOmpRespawnId(): void {
    // The omp-jsonl transcript reader is what this pin exists to feed, so ask for the
    // reader rather than for the CLI's name.
    if (getCli(this.mode)?.capabilities.transcript !== 'omp-jsonl') return;
    if (this._ompConfig?.resumeSessionId) return;
    // Only a local, previously launched pane has a conversation to pin here.
    // A fresh session could otherwise inherit an unrelated conversation in the same working directory.
    if (!this._muxSession || this._remote) return;
    const resolvedId = resolveAndClaimOmpSessionId(this.workingDir);
    if (resolvedId) {
      this.#runtime.setProviderOptions('ompConfig', JSON.stringify({ ...this._ompConfig, resumeSessionId: resolvedId }));
      // Alias omp's own session uuid to this Reverie id — see the
      // constructor's claudeSessionId comment for why this field is the
      // (generically-named) mechanism that folds a Past-Sessions row back
      // into its live/persisted session instead of duplicating it.
      this.#conversation.useLaunchAlias(resolvedId);
      return;
    }
    // Nothing unclaimed on disk (the dying process never got far enough to
    // write a session file, or a sibling already claimed the only candidate)
    // — fall back to the CLI's own "most recent" heuristic.
    console.warn(
      `[Session] OMP: no session file found under ${this.workingDir} to pin --resume on respawn; falling back to ambiguous --continue`
    );
    this.#runtime.setProviderOptions('ompConfig', JSON.stringify({ ...this._ompConfig, continueSession: true }));
  }

  private _handleTerminalOutput(data: string, display?: AttachmentDisplay, current: () => boolean = () => true): void {
    if (data.length) this.#clock.recordOutput(Date.now());
    const capabilities = getCli(this.mode)?.capabilities;
    if (display) {
      if (display.text === null) return;
      data = display.text;
      for (const active of display.mouseTrackingChanges) {
        this.emit('mouseTrackingChanged', active);
        if (!current()) return;
      }
    } else {
      const output = this.terminalState.filterOutput(data, capabilities?.altScreen);
      if (output.deferred) return;
      data = output.text ?? data;
      for (const active of output.mouseTrackingChanges) {
        this.emit('mouseTrackingChanged', active);
        if (!current()) return;
      }
    }

    // Scan terminal output for attachment requests. `reverie://attach?...` is an
    // explicit magic link (all modes); Codex generated images report
    // `Saved to: file://...` — that scanner (and its relaxed trust policy) is
    // only enabled for codex-mode sessions. The web server applies the trust
    // boundary for each request source.
    // Codex is the only CLI that announces generated artifacts in its pane output, and it
    // is also the only one whose transcript is a rollout file — one implies the other.
    const attachmentRequests = parseTerminalAttachmentRequests(data, {
      codexArtifacts: capabilities?.transcript === 'codex-rollout',
    });
    for (const request of attachmentRequests) {
      if (!this.terminalState.claimAttachmentRequest(`${request.source}:${request.path}`)) continue;
      this.emit('attachmentRequested', {
        sessionId: this.id,
        path: request.path,
        source: request.source,
        timestamp: Date.now(),
      });
      if (!current()) return;
    }

    const recordedByFront = display !== undefined
      && this.ptyProcess instanceof FrontAttachment && this.ptyProcess.recordsDisplay;
    if (!recordedByFront) {
      if (this._terminalBuffer instanceof FrontTerminalRecording) this._terminalBuffer.appendOutput(data);
      else this._terminalBuffer.append(data);
    }
    if (!current()) return;
    this._markActivity();
    if (!current()) return;
    if (recordedByFront || this._terminalBuffer instanceof FrontTerminalRecording) this.emit('terminal', data, true);
    else this.emit('terminal', data);
    if (current()) this.emit('output', data);
  }

  /** Admission spans the launch. Check availability before writing the intent and claiming the effect. */
  async startInteractive(admitted?: () => boolean, beforeDispatch?: () => boolean,
    onRespawn?: (current: () => boolean) => void): Promise<void> {
    if (this._remote) throw new Error(REMOTE_SSH_SESSIONS_RETIRED);
    return this._withWorkspaceHookStart('interactive', admitted, beforeDispatch, onRespawn);
  }

  private async _runWorkspaceLaunch(
    kind: NativeSessionStartKind,
    admitted: (() => boolean) | undefined,
  ): Promise<void> {
    const attempt = this.#hookStartAttempt;
    if (!attempt) throw new Error(launchRefusals.changed);
    const { lease } = attempt;
    const originalMux = this._mux;
    const originalPane = this._muxSession;
    const current = () => this._hookStartCurrent() && (!admitted || admitted());
    const original = () => current() && this._mux === originalMux && this._muxSession === originalPane;
    const observe = () => ({
      admitted: original(),
      muxAvailable: !!this._mux,
      pane: !!this._muxSession,
      client: !!this.ptyProcess,
      ownerStop: kind === 'interactive' && ownerStopPending(this.id),
    });
    const assertAdmission = () => {
      if (!current() || this._mux !== originalMux) throw new Error(launchRefusals.changed);
    };
    let prepared: PreparedProvider | undefined;
    const completed = await runSessionEffects(
      workspaceLaunchResult(this.#hooks.reserveTerminalLaunch(lease, this.terminalState, observe())),
      turn => workspaceLaunchResult(this.#hooks.authorizeTerminalLaunch(lease, turn, this.terminalState,
        turn.effect === 'complete' ? undefined : observe())),
      {
        prepare: async () => {
          this._ensurePaneDialogScan();
          prepared = await this._prepareProviderLaunch(
            this.#hooks.reserveWorkspacePreparation(lease),
            turn => this.#hooks.authorizeWorkspacePreparation(lease, turn, this.terminalState, original()),
          );
          if (!prepared) throw new Error(launchRefusals.changed);
        },
        mux: () => this.#launchWorkspaceClient(kind, 'mux', assertAdmission, admitted, prepared?.trust),
        direct: () => this.#launchWorkspaceClient(kind, 'direct', assertAdmission, admitted),
        'retained-pane': () => this._withPaneLifecycle(async permit => {
          assertAdmission();
          // The final respawn must still find the original pane dead.
          if (!(await this._doRestartCli(permit, 'automatic-dead', admitted))) {
            throw new Error('The exited pane could not be restarted; its process may already be running');
          }
        }),
      },
    );
    if (!completed) throw new Error(launchRefusals.changed);
  }

  #workspacePaneOptions(kind: NativeSessionStartKind): import('./mux-interface.js').CreateSessionOptions {
    const pane = {
      workerAttachOnly: this.#identity.workerAttachOnly,
      sessionId: this.id,
      workingDir: this.workingDir,
      name: this.name,
      niceConfig: this.niceConfig,
      envOverrides: this._launchEnvOverrides(),
      historyLimit: this.#identity.historyLimit,
      remote: this._remote,
      docker: this._docker,
      owner: this.owner,
    };
    if (kind === 'shell') return { ...pane, mode: 'shell' };
    return {
      ...this._providerLaunchOptions(false),
      ...pane,
      workerResourceLaunch: this._workerResourceLaunch,
      mode: this.mode,
      cliName: this.cliPinnedName,
      resumeSessionId: this._resumeSessionId,
      claudeResumeCandidates: this._claudeLaunchCandidates(),
      dockerContinuationLaunch: this._dockerContinuationLaunch,
      dockerContinuationView: this.#dockerContinuationView,
    };
  }

  #directInteractiveArguments() {
    // Share the session id with its subagents. The ephemeral status-line
    // settings injection belongs to mux launches only.
    return nativeOffice().officeDirectClaudeArguments(JSON.stringify({
      kind: 'interactive',
      sessionId: this.id,
      claudeMode: this._claudeMode,
      model: this._model,
      allowedTools: this._allowedTools,
      effort: this._effort,
      sessionName: this.cliPinnedName,
      cliVersion: getClaudeCliVersion(),
      advisorModel: this._advisorModel,
    }));
  }

  async #launchWorkspaceClient(
    kind: NativeSessionStartKind,
    route: 'mux' | 'direct',
    assertAdmission: () => void,
    admitted?: () => boolean,
    trust?: LaunchTrust,
  ): Promise<void> {
    const interactive = kind === 'interactive';
    assertAdmission();
    // Count the time spent attaching against the first-run screen budget.
    if (interactive) this._armFirstRunScan();
    this._resetBuffers();
    assertAdmission();
    const shell = interactive ? undefined : resolveLocalShell();
    const label = interactive ? `interactive ${getModeLabel(this.mode)} session` : `shell session with: ${shell}`;
    console.log(`[Session] Starting ${label}` + (route === 'mux' ? ` (with ${this._mux!.backend})` : ''));
    if (interactive) this.#observeStartedCliVersion();

    let startup: MuxStartupResult;
    if (route === 'mux') {
      const deliver = await this._setupOrAttachMuxSession({
        admitted,
        createSessionOptions: this.#workspacePaneOptions(kind),
        trust: interactive ? trust : undefined,
        spawnErrLabel: interactive ? 'mux attachment' : 'shell mux attachment',
      });
      startup = deliver();
    } else {
      startup = { kind: route };
    }
    if (startup.kind === 'direct') {
      this._assertProviderLaunchAdmission();
      if (interactive) this._requireDirectPtyMode();
      try {
        const binary = shell ?? getClaudeBinaryPath();
        const args = interactive ? this.#directInteractiveArguments() : [];
        const environment = directPtyEnvironmentWire(interactive ? 'claude' : 'shell', this.id);
        this._refuseNewProviderWhileRecoveryHeld();
        assertAdmission();
        const start = await this.#prepareDirectPtyStart(
          this._stageStartHookDispatch(), binary, args, environment,
        );
        this.ptyProcess = this.#spawnProviderPty(start, assertAdmission, interactive);
      } catch (spawnErr) {
        const target = interactive ? 'Claude' : 'shell';
        console.error(`[Session] Failed to spawn ${target} PTY:`, spawnErr);
        this._status = 'stopped';
        this.emit('error', `Failed to start ${target}: ${spawnErr}`);
        throw new Error(`Failed to spawn ${target} process: ${spawnErr}`);
      }
    }
    const client = startup.kind === 'direct' ? this.ptyProcess : startup.client;
    if (!client || this.ptyProcess !== client) throw new MuxMutationRefusedError('changed');
    if (startup.kind === 'observe') {
      if (interactive) this._bindInteractivePty('observe');
      else this.#bindShellPty(client, 'observe');
      throw new MuxMutationRefusedError('changed');
    }
    if (interactive) this.#completeInteractiveLaunch(startup.kind === 'attached' ? startup : undefined);
    else this.#bindShellPty(client, 'start');
  }

  #completeInteractiveLaunch(startup?: Extract<MuxStartupResult, { kind: 'attached' }>): void {
    const profile = getCli(this.mode)?.launch;
    this.#conversation.completeInteractiveLaunch({
      aliases: {
        sessionId: this.id,
        explicitResume: this._resumeSessionId,
        ompResume: this._ompConfig?.resumeSessionId,
        codexResume: this._codexConfig?.resumeSessionId,
        configuredResume: this._resumeAliasFromConfigs(),
      },
      mux: startup && {
        restored: startup.isRestored,
        respawned: startup.respawnedDeadPane,
        actualResume: startup.respawnedResumeId,
      },
      resumeSource: profile?.resumeSelection === 'claude-transcript' ? 'runtime-selected'
        : profile?.chain === 'fallback' ? 'legacy-chain' : 'configured',
      remote: !!this._remote,
    });

    if (startup?.isRestored) {
      if (!startup.respawnedDeadPane) this.terminalState.firstRunViewerAttached();
      this._armPaneSettle(true);
    } else if (startup && isExternalCliMode(this.mode)) {
      // Preserve the initial TUI render while the native settle watches for quiet.
      this._armPaneSettle(false);
    } else if (startup) {
      this._watchClaudeStartup();
    }

    this._bindInteractivePty();
  }

  /** An unconfirmed dispatch retains output and exit without startup automation. */
  private _bindInteractivePty(binding: 'start' | 'reconnect' | 'observe' = 'start'): void {
    const key = this.terminalState.clientSlot;
    const client = key && this.#clients.get(key);
    if (!key || !client) throw new MuxMutationRefusedError('changed');
    if (binding === 'reconnect') this.#clients.set(this.terminalState.reconnectClient(key), client);
    const detach = this.#captureMuxDetach();
    this._sessionOutput.discardInteractive();
    this._pid = client.pid;
    console.log('[Session] Interactive PTY spawned with PID:', this._pid);
    if (binding === 'start') this.fullAccessCheck = this._scheduleFullAccessCheck(this._muxSession?.pid);

    this.#subscribePty(client, 'interactive', binding === 'observe' ? undefined : (data, current) => {

      // === Answer the provider's first-run screens (theme, notes, trust, bypass) ===
      this._answerFirstRunScreen();
      if (!current()) return;

      // === Idle/working detection runs on every chunk (latency-sensitive) ===
      this._detectInteractiveActivity(data);

      this._dispatchInteractiveParserData(data, current);
    }, (exitCode, blockedCount) => {
      console.log('[Session] Interactive PTY exited with code:', exitCode);
      this._activityStreak.clear();
      this._discardPaneObservations();
      this._sessionOutput.discardInteractive();
      // If using mux, mark the session as detached but don't kill it
      detach?.();
      // COD-118: if the breaker tripped, surface an error state and block the NEXT
      // respawn so recovery/reconnect callers stop looping. Still emit 'exit' below
      // for normal cleanup. Cleared by an explicit user restart (resetRespawnBreaker()).
      if (blockedCount != null) {
        console.error(
          `[Session] PTY exit circuit breaker tripped for ${this.id} (${blockedCount} non-zero exits within window); blocking respawn.`
        );
        this.emit('respawnBreakerTripped', { count: blockedCount });
      }
      this.emit('exit', exitCode);
    });
  }

  private _dispatchInteractiveParserData(data: string, current: () => boolean): void {
    if (this._isStopped || !current()) return;
    const batch = this._sessionOutput.pushInteractive(data, performance.now());
    if (batch?.text) this._processExpensiveParsers(batch.text);
    const deadline = batch?.deadline;
    if (deadline) deadline.listen(() => {
      if (this._isStopped || !current()) return;
      const pending = this._sessionOutput.flushInteractive(deadline.id, performance.now());
      if (pending) this._processExpensiveParsers(pending);
    });
  }

  /**
   * Clear the interactive-PTY exit circuit breaker (COD-118).
   *
   * Called on an EXPLICIT, user-initiated (re)start so an intentional restart is
   * never blocked by a prior crash-loop trip. Automatic recovery/reconnect paths
   * must NOT call this — that's the whole point of the breaker.
   */
  resetRespawnBreaker(): void {
    this.terminalState.resetRespawnBreaker();
  }

  /** Whether the interactive-PTY exit circuit breaker is currently tripped (COD-118). */
  get respawnBlocked(): boolean {
    return this.terminalState.respawnBlocked;
  }

  /**
   * Answer the screens a provider CLI shows before its composer on a config
   * directory it has never seen: Claude's theme chooser, security notes,
   * workspace-trust question and Bypass Permissions warning. The office launched
   * this pane, in this mode, on the owner's instruction, so each has one answer,
   * and a session parked on any of them is simply stuck (a plan move ended in
   * `recovery-required` behind four of them). What is recognised, and the key
   * that answers it, is data in session-first-run-screens.ts; sign-in and other
   * real decisions are recognised there too and are never typed into.
   *
   * Reads the RENDERED SCREEN rather than the chunk that just arrived. tmux
   * repaints a row with cursor-forward escapes in place of spaces, so the wire
   * carries `I\x1b[Ctrust\x1b[Cthis\x1b[Cfolder` and a
   * `data.includes('trust this folder')` could never match. The screen is also
   * what makes a retry safe, since the terminal buffer is append-only and keeps a
   * screen in its tail long after it has been answered. Only a session with no
   * pane at all (direct PTY) reads a short tail of that buffer; a pane whose
   * capture failed is read again later, never guessed at from stale output.
   *
   * ⚠️ **The keystroke is read off the screen, never assumed.** Claude Code
   * 2.1.252 put "No, exit" first and highlights IT by default, so a bare `\r`
   * answers *exit* and the pane dies seconds after spawning. The matcher returns
   * one step per frame — an arrow while the cursor is on the wrong option, Enter
   * only once the screen shows it on the right one — and this method re-reads
   * the pane between the two, so a dropped arrow costs a repaint, not the session.
   *
   * ⚠️ **The scan drives itself.** It used to run only from `onData`, and the
   * arrow that moves the cursor is the LAST output the pane produces, so a dialog
   * left sitting on the right option never got its Enter (measured on a live
   * 2.1.252 spawn: cursor moved at 6 s, then nothing). The same is true of a
   * screen that paints in one burst inside the read throttle. So while the scan
   * is armed Rust requests another read, and disarming the scan cancels it.
   *
   * The native session scan keeps keys off a live conversation. It is armed only by a
   * launch, a startup window that only an answered first-run screen extends, an
   * attempt budget per screen, and a permanent end at the first sight of the
   * composer.
   */
  private _answerFirstRunScreen(retry?: number): void {
    const terminal = this.terminalState;
    if (this._isStopped) return;
    const claim = terminal.claimFirstRunRead(Date.now(), retry);
    this._watchFirstRunRetry();
    if (claim == null) return;
    const admitted = this.captureRuntimePublicationCurrent();

    // This runs from a timer: a pane that cannot be read is simply read again on the next one.
    let frame: ReturnType<Session['_readPaneStatus']>;
    try {
      frame = this._mux && this._muxSession
        ? this._readPaneStatus(false, 'fresh')
        : this._terminalBuffer.tail(terminal.firstRunCaptureUnits);
    } catch {
      terminal.discardFirstRunRead(claim);
      return;
    }
    if (frame instanceof Promise) {
      void frame.then(
        (text) => this._applyFirstRunFrame(claim, text, admitted),
        () => terminal.discardFirstRunRead(claim),
      );
    } else this._applyFirstRunFrame(claim, frame, admitted);
  }

  /** Act on one frame the scan claimed: at most one key, charged to the screen it answers. */
  private _applyFirstRunFrame(claim: number, text: string | null | undefined, admitted: () => boolean): void {
    const terminal = this.terminalState;
    if (typeof text !== 'string' || !admitted() || this._isStopped || this.viewerInputHeld) {
      terminal.discardFirstRunRead(claim);
      return;
    }
    const step = terminal.observeFirstRunRead(claim, Date.now(), text, nativeScreenOptions({
      composerMark: getCli(this.mode)?.capabilities.composerReadyMark,
      crossAccount: crossAccountResumeFor(this.id, this.owner),
    }));
    if (step.action === 'ended') {
      if (step.reason === 'attempts')
        console.warn(`[Session] ${step.screen?.label ?? 'A first-run screen'} did not clear after retries: ${this.id}`);
      return;
    }
    if (step.action !== 'press' || !terminal.claimFirstRunKey(claim)) return;
    const { screen, key, attempt } = step;
    const move = key === SCREEN_KEY_CONFIRM ? 'confirming' : 'moving the selection';
    console.log(`[Session] Answering ${screen.label} for: ${this.id} (attempt ${attempt}, ${move})`);
    this.writeViaMux(key, { admitted, effectAdmitted: () => terminal.firstRunKeyCurrent(claim) }).then(
      (sent) => {
        // Refused before it reached the pane (input held, pane replaced): not an attempt at the screen.
        terminal.settleFirstRunKey(claim, !sent);
      },
      (error: unknown) => {
        // An unconfirmed write now holds this session's input; the key is never sent again from here.
        terminal.settleFirstRunKey(claim, false);
        console.warn(`[Session] Could not answer ${screen.label} for: ${this.id}:`, getErrorMessage(error));
      }
    );
  }

  /** A pane was launched or respawned: its CLI may show its first-run screens (again). */
  private _armFirstRunScan(): void {
    this.terminalState.armFirstRunScan(Date.now());
    this._watchFirstRunRetry();
  }

  /** Receive an individual retry when the pane paints no more output. */
  private _watchFirstRunRetry(): void {
    if (this._isStopped) return;
    const retry = this.terminalState.nextFirstRunRetry();
    if (!retry) return;
    const { id } = retry;
    retry.listen(() => this._answerFirstRunScreen(id));
  }

  /**
   * The pane's visible screen, styles kept (so a dimmed composer placeholder still reads as empty),
   * or null when there is no pane or it cannot be read.
   * Read-only: one capture, no input. For a caller that must see the screen before it types.
   */
  readScreen(): string | null {
    const text = this._mux && this._muxSession ? this._mux.capturePaneText?.(this._muxSession.muxName, undefined, { escapes: true }) : null;
    return typeof text === 'string' ? text : null;
  }

  /** `readScreen` without blocking the server: the same styled capture, for a check that may wait for it. */
  async readScreenStyledAsync(): Promise<string | null> {
    return (await this._readPaneStatus(true)) ?? null;
  }

  async observeSignedOut(): Promise<boolean | null> {
    const mux = this._mux;
    const pane = this._muxSession;
    if (!mux || !pane) return null;
    return mux.observeSignedOut
      ? mux.observeSignedOut(pane)
      : nativeOffice().officePaneSignedOut((await this.readScreenStyledAsync()) ?? '');
  }

  /** The visible screen as plain text without blocking the server (for periodic reads), or null. */
  async readScreenAsync(): Promise<string | null> {
    return (await this._readPaneStatus()) ?? null;
  }

  /** Re-read the pane for an open dialog now, e.g. right after the office dismissed one. */
  refreshPaneDialog(): void {
    if (this._isStopped) return;
    const capture = this._paneDialogWatch.beginCapture();
    if (capture != null) this._refreshPaneDialog(capture);
  }

  /**
   * The known provider start-up screen this pane shows right now, and whether
   * the office is still answering it. Read-only: one pane capture, no input.
   * Null when the pane shows none of them, cannot be read, or is at its composer.
   * For a caller that found the session short of its composer and has to say why.
   */
  startupScreen(): StartupScreenStatus | null {
    const boxed = Boolean(this._docker?.continuation);
    const scope = boxed ? undefined : this._decisionObservationScope();
    const started = performance.now();
    try {
      const text = this._mux && this._muxSession ? this._mux.capturePaneText?.(this._muxSession.muxName) : null;
      const status = this._startupScreenOf(text);
      return boxed ? status : this._observedStartupScreen(status, text, scope, started);
    } catch (error) {
      if (!boxed) this._observedStartupScreen(null, null, undefined, started);
      throw error;
    }
  }

  /** `startupScreen`, read without holding the event loop while the pane answers: the same capture and answer. */
  async startupScreenAsync(): Promise<StartupScreenStatus | null> {
    const scope = this._decisionObservationScope();
    const started = performance.now();
    try {
      const text = await this.readScreenAsync();
      const status = this._startupScreenOf(text);
      const boxedReport = this._docker?.continuation
        ? await this._readBoxedDecisionForScreen(status, scope)
        : undefined;
      return this._observedStartupScreen(status, text, scope, started, boxedReport);
    } catch (error) {
      this._observedStartupScreen(null, null, undefined, started);
      throw error;
    }
  }

  private async _readBoxedDecisionForScreen(status: StartupScreenStatus | null, scope?: string): Promise<string> {
    const view = this.#dockerContinuationView;
    if (!view || !scope || status?.kind !== 'decision' || status.shown !== 'widget' ||
        scope !== this._decisionObservationScope()) return '';
    const report = await DockerEmployeeProviderView.prototype.readCrossAccountDecision.call(view).catch(() => undefined);
    return this.#dockerContinuationView === view ? report ?? '' : '';
  }

  private _decisionObservationScope(): string | undefined {
    if (shippedCli(this.mode)?.capabilities.startupAccountProfile !== 'anthropic-local-account-v1' ||
        !this.rawInputHasNativeOutcome || this._remote || this.pid === null || this.isWorking ||
        this.viewerInputHeld || this.terminalInputHeld || this.providerInputHeld ||
        this.composerHeldByMove || this.paneLifecycleInFlight || this._isStopped ||
        crossAccountResumeFor(this.id, this.owner) !== 'ask') return;
    const identity = this.inputIdentity();
    if (!identity.registered || !identity.pane?.registration) return;
    const provider = this.#dockerContinuationView?.descriptor;
    if (this._docker?.continuation && (!provider?.nativeProbe || !this.dockerContinuationViewCurrent)) return;
    return JSON.stringify({ identity, started: this.paneStartedAt, submitted: this.lastSubmitAt, provider });
  }

  private _observedStartupScreen(
    status: StartupScreenStatus | null,
    text: string | null | undefined,
    scope: string | undefined,
    started: number,
    boxedReport?: string,
  ): StartupScreenStatus | null {
    const sameDecision = status?.kind === 'decision' && status.shown === 'widget' &&
      scope !== undefined && scope === this._decisionObservationScope();
    const cli = getCli(this.mode)?.capabilities;
    const age = this.terminalState.observeFirstRunDecision(
      started, sameDecision ? scope : undefined, sameDecision ? text ?? undefined : undefined,
      nativeScreenOptions({ composerMark: cli?.composerReadyMark, composerGlyph: cli?.workDetect?.promptGlyph, crossAccount: sameDecision ? 'ask' : 'copy' }),
      boxedReport,
    );
    return status && age ? { ...status, decisionAge: age } : status;
  }

  /**
   * The office process before this one proved this pane parked on a start-up screen, short of its composer, and this
   * process only attached to it after the office restarted. Carry that launch evidence over,
   * so that a screen no row of the table names is not lost to the restart. True when it was carried, false when there
   * is nothing to carry, undefined while the pane is not attached yet. Never types anything.
   */
  carryParkedLaunch(): boolean | undefined {
    if (this.paneLifecycleInFlight || !this._mux || !this._muxSession) return undefined;
    return this.terminalState.carryFirstRunLaunch();
  }

  private _startupScreenOf(text: string | null | undefined): StartupScreenStatus | null {
    if (typeof text !== 'string') return null;
    const terminal = this.terminalState;
    const cli = getCli(this.mode)?.capabilities;
    const status = terminal.firstRunStatus(Date.now(), text, nativeScreenOptions({
      composerMark: cli?.composerReadyMark,
      composerGlyph: cli?.workDetect?.promptGlyph,
      crossAccount: crossAccountResumeFor(this.id, this.owner),
    })) ?? null;
    // A screen the office does not answer is logged once per launch by its shape, so a table row can be written for it.
    if (status && status.kind === 'first-run' && !status.answering && status.shown !== 'words' && !this.isWorking && terminal.claimFirstRunShape(status.id))
      console.warn(`[Session] ${this.id} is parked at ${status.label}, which the office does not answer. Screen shape: ${screenShape(text)}`);
    return status;
  }

  /**
   * Per-chunk working/idle detection for an interactive pane. Split out of the
   * PTY `onData` handler so it can be unit tested without spawning one.
   *
   * @param data raw PTY chunk, ANSI included
   */
  private _detectInteractiveActivity(data: string): void {
    const workDetect = getCli(this.mode)?.capabilities.workDetect;
    // The composer row carries this glyph when the CLI is waiting for input. It only
    // ARMS the check and is NOT evidence the turn ended: a CLI redraws its composer
    // about once a second all the way through a turn, which is exactly how a working
    // session used to flip to idle two seconds in. _confirmIdle() waits for the pane to
    // actually go quiet before believing it. A CLI that declares no glyph keeps Claude's,
    // which is the glyph every such session has been armed by until now.
    if (data.includes(workDetect?.promptGlyph ?? '❯'))
      this._watchIdleDeadline(this._paneActivity.composerSeen());

    // Detect when Claude starts working (thinking, writing, etc).
    // Fast path: spinner characters on raw data (Unicode, never inside ANSI sequences).
    if (SPINNER_PATTERN.test(data)) this._markWorking();

    // Activity fallback: current Claude Code animates `✻ Actualizing…` instead of a
    // braille spinner, so the fast path above misses entire turns, and matching the
    // new status line does not rescue it either (tmux repaints partially, so the
    // complete line reaches the PTY only every few tens of seconds). An unbroken run
    // of repaints is the signal that survives. This needs a pane Reverie can read:
    // without a glyph to arm the idle confirmation, a session latches busy forever.
    // A CLI that declares work detection
    // supplies its own glyph, and the non-external modes keep the run they always had.
    if (workDetect || !isExternalCliMode(this.mode)) {
      const sustained = this._activityStreak.record(Date.now());
      // A streak is the TRIGGER to look, not the verdict: typing into the composer
      // also produces a steady stream of repaints. The screen settles it, and only
      // an explicit "no working line" vetoes; a probe that cannot read the pane
      // (null) leaves the streak in charge.
      if (!this.isWorking && !this._paneActivity.probeInFlight && sustained) {
        const status = this._probePaneWorking();
        const mark = (working: boolean | null | undefined) => {
          if (working !== undefined && this._activityStreak.canMarkWorking(this.#clock.observedAt, Date.now(), working ?? undefined))
            this._markWorking();
        };
        if (status instanceof Promise) void status.then(mark);
        else mark(status);
      }
    }
  }

  /** A status read may run across an input event, respawn, or viewer replacement. */
  private _readPaneStatus(escapes = false, read: 'shared' | 'fresh' = escapes ? 'fresh' : 'shared'): PaneScreenFrame | Promise<PaneScreenFrame> {
    const mux = this._mux;
    const pane = this._muxSession;
    if (!mux || !pane) return null;
    const terminal = this.terminalState;
    const asynchronous = !!(mux.captureActivityScreen || mux.capturePaneTextAsync);
    const share = asynchronous && read === 'shared';
    const previous = share ? terminal.sharedPaneScreen(escapes) : undefined;
    const start = terminal.beginPaneScreenRead(share, escapes, previous?.current() ? previous.id : undefined);
    if (!start) return undefined;
    const { capture } = start;
    if (!capture) return start.result ?? undefined;

    const lifetime = this.captureRuntimePublicationCurrent();
    const { pid, muxName } = pane;
    const current = () => lifetime() && pane.pid === pid && pane.muxName === muxName;
    if (!asynchronous) {
      try {
        const frame = mux.capturePaneText?.(muxName, undefined, { escapes }) ?? null;
        return terminal.finishPaneScreenRead(capture, current()) ? frame : undefined;
      } catch (cause) {
        terminal.finishPaneScreenRead(capture, false);
        throw cause;
      }
    }

    try {
      const result = terminal.awaitPaneScreenRead(capture, share ? weakPaneScreenGuard(current) : undefined);
      if (!result) {
        terminal.finishPaneScreenRead(capture, false);
        return undefined;
      }
      const frame = mux.captureActivityScreen
        ? mux.captureActivityScreen(pane, escapes).catch(() => undefined)
        : mux.capturePaneTextAsync!(muxName, undefined, { escapes }).catch(() => null);
      void frame.then((text) => {
        terminal.publishPaneScreenRead(capture, current() && text !== undefined, text ?? undefined);
      }).catch((error: unknown) => terminal.rejectPaneScreenRead(capture, error));
      return result;
    } catch (cause) {
      terminal.finishPaneScreenRead(capture, false);
      throw cause;
    }
  }

  /**
   * Ask the pane what it is rendering right now.
   *
   * The PTY stream cannot answer this on its own: measured on a live worker,
   * Claude repaints roughly once a second for most of a turn but can then sit
   * completely silent for tens of seconds inside a single tool call, while the
   * `✻ Elucidating… (39s · ↓ 2.0k tokens)` line stays on screen the whole time.
   * Silence therefore proves nothing, and the rendered frame is the only cheap
   * source that is right in both directions.
   *
   * Rust limits how often a transition can issue a fresh `capture-pane`.
   *
   * @returns true/false when the screen could be read, undefined when the pane
   * changed during the read, or null when it could not be read
   *   (no mux, capture failed, tests). Callers must treat null as "no evidence"
   *   and fall back to their stream heuristics.
   */
  private _probePaneWorking(): boolean | null | undefined | Promise<boolean | null | undefined> {
    if (!this._mux || !this._muxSession) return null;
    const pending = this._paneActivity.joinProbe();
    if (pending) return pending;
    const probe = this._paneActivity.beginProbe(Date.now());
    if (probe == null) return this._paneActivity.probeWorking ?? null;
    let dialogCapture: number | null | undefined;
    let frame: ReturnType<Session['_readPaneStatus']> = undefined;
    try {
      dialogCapture = this._paneDialogWatch.beginCapture();
      frame = this._readPaneStatus();
      if (frame === undefined) {
        this._paneActivity.cancelProbe(probe);
        return undefined;
      }
      if (!(frame instanceof Promise)) return this._applyPaneWorkProbe(probe, frame, dialogCapture);
      const reply = this._paneActivity.shareProbe(probe);
      if (!reply) {
        void frame.catch(() => {});
        this._paneActivity.cancelProbe(probe);
        return undefined;
      }
      void frame.then((text) => {
        const working = text === undefined ? undefined : this._applyPaneWorkProbe(probe, text, dialogCapture);
        this._paneActivity.resolveProbe(probe, working !== undefined, working ?? undefined);
      }).catch((error: unknown) => this._paneActivity.rejectProbe(probe, error));
      return reply;
    } catch (error) {
      if (frame instanceof Promise) void frame.catch(() => {});
      try { this._paneActivity.cancelProbe(probe); } catch { /* Keep the original failure when cleanup cannot be confirmed. */ }
      throw error;
    }
  }

  private _paneRulesForMode() {
    const cli = getCli(this.mode);
    if (!this._paneRules || this._paneRules.cli !== cli) {
      const rules = new (nativeOffice().OfficePaneRules)(cli && JSON.stringify(cli));
      this._paneRules = { cli, rules };
    }
    return this._paneRules.rules;
  }

  private _applyPaneWorkProbe(probe: number, text: string | null, dialogCapture: number | null | undefined): boolean | null | undefined {
    const status = this._paneRulesForMode().read(text ?? undefined, basename(this.workingDir));
    const watchingChanged = this._paneActivity.completeProbe(probe, status.working, status.watching);
    if (watchingChanged == null) return undefined;
    if (watchingChanged) this.emit('watchingChanged');
    if (dialogCapture != null) this._completePaneDialogCapture(dialogCapture, text, status.working === true);
    if (status.model) this.noteReportedModel('screen', status.model);
    return status.working ?? null;
  }

  /**
   * Record a model the running CLI reported for itself: its statusline (claude's
   * exporter, via `POST /api/status-telemetry`) or its own footer. The newest report
   * wins whatever its source. An empty or unprintable report changes nothing.
   *
   * @returns true when the reported model changed (and `displayModelChanged` was emitted)
   */
  noteReportedModel(source: ReportedModelSource, raw: unknown): boolean {
    if (typeof raw !== 'string' || !this.#runtime.noteModelReport(source, raw)) return false;
    // The status does not change with it, so it needs a broadcast (and a persist) of its own.
    this.emit('displayModelChanged');
    return true;
  }

  /**
   * The model this session runs as far as the server knows, with its source.
   * The native session resolves endpoint, reported, configured and launch models in order.
   */
  get displayModel(): DisplayModel | undefined {
    return this.#runtime.displayModel(
      this._customModel?.modelId,
      launchModelFor(this.mode, this._launchOptionBag()),
    ) ?? undefined;
  }

  /**
   * The same option bag the spawn reads its launch params from: `model` at the top for
   * claude (the `--model` or app-wide default it was created with; inert for every other
   * CLI, which is why it is not handed over for them), each other CLI's own
   * `<Mode>Config`. Where a param lives is registry data (`legacyConfigForMode`).
   */
  private _launchOptionBag(): Record<string, unknown> {
    return {
      model: cliTakesSessionModel(this.mode) ? this._model : undefined,
      openCodeConfig: this._openCodeConfig,
      codexConfig: this._codexConfig,
      geminiConfig: this._geminiConfig,
      antigravityConfig: this._antigravityConfig,
      piConfig: this._piConfig,
      grokConfig: this._grokConfig,
      deepSeekConfig: this._deepSeekConfig,
      ompConfig: this._ompConfig,
    };
  }

  /**
   * Read the model this session's CLI config pins, with the reader its registry entry
   * names (`capabilities.modelDetect.configResolver`), and announce a change. Async and
   * bounded (the reader probes before it reads); a read that lands after a newer one,
   * or after the session stopped, is dropped. A remote or docker session's CLI reads its
   * config on another machine or in its container, so nothing local is read for it.
   */
  private _refreshConfigModel(): void {
    const name = getCli(this.mode)?.capabilities.modelDetect?.configResolver;
    if (!name || this._remote || this._docker) return;
    const read = this.#runtime.beginDisplayConfig();
    const overrides = this._environmentOverrides();
    resolveConfigModel(name, {
      config: legacyConfigForMode(this.mode, this._launchOptionBag()),
      // The session's own env first (already clamped for a non-granted owner), then the
      // server's: what the pane's CLI inherits.
      env: (key) => overrides?.[key] ?? process.env[key],
    }).then(
      (model) => {
        if (!this._isStopped && this.#runtime.observeDisplayConfig(read, model ?? undefined))
          this.emit('displayModelChanged');
      },
      () => {
        /* A reader answers null on doubt and never throws; a throw changes nothing. */
      }
    );
  }

  /**
   * Read the background-work chip off the same capture the working probe just took.
   *
   * The two questions are different. A turn that is running is work the user is waiting
   * for; a monitor, a backgrounded shell or a cloud session the agent started is work
   * the AGENT is waiting for, and it is the reason a pane can sit at its composer with
   * nothing to say and still not want anything from the user. `_confirmIdle` takes this
   * capture at exactly the moment the turn ends, which is the moment the answer starts
   * mattering.
   *
   * A capture that could not be read CLEARS the label rather than keeping the last one.
   * The two wrong answers are not symmetric: a stale label opens the next idle prompt
   * already acknowledged, so a failed capture would silence a real alert, while a dropped
   * label only costs a card and an alert that the next readable capture takes back.
   * Degrading toward the alert is the rule the whole signal is built on.
   */
  private _completePaneDialogCapture(id: number, text: string | null | undefined, working: boolean): void {
    if (this._paneDialogWatch.completeCapture(id, text ?? undefined, working)) this.emit('paneDialogChanged');
  }

  /**
   * Input reached a pane that shows a dialog: re-read it shortly, so answering it from
   * the dashboard (Esc, a picker choice) clears the chip at once rather than at the
   * next 30 s scan. One pending re-read at a time; nothing happens without a dialog.
   */
  private _recheckPaneDialogSoon(): void {
    if (!this._isStopped) this._watchPaneDialogDeadline(this._paneDialogWatch.scheduleAfterInput());
  }

  /** Scan for dialogs that opened while the pane was already idle. */
  private _ensurePaneDialogScan(): void {
    if (!this._isStopped) this._watchPaneDialogDeadline(this._paneDialogWatch.scheduleScan());
  }

  private _watchPaneDialogDeadline(deadline: NativePaneDeadline | null | undefined): void {
    if (!deadline) return;
    const { id } = deadline;
    deadline.listen(() => {
      if (this._isStopped) return;
      const step = this._paneDialogWatch.poll(id, this.isWorking);
      this._watchPaneDialogDeadline(step?.next);
      if (step?.capture != null) this._refreshPaneDialog(step.capture);
    });
  }

  private _refreshPaneDialog(capture: number): void {
    const apply = (text: string | null | undefined) => {
      if (this._isStopped) return;
      const working = typeof text === 'string' && (this.isWorking || this._paneRulesForMode().workingLine(text));
      this._completePaneDialogCapture(capture, text, working);
    };
    let frame: ReturnType<Session['_readPaneStatus']>;
    try {
      frame = this._readPaneStatus(false, 'fresh');
    } catch {
      apply(undefined);
      return;
    }
    if (frame instanceof Promise) void frame.then(apply, () => apply(undefined));
    else apply(frame);
  }

  /**
   * Mark the pane as working. Idempotent: `working` is emitted on the transition
   * only, so the per-chunk detectors can all call it freely.
   *
   * Deliberately does NOT cancel a pending idle confirmation. That confirmation
   * is what eventually notices the turn ended, and it already refuses to fire
   * while the pane is noisy, and cancelling it here would leave a session that
   * finished during a lull with nothing armed to ever call it idle.
   */
  private _markWorking(): void {
    if (!this._paneActivity.noteWorking()) return;
    this._status = 'busy';
    this.terminalState.observeFirstRunDecision(performance.now(), undefined, undefined, nativeScreenOptions({}));
    // A turn running means no dialog is holding the session any more.
    if (this._paneDialogWatch.noteWorking()) this.emit('paneDialogChanged');
    this.emit('working');
    if (this.terminalState.cancelResume(true)) this.emit('limitResumeCancelled', { reason: 'working' });
  }

  private _watchIdleDeadline(deadline: NativePaneDeadline | null | undefined): void {
    if (!deadline) return;
    const { id } = deadline;
    deadline.listen(() => this._confirmIdle(id));
  }

  private _discardPaneObservations(): void {
    this._paneActivity.discardReads();
    this._paneDialogWatch.discardCapture();
    this.terminalState.discardPaneScreenReads();
  }

  /** Read the pane when Rust requests fresh evidence after a quiet interval. */
  private _confirmIdle(id: number): void {
    if (this._isStopped) {
      this._discardPaneObservations();
      return;
    }
    const step = this._paneActivity.elapsed(id, this.#clock.observedAt, Date.now());
    this._watchIdleDeadline(step?.next);
    if (step?.action !== 'read') return;

    const confirm = (working: boolean | null | undefined) => {
      if (this._isStopped) return;
      const step = this._paneActivity.observed(id, working !== undefined, working ?? undefined,
        this.#clock.observedAt, Date.now(), this._status === 'busy');
      this._watchIdleDeadline(step?.next);
      if (step?.action === 'working') this._markWorking();
      else if (step?.action === 'announce-idle') this._concludeIdle(this.isWorking);
    };
    let probe: ReturnType<Session['_probePaneWorking']>;
    try {
      probe = this._probePaneWorking();
    } catch {
      confirm(undefined);
      return;
    }
    if (probe instanceof Promise) void probe.then(confirm, () => confirm(undefined));
    else confirm(probe);
  }

  /**
   * The one place a pane is concluded idle: status, working flag and prompt stamp
   * change together, and the change is ANNOUNCED. The `idle` event is what the web
   * server turns into `session:idle` plus a state broadcast, so a path that flips
   * `_status` without it leaves every browser on the `busy` it was last sent. A fresh
   * codex pane used to stay "working" in the UI for its whole life that way.
   *
   * @param turnEnded a real turn just finished (not a pane becoming ready at launch)
   */
  private _concludeIdle(turnEnded: boolean): void {
    this._ensurePaneDialogScan();
    this._paneActivity.noteIdle();
    this.terminalState.concludeIdle(Date.now());
    // Only a finished turn proves omp has written its session file; a pane that is
    // merely ready has nothing to resolve yet and could claim a neighbour's file.
    if (turnEnded) this._maybeCaptureOmpSessionId();
    this.emit('idle');
    this._checkCapacityRetry();
  }

  private _watchClaudeStartup(): void {
    this._endClaudeStartup();
    const ticket = this.terminalState.armStartupClear();
    if (!ticket) return;
    const finish = (ready: boolean) => {
      const clear = this.terminalState.finishStartupClear(ticket, ready);
      if (clear == null) return;
      this._cancelClaudeStartup = undefined;
      if (clear) this.emit('clearTerminal');
    };

    const buffer = this._terminalBuffer;
    const wait = this._mux?.awaitClaudeStartup;
    try {
      const startup = buffer instanceof FrontTerminalRecording
        ? wait && buffer.watchClaudeStartup(wait)
        : buffer.watchClaudeStartup();
      if (!startup) {
        finish(false);
        return;
      }
      this._cancelClaudeStartup = () => startup.cancel();
      void startup.wait().then(finish).catch((error) => {
        finish(false);
        console.error('[terminal] Could not watch Claude startup:', error);
      });
    } catch (error) {
      this._endClaudeStartup();
      if (!(error instanceof TerminalLaneFault)) throw error;
    }
  }

  private _endClaudeStartup(): void {
    this.terminalState.cancelStartupClear();
    const cancel = this._cancelClaudeStartup;
    this._cancelClaudeStartup = undefined;
    cancel?.();
  }

  /** Apply the startup decision through the ordinary idle and refresh events. */
  private _armPaneSettle(isRestored: boolean): void {
    const attempt = this.terminalState.armLaunchSettle(isRestored, isExternalCliMode(this.mode),
      !!getCli(this.mode)?.capabilities.workDetect, Date.now(), performance.now());
    if (!attempt) return;
    void attempt.wait().then((elapsed) => {
      if (!elapsed) return;
      const outcome = this.terminalState.finishLaunchSettle(attempt, this._status === 'busy',
        this.isWorking, !!getCli(this.mode)?.capabilities.workDetect, performance.now());
      if (outcome?.announceIdle) this._concludeIdle(false);
      if (outcome?.refresh) this.emit('needsRefresh');
    }).catch((error) => console.error('[terminal] Could not settle pane startup:', error));
  }

  /**
   * A brand-new omp session (never yet respawned, so
   * {@link _pinOmpRespawnId} has never run) has no captured
   * omp-native session id: `claudeSessionId` still defaults to this
   * session's OWN Reverie id from the constructor. Until something aliases
   * it, the omp history scan's row for this exact conversation (keyed by
   * omp's own uuid) merges with nothing and shows up a second time. The
   * first turn going idle is the first moment omp has definitely written
   * its session file, so resolve and alias it here — best-effort, and only
   * once (skips once `claudeSessionId` differs from `this.id`, whether from
   * this capture or a resume/respawn that already resolved one).
   */
  private _maybeCaptureOmpSessionId(): void {
    if (getCli(this.mode)?.capabilities.transcript !== 'omp-jsonl' || this.claudeSessionId !== this.id) return;
    // Same host-local-filesystem trap as `_pinOmpRespawnId`: the omp session file for a
    // remote session lives on the remote host, not here, so scanning locally risks aliasing
    // this session onto an unrelated local omp conversation that happens to mangle to the
    // same directory name. Never resolvable from here — skip.
    if (this._remote) return;
    try {
      const resolvedId = resolveAndClaimOmpSessionId(this.workingDir);
      if (resolvedId) {
        this.#conversation.useLaunchAlias(resolvedId);
        this.#runtime.setProviderOptions('ompConfig', JSON.stringify({ ...this._ompConfig, resumeSessionId: resolvedId }));
      }
    } catch {
      // Best-effort: a failed capture just means the next respawn tries again.
    }
  }

  /**
   * Process expensive parsers (ANSI strip, bash tool, token, CLI info).
   * Receives the chunks admitted by the native parser throttle.
   */
  private _processExpensiveParsers(rawData: string): void {
    // Lazy ANSI strip: only compute cleanData when a consumer actually needs it.
    let _cleanData: string | null = null;
    const getCleanData = (): string => {
      if (_cleanData === null) {
        _cleanData = rawData.replace(ANSI_ESCAPE_PATTERN_FULL, '');
      }
      return _cleanData;
    };

    // Work detection by status line, ahead of the external-CLI gate below. The pattern
    // comes from the CLI's own registry entry, so this is the one parser here that is not
    // Claude-specific — and it sat under that gate, which is why an external CLI reported
    // itself idle through an entire turn. Guarded on the descriptor so a CLI without one
    // still skips the ANSI strip the gate used to save it.
    if (!this.isWorking && getCli(this.mode)?.capabilities.workDetect) {
      if (this._paneRulesForMode().workingLine(getCleanData())) this._markWorking();
    }

    // A turn that died at model capacity before it ever looked busy never reaches _concludeIdle; its error text does arrive here.
    const check = this.#capacityRetry?.noteOutput(rawData);
    if (check) {
      const { id } = check;
      const admitted = this._captureCapacityPane();
      check.listen(() => this._checkCapacityRetry(id, admitted));
    }

    // Skip Claude-specific parsers for external CLI sessions (Bash tools,
    // token + CLI-info parsing all depend on Claude's output format).
    if (isExternalCliMode(this.mode)) return;

    if (this.#bashTools.enabled) {
      const tools = this.#bashTools.feed(getCleanData(), true, Date.now(), performance.now());
      for (const tool of tools) {
        this.emit(tool.status === 'completed' ? 'bashToolEnd' : 'bashToolStart', tool);
      }
      if (tools.length > 0) this._watchBashTools();
    }

    // Usage-limit pause detection (auto-resume on usage limit)
    if (this.autoResumeEnabled) {
      const schedule = this.terminalState.observeResume(getCleanData(), 'output', Date.now());
      if (schedule) this._scheduleLimitResume(schedule);
    }

    // Parse token count from status line (e.g., "123.4k tokens" or "5234 tokens")
    if (rawData.includes('token')) {
      this.parseTokensFromStatusLine(getCleanData());
    }

    // Parse Claude Code CLI info (version, model, account type) from startup
    if (this.#runtime.needsCliBanner && this.#runtime.observeCliBanner(getCleanData())) {
      this.#emitCliInfo();
    }

    // Legacy gerunds, Claude-only. The status-line pattern above already ran for every
    // CLI that declares one, so this adds only the older wording. Current Claude
    // randomizes the word ("Actualizing…", "Finagling…"), so these catch a fraction of
    // turns; the pattern above and the activity streak carry the rest.
    if (!this.isWorking) {
      const cleanData = getCleanData();
      if (
        cleanData.includes('Thinking') ||
        cleanData.includes('Writing') ||
        cleanData.includes('Reading') ||
        cleanData.includes('Running')
      ) {
        this._markWorking();
      }
    }
  }

  private _watchBashTools(): void {
    const deadline = this.#bashTools.nextDeadline(performance.now());
    if (!deadline) return;
    const { id } = deadline;
    deadline.listen(() => {
      const tools = this.#bashTools.finishDeadline(id, performance.now());
      if (tools) this.emit('bashToolsUpdate', tools);
      this._watchBashTools();
    });
  }

  /**
   * Starts a plain shell session (bash/zsh) without Claude CLI.
   *
   * Useful for debugging, testing, or when you just need a terminal.
   * Uses the user's default shell from $SHELL or falls back to /bin/bash.
   *
   * @throws {Error} If a process is already running in this session
   *
   * @example
   * ```typescript
   * const session = new Session({ workingDir: '/project', mode: 'shell' });
   * await session.startShell();
   * session.write('ls -la\r');
   * ```
   */
  async startShell(admitted?: () => boolean): Promise<void> {
    if (this._remote) throw new Error(REMOTE_SSH_SESSIONS_RETIRED);
    return this._withWorkspaceHookStart('shell', admitted);
  }

  #bindShellPty(client: SessionClient, binding: 'start' | 'observe'): void {
    this._pid = client.pid;
    console.log('[Session] Shell PTY spawned with PID:', this._pid);

    const detach = this.#captureMuxDetach();
    this.#subscribePty(client, 'shell', undefined, (exitCode) => {
      console.log('[Session] Shell PTY exited with code:', exitCode);
      this._discardPaneObservations();
      // If using mux, mark the session as detached but don't kill it
      detach?.();
      this.emit('exit', exitCode);
    });

    if (binding === 'observe') return;
    // Readiness is observational. The user can already be editing the first line.
    const settle = this.terminalState.armShellSettle(performance.now());
    if (settle) {
      void settle.wait().then((elapsed) => {
        if (!elapsed || this.ptyProcess !== client) return;
        const outcome = this.terminalState.finishLaunchSettle(settle, false, false, false, performance.now());
        if (!outcome?.announceIdle) return;
        this._status = 'idle';
        this._paneActivity.noteIdle();
        this.emit('idle');
      }).catch((error) => console.error('[terminal] Could not settle shell startup:', error));
    }
  }

  #captureMuxDetach(): (() => void) | undefined {
    const pane = this._muxSession, mux = this._mux;
    if (!pane || !mux) return;
    let current: (() => boolean) | undefined;
    try {
      current = mux.capturePaneRegistration?.(this.id, pane);
    } catch (error) {
      if (!(error instanceof TerminalLaneFault) || error.statusCode !== 503) throw error;
      return;
    }
    if (mux.capturePaneRegistration && !current) return;
    return () => {
      if (this._muxSession !== pane || this._mux !== mux) return;
      try {
        if (current ? current() : mux.getSession(this.id) === pane) mux.setAttached(this.id, false);
      } catch (error) {
        // The owner can exit before its PTY's exit callback has run.
        if (!(error instanceof TerminalLaneFault) || error.statusCode !== 503) throw error;
      }
    };
  }

  /**
   * Runs a one-shot prompt and returns the result.
   *
   * This spawns Claude CLI with `--output-format stream-json` to get
   * structured JSON output. The promise resolves when Claude completes
   * the response.
   *
   * @param prompt - The prompt text to send to Claude
   * @param options - Optional configuration
   * @param options.model - Model to use ('opus', 'sonnet', or full model name). Defaults to default model.
   * @param options.onProgress - Callback for progress updates (token count, status)
   * @param options.admitted - Checks the caller's original session registration through dispatch.
   * @returns Promise resolving to the result text and total cost in USD
   * @throws {Error} If a process is already running in this session
   *
   * @example
   * ```typescript
   * const session = new Session({ workingDir: '/project' });
   * const { result, cost } = await session.runPrompt('Explain this code', { model: 'opus' });
   * console.log(`Response: ${result}`);
   * console.log(`Cost: $${cost.toFixed(4)}`);
   * ```
   */
  async runPrompt(
    prompt: string,
    options?: { model?: string; onProgress?: (info: { tokens?: number; status?: string }) => void; admitted?: () => boolean }
  ): Promise<{ result: string; cost: number }> {
    if (this._isStopped) throw new Error('Session is stopped');
    const admitted = options?.admitted ?? (() => true);
    if (!admitted()) throw new Error('The original session registration changed');
    this._assertProviderLaunchAdmission();
    if (this._remote) throw new Error(REMOTE_SSH_SESSIONS_RETIRED);
    if (this._workerResourceLaunch) throw new Error('Protected resource launch requires its original normal multiplexer path');
    if (this._inputHeldForRecovery()) throw this.#providerDispatchUncertainty ?? this.#unconfirmedInputError() ?? new Error('Session input is held for recovery');
    if (this.viewerInputHeld || this.paneLifecycleInFlight) throw new Error('The terminal viewer is reconnecting');
    if (this.ptyProcess) throw new Error('Session already has a running process');
    const selected = this.captureRuntimeSelection();
    const launch = runtimeSwitches.claimPrompt(this.id, () => ({
      registered: admitted() && selected(),
      stopped: this._isStopped || ownerStopPending(this.id),
      authorized: this._providerEffectsAdmitted() && !this._closing,
      busy: !!this.ptyProcess || this.viewerInputHeld || this.paneLifecycleInFlight,
    }));
    try {
      return await this.#runClaimedPrompt(prompt, options?.model, launch);
    } finally {
      launch.release();
    }
  }

  async #runClaimedPrompt(prompt: string, model: string | undefined, launch: PromptLaunch) {
    const dispatch = this._stageProviderHookDispatch('prompt', launch.current, () => !this.ptyProcess);
    const args = nativeOffice().officeDirectClaudeArguments(JSON.stringify({
      kind: 'prompt', prompt, model, claudeMode: this._claudeMode, allowedTools: this._allowedTools,
    }));
    let start: PreparedDirectPty;
    try {
      start = await this.#prepareDirectPtyStart(
        dispatch, getClaudeBinaryPath(), args, directPtyEnvironmentWire('claude', this.id),
      );
      // The intent write yields to owner stops and competing clients.
      // Do not clear an old recording until the original prompt may proceed.
      if (!launch.authorize() || !dispatch.current()) throw new Error('The original prompt launch changed');
      start.requireVacant();
    } catch (cause) {
      dispatch.settle(false);
      throw dispatch.publication!.fenced ? this._holdUnconfirmedProvider(cause) : cause;
    }

    let pending;
    try {
      this._resetBuffers();
      pending = this._sessionOutput.beginPromptRun();
      if (!pending) throw new Error('An earlier prompt is still settling');
    } catch (error) {
      dispatch.settle(false);
      throw error;
    }
    const { run, result } = pending;

    try {
      try {
        this.ptyProcess = this.#spawnProviderPty(start);
      } catch (spawnErr) {
        dispatch.settle(false);
        this._holdUnconfirmedProvider(spawnErr);
        console.error('[Session] Failed to spawn Claude PTY for runPrompt:', spawnErr);
        this.emit(
          'error',
          `Failed to spawn Claude: ${spawnErr instanceof Error ? spawnErr.message : String(spawnErr)}`
        );
        throw spawnErr;
      }

      const client = this.ptyProcess;
      this._pid = client.pid;
      console.log('[Session] PTY spawned with PID:', this._pid);

      this.#subscribePty(client, 'prompt', (data, current) => {
        this.processOutput(data, current, run);
      }, (exitCode) => {
        console.log('[Session] PTY exited with code:', exitCode);
        const tail = this._sessionOutput.finishPrompt();
        if (tail) this._textOutput.append(tail);
        this._settlePrompt(run, exitCode);
        this.emit('exit', exitCode);
      });
      try {
        if (!dispatch.settle(true)) throw new Error('Original provider launch could not be settled');
      } catch (cause) {
        dispatch.settle(false);
        throw this._holdUnconfirmedProvider(cause, dispatch.publication);
      }
    } catch (err) {
      this._status = 'error';
      // The exit observer still cleans up a child whose launch was uncertain.
      this._sessionOutput.rejectPromptRun(run, err);
    }
    return result;
  }

  private _settlePrompt(run: number, exitCode: number): void {
    const settlement = this._sessionOutput.settlePromptRun(run, exitCode);
    if (!settlement) return;

    try {
      if (settlement.kind === 'complete') {
        const result = settlement.resultWire == null ? this._textOutput.value : JSON.parse(settlement.resultWire) as string;
        const cost = this.#usage.finishPrompt(settlement.cost ?? undefined);
        this._status = 'idle';
        this.emit('completion', result, cost);
        this._sessionOutput.completePromptRun(run, result, cost);
      } else if (settlement.kind === 'failed') {
        this._status = 'error';
        this._sessionOutput.rejectPromptRun(run, new Error(this._textOutput.value || 'Process exited with error'));
      } else {
        this._status = 'idle';
        this._sessionOutput.completePromptRun(run, this._textOutput.value || this._terminalBuffer.value, this.totalCost);
      }
    } catch (error) {
      // The front can close its recording before the PTY exit arrives.
      this._status = 'error';
      this._sessionOutput.rejectPromptRun(run, error instanceof Error ? error : new Error(String(error)));
    }
  }

  private _resetBuffers(): void {
    this.#runtime.cancelLaunchInspection();
    this.#runtime.cancelDisplayConfig();
    this._endClaudeStartup();
    this.terminalState.cancelLaunchSettle();
    this._discardPaneObservations();
    this._status = 'busy';
    this._terminalBuffer.clear();
    this._textOutput.clear();
    this._sessionOutput.clearPromptMessages();
    this._sessionOutput.discard();
    const clearedTracking = this.ptyProcess instanceof FrontAttachment
      ? this.ptyProcess.resetDisplay() : this.terminalState.resetOutputFilter();
    if (clearedTracking) this.emit('mouseTrackingChanged', false);

    this._markActivity(true);
  }

  private _clearAllTimers(): void {
    this._discardPaneObservations();
    this.#runtime.cancelVersionProbe();
    this.#runtime.cancelLaunchInspection();
    this.#runtime.cancelDisplayConfig();
    this._paneDialogWatch.stop();
    // Stop re-sending Enter for a prompt this session will never take now, and looking for unsent office lines
    this.terminalState.cancelOfficeComposerSweep();
    this._cancelSubmitVerification();
    // Stop the first-run screen scan and its follow-up read
    this.terminalState.disarmFirstRunScan();

    // A compaction cannot be in progress once the session is torn down
    this.noteCompaction('interrupted');

    this._sessionOutput.discard();

    // Destroy auto-compact/auto-clear automation (clears its timers)
    this.terminalState.stopAutomation();
    this.#capacityRetry?.destroy();

    // Clear prompt check timers
    this._endClaudeStartup();
    this.terminalState.cancelLaunchSettle();

  }

  private _publishPromptMessage(run: number, observed: NativePromptLine, rawLine: string): void {
    try {
      const msg = JSON.parse(observed.clean) as ClaudeMessage;
      this.emit('message', msg);
      if (observed.alias != null) this.#conversation.useLaunchAlias(observed.alias);
      if (observed.taskTicket != null && !this._publishPromptTasks(run, observed.taskTicket)) {
        this._textOutput.append(rawLine + '\n');
        return;
      }
      for (const text of observed.text) this._textOutput.append(text);
      if (observed.rawFallback) this._textOutput.append(rawLine + '\n');
      if (observed.usage) {
        this.#usage.observeTranscript(observed.usage.input ?? undefined, observed.usage.output ?? undefined);
        this._checkTokenMaintenance();
      }
      if (observed.resultCost != null) this.#usage.observeResultCost(observed.resultCost);
    } catch (parseErr) {
      console.debug(
        '[Session] Could not publish prompt message:',
        parseErr instanceof Error ? parseErr.message : parseErr
      );
      this._textOutput.append(rawLine + '\n');
    }
  }

  private _publishPromptTasks(run: number, ticket: number): boolean {
    const report = this._sessionOutput.observePromptTasks(run, ticket, Date.now());
    if (!report) return false;
    for (const task of report.tasks) {
      switch (task.status) {
        case 'running':
          this.emit('taskCreated', task);
          break;
        case 'completed':
          this.emit('taskCompleted', task);
          break;
        case 'failed':
          this.emit('taskFailed', task, task.output || 'Unknown error');
          break;
      }
    }
    return !report.malformed;
  }

  private processOutput(data: string, current: () => boolean, run: number): void {
    if (this._isStopped || !current()) return;

    const { lines, overflow, deadline } = this._sessionOutput.pushPrompt(data);
    if (overflow) this._textOutput.append(overflow);
    if (deadline) deadline.listen(() => {
      if (this._isStopped || !current()) return;
      const tail = this._sessionOutput.flushPrompt(deadline.id);
      if (tail) this._textOutput.append(tail);
    });
    for (const line of lines) {
      if (!current()) return;
      const observed = this._sessionOutput.observePromptLine(run, line);
      if (!observed) return;

      if (observed.message) {
        this._publishPromptMessage(run, observed, line);
      } else if (observed.visible) {
        this._textOutput.append(line + '\n');
      }
    }
  }

  private parseTokensFromStatusLine(cleanData: string): void {
    if (!cleanData.includes('token')) return;
    const { updated, warning } = this.#usage.observeStatus(cleanData);
    if (warning) console.warn(`[Session ${this.id}] Rejected terminal usage: ${warning}`);
    if (updated) this._checkTokenMaintenance();
  }

  #observeStartedCliVersion(): void {
    const mode = this.mode;
    if (!cliNeedsVersionProbe(mode)) return;
    const docker = this._docker;
    const probe = this.#runtime.versionProbe(Boolean(docker));
    if (!probe) return;
    if (!docker) {
      this.#publishProbedCliVersion(probe, resolveSessionCliVersion(mode));
      return;
    }
    probe.listen(() => {
      if (this._isStopped || !this.#runtime.versionProbeCurrent(probe)) return;
      void probeDockerCliVersion(docker, mode)
        .then(version => this.#publishProbedCliVersion(probe, version))
        .catch(() => { /* best-effort */ });
    });
  }

  #publishProbedCliVersion(probe: NativeVersionProbe, version: string | null | undefined): void {
    if (version && !this._isStopped && this.#runtime.observeVersion(version, probe)) this.#emitCliInfo();
  }

  #emitCliInfo(): void {
    this.emit('cliInfoUpdated', { version: this._cliVersion, ...this.#runtime.cliBanner });
  }

  /** Trusted in-process input lease; never serialized or accepted from HTTP. */
  captureInputAdmission(caller?: () => boolean): () => boolean {
    const subject = this.terminalState.captureInput(this.inputIdentity());
    return issueInputAdmission(subject, () => (!caller || caller())
      && this.terminalState.admitsInput(subject, this.inputIdentity())
      && !this._inputHeldForRecovery() && !this._isStopped);
  }

  /** Capture the provider launch whose decision is eligible for a scoped Copy. */
  captureCrossAccountCopyDecision(): CrossAccountCopyDecision | undefined {
    const cli = shippedCli(this.mode)?.capabilities;
    if (cli?.startupAccountProfile !== 'anthropic-local-account-v1' || !this.rawInputHasNativeOutcome) return;
    const original = this.captureInputAdmission();
    const read = () => {
      if (!original() || this.pid === null || this.isWorking || this.viewerInputHeld || this.composerHeldByMove ||
          crossAccountResumeFor(this.id, this.owner) !== 'ask') return;
      let frame: string | null;
      try { frame = this.readScreen(); } catch { return undefined; }
      if (frame === null || this._startupScreenOf(frame)?.kind !== 'decision') return;
      return nativeOffice().officeCrossAccountCopyStep(frame, {
        composerMark: cli.composerReadyMark, composerGlyph: cli.workDetect?.promptGlyph, askCrossAccount: true,
      });
    };
    if (!read()) return;
    return {
      read,
      press: async (step, granted) => {
        const admitted = () => granted() && sameCopyStep(step, read());
        if (!admitted()) return 'refused';
        const ticket = await this.beginPairedMuxInput(step.key);
        if (typeof ticket === 'string') return ticket === 'held' ? 'unconfirmed' : 'refused';
        const effect = admitted() ? await ticket.copyDecision(step.screen, step.selection) : 'refused';
        const outcome = await ticket.finish(effect === 'applied' ? 'written' : effect);
        return outcome === 'typedUnsent' ? 'unconfirmed' : outcome;
      },
    };
  }

  private inputIdentity(): NativeInputIdentity {
    const mux = this._mux, pane = this._muxSession, pty = this.ptyProcess;
    const registered = !mux || (typeof mux.getSession === 'function' && (mux.getSession(this.id) ?? null) === pane);
    const registration = registered && pane ? mux?.inputRegistration?.(this.id, pane) : undefined;
    return {
      workspaceEpoch: this.#hooks.epoch,
      mode: this.mode,
      owner: this.owner,
      protocol: cliInputProtocol(this.mode),
      mux: mux ? inputObjectIdentity(mux) : undefined,
      pane: pane ? {
        row: inputObjectIdentity(pane), registration, sessionId: pane.sessionId,
        muxName: pane.muxName, pid: pane.pid, owner: pane.owner,
      } : undefined,
      pty: pty ? inputObjectIdentity(pty) : undefined,
      registered: registered && (!pane || !mux?.inputRegistration || registration !== undefined),
    };
  }

  refusesAgentDecisionInput(data: string): boolean {
    const stock = shippedCli(this.mode)?.capabilities;
    if (stock?.startupAccountProfile !== 'anthropic-local-account-v1') return false;
    const frame = this.readScreen();
    if (frame === null) return data.includes('\x1b') && this.terminalState.firstRunShortOfComposer;
    const ask = crossAccountResumeFor(this.id, this.owner) === 'ask';
    return nativeOffice().officeDecisionInputRefused(frame, ask ? '' : data, stock.workDetect?.promptGlyph ?? '❯');
  }

  /**
   * Sends input directly to the PTY process.
   *
   * For interactive sessions, this is how you send user input to Claude.
   * Remember to include `\r` (carriage return) to simulate pressing Enter.
   *
   * @example
   * ```typescript
   * session.write('hello world');  // Text only, no Enter
   * session.write('\r');           // Enter key
   * session.write('ls -la\r');     // Command with Enter
   * ```
   *
   * @param data - The input data to send (text, escape sequences, etc.)
   * @returns true if the data reached a PTY. A session whose PTY is gone still
   * discards the data, but it used to do so with no signal at all — which is how
   * input could disappear while the caller believed it had been delivered.
   */
  write(data: string, options: SessionWriteOptions = {}): boolean {
    const write = this.prepareRawInput(data, options);
    if (!write) return false;
    const submittedPrompt = this._trackSubmit(data, options);
    this._recheckPaneDialogSoon();
    try {write.client.write(data);} catch (cause) {throw this.holdUnconfirmedInput(cause);}
    if (!write.admitted()) throw this.holdUnconfirmedInput();
    this._emitSubmittedPrompt(submittedPrompt);
    return true;
  }

  get rawInputHasNativeOutcome(): boolean {
    return this.ptyProcess instanceof FrontAttachment;
  }

  async attachedInputHeld(tag?: RawInputReceiptTag, recover = false): Promise<boolean> {
    const original = this.ptyProcess;
    if (!(original instanceof FrontAttachment)) return false;
    const binding = this.terminalState.captureBinding();
    try {
      return await original.inputFence(tag, recover) || !this.terminalState.bindingCurrent(binding);
    } catch {
      return true;
    }
  }

  beginPairedMuxInput(input: string, tag?: RawInputReceiptTag): Promise<MuxInputClaim> {
    const attachment = this.ptyProcess;
    if (!(attachment instanceof FrontAttachment) || !this._mux || !this._muxSession) return Promise.resolve('refused');
    const identity = tag ?? nativeOffice().officeTerminalInputFingerprint(input, undefined, true, false, false);
    return attachment.beginMuxInput(identity, input.includes('\r'));
  }

  async writePairedNewline(chord: NewlineSequence, admitted: () => boolean): Promise<Effected | 'held'> {
    const attachment = this.ptyProcess;
    if (!(attachment instanceof FrontAttachment)) return 'refused';
    const binding = this.terminalState.captureBinding();
    const current = () => admitted() && this.terminalState.bindingCurrent(binding);
    if (!current()) return 'refused';

    const identity = nativeOffice().officeTerminalInputFingerprint(chord, undefined, true, false, false);
    const ticket = await attachment.beginMuxInput(identity, false);
    if (typeof ticket === 'string') return ticket;

    const effect = current() ? await ticket.newline(chord) : 'refused';
    const requested = effect === 'refused' ? 'refused' : effect === 'applied' && current() ? 'written' : 'unconfirmed';
    const settled = await ticket.finish(requested);
    if (settled === 'refused') return 'refused';
    return settled === 'written' && current() ? 'applied' : 'unconfirmed';
  }

  /** Public input receipts for attached terminals settle after the native PTY write. */
  writeWithOutcome(data: string, options: SessionWriteOptions, tag?: RawInputReceiptTag): boolean | Promise<RawInputOutcome> {
    if (!(this.ptyProcess instanceof FrontAttachment)) return this.write(data, options);
    const write = this.prepareRawInput(data, options);
    if (!write || !(write.client instanceof FrontAttachment)) return false;
    return write.client.writeConfirmed(data, tag).then((written) => {
      if (written !== true) return written;
      if (!write.admitted()) return 'unconfirmed';
      this._recheckPaneDialogSoon();
      this._emitSubmittedPrompt(this._trackSubmit(data, options));
      return true;
    });
  }

  private prepareRawInput(data: string, options: SessionWriteOptions):
    { client: SessionClient; admitted: () => boolean } | undefined {
    const binding = this.terminalState.captureBinding();
    const original = this.captureInputAdmission();
    const current = () => original() && this.terminalState.bindingCurrent(binding);
    const admitted = () => (!options.admitted || options.admitted()) && current();
    if (!admitted() || options.effectAdmitted?.() === false || this.viewerInputHeld || this._inputHeldForRecovery()) return undefined;
    // An agent's raw write (a mux failure's fallback, an explicit raw send) is checked here, with no await before the write.
    if (options.agentInput && this.composerHeldByMove) {
      options.onMoveHeld?.();
      return undefined;
    }
    if (options.agentInput && this.refusesAgentDecisionInput(data)) {
      options.onDecisionHeld?.();
      return undefined;
    }
    // The final guard can itself observe a new terminal. Never look up
    // a replacement as the recipient of the previously selected write.
    const client = this.ptyProcess;
    return client && current() ? { client, admitted } : undefined;
  }

  // ── Conversation tracking ─────────────────────────────────────────────
  /** Whether a person typed into this pane through the office within the last `ms` milliseconds. */
  userTypedWithin(ms: number): boolean {
    return this.terminalState.personTypedWithin(performance.now(), ms);
  }

  /** Wall-clock ms of the latest submission, used to match CLI history to this pane. */
  get lastSubmitAt(): number {
    return this.terminalState.lastSubmitAt;
  }

  /**
   * Stamps the pane's last Enter for EVERY write, and feeds the auto-name
   * tracker only for user-originated input on a prompt-taking CLI. Cron
   * launches, automatic `/clear`s, approval answers and the
   * trust-dialog keys all arrive without `fromUser` and so can never name a tab.
   */
  private _trackSubmit(data: string, options: SessionWriteOptions): string[] | Promise<string[]> {
    if (options.fromUser) this.terminalState.recordPersonInput(performance.now());
    const submitted = options.fromUser && this.#runtime.acceptsPrompts ? this._submittedPromptTracker.feed(data) : [];
    if (data.includes('\r') || data.includes('\n')) this.markPromptSubmitted();
    return submitted;
  }

  /**
   * Feeds user input that reaches the pane AROUND the write paths: the
   * send-key route injects Shift+Enter's line feed through `tmux send-keys -H`
   * directly, and without this the two lines of a prompt joined with no
   * separator. Reports submissions like a write would (a line feed never is one).
   */
  trackUserInput(data: string): void {
    this.terminalState.recordPersonInput(performance.now());
    if (!this.#runtime.acceptsPrompts) return;
    this._emitSubmittedPrompt(this._submittedPromptTracker.feed(data));
  }

  private _emitSubmittedPrompt(prompts: string[] | Promise<string[]>): void {
    if (!Array.isArray(prompts)) {
      void prompts.then((observed) => this._emitSubmittedPrompt(observed))
        .catch(() => console.warn('[terminal] Submitted-prompt notification could not be delivered.'));
      return;
    }
    for (const prompt of prompts) {
      this.emit('promptSubmitted', prompt);
    }
  }

  /** Record a submission from an Office write. */
  markPromptSubmitted(): void {
    this.terminalState.recordSubmission(Date.now(), performance.now());
  }

  /**
   * The highest input seq recorded for `clientId`, or 0 when this session has
   * never seen it.
   *
   * Reported back on a REJECTED (duplicate) frame so the client can lift its own
   * counter above this watermark. Without that number a client whose persisted
   * counter fell behind ours has no way to find its way out: every fresh
   * keystroke it sends lands at or below the watermark, is dropped as a
   * duplicate, and is ACKed anyway — so the UI looks healthy while nothing is
   * delivered, and a reload restores the same stale counter from localStorage.
   */
  lastInputSeq(clientId: string): number {
    return this.terminalState.lastInputSeq(clientId);
  }

  /** Negative-only watermark observation; unlike lastInputSeq, unseen and spent zero differ. */
  inputSeqSpent(clientId: string, seq: number): boolean {
    return this.terminalState.inputSeqSpent(clientId, seq);
  }

  shouldApplyInput(clientId: string, seq: number): boolean {
    return this.terminalState.claimInputSeq(clientId, seq);
  }

  /**
   * Undo the bookkeeping of {@link shouldApplyInput} for a delivery that failed.
   *
   * Without this, the reliable-delivery layer guarantees exactly-once delivery of
   * something that may never have been delivered: the seq is recorded as applied
   * BEFORE the write is attempted, so a client retry — the very mechanism the seq
   * exists for — is rejected as a duplicate and the input is lost for good.
   *
   * Only rolls back if `seq` is still the newest recorded one; a later input has
   * already superseded it and must not be re-opened.
   */
  forgetInputSeq(clientId: string, seq: number): void {
    this.terminalState.forgetInputSeq(clientId, seq);
  }

  /**
   * Sends input via the terminal multiplexer's direct input mechanism.
   *
   * More reliable than direct PTY write for programmatic input, especially
   * with Claude CLI which uses Ink (React for terminals).
   * Uses tmux `send-keys -l` to inject text + Enter.
   *
   * @param data - Input data with optional `\r` for Enter
   * @returns true if input was sent, false if no mux session or PTY
   *
   * @example
   * ```typescript
   * session.writeViaMux('/clear\r');  // Send /clear command
   * session.writeViaMux('/init\r');   // Send /init command
   * ```
   */
  /** Whether a plan move owns this composer now: no agent may type into it (the move's own handoff is not an agent write). */
  get composerHeldByMove(): boolean {
    return this.terminalState.composerHeldByMove;
  }

  /** Hold the model-capacity auto-resume, and every agent's input, while something else (a plan move) owns this composer. */
  pauseCapacityRetry(): () => void {
    return this._holdCapacityRetry(this.terminalState.holdComposerForMove());
  }

  private _holdCapacityRetry(hold: NativeComposerHold): () => void {
    const retry = this.#capacityRetry;
    const pause = retry?.pause();
    return () => {
      if (this.terminalState.releaseComposerHold(hold) && pause != null && retry?.release(pause)) {
        this._checkCapacityRetry();
      }
    };
  }

  private _capacityObservation(retry: NativeCapacityRetry, admitted: () => boolean,
    firing: boolean, timer?: number): CapacityObservation {
    const blocked = () => this._isStopped || this.viewerInputHeld || this.terminalInputHeld || !admitted();
    const stopped = blocked();
    const working = this.isWorking;
    if (!retry.canObserve(stopped, working, firing, timer)) return { stopped, working, glyph: '' };
    const screen = this.readScreen();
    const glyph = getCli(this.mode)?.capabilities.workDetect?.promptGlyph ?? '';
    return { stopped: blocked(), working, screen: screen ?? undefined, glyph };
  }

  private _captureCapacityPane(): () => boolean {
    const pane = this._muxSession;
    if (!pane) return () => false;
    const { pid, muxName } = pane;
    const current = this.captureRuntimePublicationCurrent();
    return () => pane.pid === pid && pane.muxName === muxName && current();
  }

  private _checkCapacityRetry(timer?: number, current?: () => boolean): void {
    const retry = this.#capacityRetry;
    if (!retry) return;
    const admitted = current ?? this._captureCapacityPane();
    const schedule = retry.check(this._capacityObservation(retry, admitted, false, timer), timer);
    if (!schedule) return;
    const { deadline, attempt, line } = schedule;
    if (!deadline) {
      console.log(`[Session ${this.id.slice(0, 8)}] model still at capacity after ${attempt} retries; leaving the session for a person`);
      this.emit('capacityRetry', { kind: 'gave-up', attempts: attempt, line });
      return;
    }
    const { id, delayMs } = deadline;
    deadline.listen(() => void this._fireCapacityRetry(id, admitted));
    console.log(`[Session] Model at capacity. Retry ${attempt}/${retry.limit()} in ${Math.round(delayMs / 1000)}s`);
    this.emit('capacityRetry', { kind: 'scheduled', attempt, delayMs, line });
  }

  private async _fireCapacityRetry(timer: number, admitted: () => boolean): Promise<void> {
    const retry = this.#capacityRetry;
    if (!retry) return;
    const next = retry.fire(this._capacityObservation(retry, admitted, true, timer), timer);
    if (!next) return;
    const { id, attempt, prompt } = next;
    const sent = await this._sendCapacityRetry(prompt, admitted, () => retry.attemptCurrent(id)).catch(() => false);
    const result = retry.finishAttempt(id, sent);
    if (!result || !admitted()) return;
    console.log(`[Session] Capacity retry ${attempt}/${retry.limit()}: ${sent ? 'sent' : 'not sent'}`);
    if (result.retried) this.emit('capacityRetry', { kind: 'retried', attempt });
    if (result.recheck) this._checkCapacityRetry(undefined, admitted);
  }

  private async _sendCapacityRetry(prompt: string, admitted: () => boolean, writeGate: () => boolean): Promise<boolean> {
    if (!admitted() || !writeGate()) return false;
    const write = this.terminalState.beginCapacityComposerWrite();
    if (!write) return false;
    let sent = false;
    let unsent = false;
    try {
      sent = await this.writeViaMux(`${prompt}\r`, {
        admitted, requireEmptyComposer: true, capacityRetry: true, writeGate,
        onTypedUnsent: () => { unsent = true; },
      });
      return sent;
    } finally {
      this.terminalState.finishCapacityComposerWrite(write, sent, unsent);
      if (unsent) console.log('[Session] Capacity retry left unsent for review');
    }
  }

  private _boxedRecoveryHeld(): boolean {
    return Boolean(this._docker?.continuation && nativeOffice().officeBoxedRecoveryPending(resolve(getDataDir()), this.id));
  }

  /** Durable holds follow the session across a new viewer or an Office restart. */
  private _inputHeldForRecovery(): boolean {
    return this.terminalState.inputRecoveryHeld || !this._existingProviderObservationAdmitted() ||
      ownerStopPending(this.id) || this._boxedRecoveryHeld();
  }

  /**
   * No new agent process may start in this pane while an unsettled owner stop could still signal it (owner-stop-journal).
   * Called immediately before each process creation, after any await, and also handed to the mux as `admitted`, so the
   * last check is at the tmux command itself. Attaching a viewer to a live pane is not a new process.
   */
  private _refuseNewProviderWhileRecoveryHeld(): void {
    this._assertProviderEffectAdmission();
    if (ownerStopPending(this.id)) throw new Error(OWNER_STOP_HELD);
  }

  /**
   * Take this pane's input before an owner recovery asks the laptop to stop the agent, so the stop cannot kill work
   * submitted after the owner's check. Refused (undefined) while any write is still being typed; every later write, raw
   * write and deferred verifier Enter is refused until the returned release runs. No await from the caller's checks to here.
   */
  holdInputForRecovery(): (() => void) | undefined {
    // A start, restart or attach in progress may be about to create a process: a stop must not race it.
    if (ownerStopPending(this.id) || this._boxedRecoveryHeld()) return undefined;
    const hold = this.terminalState.holdComposerForRecovery();
    if (!hold) return undefined;
    return this._holdCapacityRetry(hold);
  }

  /** The caller may exclude its original write and its retry Enter from the idle check. */
  private _idleForWake(write: NativeMuxWrite | undefined, composer: boolean, screen?: string | null,
    retry?: NativeMuxWrite): boolean {
    return this._wakeRefusal(write, composer, screen, retry) === undefined;
  }

  /**
   * Why an idle-only write may not go in now, or undefined when it may. `busy`: a turn runs, or input is held, stopped or
   * being written. `composer_text`: the pane is between turns but its composer holds text, or a line the office typed has not
   * shown there yet. The turn is read off the screen too, not only from the output stream, which marks a turn the goal loop
   * started only seconds after it began (2026-12-19: office lines typed into Claude mid-turn stayed unsent).
   */
  private _wakeRefusal(write: NativeMuxWrite | undefined, composer: boolean, screen?: string | null,
    retry?: NativeMuxWrite): 'busy' | 'composer_text' | undefined {
    if (this.terminalState.composerWakeBlocked(this.isWorking, !!(this._workerBacked && this.paneExit), write, retry)) return 'busy';
    const glyph = getCli(this.mode)?.capabilities.workDetect?.promptGlyph ?? '';
    if (!composerGlyphVerified(glyph) || !this._mux || !this._muxSession) return composer ? 'busy' : undefined;
    const pane = screen !== undefined ? screen : this._mux.capturePaneText?.(this._muxSession.muxName, undefined, { escapes: true });
    return this.terminalState.officeComposerWakeRefusal(glyph, composer, Date.now(), pane ?? undefined) ?? undefined;
  }

  /**
   * A line was submitted a moment ago, or a submit check is still deciding about one: the turn it
   * starts may not show yet, so the pane is not idle for another write though it looks it.
   */
  private _submitSettling(): boolean {
    return this.terminalState.submitVerificationArmed || this.terminalState.submissionSettling(performance.now());
  }

  /** Idle and showing an empty composer on a harness whose composer glyph is verified; held input reads as not idle. */
  /**
   * This Claude session's own transcript, for delivery evidence: found only by the conversation id the CLI itself reported
   * (never a guessed or restored one), on this host, and only when exactly one file carries it.
   */
  async claudeTranscript(): Promise<string | undefined> {
    const id = this.claudeSessionId;
    if (getCli(this.mode)?.capabilities.transcript !== 'claude-jsonl' || this._remote || !this.claudeSessionIdIsFirstHand || !id) return undefined;
    return locateClaudeTranscript(id, this._claudeConfigDir());
  }

  /** `screen`: a styled capture of the pane read just before (`readScreenStyledAsync`); otherwise the pane is read now. */
  composerProvablyIdle(screen?: string | null): boolean {
    return !this._inputHeldForRecovery() && !this.viewerInputHeld && !this._submitSettling() && this._idleForWake(undefined, true, screen);
  }

  /** `screen`: as for `composerProvablyIdle`. */
  canAcceptChatInput(screen?: string | null): boolean {
    if (this._inputHeldForRecovery() || this.viewerInputHeld || this.paneLifecycleInFlight || (this._workerBacked && this.paneExit)) return false;
    if (!cliInputProtocol(this.mode).requiresEmptyComposer) return true;
    const glyph = getCli(this.mode)?.capabilities.workDetect?.promptGlyph ?? '';
    return !!this._muxSession && composerIsEmpty(screen !== undefined ? screen : this._mux?.capturePaneText?.(this._muxSession.muxName, undefined, { escapes: true }), glyph);
  }

  async writeViaMux(data: string, options: SessionWriteOptions = {}): Promise<boolean> {
    if (!this.rawInputHasNativeOutcome) return this._writeViaMux(data, options);
    const admitted = this.captureInputAdmission(options.admitted);
    if (!admitted() || options.effectAdmitted?.() === false) return false;
    const receipt = await this.beginPairedMuxInput(data);
    if (typeof receipt === 'string') return false;
    const result = await this.writeViaMuxWithReceipt(data, { ...options, admitted }, receipt, admitted);
    if (result.outcome === 'unconfirmed') throw new TerminalInputUnconfirmedError();
    if (result.paneRefused) throw new TerminalPaneRefusedError();
    if (result.outcome === 'typedUnsent') {
      try { options.onTypedUnsent?.(); } catch { /* the receipt is already settled */ }
    }
    return result.outcome === 'written';
  }

  async writeViaMuxWithReceipt(
    data: string,
    options: SessionWriteOptions,
    receipt: MuxInputTicket,
    current: () => boolean,
  ): Promise<{ outcome: MuxInputEnd; paneRefused: boolean }> {
    let requested: MuxInputEnd = 'refused';
    let typedUnsent = false;
    let paneRefused = false;
    let confirmSubmission: (() => void) | undefined;
    try {
      const delivered = current() && await this._writeViaMux(data, {
        ...options,
        onTypedUnsent: () => { typedUnsent = true; },
      }, { receipt, onWritten: (notify) => { confirmSubmission = notify; } });
      requested = typedUnsent ? 'typedUnsent' : delivered ? 'written' : 'refused';
    } catch (cause) {
      paneRefused = cause instanceof TerminalPaneRefusedError;
      if (!paneRefused) requested = 'unconfirmed';
    }
    const settled = await receipt.finish(requested === 'refused' || current() ? requested : 'unconfirmed');
    const outcome = settled === 'refused' || current() ? settled : 'unconfirmed';
    if (outcome === 'written') {
      try { confirmSubmission?.(); } catch { /* bookkeeping cannot change the original effect */ }
    }
    return { outcome, paneRefused: outcome === 'refused' && paneRefused };
  }

  private async _writeViaMux(
    data: string,
    options: SessionWriteOptions,
    paired?: { receipt: MuxInputTicket; onWritten: (notify: () => void) => void },
  ): Promise<boolean> {
    const receipt = paired?.receipt;
    const admitted = this.captureInputAdmission(options.admitted);
    const beforeEffect = options.effectAdmitted;
    const effectAdmitted = beforeEffect ? () => admitted() && beforeEffect() && admitted() : admitted;
    if (!effectAdmitted()) return false;
    // An agent's input is refused here, at the write, not only by the route's earlier look: a plan move can take the composer
    // during any await before it. From here to the first key there is no await.
    if (options.agentInput && this.composerHeldByMove) {
      options.onMoveHeld?.();
      return false;
    }
    const decisionFree = () => {
      if (!options.agentInput || !this.refusesAgentDecisionInput(data)) return true;
      options.onDecisionHeld?.();
      return false;
    };
    if (!decisionFree()) return false;
    const protocol = cliInputProtocol(this.mode);
    const fromEmptyComposer = protocol.requiresEmptyComposer && this.canAcceptChatInput();
    if (options.requireEmptyComposer && protocol.requiresEmptyComposer && !fromEmptyComposer) {
      if (options.requireIdle) options.onIdleRefused?.(this._wakeRefusal(undefined, true) ?? 'busy');
      return false;
    }
    // Idle-only is decided here, at the write, not by the route's earlier look: a turn can start during any await before it.
    // The idle check and the native write claim are synchronous, so two wakes cannot both pass.
    // Not right after an Enter either, whoever pressed it: the turn it started may not show yet.
    if (options.requireIdle) {
      const refusal = !this._mux || !this._muxSession || this._submitSettling() ? 'busy' : this._wakeRefusal(undefined, true);
      if (refusal) {
        options.onIdleRefused?.(refusal);
        return false;
      }
    }
    // A capacity retry's text in flight or left unsent owns the composer until it reads empty again.
    if (this.terminalState.capacityComposerHeld && !options.capacityRetry) {
      const glyph = getCli(this.mode)?.capabilities.workDetect?.promptGlyph ?? '';
      const screen = glyph && this._muxSession && this.terminalState.capacityComposerNeedsScreen
        ? this._mux?.capturePaneText?.(this._muxSession.muxName, undefined, { escapes: true }) : undefined;
      if (!this.terminalState.reconcileCapacityComposer(glyph, screen ?? undefined) && (options.requireEmptyComposer || options.requireIdle)) {
        if (options.requireIdle) options.onIdleRefused?.('composer_text');
        return false;
      }
    }
    // An agent's or the chat's text in an OpenCode pane: no ASCII "!" (it would flip the composer into shell mode).
    const guard = options.opencodeGuard;
    const opencode = !!guard && protocol.shellKeyGuard;
    if (opencode) data = guardShellKey(data, { keepLeading: guard === 'person' });
    this._recheckPaneDialogSoon();
    if (this._mux && this._muxSession) {
      let guardWithheldEnter = false;
      const muxOptions = { admitted: effectAdmitted, ...(beforeEffect ? { settled: admitted } : {}), ...(receipt ? {
        muxReceipt: receipt,
        onTypedUnsent: () => { guardWithheldEnter = true; },
      } : {}),
        ...(opencode ? { opencode: guard === 'person' ? 'person' as const : true } : {}),
        ...(options.requireEmptyComposer || options.requireIdle ? { requireEmptyComposer: true } : {}),
        };
      const write = this.terminalState.beginMuxWrite();
      // An exclusive gate allows only its original write and an Enter issued by its own verifier.
      const exclusive = !!options.requireIdle || !!options.writeGate;
      // An agent's ordinary send is gated on the move hold alone (other writes in flight do not refuse it), and its keys only in
      // the one shape the gate follows key by key: text + Enter, OpenCode included (tmux refuses any other shape under a gate).
      // Any other shape is a single write checked at the top; its later Enter, if any, still answers to the hold below.
      let heldByMove = false;
      const moveFree = () => {
        if (!this.composerHeldByMove) return true;
        heldByMove = true;
        return false;
      };
      const agentKeys = !!options.agentInput && !!data.replace(/[\r\n]/g, '').trimEnd() && data.includes('\r');
      const gate = exclusive || agentKeys
        ? (retry?: NativeMuxWrite) => (options.requireIdle ? this._idleForWake(write, false, undefined, retry) :
          !exclusive || !this.terminalState.hasOtherMuxWrites(write, retry)) &&
          (options.writeGate ? options.writeGate() : true) && (options.agentInput ? moveFree() && decisionFree() : true)
        : undefined;
      if (options.requireIdle) (muxOptions as { stillIdle?: () => boolean }).stillIdle = gate;
      try {
        const send = () => this._mux!.sendInput(this.id, data, Object.keys(muxOptions).length ? muxOptions : undefined);
        let sent: boolean;
        let unsent = false;
        if (gate) {
          const outcome = await withWriteGate(gate, send);
          // Typed but Enter withheld (before the first Enter, or at the retry): not sent, so no verifier is armed for it.
          unsent = outcome.typedUnsent || guardWithheldEnter;
          sent = outcome.result && !unsent;
          if (unsent && options.requireIdle) this._noteOfficeText(data, outcome.typedSeen === true);
          if (unsent) options.onTypedUnsent?.();
        } else {
          sent = await send();
          unsent = guardWithheldEnter;
          if (unsent) options.onTypedUnsent?.();
        }
        if (sent && !admitted()) {try {options.onOutcome?.('unverified');} catch { /* bookkeeping only */ } throw new TerminalInputUnconfirmedError();}
        if (sent) {
          const confirm = () => {
            this._emitSubmittedPrompt(this._trackSubmit(data, options));
            const onOutcome = options.requireIdle ? this._officeOutcome(data, options.onOutcome) : options.onOutcome;
            this._verifySubmitted(data, onOutcome, fromEmptyComposer, gate ?? (options.agentInput ? moveFree : undefined),
              admitted, receipt);
          };
          if (paired) paired.onWritten(confirm);
          else confirm();
        } else if (heldByMove && !unsent) {
          // The gate closed before the text: nothing was typed.
          options.onMoveHeld?.();
        }
        return sent;
      } catch (cause) {
        if (cause instanceof TerminalInputUnconfirmedError && !receipt) throw this.holdUnconfirmedInput(cause);
        throw cause;
      } finally { this.terminalState.finishMuxWrite(write); }
    }
    // Fallback to PTY write
    if (this.ptyProcess && !receipt) {
      if (!effectAdmitted()) return false;
      try {this.ptyProcess.write(data);} catch (cause) {throw this.holdUnconfirmedInput(cause);}
      if (!admitted()) throw this.holdUnconfirmedInput();
      this._emitSubmittedPrompt(this._trackSubmit(data, options));
      // No pane to read: nothing can say the prompt left the composer.
      options.onOutcome?.('unverified');
      return true;
    }
    return false;
  }

  /**
   * Take up a line this office typed earlier that is still sitting unsent in the composer. A write that owns the composer
   * (an agent wake) leaves its text typed and unsent whenever the Enter could not be justified at that moment: the pane could
   * not be read right after the text (a laptop the office had just lost its connection to), the write's gate closed while the
   * text settled, or the CLI ignored every Enter of the retry schedule. Nothing pressed Enter for it later, and the composer
   * was never empty again, so every later wake was refused for good.
   *
   * Nothing is typed or cleared here. When the pane is idle in every other respect and its WHOLE composer is exactly `text`,
   * the composer check (session-submit-verifier.ts) is armed for that text again: it presses Enter only while the complete
   * composer still is that text and this pane is still idle, and reports how it ended. One character more or less in the
   * composer, a turn in progress, held input, another write or check in flight, or a harness whose composer cannot be read:
   * false, and nothing was done.
   */
  resubmitStranded(text: string, onOutcome?: SessionWriteOptions['onOutcome']): boolean {
    const admitted = this.captureInputAdmission();
    const mux = this._mux, subject = this._muxSession;
    const glyph = getCli(this.mode)?.capabilities.workDetect?.promptGlyph ?? '';
    if (!admitted() || !text.trim() || !mux?.capturePaneText || !subject || !composerGlyphVerified(glyph)) return false;
    if (this._inputHeldForRecovery() || this.terminalState.officeComposerResubmitBlocked) return false;
    const idle = (retry?: NativeMuxWrite): boolean => !this._inputHeldForRecovery() && this._idleForWake(retry, false);
    if (!idle()) return false;
    const screen = mux.capturePaneText(subject.muxName, undefined, { escapes: true });
    if (screen == null || !admitted()) return false;
    const own = this.terminalState.officeComposerStrandedTarget(text, screen, glyph);
    if (own == null) return false;
    this._verifySubmitted(`${own}\r`, this._officeOutcome(own, onOutcome), false, idle, admitted);
    return true;
  }

  /** Record a line the office typed and could not see sent, and look for it again later. */
  private _noteOfficeText(text: string, seen: boolean): void {
    this._watchOfficeSweep(this.terminalState.noteOfficeComposerText(text, seen, Date.now()));
  }

  private _watchOfficeSweep(deadline: NativePaneDeadline | null | undefined): void {
    if (!deadline) return;
    const { id } = deadline;
    deadline.listen(() => this._sweepOfficeText(id));
  }

  /** Check for a stranded Office line using the ordinary input and idle gates. */
  private _sweepOfficeText(id: number): void {
    const visit = this.terminalState.beginOfficeComposerSweep(id, Date.now());
    if (!visit) return;
    let attempted = false;
    try {
      if (visit.candidate != null) {
        attempted = this.resubmitStranded(visit.candidate);
      }
    } catch (error) {
      console.debug('[terminal] Could not check pending Office text:', error);
    } finally {
      this._watchOfficeSweep(this.terminalState.finishOfficeComposerSweep(id, attempted, Date.now()));
    }
  }

  /** How an idle-only write of the office's ended: a line not seen sent stays recorded as office text in the composer. */
  private _officeOutcome(data: string, onOutcome?: SessionWriteOptions['onOutcome']): SessionWriteOptions['onOutcome'] {
    return (outcome) => {
      this._watchOfficeSweep(this.terminalState.noteOfficeComposerOutcome(data, outcome === 'submitted', Date.now()));
      onOutcome?.(outcome);
    };
  }

  /**
   * Arm the composer check for a prompt that went out some other way than
   * `writeViaMux`, e.g. cron's paste mode, which writes the body raw and its Enter
   * separately. `text` is what the composer line starts with while the prompt is still
   * unsent; the check re-presses Enter only while that holds.
   */
  verifySubmitted(text: string, onOutcome?: SessionWriteOptions['onOutcome'], admitted?: () => boolean): void {
    this._verifySubmitted(`${text}\r`, onOutcome, false, undefined, admitted);
  }

  private _cancelSubmitVerification(): void {
    const original = this._submitVerifier;
    this._submitVerifier = null;
    this.terminalState.discardSubmitVerification();
    original?.cancel();
  }

  /**
   * Arm the composer check for a write that carried Enter (session-submit-verifier.ts):
   * Claude Code 2.1.277+ ignores Enter for the first 30-50 s after the composer paints,
   * so the pair `sendInput` just sent can leave the text stranded. Only a mux session
   * can read its pane, only text can be stranded, and the glyph is the CLI's own.
   */
  private _verifySubmitted(data: string, onOutcome?: SessionWriteOptions['onOutcome'], fromEmptyComposer = false,
    gate?: (retry?: NativeMuxWrite) => boolean, admitted?: () => boolean, receipt?: MuxInputTicket): void {
    const original = this.captureInputAdmission(admitted);
    const unverified = (): void => {try {onOutcome?.('unverified');} catch { /* bookkeeping cannot stop verification */ }};
    const mux = this._mux, subject = this._muxSession, mode = this.mode;
    const protocol = cliInputProtocol(mode);
    if (!original() || !data.includes('\r') || !mux?.capturePaneText || !subject) return unverified();
    const text = data.replace(/[\r\n]/g, '').trimEnd();
    if (!text) return unverified();
    const name = subject.muxName;
    const terminal = this.terminalState;
    const verification = terminal.reserveSubmitVerification();
    if (!verification) return unverified();
    const current = (): boolean => {
      try {
        return terminal.submitVerificationCurrent(verification) && original() && terminal.submitVerificationCurrent(verification);
      } catch {
        return false;
      }
    };
    const settle = (outcome: SubmitOutcome): void => {
      const confirmed = current();
      const finished = terminal.finishSubmitVerification(verification);
      if (finished) this._submitVerifier = null;
      try {onOutcome?.(confirmed && finished ? outcome : 'unverified');} catch { /* bookkeeping only */ }
    };
    const verifier = new SubmitVerifier({
      admitted: current,
      capture: () => mux.capturePaneText?.(name, undefined, {escapes: true}),
      sendEnter: async () => {
        if (!current() || (gate && !gate())) {verifier.cancel(); return false;}
        const enter = this.terminalState.beginMuxWrite();
        const effect = () => current() && (!gate || gate(enter)) && current();
        try {
          const shellKeyGuard = protocol.shellKeyGuard;
          // The gate (idle, exclusive, move-free) and this check being the current one decide whether the Enter may be
          // pressed. They are not what the key is held to once it is out: the turn a taken Enter starts ends "idle",
          // and a newer write arms its own check. Read after the key, either called a delivered Enter an input of
          // unknown outcome, and that hold is never lifted. Once the key is out, only the subject it went to counts.
          if (receipt || this.rawInputHasNativeOutcome) {
            const retry = receipt ? await receipt.retry() : await this.beginPairedMuxInput('\r');
            if (retry === 'refused') {verifier.cancel(); return false;}
            if (retry === 'held') return false;
            if (receipt) receipt = retry;
            return await this._sendVerifiedEnter(mux, retry, original, effect, () => {
              const screen = mux.capturePaneText?.(name, undefined, { escapes: true });
              const glyph = getCli(mode)?.capabilities.workDetect?.promptGlyph ?? '';
              return screen != null && promptStillInComposer(screen, text, glyph, fromEmptyComposer) === true;
            }, shellKeyGuard, !!gate, () => verifier.cancel());
          }
          const send = () => mux.sendInput(this.id, '\r', {admitted: effect, settled: original, ...(shellKeyGuard ? {opencode: true} : {})});
          const sent = gate && shellKeyGuard ? (await withWriteGate(effect, send)).result : await send();
          // A closed gate alone leaves the schedule running: the next look finds the composer empty (sent), or finds the
          // text and stops at the gate above without pressing anything.
          if (!current()) verifier.cancel();
          return sent;
        } catch (cause) {
          if (cause instanceof TerminalInputUnconfirmedError) {this.holdUnconfirmedInput(cause); verifier.cancel();}
          throw cause;
        } finally {this.terminalState.finishMuxWrite(enter);}
      },
      // Only the original provider's declared composer can confirm this write.
      // Unknown/no-glyph sessions remain unverified and never receive a blind Enter.
      glyph: () => getCli(mode)?.capabilities.workDetect?.promptGlyph ?? '',
      log: message => console.log(`[Session ${this.id.slice(0, 8)}] ${message}`),
    });
    const previous = this._submitVerifier;
    this._submitVerifier = verifier;
    previous?.cancel();
    // A cancellation callback can synchronously arm a newer prompt. Never steal
    // its verifier or bind predecessor data to that later arm.
    if (!current() || !terminal.armSubmitVerification(verification)) return settle('unverified');
    verifier.arm(text, settle, fromEmptyComposer);
  }

  private async _sendVerifiedEnter(
    mux: TerminalMultiplexer,
    retry: MuxInputTicket,
    original: () => boolean,
    admitted: () => boolean,
    sameComposer: () => boolean,
    shellKeyGuard: boolean,
    gated: boolean,
    cancel: () => void,
  ): Promise<boolean> {
    let outcome: MuxInputEnd = 'refused';
    try {
      const stillAdmitted = () => admitted() && sameComposer() && admitted();
      if (stillAdmitted()) {
        const send = () => mux.sendInput(this.id, '\r', {
          admitted: stillAdmitted,
          settled: original,
          muxReceipt: retry,
          ...(shellKeyGuard ? { opencode: true } : {}),
        });
        const sent = gated && shellKeyGuard ? (await withWriteGate(stillAdmitted, send)).result : await send();
        outcome = sent && original() ? 'written' : 'refused';
      }
    } catch (error) {
      if (!(error instanceof TerminalPaneRefusedError)) outcome = 'unconfirmed';
    }
    const result = await retry.finish(outcome);
    if (result === 'unconfirmed') cancel();
    return result === 'written';
  }

  /** The conversation any CLI's own config resumes (resume-guard.ts), so start() keeps the same thread alias the constructor set. */
  private _resumeAliasFromConfigs(): string | undefined {
    return resumeAlias({
      openCodeConfig: this._openCodeConfig,
      geminiConfig: this._geminiConfig,
      antigravityConfig: this._antigravityConfig,
      piConfig: this._piConfig,
      grokConfig: this._grokConfig,
      deepSeekConfig: this._deepSeekConfig,
    } as Parameters<typeof resumeAlias>[0]);
  }

  /** Report the geometry confirmed at attach or resize while the PTY is live. */
  get ptyGeometry(): { cols: number; rows: number } | null {
    if (this.ptyProcess instanceof FrontAttachment) return this.ptyProcess.geometry;
    return this.ptyProcess ? this.terminalState.ptySize : null;
  }

  claimDesktopSizing(connection: string): void {
    if (this.ptyProcess instanceof FrontAttachment) {
      this.ptyProcess.desktopConnection(connection, true);
      return;
    }
    this.terminalState.desktopSizingConnected(connection, Date.now());
  }

  releaseDesktopSizing(connection: string): void {
    if (this.ptyProcess instanceof FrontAttachment) {
      try { this.ptyProcess.desktopConnection(connection, false); }
      catch { /* The front also releases sizing when it unregisters the socket. */ }
      return;
    }
    this.terminalState.desktopSizingDisconnected(connection);
  }

  noteDesktopActivity(): void {
    if (this.ptyProcess instanceof FrontAttachment) {
      this.ptyProcess.desktopActivity();
      return;
    }
    const size = this.terminalState.desktopSizingActivity(Date.now());
    if (size) this.resize(size.cols, size.rows, { viewportType: 'desktop' });
  }

  resize(cols: number, rows: number, options: { viewportType?: ResizeViewportType; force?: boolean } = {}): void {
    const pty = this.ptyProcess;
    if (pty instanceof FrontAttachment) {
      pty.resize(cols, rows, options.viewportType, options.force);
      return;
    }
    if (!this.terminalState.shouldResize({
      requested: { cols, rows },
      attached: pty !== null,
      viewport: options.viewportType,
      force: options.force ?? false,
      now: Date.now(),
    }) || !pty) return;
    const master: unknown = Reflect.get(pty, 'fd');
    if (process.platform === 'linux' && typeof master === 'number') {
      this.terminalState.resizeConsolePty(master, pty.pid, cols, rows);
      return;
    }
    pty.resize(cols, rows);
    this.terminalState.recordPtySize(cols, rows);
  }

  /** Submit a queued task and report any later failure through the session events. */
  async sendInput(input: string): Promise<void> {
    this._status = 'busy';
    this._markActivity(true);
    this.runPrompt(input).catch((err) => {
      const errorMsg = getErrorMessage(err);
      // Clean up task state so the task queue doesn't get stuck
      const taskId = this.terminalState.finishTask();
      if (taskId) {
        this._markActivity(true);
        this.emit('taskError', taskId, errorMsg);
      }
      this.emit('error', errorMsg);
    });
  }

  /** Stop native task and Bash tool publication. */
  private cleanupTrackerListeners(): void {
    this.#bashTools.stop();
    this._sessionOutput.stopBackgroundTasks();
  }

  #spawnConsolePty(spawn: () => pty.IPty): pty.IPty {
    const client = spawnPtyWithHelperRepair(spawn);
    const child = nativeOffice().officeCaptureConsolePty(client.pid);
    if (child) this.#consolePtys.set(client, child);
    return client;
  }

  async #prepareDirectPtyStart(
    dispatch: HookProviderDispatch, binary: string, args: string[], environment: string,
  ): Promise<PreparedDirectPty> {
    const vacancy = this.terminalState.directPtyVacancy();
    const { _mux: mux, _muxSession: pane } = this;
    const requireVacant = () => {
      if (this.ptyProcess) throw new Error('Session already has a running process');
      if (this._mux !== mux || this._muxSession !== pane || !vacancy || !this.terminalState.directPtyVacancyCurrent(vacancy))
        throw new Error('The original terminal changed before direct launch');
    };
    requireVacant();
    const execution = directPtyExecution(dispatch.publication!, binary, args, environment, dispatch.envOverrides);
    await dispatch.publication!.prepare(this, execution);
    return { dispatch, execution, requireVacant };
  }

  #spawnProviderPty({ dispatch, execution, requireVacant }: PreparedDirectPty,
    requireCurrent?: () => void, stripFormFeed = false): pty.IPty | DirectConsolePty {
    const publication = dispatch.publication!;
    const check = () => {
      requireCurrent?.();
      this._refuseNewProviderWhileRecoveryHeld();
      requireVacant();
    };
    const reserve = () => {
      check();
      const permit = publication.reserveDirectPty(this, execution);
      dispatch.onDispatch();
      // Dispatch notifies listeners synchronously before the PTY consumes the permit.
      check();
      return permit;
    };
    const client = process.platform === 'linux'
      ? spawnDirectPty(publication, execution, reserve(), stripFormFeed)
      : this.#spawnConsolePty(() => {
        publication.consumeConsoleDirectPty(execution, reserve());
        const { command, cwd, environment } = JSON.parse(execution) as ProviderLaunchExecution;
        const [binary, args] = JSON.parse(command) as [string, string[]];
        return pty.spawn(binary, args, {
          name: 'xterm-256color', cols: 120, rows: 40, cwd, env: environment,
        });
      });
    this.terminalState.recordPtySize(120, 40);
    return client;
  }

  #subscribePty(
    client: SessionClient,
    kind: NativeTerminalClientKind,
    afterOutput: ((data: string, current: () => boolean) => void) | undefined,
    onExit: (code: number, breakerCount?: number | null) => void
  ): void {
    const key = this.terminalState.clientSlot;
    if (!key || this.#clients.get(key) !== client) throw new MuxMutationRefusedError('changed');
    const claim = this.terminalState.bindClient(kind, key,
      client instanceof DirectConsolePty ? client.stopAuthority : undefined);
    const current = () => this.terminalState.clientOutputCurrent(claim);
    const draining = () => this.terminalState.clientExitCurrent(claim);
    const publish = (data: string, live: () => boolean, display?: AttachmentDisplay) => {
      if (!data && !display) return;
      this._handleTerminalOutput(data, display, live);
      if (afterOutput && data && live()) afterOutput(data, live);
    };
    // The native direct and front readers already filter focus controls.
    // Leave their output untouched to avoid copying large frames through the addon.
    const output = client instanceof DirectConsolePty || client instanceof FrontAttachment
      ? (data: string, display?: AttachmentDisplay) => { if (current()) publish(data, current, display); }
      : (raw: string) => {
          const data = this.terminalState.platformOutput(claim, raw);
          if (data) publish(data, current);
        };
    const exit = ({ exitCode }: { exitCode: number }) => {
      const drain = this.terminalState.beginClientExit(claim);
      if (!drain) return;
      try {
        if (drain.tail) publish(drain.tail, draining);
      } finally {
        const exit = this.terminalState.finishClientExit(claim,
          !!this._docker?.continuation, !!this._muxSession, exitCode, performance.now());
        if (exit) {
          this._endClaudeStartup();
          onExit(exitCode, exit.breakerCount);
        }
      }
    };
    if (client instanceof DirectConsolePty) {
      client.observe(output, exit);
    } else {
      client.onData(output);
      const child = client instanceof FrontAttachment ? undefined : this.#consolePtys.get(client);
      client.onExit(child ? (event) => {
        exit(event);
        child.observeExit();
      } : exit);
    }
  }

  #stopAuthority(client: SessionClient | null): NativeConsolePty | undefined {
    if (client instanceof DirectConsolePty) return client.stopAuthority;
    if (client && !(client instanceof FrontAttachment)) return this.#consolePtys.get(client);
    return undefined;
  }

  /** Capture original local transport before an asynchronous candidate cleanup starts. */
  captureCleanupStop(stillCurrent: () => boolean): {require: () => void; stop: () => Promise<void>} {
    const selection = nativeOffice().officeSelectCandidateStop(this.terminalState);
    const mux = this._mux, pty = this.ptyProcess, slot = this._muxSession;
    const record = mux?.getSession(this.id);
    const directPty = this.#stopAuthority(pty);
    const paneCurrent = record && mux ? captureMuxPaneIdentity(mux, this.id, record) : () => !mux?.getSession(this.id);
    const plan = selection.admit(this.terminalState, {
      admitted: this._providerEffectsAdmitted(),
      client: !pty ? 'absent' : pty instanceof FrontAttachment ? 'viewer'
        : directPty?.current() ? 'verified-console' : 'unverified',
      multiplexed: !!mux,
      hasSlot: slot !== null,
      pane: record && {
        sessionId: record.sessionId, owner: record.owner, sameRecord: record === slot, guarded: !!mux?.killSessionIfCurrent,
        remote: !!record.remote, docker: !!record.docker, discovered: !!record.discovered,
      },
    });
    const original = () => stillCurrent() && paneCurrent() && this._mux === mux && this._muxSession === slot
      && plan.current(this.terminalState);
    if (!original() || this.ptyProcess !== pty) throw new Error('Candidate cleanup required: original session changed');
    const require = () => {
      if (!this._providerEffectsAdmitted() || (directPty && !directPty.current()) || !original() || this.ptyProcess !== pty)
        throw new Error('Candidate cleanup required: original provider generation or transport changed');
    };
    return {require, stop: () => {
      require();
      return this.stop(true, { plan, mux, slot, pty, admitted: stillCurrent, expected: {transportCurrent: original, record} });
    }};
  }

  private captureStopTransport(killMux: boolean, admitted?: () => boolean): SessionStopOptions {
    const mux = this._mux;
    const slot = this._muxSession;
    const pty = this.ptyProcess;
    const plan = new (nativeOffice().OfficeSessionStop)(this.terminalState, killMux, !!mux);
    const endMux = killMux && mux ? this.captureMuxStop(mux, slot) : undefined;
    return { plan, mux, slot, pty, endMux, admitted };
  }

  /** Select both the native registration and the concrete transport before
   * any previous deletion or layout operation can delay this one. */
  captureDeletion(records: NativeLiveSessions, intent: DeletionIntent): (admitted: boolean) => CapturedDeletion | undefined {
    const mux = this._mux, slot = this._muxSession, pty = this.ptyProcess;
    const selection = typeof intent === 'string'
      ? records.selectDeletion(this.terminalState, intent, !!mux)
      : records.bindDeletion(intent, this.terminalState, !!mux);
    if (!selection) return () => undefined;
    const endMux = selection.killing && mux ? this.captureMuxStop(mux, slot) : undefined;
    const original = () => (!endMux || endMux.current()) && this._mux === mux && this._muxSession === slot
      && (this.ptyProcess === pty || this.ptyProcess === null);
    return (admitted: boolean) => {
      const claimed = records.claimDeletion(selection.selected, this.terminalState, admitted && original());
      if (!claimed) return;
      const { cleanup, killing, reason, stop: plan } = claimed;
      const reserved = () => records.cleanupCurrent(cleanup);
      const transport: DeletionTransport = {
        require: () => {
          if (!original() || !reserved() || !plan.current(this.terminalState))
            throw new Error('Session cleanup required: original session changed');
        },
        stop: current => this.stop(killing, { plan, mux, slot, pty, endMux, admitted: () => current() && reserved() }),
      };
      return { cleanup, killing, reason, transport };
    };
  }

  /** Bind cleanup to the current transports before the caller awaits other work. */
  captureStop(killMux: boolean, admitted: () => boolean): () => Promise<void> {
    const transport = this.captureStopTransport(killMux, admitted);
    return () => this.stop(killMux, transport);
  }

  /** Stop the local session. During Office shutdown, preserve the tmux session for reattachment. */
  async stop(killMux = true, captured?: SessionStopOptions): Promise<void> {
    const { plan, admitted, mux, slot, pty, endMux, expected } = captured ?? this.captureStopTransport(killMux);
    const { failure } = plan;
    const originalPty = this.ptyProcess;
    const current = () => (!admitted || admitted()) && this._mux === mux && this._muxSession === slot
      && (this.ptyProcess === originalPty || this.ptyProcess === null) && plan.current(this.terminalState);
    if (!current()) throw new Error(`${failure}: original session changed`);
    if ((expected && !expected.transportCurrent()) || ((expected || originalPty) && originalPty !== pty))
      throw new Error(`${failure}: original transport changed`);
    if (endMux && (!endMux.current() || !current())) throw new Error(`${failure}: original mux record changed`);
    const child = this.#stopAuthority(originalPty);
    const client = originalPty instanceof FrontAttachment ? 'viewer'
      : originalPty instanceof DirectConsolePty ? 'direct' : originalPty ? 'console' : 'absent';
    plan.beginWithProvider(this.terminalState, this.#hooks, client, client === 'direct' ? child : undefined);
    try {
      await this.stopClaimed(plan, originalPty, child, current, endMux, expected);
    } finally {
      plan.finish(this.terminalState);
    }
  }

  private captureMuxStop(mux: TerminalMultiplexer, slot: MuxSession | null): SelectedMuxEnd {
    const original = mux.getSession(this.id);
    if (this._mux !== mux || this._muxSession !== slot ||
        (original && (original !== slot || original.sessionId !== this.id || original.owner !== this.owner)))
      throw new Error('Session stop required: original mux record changed');
    if (!original) return { current: () => !mux.getSession(this.id), end: null };
    if (!mux.captureSessionEnd) throw new Error('Session stop required: original mux stop authority is unavailable');
    return mux.captureSessionEnd(this.id, original);
  }

  private async stopClaimed(
    plan: NativeSessionStop, originalPty: SessionClient | null, directPty: NativeConsolePty | undefined, current: () => boolean,
    endMux: SelectedMuxEnd | undefined, expected: CandidateStop | undefined
  ): Promise<void> {
    const { failure } = plan;
    const assertTransport = () => {
      if (!current()) throw new Error(`${failure}: original session changed`);
      // The slot can clear only on confirmation from the captured transport.
      const originalExited = expected && this.ptyProcess === null &&
        (originalPty instanceof FrontAttachment ? originalPty.exitConfirmed : directPty?.exitConfirmed());
      if (expected && (!expected.transportCurrent() || (this.ptyProcess !== originalPty && !originalExited)))
        throw new Error('Candidate cleanup required: original transport changed');
    };
    this._noticeWorkspaceHookFence();
    assertTransport();
    // A pane that is gone is watching nothing. Nothing probes a stopped session, so
    // without this the last chip it drew would ride along on its row forever.
    this._paneActivity.clearWatching();

    this._clearAllTimers();

    // Drop desktop sizing claims defensively. Sockets normally release their
    // own claim on close, but a hung client's close event can lag the session
    // teardown by up to a ping cycle — don't let a stale claim suppress
    // mobile resizes if this Session object sees any further use.
    if (originalPty instanceof FrontAttachment) {
      try { originalPty.clearDesktop(); }
      catch { /* Closing each socket also releases its native claim. */ }
    } else {
      this.terminalState.clearDesktopSizingClaims();
    }

    // End the original prompt wait even if terminal shutdown later times out.
    this._sessionOutput.cancelPromptRun();

    // Remove event listeners from trackers to prevent memory leaks
    this.cleanupTrackerListeners();

    const clientEffect = plan.takeClient(this.terminalState);
    if (originalPty && clientEffect !== 'none') {
      if (clientEffect === 'end-viewer' && originalPty instanceof FrontAttachment) {
        assertTransport();
        await originalPty.end();
      } else if (clientEffect === 'stop-console' || clientEffect === 'require-console-exit') {
        await this.#stopConsolePty(originalPty, directPty, assertTransport, clientEffect === 'require-console-exit');
      } else if (clientEffect === 'detach-console') {
        // Server shutdown: the process lives on inside tmux.
        console.log('[Session] Detaching from PTY (server shutdown) — mux session preserved');
      } else {
        throw new Error(`${failure}: original transport changed`);
      }

      assertTransport();
    }
    const muxEffect = plan.settleClient(this.terminalState);
    if (originalPty && clientEffect !== 'none') this.ptyProcess = null;
    await this.applyMuxStop(plan, muxEffect, current, endMux, expected);
  }

  private async applyMuxStop(
    plan: NativeSessionStop, effect: NativeStopMuxEffect, current: () => boolean,
    endMux: SelectedMuxEnd | undefined, expected: CandidateStop | undefined
  ): Promise<void> {
    const mux = this._mux;
    const { failure } = plan;
    const assertCurrent = () => {
      if (!current()) throw new Error(`${failure}: original session changed`);
    };
    assertCurrent();
    let reply: NativeMuxEndReply = 'not-issued';
    const recordReply = (acknowledged: boolean): NativeMuxEndReply => acknowledged === true ? 'acknowledged' : 'refused';
    if (effect === 'end-candidate') {
      if (!expected?.record || !mux?.killSessionIfCurrent)
        throw new Error(`${failure}: original mux record changed`);
      reply = recordReply(await mux.killSessionIfCurrent(this.id, expected.record, () => current() && expected.transportCurrent()));
    } else if (effect === 'end') {
      if (!endMux || !mux) throw new Error(`${failure}: original mux record changed`);
      if (endMux.end !== null) reply = recordReply(await endMux.end(current));
    }

    let registered = false;
    if (effect !== 'none' && effect !== 'detach') {
      if (!mux) throw new Error(`${failure}: original mux record changed`);
      assertCurrent();
      registered = mux.getSession(this.id) !== undefined;
      assertCurrent();
    }
    plan.settleRegistration(this.terminalState, reply, registered);
    if (reply === 'acknowledged') console.log('[Session] Killed mux session for:', this.id);
    if (effect === 'detach' && this._muxSession) {
      console.log('[Session] Keeping mux session alive:', this._muxSession.muxName);
    }
    if (effect !== 'none') this._muxSession = null;
  }

  async #stopConsolePty(
    client: SessionClient,
    child: NativeConsolePty | undefined,
    assertTransport: () => void,
    requireExit: boolean
  ): Promise<void> {
    assertTransport();
    const admit = () => {
      assertTransport();
      return true;
    };
    const stopped = await child?.stop(admit, requireExit);
    if (stopped) return;
    if (requireExit) throw new Error('Candidate cleanup required: original PTY stop was not verified');
    console.warn(`[Session] PTY pid ${client.pid} is not a verified child of this console; not signalling it`);
  }

  assignTask(taskId: string): void {
    this.terminalState.assignTask(taskId);
    this._terminalBuffer.clear();
    this._textOutput.clear();
    this._sessionOutput.clearPromptMessages();
    this._markActivity(true);
  }

  clearTask(): void {
    this.terminalState.finishTask();
    this._markActivity(true);
  }

  getOutput(): string {
    return this._textOutput.value;
  }

  getError(): string {
    return this.errorBuffer;
  }

  getTerminalBuffer(): string {
    return this._terminalBuffer.value;
  }

  clearBuffers(): void {
    this._terminalBuffer.clear();
    this._textOutput.clear();
    this._sessionOutput.clearPromptMessages();
    this._sessionOutput.clearBackgroundTasks();
  }
}
