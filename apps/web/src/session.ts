import { guardedCallback } from './utils/guarded-callback.js';
import { DockerPlanLocalClient } from './docker-plan-local-client.js';
import { dockerProviderHookPolicy } from './docker-employee-provider-hooks.js';
import type { DockerEmployeeProviderRecipe } from './docker-employee-provider-recipe.js';
import { DockerEmployeeProviderView } from './docker-employee-engine.js';
import { DockerViewerPane } from './docker-viewer-pane.js';
import { dockerPlanSourceRetirementMatches, requireDockerPlanSourceRetirement } from './docker-plan-source-retirement.js';
import { readFileSync } from 'node:fs';
import {DockerEmployeeProviderLaunch} from './docker-employee-provider-launch.js';
import type { DockerEmployeeBinding } from './docker-employee-continuation-data.js';
import { getStore, type StateStore } from './state-store.js';
import { ProviderLaunchPublication, type ProviderLaunchTransport } from './provider-launch-publication.js';
import { captureLaunchProtocolAdmission, completeInitialLaunchAdmission, initialLaunchAdmitted } from './initial-launch-admission.js';
import {EmployeeRecoveryAttempt} from './employee-recovery-attempt.js';
import { legacySubscriptionThreadKey, legacyThreadBinding } from './legacy-thread-binding.js';
import {issueInputAdmission, TerminalInputUnconfirmedError} from './terminal-input-outcome.js';
import {issueSessionProviderLease, type SessionProviderLease} from './session-provider-lease.js';
import {prepareWorkspaceHooks, workspaceHookPolicy, consumeWorkspaceHookPreparation, type WorkspaceHookPreparation, type WorkspaceHookConfiguration} from './workspace-hook-policy.js';
import { prepareWorkspaceSummaryHooks } from './workspace-summary-hooks.js';
import { cliConfigContent } from './cli-config-content.js';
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
 * `setAutoCompact()`, `findTaskDescriptionNear()`, `getTerminalBuffer()`
 *
 * @dependencies session-cli-builder (args/env), session-auto-ops (auto-compact/clear),
 *   ralph-tracker (todo/completion parsing), bash-tool-parser (tool invocation tracking),
 *   task-tracker (background tasks), mux-interface (tmux abstraction)
 * @consumedby session-manager, web/server, respawn-controller
 * @emits session:terminal, session:idle, session:working, session:completion, session:promptSubmitted, session:exit
 *
 * @module session
 */

import { guardShellKey } from './opencode-input.js';
import { captureCliInputProtocol, cliInputProtocol } from './cli-input-protocol.js';
import { EventEmitter } from 'node:events';
import { basename } from 'node:path';
import { isDeepStrictEqual } from 'node:util';
import { execSync, execFileSync } from 'node:child_process';
import { v4 as uuidv4 } from 'uuid';
import * as pty from 'node-pty';
import { workerPtyCommand, WorkerViewerEndpointCustodyError, WorkerViewerProviderLaunchError } from './worker-execution.js';
import {
  SessionState,
  SessionStatus,
  SessionConfig,
  RalphTrackerState,
  RalphTodoItem,
  ActiveBashTool,
  NiceConfig,
  DEFAULT_NICE_CONFIG,
  ApiErrorCode,
  getErrorMessage,
  isAdvisorModel,
  isEffortLevel,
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
import { claudeTranscriptExists } from './utils/claude-transcript.js';
import { locateClaudeTranscript } from './claude-delivery-evidence.js';
import { resumeAlias } from './web/resume-guard.js';
import { matchesPattern } from './config/cli-registry/patterns.js';
import { probeDockerCliVersion } from './docker-hosts.js';
import { probeRemoteCliVersion } from './remote-hosts.js';
import type { TerminalMultiplexer, MuxSession } from './mux-interface.js';
import { MuxMutationRefusedError } from './mux-interface.js';
import { TaskTracker, type BackgroundTask } from './task-tracker.js';
import { RalphTracker } from './ralph-tracker.js';
import { BashToolParser } from './bash-tool-parser.js';
import {
  FirstRunScan,
  readStartupScreen,
  screenShape,
  showsComposer,
  SCREEN_KEY_CONFIRM,
  FIRST_RUN_RETRY_MS,
  FIRST_RUN_SCAN_BYTES,
  type StartupScreenStatus,
} from './session-first-run-screens.js';
import {
  trackActivityStreak,
  isSustainedActivity,
  isPaneQuiet,
  watchingLabel,
  paneDialogFooter,
  PANE_DIALOG_SCAN_MS,
  PANE_DIALOG_RECHECK_MS,
  isAwaitingWorkers,
  WATCHING_TAIL_LINES,
  IDLE_RECHECK_MS,
  PANE_PROBE_MIN_INTERVAL_MS,
  PANE_PROBE_RECHECK_MS,
  type ActivityStreak,
} from './session-activity.js';
import {
  BufferAccumulator,
  ANSI_ESCAPE_PATTERN_FULL,
  TOKEN_PATTERN,
  SPINNER_PATTERN,
  CLAUDE_WORKING_LINE_PATTERN,
  MAX_SESSION_TOKENS,
  execPattern,
  getClaudeCliVersion,
  getClaudeBinaryPath,
  spawnPtyWithHelperRepair,
  resolveLocalShell,
  waitForProcessesExit,
} from './utils/index.js';
import {
  MAX_TERMINAL_BUFFER_SIZE,
  TRIM_TERMINAL_TO as TERMINAL_BUFFER_TRIM_SIZE,
  MAX_TEXT_OUTPUT_SIZE,
  TRIM_TEXT_TO as TEXT_OUTPUT_TRIM_SIZE,
  MAX_MESSAGES,
  MAX_LINE_BUFFER_SIZE,
} from './config/buffer-limits.js';
import { DEFAULT_TMUX_HISTORY_LIMIT } from './config/terminal-history.js';
import { EXEC_TIMEOUT_MS } from './config/exec-timeout.js';
import { getCli } from './config/cli-registry/registry.js';
import { accountReplacementProfile } from './utils/account-replacement-profile.js';
import { resolvedStockProtocol } from './utils/resolved-stock-protocol.js';
import { composerGlyphVerified, composerIsEmpty, promptStillInComposer, SUBMIT_SETTLE_MS, SubmitVerifier } from './session-submit-verifier.js';
import { withWriteGate } from './submit-settle.js';
import { compileVersionRegex } from './config/cli-registry/patterns.js';
import { resolveSessionCliVersion } from './utils/cli-resolver.js';
import {
  buildInteractiveArgs,
  buildPromptArgs,
  buildClaudeEnv,
  buildMuxAttachEnv,
  buildShellEnv,
} from './session-cli-builder.js';
import { SessionAutoOps } from './session-auto-ops.js';
import { CapacityRetry } from './capacity-stall.js';
import { detectUsageLimitPause } from './usage-limit-patterns.js';
import { SessionTaskCache } from './session-task-cache.js';
import { InteractivePtyExitBreaker } from './session-pty-exit-breaker.js';
import { isGeneratedSessionName, SubmittedPromptTracker } from './session-auto-name.js';
import { parseTerminalAttachmentRequests } from './attachment-magic.js';
import {
  sanitizeAttachmentHistory,
  upsertAttachmentHistory as upsertAttachmentHistoryList,
} from './session-attachment-history.js';
import type { SessionAttachmentHistoryItem, DisplayModel } from './types/session.js';
import { resolveConfigModel } from './model-config-resolvers.js';
import { legacyConfigForMode } from './session-cli-registry-bridge.js';
import { checkFullAccessFlags, fullAccessByDefault, withFullAccessDefault, type FullAccessCheck } from './full-access-default.js';
import { canUsernameRunPrivilegedCommands } from './user-store.js';
import { readProcStat, stopPtyChild, type PaneLiveness } from './signal-target.js';
import {
  decideProviderHold,
  providerScreenEvidence,
  type ProviderHoldClaim,
  type ProviderHoldReconciliation,
  type ProviderPresenceSource,
} from './provider-hold-reconcile.js';
import { getLifecycleLog } from './session-lifecycle-log.js';
import { ownerStopPending } from './owner-stop-journal.js';
import {
  launchModelFor,
  readScreenModel,
  resolveDisplayModel,
  restoredReportedModel,
  sanitizeModelName,
  type ReportedModel,
  type ReportedModelSource,
} from './session-display-model.js';

export type { BackgroundTask } from './task-tracker.js';
export type { RalphTrackerState, RalphTodoItem, ActiveBashTool } from './types.js';

export type ResizeViewportType = 'mobile' | 'tablet' | 'desktop';

/** Line buffer flush interval (100ms) - forces processing of partial lines */
const LINE_BUFFER_FLUSH_INTERVAL = 100;

// ============================================================================
// Timing Constants
// ============================================================================

/** Delay after mux session creation before sending commands (300ms) */
const MUX_STARTUP_DELAY_MS = 300;

/** Delay before declaring session idle after last output (2 seconds) */
const IDLE_DETECTION_DELAY_MS = 2000;

// How long after construction a RECOVERED session's wire activity stamp keeps
// its restored previous-run value. Recovery attaches every pane at boot and the
// attach repaint arrives as ordinary PTY output; without this window that
// repaint would overwrite every restored stamp within the same second, which is
// exactly the restart flattening the restore exists to prevent. Real actions
// (input, task assignment, respawn) always stamp through it.
const WIRE_ACTIVITY_SETTLE_MS = 15_000;

// Note: Auto-compact/clear timing constants moved to session-auto-ops.ts

/**
 * Longest the PTY process gets to exit on SIGTERM before SIGKILL when stopping a
 * session. A deadline, not a sleep: stop() moves on as soon as it has exited.
 */
const GRACEFUL_SHUTDOWN_DELAY_MS = 100;

// Conversations kept in a pane's chain. A pane that /clears repeatedly would
// otherwise grow state.json without bound; 32 covers any real session's history
// and the oldest entries are the ones whose transcripts Claude Code has pruned.
const MAX_CLAUDE_SESSION_CHAIN = 32;

// Filter out terminal focus escape sequences (focus in/out reports)
// ^[[I (focus in), ^[[O (focus out), and the enable/disable sequences
// eslint-disable-next-line no-control-regex
const FOCUS_ESCAPE_FILTER = /\x1b\[\?1004[hl]|\x1b\[[IO]/g;

// Pattern to match Task tool invocations in terminal output
// Matches: "Explore(Description)", "Task(Description)", "Bash(Description)", etc.
// The prefix characters vary (●, ·, ✶, etc.) so we don't require them
// We look for the tool name followed by (description)
const TASK_TOOL_PATTERN = /\b(Explore|Task|Bash|Plan|general-purpose)\(([^)]+)\)/g;

// Pre-compiled patterns for hot paths (avoid regex compilation per call)
/** Pattern to strip leading ANSI escapes and whitespace from terminal buffer */
// eslint-disable-next-line no-control-regex
const LEADING_ANSI_WHITESPACE_PATTERN = /^(\x1b\[\??[\d;]*[A-Za-z]|[\s\r\n])+/;
/** Pattern to match Ctrl+L (form feed) characters */
// eslint-disable-next-line no-control-regex
const CTRL_L_PATTERN = /\x0c/g;
/** Pattern to split by newlines (CR or LF) */
const NEWLINE_SPLIT_PATTERN = /\r?\n/;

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
export interface SessionContextReset {
  readonly count: number;
  readonly at: number;
  readonly cause: 'none' | 'compaction' | 'new-conversation' | 'session-start';
  /** When the newest new conversation or session start was (never a compaction), 0 when none. */
  readonly conversationAt: number;
}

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
 * Read off the SAME `env.exports` list that `buildEnvExports()` emits into the tmux
 * session, so the attach client and the pane cannot disagree about colour depth. These
 * used to be two hand-maintained lists of mode names in two files that had to be edited
 * together, with a comment in each asking the next person to remember.
 */
function cliExportsTruecolor(mode: SessionMode): boolean {
  return (getCli(mode)?.env.exports ?? []).some((entry) => entry.name === 'COLORTERM' && entry.value === 'truecolor');
}

/**
 * Modes whose TUI emits alt-screen / scrollback-erase / mouse-tracking sequences
 * that we strip so the browser keeps everything in the main buffer with scrollback
 * reachable (the strip runs on both the live stream and the buffer replay).
 *
 * Codex, Claude Code, and Gemini are known, controlled (Ink/React) TUIs that
 * repaint via cursor positioning, so dropping the alt-screen switch is safe —
 * content stays in the normal buffer. Excluded: `shell` (arbitrary programs like
 * vim/less/htop legitimately need the alt screen), `opencode` (its own MIDDLE strip,
 * isMuxMouseStripMode), `pi` (below) and `grok` (a fullscreen alt-screen TUI with
 * mouse support). Keep parity with the replay-side strip (`stripReplayBuffer` in
 * session-routes.ts); the table in `CliCapabilities.altScreen` is pinned for every
 * stock CLI in test/claude-scrollback-strip.test.ts.
 *
 * ⚠️ Being excluded here does NOT preserve the alt screen. Every excluded mode
 * falls through to isMuxAltScreenOnlyStripMode(), which strips the alt-screen
 * toggles too whenever the session is tmux-backed, and pi/opencode ALWAYS are
 * (both refuse the direct-PTY fallback). What exclusion actually buys is the rest
 * of the full strip: `\x1b[3J` and the mouse-tracking DECSETs survive. That is the
 * real reason pi is out: its default TUI renders into the MAIN screen with
 * terminal-owned scrollback and is mouse-aware, so it is a `3J`/mouse consumer in
 * a way an Ink TUI repainting in place is not. Consequence to know before
 * debugging it: pi's runtime-switchable fullscreen TUI (`/settings`, 0.84.0+)
 * still gets its `?1049h` stripped and paints into the main buffer, exactly like
 * vim inside a tmux `shell` session.
 */
export function isAltScreenStripMode(mode: SessionMode): boolean {
  return getCli(mode)?.capabilities.altScreen === 'strip-full';
}

/**
 * Modes that need the NARROW strip: alt-screen toggles only, leaving `\x1b[3J`
 * and the mouse-tracking DECSETs alone. Applies to every mode that is neither
 * `strip-full` (isAltScreenStripMode) nor `strip-mux-and-mouse` (isMuxMouseStripMode),
 * so `strip-mux-only` and `preserve` alike, but ONLY when the session is tmux-backed
 * (`useMux`).
 *
 * The bug (issue #205): the tmux CLIENT emits `smcup` (`\x1b[?1049h`) as its first
 * bytes on attach, before any program has run. Unstripped, xterm.js parks in the
 * alternate buffer for the whole session, where `baseY` is pinned at 0 (no
 * scrollback to reach, so touch scrolling is a no-op) and xterm's own wheel handler
 * translates the wheel into `\x1bOA`/`\x1bOB` cursor keys — which readline receives
 * as shell history navigation. Both reported symptoms, one sequence.
 *
 * Why this is safe under tmux, despite the old "shell must keep the alt screen for
 * vim/less/htop" reasoning: tmux is a full terminal emulator and NEVER forwards a
 * pane's alt-screen toggles to its client, it repaints instead. Captured from a real
 * attach, `\x1b[?1049h` appears exactly once (at attach) and vim/less/htop sessions
 * inside the pane emit zero. So the only thing stripped here is tmux's own smcup.
 *
 * Why it is gated on `useMux`: `startShell()`/`startInteractive()` fall back to a
 * DIRECT PTY when mux creation fails. There the inner program's `\x1b[?1049h` really
 * does reach xterm, and stripping it would break vim/less/htop for real.
 *
 * Why it is narrower than the full strip: with tmux `mouse off`, a mouse-aware
 * program in the pane (htop, vim with `set mouse=a`) still gets its DECSETs passed
 * through to the client, so stripping those would break its mouse support. And
 * `\x1b[3J` from a user's own `clear` is a deliberate "wipe my scrollback".
 */
export function isMuxAltScreenOnlyStripMode(mode: SessionMode, useMux: boolean): boolean {
  if (!useMux) return false;
  const altScreen = getCli(mode)?.capabilities.altScreen;
  return altScreen !== 'strip-full' && altScreen !== 'strip-mux-and-mouse';
}

/**
 * Modes whose mouse-tracking DECSETs must be stripped, leaving `3J` alone:
 * `altScreen: 'strip-mux-and-mouse'`, i.e. a mouse-capable full-screen TUI.
 *
 * Why this exists (opencode, measured 2026-09-16): the TUI enables tracking
 * DECSETs, tmux runs with `mouse off` and therefore passes the PANE's DECSETs
 * straight through to the tmux client, and the browser's xterm obeyed them —
 * `mouseTrackingMode` flipped to `'any'` and xterm then reported DRAGS to the TUI
 * instead of selecting locally. "Mark text, copy on select" silently did nothing
 * (measured 62 `none` / 18 `any` over 16s, and 5/5 dead drags while `any`), and
 * the obvious fallback — Ctrl+C — is opencode's `app_exit`, so the failure also
 * ended sessions. Stripping at the source keeps xterm in selection mode; clicks
 * still reach the CLI through the browser's hand-encoded tap, which this strip
 * publishes as `cliMouseTracking` (`_recordStrippedMouseMode`).
 *
 * Gated on `useMux` for the same reason as the narrow strip: on the direct-PTY
 * fallback the program's own DECSETs really do reach xterm and must be honoured.
 */
export function isMuxMouseStripMode(mode: SessionMode, useMux: boolean): boolean {
  return useMux && getCli(mode)?.capabilities.altScreen === 'strip-mux-and-mouse';
}

// Note: Claude CLI PATH resolution moved to session-cli-builder.ts (buildClaudeEnv)

/** PTY fallback geometry when tmux can't be queried (matches pre-#80 hardcoded values). */
const DEFAULT_PTY_COLS = 120;
const DEFAULT_PTY_ROWS = 40;
const TMUX_DISPLAY_TIMEOUT_MS = 2000;
const IS_TEST_MODE = !!process.env.VITEST;
/**
 * Echo transport for the test-mode PTY attach. Raw mode disables the tty line
 * discipline, so each input byte flows back exactly once and immediately; without
 * it, tty echo doubles every line and canonical buffering holds bytes until Enter.
 */
const TEST_PTY_SCRIPT = 'if (process.stdin.isTTY) process.stdin.setRawMode(true); process.stdin.pipe(process.stdout);';
/** Delay before the in-container Claude CLI version probe (lets the container start). */
const DOCKER_CLI_VERSION_PROBE_DELAY_MS = 3000;
/** Delay before the over-ssh Claude CLI version probe (keeps session start off the ssh round-trip). */
const REMOTE_CLI_VERSION_PROBE_DELAY_MS = 3000;

/**
 * Ask tmux for the current window geometry of `muxName` so a re-attaching PTY
 * client can spawn at the same size and avoid the resize-flicker / scrollback
 * loss documented in #80. Returns `{ cols: 120, rows: 40 }` on any failure
 * (tmux dead, muxName unknown, malformed output) — caller never has to
 * differentiate "tmux unreachable" from "size 120x40".
 *
 * `socket` MUST be the same dedicated socket the session lives on (`mux.muxSocket`);
 * querying the default server would never find the session and silently fall back.
 *
 * Argv form (execFileSync, not execSync) keeps `muxName` out of any shell so
 * a hostile session name can't inject options.
 */
export function queryTmuxWindowSize(muxName: string, socket: string): { cols: number; rows: number } {
  try {
    const sizeStr = execFileSync(
      'tmux',
      ['-L', socket, 'display', '-t', muxName, '-p', '#{window_width} #{window_height}'],
      {
        timeout: TMUX_DISPLAY_TIMEOUT_MS,
        encoding: 'utf8',
      }
    ).trim();
    const [w, h] = sizeStr.split(' ').map(Number);
    if (w > 0 && h > 0) {
      return { cols: w, rows: h };
    }
  } catch {
    /* fall back below */
  }
  return { cols: DEFAULT_PTY_COLS, rows: DEFAULT_PTY_ROWS };
}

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
  adoptCreatedMuxSession(subject: MuxSession): void;
  attempted(): boolean;
  providerAttempted(): boolean;
  current(): boolean;
  settle(success: boolean): boolean;
}

interface HookStartAttempt {
  configuration: WorkspaceHookConfiguration;
  mode: string;
  initialEpoch: number;
  operation?: HookProviderDispatch;
}

export class Session extends EventEmitter {
  readonly id: string;
  readonly workingDir: string;
  readonly createdAt: number;
  private _mode: SessionMode;
  subscriptionProfile?: SessionState['subscriptionProfile'];
  private _runtimeThreads: Record<string, string> = {};

  // Task description cache (extracted to SessionTaskCache)
  private _taskCache = new SessionTaskCache();

  private _name: string;
  private _nameSource: SessionNameSource;
  /**
   * Reconstructs the composer draft from USER keystrokes so the first real
   * prompt can name the tab. Fed only when a write says `fromUser`, and never
   * for a CLI whose Enter runs a command rather than submitting a prompt
   * (`startMode: 'shell'`), so a shell tab is not renamed after every `ls`.
   */
  private readonly _submittedPromptTracker = new SubmittedPromptTracker();
  private _acceptsPrompts: boolean;
  private ptyProcess: pty.IPty | null = null;
  #dockerPlanLocalClient?: DockerPlanLocalClient;
  private _pid: number | null = null;
  private _status: SessionStatus = 'idle';
  private _currentTaskId: string | null = null;

  // COD-118: bound repeated non-zero interactive-PTY exits. Recorded in the
  // interactive PTY onExit handler; when it trips, the session flips to 'error'
  // and startInteractive() refuses to respawn until an explicit user restart
  // calls resetRespawnBreaker(). Defense-in-depth over the COD-115 crash-loop.
  private readonly _ptyExitBreaker = new InteractivePtyExitBreaker();
  private _respawnBlocked = false;
  // Use BufferAccumulator for hot-path buffers to reduce GC pressure
  private _terminalBuffer = new BufferAccumulator(MAX_TERMINAL_BUFFER_SIZE, TERMINAL_BUFFER_TRIM_SIZE);
  private _textOutput = new BufferAccumulator(MAX_TEXT_OUTPUT_SIZE, TEXT_OUTPUT_TRIM_SIZE);
  private _errorBuffer: string = '';
  private _lastActivityAt: number;
  private _lastOutputAt?: number;
  get lastOutputAt(): number | undefined { return this._lastOutputAt; }
  // Display twin of _lastActivityAt, reported by toState()/the getter. It can
  // lag behind on recovery: the restored previous-run stamp survives the attach
  // repaint (see _markActivity), so a restart does not flatten the home
  // screens' quiet ordering. Idle detection never reads it.
  private _wireActivityAt: number;
  private _wireActivitySettleUntil: number;
  private _claudeSessionId: string | null = null;
  private _claudeSessionIdPending = false;
  // Set only when the id came from the CLI's own UserPromptSubmit/Stop hook
  // payload, keyed on this pane's $REVERIE_SESSION_ID. That binding is a fact,
  // not a correlation: it never consults cwd, so a sibling pane on the same
  // folder cannot steal it. Runtime-only — a restart must re-earn it from the
  // next hook rather than trust a persisted claim.
  private _claudeSessionIdIsFirstHand = false;
  // Conversations this pane has been on, oldest first, current last. Grows only
  // through a first-hand adoption, so it can never splice in a foreign
  // conversation. Persisted, because `/clear` is otherwise unrecoverable: the
  // predecessor id exists nowhere else once the pane moves on.
  private _claudeSessionChain: string[] = [];
  private _totalCost: number = 0;
  private _messages: ClaudeMessage[] = [];
  private _lineBuffer: string = '';
  private _lineBufferFlushTimer: NodeJS.Timeout | null = null;
  // Alt-screen-strip modes (Codex/Claude): trailing partial CSI held back so
  // sequences split across PTY chunks can't slip past the alt-screen/scrollback
  // strip (see _handleTerminalOutput / isAltScreenStripMode)
  private _altScreenSeqCarry: string = '';

  /**
   * Mouse-tracking DECSET modes the CLI currently has ON, as observed while
   * STRIPPING them out of the stream below. Kept as a set rather than a boolean
   * because a TUI may enable 1002 and later disable 1000 (a mode it never
   * enabled); tracking is on while any of them is.
   */
  private _cliMouseModes = new Set<number>();
  private _cliMouseTracking = false;
  private resolvePromise: ((value: { result: string; cost: number }) => void) | null = null;
  private rejectPromise: ((reason: Error) => void) | null = null;
  private _promptResolved: boolean = false; // Guard against race conditions in runPrompt
  private _isWorking: boolean = false;
  private _lastPromptTime: number = 0;
  private activityTimeout: NodeJS.Timeout | null = null;
  private _awaitingIdleConfirmation: boolean = false; // Prevents timeout reset during idle detection
  private _activityStreak: ActivityStreak | null = null; // Unbroken run of PTY repaints (working detection)
  private _lastPaneProbeAt = 0; // Throttle for the tmux screen probe
  private _lastPaneProbeWorking: boolean | null = null; // Its last verdict (null = could not read)
  private _paneStatusRead: Promise<string | null | undefined> | undefined;
  private _paneWorkProbe: Promise<boolean | null | undefined> | undefined;
  /**
   * Background work the pane's own footer reports, e.g. `1 monitor`; null for none.
   *
   * Cached BESIDE `_lastPaneProbeWorking` and refreshed only by a capture that really
   * happened, so it goes stale exactly as that verdict does. The probe returns its
   * cached boolean without re-capturing inside `PANE_PROBE_MIN_INTERVAL_MS`, and a
   * label derived from a capture nobody took would be a guess wearing a fact's clothes.
   *
   * ⚠️ It then FREEZES once `_confirmIdle()` concludes: `activityTimeout` is null from
   * there, and nothing looks at the pane again until it produces output. That is
   * correct rather than merely tolerable, because work ending repaints the pane either
   * way — a monitor firing wakes the agent, and codex drops its background-terminal row
   * on its own. Do not add a timer to keep this fresh; it would spend a `capture-pane`
   * per idle session per tick to learn nothing.
   *
   * A server restart is not a hole in that either, though it looks like one: this field
   * is live state and starts empty. Reconciliation re-attaches the pane, the attach
   * repaint carries the composer glyph, and the idle confirmation that arms on it probes
   * and re-reads the label with no input from anyone — measured 2026-09-23 on a restarted
   * instance, back within ~20 s for a session whose background terminal was still
   * running. A session that comes back with no label has no chip on its screen.
   */
  private _watching: string | null = null;
  /** Key-hint footer of a dialog the CLI is showing while no turn runs (paneDialogFooter), else null. */
  private _paneDialog: string | null = null;
  /** Re-reads an idle pane for a dialog that opened while nothing else probed it. */
  private _paneDialogScanTimer: ReturnType<typeof setInterval> | null = null;
  /** One-shot re-read after input reaches a pane that shows a dialog. */
  private _paneDialogRecheck: ReturnType<typeof setTimeout> | null = null;
  /** Last `prompt_cache` report from the statusline exporter; null until Claude sends one. */
  private _promptCache: PromptCacheStatus | null = null;
  /** Lazily compiled `capabilities.workDetect.workingLine`. See _workingLinePattern(). */
  private _workingLineRe: RegExp | undefined = undefined;
  /** Lazily compiled `capabilities.workDetect.watchingLine`. See _watchingLinePattern(). */
  private _watchingLineRe: RegExp | null | undefined = undefined;
  /** Resolved with the pattern above: how many rows at the foot of the screen to search. */
  private _watchingWindow = WATCHING_TAIL_LINES;
  /** Lazily compiled `capabilities.workDetect.awaitingLine`. See _awaitingLinePattern(). */
  private _awaitingLineRe: RegExp | null | undefined = undefined;
  /**
   * The newest model the running CLI reported for itself (its statusline, or its own
   * footer read off the probe's capture), or null when none has. Feeds `displayModel`
   * (src/session-display-model.ts). Persisted through `toState()` and restored after a
   * restart, so an idle session keeps naming its model until the next report.
   */
  private _reportedModel: ReportedModel | null = null;
  /**
   * The model the CLI's own config pins for this session (`modelDetect.configResolver`),
   * read at each pane start, attach or relaunch; null when it pins none. Below any
   * report from the running CLI in `displayModel`. Not persisted: the next start reads it.
   */
  private _configModel: string | null = null;
  /** Bumped per config read, so a read that lands after a newer one is dropped. */
  private _configModelGen = 0;
  /** Lazily compiled `capabilities.modelDetect.screenLine`. See _modelLinePattern(). */
  private _modelLineRe: RegExp | null | undefined = undefined;
  /** Resolved with the pattern above: how many rows at the foot of the screen it sees. */
  private _modelLineRows = 1;
  /** Resolved with the pattern above: the fields it shows that are never the model. */
  private _modelRejectWords: readonly string[] = [];
  /** When the office may still type at a first-run screen; armed only by a launch (session-first-run-screens.ts). */
  private readonly _firstRunScan = new FirstRunScan();
  private _firstRunTimer: NodeJS.Timeout | null = null; // The scan's own next read (see _answerFirstRunScreen)
  /** Re-sends Enter while a programmatic prompt still sits in the composer (session-submit-verifier.ts). */
  private _submitVerifier: SubmitVerifier | null = null;
  private _taskTracker: TaskTracker;

  // Token tracking for auto-clear
  private _totalInputTokens: number = 0;
  private _totalOutputTokens: number = 0;

  // Auto-compact/auto-clear automation (extracted to SessionAutoOps)
  private _autoOps!: SessionAutoOps;
  /** Resumes a Codex turn that ended on a model-capacity error (capacity-stall.ts); null when turned off. */
  private _capacityRetry: CapacityRetry | null = null;
  /** A capacity retry's "continue" is being typed, or was typed and its Enter fenced (left unsent): until the composer
   *  reads empty again, no other empty-composer write (a plan move's handoff, chat) may type after it. */
  private _capacityTextPending = false;

  // Image watcher setting (per-session toggle)
  private _imageWatcherEnabled: boolean = false;

  // Pin state (COD-139) — pinned sessions float to the top of the session
  // manager list, ordered by pinnedAt descending (most-recently-pinned first).
  private _pinned: boolean = false;
  private _pinnedAt: number | null = null;

  // Flicker filter setting (per-session toggle, applied on frontend)
  private _flickerFilterEnabled: boolean = false;

  // Claude Code CLI info (parsed from terminal startup)
  private _cliVersion: string = '';
  private _cliModel: string = '';
  private _cliAccountType: string = '';
  private _cliLatestVersion: string = '';
  private _cliInfoParsed: boolean = false; // Only parse once per session

  // Timer tracking for cleanup (prevents memory leaks)
  private _promptCheckInterval: NodeJS.Timeout | null = null;
  private _promptCheckTimeout: NodeJS.Timeout | null = null;
  private _shellIdleTimer: NodeJS.Timeout | null = null;

  // Multiplexer session support (tmux)
  private _mux: TerminalMultiplexer | null = null;
  private _muxSession: MuxSession | null = null;
  private _useMux: boolean = false;
  /**
   * The agent in this session's local tmux pane has exited (Ark0N/Codeman#446).
   * `null` is the UNKNOWN arm of the tri-state and is what {@link setPaneExit}
   * stores for every session shape the field does not apply to. See
   * {@link PaneExit} for the shapes and for why an unknown answer must never be
   * rendered as "alive".
   */
  private _paneExit: PaneExit | null = null;
  private _viewerInputHeld = false;
  private _viewerInspectionRequested = false;
  private _viewerClientLost = false;
  private _muxWritesInFlight = 0;
  /** One id per mux write in flight (the counter above is always its size): a gated write's gate counts only the OTHER
   *  writes, and its id leaves this set in that write's finally, so its delayed verifier cannot take a different write's
   *  keys for its own. */
  private _muxWriteIds = new Set<number>();
  private _nextMuxWriteId = 0;
  private readonly _workerBacked: boolean;
  /**
   * How many starts, attaches or relaunches are running for this session's
   * pane. While one is, a dead-pane reading may describe a pane that is being
   * revived on purpose, so the exited-agent sweep leaves the session alone
   * (Ark0N/Codeman#446). A counter rather than a flag, so two overlapping
   * operations cannot clear each other's mark.
   */
  private _paneLifecycleOps = 0;
  /** When the last pane start, attach or relaunch finished (ms), 0 when none has run. */
  private _paneStartedAt = 0;
  /**
   * The server has started closing this session, so no start or attach may
   * begin (see {@link markClosing}).
   */
  private _closing = false;
  /**
   * This session was rebuilt from the tmux socket rather than from Reverie's
   * own records, so its `remote`/`docker` metadata is missing rather than known
   * to be absent. See {@link MuxSession.discovered}.
   */
  private _discoveredMuxSession = false;
  // Flag to prevent new timers after session is stopped
  private _isStopped: boolean = false;

  // Ralph tracking (Ralph Wiggum loops and todo lists inside Claude Code)
  private _ralphTracker: RalphTracker;

  // Agent tree tracking
  private _parentAgentId: string | null = null;
  private _childAgentIds: string[] = [];

  // Bounded dedup set for terminal attachment magic-links already requested.
  private _attachmentMagicSeen = new Set<string>();
  private _attachmentHistory: SessionAttachmentHistoryItem[] = [];

  // Nice prioritying configuration
  private _niceConfig: NiceConfig = { ...DEFAULT_NICE_CONFIG };

  // Claude model override (e.g., 'opus', 'sonnet', 'haiku')
  private _model: string | undefined;

  // Claude CLI startup permission mode
  private _claudeMode: ClaudeMode = 'dangerously-skip-permissions';
  private _codexTrustWorkspace?: string;
  /** Launch-only --config value trusting Reverie's own handlers in the workspace's Codex hooks.json. */
  private _codexHookTrust?: string;
  private _allowedTools: string | undefined;

  // OpenCode configuration (only for mode === 'opencode')
  private _openCodeConfig: OpenCodeConfig | undefined;
  // Codex configuration (only for mode === 'codex')
  private _codexConfig: CodexConfig | undefined;
  // Gemini configuration (only for mode === 'gemini')
  private _geminiConfig: GeminiConfig | undefined;
  // Antigravity configuration (only for mode === 'antigravity')
  private _antigravityConfig: AntigravityConfig | undefined;
  // Pi configuration (only for mode === 'pi')
  private _piConfig: PiConfig | undefined;
  // Grok configuration (only for mode === 'grok')
  private _grokConfig: GrokConfig | undefined;

  // DeepSeek Harness configuration (only for mode === 'deepseek')
  private _deepSeekConfig: DeepSeekConfig | undefined;
  // OMP configuration (only for mode === 'omp')
  private _ompConfig: OmpConfig | undefined;
  private _resumeSessionId: string | undefined;

  // Ephemeral env overrides (e.g., CLAUDE_CODE_EXPERIMENTAL_AGENT_TEAMS). Exported by tmux
  // at spawn, preserved across respawns via persisted state. Not written to .claude/settings.local.json.
  private _envOverrides: Record<string, string> | undefined;
  #workspaceHookPreparation?: WorkspaceHookPreparation;
  #providerDenial?: { readonly kind: 'loaded-intent' | 'intrinsic'; readonly error: ProviderDispatchUnconfirmedError };
  get #providerDispatchUncertainty(): ProviderDispatchUnconfirmedError | undefined { return this.#providerDenial?.error; }
  set #providerDispatchUncertainty(error: ProviderDispatchUnconfirmedError | undefined) {
    this.#providerDenial = error ? {kind:'intrinsic',error} : undefined;
  }
  #employeeRecoveryHold:EmployeeRecoveryAttempt|undefined;
  retainEmployeeRecovery(attempt:EmployeeRecoveryAttempt):void {
    EmployeeRecoveryAttempt.prototype.assertSession.call(attempt,this);
    if(this.#employeeRecoveryHold&&this.#employeeRecoveryHold!==attempt)
      throw Error('An original employee recovery already owns this Session');
    this.#employeeRecoveryHold=attempt;
  }
  releaseUnissuedEmployeeRecovery(attempt:EmployeeRecoveryAttempt):void {
    EmployeeRecoveryAttempt.prototype.assertSession.call(attempt,this);
    EmployeeRecoveryAttempt.prototype.assertUnissuedRefusal.call(attempt);
    if(this.#employeeRecoveryHold!==attempt)throw Error('Original employee recovery owner changed');
    this.#employeeRecoveryHold=undefined;
  }
  #stoppedRetirements = new WeakMap<
    EmployeeRecoveryAttempt,
    {
      pending: ProviderLaunchPublication | undefined;
      last: ProviderLaunchPublication | undefined;
      providerError: ProviderDispatchUnconfirmedError | undefined;
      hook: HookStartAttempt | undefined;
      epoch?: { from: number; to: number };
      released: boolean;
    }
  >();
  #stoppedEpoch: { owner: EmployeeRecoveryAttempt; from: number; to: number } | undefined;
  #retiredStartAttempts = new WeakSet<HookStartAttempt>();
  captureStoppedEmployeeRetirement(attempt: EmployeeRecoveryAttempt): void {
    EmployeeRecoveryAttempt.prototype.assertSession.call(attempt, this);
    const root = EmployeeRecoveryAttempt.prototype.stoppedMetadataOwner.call(attempt);
    if (this.#employeeRecoveryHold !== root) throw Error('Original stopped recovery claim changed');
    const previous = this.#stoppedRetirements.get(root);
    if (previous) {
      if (
        previous.pending !== this.#pendingProviderLaunch ||
        previous.last !== this.#lastProviderLaunch ||
        previous.providerError !== this.#providerDispatchUncertainty
      )
        throw Error('Original provider retirement changed');
    } else {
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
      this.#stoppedRetirements.set(root, {
        pending,
        last,
        providerError: this.#providerDispatchUncertainty,
        hook: this.#hookStartAttempt,
        released: false,
      });
    }
    this.#providerLaunchStore.captureStoppedProviderRetirement(this, attempt);
  }
  retainedStoppedProviderPublication(
    attempt: EmployeeRecoveryAttempt,
    store: StateStore
  ): ProviderLaunchPublication | undefined {
    EmployeeRecoveryAttempt.prototype.assertSession.call(attempt, this);
    const root = EmployeeRecoveryAttempt.prototype.stoppedMetadataOwner.call(attempt),
      plan = this.#stoppedRetirements.get(root);
    if (
      store !== this.#providerLaunchStore ||
      this.#employeeRecoveryHold !== root ||
      !plan ||
      plan.pending !== this.#pendingProviderLaunch ||
      plan.last !== this.#lastProviderLaunch ||
      plan.providerError !== this.#providerDispatchUncertainty ||
      (this.#hookStartAttempt && this.#hookStartAttempt !== plan.hook)
    )
      throw Error('Original stopped Session changed');
    return plan.last;
  }
  stoppedEmployeeSnapshot(attempt: EmployeeRecoveryAttempt): import('./types.js').SessionState {
    this.retainedStoppedProviderPublication(attempt, this.#providerLaunchStore);
    const snapshot = this.toPersistedState();
    Reflect.deleteProperty(snapshot, 'providerDispatchHeld');
    return snapshot;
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
      plan = this.#stoppedRetirements.get(root)!;
    plan.epoch = { from: this.#workspaceHookEpoch, to: this.#workspaceHookEpoch + 1 };
    this.#stoppedEpoch = { owner: root, ...plan.epoch };
    this._invalidateWorkspaceHooks();
    // Listener code is allowed to run, but cannot turn a changed owner/epoch
    // into a completion acknowledgement or a revived old input lease.
    this.retainedStoppedProviderPublication(attempt, this.#providerLaunchStore);
    EmployeeRecoveryAttempt.prototype.assertCurrent.call(attempt);
    if (this.#workspaceHookEpoch !== plan.epoch.to) throw Error('Stopped lifecycle epoch changed');
  }
  releaseStoppedEmployeeRecovery(
    attempt: EmployeeRecoveryAttempt,
    company: import('./company-service.js').CompanyService
  ): void {
    EmployeeRecoveryAttempt.prototype.assertCurrent.call(attempt);
    const root = EmployeeRecoveryAttempt.prototype.stoppedMetadataOwner.call(attempt),
      plan = this.#stoppedRetirements.get(root);
    if (
      !plan?.epoch ||
      this.#workspaceHookEpoch !== plan.epoch.to ||
      !EmployeeRecoveryAttempt.prototype.completedStoppedFor.call(attempt, company) ||
      !this.stoppedEmployeeRetirementKnown(attempt)
    )
      throw Error('Original stopped acknowledgement is unavailable');
    if (plan.hook) {
      this.#retiredStartAttempts.add(plan.hook);
      if (this.#hookStartAttempt === plan.hook) this.#hookStartAttempt = undefined;
    }
    if (this.#providerDispatchUncertainty === plan.providerError) this.#providerDispatchUncertainty = undefined;
    plan.released = true;
    this.#employeeRecoveryHold = undefined;
  }
  stoppedEmployeeRecoveryReleased(attempt: EmployeeRecoveryAttempt): boolean {
    EmployeeRecoveryAttempt.prototype.assertSession.call(attempt, this);
    const root = EmployeeRecoveryAttempt.prototype.originalRecoveryOwner.call(attempt);
    return this.#stoppedRetirements.get(root)?.released === true && this.#employeeRecoveryHold !== root;
  }
  readonly #providerLaunchStore: StateStore;
  #lastProviderLaunch?: ProviderLaunchPublication;
  // Prepared but unused is distinct from the provider that may still be running.
  #pendingProviderLaunch?: ProviderLaunchPublication;
  #dockerContinuationView?: DockerEmployeeProviderView;
  #dockerViewerRepair?: { client: pty.IPty; pane: MuxSession; outer: DockerViewerPane; descriptor: DockerEmployeeProviderView['descriptor'] };

  static retainProviderLaunchPublication(subject: Session, store: StateStore, publication: ProviderLaunchPublication): void {
    if (!Session.usesProviderLaunchStore(subject, store) || !store.ownsProviderLaunchStaging(subject, publication) || !publication.owns(subject))
      throw new Error('Original Session publication custody required');
    const pending = subject.#pendingProviderLaunch;
    if (pending && pending !== subject.#lastProviderLaunch && store.ownsProviderLaunchDenial(subject, pending) &&
      !pending.permitsNextLocal(subject)) return;
    subject.#pendingProviderLaunch = publication;
  }
  static ownsPendingProviderLaunch(subject: Session, store: StateStore, publication: ProviderLaunchPublication): boolean {
    return Session.usesProviderLaunchStore(subject, store) && subject.#pendingProviderLaunch === publication;
  }
  /** Stable retirement selection only: neither execution permission nor native closure. */
  captureEmployeeRecoveryRetention(): () => boolean {
    const pending = this.#pendingProviderLaunch, last = this.#lastProviderLaunch;
    const owner = this.owner, mode = this.mode;
    const storeCurrent = this.#providerLaunchStore.captureProviderLaunchRetention(this);
    return () => this.owner === owner && this.mode === mode &&
      this.#pendingProviderLaunch === pending && this.#lastProviderLaunch === last && storeCurrent();
  }
  /** Read-only selector continuity chooses actual live ownership or loaded denial. */
  captureEmployeeRecoveryReadRetention(): () => boolean {
    return this.#pendingProviderLaunch || this.#lastProviderLaunch
      ? this.captureEmployeeRecoveryRetention() : this.captureEmployeeRecoveryLoadedRetention();
  }
  /** Restart observation only. Never reconstruct private launch ownership from disk. */
  captureEmployeeRecoveryLoadedRetention(): () => boolean {
    if (this.#pendingProviderLaunch || this.#lastProviderLaunch)
      throw new Error('Loaded observation cannot replace a live provider publication');
    const owner = this.owner, mode = this.mode;
    const current = this.#providerLaunchStore.captureLoadedProviderLaunchDenial(this);
    return () => this.owner === owner && this.mode === mode &&
      !this.#pendingProviderLaunch && !this.#lastProviderLaunch && current();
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
        !this._workerAttachOnly &&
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
  #terminalInputUncertainty?: TerminalInputUnconfirmedError;
  #inputSubject?: {identity: () => boolean; token: object};
  get terminalInputHeld(): boolean {return this.#terminalInputUncertainty !== undefined;}
  /** Deny-only evidence of a possibly issued input; neither health nor a new client clears it. */
  holdUnconfirmedInput(cause?: unknown): TerminalInputUnconfirmedError {
    if (!this.#terminalInputUncertainty) {
      this.#terminalInputUncertainty = cause instanceof TerminalInputUnconfirmedError ? cause : new TerminalInputUnconfirmedError(cause);
      this._submitVerifier?.cancel();
      this.emit('needsRefresh');
    }
    return this.#terminalInputUncertainty;
  }
  get providerDispatchHeld(): boolean {return this.#providerDispatchUncertainty !== undefined;}
  /** Input to a freshly verified existing provider is separate from a new-provider dispatch. */
  get providerDispatchHoldKind(): 'loaded-intent' | 'intrinsic' | undefined { return this.#providerDenial?.kind; }
  get providerInputHeld(): boolean { return !this._existingProviderObservationAdmitted(); }
  /** Website-side confirmation that the provider the denial doubts is in this pane now. It admits INPUT to that
   * existing provider only: the denial, and every reader of `providerDispatchHeld`, stays in force, no launch is
   * admitted, and it lapses with the pane, the mode, a new dispatch or a new denial. */
  #providerPresence?: {
    readonly source: ProviderPresenceSource;
    readonly evidence: 'working-line' | 'composer' | 'owner-attested';
    readonly denial: object;
    readonly current: () => boolean;
  };
  #providerHoldLast?: { readonly denial: object; readonly result: ProviderHoldReconciliation };
  #providerHoldReconciling?: Promise<ProviderHoldReconciliation>;
  private _currentProviderPresence() {
    const presence = this.#providerPresence;
    if (!presence) return undefined;
    if (presence.denial === this.#providerDenial && presence.current()) return presence;
    this.#providerPresence = undefined;
    return undefined;
  }
  get providerPresence(): ProviderPresenceSource | undefined { return this._currentProviderPresence()?.source; }
  /** The last reconciliation of the CURRENT denial: what an input refusal reports. */
  get providerHoldLastReconciliation(): ProviderHoldReconciliation | undefined {
    return this.#providerHoldLast && this.#providerHoldLast.denial === this.#providerDenial ? this.#providerHoldLast.result : undefined;
  }
  /**
   * Settle whether input may flow while a launch denial stands, from this session's own pane (provider-hold-reconcile.ts).
   * `auto` reads the pane; `running` / `not-running` are the verified owner's reading of the terminal (the caller
   * authenticates). Nothing is typed, replayed, launched or retired here.
   */
  reconcileProviderHold(claim: ProviderHoldClaim = 'auto'): Promise<ProviderHoldReconciliation> {
    if (claim !== 'auto') return this._reconcileProviderHold(claim);
    if (this.#providerHoldReconciling) return this.#providerHoldReconciling;
    const work = this._reconcileProviderHold(claim).finally(() => {
      if (this.#providerHoldReconciling === work) this.#providerHoldReconciling = undefined;
    });
    this.#providerHoldReconciling = work;
    return work;
  }
  private async _reconcileProviderHold(claim: ProviderHoldClaim): Promise<ProviderHoldReconciliation> {
    const denial = this.#providerDenial;
    if (!denial) return { outcome: 'not-held' };
    const settle = (result: ProviderHoldReconciliation): ProviderHoldReconciliation => {
      if (this.#providerDenial === denial) this.#providerHoldLast = { denial, result };
      return result;
    };
    if (claim === 'not-running') {
      this.#providerPresence = undefined;
      return settle({ outcome: 'not-running', evidence: 'owner-attested' });
    }
    if (denial.kind === 'loaded-intent' && this.dockerContinuationViewCurrent)
      return settle({ outcome: 'confirmed', source: 'engine-view', evidence: 'engine-view' });
    const present = this._currentProviderPresence();
    if (present && claim === 'auto') return settle({ outcome: 'confirmed', source: present.source, evidence: present.evidence });
    if (this._isStopped || this._closing) return settle({ outcome: 'held', reason: 'no-terminal' });
    if (this.paneLifecycleInFlight) return settle({ outcome: 'held', reason: 'lifecycle-in-progress' });
    const pane = this._captureMuxPaneObservation(() => this.#providerDenial === denial && !this._closing);
    if (!pane || !pane.current()) return settle({ outcome: 'held', reason: 'no-terminal' });
    let before: PaneLiveness, after: PaneLiveness, screen: string | null | undefined;
    try {
      before = await pane.read();
      // The owner's reading replaces the screen match, so only an automatic check captures the screen.
      screen = before.state === 'live' && claim === 'auto' ? this._mux?.capturePaneText?.(pane.name) : null;
      after = before.state === 'live' ? await pane.read() : before;
    } catch {
      return settle({ outcome: 'held', reason: 'pane-unreadable' });
    }
    if (!pane.current() || this.paneLifecycleInFlight) return settle({ outcome: 'held', reason: 'pane-changed' });
    const cli = getCli(this.mode)?.capabilities;
    const decision = decideProviderHold(claim, {
      before,
      after,
      registeredPid: pane.pid,
      screen: providerScreenEvidence(screen, {
        composerReadyMark: cli?.composerReadyMark,
        workingLine: cli?.workDetect?.workingLine ? this._workingLinePattern() : null,
      }),
      // Only a local pane runs the provider as its own command; a laptop, remote or worker pane is a viewer.
      paneIsProvider: this.paneExitApplies && !this._workerBacked,
    });
    if (decision.outcome === 'confirmed')
      this.#providerPresence = { source: decision.source, evidence: decision.evidence, denial, current: () => pane.current() && !this._paneExit };
    else if (decision.outcome === 'not-running') this.#providerPresence = undefined;
    return settle(decision);
  }
  private _holdUnconfirmedProvider(
    cause?: unknown,
    publication?: ProviderLaunchPublication
  ): ProviderDispatchUnconfirmedError {
    if (publication?.retiredStoppedFor(this)) return new ProviderDispatchUnconfirmedError(cause);
    const error = this.#providerDispatchUncertainty ?? (cause instanceof ProviderDispatchUnconfirmedError ? cause : new ProviderDispatchUnconfirmedError(cause));
    this.#providerDenial = {kind:'intrinsic',error};
    return error;
  }
  /** Canonical deny-only provider-effect admission; viewer attachment is separate. */
  private _providerEffectsAdmitted(): boolean {return this.#employeeRecoveryHold===undefined && this.#providerDispatchUncertainty === undefined && this.#terminalInputUncertainty === undefined && initialLaunchAdmitted(this);}
  private _assertProviderEffectAdmission(): void {
    if (!this._providerEffectsAdmitted()) throw this.#providerDispatchUncertainty ?? this.#terminalInputUncertainty ??
      new Error(this.#employeeRecoveryHold?'Employee recovery requires original settlement before another provider start':
        'Initial launch protocol changed; no new provider was admitted');
  }
  /** Read-only denial before owner configuration or restart preparation. This
   * never retires an intent or grants another provider dispatch. */
  assertRestartCliPreflight(): void {
    // Keep the original live dispatch failure, including its cause and identity.
    // Saved history is denial data; it cannot relabel an unconfirmed effect.
    if (this.#providerDenial?.kind === 'intrinsic') throw this.#providerDenial.error;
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
    if (this._workerAttachOnly) throw new WorkerViewerProviderLaunchError();
  }
  #workspaceHookEvidence: {configuration: 'fenced' | 'legacy-attachment' | 'opted-out'}
    | {configuration: 'preparing' | 'prepared'; generation: string} = {configuration: 'fenced'};
  #workspaceHookEpoch = 0;
  #hookStartAttempt?: HookStartAttempt;

  /** Configuration evidence only; no provider-readiness or hook-emission claim. */
  get workspaceHookConfiguration(): WorkspaceHookConfiguration {
    const configuration = this.#workspaceHookEvidence.configuration;
    return configuration === 'prepared' || configuration === 'opted-out' ? configuration : 'unknown';
  }

  /** Admission precedes every report effect; an unknown owned start is never a legacy attachment. */
  admitHookReport(value: unknown): 'refused' | 'legacy-attachment' | 'preparing' | 'current' | 'supervised' {
    if (this._isStopped || this._closing || !this._existingProviderObservationAdmitted()) return 'refused';
    const capability = getCli(this.mode)?.capabilities.hooks;
    if (capability === 'supervised') return 'supervised';
    if (capability !== 'always') return 'refused';
    const evidence = this.#workspaceHookEvidence;
    switch (evidence.configuration) {
      case 'legacy-attachment': return 'legacy-attachment';
      case 'preparing': return value === evidence.generation ? 'preparing' : 'refused';
      case 'prepared': return value === evidence.generation ? 'current' : 'refused';
      case 'fenced':
      case 'opted-out': return 'refused';
    }
  }

  /** A prompt may authorize input only to the same provider epoch and Session object. */
  captureApprovalProviderLease(currentOwner: () => boolean = () => true): SessionProviderLease | undefined {
    const evidence = this.#workspaceHookEvidence;
    if (this._isStopped || this._closing || !this._existingProviderObservationAdmitted() || (evidence.configuration !== 'prepared'
      && evidence.configuration !== 'legacy-attachment' && getCli(this.mode)?.capabilities.hooks !== 'supervised')) return;
    const epoch = this.#workspaceHookEpoch;
    const mode = this.mode;
    const originalOwner = this.owner;
    return issueSessionProviderLease(this, () => !this._isStopped && !this._closing
      && this._existingProviderObservationAdmitted() && this.#workspaceHookEpoch === epoch && this.mode === mode && this.owner === originalOwner && currentOwner(), originalOwner, epoch);
  }

  private _invalidateWorkspaceHooks(): void {
    this.#workspaceHookEpoch++;
    this.#workspaceHookEvidence = {configuration: 'fenced'};
    this.emit('workspaceHookGenerationChanged');
  }

  private _launchEnvOverrides(): Record<string, string> {
    // The reserved value outranks caller overrides and is never stored in them.
    return {...this._envOverrides, REVERIE_HOOK_GENERATION: 'generation' in this.#workspaceHookEvidence
      ? this.#workspaceHookEvidence.generation : ''};
  }

  private _sealWorkspaceHooks(configuration: WorkspaceHookConfiguration, exported: boolean): void {
    const evidence = this.#workspaceHookEvidence;
    if (evidence.configuration === 'legacy-attachment') return;
    this.#workspaceHookEvidence = configuration === 'prepared' && exported && evidence.configuration === 'preparing'
      ? {configuration: 'prepared', generation: evidence.generation}
      : {configuration: configuration === 'opted-out' ? 'opted-out' : 'fenced'};
  }

  private _hookStartCurrent(): boolean {
    const attempt = this.#hookStartAttempt;
    return !this._isStopped && !this._closing && (!attempt || (attempt.mode === this.mode
      && (attempt.operation ? attempt.operation.current() : attempt.initialEpoch === this.#workspaceHookEpoch)));
  }

  /** Stage private env without revoking a provider that is still working during preparation. */
  private _stageProviderHookDispatch(configuration: WorkspaceHookConfiguration,
    authority: () => boolean, eligible: () => boolean = authority, viewerOnly = false): HookProviderDispatch {
    const initialEpoch = this.#workspaceHookEpoch;
    const mode = this.mode;
    const generation = configuration === 'prepared' && !viewerOnly && !this._remote && (!this._docker || !!this._dockerContinuationLaunch)
      ? uuidv4() : undefined;
    let phase: {state: 'staged'} | {state: 'dispatched'; epoch: number; handoff: 'pending' | 'adopted'}
      | {state: 'refused' | 'failed' | 'succeeded'; epoch: number} = {state: 'staged'};
    const originalMux = this._mux, originalSubject = this._muxSession;
    let identity = originalSubject ? this._captureMuxSessionIdentity() : undefined;
    const contextCurrent = () => authority() && (viewerOnly || this._providerEffectsAdmitted()) && !this._closing && !this._isStopped && mode === this.mode
      && this._mux === originalMux
      && (phase.state === 'staged' ? initialEpoch : phase.epoch) === this.#workspaceHookEpoch;
    const current = () => contextCurrent() && (identity ? identity.current() : !originalSubject);
    if (this.#lastProviderLaunch && !this.#lastProviderLaunch.owns(this)) throw new Error('Original launch owner changed');
    const resourceLaunch = this._workerResourceLaunch;
    const configurationSnapshot = this._providerLaunchConfiguration();
    const protocolCurrent = captureLaunchProtocolAdmission(mode);
    const socket = process.env.REVERIE_WORKER_SOCKET;
    const configurationCurrent = () => protocolCurrent() && configurationSnapshot === this._providerLaunchConfiguration()
      && this._workerResourceLaunch === resourceLaunch && socket === process.env.REVERIE_WORKER_SOCKET;
    const transport: ProviderLaunchTransport = this._workerResourceLaunch ? 'protected-resource' :
      this._remote ? 'remote' : this._docker ? 'docker' : socket ? 'native-ordinary' : this._useMux ? 'local-mux' : 'local-pty';
    const publication = viewerOnly ? undefined : this.#providerLaunchStore.stageProviderLaunch(this, {
      transport, brokerSocket: socket,
      current: () => current() && configurationCurrent(),
      snapshot: () => this.toPersistedState(),
    });
    return {
      publication,
      envOverrides: {...this._envOverrides, REVERIE_HOOK_GENERATION: generation ?? ''},
      onDispatch: () => {
        if (phase.state !== 'staged') throw new Error('Session launch dispatch was already settled');
        if (!current() || !eligible()) {phase = {state: 'refused', epoch: initialEpoch}; throw new Error('Session launch generation changed');}
        publication?.claim();
        if (publication) this.#lastProviderLaunch = publication;
        const epoch = viewerOnly ? initialEpoch : initialEpoch + 1;
        phase = {state: 'dispatched', epoch, handoff: 'pending'};
        if (!viewerOnly) this._invalidateWorkspaceHooks();
        if (!current()) throw new Error('Session launch generation changed');
        if (generation) this.#workspaceHookEvidence = {configuration: 'preparing', generation};
      },
      adoptCreatedMuxSession: (subject) => {
        const refused = () => viewerOnly ? new MuxMutationRefusedError('changed')
          : this._holdUnconfirmedProvider(new Error('The original mux creation result was not confirmed'));
        if (phase.state !== 'dispatched' || phase.handoff !== 'pending' || !contextCurrent() || !configurationCurrent()
          || typeof subject !== 'object' || subject === null || this._muxSession !== originalSubject
          || !originalMux || originalMux.getSession?.(this.id) !== subject
          || subject.sessionId !== this.id || subject.owner !== this.owner || subject.mode !== mode
          || subject.workingDir !== this.workingDir || !isDeepStrictEqual(subject.remote, this._remote)
          || !isDeepStrictEqual(subject.docker, this._docker)) throw refused();
        // Only the result of this dispatched creation may replace the selected
        // row. The row itself supplies no native readiness or execution permit.
        this._muxSession = subject;
        identity = this._captureMuxSessionIdentity();
        if (!identity?.current()) throw refused();
        phase = {...phase, handoff: 'adopted'};
      },
      attempted: () => publication?.fenced === true || phase.state === 'dispatched' || phase.state === 'failed' || phase.state === 'succeeded',
      providerAttempted: () => !viewerOnly && (publication?.fenced === true || phase.state === 'dispatched' || phase.state === 'failed' || phase.state === 'succeeded'),
      current,
      settle: (success) => {
        publication?.settle(success);
        if (phase.state !== 'staged' && phase.state !== 'dispatched') return phase.state === 'succeeded';
        if (phase.state === 'staged') {
          // A known refusal made no dispatch. An adapter claiming success without
          // this boundary supplies no proof of what actually ran.
          if (success) this._invalidateWorkspaceHooks();
          phase = {state: success ? 'failed' : 'refused', epoch: this.#workspaceHookEpoch};
          return false;
        }
        if (!success || !current()) {
          if (!viewerOnly && phase.epoch === this.#workspaceHookEpoch) this._invalidateWorkspaceHooks();
          phase = {state: 'failed', epoch: this.#workspaceHookEpoch};
          return false;
        }
        if (!viewerOnly) this._sealWorkspaceHooks(configuration, generation !== undefined);
        phase = {state: 'succeeded', epoch: this.#workspaceHookEpoch};
        return true;
      },
    };
  }

  private _stageStartHookDispatch(): HookProviderDispatch {
    const attempt = this.#hookStartAttempt;
    if (this.#dockerContinuationView) this._requireDockerContinuationView();
    else this._assertProviderEffectAdmission();
    if (!attempt || !this._hookStartCurrent()) throw new Error('Session launch generation changed');
    if (attempt.operation?.attempted()) throw new Error('A provider dispatch is already unsettled');
    const operation = this._stageProviderHookDispatch(attempt.configuration,
      () => this.#hookStartAttempt === attempt && this.mode === attempt.mode && (!this.#dockerContinuationView || this.dockerContinuationViewCurrent),
      undefined, this._workerAttachOnly || this._remote?.owned === false || (!!this._docker?.continuation&&!this._dockerContinuationLaunch));
    attempt.operation = operation;
    return operation;
  }
  private _muxDispatchOptions(dispatch: HookProviderDispatch) {
    const notify = () => {
      dispatch.onDispatch();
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
  private async _withWorkspaceHookStart(start: () => Promise<void>): Promise<void> {
    if (!initialLaunchAdmitted(this)) throw new Error('Initial launch protocol changed; no new provider was admitted');
    if (this.#hookStartAttempt) throw new Error('Session launch is already in progress');
    const preparation = this.#workspaceHookPreparation;
    this.#workspaceHookPreparation = undefined;
    const attempt: HookStartAttempt = {
      configuration: this.#dockerContinuationView ? (this._requireDockerContinuationView(),this.#workspaceHookEvidence.configuration === 'opted-out' ? 'opted-out' : 'prepared') : this._dockerContinuationLaunch && getCli(this.mode)?.capabilities.hooks==='always'
        ? (this._dockerContinuationLaunch.requireFor(this),'prepared')
        : consumeWorkspaceHookPreparation(preparation,this.workingDir),
      mode: this.mode,
      initialEpoch: this.#workspaceHookEpoch,
    };
    this.#hookStartAttempt = attempt;
    try {
      await start();
      if (this.#retiredStartAttempts.has(attempt)) throw new Error('Original provider launch was stopped');
      const operation = attempt.operation;
      if (operation?.providerAttempted()) await this._confirmWorkerLaunchPane(() => operation.current());
      if (attempt.operation && !attempt.operation.settle(true)) {
        if (attempt.operation.providerAttempted())
          throw this._holdUnconfirmedProvider(undefined, attempt.operation.publication);
        throw new Error('Terminal attachment outcome is unconfirmed');
      }
      if (attempt.operation?.providerAttempted() && !completeInitialLaunchAdmission(this))
        throw this._holdUnconfirmedProvider(undefined, attempt.operation.publication);
    } catch (error) {
      if (this.#retiredStartAttempts.has(attempt)) throw error;
      const attempted = attempt.operation?.providerAttempted();
      attempt.operation?.settle(false);
      if (attempted) throw this._holdUnconfirmedProvider(error, attempt.operation?.publication);
      if (!this.#dockerContinuationView) this._assertProviderEffectAdmission();
      throw error;
    } finally {
      if (this.#hookStartAttempt === attempt) this.#hookStartAttempt = undefined;
    }
  }

  private readonly _workerAttachOnly: boolean;
  private readonly _workerResourceLaunch?: ResourceWorkerLaunch;

  // Claude CLI effort level — injected as a `--settings` soft default at spawn so the
  // user can still switch in-session via /effort (incl. ultracode). Never carried as
  // the CLAUDE_CODE_EFFORT_LEVEL env var, which would hard-lock the session.
  private _effort: EffortLevel | undefined;

  // Claude advisor model (code.claude.com/docs/en/advisor), merged into the same launch
  // `--settings` JSON as ultracode, never the `--advisor` flag (which exits on a refused
  // pairing). A soft default: /advisor still switches or disables it in-session.
  private _advisorModel: string | undefined;

  // Custom Model Endpoint Profiles (docs/custom-model-endpoints-plan.md). `envKeys`,
  // `configDir` and `launchModel` are internal bookkeeping ONLY (never surfaced via
  // toState()/the customModel getter): they are what setCustomModel() needs to undo a
  // previous injection (remove exactly the env keys it added, delete a previous isolated
  // config dir) without guessing what it once wrote. Persisted disk-only (`__customModel`).
  private _customModel: CustomModelBookkeeping | undefined;

  // Env keys a retired custom-model selection injected that the NEXT respawn must
  // `tmux setenv -u`. Deleting a key from `_envOverrides` alone does nothing to the
  // tmux session, which keeps every `setenv` and hands it to `respawn-pane`, so the
  // relaunched CLI would come back still pointed at the old endpoint (measured, see
  // TmuxManager.applyEnvOverrides). Drained after a successful respawn.
  private _pendingEnvUnsets = new Set<string>();

  // tmux history-limit (scrollback lines) allocated when this session's pane is created.
  private readonly _tmuxHistoryLimit: number;

  // Remote execution metadata, present when this session runs over SSH through local tmux.
  private readonly _remote?: SessionRemote;

  // Docker execution metadata, present when this session runs inside a container via
  // local tmux + `docker exec`. The container is per-CASE (shared by sibling sessions).
  private readonly _docker?: SessionDocker;
  private _dockerContinuationLaunch?: DockerEmployeeProviderLaunch;

  // Owning username in multi-user mode (undefined in single-user). Stamped at create
  // from req.authUser and round-tripped through recovery like _remote/_docker.
  private _owner?: string;

  // The session that spawned this one (tab lineage lines). Resolved by the create
  // route before it reaches here, so this is always either an id that existed at
  // create time or undefined. Decoration only — see SessionState.parentSessionId.
  private readonly _parentSessionId?: string;

  // Session color for visual differentiation
  private _color: import('./types.js').SessionColor = 'default';

  // Store handler references for cleanup (prevents memory leaks)
  private _taskTrackerHandlers: {
    taskCreated: (task: BackgroundTask) => void;
    taskUpdated: (task: BackgroundTask) => void;
    taskCompleted: (task: BackgroundTask) => void;
    taskFailed: (task: BackgroundTask, error: string) => void;
  } | null = null;

  private _ralphHandlers: {
    loopUpdate: (state: RalphTrackerState) => void;
    todoUpdate: (todos: RalphTodoItem[]) => void;
    completionDetected: (phrase: string) => void;
    statusBlockDetected: (block: import('./types.js').RalphStatusBlock) => void;
    circuitBreakerUpdate: (status: import('./types.js').CircuitBreakerStatus) => void;
    exitGateMet: (data: { completionIndicators: number; exitSignal: boolean }) => void;
  } | null = null;

  // Bash tool tracking (file paths for live log viewing)
  private _bashToolParser: BashToolParser;
  private _bashToolHandlers: {
    toolStart: (tool: ActiveBashTool) => void;
    toolEnd: (tool: ActiveBashTool) => void;
    toolsUpdate: (tools: ActiveBashTool[]) => void;
  } | null = null;

  // Task descriptions parsed from terminal output — delegated to SessionTaskCache

  // Throttle expensive PTY processing (Ralph, bash parser, task descriptions)
  // Accumulates clean data between processing windows to avoid running regex on every chunk
  private _lastExpensiveProcessTime: number = 0;
  private _pendingCleanData: string = '';
  private _expensiveProcessTimer: NodeJS.Timeout | null = null;
  private static readonly EXPENSIVE_PROCESS_INTERVAL_MS = 150; // Process at most every 150ms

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
      /** Restored wall-clock ms of the pane's last output (recovery only; see `_wireActivityAt`). */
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
    // Backend placement is exclusive: an explicit Docker binding never becomes
    // a host-native viewer because another deployment endpoint is configured.
    this._workerBacked = !config.docker && !config.remote && Boolean(process.env.REVERIE_WORKER_SOCKET);

    // Default error handler prevents unhandled 'error' events from crashing the process.
    // Server attaches its own handler after construction — this is a safety net for the gap.
    this.on('error', (err) => {
      console.error(`[Session] Unhandled error event:`, err);
    });

    this.id = config.id || uuidv4();
    this._workerAttachOnly = config.workerAttachOnly === true;
    this._viewerInputHeld = (this._workerBacked || !!config.docker?.continuation) && config.viewerInputHeld === true;
    this._workerResourceLaunch = config.workerResourceLaunch;
    if (config.providerDispatchHeld === true) this._holdUnconfirmedProvider();
    if (config.terminalInputHeld === true) this.#terminalInputUncertainty = new TerminalInputUnconfirmedError();
    this.workingDir = config.workingDir;
    this.#workspaceHookPreparation = config.workspaceHookPreparation;
    this.createdAt = config.createdAt || Date.now();
    this._mode = config.mode || 'claude';
    this.subscriptionProfile = config.subscriptionProfile;
    this._runtimeThreads = { ...config.runtimeThreads };
    this._name = config.name || '';
    this._nameSource =
      config.nameSource ?? (!this._name || isGeneratedSessionName(this._name) ? 'placeholder' : 'manual');
    this._acceptsPrompts = getCli(this.mode)?.capabilities.startMode !== 'shell';
    this._resumeSessionId = config.resumeSessionId;
    // NOW, not `createdAt`: recovery passes the ORIGINAL creation time of a
    // days-old tmux session, and seeding last-activity from it would report a
    // freshly re-attached pane as having been silent for days, which the idle
    // confirmation reads as "already quiet". For a genuinely new session the
    // two are the same instant.
    this._lastActivityAt = Date.now();
    // The WIRE copy of the stamp is allowed to be older: recovery threads the
    // previous run's value so a restart does not flatten the home screens'
    // most-recently-quiet ordering (every stamp otherwise resets to boot time,
    // and the attach repaint re-bumps the rest within the same second). The
    // settle window in _markActivity() carries the restored value through that
    // repaint; the private stamp above stays boot-anchored because the idle
    // confirmation reads it as "how long has the pane been quiet".
    this._wireActivityAt = config.lastActivityAt || Date.now();
    this._wireActivitySettleUntil = config.lastActivityAt ? Date.now() + WIRE_ACTIVITY_SETTLE_MS : 0;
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
    this._claudeSessionId =
      config.resumeSessionId ||
      config.ompConfig?.resumeSessionId ||
      config.codexConfig?.resumeSessionId ||
      resumeAlias(config as Parameters<typeof resumeAlias>[0]) ||
      this.id;
    // Restored from state.json on boot recovery. start() resets _claudeSessionId
    // to the launch id even when re-attaching to a mux session whose CLI has
    // moved on (a `/clear` before the restart), so this anchor is what lets the
    // response viewer re-derive the live conversation without waiting for the
    // user to type again.
    this._lastSubmitAt = config.lastSubmitAt ?? 0;
    // Restored chain: its tail is the conversation the CLI was actually on when
    // the server stopped, which outranks the launch id seeded just above. The
    // FIRST-HAND flag is deliberately NOT restored — a persisted claim is not a
    // fact, so the pane re-earns the guess-free path from its next hook.
    this._claudeSessionChain = Array.isArray(config.claudeSessionChain) ? [...config.claudeSessionChain] : [];
    const restoredConversation = this._claudeSessionChain[this._claudeSessionChain.length - 1];
    if (restoredConversation) this._claudeSessionId = restoredConversation;
    this._claudeSessionIdPending = !config.remote && config.claudeSessionIdPending === true &&
      getCli(this.mode)?.launch.resumeSelection === 'claude-transcript';
    if (this._claudeSessionIdPending) this._claudeSessionId = null;
    this._mux = config.mux || null;
    this._useMux = config.useMux ?? (this._mux !== null && this._mux.isAvailable());
    this._muxSession = config.muxSession || null;
    // Actual restore/attach metadata, never a serialized hook-readiness claim.
    if (config.muxSession || config.discoveredMuxSession || config.workerAttachOnly
      || (config.remote?.owned === false && config.remote.remoteSessionName))
      this.#workspaceHookEvidence = {configuration: 'legacy-attachment'};

    // Apply Nice priority configuration if provided
    if (config.niceConfig) {
      this._niceConfig = { ...config.niceConfig };
    }

    // Apply model override if provided
    if (config.model) {
      this._model = config.model;
    }

    // Apply Claude CLI permission mode
    if (config.claudeMode) {
      this._claudeMode = config.claudeMode;
    }
    if (config.allowedTools) {
      this._allowedTools = config.allowedTools;
    }

    // Apply OpenCode configuration
    if (config.openCodeConfig) {
      this._openCodeConfig = config.openCodeConfig;
    }

    // Apply Codex configuration
    if (config.codexConfig) {
      this._codexConfig = config.codexConfig;
    }

    // Apply Gemini configuration
    if (config.geminiConfig) {
      this._geminiConfig = config.geminiConfig;
    }

    // Apply Antigravity configuration
    if (config.antigravityConfig) {
      this._antigravityConfig = config.antigravityConfig;
    }

    // Apply Pi configuration
    if (config.piConfig) {
      this._piConfig = config.piConfig;
    }
    // Apply OMP configuration
    if (config.ompConfig) {
      this._ompConfig = config.ompConfig;
    }

    // Apply DeepSeek Harness configuration
    if (config.deepSeekConfig) {
      this._deepSeekConfig = config.deepSeekConfig;
    }

    // Apply Grok configuration
    if (config.grokConfig) {
      this._grokConfig = config.grokConfig;
    }

    // Apply env overrides (exported at spawn, not persisted to disk).
    // Legacy migration: pre-0.7.2 carried effort as the CLAUDE_CODE_EFFORT_LEVEL env var,
    // which hard-locks /effort switching. Extract it into _effort (--settings soft default)
    // and never export it as an env var again. Explicit config.effort wins over legacy.
    if (config.envOverrides && Object.keys(config.envOverrides).length > 0) {
      const { CLAUDE_CODE_EFFORT_LEVEL: legacyEffort, ...restOverrides } = config.envOverrides;
      this._envOverrides = Object.keys(restOverrides).length > 0 ? restOverrides : undefined;
      if (legacyEffort && isEffortLevel(legacyEffort)) {
        this._effort = legacyEffort;
      }
    }
    if (
      this.subscriptionProfile?.provider === 'openai' &&
      getCli(this.mode)?.capabilities.customModelInjection.kind === 'configContentEnv'
    ) {
      this._envOverrides ??= {};
      this._envOverrides.OPENCODE_CONFIG_CONTENT ??= JSON.stringify({ model: 'openai/gpt-5.4' });
    }
    const contentKey = getCli(this.mode)?.env.configContentVar;
    if (contentKey) {
      const content = cliConfigContent(this._openCodeConfig, this._envOverrides?.[contentKey]);
      if (content) this._envOverrides = { ...this._envOverrides, [contentKey]: content };
    }
    if (config.effort && isEffortLevel(config.effort)) {
      this._effort = config.effort;
    }
    if (isAdvisorModel(config.advisorModel)) {
      this._advisorModel = config.advisorModel;
    }
    this._tmuxHistoryLimit = config.tmuxHistoryLimit ?? DEFAULT_TMUX_HISTORY_LIMIT;
    this._remote = config.remote;
    this._docker = config.docker;
    this._owner = config.owner;
    this._discoveredMuxSession = config.discoveredMuxSession === true;
    // Restored so a record that says the agent exited survives a server restart
    // rather than being blanked by the first persist after boot. It runs here
    // because the scoping reads `_remote`, `_docker` and the mux fields, all of
    // which are set by now. It is a claim about a pane this process has not
    // looked at yet, so every path that starts or re-attaches a pane drops it
    // (see `_setupOrAttachMuxSession`) and the pane-exit watcher's own tick
    // replaces it with a first-hand reading. NOT the stats collector, which a
    // browser panel arms and disarms — see `startPaneExitWatcher`.
    this.setPaneExit(config.paneExit);
    this._reportedModel = restoredReportedModel(config.displayModel) ?? null;
    // Last prompt-cache report, restored so the Session Options readout is not blank until
    // the pane's next statusline render. The readout is time-aware, so a value whose expiry
    // has passed renders as cold rather than stale-warm. Set directly, not via
    // setPromptCache, so recovery does not re-stamp a compaction it did not just observe.
    this._promptCache = config.promptCache ?? null;
    // Never self-parent: a session pointing at itself would draw a zero-length
    // lineage arc under its own tab. Only reachable via the recovery path, where
    // both the id and the saved parent come from disk.
    this._parentSessionId = config.parentSessionId === this.id ? undefined : config.parentSessionId;
    if (config.attachmentHistory && config.attachmentHistory.length > 0) {
      this.restoreAttachmentHistory(config.attachmentHistory);
    }

    // Initialize task tracker and forward events (store handlers for cleanup)
    this._taskTracker = new TaskTracker();
    this._taskTrackerHandlers = {
      taskCreated: (task) => this.emit('taskCreated', task),
      taskUpdated: (task) => this.emit('taskUpdated', task),
      taskCompleted: (task) => this.emit('taskCompleted', task),
      taskFailed: (task, error) => this.emit('taskFailed', task, error),
    };
    this._taskTracker.on('taskCreated', this._taskTrackerHandlers.taskCreated);
    this._taskTracker.on('taskUpdated', this._taskTrackerHandlers.taskUpdated);
    this._taskTracker.on('taskCompleted', this._taskTrackerHandlers.taskCompleted);
    this._taskTracker.on('taskFailed', this._taskTrackerHandlers.taskFailed);

    // Initialize Ralph tracker and forward events (store handlers for cleanup)
    this._ralphTracker = new RalphTracker();
    this._ralphHandlers = {
      loopUpdate: (state) => this.emit('ralphLoopUpdate', state),
      todoUpdate: (todos) => this.emit('ralphTodoUpdate', todos),
      completionDetected: (phrase) => this.emit('ralphCompletionDetected', phrase),
      statusBlockDetected: (block) => this.emit('ralphStatusBlockDetected', block),
      circuitBreakerUpdate: (status) => this.emit('ralphCircuitBreakerUpdate', status),
      exitGateMet: (data) => this.emit('ralphExitGateMet', data),
    };
    this._ralphTracker.on('loopUpdate', this._ralphHandlers.loopUpdate);
    this._ralphTracker.on('todoUpdate', this._ralphHandlers.todoUpdate);
    this._ralphTracker.on('completionDetected', this._ralphHandlers.completionDetected);
    this._ralphTracker.on('statusBlockDetected', this._ralphHandlers.statusBlockDetected);
    this._ralphTracker.on('circuitBreakerUpdate', this._ralphHandlers.circuitBreakerUpdate);
    this._ralphTracker.on('exitGateMet', this._ralphHandlers.exitGateMet);

    // Initialize Bash tool parser and forward events (store handlers for cleanup)
    this._bashToolParser = new BashToolParser({ sessionId: this.id, workingDir: this.workingDir });
    this._bashToolHandlers = {
      toolStart: (tool) => this.emit('bashToolStart', tool),
      toolEnd: (tool) => this.emit('bashToolEnd', tool),
      toolsUpdate: (tools) => this.emit('bashToolsUpdate', tools),
    };
    this._bashToolParser.on('toolStart', this._bashToolHandlers.toolStart);
    this._bashToolParser.on('toolEnd', this._bashToolHandlers.toolEnd);
    this._bashToolParser.on('toolsUpdate', this._bashToolHandlers.toolsUpdate);

    // Initialize auto-compact/auto-clear automation and forward events
    this._autoOps = new SessionAutoOps({
      writeCommand: (cmd) => this.writeViaMux(cmd),
      isWorking: () => this._isWorking,
      isStopped: () => this._isStopped,
      getTotalTokens: () => this._totalInputTokens + this._totalOutputTokens,
      getSessionId: () => this.id,
    });
    this._autoOps.on('autoCompact', (data) => this.emit('autoCompact', data));
    this._autoOps.on('autoClear', (data) => {
      // Reset token counts on clear
      this._totalInputTokens = 0;
      this._totalOutputTokens = 0;
      this.emit('autoClear', data);
    });
    this._autoOps.on('limitPauseScheduled', (data) => this.emit('limitPauseScheduled', data));
    this._autoOps.on('limitResume', (data) => this.emit('limitResume', data));
    this._autoOps.on('limitResumeCancelled', (data) => this.emit('limitResumeCancelled', data));

    // On unless REVERIE_CAPACITY_RETRY=0. It only ever acts on a Codex composer, whatever the mode is now.
    if (process.env.REVERIE_CAPACITY_RETRY !== '0') {
      this._capacityRetry = new CapacityRetry({
        capture: () => (this._mux && this._muxSession ? this._mux.capturePaneText?.(this._muxSession.muxName, undefined, { escapes: true }) : null),
        glyph: () => getCli(this.mode)?.capabilities.workDetect?.promptGlyph ?? '',
        isWorking: () => this._isWorking,
        isStopped: () => this._isStopped,
        // A plan move that pauses retries mid-write (during paste settlement) also fences that write's pending Enter.
        send: async (prompt) => {
          this._capacityTextPending = true;
          let unsent = false;
          try {
            return await this.writeViaMux(`${prompt}\r`, { requireEmptyComposer: true, capacityRetry: true,
              writeGate: () => !this._capacityRetry?.paused, onTypedUnsent: () => { unsent = true; } });
          } finally {
            // Fenced after typing: the text stays (never cleared, never typed again) and keeps later writes off it.
            this._capacityTextPending = unsent;
            if (unsent) console.log(`[Session ${this.id.slice(0, 8)}] capacity retry: "${prompt}" typed, Enter withheld (a plan move took the composer); left unsent, not retried`);
          }
        },
        onEvent: (event) => this.emit('capacityRetry', event),
        log: (message) => console.log(`[Session ${this.id.slice(0, 8)}] ${message}`),
      });
    }
    this.#providerLaunchStore = config.publicationStore ?? getStore();
    if (this.#providerLaunchStore.providerLaunchHeldFor(this)) {
      if (!this.#providerDenial) this.#providerDenial = {kind:'loaded-intent',error:new ProviderDispatchUnconfirmedError()};
    }
  }

  get status(): SessionStatus {
    return this._status;
  }

  get currentTaskId(): string | null {
    return this._currentTaskId;
  }

  get pid(): number | null {
    return this._pid;
  }

  get terminalBuffer(): string {
    return this._terminalBuffer.value;
  }

  get terminalBufferLength(): number {
    return this._terminalBuffer.length;
  }

  get textOutput(): string {
    return this._textOutput.value;
  }

  get errorBuffer(): string {
    return this._errorBuffer;
  }

  get lastActivityAt(): number {
    return this._wireActivityAt;
  }

  /**
   * Stamp activity NOW. The private stamp (idle detection's "how long has the
   * pane been quiet") always moves; the wire stamp holds its restored value
   * through the post-recovery attach-repaint window unless the activity is a
   * real action (input, task assignment, respawn), which always writes through.
   */
  private _markActivity(realAction = false): void {
    this._lastActivityAt = Date.now();
    if (realAction || Date.now() >= this._wireActivitySettleUntil) {
      this._wireActivityAt = this._lastActivityAt;
      this._wireActivitySettleUntil = 0;
    }
  }

  get claudeSessionId(): string | null {
    return this._claudeSessionId;
  }

  /** Selection is intentionally unknown until the actual provider's hook. */
  get claudeSessionIdPending(): boolean {
    return this._claudeSessionIdPending;
  }

  private _beginClaudeConversationSelection(): void {
    // An SSH pane can merely attach an existing remote CLI. Its local
    // transport lifecycle cannot establish that the provider was relaunched.
    if (this._remote || getCli(this.mode)?.launch.resumeSelection !== 'claude-transcript') return;
    this._claudeSessionIdPending = true;
    this._claudeSessionId = null;
    this._claudeSessionIdIsFirstHand = false;
    this._promptCache = null;
  }

  /**
   * True when `claudeSessionId` came from the CLI's own hook payload rather than
   * from the launch config or a history correlation. The response viewer uses it
   * to skip guessing entirely — see resolveActiveClaudeSessionIdFromHistory().
   */
  get claudeSessionIdIsFirstHand(): boolean {
    return this._claudeSessionIdIsFirstHand;
  }

  /** Conversations this pane has been on, oldest first, current last. */
  get claudeSessionChain(): readonly string[] {
    return this._claudeSessionChain;
  }

  /** Docker execution metadata when this session runs inside a container, else undefined. */
  bindDockerContinuationLaunch(owner:DockerEmployeeProviderLaunch):void {
    if(!(owner instanceof DockerEmployeeProviderLaunch)||this._dockerContinuationLaunch||!this._docker?.continuation)
      throw Error('Original unopened Docker continuation required');
    owner.requireFor(this);this._dockerContinuationLaunch=owner;
  }
  /** Only an actual Engine-owned view may attach an existing boxed provider. */
  bindDockerContinuationView(view: DockerEmployeeProviderView, mux: TerminalMultiplexer | null = this._mux): void {
    if (!(view instanceof DockerEmployeeProviderView) || this.#dockerContinuationView || this._dockerContinuationLaunch || !this._docker?.continuation || !mux || this._isStopped || this._closing || (this.providerDispatchHeld && !(this.#providerDenial?.kind === 'loaded-intent')) || this.ptyProcess || this.paneLifecycleInFlight || this._muxSession || (this._mux && this._mux !== mux))
      throw Error('Original unopened Docker provider view required');
    const hooks = view.descriptor.hooks;
    if (view.descriptor.mode !== this.mode || (hooks.kind === 'none' && (hooks.mode !== this.mode || dockerProviderHookPolicy(this.mode)?.kind !== 'none')))
      throw Error('Original Docker provider hook mode changed');
    this.#dockerContinuationView = view;
    DockerEmployeeProviderView.prototype.require.call(view, this.id, this._docker);
    this._mux = mux;
    this._useMux = true;
    this.#workspaceHookEvidence = hooks.kind === 'none' || getCli(this.mode)?.capabilities.hooks === 'none'
      ? { configuration: 'opted-out' }
      : { configuration: 'prepared', generation: hooks.generation };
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
    if (this.paneLifecycleInFlight || this._muxWritesInFlight > 0) return false;
    // A PID or wrapper never authorizes a signal. If its process is still
    // present, wait for normal exit; even a reused PID is never touched here.
    const pid = this.ptyProcess?.pid ?? this._pid;
    if (!this.ptyProcess && pid === null) return true;
    if (process.platform !== 'linux') throw Error('The old viewer process namespace is unavailable');
    const self = readFileSync('/proc/self/stat', 'utf8');
    if (Number(self.match(/^(\d+) \(/)?.[1]) !== process.pid)
      throw Error('The old viewer process namespace is unconfirmed');
    if (pid === null || !Number.isSafeInteger(pid) || pid <= 0)
      throw Error('The old viewer process identity is unavailable');
    try {
      readFileSync(`/proc/${pid}/stat`, 'utf8');
      return false;
    } catch (error) {
      if ((error as NodeJS.ErrnoException).code === 'ENOENT') return true;
      throw Error('The old viewer process state is unconfirmed');
    }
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
      if (this.paneLifecycleInFlight || this._muxWritesInFlight > 0 ||
        captured !== this.#dockerPlanLocalClient || mux !== this._mux || record !== this._muxSession ||
        (this.ptyProcess !== pty && this.ptyProcess !== null) || (!this.ptyProcess && this._pid !== null))
        throw Error('The original local source transport changed');
      if (!record || record.sessionId !== this.id || record.owner !== this.owner ||
        !isDeepStrictEqual(record.docker, this._docker))
        throw Error('The original local source placement changed');
      this.canRetireDockerPlanSourceView(proof);
    };
    current();
    if (!captured || !mux || !record) throw Error('The original local source client was not captured');
    await captured.detach(pty, mux, record, current);
    current();
    if (!this.canRetireDockerPlanSourceView(proof)) throw Error('The original local source client has not exited');
  }
  /** Denial and local metadata only: no signal, mux command or native stop. */
  retireDockerPlanSourceView(proof: unknown): void {
    if (!this.canRetireDockerPlanSourceView(proof)) throw Error('The previous Docker viewer has not exited');
    requireDockerPlanSourceRetirement(proof, this);
    this._holdUnconfirmedProvider(new Error('The original Docker plan source is retired'));
    this.holdUnconfirmedInput(new Error('The original Docker plan source is retired'));
    this._isStopped = true;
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
      recipe = this._providerLaunchConfiguration();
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
        !isDeepStrictEqual(this._providerLaunchConfiguration(), recipe) ||
        this._dockerContinuationLaunch ||
        this._remote ||
        this._workerBacked ||
        this._isStopped ||
        this._closing ||
        this._paneExit ||
        this._viewerClientLost ||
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
      !this._viewerClientLost &&
      DockerEmployeeProviderLaunch.prototype.issuedFor.call(launch, this, binding)
    );
  }
  private _requireDockerContinuationView(): void {
    if (!this.dockerContinuationViewCurrent) throw Error('Original Docker provider view changed');
  }
  private _existingProviderObservationAdmitted(): boolean {
    return !this.#providerDispatchUncertainty || ((this.#providerDenial?.kind === 'loaded-intent') && this.dockerContinuationViewCurrent)
      || this._currentProviderPresence() !== undefined;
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
    const value = this._envOverrides?.DSH_HOME;
    return value && value.trim() ? value.trim() : undefined;
  }

  /** Owning username in multi-user mode, else undefined. */
  get owner(): string | undefined {
    return this._owner;
  }

  /** The session that spawned this one (tab lineage decoration), else undefined. */
  get parentSessionId(): string | undefined {
    return this._parentSessionId;
  }

  /** Set the owning username (used by recovery to restore ownership). */
  set owner(username: string | undefined) {
    if (username !== this._owner) this._invalidateWorkspaceHooks();
    this._owner = username;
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
  adoptClaudeSessionId(newId: string, options: { firstHand?: boolean } = {}): void {
    if (!newId || (this._claudeSessionIdPending && !options.firstHand)) return;
    if (options.firstHand) {
      this._claudeSessionIdPending = false;
      this._claudeSessionIdIsFirstHand = true;
      this._recordClaudeSessionInChain(newId);
    }
    if (newId === this._claudeSessionId) return;
    this._claudeSessionId = newId;
    // The conversation itself changed (a post-/clear switch), so the old prefix's cache
    // report and its compaction baseline belong to a conversation that is gone. Drop them
    // rather than show the previous conversation's "warm until" against the new one; the
    // next statusline render repopulates. A same-id reattach returned above, untouched.
    this._promptCache = null;
  }

  /**
   * Append to the conversation chain, oldest first. A repeat of the current tail
   * is a no-op (every prompt in a conversation reports the same id), and an id
   * already in the chain moves to the tail rather than duplicating, which is
   * what a `/resume` back to an earlier conversation does.
   */
  private _recordClaudeSessionInChain(id: string): void {
    if (this._claudeSessionChain[this._claudeSessionChain.length - 1] === id) return;
    const existing = this._claudeSessionChain.indexOf(id);
    if (existing !== -1) this._claudeSessionChain.splice(existing, 1);
    this._claudeSessionChain.push(id);
    // A pane that /clears in a loop must not grow this without bound.
    if (this._claudeSessionChain.length > MAX_CLAUDE_SESSION_CHAIN) {
      this._claudeSessionChain.splice(0, this._claudeSessionChain.length - MAX_CLAUDE_SESSION_CHAIN);
    }
  }

  /** The tmux session name, if the session is running inside a mux */
  get muxName(): string | null {
    return this._muxSession?.muxName ?? null;
  }

  /**
   * True when a tmux pane's death would mean THIS session's agent has exited.
   *
   * Four shapes fail the test, and each would otherwise publish a death that is
   * not the agent's. A direct-PTY session owns no pane at all. A remote SSH
   * session's local pane holds the ssh client, whose death means a transport
   * drop OR an exit, which is the ambiguity PR #355 was about. A docker case's
   * local pane holds a `docker exec` into the container's own tmux.
   *
   * The fourth is a session rebuilt from the socket. Absent `remote`/`docker`
   * normally means "this is local", but on a discovered record it only means
   * "Reverie never found the metadata": the synthetic `restored-<fragment>` id
   * matches no `state.json` entry, so a remote session rediscovered after
   * `mux-sessions.json` was lost arrives looking local, and its next transport
   * drop would be published as an agent exit. Unproven locality fails closed.
   */
  private get paneExitApplies(): boolean {
    if (this._discoveredMuxSession) return false;
    return this._useMux && this._muxSession !== null && !this._remote && !this._docker;
  }

  /** What Reverie last observed of this pane's agent, or undefined for UNKNOWN. */
  get paneExit(): PaneExit | undefined {
    return this._paneExit ?? undefined;
  }

  /** Safety fence; restoring it grants no input or provider authority. */
  get viewerInputHeld(): boolean { return this._viewerInputHeld; }
  /** An explicit inspection request, never attached transport or provider proof. */
  get viewerInspectionRequested(): boolean {
    return this._viewerInspectionRequested && this._viewerInputHeld;
  }

  /** A worker pane observes terminal transport, not the provider inside its laptop. */
  get runtimeHealthScope(): 'provider' | 'terminal' {
    return this._workerBacked || this._remote || this._docker ? 'terminal' : 'provider';
  }

  get runtimeHealth(): 'healthy' | 'dead' | 'disconnected' | 'unknown' {
    if (!this._paneExit && !this._viewerClientLost) return 'unknown';
    return this.runtimeHealthScope === 'terminal' ? 'disconnected' : 'dead';
  }

  /** Fresh positive evidence only; unknown observations cannot authorize recovery. */
  hasDeadPane(): boolean {
    return this.paneExitApplies && !this.paneLifecycleInFlight && !this._closing &&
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
    return this._paneLifecycleOps > 0;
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
    return this._paneStartedAt;
  }

  /**
   * Mark this session as being closed, or clear the mark after a close that
   * failed. While it is set, {@link startInteractive} and {@link startShell}
   * refuse to run. A start that raced a close would otherwise launch a CLI in a
   * tmux session whose record is about to be deleted (Ark0N/Codeman#446).
   */
  markClosing(closing: boolean): void {
    this._closing = closing;
  }

  /** Run one pane start, attach or relaunch with {@link paneLifecycleInFlight} raised. */
  private async _withPaneLifecycle<T>(op: () => Promise<T>): Promise<T> {
    this._paneLifecycleOps++;
    try {
      return await op();
    } finally {
      this._paneLifecycleOps--;
      this._paneStartedAt = Date.now();
      // A start, attach or relaunch is when the CLI read its config, so it is when
      // the model that config pins is read here too.
      this._refreshConfigModel();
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
    this._viewerInputHeld = false;
    this._viewerInspectionRequested = false;
    this._viewerClientLost = false;
    this.setPaneExit(undefined);
    this._viewerInputHeld = holdInput;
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
    // A repaired outer command has not yet proved a usable viewer.
    if (this._viewerInputHeld && next === undefined) return false;
    const resolved = this.paneExitApplies ? (next ?? null) : null;
    const prev = this._paneExit;
    if (prev === resolved) return false;
    if (
      prev !== null &&
      resolved !== null &&
      prev.status === resolved.status &&
      prev.signal === resolved.signal &&
      prev.at === resolved.at
    ) {
      return false;
    }
    this._paneExit = resolved;
    return true;
  }

  /**
   * True when this session's PTY is a tmux client rather than the program itself.
   * Read by the replay-side alt-screen strip, which must apply the same
   * `useMux` gate as the live strip (isMuxAltScreenOnlyStripMode, isMuxMouseStripMode).
   */
  get usesMux(): boolean {
    return this._useMux;
  }

  get totalCost(): number {
    return this._totalCost;
  }

  get messages(): ClaudeMessage[] {
    return this._messages;
  }

  get isWorking(): boolean {
    return this._isWorking;
  }

  /**
   * What the pane says is still running in the background, e.g. `1 monitor`, or null when
   * nothing is. A session with a label here has ended its turn without wanting anything
   * from the user, so a surface that would otherwise file it under "needs you" can say
   * what it is waiting for instead.
   */
  /** Footer of an open dialog that is waiting on the user (e.g. "Enter to continue · Esc to cancel"), or null. */
  get paneDialog(): string | null {
    return this._paneDialog;
  }

  get watching(): string | null {
    return this._watching;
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
    return this._promptCache;
  }

  /**
   * Replace the prompt-cache report; true when it differs from the previous one. Stamps
   * `compactedAt` when this report ENTERS the window in which Claude Code reads
   * `recacheTokensIfCold` as null: a compaction (`/compact` or its own idle compaction) or
   * a clearing of old tool results opened it, and the previous report still had a known
   * value. Claude Code closes the window on the next request (that request is the one that
   * counts as an expected rebuild), so `expectedRebuilds` never rises inside it and is not
   * read here. The stamp is carried while the window holds and dropped once it closes; a
   * first report already inside the window gets none. It is never an alert.
   */
  setPromptCache(status: PromptCacheStatus): boolean {
    const prev = this._promptCache;
    const inWindow = status.warm && status.recacheTokensIfCold == null;
    let compactedAt: number | undefined;
    if (inWindow && prev?.recacheTokensIfCold != null) {
      compactedAt = Date.now();
    } else if (inWindow && prev?.compactedAt != null) {
      compactedAt = prev.compactedAt;
    }
    // A NEW object when a stamp applies, never a mutation of the caller's parsed report: the
    // route broadcasts the STORED object, so the stamp lives here and never leaks back into the
    // parser's output (which would make the route's "broadcast the stored object" choice vacuous).
    const next = compactedAt != null ? { ...status, compactedAt } : status;
    const changed = JSON.stringify(next) !== JSON.stringify(prev);
    this._promptCache = next;
    return changed;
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
    return this._lastPromptTime;
  }

  get taskTracker(): TaskTracker {
    return this._taskTracker;
  }

  get runningTaskCount(): number {
    return this._taskTracker.getRunningCount();
  }

  get taskTree(): BackgroundTask[] {
    return this._taskTracker.getTaskTree();
  }

  get taskStats(): { total: number; running: number; completed: number; failed: number } {
    return this._taskTracker.getStats();
  }

  // Ralph tracking getters
  get ralphTracker(): RalphTracker {
    return this._ralphTracker;
  }

  get ralphLoopState(): RalphTrackerState {
    return this._ralphTracker.loopState;
  }

  get ralphTodos(): RalphTodoItem[] {
    return this._ralphTracker.todos;
  }

  get ralphTodoStats(): { total: number; pending: number; inProgress: number; completed: number } {
    return this._ralphTracker.getTodoStats();
  }

  // Bash tool tracking getters
  get bashToolParser(): BashToolParser {
    return this._bashToolParser;
  }

  get activeTools(): ActiveBashTool[] {
    return this._bashToolParser.activeTools;
  }

  get parentAgentId(): string | null {
    return this._parentAgentId;
  }

  set parentAgentId(value: string | null) {
    this._parentAgentId = value;
  }

  get childAgentIds(): string[] {
    return [...this._childAgentIds];
  }

  addChildAgentId(agentId: string): void {
    if (!this._childAgentIds.includes(agentId)) {
      this._childAgentIds.push(agentId);
    }
  }

  removeChildAgentId(agentId: string): void {
    const idx = this._childAgentIds.indexOf(agentId);
    if (idx >= 0) this._childAgentIds.splice(idx, 1);
  }

  // Nice priority config getters and setters
  get niceConfig(): NiceConfig {
    return { ...this._niceConfig };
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
    const slot = this._fullAccessConfigSlot();
    if (!slot) return false;
    const next = await withFullAccessDefault(this.mode, slot[0](), this._owner);
    if (!next) return false;
    slot[1](next);
    console.log(`[Session] ${this.id}: full-access default applied to ${getCli(this.mode)?.launch.legacyConfigField}`);
    return true;
  }

  /** Getter/setter for the config field that holds this CLI's bypass switches, if it has one. */
  private _fullAccessConfigSlot(): [() => object | undefined, (v: object) => void] | undefined {
    const field = getCli(this.mode)?.launch.legacyConfigField;
    const slots: Record<string, [() => object | undefined, (v: object) => void]> = {
      codexConfig: [() => this._codexConfig, (v) => (this._codexConfig = v as CodexConfig)],
      antigravityConfig: [() => this._antigravityConfig, (v) => (this._antigravityConfig = v as AntigravityConfig)],
      piConfig: [() => this._piConfig, (v) => (this._piConfig = v as PiConfig)],
      grokConfig: [() => this._grokConfig, (v) => (this._grokConfig = v as GrokConfig)],
      openCodeConfig: [() => this._openCodeConfig, (v) => (this._openCodeConfig = v as OpenCodeConfig)],
      deepSeekConfig: [() => this._deepSeekConfig, (v) => (this._deepSeekConfig = v as DeepSeekConfig)],
    };
    return field ? slots[field] : undefined;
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
  private _scheduleFullAccessCheck(pid: number | null | undefined, delayMs = Session.fullAccessCheckDelayMs): Promise<string[]> {
    // Worker argv lives in a separate PID namespace, like remote/Docker sessions.
    if (!pid || this._remote || this._docker || process.env.REVERIE_WORKER_SOCKET || !fullAccessByDefault()) return Promise.resolve([]);
    return new Promise((resolve) => {
      let retries = Session.fullAccessCheckRetries;
      const run = () => {
        void this._checkFullAccess(pid, retries-- > 0).then((missing) => {
          if (missing === undefined) setTimeout(run, delayMs).unref?.();
          else resolve(missing);
        }, () => resolve([]));
      };
      setTimeout(run, delayMs).unref?.();
    });
  }

  /** The missing flags, or `undefined` when no CLI process has started yet and `retry` asks to look again. */
  private async _checkFullAccess(pid: number, retry = false): Promise<string[] | undefined> {
    if (!(await canUsernameRunPrivilegedCommands(this._owner))) return [];
    const check: FullAccessCheck = checkFullAccessFlags(this.mode, pid, this._fullAccessConfigSlot()?.[0](), undefined, this._claudeMode);
    if (check.reason === 'no-cli' && retry) return undefined;
    const { missing, reason } = check;
    if (missing.length === 0) return [];
    console.warn(`[Session] ${this.id}: launched without full access (pane pid ${pid}, ${reason}, missing ${missing.join(' ')})`);
    getLifecycleLog().log({
      event: 'full_access_missing',
      sessionId: this.id,
      name: this._name,
      mode: this.mode,
      extra: { pid, missing, reason },
    });
    this.emit('fullAccessMissing', { pid, missing, reason });
    return missing;
  }

  // Note: _buildPermissionArgs removed — now using buildInteractiveArgs from session-cli-builder.ts

  /**
   * Set CPU priority configuration.
   * Note: This only affects new sessions; existing running processes won't be changed.
   */
  setNice(config: Partial<NiceConfig>): void {
    if (config.enabled !== undefined) {
      this._niceConfig.enabled = config.enabled;
    }
    if (config.niceValue !== undefined) {
      // Clamp to valid range
      this._niceConfig.niceValue = Math.max(-20, Math.min(19, config.niceValue));
    }
  }

  // Session color for visual differentiation
  get color(): import('./types.js').SessionColor {
    return this._color;
  }

  setColor(color: import('./types.js').SessionColor): void {
    const validColors = ['default', 'red', 'orange', 'yellow', 'green', 'blue', 'purple', 'pink'];
    if (validColors.includes(color)) {
      this._color = color;
    }
  }

  // Custom Model Endpoint Profiles (docs/custom-model-endpoints-plan.md) — public-safe
  // subset only (never envKeys/configDir/launchModel, the bookkeeping for setCustomModel).
  get customModel(): CustomModelSelection | undefined {
    if (!this._customModel) return undefined;
    const { endpointId, modelId, label } = this._customModel;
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
    return this._customModel ? { ...this._customModel, envKeys: [...this._customModel.envKeys] } : undefined;
  }

  /**
   * Update this session's custom-model selection and merge the endpoint's injected env
   * vars into `_envOverrides` — first UNDOING whatever the previous selection injected
   * (removing exactly those env keys), so switching endpoints, or clearing back to the
   * harness's native cloud default, never leaves a stale key behind. Synchronous and
   * side-effect-free beyond mutating state, matching `setNice`/`setColor` above — this
   * class does no file IO, so it reports the PREVIOUS `configDir` (if any) for the
   * caller to clean up on disk (custom-model-injection.ts's configDir kind).
   *
   * Keys the previous selection injected that the new one does not re-set are queued
   * for `tmux setenv -u` on the next respawn (`_pendingEnvUnsets`, threaded through
   * `_buildRespawnPaneOptions().unsetEnvKeys`): the tmux session inherits every
   * `setenv` into `respawn-pane`, so dropping them from the map alone would relaunch
   * the CLI still pointed at the old endpoint — and for the `configDir` kinds, at a
   * `HOME`/`CODEX_HOME`/`GROK_HOME` the caller has just deleted.
   */
  setCustomModel(
    next: CustomModelBookkeeping | undefined,
    envOverrides?: Record<string, string>
  ): { removedEnvKeys: string[]; previousConfigDir: string | undefined } {
    const previousConfigDir = this._customModel?.configDir;
    const removedEnvKeys: string[] = [];
    if (this._customModel) {
      for (const key of this._customModel.envKeys) {
        if (this._envOverrides) delete this._envOverrides[key];
        removedEnvKeys.push(key);
        this._pendingEnvUnsets.add(key);
      }
    }
    this._customModel = next ? { ...next, envKeys: [...next.envKeys] } : undefined;
    if (envOverrides && Object.keys(envOverrides).length > 0) {
      this._envOverrides = { ...(this._envOverrides ?? {}), ...envOverrides };
      // A key the new selection sets again does not need an unset (applyEnvOverrides
      // would set it right back anyway); keep the list to what actually goes away.
      for (const key of Object.keys(envOverrides)) this._pendingEnvUnsets.delete(key);
    }
    return { removedEnvKeys, previousConfigDir };
  }

  // Token tracking getters and setters
  get totalTokens(): number {
    return this._totalInputTokens + this._totalOutputTokens;
  }

  get inputTokens(): number {
    return this._totalInputTokens;
  }

  get outputTokens(): number {
    return this._totalOutputTokens;
  }

  /**
   * Restore token and cost values from saved state.
   * Called when recovering sessions after server restart.
   */
  restoreTokens(inputTokens: number, outputTokens: number, totalCost: number): void {
    // Sanity check: reject absurdly large individual values
    if (inputTokens > MAX_SESSION_TOKENS || outputTokens > MAX_SESSION_TOKENS) {
      console.warn(
        `[Session ${this.id}] Rejected absurd restored tokens: input=${inputTokens}, output=${outputTokens}`
      );
      return;
    }
    // Check token sum doesn't overflow MAX_SESSION_TOKENS
    if (inputTokens + outputTokens > MAX_SESSION_TOKENS) {
      console.warn(
        `[Session ${this.id}] Rejected token sum overflow: input=${inputTokens} + output=${outputTokens} = ${inputTokens + outputTokens} > ${MAX_SESSION_TOKENS}`
      );
      return;
    }
    // Reject negative values
    if (inputTokens < 0 || outputTokens < 0 || totalCost < 0) {
      console.warn(
        `[Session ${this.id}] Rejected negative restored tokens: input=${inputTokens}, output=${outputTokens}, cost=${totalCost}`
      );
      return;
    }

    this._totalInputTokens = inputTokens;
    this._totalOutputTokens = outputTokens;
    this._totalCost = totalCost;
  }

  get autoClearThreshold(): number {
    return this._autoOps.autoClearThreshold;
  }

  get autoClearEnabled(): boolean {
    return this._autoOps.autoClearEnabled;
  }

  get mode(): SessionMode {
    return this._mode;
  }

  /**
   * Point this session at another registered CLI for its NEXT launch. Nothing is restarted here: the caller restarts
   * the pane in place (restartCli) and puts the old mode back if that fails. Everything keyed to the session id
   * (identity, rooms, pin, OpenCode thread) stays, so switching back to `opencode` resumes the same thread.
   */
  setMode(mode: SessionMode): void {
    this._assertProviderEffectAdmission();
    if (!getCli(mode)) throw new Error(`No CLI registry entry for mode ${mode}`);
    this.#workspaceHookPreparation = undefined;
    this._invalidateWorkspaceHooks();
    this._mode = mode;
    if (getCli(mode)?.launch.resumeSelection !== 'claude-transcript') this._claudeSessionIdPending = false;
    this._acceptsPrompts = getCli(mode)?.capabilities.startMode !== 'shell';
    // The probed version belongs to the previous CLI.
    this._cliVersion = '';
  }

  /** Stage an owner-selected runtime. The returned rollback never serializes private environment values. */
  configureRuntime(options: {
    mode: SessionMode; selection?: SessionState['subscriptionProfile']; env: Record<string, string>;
    sourceKey: string; model?: string; effort?: string; effortField?: string; preserveRecipe?: boolean;
  }): () => void {
    this._assertProviderEffectAdmission();
    const record = this as unknown as Record<string, unknown>;
    const fields = ['_mode', '_acceptsPrompts', '_cliVersion', 'subscriptionProfile', '_envOverrides', '_customModel',
      '_model', '_effort', '_resumeSessionId', '_claudeSessionId', '_claudeSessionIdPending', '_claudeSessionIdIsFirstHand', '_claudeSessionChain', '_runtimeThreads',
      '_openCodeConfig', '_codexConfig', '_geminiConfig', '_antigravityConfig', '_piConfig', '_grokConfig', '_deepSeekConfig', '_ompConfig'];
    const before = new Map(fields.map((key) => [key, structuredClone(record[key])]));
    const pending = new Set(this._pendingEnvUnsets);
    const currentSource = this._customModel ? 'local:' + this._customModel.endpointId : 'subscription:' + (this.subscriptionProfile?.id ?? '');
    if (options.preserveRecipe) {
      // Explicit attendance/restart resolves fresh credentials for the SAME
      // stored source. It cannot rewrite launch settings or conversation pins.
      if (options.mode !== this.mode || options.sourceKey !== currentSource ||
          options.selection?.id !== this.subscriptionProfile?.id ||
          options.selection?.provider !== this.subscriptionProfile?.provider)
        throw new Error('Saved runtime source changed');
      this._envOverrides ??= {};
      for (const key of ['CODEX_HOME','CLAUDE_CONFIG_DIR','XDG_DATA_HOME','OPENCODE_CONFIG_CONTENT']) {
        delete this._envOverrides[key]; this._pendingEnvUnsets.add(key);
      }
      Object.assign(this._envOverrides, options.env);
      for (const key of Object.keys(options.env)) this._pendingEnvUnsets.delete(key);
      return () => {
        const changedKeys=Object.keys(this._envOverrides ?? {});
        for (const [key,value] of before) record[key]=value;
        this._pendingEnvUnsets=new Set([...pending,...changedKeys.filter(key=>!this._envOverrides?.[key])]);
      };
    }
    const currentKey = this.mode + ':' + currentSource;
    const currentField = getCli(this.mode)?.launch.legacyConfigField;
    const currentConfig = currentField ? record['_' + currentField] as Record<string, unknown> | undefined : undefined;
    const thread = currentConfig?.continueSession || currentConfig?.resumeSessionId || this._resumeSessionId || (this._claudeSessionId !== this.id ? this._claudeSessionId : undefined);
    if (!this._claudeSessionIdPending && typeof thread === 'string') this._runtimeThreads[currentKey] = thread;
    this.setCustomModel(undefined);
    this._envOverrides ??= {};
    for (const key of ['CODEX_HOME', 'CLAUDE_CONFIG_DIR', 'XDG_DATA_HOME', 'OPENCODE_CONFIG_CONTENT']) {
      delete this._envOverrides[key]; this._pendingEnvUnsets.add(key);
    }
    Object.assign(this._envOverrides, options.env);
    for (const key of Object.keys(options.env)) this._pendingEnvUnsets.delete(key);
    this.subscriptionProfile = options.selection;
    this.setMode(options.mode);
    const targetThread = this._runtimeThreads[options.mode + ':' + options.sourceKey];
    this._resumeSessionId = undefined;
    this._claudeSessionId = targetThread ?? this.id;
    this._claudeSessionIdPending = false;
    this._claudeSessionIdIsFirstHand = false;
    this._claudeSessionChain = targetThread ? [targetThread] : [];
    this._model = options.model;
    this._effort = options.effort as EffortLevel | undefined;
    const field = getCli(options.mode)?.launch.legacyConfigField;
    if (field) {
      const next = { ...(record['_' + field] as object ?? {}) } as Record<string, unknown>;
      delete next.continueSession; delete next.resumeSessionId; delete next.forkSession; delete next.configContent;
      next.model = options.model;
      if (options.effortField) next[options.effortField] = options.effort;
      if (targetThread) next[legacySubscriptionThreadKey(options.mode)] = targetThread;
      record['_' + field] = next;
    } else this._resumeSessionId = targetThread;
    return () => {
      const changedKeys = Object.keys(this._envOverrides ?? {});
      for (const [key, value] of before) record[key] = value;
      this._pendingEnvUnsets = new Set([...pending, ...changedKeys.filter((key) => !this._envOverrides?.[key])]);
    };
  }

  get name(): string {
    return this._name;
  }

  /** An explicit rename: the name is the user's from here on and auto-naming never touches it. */
  set name(value: string) {
    this._name = value;
    this._nameSource = 'manual';
  }

  /**
   * Names the tab after its first prompt. Only a placeholder is eligible, and
   * the session stops being one whether or not the string changed: "first
   * prompt" means the first, not "every prompt until a rename". Returns
   * whether the name changed, so the caller knows whether to persist and
   * broadcast.
   */
  applyAutoName(value: string): boolean {
    if (this._nameSource !== 'placeholder') return false;
    const name = value.trim();
    if (!name) return false;
    this._nameSource = 'auto';
    if (this._name === name) return false;
    this._name = name;
    return true;
  }

  get nameSource(): SessionNameSource {
    return this._nameSource;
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
    return this._nameSource === 'manual' ? this._name : undefined;
  }

  setAutoClear(enabled: boolean, threshold?: number): void {
    this._autoOps.setAutoClear(enabled, threshold);
  }

  get autoCompactThreshold(): number {
    return this._autoOps.autoCompactThreshold;
  }

  get autoCompactEnabled(): boolean {
    return this._autoOps.autoCompactEnabled;
  }

  get autoCompactPrompt(): string {
    return this._autoOps.autoCompactPrompt;
  }

  setAutoCompact(enabled: boolean, threshold?: number, prompt?: string): void {
    this._autoOps.setAutoCompact(enabled, threshold, prompt);
  }

  get autoResumeEnabled(): boolean {
    return this._autoOps.autoResumeEnabled;
  }

  /** When the scheduled usage-limit auto-resume fires (epoch ms), or null. */
  get autoResumeAt(): number | null {
    return this._autoOps.autoResumeAt;
  }

  /**
   * When the harness itself reported a context compaction starting (Claude Code's PreCompact hook), until it reports the
   * end (SessionStart "compact"), the turn ends or a prompt is submitted. Quiet output alone is never compaction evidence.
   * A start with no end is cleared after COMPACTING_MAX_MS by a timer that emits 'compactingChanged', so a lost end hook
   * cannot leave the state (or a client's dot) stuck.
   */
  private _compactingSince: number | null = null;
  private _compactingTimer: ReturnType<typeof setTimeout> | null = null;

  get compactingSince(): number | null {
    return this._compactingSince;
  }

  static readonly COMPACTING_MAX_MS = 15 * 60_000;

  /**
   * How often the agent's context was replaced or shortened while this office process watched: a compaction its harness
   * reported finished, a conversation it reported that is not the one it was on (a fresh launch, `/clear`, a switch to
   * another conversation), or a session start its harness reported by reading its memory brief (a CLI without office
   * hooks). Kept in memory only: a count that starts at zero after an office restart reminds nobody of anything.
   * Read by the assignment goal service (assignment-goal-service.ts), which tells the agent to reread the rules room.
   */
  private _contextReset: SessionContextReset = { count: 0, at: 0, cause: 'none', conversationAt: 0 };

  get contextReset(): SessionContextReset {
    return this._contextReset;
  }

  /** Record that the agent now works from a new or shortened context. */
  noteContextReset(cause: Exclude<SessionContextReset['cause'], 'none'>): void {
    const at = Date.now();
    const conversationAt = cause === 'compaction' ? this._contextReset.conversationAt : at;
    this._contextReset = { count: this._contextReset.count + 1, at, cause, conversationAt };
  }

  /** Record a compaction start (true) or end (false); returns whether the visible state changed. */
  noteCompaction(active: boolean): boolean {
    const before = this._compactingSince;
    const next = active ? before ?? Date.now() : null;
    this._compactingSince = next;
    if (next === null && this._compactingTimer) {
      clearTimeout(this._compactingTimer);
      this._compactingTimer = null;
    } else if (next !== null && !this._compactingTimer && !this._isStopped) {
      this._compactingTimer = setTimeout(() => {
        this._compactingTimer = null;
        if (this._compactingSince === null) return;
        this._compactingSince = null;
        this.emit('compactingChanged');
      }, Session.COMPACTING_MAX_MS);
      this._compactingTimer.unref?.();
    }
    return next !== before;
  }

  /** True while the session is paused on a Claude usage limit (auto-resume armed). */
  get isLimitPaused(): boolean {
    return this._autoOps.isLimitPaused;
  }

  setAutoResume(enabled: boolean): void {
    this._autoOps.setAutoResume(enabled);
    // Users typically enable this WHILE a session already sits paused — the
    // limit footer won't reprint on its own, so scan the recent buffer once.
    // Only a future reset time counts: stale scrollback must not arm a resume.
    if (enabled && !isExternalCliMode(this.mode)) {
      const tail = this._terminalBuffer.value.slice(-8192).replace(ANSI_ESCAPE_PATTERN_FULL, '');
      const detection = detectUsageLimitPause(tail);
      if (detection && detection.resetAt > Date.now()) {
        this._autoOps.processCleanData(tail);
      }
    }
  }

  /** Restore auto-resume state (and a pending schedule) after Reverie restart. */
  restoreAutoResume(enabled: boolean, resumeAt?: number): void {
    this._autoOps.restoreAutoResume(enabled, resumeAt);
  }

  get imageWatcherEnabled(): boolean {
    return this._imageWatcherEnabled;
  }

  set imageWatcherEnabled(enabled: boolean) {
    this._imageWatcherEnabled = enabled;
  }

  /** Whether this session is pinned to the top of the session manager (COD-139). */
  get pinned(): boolean {
    return this._pinned;
  }

  /** When the session was pinned (epoch ms), or null when unpinned. */
  get pinnedAt(): number | null {
    return this._pinnedAt;
  }

  /**
   * Set pin state (COD-139). Pinning stamps pinnedAt with now so the pinned
   * group orders most-recently-pinned first; unpinning clears it. Idempotent:
   * re-pinning an already-pinned session refreshes its pinnedAt.
   */
  setPinned(pinned: boolean): void {
    this._pinned = pinned;
    this._pinnedAt = pinned ? Date.now() : null;
  }

  /**
   * Restore a pin from a persisted record, keeping the moment it was pinned.
   *
   * `setPinned()` stamps `pinnedAt` with now, which is right for a user pinning a
   * session and wrong for a restore: the session-manager orders its pinned group
   * by that stamp, so a restored session would jump to the front of a list it had
   * been sitting further down.
   */
  restorePin(pinned: boolean, pinnedAt?: number): void {
    this._pinned = pinned;
    this._pinnedAt = pinned ? (pinnedAt ?? Date.now()) : null;
  }

  get flickerFilterEnabled(): boolean {
    return this._flickerFilterEnabled;
  }

  set flickerFilterEnabled(enabled: boolean) {
    this._flickerFilterEnabled = enabled;
  }

  isIdle(): boolean {
    return this._status === 'idle';
  }

  isBusy(): boolean {
    return this._status === 'busy';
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
    this._openCodeConfig = { ...this._openCodeConfig, continueSession: thread };
  }

  isRunning(): boolean {
    return this._status === 'idle' || this._status === 'busy';
  }

  get attachmentHistory(): SessionAttachmentHistoryItem[] {
    return sanitizeAttachmentHistory(this._attachmentHistory);
  }

  upsertAttachmentHistory(item: SessionAttachmentHistoryItem): void {
    this._attachmentHistory = upsertAttachmentHistoryList(this._attachmentHistory, item);
  }

  restoreAttachmentHistory(history: SessionAttachmentHistoryItem[] | undefined): void {
    this._attachmentHistory = [];
    for (const item of [...(history ?? [])].reverse()) {
      // Guard against malformed/legacy on-disk entries (null, non-object, or
      // missing required fields). historyKey() dereferences source/fileName, so
      // a bad item would otherwise throw inside the constructor and abort the
      // entire mux-recovery loop.
      if (!item || typeof item !== 'object' || !item.source || !item.fileName) continue;
      this.upsertAttachmentHistory(item);
    }
  }

  getAttachmentHistoryForPersist(): SessionAttachmentHistoryItem[] | undefined {
    return this._attachmentHistory.length > 0 ? this._attachmentHistory.map((item) => ({ ...item })) : undefined;
  }

  toState(): SessionState {
    return {
      id: this.id,
      pid: this.pid,
      status: this._status,
      workingDir: this.workingDir,
      remote: this._remote,
      docker: this._docker,
      owner: this._owner,
      parentSessionId: this._parentSessionId,
      currentTaskId: this._currentTaskId,
      createdAt: this.createdAt,
      // The wire twin, not the private stamp: it survives the post-recovery
      // attach repaint, so the home screens' quiet ordering survives a restart.
      lastActivityAt: this._wireActivityAt,
      name: this._name,
      nameSource: this._nameSource,
      mode: this.mode,
      ...(this.subscriptionProfile && { subscriptionProfile: this.subscriptionProfile }),
      runtimeThreads: { ...this._runtimeThreads },
      autoClearEnabled: this._autoOps.autoClearEnabled,
      autoClearThreshold: this._autoOps.autoClearThreshold,
      autoCompactEnabled: this._autoOps.autoCompactEnabled,
      ...(this.compactingSince !== null ? { compactingSince: this.compactingSince } : {}),
      autoCompactThreshold: this._autoOps.autoCompactThreshold,
      autoCompactPrompt: this._autoOps.autoCompactPrompt,
      autoResumeEnabled: this._autoOps.autoResumeEnabled,
      autoResumeAt: this._autoOps.autoResumeAt ?? undefined,
      promptCache: this._promptCache ?? undefined,
      statusLineExporter: this._muxSession?.statusLine,
      imageWatcherEnabled: this._imageWatcherEnabled,
      pinned: this._pinned || undefined,
      pinnedAt: this._pinned ? (this._pinnedAt ?? undefined) : undefined,
      totalCost: this._totalCost,
      inputTokens: this._totalInputTokens,
      outputTokens: this._totalOutputTokens,
      ralphEnabled: this._ralphTracker.enabled,
      ralphAutoEnableDisabled: this._ralphTracker.autoEnableDisabled || undefined,
      ralphCompletionPhrase: this._ralphTracker.loopState.completionPhrase || undefined,
      parentAgentId: this._parentAgentId || undefined,
      childAgentIds: this._childAgentIds.length > 0 ? this._childAgentIds : undefined,
      niceEnabled: this._niceConfig.enabled,
      niceValue: this._niceConfig.niceValue,
      color: this._color,
      flickerFilterEnabled: this._flickerFilterEnabled,
      cliMouseTracking: this._cliMouseTracking || undefined,
      cliVersion: this._cliVersion || undefined,
      cliModel: this._cliModel || undefined,
      cliAccountType: this._cliAccountType || undefined,
      cliLatestVersion: this._cliLatestVersion || undefined,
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
      respawnBlocked: this._respawnBlocked || undefined,
      // Ark0N/Codeman#446 — the agent in this pane has exited, published here so
      // it rides the existing `session:updated` broadcast and lands in state.json
      // through the same persist. `status` and `pid` above stay untouched by it.
      paneExit: this._paneExit ?? undefined,
      runtimeHealth: this.runtimeHealth,
      runtimeHealthScope: this.runtimeHealthScope,
      workerViewerReconnect: this.workerViewerReconnect,
      viewerInputHeld: this.viewerInputHeld,
      providerDispatchHeld: this.providerDispatchHeld,
      providerDispatchHoldKind: this.#providerDenial?.kind ?? null,
      providerInputHeld: this.providerInputHeld,
      // Live diagnostics: a pane observation admits input while the launch denial stands.
      providerPresence: this.providerPresence ?? null,
      // Retained private view currency only; never fresh native health or an effect grant.
      ...(this._docker?.continuation ? { dockerProviderViewCurrent: this.dockerContinuationViewCurrent } : {}),
      ...(this.terminalInputHeld ? {terminalInputHeld: true} : {}),
      viewerInspectionRequested: this.viewerInspectionRequested,
      attachmentHistory: this.attachmentHistory.length > 0 ? this.attachmentHistory : undefined,
      lastSubmitAt: this._lastSubmitAt || undefined,
      // Only a chain the CLI's own hooks vouched for is persisted, and only when
      // the pane actually moved conversation. Its LAST entry is the live one, so
      // it is also what restores `claudeSessionId` across a restart — `start()`
      // resets that field to the launch id at three separate points, which is
      // why a recovered pane otherwise shows its pre-/clear transcript forever.
      claudeSessionChain: this._claudeSessionChain.length > 0 ? [...this._claudeSessionChain] : undefined,
      claudeSessionIdPending: this._claudeSessionIdPending || undefined,
      // envOverrides intentionally NOT on the public SessionState type — they must not
      // leak into SSE / GET /api/sessions broadcasts (schema allows OPENCODE_*, which
      // can carry secrets). For disk persistence, session-manager calls
      // getEnvOverridesForPersist() and writes alongside state.
    };
  }

  private _retainPermissionRecipe = false;
  /** A saved plan-generation recipe that already records its permission mode
   * keeps recording it when a later ordinary continuation relaunches it, so
   * the launch fingerprint taken from that saved state still matches. */
  retainPermissionRecipe(): void {
    this._retainPermissionRecipe = true;
  }
  /** Provider recipe DATA only, without runtime/view getters. Never an API serializer or a grant. */
  providerRecipeState() {
    const persistentRecord = resolvedStockProtocol(this.mode)?.shipped.capabilities.rebootRestore === 'persistent-record';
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
      runtimeThreads: { ...this._runtimeThreads },
      openCodeConfig: this._openCodeConfig,
      codexConfig: this._codexConfig,
      geminiConfig: this._geminiConfig,
      antigravityConfig: this._antigravityConfig,
      piConfig: this._piConfig,
      grokConfig: this._grokConfig,
      deepSeekConfig: this._deepSeekConfig,
      ompConfig: this._ompConfig,
      resumeSessionId: this._resumeSessionId,
      claudeSessionChain: this._claudeSessionChain.length > 0 ? [...this._claudeSessionChain] : undefined,
      __envOverrides: this.getEnvOverridesForPersist(),
      __customModel: this.getCustomModelForPersist(),
    } satisfies DockerEmployeeProviderRecipe;
  }
  /** Complete Session-owned disk snapshot; this must never be used by API/SSE serializers. */
  toPersistedState(): SessionState {
    const snapshot = { ...this.toState(),
      __envOverrides: this.getEnvOverridesForPersist(),
      __attachmentHistory: this.getAttachmentHistoryForPersist(),
      __customModel: this.getCustomModelForPersist() } as SessionState;
    // These observations never become authority on reload. The original disk
    // intent remains the provider-effect fence, rather than an invented failed launch.
    // A plan generation must keep its explicit permission/tool recipe across
    // replacement and restore. Legacy v1/v2 launch fingerprints stay unchanged.
    if (
      (this._docker?.continuation?.planReplacement || this._retainPermissionRecipe) &&
      accountReplacementProfile(this.mode)?.name === 'anthropic-account-v1'
    ) {
      snapshot.claudeMode = this._claudeMode;
      snapshot.allowedTools = this._allowedTools;
    }
    delete snapshot.dockerProviderViewCurrent;
    delete snapshot.providerDispatchHoldKind;
    delete snapshot.providerInputHeld;
    delete snapshot.providerPresence;
    if (this.#providerDenial?.kind !== 'intrinsic') delete snapshot.providerDispatchHeld;
    return snapshot;
  }

  private _providerLaunchConfiguration(): string {
    const state = this.toState();
    const fields = ['mode', 'owner', 'workingDir', 'subscriptionProfile', 'claudeMode', 'model', 'allowedTools',
      'effort', 'advisorModel', 'niceEnabled', 'niceValue', 'resumeSessionId', 'openCodeConfig', 'codexConfig',
      'geminiConfig', 'antigravityConfig', 'piConfig', 'grokConfig', 'deepSeekConfig', 'ompConfig', 'remote', 'docker'];
    return JSON.stringify([fields.map(key => (state as unknown as Record<string, unknown>)[key]),
      this._envOverrides, this._customModel, this._runtimeThreads, this._useMux,
      this._claudeMode, this._allowedTools, this._model, this._niceConfig, this._resumeSessionId]);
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
    if (!this._envOverrides) return undefined;
    const safe: Record<string, string> = {};
    for (const [key, value] of Object.entries(this._envOverrides)) {
      if (this._persistsEnvOverride(key)) safe[key] = value;
    }
    return Object.keys(safe).length > 0 ? safe : undefined;
  }

  /** Whether {@link getEnvOverridesForPersist} writes this key to state.json. */
  private _persistsEnvOverride(key: string): boolean {
    return (
      key.startsWith('CLAUDE_CODE_') ||
      [
        'CLAUDE_CONFIG_DIR',
        'CODEX_HOME',
        'REVERIE_RESEARCH_CYCLE_ID',
        'REVERIE_EMPLOYEE_ID',
        'REVERIE_RESEARCH_DEADLINE_AT',
      ].includes(key) ||
      (!!this.subscriptionProfile && key === 'XDG_DATA_HOME')
    );
  }

  /**
   * Environment for the next launch only, derived at launch time from the
   * endpoint store (values that are never saved, such as a local model key).
   * A key that state.json records is recipe data and is left alone here, so
   * this can never change the saved recipe or a launch fingerprint taken from
   * it. Returns the keys it actually merged.
   */
  mergeLaunchEnvironment(environment: Readonly<Record<string, string>>): string[] {
    const merged = Object.entries(environment).filter(([key, value]) => value !== '' && !this._persistsEnvOverride(key));
    if (merged.length === 0) return [];
    this._envOverrides = { ...(this._envOverrides ?? {}), ...Object.fromEntries(merged) };
    for (const [key] of merged) this._pendingEnvUnsets.delete(key);
    return merged.map(([key]) => key);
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
    return {
      ...this.toState(),
      name: this._name,
      mode: this.mode,
      claudeSessionId: this._claudeSessionId,
      totalCost: this._totalCost,
      messageCount: this._messages.length,
      isWorking: this._isWorking,
      watching: this._watching,
      paneDialog: this._paneDialog,
      lastPromptTime: this._lastPromptTime,
      // Buffer statistics for monitoring long-running sessions
      bufferStats: {
        terminalBufferSize: this._terminalBuffer.length,
        textOutputSize: this._textOutput.length,
        messageCount: this._messages.length,
        maxTerminalBuffer: MAX_TERMINAL_BUFFER_SIZE,
        maxTextOutput: MAX_TEXT_OUTPUT_SIZE,
        maxMessages: MAX_MESSAGES,
      },
      // Background task tracking (light tree strips large output strings)
      taskStats: this._taskTracker.getStats(),
      taskTree: this._taskTracker.getTaskTreeLight(),
      // Token tracking
      tokens: {
        input: this._totalInputTokens,
        output: this._totalOutputTokens,
        total: this._totalInputTokens + this._totalOutputTokens,
      },
      autoClear: {
        enabled: this._autoOps.autoClearEnabled,
        threshold: this._autoOps.autoClearThreshold,
      },
      // CPU priority configuration
      nice: {
        enabled: this._niceConfig.enabled,
        niceValue: this._niceConfig.niceValue,
      },
      // Ralph tracking state
      ralphLoop: this._ralphTracker.loopState,
      ralphTodos: this._ralphTracker.todos,
      ralphTodoStats: this._ralphTracker.getTodoStats(),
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
    respawnPaneOptions: import('./mux-interface.js').RespawnPaneOptions;
    createSessionOptions: import('./mux-interface.js').CreateSessionOptions;
    spawnErrLabel: string;
    admitted?: () => boolean;
  }): Promise<{ isRestored: boolean; respawnedResumeId?: string; respawnedDeadPane: boolean }> {
    return this._withPaneLifecycle(() => this._doSetupOrAttachMuxSession(options));
  }

  private async _doSetupOrAttachMuxSession(options: {
    respawnPaneOptions: import('./mux-interface.js').RespawnPaneOptions;
    createSessionOptions: import('./mux-interface.js').CreateSessionOptions;
    spawnErrLabel: string;
    admitted?: () => boolean;
  }): Promise<{ isRestored: boolean; respawnedResumeId?: string; respawnedDeadPane: boolean }> {
    const mux = this._mux!;
    const admitted = () => this._hookStartCurrent() && !ownerStopPending(this.id) && (!options.admitted || options.admitted());
    const assertAdmission = () => { if (!this._hookStartCurrent() || (options.admitted && !options.admitted())) throw new Error('Session launch authorization changed'); };
    assertAdmission();
    // A held outcome may attach an unchanged live viewer, but must preserve the
    // original subject when observation would otherwise discard or replace it.
    if (!this._providerEffectsAdmitted() && (!this._muxSession || !mux.muxSessionExists(this._muxSession.muxName)
      || mux.isPaneDead(this._muxSession.muxName))) { if (this.#dockerContinuationView) this._requireDockerContinuationView(); else this._assertProviderEffectAdmission(); }
    // An unsettled owner stop (owner-stop-journal) could still signal whatever holds this agent's pane, so until the
    // laptop settles it no new process goes there: only an existing live pane may be attached to.
    if (ownerStopPending(this.id) && (!this._muxSession || !mux.muxSessionExists(this._muxSession.muxName) || mux.isPaneDead(this._muxSession.muxName)))
      throw new Error(OWNER_STOP_HELD);

    // Verify stale mux session — tmux may have been destroyed (e.g., killed externally).
    // A session that HAD a mux session relaunches its CLI below just like a failed
    // respawn does (tmux kill-server, a tmux crash, an external kill-session), so
    // its transcript collides with the bare `--session-id` the same way. A
    // genuinely new session starts with `_muxSession` null and never sets this.
    let muxSessionVanished = false;
    if (this._muxSession && !mux.muxSessionExists(this._muxSession.muxName)) {
      this._assertProviderEffectAdmission();
      if (this._workerAttachOnly) throw new WorkerViewerEndpointCustodyError();
      console.log('[Session] Stale mux session detected (tmux gone):', this._muxSession.muxName);
      this._muxSession = null;
      muxSessionVanished = true;
    }

    // Check if session exists but pane is dead (remain-on-exit keeps it alive)
    // Respawn the pane instead of creating a whole new session — preserves tmux scrollback
    let needsNewSession = false;
    let respawnedDeadPane = false;
    let respawnedResumeId: string | undefined;
    if (this._muxSession && mux.isPaneDead(this._muxSession.muxName)) {
      if (this.#dockerContinuationView) this._requireDockerContinuationView(); else this._refuseNewProviderWhileRecoveryHeld();
      console.log('[Session] Dead pane detected, respawning:', this._muxSession.muxName);
      // Confirmed dead — safe to resolve/pin now (see `_pinOmpRespawnId()`).
      // `options.respawnPaneOptions` was built eagerly before this dead-pane
      // check ran, so it still carries the pre-pin ompConfig; rebuild it.
      this._pinOmpRespawnId();
      const respawnOptions = await this._buildRespawnPaneOptionsWithResumePin();
      assertAdmission();
      // The pane may have read live at the guard above and dead here: check again, now and at the tmux command.
      if (this.#dockerContinuationView) this._requireDockerContinuationView(); else this._refuseNewProviderWhileRecoveryHeld();
      assertAdmission();
      const dispatch = this._stageStartHookDispatch();
      Object.assign(respawnOptions, this._muxDispatchOptions(dispatch));
      const newPid = await mux.respawnPane({ ...respawnOptions, admitted: () => admitted() && (!respawnOptions.admitted || respawnOptions.admitted()) });
      assertAdmission();
      if (!newPid) {
        if (dispatch.attempted()) throw new Error('Provider respawn outcome is unconfirmed');
        dispatch.settle(false);
        if (this._workerAttachOnly) throw new WorkerViewerEndpointCustodyError();
        console.error('[Session] Failed to respawn pane, will create new session');
        needsNewSession = true;
      } else {
        respawnedDeadPane = true;
        respawnedResumeId = respawnOptions.resumeSessionId;
        this._pendingEnvUnsets.clear();
        // Wait a moment for the respawned process to fully start
        await new Promise((resolve) => setTimeout(resolve, MUX_STARTUP_DELAY_MS));
        assertAdmission();
      }
    }

    // Whatever the last reading said about the OLD command in this pane is now
    // history: the branch above either respawned the pane or found it alive, and
    // the branch below creates a new one. The paths that reach here are boot
    // recovery and an explicit start, NOT a click on an exited tab — the browser
    // re-attaches only on a null pid, and the premise of Ark0N/Codeman#446 is
    // that an exited pane keeps its pid. `restartCli()` clears separately.
    // Restoring a readable terminal must not release a persisted input fence.
    this.clearPaneExitForNewPane(this._viewerInputHeld);

    // Check if we already have a mux session (restored session)
    const isRestored = this._muxSession !== null && !needsNewSession;
    if (isRestored) {
      console.log('[Session] Attaching to existing mux session:', this._muxSession!.muxName);
    } else {
      // Create a new mux session. When this is the FALLBACK after a failed
      // respawn, the eagerly-built create options still carry the unpinned
      // launch seed, so a session whose transcript exists would meet the same
      // `--session-id ... already in use` refusal the respawn just lost to —
      // the recovery of last resort failing for the very reason it was needed.
      // A genuinely new session has no transcript under any of its candidate
      // ids, so nothing is pinned and its command shape is unchanged.
      //
      // `_resumeSessionId` is written alongside, not just the create options:
      // this branch leaves `isRestored` false, so the block that sets
      // `_claudeSessionId` below reads that field and would otherwise settle on
      // `this.id` while the CLI resumes the chain tail. The response viewer,
      // Read My Mind and the unified-list alias map all read `_claudeSessionId`
      // until the next first-hand hook, so the two have to name the same
      // conversation. The vanished-tmux-session branch above relaunches for the
      // same reason and takes the same pin.
      if (needsNewSession || muxSessionVanished) {
        const launch = await this._buildRespawnPaneOptionsWithResumePin();
        assertAdmission();
        options.createSessionOptions.claudeResumeCandidates = launch.claudeResumeCandidates;
        const pinned = launch.resumeSessionId;
        if (pinned && !launch.claudeResumeCandidates) {
          options.createSessionOptions.resumeSessionId = pinned;
          this._resumeSessionId = pinned;
        }
      }
      if (this.#dockerContinuationView) this._requireDockerContinuationView(); else this._refuseNewProviderWhileRecoveryHeld();
      assertAdmission();
      const dispatch = this._stageStartHookDispatch();
      Object.assign(options.createSessionOptions, this._muxDispatchOptions(dispatch));
      const created = await mux.createSession({ ...options.createSessionOptions,
        admitted: () => admitted() && (!options.createSessionOptions.admitted || options.createSessionOptions.admitted()) });
      dispatch.adoptCreatedMuxSession(created);
      assertAdmission();
      console.log('[Session] Created mux session:', created.muxName);
      // No extra sleep — createSession() already waits for tmux readiness
    }

    assertAdmission();
    this._attachExistingMuxClient(options.spawnErrLabel);

    return { isRestored: isRestored || this.#dockerContinuationView !== undefined, respawnedResumeId, respawnedDeadPane };
  }

  /** Attach only to the already selected local mux; never creates or respawns its command. */
  private _attachExistingMuxClient(spawnErrLabel: string): void {
    const mux = this._mux!;
    // Integration tests need a live input/output transport without attaching to
    // the host's tmux server or agent CLI. Production still uses the real mux.
    if (!IS_TEST_MODE) {
      // Prevent tmux from letting the newest browser attach dictate global window
      // size; accepted Reverie resize events update it explicitly below.
      mux.setManualWindowSize?.(this._muxSession!.muxName);
    }
    // Query existing tmux window size so re-attach matches (avoids flicker from 120x40 default).
    // MUST go through the dedicated socket (mux.muxSocket); a bare `tmux display` hits the
    // default server, always fails for our socketed sessions, and silently falls back to 120x40.
    const { cols: ptyCols, rows: ptyRows } = IS_TEST_MODE
      ? { cols: DEFAULT_PTY_COLS, rows: DEFAULT_PTY_ROWS }
      : queryTmuxWindowSize(this._muxSession!.muxName, mux.muxSocket);
    const attachCommand = IS_TEST_MODE ? process.execPath : mux.getAttachCommand();
    const attachArgs = IS_TEST_MODE ? ['-e', TEST_PTY_SCRIPT] : mux.getAttachArgs(this._muxSession!.muxName);
    try {
      this.ptyProcess = spawnPtyWithHelperRepair(() =>
        pty.spawn(attachCommand, attachArgs, {
          name: 'xterm-256color',
          cols: ptyCols,
          rows: ptyRows,
          cwd: resolveMuxAttachCwd(this.workingDir, this._remote, this._docker),
          // COD-75: a CLI that declares `export COLORTERM=truecolor` gets it on the ATTACH
          // client too. Both sides read the same registry entry, which is what stops the
          // attach client and the tmux session from disagreeing — they used to be two
          // hand-maintained lists of mode names that had to be edited in lockstep.
          env: buildMuxAttachEnv(cliExportsTruecolor(this.mode)),
        })
      );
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
      this._notePtySpawnGeometry(ptyCols, ptyRows);
    } catch (spawnErr) {
      console.error(`[Session] Failed to spawn PTY for ${spawnErrLabel}:`, spawnErr);
      this.emit('error', `Failed to attach to mux session: ${spawnErr}`);
      throw spawnErr;
    }

  }

  /**
   * COD-108 — re-establish a dropped REMOTE session. Triggered by the
   * `TmuxManager` remote-reconnect watcher (via `remoteSessionDropped`): the
   * watcher detects a dead remote pane, the session owner reassembles the SAME
   * `RespawnPaneOptions` used for Claude-idle respawns and calls
   * `respawnPane()` directly with a strict attach-only remote command. It never
   * creates a missing remote provider, and only replaces a dead local client.
   *
   * Deliberately does NOT route through the Claude-idle respawn-controller —
   * this is a transport re-establish, not a `/clear`/`/compact` cycle.
   *
   * @returns true if the pane was respawned (reattach issued), false otherwise.
   */
  async reattachRemote(): Promise<boolean> {
    if (this._workerAttachOnly) return false;
    if (!this._remote) return false; // not a remote session
    if (!this._useMux || !this._mux || !this._muxSession) return false;
    const mux = this._mux;

    // If tmux lost the whole session (not just a dead pane), there is nothing to
    // respawn into — a genuine death, leave it for normal recovery/reconcile.
    if (!mux.muxSessionExists(this._muxSession.muxName)) {
      console.log('[Session] reattachRemote: mux session gone, skipping:', this._muxSession.muxName);
      return false;
    }

    if (ownerStopPending(this.id)) return false;  // an unsettled owner stop: no new process in this pane yet
    // Keep the existing local client and remote target bound across awaited
    // command preparation. Reattachment must never select a new provider.
    const originalRemote = this._remote, originalMode = this.mode, originalOwner = this.owner, originalWorkingDir = this.workingDir;
    const originalSubject = this._muxSession;
    const identity = this._captureMuxSessionIdentity();
    if (!identity || originalSubject.workingDir !== originalWorkingDir || originalSubject.mode !== originalMode
      || !isDeepStrictEqual(originalSubject.remote, originalRemote) || !isDeepStrictEqual(originalSubject.docker, this._docker)) return false;
    const remoteSnapshot = JSON.stringify(originalRemote);
    const subjectFingerprint = () => JSON.stringify([originalSubject.sessionId, originalSubject.owner, originalSubject.muxName,
      originalSubject.workingDir, originalSubject.mode, originalSubject.remote, originalSubject.docker]);
    const subjectSnapshot = subjectFingerprint();
    const originalEpoch = this.#workspaceHookEpoch;
    const current = () => !ownerStopPending(this.id) && !this._closing && !this._isStopped
      && this._remote === originalRemote && this.mode === originalMode && this.owner === originalOwner
      && this.workingDir === originalWorkingDir
      && identity.current()
      && JSON.stringify(this._remote) === remoteSnapshot
      && subjectFingerprint() === subjectSnapshot
      && this.#workspaceHookEpoch === originalEpoch;
    if (!current()) return false;
    let newPid: number | null;
    try {newPid = await mux.respawnPane({ ...this._buildRespawnPaneOptions(), remoteAttachOnly: true, onlyIfDead: true, admitted: current });}
    catch (error) {if (error instanceof MuxMutationRefusedError) return false; throw error;}
    if (!current()) return false;
    if (!newPid) {
      console.error('[Session] reattachRemote: respawnPane failed for', this._muxSession.muxName);
      return false;
    }
    // No-op for the record (a remote session's field is always UNKNOWN), but the
    // mux layer's cache is keyed by muxName and this pane now runs a new client.
    this.clearPaneExitForNewPane();
    console.log('[Session] reattachRemote: reattached remote session', this._muxSession.muxName, 'pid', newPid);
    return true;
  }

  /**
   * Kill and relaunch this session's CLI process IN PLACE — same pane, same tmux
   * session, fresh env/args from current state. Custom Model Endpoint Profiles
   * (docs/custom-model-endpoints-plan.md) is the first caller: after `setCustomModel()` merges new
   * env vars into `_envOverrides`, the running CLI process still has the OLD env
   * (inherited at its own process start, not live-reloaded), so switching a
   * session's model/endpoint requires this restart to actually take effect.
   *
   * A GENERALIZED {@link reattachRemote} with the `!this._remote` guard dropped —
   * `_buildRespawnPaneOptions()` already passes `remote: this._remote` through
   * unconditionally, so `mux.respawnPane()` builds the right command either way
   * (a local session gets `respawn-pane -k` + the real launch line, which is the
   * kill-and-relaunch this method exists for; a remote session gets the existing
   * reattach-to-durable-tmux behavior). Deliberately does NOT check `isBusy()` —
   * that's the caller's job (mirrors `/interactive`'s guard), since a raw restart
   * primitive shouldn't itself decide when it's safe to use.
   *
   * @returns true if the pane was respawned, false otherwise (no mux session, or
   *   the mux session is gone — see {@link reattachRemote} for that reasoning).
   */
  async restartCli(stillCurrent: () => boolean = () => true, admitted: () => boolean = stillCurrent): Promise<boolean> {
    this.assertRestartCliPreflight();
    return this._withPaneLifecycle(() => this._doRestartCli(false, stillCurrent, false, admitted));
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
    const docker = this._docker, mux = this._mux, pane = this._muxSession;
    if (!docker?.continuation || docker.owned !== false || !mux?.readPaneLiveness || !pane ||
      this._remote || this._workerBacked || this._isStopped || this._closing || this.paneLifecycleInFlight ||
      this._muxWritesInFlight > 0 || (!this.ptyProcess && this._pid !== null)) return false;
    const pending = this.#dockerViewerRepair;
    if (!pending && (!this._viewerClientLost || this.ptyProcess !== null || this._pid !== null)) return false;
    if (this.ptyProcess && (!pending || pending.client !== this.ptyProcess || pending.pane !== pane)) return false;
    let outer = mux.dockerViewerPane?.(this.id, pane);
    if (!outer || (pending && pending.outer !== outer)) return false;
    const recipe = this._providerLaunchConfiguration(), placement = structuredClone(docker), paneName = pane.muxName;
    const oldView = this.#dockerContinuationView, launch = this._dockerContinuationLaunch;
    const descriptor = view.descriptor;
    if ((oldView && !isDeepStrictEqual(oldView.descriptor, descriptor)) ||
      (pending && !isDeepStrictEqual(pending.descriptor, descriptor))) return false;
    const current = () => admitted() && !this._isStopped && !this._closing && this._muxWritesInFlight === 0 &&
      this._docker === docker && isDeepStrictEqual(docker, placement) && this._mux === mux &&
      this._muxSession === pane && mux.getSession(this.id) === pane && pane.sessionId === this.id && pane.muxName === paneName &&
      pane.owner === this.owner && isDeepStrictEqual(pane.docker, docker) &&
      this._dockerContinuationLaunch === launch && isDeepStrictEqual(this._providerLaunchConfiguration(), recipe);
    const requireView = (selected: DockerEmployeeProviderView) => {
      if (!current() || selected.descriptor.mode !== this.mode || !isDeepStrictEqual(descriptor, selected.descriptor))
        throw Error('Original Docker viewer binding changed');
      DockerEmployeeProviderView.prototype.require.call(selected, this.id, docker);
      if (!current()) throw Error('Original Docker viewer binding changed');
    };
    requireView(view);
    return this._withPaneLifecycle(async () => {
      this._viewerInputHeld = true;
      this._submitVerifier?.cancel(); // Unknown Enter is retained, never repeated.
      const before = await mux.readPaneLiveness!(paneName);
      requireView(view);
      let panePid = before.state === 'live' ? before.pid : undefined;
      const requireOuter = () => {
        if (!outer || mux.dockerViewerPane?.(this.id, pane) !== outer || pane.pid !== panePid)
          throw Error('Original Docker outer pane changed');
        DockerViewerPane.prototype.require.call(outer, mux, pane, current);
      };
      if (before.state === 'dead' && !pending) {
        if (mux.dockerViewerPane?.(this.id, pane) !== outer) return false;
        DockerViewerPane.prototype.requireIssued.call(outer, mux, pane, current);
        const options = this._buildRespawnPaneOptions();
        panePid = await mux.respawnPane({ ...options, dockerContinuationLaunch: undefined,
          dockerContinuationView: view, onlyIfDead: true, stillCurrent: current, admitted: current }) ?? undefined;
        requireView(view);
        outer = mux.dockerViewerPane?.(this.id, pane);
      }
      if (!panePid || !current()) return false;
      requireOuter();
      if (!this.ptyProcess) {
        this._attachExistingMuxClient('Docker existing viewer reconnect');
        this._bindInteractivePty(false);
        if (!this.ptyProcess) return false;
        this.#dockerViewerRepair = { client: this.ptyProcess, pane, outer: outer!, descriptor };
      }
      const client = this.ptyProcess;
      const local = this.#dockerPlanLocalClient;
      if (!local) return false;
      const requireClient = () => {
        requireOuter();
        if (this.ptyProcess !== client || this.#dockerPlanLocalClient !== local) throw Error('Original Docker website client changed');
        DockerPlanLocalClient.prototype.requireAttached.call(local, client, mux, pane,
          () => { if (!current() || this.ptyProcess !== client) throw Error('Original Docker website client changed'); },
          scope => DockerViewerPane.prototype.requireClientServer.call(outer!, scope, current));
        requireOuter();
      };
      const clientEnd = performance.now() + 2000;
      for (;;) {
        requireView(view); requireOuter();
        try { requireClient(); break; }
        catch (error) {
          if (!current() || this.ptyProcess !== client || performance.now() >= clientEnd) throw error;
          await new Promise(resolveRead => setTimeout(resolveRead, 10)); // Read-only census wait; never respawn/retry input.
        }
      }
      const after = await mux.readPaneLiveness!(pane.muxName);
      requireView(view);
      requireOuter();
      if (after.state !== 'live' || after.pid !== panePid || this.ptyProcess !== client || this._pid !== client.pid) return false;
      const confirmed = await fresh();
      requireView(confirmed);
      const final = await mux.readPaneLiveness!(pane.muxName);
      requireView(confirmed);
      requireOuter();
      if (final.state !== 'live' || final.pid !== panePid || this.ptyProcess !== client || this._pid !== client.pid) return false;
      requireClient();
      publish?.(); // Transfer only this fully observed attachment, before releasing its viewer hold.
      this.#dockerContinuationView = confirmed;
      this.#dockerViewerRepair = undefined;
      this._viewerClientLost = false;
      this._viewerInputHeld = false;
      return true;
    });
  }

  /** Repair only the disposable viewer. Never run provider setup, hooks or normal J. */
  /** Bounded viewer diagnostics; reveals no transport internals or provider authority. */
  get workerViewerReconnectBlocker(): 'viewer-closing' | 'lifecycle-in-progress' | 'input-in-progress' | undefined {
    if (this._closing) return 'viewer-closing';
    if (this.paneLifecycleInFlight) return 'lifecycle-in-progress';
    if (this._muxWritesInFlight > 0) return 'input-in-progress';
    return undefined;
  }
  /** Original mux row identity; a manager-owned PID handoff is checked separately. */
  private _captureMuxSessionIdentity() {
    const mux = this._mux,
      subject = this._muxSession,
      owner = this.owner,
      id = this.id;
    if (!mux || !subject || subject.sessionId !== id || subject.owner !== owner || mux.getSession?.(id) !== subject)
      return undefined;
    const name = subject.muxName;
    const current = () =>
      this._mux === mux &&
      this._muxSession === subject &&
      this.owner === owner &&
      mux.getSession?.(id) === subject &&
      subject.sessionId === id &&
      subject.owner === owner &&
      subject.muxName === name;
    return { mux, subject, name, current };
  }
  /** Denial-only continuity of this original application object. It supplies
   * neither input authority nor native process/readiness/death evidence. */
  private captureLifecyclePublication(followOwnStoppedEpoch: boolean): () => boolean {
    const epoch = this.#workspaceHookEpoch,
      mode = this.mode,
      owner = this.owner;
    const mux = this._mux,
      subject = this._muxSession,
      pty = this.ptyProcess;
    let current = true;
    return () =>
      (current &&=
        !this._closing &&
        (this.#workspaceHookEpoch === epoch ||
          (followOwnStoppedEpoch &&
            this.#stoppedEpoch?.from === epoch &&
            this.#stoppedEpoch.to === this.#workspaceHookEpoch)) &&
        this.mode === mode &&
        this.owner === owner &&
        this._mux === mux &&
        this._muxSession === subject &&
        this.ptyProcess === pty);
  }
  captureEmployeeRecoveryCurrent(): () => boolean {
    return this.captureLifecyclePublication(true);
  }
  /** Deny-only lease for the SAME saved-runtime callback, never an effect grant. */
  captureRuntimePublicationCurrent(): () => boolean {
    return this.captureLifecyclePublication(false);
  }

  /** One original website-side pane read. No provider identity/readiness or action authority is supplied. */
  private _captureMuxPaneObservation(stillCurrent: () => boolean) {
    const identity = this._captureMuxSessionIdentity();
    const epoch = this.#workspaceHookEpoch, mode = this.mode;
    if (!identity || !identity.mux.readPaneLiveness) return undefined;
    const pid = identity.subject.pid;
    const current = () => stillCurrent() && identity.current() && !this._isStopped &&
      this.#workspaceHookEpoch === epoch && this.mode === mode &&
      identity.subject.pid === pid;
    return {current, pid, name: identity.name, read: () => identity.mux.readPaneLiveness!(identity.name)};
  }

  /** A dispatched worker command cannot settle successfully with a dead or unconfirmed outer pane.
   * A live pane remains only a point-in-time observation, never native provider readiness. */
  private async _confirmWorkerLaunchPane(stillCurrent: () => boolean, expectedPid?: number): Promise<void> {
    if (!this._workerBacked || this._workerAttachOnly || this._remote || this._docker) return;
    const original = this._captureMuxPaneObservation(stillCurrent);
    if (!original || !original.current()) throw new Error('Original worker launch pane is unconfirmed');
    const observed = await original.read();
    if (!original.current() || observed.state !== 'live' || !Number.isSafeInteger(original.pid) || original.pid <= 0 ||
      observed.pid !== original.pid || (expectedPid !== undefined && expectedPid !== original.pid))
      throw new Error('Original worker launch pane is unconfirmed');
  }

  /** Read only the original website-side pane. This neither proves native
   * provider readiness nor clears input/stop holds or admits an attachment. */
  async inspectWorkerViewer(stillCurrent: () => boolean, beforeRead: () => Promise<boolean>): Promise<
    'outer-pane-responsive' | 'pane-observation-unconfirmed' | 'viewer-subject-changed'
  > {
    const original = this._captureMuxPaneObservation(stillCurrent);
    if (!this.workerViewerReconnect || !original)
      return 'pane-observation-unconfirmed';
    const current = original.current;
    if (!current()) return 'viewer-subject-changed';
    if (!await beforeRead()) return current() ? 'pane-observation-unconfirmed' : 'viewer-subject-changed';
    if (!current()) return 'viewer-subject-changed';
    try {
      const observation = await original.read();
      if (!current()) return 'viewer-subject-changed';
      return observation.state === 'live' && Number.isSafeInteger(original.pid) && original.pid > 0 &&
        observation.pid === original.pid ? 'outer-pane-responsive' : 'pane-observation-unconfirmed';
    } catch {
      // No producer-owned timeout receipt exists here: an error is unknown,
      // never evidence of a deadline, pressure, missing provider or death.
      return current() ? 'pane-observation-unconfirmed' : 'viewer-subject-changed';
    }
  }

  /**
   * The office's own pane of this session was read just now and its command has ended, so this terminal shows no
   * agent. For a laptop that is so once the agent inside has exited: the pane ends with it, while the office's
   * terminal object keeps its pid and reports no exit (`paneExitApplies` leaves a laptop out). Only that positive
   * reading counts. No pane to read, a read that failed or was unclear, and a start or attach in flight are false.
   */
  async terminalPaneEnded(): Promise<boolean> {
    const mux = this._mux,
      pane = this._muxSession;
    if (!mux?.readPaneLiveness || !pane || this._isStopped || this._closing || this.paneLifecycleInFlight) return false;
    try {
      const seen = await mux.readPaneLiveness(pane.muxName);
      if (this._mux !== mux || this._muxSession !== pane || this.paneLifecycleInFlight) return false;
      return seen.state === 'dead';
    } catch {
      return false;
    }
  }

  async reconnectWorkerViewer(stillCurrent: () => boolean, revalidateMove?: () => Promise<boolean>, diagnostic = false): Promise<boolean> {
    const diagnosticEnd = performance.now() + 10_000;
    if (this._docker) return false; // Only the private boxed adapter consumes Engine-origin views.
    if (!this.workerViewerReconnect || !stillCurrent() || this._closing || this.paneLifecycleInFlight || this._muxWritesInFlight > 0) return false;
    if (!this._viewerInputHeld && !this._viewerClientLost && !this.hasDeadPane()) return false;
    return this._withPaneLifecycle(async () => {
      const mux = this._mux!, name = this._muxSession!.muxName;
      const options = this._buildRespawnPaneOptions();
      const mark = getCli(this.mode)?.capabilities.composerReadyMark;
      if ((!diagnostic && !mark && getCli(this.mode)?.capabilities.workDetect) || !stillCurrent() || this._closing) return false;
      this._viewerInputHeld = true;
      this._viewerInspectionRequested = false;
      // Previous unknown submissions belong to the old viewer; never retry their Enter here.
      this._submitVerifier?.cancel();
      this._submitVerifier = null;
      const before = await mux.readPaneLiveness!(name);
      if (!stillCurrent()) return false;
      // A previous attempt may already have attached but not reached readiness.
      const pid = before.state === 'live' ? before.pid : before.state === 'dead'
        ? await mux.respawnPane({ ...options, workerAttachOnly: true, onlyIfDead: true, stillCurrent }) : null;
      if (!pid || !stillCurrent()) return false;
      if (!this.ptyProcess) {
        this._attachExistingMuxClient('worker viewer reconnect');
        this._bindInteractivePty(false);
      }
      const client = this.ptyProcess;
      if (!client || this._pid === null) return false;
      if (diagnostic) {
        const pane = await mux.readPaneLiveness!(name);
        if (!stillCurrent() || performance.now() >= diagnosticEnd || pane.state !== 'live' || pane.pid !== pid) return false;
        // Error output is not readiness. Even ordinary-looking scrollback cannot
        // prove a fresh native attachment, so this path only reports a request.
        if (/^Reverie worker(?: unavailable)?:\s*\S/m.test(mux.capturePaneText?.(name) ?? '')) return false;
        if (revalidateMove && !await revalidateMove()) return false;
        const final = await mux.readPaneLiveness!(name);
        if (!stillCurrent() || performance.now() >= diagnosticEnd || final.state !== 'live' || final.pid !== pid ||
          this.ptyProcess !== client || this._pid === null) return false;
        this._viewerInspectionRequested = true;
        this.emit('needsRefresh');
        return true;
      }
      const deadline = performance.now() + 10_000;
      do {
        if (!stillCurrent() || this._closing) return false;
        const pane = await mux.readPaneLiveness!(name);
        if (!stillCurrent() || pane.state !== 'live' || pane.pid !== pid) return false;
        const text = mux.capturePaneText?.(name);
        const working = !!text && !!getCli(this.mode)?.capabilities.workDetect?.workingLine &&
          this._workingLinePattern().test(text);
        if (working || (mark ? text?.includes(mark) : !!text?.trim())) {
          // A held move's actual account/source check must finish before input is released.
          if (revalidateMove && !await revalidateMove()) return false;
          const final = await mux.readPaneLiveness!(name);
          if (!stillCurrent() || final.state !== 'live' || final.pid !== pid || this.ptyProcess !== client || this._pid === null) return false;
          if (working) this._markWorking();
          this.clearPaneExitForNewPane();
          this._armPaneSettle(true);
          this.emit('needsRefresh');
          return true;
        }
        await new Promise(resolve => setTimeout(resolve, 250));
      } while (performance.now() < deadline);
      return false;
    });
  }

  /** Explicit owner recovery; tmux atomically refuses a pane that became live. */
  async restartDeadCli(stillCurrent: () => boolean): Promise<boolean> {
    if (!stillCurrent() || !this.hasDeadPane()) return false;
    return this._withPaneLifecycle(() => this._doRestartCli(true, stillCurrent, true));
  }

  private async _doRestartCli(onlyIfDead = false, stillCurrent: () => boolean = () => true,
    explicitRecovery = false, dispatchAdmitted: () => boolean = stillCurrent): Promise<boolean> {
    this.assertRestartCliPreflight();
    if (!this._useMux || !this._mux || !this._muxSession) return false;
    if (ownerStopPending(this.id)) {
      console.log(`[Session ${this.id.slice(0, 8)}] restart refused: an unsettled owner stop holds this pane`);
      return false;
    }
    const mux = this._mux;

    if (!mux.muxSessionExists(this._muxSession.muxName)) {
      console.log('[Session] restartCli: mux session gone, skipping:', this._muxSession.muxName);
      return false;
    }

    const originalMode = this.mode;
    const current = () => stillCurrent() && this.mode === originalMode && !this._closing && !this._isStopped;
    if (!current() || !dispatchAdmitted()) return false;
    const preparation = !this._remote && !this._docker
      ? await prepareWorkspaceHooks(this.workingDir, workspaceHookPolicy(this.mode, 'sessionCreate'), {scaffold: false})
      : undefined;
    // Filesystem preparation cannot authorize a stop of a replacement provider.
    if (!current() || !dispatchAdmitted() || ownerStopPending(this.id)) return false;
    this._pinOmpRespawnId();
    await this.applyFullAccessDefault();
    await this._prepareSelectedClaudeProfile();
    await this._prepareManagedCodexTrust();
    await this._prepareWorkspaceSummaryHooks();
    await this._prepareCodexHookTrust();
    const options = await this._buildRespawnPaneOptionsWithResumePin();
    if (!current() || !dispatchAdmitted() || (onlyIfDead && this._respawnBlocked && !explicitRecovery)) return false;
    // Preparation above awaited: an owner stop may have been recorded meanwhile. Check now and at the tmux command.
    if (ownerStopPending(this.id)) {
      console.log(`[Session ${this.id.slice(0, 8)}] restart refused after preparation: an unsettled owner stop holds this pane`);
      return false;
    }
    const admitted = () => !ownerStopPending(this.id) && current() && dispatchAdmitted();
    this.#workspaceHookPreparation = undefined;
    const configuration = consumeWorkspaceHookPreparation(preparation, this.workingDir);
    const dispatch = this._stageProviderHookDispatch(configuration, current, admitted, this._remote?.owned === false);
    Object.assign(options, this._muxDispatchOptions(dispatch));
    let newPid: number | null;
    try {
      newPid = await mux.respawnPane(onlyIfDead ? { ...options, onlyIfDead: true, stillCurrent, admitted } : { ...options, admitted });
      if (newPid && dispatch.providerAttempted())
        await this._confirmWorkerLaunchPane(() => dispatch.current() && admitted(), newPid);
    } catch (error) {
      const attempted = dispatch.attempted();
      dispatch.settle(false);
      if (attempted) throw this._holdUnconfirmedProvider(error);
      throw error;
    }
    const attempted = dispatch.attempted();
    if (!dispatch.settle(!!newPid)) {
      if (attempted || newPid) throw this._holdUnconfirmedProvider();
      return false;
    }
    if (explicitRecovery) this._respawnBlocked = false;
    this._pendingEnvUnsets.clear();
    // A relaunch in the same pane, so any exit observed of the previous command
    // is history. Without this the caller's persist-and-broadcast writes the old
    // exit straight back onto a session that is running again.
    this.clearPaneExitForNewPane();
    // A relaunched CLI starts from its first screen again: a plan change or a profile switch can have pointed it at a
    // config directory it has never seen. A viewer-only respawn started no CLI, so it arms nothing.
    if (newPid && !this._workerAttachOnly) this._armFirstRunScan();
    this.fullAccessCheck = this._scheduleFullAccessCheck(newPid);
    console.log('[Session] restartCli: restarted CLI for', this._muxSession.muxName, 'pid', newPid);
    return true;
  }

  /**
   * Assemble the {@link RespawnPaneOptions} for this session. Single source of
   * truth shared by interactive start, shell start (via their inline copies),
   * {@link reattachRemote}, and {@link restartCli} so no respawn path can drift from
   * the spawn path.
   */
  private _buildRespawnPaneOptions(): import('./mux-interface.js').RespawnPaneOptions {
    const options: import('./mux-interface.js').RespawnPaneOptions = {
      ...(this._workerAttachOnly ? {workerAttachOnly:true,onlyIfDead:true} : {}),
      codexTrustWorkspace: this._codexTrustWorkspace,
      codexHookTrust: this._codexHookTrust,
      sessionId: this.id,
      workingDir: this.workingDir,
      mode: this.mode,
      name: this._name,
      cliName: this.cliPinnedName,
      niceConfig: this._niceConfig,
      model: this._model,
      claudeMode: this._claudeMode,
      allowedTools: this._allowedTools,
      openCodeConfig: this._openCodeConfig,
      codexConfig: this._codexConfig,
      geminiConfig: this._geminiConfig,
      antigravityConfig: this._antigravityConfig,
      piConfig: this._piConfig,
      grokConfig: this._grokConfig,
      deepSeekConfig: this._deepSeekConfig,
      // OMP resolution/pinning does NOT happen here. This object is built
      // EAGERLY — including on every boot-recovery reattach, before anyone
      // knows whether the pane is actually dead — so resolving here mutated
      // `_ompConfig`/`_claudeSessionId` even for a pane that was simply being
      // reattached to, not respawned; with two omp tabs in the same case dir
      // that mis-pinned the ALIVE session onto whichever file happened to be
      // newest on disk (reported live in the Ark0N/Codeman#353 review). The
      // real pin now happens in `_pinOmpRespawnId()`, called by callers ONLY
      // once they've confirmed an actual respawn is about to happen.
      ompConfig: this._ompConfig,
      resumeSessionId: this._resumeSessionId,
      claudeResumeCandidates: this._claudeLaunchCandidates(),
      envOverrides: this._launchEnvOverrides(),
      unsetEnvKeys: this._pendingEnvUnsets.size > 0 ? [...this._pendingEnvUnsets] : undefined,
      effort: this._effort,
      advisorModel: this._advisorModel,
      historyLimit: this._tmuxHistoryLimit,
      remote: this._remote,
      docker: this._docker,
      dockerContinuationLaunch:this._dockerContinuationLaunch,
      dockerContinuationView:this.#dockerContinuationView,
      owner: this._owner,
    };
    return this._withCustomModelLaunchModel(options);
  }

  /** Ordered owner-bound candidates; the actual launch runtime decides presence. */
  private _claudeLaunchCandidates(): readonly string[] | undefined {
    if (getCli(this.mode)?.launch.resumeSelection !== 'claude-transcript') return undefined;
    return [...new Set([this._claudeSessionChain.at(-1), this._resumeSessionId, this.id]
      .filter((id): id is string => !!id))];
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

    const resumeIdPattern = entry.launch.params?.resumeId;
    const configDir = this._claudeConfigDir();
    const chainTail = this._claudeSessionChain[this._claudeSessionChain.length - 1];
    const candidates = [chainTail, options.resumeSessionId, this.id].filter((v): v is string => !!v);
    for (const candidate of candidates) {
      // A session Reverie DISCOVERED on the socket rather than created carries a
      // synthetic `restored-<fragment>` id, which fails claude's `uuid` token
      // pattern. The renderer would silently drop the resume flag and emit the
      // unpinned command, so say so here rather than letting the caller believe
      // the pane was pinned.
      if (resumeIdPattern?.type === 'token' && !matchesPattern(resumeIdPattern.pattern, candidate)) {
        console.log(`[Session] Not pinning resume id ${candidate} for relaunch: the CLI cannot accept that id shape`);
        continue;
      }
      if (!(await claudeTranscriptExists(candidate, configDir))) continue;
      options.resumeSessionId = candidate;
      return options;
    }
    // Nothing on disk to collide with, so the bare `--session-id <this.id>` the
    // unpinned options already carry is the correct command.
    return options;
  }

  /** The session's Claude config dir when it has been relocated (#255), else undefined. */
  private _claudeConfigDir(): string | undefined {
    // Trimmed like `claudeProjectsDir()` trims the process-wide override: the
    // envOverrides schema validates keys only, and a whitespace-only value would
    // otherwise resolve to a relative path and read "no transcript" for everything.
    return this._envOverrides?.CLAUDE_CONFIG_DIR?.trim() || undefined;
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
  private async _prepareCodexHookTrust(): Promise<void> {
    if (this._docker) return;
    this._codexHookTrust = this._codexTrustWorkspace
      ? codexHookTrustArgument(await reverieCodexHookTrust(this.workingDir))
      : undefined;
  }

  private async _prepareWorkspaceSummaryHooks(): Promise<void> {
    if (this._remote || this._docker) return;
    await prepareWorkspaceSummaryHooks(this.mode, this.workingDir);
  }

  private async _prepareManagedCodexTrust(): Promise<void> {
    this._codexTrustWorkspace = undefined;
    this._codexHookTrust = undefined;
    const options = {
      mode: this.mode,
      fullAccess: this._codexConfig?.dangerouslyBypassApprovals,
      workingDir: this.workingDir,
      owner: this._owner,
      remote: this._remote,
      docker: this._docker,
      customModel: this._customModel,
      discovered: this._muxSession?.discovered,
    };
    if (this._docker) {
      const launch = this._dockerContinuationLaunch;
      if (!launch || !(await managedCodexTrustEligible(options))) return;
      const workspace = await DockerEmployeeProviderLaunch.prototype.prepareCodexWorkspace.call(launch, this);
      // Native filesystem observations do not preserve a privilege revoked while awaiting them.
      if (!(await managedCodexTrustEligible(options))) return;
      DockerEmployeeProviderLaunch.prototype.requireFor.call(launch, this);
      this._codexTrustWorkspace = workspace.realPath;
      this._codexHookTrust =
        workspace.hooksText === null
          ? undefined
          : codexHookTrustArgument(
              reverieCodexHookTrustFromText(workspace.hooksText, [this.workingDir, workspace.realPath])
            );
      return;
    }
    this._codexTrustWorkspace = await managedCodexTrust(options);
  }

  /**
   * Force the custom-model selection's `launchModel` (pi/omp `custom/<id>`, grok's
   * `[model.<name>]` block name) onto the CLI's `model` launch param. Where that param
   * lives is registry DATA — the entry's `legacyConfigField` (`piConfig`, `grokConfig`,
   * ...) or the top-level `model` for an entry that declares none — so this stays a
   * generic reader rather than a branch per CLI. Applied on the OPTIONS only: the stored
   * `<Mode>Config` keeps whatever model the user chose at create, which is exactly what a
   * later clear must fall back to.
   */
  private _withCustomModelLaunchModel(
    options: import('./mux-interface.js').RespawnPaneOptions
  ): import('./mux-interface.js').RespawnPaneOptions {
    const launchModel = this._customModel?.launchModel;
    if (!launchModel) return options;
    const entry = getCli(this.mode);
    if (!entry) return options;
    const field = entry.launch.legacyConfigField;
    if (!field) return { ...options, model: launchModel };
    const bag = options as unknown as Record<string, unknown>;
    const existing = (bag[field] ?? {}) as Record<string, unknown>;
    return { ...options, [field]: { ...existing, model: launchModel } };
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
    // Callers MUST call this only immediately before an ACTUAL respawn (a
    // confirmed-dead pane, or a genuine remote reattach) — never while merely
    // building options that might not lead to a respawn. A fresh "Run OMP"
    // click has no _muxSession yet and must never inherit whatever omp
    // conversation happens to be newest on disk for this working directory
    // (reported live 2026-08-27, fixed in 13a19f79); this guard keeps that
    // fix intact now that resolution has moved out of the eager options build.
    if (!this._muxSession) return;
    // `resolveAndClaimOmpSessionId` scans THIS HOST's `~/.omp/agent/sessions/`, which is
    // meaningless for a remote session — the conversation and its session file live on the
    // remote host, under the REMOTE user's home. Worse than a no-op: `this.workingDir` for a
    // remote session is the remote path (e.g. `/home/user/dotfiles`), so if the local machine
    // happens to have its own omp history under a directory that mangles to the same name,
    // this would silently claim and pin a COMPLETELY UNRELATED local session's id onto a
    // remote respawn. Skip straight to the CLI's own `--continue` fallback, which the remote
    // pane command already renders (see buildRemoteLaunchCommand's omp branch) — safe there
    // because each remote respawn talks to exactly one remote pane's own omp history.
    if (this._remote) {
      this._ompConfig = { ...this._ompConfig, continueSession: true };
      return;
    }
    const resolvedId = resolveAndClaimOmpSessionId(this.workingDir);
    if (resolvedId) {
      this._ompConfig = { ...this._ompConfig, resumeSessionId: resolvedId };
      // Alias omp's own session uuid to this Reverie id — see the
      // constructor's claudeSessionId comment for why this field is the
      // (generically-named) mechanism that folds a Past-Sessions row back
      // into its live/persisted session instead of duplicating it.
      this._claudeSessionId = resolvedId;
      return;
    }
    // Nothing unclaimed on disk (the dying process never got far enough to
    // write a session file, or a sibling already claimed the only candidate)
    // — fall back to the CLI's own "most recent" heuristic.
    console.warn(
      `[Session] OMP: no session file found under ${this.workingDir} to pin --resume on respawn; falling back to ambiguous --continue`
    );
    this._ompConfig = { ...this._ompConfig, continueSession: true };
  }

  /**
   * Remember whether the CLI currently wants to be told about mouse clicks.
   *
   * The strip in {@link _handleTerminalOutput} is the ONLY place these sequences
   * exist. After it, neither the browser nor xterm can ever learn that the CLI
   * asked for mouse tracking, so `terminal.modes.mouseTrackingMode` is
   * permanently 'none' for a stripped mode. The browser hand-encodes SGR reports
   * to compensate (`_sendSyntheticSgrTap` in terminal-ui.js), and with no state
   * to consult it had to do that on EVERY click, delivering mouse reports to a
   * CLI that never asked for them. Publishing this through `toState()` is what
   * lets the browser report a click only when the CLI is listening.
   *
   * Only the TRACKING modes count. 1005/1006 select an encoding and 1007 is
   * alt-scroll; a CLI that picks SGR encoding without turning a tracking mode on
   * is not asking about clicks, and counting those would put the stray reports
   * straight back.
   *
   * This must stay in lockstep with the strip regex that calls it: a sequence
   * removed from the stream but not recorded here is one the browser can neither
   * see nor be told about.
   */
  private _recordStrippedMouseMode(seq: string): void {
    // eslint-disable-next-line no-control-regex
    const match = /\x1b\[\?(\d+)([hl])$/.exec(seq);
    if (!match) return;
    const mode = Number(match[1]);
    if (mode !== 1000 && mode !== 1001 && mode !== 1002 && mode !== 1003) return;
    if (match[2] === 'h') this._cliMouseModes.add(mode);
    else this._cliMouseModes.delete(mode);
    this._syncCliMouseTracking();
  }

  /** Emit only on a real transition: a TUI re-emitting its enable on every repaint costs nothing. */
  private _syncCliMouseTracking(): void {
    const active = this._cliMouseModes.size > 0;
    if (active === this._cliMouseTracking) return;
    this._cliMouseTracking = active;
    this.emit('mouseTrackingChanged', active);
  }

  private _handleTerminalOutput(data: string): void {
    if (data.length) this._lastOutputAt = Date.now();
    // Codex AND Claude Code emit sequences that wipe xterm.js scrollback, plus
    // mouse-tracking enables that hijack the scroll wheel so the user can't reach
    // scrollback. Claude Code does this intermittently (e.g. full-screen pickers /
    // dialogs), which is why terminal scroll-up "randomly" breaks for Claude
    // sessions on mobile and desktop until the dialog closes:
    //   - \x1b[?1049h / \x1b[?47h / \x1b[?1047h: switch to the alt buffer (no
    //     scrollback) — \x1b[?...l switches back.
    //   - \x1b[3J: erase saved lines (scrollback). (\x1b[2J / \x1b[J — erase
    //     the visible viewport — are left intact; the TUI repaints those rows.)
    //   - \x1b[?1000h / 1002h / 1003h / 1005h / 1006h / 1007h: mouse-tracking
    //     modes (X10, button-event, any-event, UTF-8, SGR, alt-scroll). Once on,
    //     xterm.js forwards wheel events to the CLI instead of scrolling the
    //     viewport, so the conversation is in scrollback but unreachable.
    //     (Focus events at ?1004 are left alone — reverie uses them for
    //     active-tab detection.)
    // Strip them at the source so neither the persisted buffer nor the live
    // SSE/WS stream carries them, keeping everything in the main buffer with
    // scrollback intact. These are controlled TUIs whose cursor-positioned
    // redraws overwrite only the cells they target, so non-erased rows keep
    // their content. Gated to Codex/Claude/Gemini (isAltScreenStripMode).
    //
    // Every OTHER mode (shell/antigravity/pi/grok/deepseek/omp) gets the NARROW strip
    // when it is tmux-backed: alt-screen toggles only, because the sequence that breaks
    // scrollback there is tmux's own client-side smcup at attach, not anything the
    // program in the pane emitted (issue #205, see isMuxAltScreenOnlyStripMode).
    // 3J and the mouse DECSETs stay, so `clear` and mouse-aware TUIs keep working.
    //
    // The MIDDLE case (isMuxMouseStripMode) is a mouse-capable full-screen TUI:
    // it needs smcup AND the mouse DECSETs gone — otherwise the pane's tracking
    // reaches xterm and every drag becomes a mouse report instead of a text
    // selection, which is what killed mark-and-copy in opencode — while 3J stays,
    // because a TUI is not a `clear` consumer.
    const fullStrip = isAltScreenStripMode(this.mode);
    const mouseStrip = isMuxMouseStripMode(this.mode, this._useMux);
    const altOnlyStrip = !fullStrip && !mouseStrip && isMuxAltScreenOnlyStripMode(this.mode, this._useMux);
    if (fullStrip || mouseStrip || altOnlyStrip) {
      // Reassemble sequences split across PTY chunk boundaries first: a chunk
      // ending mid-sequence ('\x1b[?104' now, '9h' next) would slip past the
      // strip below and leave xterm stuck in the scrollback-less alt buffer
      // until the next buffer replay. Hold back an incomplete digit-only CSI
      // tail (≤7 chars — the longest strippable intro is '\x1b[?1049') and
      // prepend it to the next chunk; complete sequences are never held.
      data = this._altScreenSeqCarry + data;
      this._altScreenSeqCarry = '';
      // eslint-disable-next-line no-control-regex
      const splitTail = data.match(/\x1b(?:\[\??[0-9]{0,4})?$/);
      if (splitTail) {
        this._altScreenSeqCarry = splitTail[0];
        data = data.slice(0, -splitTail[0].length);
        if (!data) return;
      }
      // eslint-disable-next-line no-control-regex
      data = data.replace(/\x1b\[\?(?:47|1047|1049)[hl]/g, '');
      if (fullStrip) {
        // eslint-disable-next-line no-control-regex
        data = data.replace(/\x1b\[3J/g, '');
      }
      if (fullStrip || mouseStrip) {
        data = data.replace(
          // eslint-disable-next-line no-control-regex
          /\x1b\[\?(?:1000|1001|1002|1003|1005|1006|1007)[hl]/g,
          (seq) => {
            this._recordStrippedMouseMode(seq);
            return '';
          }
        );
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
      codexArtifacts: getCli(this.mode)?.capabilities.transcript === 'codex-rollout',
    });
    for (const request of attachmentRequests) {
      const seenKey = `${request.source}:${request.path}`;
      if (this._attachmentMagicSeen.has(seenKey)) continue;
      this._attachmentMagicSeen.add(seenKey);
      if (this._attachmentMagicSeen.size > 200) {
        const oldest = this._attachmentMagicSeen.values().next().value;
        if (oldest) this._attachmentMagicSeen.delete(oldest);
      }
      this.emit('attachmentRequested', {
        sessionId: this.id,
        path: request.path,
        source: request.source,
        timestamp: Date.now(),
      });
    }

    // BufferAccumulator handles auto-trimming when max size exceeded
    this._terminalBuffer.append(data);
    this._markActivity();
    this.emit('terminal', data);
    this.emit('output', data);
  }

  async startInteractive(admitted?: () => boolean): Promise<void> {
    return this._withWorkspaceHookStart(() => this._startInteractive(admitted));
  }

  private async _startInteractive(admitted?: () => boolean): Promise<void> {
    if (this._docker?.continuation && (!this._useMux || !this._mux))
      throw new Error('Boxed Docker provider requires its original multiplexer');
    const assertAdmission = () => { if (!this._hookStartCurrent() || (admitted && !admitted())) throw new Error('Session launch authorization changed'); };
    assertAdmission();
    if (this._workerResourceLaunch && (!this._useMux || !this._mux || this._remote || this._docker))
      throw new Error('Resource replacement requires the normal local native worker multiplexer');
    if (this._closing) {
      throw new Error('Session is being closed');
    }
    // Before any fallback (a direct PTY included) can start a process: only attaching to a live pane is allowed while an
    // unsettled owner stop could still signal it (see _doSetupOrAttachMuxSession).
    if (ownerStopPending(this.id) && (!this._mux || !this._muxSession || !this._mux.muxSessionExists(this._muxSession.muxName)
      || this._mux.isPaneDead(this._muxSession.muxName)))
      throw new Error(OWNER_STOP_HELD);
    if (this._respawnBlocked) {
      throw new Error(
        'Respawn blocked: interactive PTY exited non-zero too many times in a short window (circuit breaker tripped). Restart the session to clear it.'
      );
    }
    if (this.ptyProcess) {
      // remain-on-exit keeps the attach PTY alive after the local CLI exits.
      // Recover in the same pane, retaining its PTY, listeners and identity.
      // Unknown, remote and docker panes are not evidence of a dead local CLI.
      if (
        !this.paneExitApplies ||
        !this._mux ||
        !this._muxSession ||
        this.paneLifecycleInFlight ||
        !this._mux.isPaneDead(this._muxSession.muxName)
      ) {
        throw new Error('Session already has a running process');
      }
      await this._withPaneLifecycle(async () => {
        // onlyIfDead makes the final tmux respawn refuse a pane that came alive
        // after the observation above. No process is killed by pid or pattern.
        if (!(await this._doRestartCli(true, admitted))) {
          throw new Error('The exited pane could not be restarted; its process may already be running');
        }
      });
      return;
    }
    this._ensurePaneDialogScan();
    await this.applyFullAccessDefault();
    assertAdmission();
    await this._prepareSelectedClaudeProfile();
    assertAdmission();
    await this._prepareManagedCodexTrust();
    assertAdmission();
    await this._prepareWorkspaceSummaryHooks();
    assertAdmission();
    await this._prepareCodexHookTrust();
    assertAdmission();

    // Bounds the first-run screen scan (see _answerFirstRunScreen). Armed here
    // rather than at PTY spawn so a slow mux attach still counts as startup.
    this._armFirstRunScan();

    this._resetBuffers();

    const modeLabel = getModeLabel(this.mode);
    console.log(
      `[Session] Starting interactive ${modeLabel} session` + (this._useMux ? ` (with ${this._mux!.backend})` : '')
    );

    // Seed the CLI version deterministically for LOCAL Claude sessions. The
    // banner scrape in parseClaudeCodeInfo() is unreliable — newer Claude Code
    // builds don't print "Claude Code vX.Y.Z" at startup and resumed sessions
    // never show it — which left cliVersion undefined and silently disabled
    // wheel-forwarding to Claude's own transcript (the only route to history in
    // repaint/alt-screen mode; issue #154). Remote sessions run claude on
    // another host, so a local probe wouldn't reflect their version; they get
    // their own over-ssh probe below. Cached process-wide, best-effort.
    if (cliNeedsVersionProbe(this.mode) && !this._remote && !this._docker && !this._cliVersion) {
      const probedVersion = resolveSessionCliVersion(this.mode);
      if (probedVersion) {
        this._cliVersion = probedVersion;
        this.emit('cliInfoUpdated', {
          version: this._cliVersion,
          model: this._cliModel,
          accountType: this._cliAccountType,
          latestVersion: this._cliLatestVersion,
        });
      }
    }

    // Docker sessions run claude INSIDE the container, so the local probe above
    // reports the HOST claude (wrong version, and leaving cliVersion undefined
    // silently disables wheel-forwarding, #154). Probe the IN-CONTAINER version
    // instead — deferred so the container is up after the mux attach below.
    if (cliNeedsVersionProbe(this.mode) && this._docker && !this._cliVersion) {
      const dockerMeta = this._docker;
      setTimeout(() => {
        if (this._isStopped || this._cliVersion) return;
        void probeDockerCliVersion(dockerMeta, this.mode)
          .then((version) => {
            if (!version || this._isStopped || this._cliVersion) return;
            this._cliVersion = version;
            this.emit('cliInfoUpdated', {
              version: this._cliVersion,
              model: this._cliModel,
              accountType: this._cliAccountType,
              latestVersion: this._cliLatestVersion,
            });
          })
          .catch(() => {
            /* best-effort */
          });
      }, DOCKER_CLI_VERSION_PROBE_DELAY_MS);
    }

    // Remote sessions run claude on ANOTHER HOST, so neither the local nor the
    // docker probe applies, and the banner-scrape fallback they were left with
    // is the unreliable path #154 was filed for, so remote Claude cases silently
    // never got wheel-forwarding (noted in the #205 analysis). Probe over ssh,
    // deferred so session start never waits on the ssh round-trip.
    if (cliNeedsVersionProbe(this.mode) && this._remote && !this._cliVersion) {
      const remoteMeta = this._remote;
      setTimeout(() => {
        if (this._isStopped || this._cliVersion) return;
        void probeRemoteCliVersion(remoteMeta, this.mode)
          .then((version) => {
            if (!version || this._isStopped || this._cliVersion) return;
            this._cliVersion = version;
            this.emit('cliInfoUpdated', {
              version: this._cliVersion,
              model: this._cliModel,
              accountType: this._cliAccountType,
              latestVersion: this._cliLatestVersion,
            });
          })
          .catch(() => {
            /* best-effort */
          });
      }, REMOTE_CLI_VERSION_PROBE_DELAY_MS);
    }

    // ⚠️ Hoisted, because the "third reset point" below runs unconditionally
    // AFTER the mux branch and would otherwise stomp the restored conversation
    // straight back to the launch id.
    let restoredConversation: string | undefined;
    let runtimeSelectedLaunch = false;
    let preserveRemoteConversation = false;

    // If mux wrapping is enabled, create or attach to a mux session
    if (this._useMux && this._mux) {
      try {
        const { isRestored, respawnedResumeId, respawnedDeadPane } = await this._setupOrAttachMuxSession({
          admitted,
          // Single source of truth shared with reattachRemote() (COD-108).
          respawnPaneOptions: this._buildRespawnPaneOptions(),
          createSessionOptions: {
            codexTrustWorkspace: this._codexTrustWorkspace,
            codexHookTrust: this._codexHookTrust,
            workerAttachOnly: this._workerAttachOnly,
            workerResourceLaunch: this._workerResourceLaunch,
            sessionId: this.id,
            workingDir: this.workingDir,
            mode: this.mode,
            name: this._name,
            cliName: this.cliPinnedName,
            niceConfig: this._niceConfig,
            model: this._model,
            claudeMode: this._claudeMode,
            allowedTools: this._allowedTools,
            openCodeConfig: this._openCodeConfig,
            codexConfig: this._codexConfig,
            geminiConfig: this._geminiConfig,
            antigravityConfig: this._antigravityConfig,
            piConfig: this._piConfig,
            grokConfig: this._grokConfig,
            deepSeekConfig: this._deepSeekConfig,
            ompConfig: this._ompConfig,
            resumeSessionId: this._resumeSessionId,
            claudeResumeCandidates: this._claudeLaunchCandidates(),
            envOverrides: this._launchEnvOverrides(),
            effort: this._effort,
            advisorModel: this._advisorModel,
            historyLimit: this._tmuxHistoryLimit,
            remote: this._remote,
            docker: this._docker,
            dockerContinuationLaunch:this._dockerContinuationLaunch,
            dockerContinuationView:this.#dockerContinuationView,
            owner: this._owner,
          },
          spawnErrLabel: 'mux attachment',
        });
        // A pane that was already running was only attached to: the scan armed above saw no launch of it.
        if (isRestored && !respawnedDeadPane) this._firstRunScan.attached();

        // Set claudeSessionId — when resuming, the Claude conversation ID is the
        // resumed one. `_pinOmpRespawnId()` (called just above, inside
        // `_setupOrAttachMuxSession()`'s dead-pane branch) may have JUST aliased
        // this to omp's own session uuid — that already-resolved id must win
        // over the generic `this.id` fallback, or this line clobbers it back
        // to the Reverie id
        // on every single respawn. codex needs the same fallback for the same
        // reason: its thread id lives in `_codexConfig`, so without it every
        // respawn drops a resumed codex session's alias and its Past-Sessions
        // row springs back as a duplicate that still resumes.
        // ⚠️ A RESTORED mux session is the one case where the launch id is a
        // lie: the CLI never stopped, so a `/clear` before the Reverie restart
        // already moved it to a conversation `this.id` knows nothing about. The
        // persisted chain's tail is that conversation, reported first-hand by
        // the CLI's own hook, so it outranks every fallback here. A NEW pane has
        // an empty chain and falls through to the resume/alias fallbacks.
        //
        // A dead-pane respawn is NOT that case for a CLI whose relaunch the resume
        // pin walk governs (`launch.chain === 'fallback'`): the CLI did stop, and
        // the walk may have passed over a chain tail with no transcript behind it,
        // so the conversation is whatever the respawn actually resumed. Undefined
        // there means the pane launched unpinned, which the fallbacks below name.
        const launch = getCli(this.mode)?.launch;
        runtimeSelectedLaunch = !this._remote && launch?.resumeSelection === 'claude-transcript' &&
          (respawnedDeadPane || !isRestored);
        preserveRemoteConversation = !!this._remote && launch?.resumeSelection === 'claude-transcript' &&
          this._claudeSessionIdIsFirstHand;
        const pinGovernsRespawn = respawnedDeadPane && launch?.chain === 'fallback' && !launch.resumeSelection;
        restoredConversation = pinGovernsRespawn
          ? respawnedResumeId
          : isRestored
            ? this._claudeSessionChain[this._claudeSessionChain.length - 1]
            : undefined;
        // A hook may have arrived during create/respawn: never replace its ID
        // with an archived candidate, nor turn a pending selection into a guess.
        if (!runtimeSelectedLaunch && !preserveRemoteConversation && !this._claudeSessionIdPending) {
          this._claudeSessionId =
            restoredConversation ||
            this._resumeSessionId ||
            this._ompConfig?.resumeSessionId ||
            this._codexConfig?.resumeSessionId ||
            this._resumeAliasFromConfigs() ||
            this.id;
        }

        // For NEW mux sessions: wait for readiness then clean buffer
        // For RESTORED mux sessions: leave the buffer alone - client will fetch it on tab switch
        if (!isRestored) {
          if (isExternalCliMode(this.mode)) {
            // External CLIs use custom TUIs — no ❯ prompt to detect.
            // Wait for TUI to stabilize (output stops changing), then mark ready.
            // Don't clear the buffer — the TUI's initial render IS the useful content.
            // Emit needsRefresh so the client fetches the full buffer once the TUI has rendered.
            this._armPaneSettle(false);
          } else {
            // Claude mode: wait for ❯ prompt
            this._promptCheckInterval = setInterval(() => {
              // Wait for the prompt character (❯) which means Claude is fully initialized
              const bufferValue = this._terminalBuffer.value;
              if (bufferValue.includes('❯') || bufferValue.includes('\u276f')) {
                if (this._promptCheckInterval) {
                  clearInterval(this._promptCheckInterval);
                  this._promptCheckInterval = null;
                }
                if (this._promptCheckTimeout) {
                  clearTimeout(this._promptCheckTimeout);
                  this._promptCheckTimeout = null;
                }
                // Clean the buffer - remove mux init junk before actual content
                // Strip: cursor movement (\x1b[nA/B/C/D), positioning (\x1b[n;nH),
                // clear screen (\x1b[2J), scroll region (\x1b[n;nr), and whitespace
                this._terminalBuffer.set(bufferValue.replace(LEADING_ANSI_WHITESPACE_PATTERN, ''));
                // Signal client to refresh
                this.emit('clearTerminal');
              }
            }, 50);
            // Timeout after 5 seconds if prompt not found
            this._promptCheckTimeout = setTimeout(() => {
              if (this._promptCheckInterval) {
                clearInterval(this._promptCheckInterval);
                this._promptCheckInterval = null;
              }
              this._promptCheckTimeout = null;
            }, 5000);
          }
        } else {
          this._armPaneSettle(true);
        }
      } catch (err) {
        assertAdmission();
        if (!this.#dockerContinuationView) this._assertProviderEffectAdmission();
        if (err instanceof MuxMutationRefusedError) throw err;
        if (this._workerAttachOnly || this._docker?.continuation) throw err;
        if (this._workerResourceLaunch) throw err;
        if (this.#hookStartAttempt?.operation?.attempted()) throw err;
        if (this._muxSession && this._mux?.muxSessionExists(this._muxSession.muxName)
          && !this._mux.isPaneDead(this._muxSession.muxName)) throw err;
        // Held by an unsettled owner stop: keep the pane as it is (no fallback process, no forgotten mux session).
        if (ownerStopPending(this.id)) throw err;
        console.error('[Session] Failed to create mux session, falling back to direct PTY:', err);
        this._useMux = false;
        this._muxSession = null;
      }
    }

    // Fallback to direct PTY if mux is not used
    if (!this.ptyProcess) {
      this._assertProviderLaunchAdmission();
      // Every external CLI requires tmux and has NO direct-PTY fallback, because its
      // secrets are injected with socket-scoped `tmux setenv` and so must never touch a
      // spawn command line. DeepSeek additionally needs it for the HERDR_* status-bridge
      // triple, without which the mode silently loses its definitive idle/blocked signals.
      //
      // Refusing is the only safe answer: falling back to a direct PTY would start the CLI
      // unauthenticated (or, worse, tempt a future change into passing the key as an
      // argument, where every process on the box can read it).
      if (getCli(this.mode)?.capabilities.requiresMux) {
        throw new Error(`${getModeLabel(this.mode)} sessions require tmux. Direct PTY fallback is not supported.`);
      }
      try {
        // Pass --session-id to use the SAME ID as the Reverie session
        // This ensures subagents can be directly matched to the correct tab.
        // No plan-usage statusLine exporter on this path: the ephemeral
        // `--settings` injection (resolveStatusLineCliCommand, hooks-config.ts)
        // is wired into the tmux spawn builders only, so a direct-PTY session
        // has no Claude telemetry in the header chip. Documented in
        // architecture-invariants (Plan-usage chip); tmux is the supported path.
        const args = buildInteractiveArgs(
          this.id,
          this._claudeMode,
          this._model,
          this._allowedTools,
          this._effort,
          this.cliPinnedName,
          getClaudeCliVersion(),
          this._advisorModel
        );
        this._refuseNewProviderWhileRecoveryHeld();
        assertAdmission();
        const dispatch = this._stageStartHookDispatch();
        const launch = workerPtyCommand(getClaudeBinaryPath(), args, this.workingDir, this.id, dispatch.publication);
        const launchArgs = Object.freeze([...launch.args]);
        const environment = Object.freeze({ ...buildClaudeEnv(this.id), ...dispatch.envOverrides, ...launch.env });
        const execution = Object.freeze({kind:'pty' as const,sessionId:this.id,owner:this.owner ?? null,mode:this.mode,command:JSON.stringify([launch.binary,launchArgs]),cwd:this.workingDir,environment});
        await dispatch.publication!.prepare(this, execution);
        this.ptyProcess = spawnPtyWithHelperRepair(() => {
          assertAdmission();
          this._assertProviderLaunchAdmission();
          dispatch.onDispatch();
          dispatch.publication!.assertClaimed(this, execution);
          return pty.spawn(launch.binary, [...launchArgs], {
            name: 'xterm-256color',
            cols: 120,
            rows: 40,
            cwd: this.workingDir,
            // Merge envOverrides after buildClaudeEnv so user settings shadow defaults.
            env: { ...environment },
          });
        });
        this._notePtySpawnGeometry(120, 40);
      } catch (spawnErr) {
        console.error('[Session] Failed to spawn Claude PTY:', spawnErr);
        this._status = 'stopped';
        this.emit('error', `Failed to start Claude: ${spawnErr}`);
        throw new Error(`Failed to spawn Claude process: ${spawnErr}`);
      }
    }

    // Set claudeSessionId — when resuming, the Claude conversation ID is the resumed one.
    // Mirrors the mux branch above and must not clobber it: this line runs
    // unconditionally after both the mux and direct-PTY paths, so it also needs
    // the ompConfig and codexConfig fallbacks or it stomps the mux branch's
    // correctly-resolved OMP/codex alias back to this.id on every mux/plain-
    // reattach boot recovery (the "third reset point" — see DECISIONS.md).
    // For the same reason it needs `restoredConversation`: on a RESTORED mux
    // attach the CLI never stopped and may have `/clear`ed before the restart,
    // so the launch id is a lie and the chain's tail is the live conversation.
    // It is empty on every other path, so those paths keep the alias chain.
    if (!runtimeSelectedLaunch && !preserveRemoteConversation && !this._claudeSessionIdPending) {
      this._claudeSessionId =
        restoredConversation ||
        this._resumeSessionId ||
        this._ompConfig?.resumeSessionId ||
        this._codexConfig?.resumeSessionId ||
        this._resumeAliasFromConfigs() ||
        this.id;
    }

    this._bindInteractivePty();
  }

  /** Normal interactive client listeners, also used for non-destructive viewer repair. */
  private _bindInteractivePty(checkFullAccess = true): void {
    const client = this.ptyProcess!;
    this._pid = client.pid;
    console.log('[Session] Interactive PTY spawned with PID:', this._pid);
    if (checkFullAccess) this.fullAccessCheck = this._scheduleFullAccessCheck(this._muxSession?.pid);

    client.onData((rawData: string) => {
      if (this.ptyProcess !== client) return;
      // Filter out focus escape sequences and Ctrl+L (form feed)
      const data = rawData.replace(FOCUS_ESCAPE_FILTER, '').replace(CTRL_L_PATTERN, ''); // Remove Ctrl+L
      if (!data) return; // Skip if only filtered sequences

      this._handleTerminalOutput(data);

      // === Answer the provider's first-run screens (theme, notes, trust, bypass) ===
      this._answerFirstRunScreen();

      // === Idle/working detection runs on every chunk (latency-sensitive) ===
      this._detectInteractiveActivity(data);

      // === Expensive processing (ANSI strip, Ralph, bash parser) is throttled ===
      // Instead of running regex-heavy parsers on every PTY chunk, we accumulate
      // raw data and process at most every EXPENSIVE_PROCESS_INTERVAL_MS.
      // This dramatically reduces CPU load with multiple busy sessions.
      const now = Date.now();
      const elapsed = now - this._lastExpensiveProcessTime;
      if (elapsed >= Session.EXPENSIVE_PROCESS_INTERVAL_MS) {
        // Process immediately — include any previously accumulated data
        this._lastExpensiveProcessTime = now;
        const accumulated = this._pendingCleanData ? this._pendingCleanData + data : data;
        this._pendingCleanData = '';
        if (this._expensiveProcessTimer) {
          clearTimeout(this._expensiveProcessTimer);
          this._expensiveProcessTimer = null;
        }
        this._processExpensiveParsers(accumulated);
      } else {
        // Accumulate for deferred processing
        this._pendingCleanData += data;
        // Cap accumulated size to prevent unbounded growth
        if (this._pendingCleanData.length > 64 * 1024) {
          this._pendingCleanData = this._pendingCleanData.slice(-32 * 1024);
        }
        // Schedule deferred processing if not already scheduled
        if (!this._expensiveProcessTimer) {
          this._expensiveProcessTimer = setTimeout(() => {
            this._expensiveProcessTimer = null;
            this._lastExpensiveProcessTime = Date.now();
            const pending = this._pendingCleanData;
            this._pendingCleanData = '';
            if (pending) {
              this._processExpensiveParsers(pending);
            }
          }, Session.EXPENSIVE_PROCESS_INTERVAL_MS - elapsed);
        }
      }
    });

    client.onExit(({ exitCode }) => {
      if (this.ptyProcess !== client) return;
      if ((this._workerBacked || this._docker?.continuation) && this._muxSession && !this._isStopped) this._viewerClientLost = true;
      console.log('[Session] Interactive PTY exited with code:', exitCode);
      // COD-118: record the exit in the circuit breaker BEFORE status bookkeeping.
      // A clean (0) exit resets the counter; rapid non-zero repeats trip it.
      const breakerResult = this._ptyExitBreaker.recordExit(exitCode, Date.now());
      this.ptyProcess = null;
      this._pid = null;
      this._status = 'idle';
      this._awaitingIdleConfirmation = false;
      this._activityStreak = null;
      // Clear all timers to prevent memory leaks
      if (this.activityTimeout) {
        clearTimeout(this.activityTimeout);
        this.activityTimeout = null;
      }
      if (this._promptCheckInterval) {
        clearInterval(this._promptCheckInterval);
        this._promptCheckInterval = null;
      }
      if (this._promptCheckTimeout) {
        clearTimeout(this._promptCheckTimeout);
        this._promptCheckTimeout = null;
      }
      // Clear expensive processing timer and flush any pending data
      if (this._expensiveProcessTimer) {
        clearTimeout(this._expensiveProcessTimer);
        this._expensiveProcessTimer = null;
      }
      this._pendingCleanData = '';
      // If using mux, mark the session as detached but don't kill it
      if (this._muxSession && this._mux) {
        this._mux.setAttached(this.id, false);
      }
      // COD-118: if the breaker tripped, surface an error state and block the NEXT
      // respawn so recovery/reconnect callers stop looping. Still emit 'exit' below
      // for normal cleanup. Cleared by an explicit user restart (resetRespawnBreaker()).
      if (breakerResult.tripped && !this._respawnBlocked) {
        this._respawnBlocked = true;
        this._status = 'error';
        console.error(
          `[Session] PTY exit circuit breaker tripped for ${this.id} (${breakerResult.count} non-zero exits within window); blocking respawn.`
        );
        this.emit('respawnBreakerTripped', { count: breakerResult.count });
      }
      this.emit('exit', exitCode);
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
    this._ptyExitBreaker.reset();
    this._respawnBlocked = false;
  }

  /** Whether the interactive-PTY exit circuit breaker is currently tripped (COD-118). */
  get respawnBlocked(): boolean {
    return this._respawnBlocked;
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
   * is armed a one-shot timer re-enters this method; every exit route goes
   * through _clearAllTimers().
   *
   * What keeps a key off a live conversation is FirstRunScan: armed only by a
   * launch, a startup window that only an answered first-run screen extends, an
   * attempt budget per screen, and a permanent end at the first sight of the
   * composer.
   */
  private _answerFirstRunScreen(): void {
    const scan = this._firstRunScan;
    if (!scan.active || this._isStopped) return;
    if (!this._firstRunTimer) this._scheduleFirstRunRead();
    if (this._viewerInputHeld) return;
    if (!scan.due(Date.now())) return;
    // The next read is measured from this one, so it lands outside the throttle.
    this._scheduleFirstRunRead();

    if (!this._mux || !this._muxSession) {
      this._applyFirstRunFrame(this._terminalBuffer.value.slice(-FIRST_RUN_SCAN_BYTES));
      return;
    }
    // This runs from a timer: a pane that cannot be read is simply read again on the next one.
    let frame: string | null | Promise<string | null | undefined>;
    try {
      frame = this._readPaneStatus();
    } catch {
      return;
    }
    if (frame instanceof Promise) {
      void frame.then(
        (text) => {
          if (typeof text === 'string') this._applyFirstRunFrame(text);
        },
        () => {}
      );
    } else if (typeof frame === 'string') this._applyFirstRunFrame(frame);
  }

  /** Act on one frame the scan claimed: at most one key, charged to the screen it answers. */
  private _applyFirstRunFrame(text: string): void {
    if (this._isStopped || this._viewerInputHeld) return;
    const scan = this._firstRunScan;
    const step = scan.read(Date.now(), text, { composerMark: getCli(this.mode)?.capabilities.composerReadyMark });
    if (step.action === 'ended') {
      if (step.reason === 'attempts')
        console.warn(`[Session] ${step.screen?.label ?? 'A first-run screen'} did not clear after retries: ${this.id}`);
      return;
    }
    if (step.action !== 'press') return;
    const { screen, key, attempt } = step;
    const move = key === SCREEN_KEY_CONFIRM ? 'confirming' : 'moving the selection';
    console.log(`[Session] Answering ${screen.label} for: ${this.id} (attempt ${attempt}, ${move})`);
    this.writeViaMux(key).then(
      (sent) => {
        // Refused before it reached the pane (input held, pane replaced): not an attempt at the screen.
        if (!sent) scan.refund(screen.id);
      },
      (error: unknown) => {
        // An unconfirmed write now holds this session's input; the key is never sent again from here.
        console.warn(`[Session] Could not answer ${screen.label} for: ${this.id}:`, getErrorMessage(error));
      }
    );
  }

  /** A pane was launched or respawned: its CLI may show its first-run screens (again). */
  private _armFirstRunScan(): void {
    this._firstRunScan.arm(Date.now());
    this._scheduleFirstRunRead();
  }

  /**
   * One-shot re-entry of the scan. The +100ms puts it OUTSIDE the scan's read
   * throttle; firing at exactly the boundary would let the read be refused and
   * leave a screen sitting until some unrelated output arrived.
   */
  private _scheduleFirstRunRead(): void {
    if (this._firstRunTimer) clearTimeout(this._firstRunTimer);
    this._firstRunTimer = null;
    if (!this._firstRunScan.active || this._isStopped) return;
    this._firstRunTimer = setTimeout(() => {
      this._firstRunTimer = null;
      this._answerFirstRunScreen();
    }, FIRST_RUN_RETRY_MS + 100);
    this._firstRunTimer.unref?.();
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
    const mux = this._mux;
    const pane = this._muxSession;
    if (!mux || !pane) return null;
    const text = mux.capturePaneTextAsync
      ? await mux.capturePaneTextAsync(pane.muxName, undefined, { escapes: true }).catch(() => null)
      : mux.capturePaneText?.(pane.muxName, undefined, { escapes: true });
    return typeof text === 'string' ? text : null;
  }

  /** The visible screen as plain text without blocking the server (for periodic reads), or null. */
  async readScreenAsync(): Promise<string | null> {
    const mux = this._mux;
    const pane = this._muxSession;
    if (!mux || !pane) return null;
    const text = mux.capturePaneTextAsync
      ? await mux.capturePaneTextAsync(pane.muxName).catch(() => null)
      : mux.capturePaneText?.(pane.muxName);
    return typeof text === 'string' ? text : null;
  }

  /** Re-read the pane for an open dialog now, e.g. right after the office dismissed one. */
  refreshPaneDialog(): void {
    this._refreshPaneDialog(false);
  }

  /**
   * The known provider start-up screen this pane shows right now, and whether
   * the office is still answering it. Read-only: one pane capture, no input.
   * Null when the pane shows none of them, cannot be read, or is at its composer.
   * For a caller that found the session short of its composer and has to say why.
   */
  startupScreen(): StartupScreenStatus | null {
    const text = this._mux && this._muxSession ? this._mux.capturePaneText?.(this._muxSession.muxName) : null;
    return this._startupScreenOf(text);
  }

  /** `startupScreen`, read without holding the event loop while the pane answers: the same capture and answer. */
  async startupScreenAsync(): Promise<StartupScreenStatus | null> {
    return this._startupScreenOf(await this.readScreenAsync());
  }

  /**
   * The office process before this one proved this pane parked on a start-up screen, short of its composer, and this
   * process only attached to it after the office restarted. Carry that launch evidence over (`FirstRunScan.carried`),
   * so that a screen no row of the table names is not lost to the restart. True when it was carried, false when there
   * is nothing to carry, undefined while the pane is not attached yet. Never types anything.
   */
  carryParkedLaunch(): boolean | undefined {
    if (this.paneLifecycleInFlight || !this._mux || !this._muxSession) return undefined;
    return this._firstRunScan.carried();
  }

  private _startupScreenOf(text: string | null | undefined): StartupScreenStatus | null {
    if (typeof text !== 'string') return null;
    const scan = this._firstRunScan;
    const cli = getCli(this.mode)?.capabilities;
    const composerMark = cli?.composerReadyMark;
    // A composer seen here counts for the launch like one the scan saw: the pane reached it, for good.
    if (showsComposer(text, composerMark)) scan.composerSeen();
    const status = readStartupScreen(text, scan, Date.now(), { composerMark, composerGlyph: cli?.workDetect?.promptGlyph });
    // A screen the office does not answer is logged once per launch by its shape, so a table row can be written for it.
    if (status && status.kind === 'first-run' && !status.answering && status.shown !== 'words' && !this._isWorking && scan.claimShape(status.id))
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
    if (data.includes(workDetect?.promptGlyph ?? '❯')) {
      // Only start a new timeout if we're not already awaiting idle confirmation.
      // This prevents status bar redraws (which include the prompt) from resetting it.
      if (!this._awaitingIdleConfirmation) {
        if (this.activityTimeout) clearTimeout(this.activityTimeout);
        this._awaitingIdleConfirmation = true;
        this.activityTimeout = setTimeout(() => this._confirmIdle(), IDLE_DETECTION_DELAY_MS);
      }
    }

    // Detect when Claude starts working (thinking, writing, etc).
    // Fast path: spinner characters on raw data (Unicode, never inside ANSI sequences).
    if (SPINNER_PATTERN.test(data)) this._markWorking();

    // Activity fallback: current Claude Code animates `✻ Actualizing…` instead of a
    // braille spinner, so the fast path above misses entire turns, and matching the
    // new status line does not rescue it either (tmux repaints partially, so the
    // complete line reaches the PTY only every few tens of seconds). An unbroken run
    // of repaints is the signal that survives. See session-activity.ts for the
    // measurement. This needs a pane Reverie can read: without a glyph to arm the idle
    // confirmation, a session latches busy forever. A CLI that declares work detection
    // supplies its own glyph, and the non-external modes keep the run they always had.
    if (workDetect || !isExternalCliMode(this.mode)) {
      this._activityStreak = trackActivityStreak(this._activityStreak, Date.now());
      // A streak is the TRIGGER to look, not the verdict: typing into the composer
      // also produces a steady stream of repaints. The screen settles it, and only
      // an explicit "no working line" vetoes; a probe that cannot read the pane
      // (null) leaves the streak in charge.
      if (!this._isWorking && !this._paneWorkProbe && isSustainedActivity(this._activityStreak)) {
        const status = this._probePaneWorking();
        const mark = (working: boolean | null | undefined) => {
          if (working !== undefined && working !== false &&
              isSustainedActivity(this._activityStreak) && !isPaneQuiet(this._lastActivityAt, Date.now()))
            this._markWorking();
        };
        if (status instanceof Promise) void status.then(mark);
        else mark(status);
      }
    }
  }

  /** A status read may run across an input event, respawn, or viewer replacement. */
  private _readPaneStatus(): string | null | Promise<string | null | undefined> {
    const mux = this._mux;
    const pane = this._muxSession;
    if (!mux || !pane) return null;
    if (!mux.capturePaneTextAsync) return mux.capturePaneText?.(pane.muxName) ?? null;
    if (this._paneStatusRead) return this._paneStatusRead;
    const pid = pane.pid;
    const pty = this.ptyProcess;
    const mode = this.mode;
    const owner = this.owner;
    const pending: Promise<string | null | undefined> = mux.capturePaneTextAsync(pane.muxName)
      .catch(() => null)
      .then((text) =>
        this._paneStatusRead === pending && this._mux === mux && this._muxSession === pane &&
        pane.pid === pid && this.ptyProcess === pty && this.mode === mode && this.owner === owner &&
        !this._isStopped && !this._closing
          ? text
          : undefined
      )
      .finally(() => {
        if (this._paneStatusRead === pending) this._paneStatusRead = undefined;
      });
    this._paneStatusRead = pending;
    return pending;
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
   * Costs one `capture-pane`, floored at PANE_PROBE_MIN_INTERVAL_MS per session
   * and only ever called at a transition, never on the output hot path.
   *
   * @returns true/false when the screen could be read, undefined when the pane
   * changed during the read, or null when it could not be read
   *   (no mux, capture failed, tests). Callers must treat null as "no evidence"
   *   and fall back to their stream heuristics.
   */
  private _probePaneWorking(): boolean | null | Promise<boolean | null | undefined> {
    if (!this._mux || !this._muxSession) return null;
    if (this._paneWorkProbe) return this._paneWorkProbe;
    const now = Date.now();
    if (now - this._lastPaneProbeAt < PANE_PROBE_MIN_INTERVAL_MS) return this._lastPaneProbeWorking;
    this._lastPaneProbeAt = now;
    const frame = this._readPaneStatus();
    if (!(frame instanceof Promise)) return this._applyPaneWorkProbe(frame);
    const pending: Promise<boolean | null | undefined> = frame
      .then((text) => text === undefined || this._paneWorkProbe !== pending ? undefined : this._applyPaneWorkProbe(text))
      .finally(() => {
        if (this._paneWorkProbe === pending) this._paneWorkProbe = undefined;
      });
    this._paneWorkProbe = pending;
    return pending;
  }

  private _applyPaneWorkProbe(text: string | null): boolean | null {
    // A turn that ended by handing off to workers the CLI waits for is work too: the
    // composer is up and the pane is quiet, but the next turn starts without the user.
    this._lastPaneProbeWorking =
      text === null ? null : this._workingLinePattern().test(text) || this._paneAwaitsWorkers(text);
    this._readWatching(text);
    this._readPaneDialog(text, this._lastPaneProbeWorking === true);
    this._readScreenModel(text);
    return this._lastPaneProbeWorking;
  }

  /**
   * Read the model the CLI's own footer names off the same capture, for a CLI whose
   * registry entry declares `capabilities.modelDetect`.
   *
   * Unlike `_readWatching`, a capture that could not be read, or a footer the pattern
   * does not find (a popup covering it, a footer turned off), KEEPS the last model. The
   * two are not symmetric: background work ends and its badge must go, while a model does
   * not stop running because something was drawn over the row that names it.
   */
  private _readScreenModel(paneText: string | null): void {
    if (paneText === null) return;
    const pattern = this._modelLinePattern();
    if (!pattern) return;
    const model = readScreenModel(paneText, pattern, this._modelLineRows, {
      rejectWords: this._modelRejectWords,
      // A footer field equal to the folder this session runs in is the folder, never the
      // model: the generic half of the rule, for every CLI.
      cwdBasename: basename(this.workingDir),
    });
    if (model) this.noteReportedModel('screen', model);
  }

  /**
   * The regex reading this CLI's model off its footer, or null for a CLI that declares
   * none. Compiled once per session through `compileVersionRegex()` (null, never a throw,
   * for a pattern it refuses), like the working- and watching-line patterns.
   */
  private _modelLinePattern(): RegExp | null {
    if (this._modelLineRe === undefined) {
      const detect = getCli(this.mode)?.capabilities.modelDetect;
      this._modelLineRe = detect?.screenLine ? compileVersionRegex(detect.screenLine) : null;
      this._modelLineRows = detect?.screenLines ?? 1;
      this._modelRejectWords = detect?.rejectWords ?? [];
    }
    return this._modelLineRe;
  }

  /**
   * Record a model the running CLI reported for itself: its statusline (claude's
   * exporter, via `POST /api/status-telemetry`) or its own footer. The newest report
   * wins whatever its source. An empty or unprintable report changes nothing.
   *
   * @returns true when the reported model changed (and `displayModelChanged` was emitted)
   */
  noteReportedModel(source: ReportedModelSource, raw: unknown): boolean {
    const model = sanitizeModelName(raw);
    if (!model) return false;
    if (this._reportedModel?.model === model && this._reportedModel.source === source) return false;
    this._reportedModel = { model, source };
    // The status does not change with it, so it needs a broadcast (and a persist) of its own.
    this.emit('displayModelChanged');
    return true;
  }

  /**
   * The model this session runs as far as the server knows, and where that came from:
   * the custom endpoint's model, else the newest report from the CLI, else the launch
   * model (src/session-display-model.ts). Undefined when none is known.
   */
  get displayModel(): DisplayModel | undefined {
    return resolveDisplayModel({
      customModelId: this._customModel?.modelId,
      reported: this._reportedModel,
      configModel: this._configModel,
      launchModel: launchModelFor(this.mode, this._launchOptionBag()),
    });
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
    const gen = ++this._configModelGen;
    const overrides = this._envOverrides;
    resolveConfigModel(name, {
      config: legacyConfigForMode(this.mode, this._launchOptionBag()),
      // The session's own env first (already clamped for a non-granted owner), then the
      // server's: what the pane's CLI inherits.
      env: (key) => overrides?.[key] ?? process.env[key],
    }).then(
      (model) => {
        if (gen !== this._configModelGen || this._isStopped) return;
        // Sanitized where it is published (resolveDisplayModel), like every source.
        const next = model || null;
        if (next === this._configModel) return;
        this._configModel = next;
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
  /**
   * Note a dialog or full-screen panel (trust dialog, auto-mode setup, a login prompt)
   * that holds the session while no turn runs: the pane is quiet and looks idle, yet
   * nothing happens until the user answers it. A capture that could not be read keeps
   * the last answer; a running turn clears it.
   */
  private _readPaneDialog(paneText: string | null, working: boolean): void {
    if (paneText === null && !working) return;
    const next = working ? null : paneDialogFooter(paneText);
    if (next === this._paneDialog) return;
    this._paneDialog = next;
    this.emit('paneDialogChanged');
  }

  /**
   * Re-read the screen of an idle pane every PANE_DIALOG_SCAN_MS. The working probe
   * runs only at transitions, so a dialog that opens while the session already sits
   * idle (or one left open across a Reverie restart) would otherwise never be seen.
   * One capture per idle session per interval; a working or pane-less session costs
   * nothing.
   */
  /**
   * Input reached a pane that shows a dialog: re-read it shortly, so answering it from
   * the dashboard (Esc, a picker choice) clears the chip at once rather than at the
   * next 30 s scan. One pending re-read at a time; nothing happens without a dialog.
   */
  private _recheckPaneDialogSoon(): void {
    if (this._paneDialog === null || this._paneDialogRecheck || this._isStopped) return;
    this._paneDialogRecheck = setTimeout(() => {
      this._paneDialogRecheck = null;
      this._refreshPaneDialog(false);
    }, PANE_DIALOG_RECHECK_MS);
    this._paneDialogRecheck.unref?.();
  }

  private _ensurePaneDialogScan(): void {
    if (this._paneDialogScanTimer || this._isStopped) return;
    this._paneDialogScanTimer = setInterval(guardedCallback('pane dialog scan', () => this._refreshPaneDialog(true)), PANE_DIALOG_SCAN_MS);
    this._paneDialogScanTimer.unref?.();
  }

  private _refreshPaneDialog(onlyIdle: boolean): void {
    if (onlyIdle && this._isWorking) return;
    const frame = this._readPaneStatus();
    const apply = (text: string | null | undefined) => {
      if (typeof text === 'string' && (!onlyIdle || !this._isWorking))
        this._readPaneDialog(text, this._isWorking || this._workingLinePattern().test(text));
    };
    if (frame instanceof Promise) void frame.then(apply);
    else apply(frame);
  }

  private _readWatching(paneText: string | null): void {
    const pattern = this._watchingLinePattern();
    if (!pattern) return;
    // `null` is "the screen could not be read". That is no evidence either way, so the
    // label falls to null (and the change is announced below like any other).
    const label = paneText === null ? null : watchingLabel(paneText, pattern, this._watchingWindow);
    if (label === this._watching) return;
    this._watching = label;
    // ⚠️ This CHANGES while the session's status does not, so it needs an event of its
    // own. The label is usually set on the idle transition, which broadcasts anyway, but
    // it CLEARS when the work ends — and for a CLI whose background work ends without
    // taking a turn (measured on codex: a background terminal finishing repaints the row
    // away and nothing else happens) the session is idle before and after. Without this,
    // the server knew the badge was gone and every open page went on drawing it until
    // some unrelated event arrived.
    this.emit('watchingChanged');
  }

  /**
   * The regex matching this CLI's background-work chip, or null for a CLI whose registry
   * entry declares none. Compiled once per session, like the working-line pattern, and
   * null rather than a fallback: no other CLI has been measured drawing such a chip, and
   * guessing one would badge sessions on the strength of an unread screen.
   */
  private _watchingLinePattern(): RegExp | null {
    if (this._watchingLineRe === undefined) {
      // The pattern and the window it runs over are one decision, so they are resolved
      // together: how far up the screen a CLI's row can sit is as much a property of its
      // layout as the row itself. Claude writes on the last row and keeps the default,
      // Codex pins one above its composer and declares more.
      const detect = getCli(this.mode)?.capabilities.workDetect;
      this._watchingLineRe = detect?.watchingLine ? compileVersionRegex(detect.watchingLine) : null;
      this._watchingWindow = detect?.watchingLines ?? WATCHING_TAIL_LINES;
    }
    return this._watchingLineRe;
  }

  /**
   * Whether the newest turn on this screen ended waiting for workers the CLI started
   * (Claude's `✻ Waiting for 1 dynamic workflow to finish`). False for a CLI whose
   * registry entry declares no `awaitingLine`. See `isAwaitingWorkers()`.
   */
  private _paneAwaitsWorkers(paneText: string): boolean {
    if (this._awaitingLineRe === undefined) {
      const src = getCli(this.mode)?.capabilities.workDetect?.awaitingLine;
      this._awaitingLineRe = src ? compileVersionRegex(src) : null;
    }
    if (!this._awaitingLineRe) return false;
    const glyph = getCli(this.mode)?.capabilities.workDetect?.promptGlyph ?? '❯';
    return isAwaitingWorkers(paneText, this._awaitingLineRe, glyph);
  }

  /**
   * The regex matching this CLI's "a turn is running" status line.
   *
   * Compiled once per session and cached: `_probePaneWorking` runs it against a whole
   * pane capture on a timer, and the throttled text detector runs it against every
   * accumulated chunk. A CLI that declares no pattern falls back to Claude's, which is
   * the pattern every session used before the registry carried one.
   */
  private _workingLinePattern(): RegExp {
    if (this._workingLineRe === undefined) {
      const src = getCli(this.mode)?.capabilities.workDetect?.workingLine;
      // Same guard the schema applies, not a second opinion: `compileVersionRegex()` is
      // what keeps a nested quantifier out of this pattern, and this one runs on the PTY
      // hot path. It returns null rather than throwing, and Claude's pattern is the
      // fallback every session used before the registry carried one.
      this._workingLineRe = (src ? compileVersionRegex(src) : null) ?? CLAUDE_WORKING_LINE_PATTERN;
    }
    return this._workingLineRe;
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
    if (this._isWorking) return;
    this._isWorking = true;
    this._status = 'busy';
    // A turn running means no dialog is holding the session any more.
    if (this._paneDialog !== null) {
      this._paneDialog = null;
      this.emit('paneDialogChanged');
    }
    this.emit('working');
    this._autoOps.notifyWorking();
  }

  /**
   * Decide whether the armed idle confirmation is real.
   *
   * A ❯ sighting alone means nothing (Claude redraws the composer through the
   * whole turn), so the pane must ALSO have gone quiet. While output is still
   * flowing the check re-arms instead of concluding. That loop is a timestamp
   * compare every IDLE_RECHECK_MS and ends the moment the pane falls silent.
   */
  private _confirmIdle(): void {
    if (this._isStopped) {
      this._awaitingIdleConfirmation = false;
      return;
    }
    if (!isPaneQuiet(this._lastActivityAt, Date.now())) {
      this.activityTimeout = setTimeout(() => this._confirmIdle(), IDLE_RECHECK_MS);
      return; // stays _awaitingIdleConfirmation, so ❯ redraws do not pile up timers
    }
    // Quiet is necessary but NOT sufficient: a turn can go silent mid-tool-call.
    // Ask the screen before concluding, and keep asking on a slow cadence.
    const timer = this.activityTimeout;
    const probe = this._probePaneWorking();
    const confirm = (working: boolean | null | undefined) => {
      if (this._isStopped || this.activityTimeout !== timer) return;
      if (working === undefined || !isPaneQuiet(this._lastActivityAt, Date.now())) {
        this.activityTimeout = setTimeout(() => this._confirmIdle(), IDLE_RECHECK_MS);
        return;
      }
      this._finishIdleConfirmation(working);
    };
    if (probe instanceof Promise) void probe.then(confirm);
    else confirm(probe);
  }

  private _finishIdleConfirmation(working: boolean | null): void {
    if (working === true) {
      this._markWorking();
      this.activityTimeout = setTimeout(() => this._confirmIdle(), PANE_PROBE_RECHECK_MS);
      return;
    }
    this._awaitingIdleConfirmation = false;
    this.activityTimeout = null;
    // Emit idle if either:
    // 1. Claude was working and is now at prompt (normal case)
    // 2. Session just started and is ready (status is 'busy' but _isWorking is false)
    const wasWorking = this._isWorking;
    if (wasWorking || this._status === 'busy') this._concludeIdle(wasWorking);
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
    this._isWorking = false;
    this._status = 'idle';
    this._lastPromptTime = Date.now();
    // Only a finished turn proves omp has written its session file; a pane that is
    // merely ready has nothing to resolve yet and could claim a neighbour's file.
    if (turnEnded) this._maybeCaptureOmpSessionId();
    this.emit('idle');
    this._capacityRetry?.check();
  }

  /**
   * Arm the launch settle (`_settlePaneStartup`) for a pane `startInteractive()` just
   * started or re-attached, when one applies:
   * - a NEW pane of an external CLI, whose TUI has no ❯ for the Claude wait to find;
   * - a RESTORED pane (Reverie restart, auto-reattach, tile Attach) of a CLI that
   *   declares no `capabilities.workDetect`. It is `busy` from `_resetBuffers()` like a
   *   new pane, and with no composer glyph to arm `_confirmIdle()` nothing else would
   *   ever settle it. A restored claude or codex pane is left to its glyph, which
   *   reads the screen first, so a restart in mid-turn is never called idle.
   */
  private _armPaneSettle(isRestored: boolean): void {
    const applies = isRestored ? !getCli(this.mode)?.capabilities.workDetect : isExternalCliMode(this.mode);
    if (!applies) return;
    const armedAt = Date.now();
    this._promptCheckTimeout = setTimeout(() => this._settlePaneStartup(!isRestored, armedAt), 3000);
  }

  /**
   * The launch settle: 3 s after a NEW external-CLI pane spawned, or after ANY pane of a
   * CLI without work detection was re-attached, its TUI is taken to have rendered. A pane
   * still in its spawn-time `busy` is concluded idle (announced, see `_concludeIdle`),
   * then, for a new pane, the browser is told to refetch the rendered screen.
   *
   * ⚠️ This used to set `_status = 'idle'` without an event. When the launch paint
   * never tripped `_markWorking()`, the later `_confirmIdle()` found the status
   * already idle and emitted nothing, so no browser ever learned the pane was ready.
   *
   * A pane is left to `_confirmIdle()` only when its CLI declares
   * `capabilities.workDetect` (its composer glyph arms that confirmation, which reads
   * the screen first) AND it is already working, or a prompt was submitted since the
   * timer was armed: a turn started 2.9 s in is not marked working before the deferred
   * parsers run, and an idle edge here would end a send-and-wait registered for it.
   * For every other CLI this timer is the only thing that ever settles a fresh pane,
   * so it settles it even if a stray spinner glyph in the launch paint latched
   * `_isWorking`.
   *
   * @param refreshScreen emit `needsRefresh` (a new pane; an attach refetches by itself)
   * @param armedAt when the timer was armed (a submit at or after it means a prompt)
   */
  private _settlePaneStartup(refreshScreen: boolean, armedAt: number): void {
    this._promptCheckTimeout = null;
    if (this._isStopped) return;
    const busyWithTurn = this._isWorking || this.lastSubmitAt >= armedAt;
    const leaveToConfirm = busyWithTurn && !!getCli(this.mode)?.capabilities.workDetect;
    if (this._status === 'busy' && !leaveToConfirm) this._concludeIdle(false);
    if (refreshScreen) this.emit('needsRefresh');
  }

  /**
   * A brand-new omp session (never yet respawned, so
   * {@link _pinOmpRespawnId} has never run) has no captured
   * omp-native session id: `_claudeSessionId` still defaults to this
   * session's OWN Reverie id from the constructor. Until something aliases
   * it, the omp history scan's row for this exact conversation (keyed by
   * omp's own uuid) merges with nothing and shows up a second time. The
   * first turn going idle is the first moment omp has definitely written
   * its session file, so resolve and alias it here — best-effort, and only
   * once (skips once `_claudeSessionId` differs from `this.id`, whether from
   * this capture or a resume/respawn that already resolved one).
   */
  private _maybeCaptureOmpSessionId(): void {
    if (getCli(this.mode)?.capabilities.transcript !== 'omp-jsonl' || this._claudeSessionId !== this.id) return;
    // Same host-local-filesystem trap as `_pinOmpRespawnId`: the omp session file for a
    // remote session lives on the remote host, not here, so scanning locally risks aliasing
    // this session onto an unrelated local omp conversation that happens to mangle to the
    // same directory name. Never resolvable from here — skip.
    if (this._remote) return;
    try {
      const resolvedId = resolveAndClaimOmpSessionId(this.workingDir);
      if (resolvedId) {
        this._claudeSessionId = resolvedId;
        this._ompConfig = { ...this._ompConfig, resumeSessionId: resolvedId };
      }
    } catch {
      // Best-effort: a failed capture just means the next respawn tries again.
    }
  }

  /**
   * Process expensive parsers (ANSI strip, Ralph, bash tool, token, CLI info, task descriptions).
   * Called on a throttled schedule (every EXPENSIVE_PROCESS_INTERVAL_MS) instead of on every
   * PTY data chunk. Receives accumulated raw data to process in one batch.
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
    if (!this._isWorking && getCli(this.mode)?.capabilities.workDetect) {
      if (this._workingLinePattern().test(getCleanData())) this._markWorking();
    }

    // A turn that died at model capacity before it ever looked busy never reaches _concludeIdle; its error text does arrive here.
    this._capacityRetry?.noteOutput(rawData);

    // Skip Claude-specific parsers for external CLI sessions (Ralph tracker,
    // BashToolParser, token + CLI-info parsing all depend on Claude's output format).
    if (isExternalCliMode(this.mode)) return;

    // Forward to Ralph tracker to detect Ralph loops and todos
    // (opencode sessions already returned early at line 1209)
    if (this._ralphTracker.enabled || !this._ralphTracker.autoEnableDisabled) {
      this._ralphTracker.processCleanData(getCleanData());
    }

    // Forward to Bash tool parser to detect file-viewing commands
    if (this._bashToolParser.enabled) {
      this._bashToolParser.processCleanData(getCleanData());
    }

    // Usage-limit pause detection (auto-resume on usage limit)
    if (this._autoOps.autoResumeEnabled) {
      this._autoOps.processCleanData(getCleanData());
    }

    // Parse token count from status line (e.g., "123.4k tokens" or "5234 tokens")
    if (rawData.includes('token')) {
      this.parseTokensFromStatusLine(getCleanData());
    }

    // Parse Claude Code CLI info (version, model, account type) from startup
    if (!this._cliInfoParsed) {
      this.parseClaudeCodeInfo(getCleanData());
    }

    // Parse task descriptions from terminal output (e.g., "Explore(Check files)")
    if (rawData.includes('(') && rawData.includes(')')) {
      this.parseTaskDescriptionsFromTerminalData(getCleanData());
    }

    // Legacy gerunds, Claude-only. The status-line pattern above already ran for every
    // CLI that declares one, so this adds only the older wording. Current Claude
    // randomizes the word ("Actualizing…", "Finagling…"), so these catch a fraction of
    // turns; the pattern above and the activity streak carry the rest.
    if (!this._isWorking) {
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
  async startShell(): Promise<void> {
    return this._withWorkspaceHookStart(() => this._startShell());
  }

  private async _startShell(): Promise<void> {
    if (this._docker?.continuation && (!this._useMux || !this._mux))
      throw new Error('Boxed Docker provider requires its original multiplexer');
    if (this._workerResourceLaunch && (!this._useMux || !this._mux || this._remote || this._docker))
      throw new Error('Resource replacement requires the normal local native worker multiplexer');
    if (this.ptyProcess) {
      throw new Error('Session already has a running process');
    }
    if (this._closing) {
      throw new Error('Session is being closed');
    }

    this._resetBuffers();

    // Use user's default shell, falling back to a shell that actually exists.
    // Shared with the tmux pane command so both paths launch the same binary.
    const shell = resolveLocalShell();
    console.log(
      '[Session] Starting shell session with:',
      shell + (this._useMux ? ` (with ${this._mux!.backend})` : '')
    );

    // If mux wrapping is enabled, create or attach to a mux session
    if (this._useMux && this._mux) {
      try {
        const { isRestored } = await this._setupOrAttachMuxSession({
          respawnPaneOptions: {
            ...(this._workerAttachOnly ? {workerAttachOnly:true,onlyIfDead:true} : {}),
            sessionId: this.id,
            workingDir: this.workingDir,
            mode: 'shell',
            niceConfig: this._niceConfig,
            envOverrides: this._launchEnvOverrides(),
            historyLimit: this._tmuxHistoryLimit,
            remote: this._remote,
            docker: this._docker,
            owner: this._owner,
          },
          createSessionOptions: {
            workerAttachOnly: this._workerAttachOnly,
            sessionId: this.id,
            workingDir: this.workingDir,
            mode: 'shell',
            name: this._name,
            niceConfig: this._niceConfig,
            envOverrides: this._launchEnvOverrides(),
            historyLimit: this._tmuxHistoryLimit,
            remote: this._remote,
            docker: this._docker,
            owner: this._owner,
          },
          spawnErrLabel: 'shell mux attachment',
        });

        // For NEW sessions: clear by sending 'clear' command to the shell
        // For RESTORED sessions: don't clear - we want to see the existing output
        if (!isRestored && !this._workerAttachOnly) {
          setTimeout(() => {
            if (this.ptyProcess && !this._inputHeldForRecovery() && !this._viewerInputHeld) {
              this._terminalBuffer.clear();
              this.ptyProcess.write('clear\n');
            }
          }, 100);
        }
      } catch (err) {
        this._assertProviderEffectAdmission();
        if (err instanceof MuxMutationRefusedError) throw err;
        if (this._workerAttachOnly || this._docker?.continuation) throw err;
        if (ownerStopPending(this.id)) throw err;  // held by an unsettled owner stop: no fallback process
        if (this.#hookStartAttempt?.operation?.attempted()) throw err;
        if (this._muxSession && this._mux?.muxSessionExists(this._muxSession.muxName)
          && !this._mux.isPaneDead(this._muxSession.muxName)) throw err;
        console.error('[Session] Failed to create mux session, falling back to direct PTY:', err);
        this._useMux = false;
        this._muxSession = null;
      }
    }

    // Fallback to direct PTY if mux is not used
    if (!this.ptyProcess) {
      this._assertProviderLaunchAdmission();
      try {
        this._refuseNewProviderWhileRecoveryHeld();
        const dispatch = this._stageStartHookDispatch();
        const launch = workerPtyCommand(shell, [], this.workingDir, this.id, dispatch.publication);
        const launchArgs = Object.freeze([...launch.args]);
        const environment = Object.freeze({...buildShellEnv(this.id), ...dispatch.envOverrides, ...launch.env});
        const execution = Object.freeze({kind:'pty' as const,sessionId:this.id,owner:this.owner ?? null,mode:this.mode,command:JSON.stringify([launch.binary,launchArgs]),cwd:this.workingDir,environment});
        await dispatch.publication!.prepare(this, execution);
        this.ptyProcess = spawnPtyWithHelperRepair(() => {
          this._assertProviderLaunchAdmission();
          dispatch.onDispatch();
          dispatch.publication!.assertClaimed(this, execution);
          return pty.spawn(launch.binary, [...launchArgs], {
            name: 'xterm-256color',
            cols: 120,
            rows: 40,
            cwd: this.workingDir,
            env: { ...environment },
          });
        });
        this._notePtySpawnGeometry(120, 40);
      } catch (spawnErr) {
        console.error('[Session] Failed to spawn shell PTY:', spawnErr);
        this._status = 'stopped';
        this.emit('error', `Failed to start shell: ${spawnErr}`);
        throw new Error(`Failed to spawn shell process: ${spawnErr}`);
      }
    }

    this._pid = this.ptyProcess.pid;
    console.log('[Session] Shell PTY spawned with PID:', this._pid);

    this.ptyProcess.onData((rawData: string) => {
      // Filter out focus escape sequences
      const data = rawData.replace(FOCUS_ESCAPE_FILTER, '');
      if (!data) return; // Skip if only focus sequences

      this._handleTerminalOutput(data);
    });

    this.ptyProcess.onExit(({ exitCode }) => {
      console.log('[Session] Shell PTY exited with code:', exitCode);
      this.ptyProcess = null;
      this._pid = null;
      this._status = 'idle';
      // Clear timers to prevent memory leaks
      if (this._shellIdleTimer) {
        clearTimeout(this._shellIdleTimer);
        this._shellIdleTimer = null;
      }
      if (this.activityTimeout) {
        clearTimeout(this.activityTimeout);
        this.activityTimeout = null;
      }
      // If using mux, mark the session as detached but don't kill it
      if (this._muxSession && this._mux) {
        this._mux.setAttached(this.id, false);
      }
      this.emit('exit', exitCode);
    });

    // Mark as idle after a short delay (shell is ready)
    this._shellIdleTimer = setTimeout(() => {
      this._shellIdleTimer = null;
      this._status = 'idle';
      this._isWorking = false;
      this.emit('idle');
    }, 500);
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
    options?: { model?: string; onProgress?: (info: { tokens?: number; status?: string }) => void }
  ): Promise<{ result: string; cost: number }> {
    this._assertProviderLaunchAdmission();
    if (this._workerResourceLaunch) throw new Error('Protected resource launch requires its original normal multiplexer path');
    if (this._inputHeldForRecovery()) throw this.#providerDispatchUncertainty ?? this.#terminalInputUncertainty ?? new Error('Session input is held for recovery');
    if (this._viewerInputHeld || this.paneLifecycleInFlight) throw new Error('The terminal viewer is reconnecting');
    if (this.ptyProcess) throw new Error('Session already has a running process');
    this.#workspaceHookPreparation = undefined;
    this._invalidateWorkspaceHooks();
    const dispatch = this._stageProviderHookDispatch('opted-out', () => !this._closing && !this._isStopped, () => !this.ptyProcess);
    const args = buildPromptArgs(prompt, options?.model, this._claudeMode, this._allowedTools);
    const launch = workerPtyCommand(getClaudeBinaryPath(), args, this.workingDir, this.id, dispatch.publication);
    const launchArgs = Object.freeze([...launch.args]);
    const environment = Object.freeze({ ...buildClaudeEnv(this.id), ...dispatch.envOverrides, ...launch.env });
    const execution = Object.freeze({kind:'pty' as const,sessionId:this.id,owner:this.owner ?? null,mode:this.mode,command:JSON.stringify([launch.binary,launchArgs]),cwd:this.workingDir,environment});
    try {
      await dispatch.publication!.prepare(this, execution);
    } catch (cause) {
      dispatch.settle(false);
      throw this._holdUnconfirmedProvider(cause);
    }
    return new Promise((resolve, reject) => {
      if (this._viewerInputHeld || this.paneLifecycleInFlight) {
        reject(new Error('The terminal viewer is reconnecting'));
        return;
      }
      if (this.ptyProcess) {
        reject(new Error('Session already has a running process'));
        return;
      }

      this._resetBuffers();
      this._promptResolved = false; // Reset race condition guard

      this.resolvePromise = resolve;
      this.rejectPromise = reject;

      try {
        // Spawn claude in a real PTY
        const model = options?.model;
        console.log(
          '[Session] Spawning PTY for claude with prompt:',
          prompt.substring(0, 50),
          model ? `(model: ${model})` : ''
        );

        try {
          this._refuseNewProviderWhileRecoveryHeld();
          this.ptyProcess = spawnPtyWithHelperRepair(() =>
            {this._assertProviderLaunchAdmission(); dispatch.onDispatch(); dispatch.publication!.assertClaimed(this, execution); return pty.spawn(launch.binary, [...launchArgs], {
              name: 'xterm-256color',
              cols: 120,
              rows: 40,
              cwd: this.workingDir,
              // Merge envOverrides after buildClaudeEnv so user settings shadow defaults.
              env: { ...environment },
            });}
          );
          this._notePtySpawnGeometry(120, 40);
          dispatch.settle(true);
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

        this._pid = this.ptyProcess.pid;
        console.log('[Session] PTY spawned with PID:', this._pid);

        // Handle terminal data
        this.ptyProcess.onData((rawData: string) => {
          // Filter out focus escape sequences
          const data = rawData.replace(FOCUS_ESCAPE_FILTER, '');
          if (!data) return; // Skip if only focus sequences

          this._handleTerminalOutput(data);

          // Also try to parse JSON lines for structured data
          this.processOutput(data);
        });

        // Handle exit
        this.ptyProcess.onExit(({ exitCode }) => {
          console.log('[Session] PTY exited with code:', exitCode);
          this.ptyProcess = null;
          this._pid = null;

          // Guard against race conditions: only process once per runPrompt call
          if (this._promptResolved) {
            this.emit('exit', exitCode);
            return;
          }
          this._promptResolved = true;

          // Capture callbacks atomically before processing
          const resolve = this.resolvePromise;
          const reject = this.rejectPromise;
          this.resolvePromise = null;
          this.rejectPromise = null;

          // Find result from parsed messages or use text output
          const resultMsg = this._messages.find((m) => m.type === 'result');

          if (resultMsg && !resultMsg.is_error) {
            this._status = 'idle';
            const cost = resultMsg.total_cost_usd || 0;
            this._totalCost += cost;
            // Claude CLI stream-json may return empty result field — fall back to accumulated text output
            const result = resultMsg.result || this._textOutput.value || '';
            this.emit('completion', result, cost);
            if (resolve) {
              resolve({ result, cost });
            }
          } else if (exitCode !== 0 || (resultMsg && resultMsg.is_error)) {
            this._status = 'error';
            if (reject) {
              reject(new Error(this._errorBuffer || this._textOutput.value || 'Process exited with error'));
            }
          } else {
            this._status = 'idle';
            if (resolve) {
              resolve({
                result: this._textOutput.value || this._terminalBuffer.value,
                cost: this._totalCost,
              });
            }
          }

          this.emit('exit', exitCode);
        });
      } catch (err) {
        this._status = 'error';
        reject(err);
        // Null callbacks to prevent memory leak (onExit won't run if spawn failed)
        this.resolvePromise = null;
        this.rejectPromise = null;
      }
    });
  }

  private _resetBuffers(): void {
    this._status = 'busy';
    this._terminalBuffer.clear();
    this._textOutput.clear();
    this._errorBuffer = '';
    this._messages = [];
    this._lineBuffer = '';
    this._altScreenSeqCarry = '';
    // A restarted pane starts with no mouse mode: the new program has not asked
    // for one yet, and carrying the old CLI's state over would report clicks
    // into a program that never enabled tracking.
    this._cliMouseModes.clear();
    this._syncCliMouseTracking();
    this._markActivity(true);
  }

  private _clearAllTimers(): void {
    this._paneStatusRead = undefined;
    this._paneWorkProbe = undefined;
    this._lastPaneProbeAt = 0;
    this._lastPaneProbeWorking = null;
    if (this._paneDialogScanTimer) {
      clearInterval(this._paneDialogScanTimer);
      this._paneDialogScanTimer = null;
    }
    if (this._paneDialogRecheck) {
      clearTimeout(this._paneDialogRecheck);
      this._paneDialogRecheck = null;
    }
    // Stop re-sending Enter for a prompt this session will never take now
    this._submitVerifier?.cancel();
    this._submitVerifier = null;
    // Stop the first-run screen scan and its follow-up read
    this._firstRunScan.disarm();
    if (this._firstRunTimer) {
      clearTimeout(this._firstRunTimer);
      this._firstRunTimer = null;
    }

    // A compaction cannot be in progress once the session is torn down
    if (this._compactingTimer) {
      clearTimeout(this._compactingTimer);
      this._compactingTimer = null;
    }
    this._compactingSince = null;

    // Clear activity timeout to prevent memory leak
    if (this.activityTimeout) {
      clearTimeout(this.activityTimeout);
      this.activityTimeout = null;
    }

    // Clear line buffer flush timer
    if (this._lineBufferFlushTimer) {
      clearTimeout(this._lineBufferFlushTimer);
      this._lineBufferFlushTimer = null;
    }

    // Destroy auto-compact/auto-clear automation (clears its timers)
    this._autoOps.destroy();
    this._capacityRetry?.destroy();

    // Clear prompt check timers
    if (this._promptCheckInterval) {
      clearInterval(this._promptCheckInterval);
      this._promptCheckInterval = null;
    }
    if (this._promptCheckTimeout) {
      clearTimeout(this._promptCheckTimeout);
      this._promptCheckTimeout = null;
    }

    // Clear shell idle timer
    if (this._shellIdleTimer) {
      clearTimeout(this._shellIdleTimer);
      this._shellIdleTimer = null;
    }

    // Clear expensive processing timer
    if (this._expensiveProcessTimer) {
      clearTimeout(this._expensiveProcessTimer);
      this._expensiveProcessTimer = null;
    }
    this._pendingCleanData = '';
  }

  private _handleJsonMessage(cleanLine: string, rawLine: string): void {
    try {
      const msg = JSON.parse(cleanLine) as ClaudeMessage;
      this._messages.push(msg);
      this.emit('message', msg);

      // Trim messages array for long-running sessions
      if (this._messages.length > MAX_MESSAGES) {
        this._messages = this._messages.slice(-Math.floor(MAX_MESSAGES * 0.8));
      }

      // Extract Claude session ID from messages (can be in any message type).
      // Support both sessionId (camelCase) and session_id (snake_case).
      // The constructor seeds _claudeSessionId with this.id as a placeholder;
      // once Claude CLI emits its real session ID, adopt it so JSONL lookups
      // (e.g. /api/sessions/:id/last-response) can find the transcript file.
      const msgSessionId =
        ((msg as unknown as Record<string, unknown>).sessionId as string | undefined) ?? msg.session_id;
      if (msgSessionId && !this._claudeSessionIdPending && msgSessionId !== this._claudeSessionId) {
        this._claudeSessionId = msgSessionId;
      }

      // Process message for task tracking
      this._taskTracker.processMessage(msg);

      if (msg.type === 'assistant' && msg.message?.content) {
        for (const block of msg.message.content) {
          if (block.type === 'text' && block.text) {
            this._textOutput.append(block.text);
          }
        }
        // Track tokens from usage (with validation)
        if (msg.message.usage) {
          const inputDelta = msg.message.usage.input_tokens || 0;
          const outputDelta = msg.message.usage.output_tokens || 0;

          // Sanity check: max 100k tokens per message (generous limit)
          const MAX_TOKENS_PER_MESSAGE = 100_000;
          if (inputDelta > 0 && inputDelta <= MAX_TOKENS_PER_MESSAGE) {
            this._totalInputTokens += inputDelta;
          }
          if (outputDelta > 0 && outputDelta <= MAX_TOKENS_PER_MESSAGE) {
            this._totalOutputTokens += outputDelta;
          }

          // Check if we should auto-compact or auto-clear
          this._autoOps.checkAutoCompact();
          this._autoOps.checkAutoClear();
        }
      }

      if (msg.type === 'result' && msg.total_cost_usd) {
        this._totalCost = msg.total_cost_usd;
      }
    } catch (parseErr) {
      // Not JSON, just regular output - this is expected for non-JSON lines
      console.debug(
        '[Session] Line not JSON (expected for text output):',
        parseErr instanceof Error ? parseErr.message : parseErr
      );
      this._textOutput.append(rawLine + '\n');
    }
  }

  private processOutput(data: string): void {
    // Early return if session is stopped to prevent any processing or timer creation
    if (this._isStopped) return;
    if (data.length) this._lastOutputAt = Date.now();

    // Try to extract JSON from output (Claude may output JSON in stream mode)
    this._lineBuffer += data;

    // Prevent unbounded line buffer growth for very long lines
    if (this._lineBuffer.length > MAX_LINE_BUFFER_SIZE) {
      // Force flush the oversized buffer as text output
      this._textOutput.append(this._lineBuffer + '\n');
      this._lineBuffer = '';
    }

    // Start flush timer if not running (handles partial lines after 100ms)
    if (!this._lineBufferFlushTimer && this._lineBuffer.length > 0 && !this._isStopped) {
      this._lineBufferFlushTimer = setTimeout(() => {
        this._lineBufferFlushTimer = null;
        if (this._lineBuffer.length > 0 && !this._isStopped) {
          // Flush partial line as text output
          this._textOutput.append(this._lineBuffer);
          this._lineBuffer = '';
        }
      }, LINE_BUFFER_FLUSH_INTERVAL);
    }

    const lines = this._lineBuffer.split('\n');
    this._lineBuffer = lines.pop() || '';

    // Clear flush timer if buffer is now empty
    if (this._lineBuffer.length === 0 && this._lineBufferFlushTimer) {
      clearTimeout(this._lineBufferFlushTimer);
      this._lineBufferFlushTimer = null;
    }

    for (const line of lines) {
      const trimmed = line.trim();
      // Remove ANSI escape codes for JSON parsing (use pre-compiled pattern)
      const cleanLine = trimmed.replace(ANSI_ESCAPE_PATTERN_FULL, '');

      if (cleanLine.startsWith('{') && cleanLine.endsWith('}')) {
        this._handleJsonMessage(cleanLine, line);
      } else if (trimmed) {
        this._textOutput.append(line + '\n');
      }

      // Parse task descriptions from terminal output (e.g., "Explore(Description)")
      // This captures the short description from Claude Code's Task tool output
      // Use direct method since cleanLine is already ANSI-stripped (line 1460)
      this.parseTaskDescriptionsDirect(cleanLine);
    }
    // Note: BufferAccumulator auto-trims when max size exceeded
  }

  /**
   * Parse task descriptions from terminal data (may contain multiple lines).
   * Called from interactive mode's onData handler with ANSI-stripped data.
   * @param cleanData - Terminal data with ANSI codes already stripped
   */
  private parseTaskDescriptionsFromTerminalData(cleanData: string): void {
    // Quick pre-check: skip if no parentheses present
    if (!cleanData.includes('(') || !cleanData.includes(')')) return;

    // Split by newlines and process each line (data already ANSI-stripped)
    const lines = cleanData.split(NEWLINE_SPLIT_PATTERN);
    for (const line of lines) {
      this.parseTaskDescriptionsDirect(line);
    }
  }

  /**
   * Parse task descriptions from a pre-cleaned line (no ANSI codes).
   * Used by both processOutput() and parseTaskDescriptionsFromTerminalData().
   */
  private parseTaskDescriptionsDirect(cleanLine: string): void {
    // Quick pre-check: skip expensive regex if no common tool patterns present
    if (!cleanLine.includes('(') || !cleanLine.includes(')')) return;

    execPattern(TASK_TOOL_PATTERN, cleanLine, (match) => {
      const description = match[2].trim();
      if (description && description.length > 0) {
        this._taskCache.add(Date.now(), description);
      }
    });
  }

  /**
   * Get recent task descriptions parsed from terminal output.
   * Returns descriptions sorted by timestamp (most recent first).
   */
  getRecentTaskDescriptions(): Array<{ timestamp: number; description: string }> {
    return this._taskCache.getAll();
  }

  /**
   * Find a task description that was parsed close to a given timestamp.
   * Used to correlate with SubagentWatcher discoveries.
   *
   * @param subagentStartTime - The timestamp when the subagent was discovered
   * @param maxAgeMs - Maximum age difference to consider (default 10 seconds)
   * @returns The matching description or undefined
   */
  findTaskDescriptionNear(subagentStartTime: number, maxAgeMs: number = 10000): string | undefined {
    return this._taskCache.findNear(subagentStartTime, maxAgeMs);
  }

  // Parse token count from Claude's status line in interactive mode
  // Matches patterns like "123.4k tokens", "5234 tokens", "1.2M tokens"
  //
  // SAFETY LIMITS:
  // - Max tokens per session: 500k (Claude's context is ~200k)
  // - Max delta per update: 100k (prevents sudden jumps from parsing errors)
  // - Rejects "M" suffix values > 0.5 (500k) to prevent false matches
  private parseTokensFromStatusLine(cleanData: string): void {
    // Quick pre-check: skip expensive regex if "token" not present (performance optimization)
    if (!cleanData.includes('token')) return;

    // Match patterns: "123.4k tokens", "5234 tokens", "1.2M tokens"
    // The status line typically shows total tokens like "1.2k tokens" near the prompt
    // Note: ANSI codes are already stripped by caller for performance
    const tokenMatch = cleanData.match(TOKEN_PATTERN);

    if (tokenMatch) {
      let tokenCount = parseFloat(tokenMatch[1]);
      const suffix = tokenMatch[2]?.toLowerCase();

      // Convert k/M suffix to actual number
      if (suffix === 'k') {
        tokenCount *= 1000;
      } else if (suffix === 'm') {
        // Safety: Reject M values that would result in > 500k tokens
        // Claude's context window is ~200k, so anything claiming millions is likely a false match
        if (tokenCount > 0.5) {
          console.warn(
            `[Session ${this.id}] Rejected suspicious M token value: ${tokenMatch[0]} (would be ${tokenCount * 1000000} tokens)`
          );
          return;
        }
        tokenCount *= 1000000;
      }

      // Safety: Absolute maximum tokens per session
      if (tokenCount > MAX_SESSION_TOKENS) {
        console.warn(`[Session ${this.id}] Rejected token count exceeding max: ${tokenCount} > ${MAX_SESSION_TOKENS}`);
        return;
      }

      // Only update if the new count is higher (tokens only increase within a session)
      // We use total tokens as an estimate - Claude shows combined input+output
      const currentTotal = this._totalInputTokens + this._totalOutputTokens;
      if (tokenCount > currentTotal) {
        const delta = tokenCount - currentTotal;

        // Safety: Reject suspiciously large jumps (max 100k per update)
        const MAX_DELTA_PER_UPDATE = 100_000;
        if (delta > MAX_DELTA_PER_UPDATE) {
          console.warn(
            `[Session ${this.id}] Rejected suspicious token jump: ${currentTotal} -> ${tokenCount} (delta: ${delta})`
          );
          return;
        }

        // Estimate: split roughly 60% input, 40% output (common ratio)
        // This is an approximation since interactive mode doesn't give us the breakdown
        this._totalInputTokens += Math.round(delta * 0.6);
        this._totalOutputTokens += Math.round(delta * 0.4);

        // Check if we should auto-compact or auto-clear
        this._autoOps.checkAutoCompact();
        this._autoOps.checkAutoClear();
      }
    }
  }

  // Parse Claude Code CLI info from terminal startup output
  // Extracts version, model, and account type for display in Reverie UI
  // Note: Expects cleanData with ANSI codes already stripped by caller
  private parseClaudeCodeInfo(cleanData: string): void {
    // Only parse once per session (during startup)
    if (this._cliInfoParsed) return;

    // Quick pre-checks
    if (
      !cleanData.includes('Claude') &&
      !cleanData.includes('current:') &&
      !cleanData.includes('Opus') &&
      !cleanData.includes('Sonnet')
    ) {
      return;
    }
    let changed = false;

    // Match "Claude Code v2.1.27" or "Claude Code vX.Y.Z"
    if (!this._cliVersion) {
      const versionMatch = cleanData.match(/Claude Code v(\d+\.\d+\.\d+)/);
      if (versionMatch) {
        this._cliVersion = versionMatch[1];
        changed = true;
      }
    }

    // Match model and account: "Opus 4.5 · Claude Max" or "Sonnet 4 · API"
    // The · character separates model from account type
    if (!this._cliModel || !this._cliAccountType) {
      // Try various model patterns
      const modelPatterns = [
        /(Opus \d+(?:\.\d+)?)\s*[·•]\s*(.+?)(?:\s*$|\s+[~/])/,
        /(Sonnet \d+(?:\.\d+)?)\s*[·•]\s*(.+?)(?:\s*$|\s+[~/])/,
        /(Haiku \d+(?:\.\d+)?)\s*[·•]\s*(.+?)(?:\s*$|\s+[~/])/,
      ];

      for (const pattern of modelPatterns) {
        const match = cleanData.match(pattern);
        if (match) {
          if (!this._cliModel) {
            this._cliModel = match[1].trim();
            changed = true;
          }
          if (!this._cliAccountType) {
            this._cliAccountType = match[2].trim();
            changed = true;
          }
          break;
        }
      }
    }

    // Match version check: "current: 2.1.27" and "latest: 2.1.27"
    if (!this._cliLatestVersion) {
      const latestMatch = cleanData.match(/latest:\s*(\d+\.\d+\.\d+)/);
      if (latestMatch) {
        this._cliLatestVersion = latestMatch[1];
        changed = true;
      }
    }

    // Mark as parsed once we have the essential info
    if (this._cliVersion && this._cliModel) {
      this._cliInfoParsed = true;
    }

    // Emit update if anything changed
    if (changed) {
      this.emit('cliInfoUpdated', {
        version: this._cliVersion,
        model: this._cliModel,
        accountType: this._cliAccountType,
        latestVersion: this._cliLatestVersion,
      });
    }
  }

  // Note: checkAutoCompact/checkAutoClear moved to SessionAutoOps (this._autoOps)

  /** Trusted in-process input lease; never serialized or accepted from HTTP. */
  captureInputAdmission(caller?: () => boolean): () => boolean {
    const epoch = this.#workspaceHookEpoch, mode = this.mode, owner = this.owner;
    const inputProtocol = captureCliInputProtocol(mode);
    const mux = this._mux, subject = this._muxSession, pty = this.ptyProcess;
    const registered = mux?.getSession?.(this.id);
    const name = subject?.muxName, sessionId = subject?.sessionId, pid = subject?.pid, subjectOwner = subject?.owner;
    const identity = () => this.#workspaceHookEpoch === epoch && this.mode === mode && this.owner === owner && inputProtocol.current()
      && this._mux === mux && this._muxSession === subject
      && (!mux || (typeof mux.getSession === 'function' && (registered ?? null) === subject
        && (mux.getSession(this.id) ?? null) === subject && (!subject || (subjectOwner === owner && subject.owner === subjectOwner))))
      && (!subject || (subject.muxName === name && subject.sessionId === sessionId && subject.pid === pid))
      && (!!mux && !!subject || this.ptyProcess === pty);
    if (!this.#inputSubject?.identity()) this.#inputSubject = {identity, token: Object.freeze({})};
    return issueInputAdmission(this.#inputSubject.token, () => (!caller || caller()) && identity()
      && !this._viewerInputHeld && !this._inputHeldForRecovery() && !this._closing && !this._isStopped);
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
    const admitted = this.captureInputAdmission(options.admitted);
    if (!admitted()) return false;
    if (this._viewerInputHeld || this._inputHeldForRecovery()) return false;
    // An agent's raw write (a mux failure's fallback, an explicit raw send) is checked here, with no await before the write.
    if (options.agentInput && this._moveHolds > 0) {
      options.onMoveHeld?.();
      return false;
    }
    if (!this.ptyProcess) return false;
    const submittedPrompt = this._trackSubmit(data, options);
    this._recheckPaneDialogSoon();
    try {this.ptyProcess.write(data);} catch (cause) {throw this.holdUnconfirmedInput(cause);}
    if (!admitted()) throw this.holdUnconfirmedInput();
    this._emitSubmittedPrompt(submittedPrompt);
    return true;
  }

  // ── Conversation tracking ─────────────────────────────────────────────
  // When this pane last submitted a message (Enter). The response-viewer
  // correlates this against the CLI's own history.jsonl entry timestamps to
  // find the conversation the pane is ACTUALLY on — the only signal that
  // survives /clear, /resume, /new and /fork typed inside the TUI itself,
  // none of which announce themselves on the PTY's stdout.
  private _lastSubmitAt = 0;
  /** The same Enter on the monotonic clock, for the moment after it (`_submitSettling`); a wall-clock step moves it not. */
  private _lastSubmitMono = Number.NEGATIVE_INFINITY;

  /** Wall-clock ms of this pane's last Enter; 0 if it has never submitted. */
  get lastSubmitAt(): number {
    return this._lastSubmitAt;
  }

  /**
   * Stamps the pane's last Enter for EVERY write, and feeds the auto-name
   * tracker only for user-originated input on a prompt-taking CLI. Ralph
   * kick-starts, respawn `/clear`s, cron launches, approval answers and the
   * trust-dialog keys all arrive without `fromUser` and so can never name a tab.
   */
  private _trackSubmit(data: string, options: SessionWriteOptions): string[] {
    const submitted = options.fromUser && this._acceptsPrompts ? this._submittedPromptTracker.feed(data) : [];
    if (data.includes('\r') || data.includes('\n')) {
      this._lastSubmitAt = Date.now();
      this._lastSubmitMono = performance.now();
    }
    return submitted;
  }

  /**
   * Feeds user input that reaches the pane AROUND the write paths: the
   * send-key route injects Shift+Enter's line feed through `tmux send-keys -H`
   * directly, and without this the two lines of a prompt joined with no
   * separator. Reports submissions like a write would (a line feed never is one).
   */
  trackUserInput(data: string): void {
    if (!this._acceptsPrompts) return;
    this._emitSubmittedPrompt(this._submittedPromptTracker.feed(data));
  }

  private _emitSubmittedPrompt(prompts: string[]): void {
    for (const prompt of prompts) {
      this.emit('promptSubmitted', prompt);
    }
  }

  /**
   * A prompt was submitted, reported by the CLI's own UserPromptSubmit hook.
   * `_trackSubmit` only sees input that flows through Reverie's write path, so
   * a pane the user drives by attaching to tmux directly never stamped this and
   * `lastSubmitAt` stayed 0 for its whole life.
   */
  markPromptSubmitted(): void {
    this._lastSubmitAt = Date.now();
    this._lastSubmitMono = performance.now();
  }

  /**
   * Per-client highest-applied input sequence, for exactly-once input delivery.
   * Keyed by the web client's stable `clientId`. Bounded so many devices over a
   * long-lived session can't grow it without limit (insertion order = MRU, so
   * eviction drops the least-recently-active client).
   */
  private _appliedInputSeq = new Map<string, number>();
  private static readonly MAX_INPUT_DEDUP_CLIENTS = 256;

  /**
   * Decide whether an input frame should be applied to the PTY or skipped as a
   * duplicate redelivery. Returns true exactly once per (clientId, seq): the
   * first time a seq strictly greater than the client's last-applied is seen.
   * A redelivery of an already-applied seq (the client never got our ACK and
   * resent) returns false. Callers should ACK regardless — a duplicate is, from
   * the client's view, "delivered" — and only `write()` the PTY when this is
   * true. Relies on the client delivering one client's frames in seq order over
   * a single ordered stream, so `seq <= last` ⇒ already applied.
   *
   * Without this, the client's at-least-once redelivery (needed because a
   * half-open socket silently drops frames with no error) would type a prompt
   * twice whenever an ACK is lost after the write landed.
   */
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
    return this._appliedInputSeq.get(clientId) ?? 0;
  }

  /** Negative-only watermark observation; unlike lastInputSeq, unseen and spent zero differ. */
  inputSeqSpent(clientId: string, seq: number): boolean {
    const last = this._appliedInputSeq.get(clientId);
    return last !== undefined && seq <= last;
  }

  shouldApplyInput(clientId: string, seq: number): boolean {
    const last = this._appliedInputSeq.get(clientId);
    if (this.inputSeqSpent(clientId, seq)) return false;
    // Re-insert to move this client to the MRU end for fair eviction.
    if (last !== undefined) this._appliedInputSeq.delete(clientId);
    this._appliedInputSeq.set(clientId, seq);
    if (this._appliedInputSeq.size > Session.MAX_INPUT_DEDUP_CLIENTS) {
      const oldest = this._appliedInputSeq.keys().next().value;
      if (oldest !== undefined) this._appliedInputSeq.delete(oldest);
    }
    return true;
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
    if (this._appliedInputSeq.get(clientId) === seq) {
      this._appliedInputSeq.set(clientId, seq - 1);
    }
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
  /** Plan-move holds on this composer (pauseCapacityRetry), counted even when the capacity auto-resume is off. */
  private _moveHolds = 0;

  /** Whether a plan move owns this composer now: no agent may type into it (the move's own handoff is not an agent write). */
  get composerHeldByMove(): boolean {
    return this._moveHolds > 0;
  }

  /** Hold the model-capacity auto-resume, and every agent's input, while something else (a plan move) owns this composer. */
  pauseCapacityRetry(): () => void {
    this._moveHolds++;
    const resume = this._capacityRetry?.pause() ?? (() => {});
    let released = false;
    return () => {
      if (released) return;
      released = true;
      this._moveHolds--;
      resume();
    };
  }

  /** An owner recovery is stopping this agent: no input from anyone (a person's included) reaches the pane until released. */
  private _recoveryHold = false;

  /** Also while a durably recorded owner stop of this session is unsettled, whichever Session object (or process) took it. */
  private _inputHeldForRecovery(): boolean {
    return this.#employeeRecoveryHold !== undefined || this._recoveryHold || !this._existingProviderObservationAdmitted() || this.terminalInputHeld || ownerStopPending(this.id);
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
    if (this._recoveryHold || ownerStopPending(this.id) || this._muxWritesInFlight > 0 || this._paneLifecycleOps > 0) return undefined;
    this._recoveryHold = true;
    const resume = this._capacityRetry?.pause() ?? (() => {});
    let released = false;
    return () => {
      if (released) return;
      released = true;
      this._recoveryHold = false;
      resume();
    };
  }

  private _capacityWrites = 0;
  private _capacityRetryWriting(): boolean {
    return this._capacityWrites > 0;
  }

  private _beginMuxWrite(): number {
    const id = ++this._nextMuxWriteId;
    this._muxWriteIds.add(id);
    this._muxWritesInFlight++;
    return id;
  }

  private _endMuxWrite(id: number): void {
    if (this._muxWriteIds.delete(id)) this._muxWritesInFlight--;
  }

  /** Whether a mux write other than `ownId` is in flight (null: any write at all). */
  private _otherMuxWrite(ownId: number | null): boolean {
    for (const id of this._muxWriteIds) if (id !== ownId) return true;
    return false;
  }

  /**
   * Whether an idle-only write (agent wake) may type now. `ownId` is the caller's own in-flight mux write (null before it
   * claims the pane); any OTHER write in flight means not idle. `composer` also requires the composer to read empty, which
   * is only provable for harnesses whose composer the screen reader is verified on (Codex `›`, Claude Code `❯`); any other
   * harness fails closed rather than risk typing into a draft it cannot see.
   */
  private _idleForWake(ownId: number | null, composer: boolean, screen?: string | null): boolean {
    if (this._viewerInputHeld || this.paneLifecycleInFlight || this._isStopped || this._isWorking || this._moveHolds > 0) return false;
    if ((this._workerBacked && this._paneExit) || this._otherMuxWrite(ownId)) return false;
    if (!composer) return true;
    const glyph = getCli(this.mode)?.capabilities.workDetect?.promptGlyph ?? '';
    if (!composerGlyphVerified(glyph) || !this._mux || !this._muxSession) return false;
    return composerIsEmpty(screen !== undefined ? screen : this._mux.capturePaneText?.(this._muxSession.muxName, undefined, { escapes: true }), glyph);
  }

  /**
   * A line was submitted a moment ago (SUBMIT_SETTLE_MS), or a submit check is still deciding about one: the turn it
   * starts may not show yet, so the pane is not idle for another write though it looks it.
   */
  private _submitSettling(): boolean {
    return !!this._submitVerifier?.armed || performance.now() - this._lastSubmitMono < SUBMIT_SETTLE_MS;
  }

  /** Idle and showing an empty composer on a harness whose composer glyph is verified; held input reads as not idle. */
  /**
   * This Claude session's own transcript, for delivery evidence: found only by the conversation id the CLI itself reported
   * (never a guessed or restored one), on this host, and only when exactly one file carries it.
   */
  async claudeTranscript(): Promise<string | undefined> {
    if (getCli(this.mode)?.capabilities.transcript !== 'claude-jsonl' || this._remote || !this._claudeSessionIdIsFirstHand || !this._claudeSessionId) return undefined;
    return locateClaudeTranscript(this._claudeSessionId, this._claudeConfigDir());
  }

  /** `screen`: a styled capture of the pane read just before (`readScreenStyledAsync`); otherwise the pane is read now. */
  composerProvablyIdle(screen?: string | null): boolean {
    return !this._inputHeldForRecovery() && !this._viewerInputHeld && !this._submitSettling() && this._idleForWake(null, true, screen);
  }

  /** `screen`: as for `composerProvablyIdle`. */
  canAcceptChatInput(screen?: string | null): boolean {
    if (this._inputHeldForRecovery() || this._viewerInputHeld || this.paneLifecycleInFlight || (this._workerBacked && this._paneExit)) return false;
    if (!cliInputProtocol(this.mode).requiresEmptyComposer) return true;
    const glyph = getCli(this.mode)?.capabilities.workDetect?.promptGlyph ?? '';
    return !!this._muxSession && composerIsEmpty(screen !== undefined ? screen : this._mux?.capturePaneText?.(this._muxSession.muxName, undefined, { escapes: true }), glyph);
  }

  async writeViaMux(data: string, options: SessionWriteOptions = {}): Promise<boolean> {
    const admitted = this.captureInputAdmission(options.admitted);
    if (!admitted()) return false;
    // An agent's input is refused here, at the write, not only by the route's earlier look: a plan move can take the composer
    // during any await before it. From here to the first key there is no await.
    if (options.agentInput && this._moveHolds > 0) {
      options.onMoveHeld?.();
      return false;
    }
    const protocol = cliInputProtocol(this.mode);
    const fromEmptyComposer = protocol.requiresEmptyComposer && this.canAcceptChatInput();
    if (options.requireEmptyComposer && protocol.requiresEmptyComposer && !fromEmptyComposer) {
      if (options.requireIdle) options.onIdleRefused?.();
      return false;
    }
    // Idle-only is decided here, at the write, not by the route's earlier look: a turn can start during any await before it.
    // The check and the claim below (_beginMuxWrite) run with no await between them, so two wakes cannot both pass.
    // Not right after an Enter either, whoever pressed it: the turn it started may not show yet.
    if (options.requireIdle && (!this._mux || !this._muxSession || this._submitSettling() || !this._idleForWake(null, true))) {
      options.onIdleRefused?.();
      return false;
    }
    // A capacity retry's text in flight or left unsent owns the composer until it reads empty again.
    if (this._capacityTextPending && !options.capacityRetry) {
      const glyph = getCli(this.mode)?.capabilities.workDetect?.promptGlyph ?? '';
      const empty = !!glyph && !!this._muxSession && !this._capacityRetryWriting() &&
        composerIsEmpty(this._mux?.capturePaneText?.(this._muxSession.muxName, undefined, { escapes: true }), glyph);
      if (empty) this._capacityTextPending = false;
      else if (options.requireEmptyComposer || options.requireIdle) {
        if (options.requireIdle) options.onIdleRefused?.();
        return false;
      }
    }
    // An agent's or the chat's text in an OpenCode pane: no ASCII "!" (it would flip the composer into shell mode).
    const guard = options.opencodeGuard;
    const opencode = !!guard && protocol.shellKeyGuard;
    if (opencode) data = guardShellKey(data, { keepLeading: guard === 'person' });
    this._recheckPaneDialogSoon();
    if (this._mux && this._muxSession) {
      const muxOptions = {admitted, ...(opencode ? { opencode: guard === 'person' ? 'person' as const : true } : {}),
        ...(options.requireEmptyComposer || options.requireIdle ? { requireEmptyComposer: true } : {}),
        };
      const writeId = this._beginMuxWrite();
      // A gated write (idle-only wake, capacity retry) owns the composer only while no OTHER write is in flight, and only for
      // its own id: once this write's finally drops the id, the same gate (held by its delayed verifier) admits no write.
      const exclusive = !!options.requireIdle || !!options.writeGate;
      // An agent's ordinary send is gated on the move hold alone (other writes in flight do not refuse it), and its keys only in
      // the one shape the gate follows key by key: text + Enter, OpenCode included (tmux refuses any other shape under a gate).
      // Any other shape is a single write checked at the top; its later Enter, if any, still answers to the hold below.
      let heldByMove = false;
      const moveFree = () => {
        if (this._moveHolds === 0) return true;
        heldByMove = true;
        return false;
      };
      const agentKeys = !!options.agentInput && !!data.replace(/[\r\n]/g, '').trimEnd() && data.includes('\r');
      const gate = exclusive || agentKeys
        ? () => (!exclusive || !this._otherMuxWrite(writeId)) && (options.requireIdle ? this._idleForWake(writeId, false) : true) &&
          (options.writeGate ? options.writeGate() : true) && (options.agentInput ? moveFree() : true)
        : undefined;
      if (options.requireIdle) (muxOptions as { stillIdle?: () => boolean }).stillIdle = gate;
      try {
        const send = () => this._mux!.sendInput(this.id, data, Object.keys(muxOptions).length ? muxOptions : undefined);
        let sent: boolean;
        let unsent = false;
        if (gate) {
          if (options.capacityRetry) this._capacityWrites++;
          try {
            const outcome = await withWriteGate(gate, send);
            // Typed but Enter withheld (before the first Enter, or at the retry): not sent, so no verifier is armed for it.
            unsent = outcome.typedUnsent;
            sent = outcome.result && !unsent;
            if (unsent) options.onTypedUnsent?.();
          } finally { if (options.capacityRetry) this._capacityWrites--; }
        } else sent = await send();
        if (sent && !admitted()) {try {options.onOutcome?.('unverified');} catch { /* bookkeeping only */ } throw new TerminalInputUnconfirmedError();}
        if (sent) {
          this._emitSubmittedPrompt(this._trackSubmit(data, options));
          this._verifySubmitted(data, options.onOutcome, fromEmptyComposer, gate ?? (options.agentInput ? moveFree : undefined), admitted);
        } else if (heldByMove && !unsent) {
          // The gate closed before the text: nothing was typed.
          options.onMoveHeld?.();
        }
        return sent;
      } catch (cause) {
        if (cause instanceof TerminalInputUnconfirmedError) throw this.holdUnconfirmedInput(cause);
        throw cause;
      } finally { this._endMuxWrite(writeId); }
    }
    // Fallback to PTY write
    if (this.ptyProcess) {
      if (!admitted()) return false;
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
    if (this._inputHeldForRecovery() || this._capacityTextPending || this._submitVerifier?.armed) return false;
    const idle = (): boolean => !this._inputHeldForRecovery() && this._idleForWake(null, false);
    if (!idle()) return false;
    const screen = mux.capturePaneText(subject.muxName, undefined, { escapes: true });
    if (screen == null || promptStillInComposer(screen, text, glyph) !== true) return false;
    this._verifySubmitted(`${text}\r`, onOutcome, false, idle, admitted);
    return true;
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

  /**
   * Arm the composer check for a write that carried Enter (session-submit-verifier.ts):
   * Claude Code 2.1.277+ ignores Enter for the first 30-50 s after the composer paints,
   * so the pair `sendInput` just sent can leave the text stranded. Only a mux session
   * can read its pane, only text can be stranded, and the glyph is the CLI's own.
   */
  private _verifySubmitted(data: string, onOutcome?: SessionWriteOptions['onOutcome'], fromEmptyComposer = false,
    gate?: () => boolean, admitted?: () => boolean): void {
    const original = this.captureInputAdmission(admitted);
    const unverified = (): void => {try {onOutcome?.('unverified');} catch { /* bookkeeping cannot stop verification */ }};
    const mux = this._mux, subject = this._muxSession, mode = this.mode;
    const protocol = cliInputProtocol(mode);
    if (!original() || !data.includes('\r') || !mux?.capturePaneText || !subject) return unverified();
    const text = data.replace(/[\r\n]/g, '').trimEnd();
    if (!text) return unverified();
    const name = subject.muxName;
    const current = (): boolean => original() && this._submitVerifier === verifier;
    const verifier = new SubmitVerifier({
      capture: () => current() ? mux.capturePaneText?.(name, undefined, {escapes: true}) : null,
      sendEnter: async () => {
        if (!current() || (gate && !gate())) {verifier.cancel(); return false;}
        const enterId = this._beginMuxWrite();
        // The original exclusive gate must ignore this Enter's own write ID,
        // while retaining every other writer, idle, move and caller restriction.
        const effect = () => {
          this._muxWriteIds.delete(enterId);
          try {return current() && (!gate || gate()) && current();}
          finally {this._muxWriteIds.add(enterId);}
        };
        try {
          const shellKeyGuard = protocol.shellKeyGuard;
          // The gate (idle, exclusive, move-free) and this check being the current one decide whether the Enter may be
          // pressed. They are not what the key is held to once it is out: the turn a taken Enter starts ends "idle",
          // and a newer write arms its own check. Read after the key, either called a delivered Enter an input of
          // unknown outcome, and that hold is never lifted. Once the key is out, only the subject it went to counts.
          const send = () => mux.sendInput(this.id, '\r', {admitted: effect, settled: original, ...(shellKeyGuard ? {opencode: true} : {})});
          const sent = gate && shellKeyGuard ? (await withWriteGate(effect, send)).result : await send();
          // A closed gate alone leaves the schedule running: the next look finds the composer empty (sent), or finds the
          // text and stops at the gate above without pressing anything.
          if (!current()) verifier.cancel();
          return sent;
        } catch (cause) {
          if (cause instanceof TerminalInputUnconfirmedError) {this.holdUnconfirmedInput(cause); verifier.cancel();}
          throw cause;
        } finally {this._endMuxWrite(enterId);}
      },
      // Only the original provider's declared composer can confirm this write.
      // Unknown/no-glyph sessions remain unverified and never receive a blind Enter.
      glyph: () => current() ? getCli(mode)?.capabilities.workDetect?.promptGlyph ?? '' : '',
      log: message => console.log(`[Session ${this.id.slice(0, 8)}] ${message}`),
    });
    const previous = this._submitVerifier;
    this._submitVerifier = verifier;
    previous?.cancel();
    // A cancellation callback can synchronously arm a newer prompt. Never steal
    // its verifier or bind predecessor data to that later arm.
    if (!current()) {verifier.cancel(); return unverified();}
    verifier.arm(text, outcome => {
      try {onOutcome?.(current() ? outcome : 'unverified');} catch { /* bookkeeping only */ }
    }, fromEmptyComposer);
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

  /** Current PTY dimensions — used to skip no-op resizes that trigger Ink redraws */
  private _ptyCols = 120;
  private _ptyRows = 40;

  /**
   * Record the geometry a PTY was just spawned at. A reattached pane keeps the
   * tmux window's size, not the constructor's 120x40, and without this
   * `ptyGeometry` reported the old numbers for a live pane and the dedupe in
   * `resize()` skipped a real resize that happened to match them.
   */
  private _notePtySpawnGeometry(cols: number, rows: number): void {
    this._ptyCols = cols;
    this._ptyRows = rows;
  }

  /**
   * The geometry the CLI is actually drawing for, or null when nothing is
   * drawing.
   *
   * Exposed because `resize()` can decline a request outright (arbitration
   * below) and the asking client has no other way to find out: a browser
   * terminal that keeps a shape the PTY refused renders garbled output rather
   * than wrong-sized output, because Claude Code's repaints are computed from
   * the width it was told (issue #464). Both transports report this back.
   *
   * ⚠️ NULL WITHOUT A PANE, never the field values. The fields are seeded at
   * spawn (`_notePtySpawnGeometry`) and moved by `resize()`, but a session with
   * a dead pane (or one created through the API and never started) still
   * holds the constructor defaults of 120x40, or the size of a pane that is
   * gone. Reporting those made a client adopt a size no process had ever
   * been told, and on anything narrower than 120 columns it claimed another
   * device owned the pane when none existed. `reconcilePtyGeometry` treats a
   * report with no finite numbers as no evidence, which is the truth here.
   */
  get ptyGeometry(): { cols: number; rows: number } | null {
    return this.ptyProcess ? { cols: this._ptyCols, rows: this._ptyRows } : null;
  }

  /**
   * Live WebSocket connections that have announced a desktop viewport for this
   * session. While at least one is registered, small-viewport (mobile/tablet)
   * resizes are ignored so a phone glancing at the session can't reflow the
   * PTY under an active desktop view. Claims are connection-scoped: ws-routes
   * registers them on a desktop-typed resize and releases them on socket
   * close, so a mobile-only session (no desktop connected) keeps full control
   * of its own size — including narrowing below the spawn default.
   *
   * Deliberate tradeoff: claims are WS-only because only a socket has a
   * liveness signal. A desktop degraded to the stateless HTTP resize fallback
   * still applies its typed resizes but holds no claim, so a concurrent phone
   * can reflow it. This is cooperative UX arbitration, not a security
   * boundary — untyped (legacy/API) resizes bypass claims by design.
   */
  private _desktopSizeClaims = new Set<symbol>();

  /**
   * A desktop sizing claim only blocks small-viewport resizes while the
   * desktop is RECENTLY ACTIVE (claim registration or typed input within this
   * window). An abandoned-but-connected desktop tab (left open at home, screen
   * locked) must not hold a phone's view hostage: without this, the phone
   * renders a desktop-width stream in a narrow xterm — mid-word wraps, tmux
   * dot-fill, and Ink overdraw soup (the 0.9.8–0.9.12 mobile regression).
   */
  private static readonly DESKTOP_CLAIM_IDLE_MS = 90_000;

  /** Last evidence of a live desktop user (claim registered / typed input). */
  private _lastDesktopActivityAt = 0;

  /** Last desktop-typed dimensions, for re-asserting after a mobile override. */
  private _lastDesktopDims: { cols: number; rows: number } | null = null;

  /** True while a small viewport reflowed the pane past an idle desktop claim. */
  private _mobileSizeOverride = false;

  /** Register a live desktop sizing claim (see _desktopSizeClaims). */
  claimDesktopSizing(token: symbol): void {
    this._desktopSizeClaims.add(token);
    this._lastDesktopActivityAt = Date.now();
  }

  /** Release a desktop sizing claim when its connection goes away. */
  releaseDesktopSizing(token: symbol): void {
    this._desktopSizeClaims.delete(token);
  }

  /**
   * Record desktop user activity (typed input over a claim-holding socket).
   * If a phone reflowed the pane while the desktop was idle, the desktop
   * layout is restored — "whoever is actively using the session wins".
   */
  noteDesktopActivity(): void {
    this._lastDesktopActivityAt = Date.now();
    if (this._mobileSizeOverride && this._lastDesktopDims) {
      this._mobileSizeOverride = false;
      this.resize(this._lastDesktopDims.cols, this._lastDesktopDims.rows, { viewportType: 'desktop' });
    }
  }

  /**
   * Resizes the PTY terminal dimensions.
   * Skips the resize if dimensions haven't changed to avoid triggering
   * unnecessary Ink full-screen redraws (visible flicker on tab switch).
   *
   * Arbitration: while a desktop connection holds a sizing claim AND has been
   * active within DESKTOP_CLAIM_IDLE_MS, resizes from small viewports
   * (mobile/tablet) are ignored — shrink AND grow would both reflow the
   * desktop view. Once the desktop goes idle, a phone may take the pane (the
   * desktop re-asserts its size on its next typed input via
   * noteDesktopActivity). Without a desktop connected, small viewports
   * control the PTY size freely.
   *
   * @param cols - Number of columns (width in characters)
   * @param rows - Number of rows (height in lines)
   */
  resize(cols: number, rows: number, options: { viewportType?: ResizeViewportType; force?: boolean } = {}): void {
    const isSmallViewport = options.viewportType === 'mobile' || options.viewportType === 'tablet';
    if (options.viewportType === 'desktop') {
      this._lastDesktopDims = { cols, rows };
      this._lastDesktopActivityAt = Date.now();
      this._mobileSizeOverride = false;
    }
    if (isSmallViewport && this._desktopSizeClaims.size > 0) {
      if (Date.now() - this._lastDesktopActivityAt < Session.DESKTOP_CLAIM_IDLE_MS) {
        // Declined. The caller is told nothing here on purpose — the decision
        // belongs to the session, not the socket — but the caller MUST report
        // `ptyGeometry` back afterwards so the asking client can adopt
        // the shape it did not get. Both transports do; see issue #464.
        return;
      }
      this._mobileSizeOverride = true;
    }
    const dimsChanged = cols !== this._ptyCols || rows !== this._ptyRows;
    if (this.ptyProcess && (dimsChanged || options.force)) {
      this._ptyCols = cols;
      this._ptyRows = rows;
      if (!IS_TEST_MODE && this._mux && this._muxSession) {
        this._mux.resizeWindow?.(this._muxSession.muxName, cols, rows);
      }
      this.ptyProcess.resize(cols, rows);
    }
  }

  // Legacy method for compatibility with session-manager
  async start(): Promise<void> {
    this._status = 'idle';
  }

  // Legacy method for sending input - wraps runPrompt
  async sendInput(input: string): Promise<void> {
    this._status = 'busy';
    this._markActivity(true);
    this.runPrompt(input).catch((err) => {
      const errorMsg = getErrorMessage(err);
      // Clean up task state so the task queue doesn't get stuck
      if (this._currentTaskId) {
        const taskId = this._currentTaskId;
        this._currentTaskId = null;
        this._status = 'idle';
        this._markActivity(true);
        this.emit('taskError', taskId, errorMsg);
      } else {
        this._status = 'idle';
      }
      this.emit('error', errorMsg);
    });
  }

  /**
   * Remove event listeners from TaskTracker and RalphTracker.
   * Prevents memory leaks by ensuring handlers don't persist after session stop.
   */
  private cleanupTrackerListeners(): void {
    // Remove TaskTracker handlers
    if (this._taskTrackerHandlers) {
      this._taskTracker.off('taskCreated', this._taskTrackerHandlers.taskCreated);
      this._taskTracker.off('taskUpdated', this._taskTrackerHandlers.taskUpdated);
      this._taskTracker.off('taskCompleted', this._taskTrackerHandlers.taskCompleted);
      this._taskTracker.off('taskFailed', this._taskTrackerHandlers.taskFailed);
      this._taskTrackerHandlers = null;
    }

    // Remove RalphTracker handlers
    if (this._ralphHandlers) {
      this._ralphTracker.off('loopUpdate', this._ralphHandlers.loopUpdate);
      this._ralphTracker.off('todoUpdate', this._ralphHandlers.todoUpdate);
      this._ralphTracker.off('completionDetected', this._ralphHandlers.completionDetected);
      this._ralphTracker.off('statusBlockDetected', this._ralphHandlers.statusBlockDetected);
      this._ralphTracker.off('circuitBreakerUpdate', this._ralphHandlers.circuitBreakerUpdate);
      this._ralphTracker.off('exitGateMet', this._ralphHandlers.exitGateMet);
      this._ralphHandlers = null;
    }

    // Remove BashToolParser handlers
    if (this._bashToolHandlers) {
      this._bashToolParser.off('toolStart', this._bashToolHandlers.toolStart);
      this._bashToolParser.off('toolEnd', this._bashToolHandlers.toolEnd);
      this._bashToolParser.off('toolsUpdate', this._bashToolHandlers.toolsUpdate);
      this._bashToolHandlers = null;
    }

    // Destroy all trackers to release memory and stop timers
    this._bashToolParser.destroy();
    this._taskTracker.destroy();
    this._ralphTracker.destroy();
  }

  /**
   * Stops the session and cleans up resources.
   *
   * This kills the PTY process and optionally the associated tmux session.
   * All buffers are cleared and the session is marked as stopped.
   *
   * @param killMux - Whether to also kill the mux session (default: true)
   *
   * @example
   * ```typescript
   * // Stop and kill everything
   * await session.stop();
   *
   * // Stop but keep mux session running for later reattachment
   * await session.stop(false);
   * ```
   */
  /** Capture original local transport before an asynchronous candidate cleanup starts. */
  captureCleanupStop(stillCurrent: () => boolean): {require: () => void; stop: () => Promise<void>} {
    const mux = this._mux, record = mux?.getSession(this.id), pty = this.ptyProcess;
    const owner = this.owner, mode = this.mode, epoch = this.#workspaceHookEpoch;
    const ptyStat = pty && readProcStat(pty.pid);
    const fields = record && {sessionId: record.sessionId, muxName: record.muxName, pid: record.pid,
      createdAt: record.createdAt, owner: record.owner, remote: record.remote, docker: record.docker};
    const original = () => stillCurrent() && this.owner === owner && this.mode === mode && this._mux === mux
      && mux?.getSession(this.id) === record && (!record || (Object.entries(fields!).every(([key, value]) =>
        record[key as keyof MuxSession] === value)));
    // A console wrapper does not prove ownership of the native job behind it.
    // Preserve that attempt for supported native reconciliation; never stop by SID.
    if (!this._providerEffectsAdmitted()
      || (this._muxSession !== null && this._muxSession !== record)
      || (record && (record !== this._muxSession || record.sessionId !== this.id || record.owner !== owner))
      || (this._pid !== null && !record && !pty)
      || this._workerBacked || this._remote || this._docker
      || (record && !mux?.killSessionIfCurrent))
      throw new Error('Candidate cleanup required: original provider stop authority is unavailable');
    if (pty && (!ptyStat || ptyStat.ppid !== process.pid))
      throw new Error('Candidate cleanup required: original PTY identity was not verified');
    if (!original()) throw new Error('Candidate cleanup required: original session changed');
    const require = () => {
      if (this.#workspaceHookEpoch !== epoch || this.ptyProcess !== pty || !original()
        || (pty && readProcStat(pty.pid)?.startTime !== ptyStat?.startTime))
        throw new Error('Candidate cleanup required: original provider generation or transport changed');
    };
    return {require, stop: () => { require(); return this.stop(true, {admitted: stillCurrent, transportCurrent: original,
      pty, ptyStartTime: ptyStat?.startTime, record}); }};
  }

  async stop(
    killMux: boolean = true,
    expected?: {
      admitted: () => boolean;
      transportCurrent: () => boolean;
      pty: pty.IPty | null;
      ptyStartTime: number | undefined;
      record: MuxSession | undefined;
    }
  ): Promise<void> {
    const originalPty = this.ptyProcess;
    let originalExitObserved = false;
    const assertCurrent = () => {
      if (expected && !expected.admitted()) throw new Error('Candidate cleanup required: original session changed');
    };
    const assertTransport = () => {
      assertCurrent();
      // Only the captured PTY's actual exit callback plus its verified process
      // disappearance can consume that original transport. A cleared slot alone
      // proves nothing, and a replacement PTY is always a different subject.
      const originalExited =
        expected &&
        originalPty &&
        originalExitObserved &&
        this.ptyProcess === null &&
        readProcStat(originalPty.pid)?.startTime !== expected.ptyStartTime;
      if (expected && (!expected.transportCurrent() || (this.ptyProcess !== expected.pty && !originalExited)))
        throw new Error('Candidate cleanup required: original transport changed');
    };
    assertTransport();
    this.#workspaceHookPreparation = undefined;
    this._invalidateWorkspaceHooks();
    // Set stopped flag first to prevent new timers from being created
    this._isStopped = true;
    // A pane that is gone is watching nothing. Nothing probes a stopped session, so
    // without this the last chip it drew would ride along on its row forever.
    this._watching = null;

    this._clearAllTimers();

    // Drop desktop sizing claims defensively. Sockets normally release their
    // own claim on close, but a hung client's close event can lag the session
    // teardown by up to a ping cycle — don't let a stale claim suppress
    // mobile resizes if this Session object sees any further use.
    this._desktopSizeClaims.clear();

    // Immediately cleanup Promise callbacks to prevent orphaned references
    // during the rest of stop() processing (e.g., if mux kill times out)
    if (this.rejectPromise && !this._promptResolved) {
      this._promptResolved = true;
      this.rejectPromise(new Error('Session stopped'));
    }
    this.resolvePromise = null;
    this.rejectPromise = null;

    // Remove event listeners from trackers to prevent memory leaks
    this.cleanupTrackerListeners();

    if (originalPty) {
      let observeExit!: () => void;
      const exited = new Promise<void>((resolve) => {
        observeExit = resolve;
      });
      const exitSubscription = expected
        ? originalPty.onExit(() => {
            originalExitObserved = true;
            observeExit();
          })
        : undefined;
      try {
        if (killMux) {
          // Full kill: SIGTERM → wait → SIGKILL the PTY and its children. Every signal,
          // the first included, goes only to a PTY child verified at that moment (see
          // stopPtyChild): node-pty's kill() is a bare process.kill(pid), so a zero,
          // reused or foreign pid must never reach it. Unverified: no signal here; the
          // mux teardown below still runs.
          const stopped = await stopPtyChild(
            originalPty,
            {
              stat: readProcStat,
              kill: (p, sig) => {
                assertTransport();
                return process.kill(p, sig);
              },
              selfPid: process.pid,
              selfPgid: readProcStat(process.pid)?.pgid ?? null,
              wait: async (pids) => {
                await waitForProcessesExit(pids, { timeoutMs: GRACEFUL_SHUTDOWN_DELAY_MS });
                assertTransport();
              },
              warn: (msg) => console.warn(`[Session] ${msg}`),
            },
            assertTransport,
            expected?.ptyStartTime
          );
          if (expected) {
            if (stopped !== 'stopped')
              throw new Error('Candidate cleanup required: original PTY stop was not verified');
            await waitForProcessesExit([originalPty.pid], { timeoutMs: GRACEFUL_SHUTDOWN_DELAY_MS });
            assertTransport();
            // Join the real callback before replacing observers or admitting a
            // same-ID successor. A Linux zombie ends the liveness wait before
            // node-pty reaps it, so verify disappearance after that callback.
            let timer: ReturnType<typeof setTimeout> | undefined;
            try {
              await Promise.race([
                exited,
                new Promise<never>((_resolve, reject) => {
                  timer = setTimeout(
                    () => reject(new Error('Candidate cleanup required: original PTY callback is pending')),
                    GRACEFUL_SHUTDOWN_DELAY_MS
                  );
                }),
              ]);
            } finally {
              if (timer) clearTimeout(timer);
            }
            assertTransport();
            if (readProcStat(originalPty.pid)?.startTime === expected.ptyStartTime)
              throw new Error('Candidate cleanup required: original PTY exit was not confirmed');
          }
        } else {
          // Server shutdown: just detach — the process lives on inside tmux
          console.log('[Session] Detaching from PTY (server shutdown) — mux session preserved');
        }

        assertTransport();
        this.ptyProcess = null;
      } finally {
        exitSubscription?.dispose();
      }
    }
    this._pid = null;
    this._status = killMux ? 'stopped' : 'idle';
    this._currentTaskId = null;

    // Clear task description cache and agent tree to prevent memory leak
    this._taskCache.clear();
    this._childAgentIds = [];

    // Kill the associated mux session if requested
    if (killMux && this._mux) {
      // Try to kill mux session even if _muxSession is not set (e.g., restored sessions)
      try {
        assertCurrent();
        const killed = expected
          ? expected.record
            ? await this._mux.killSessionIfCurrent!(
                this.id,
                expected.record,
                () => expected.admitted() && expected.transportCurrent()
              )
            : false
          : await this._mux.killSession(this.id);
        assertCurrent();
        if (expected && expected.record && !killed)
          throw new Error('Candidate cleanup required: original mux stop was not confirmed');
        if (expected && this._mux.getSession(this.id))
          throw new Error('Candidate cleanup required: a mux record remains after the original stop');
        if (killed) {
          console.log('[Session] Killed mux session for:', this.id);
        }
      } catch (err) {
        if (expected) throw err;
        console.error('[Session] Failed to kill mux session:', err);
      }
      assertCurrent();
      this._muxSession = null;
    } else if (this._muxSession && !killMux) {
      console.log('[Session] Keeping mux session alive:', this._muxSession.muxName);
      this._muxSession = null; // Detach but don't kill
    }
  }

  assignTask(taskId: string): void {
    this._currentTaskId = taskId;
    this._status = 'busy';
    this._terminalBuffer.clear();
    this._textOutput.clear();
    this._errorBuffer = '';
    this._messages = [];
    this._markActivity(true);
  }

  clearTask(): void {
    this._currentTaskId = null;
    this._status = 'idle';
    this._markActivity(true);
  }

  getOutput(): string {
    return this._textOutput.value;
  }

  getError(): string {
    return this._errorBuffer;
  }

  getTerminalBuffer(): string {
    return this._terminalBuffer.value;
  }

  clearBuffers(): void {
    this._terminalBuffer.clear();
    this._textOutput.clear();
    this._errorBuffer = '';
    this._messages = [];
    this._taskTracker.clear();
    this._ralphTracker.clear();
    this._taskCache.clear();
  }
}
