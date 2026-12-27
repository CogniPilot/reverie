import type { DockerEmployeeProviderView } from './docker-employee-engine.js';
import type {DockerEmployeeProviderLaunch} from './docker-employee-provider-launch.js';
import type { Session } from './session.js';
import type { ProviderLaunchPublication } from './provider-launch-publication.js';
import type { NativeMuxRegistration, NativeMuxStartupPane } from './owner-auth/native-module.js';
import type { AttachmentOptions, FrontAttachment, MuxInputTicket } from './rust-front/terminal-attachments.js';
import type { NewlineSequence } from './config/cli-registry/types.js';
import type { Effected } from './rust-front/tmux-effects.js';
import type { PaneLiveness } from './signal-target.js';

/** One observation of the original pane from the terminal owner. */
export interface ProviderPaneObservation {
  before: PaneLiveness;
  after: PaneLiveness;
  screen: string | null;
}

/** Local tmux sessions only. Group 1 is the session ID prefix used for recovery. */
export const SAFE_MUX_NAME_PATTERN = /^reverie-([a-f0-9-]+)$/;

export const REMOTE_SSH_SESSIONS_RETIRED = 'Remote SSH sessions are retired';

/** Name selected for a new registration in the Office tmux server. */
export function muxNameForSession(sessionId: string): string {
  return `reverie-${sessionId.slice(0, 8)}`;
}

/** A selected terminal mutation was refused; this never permits a fallback process. */
export class MuxMutationRefusedError extends Error {
  constructor(reason: 'busy' | 'changed' | 'unconfirmed') {
    super(reason === 'busy' ? 'Another operation owns this terminal. Refresh its status before retrying.'
      : reason === 'unconfirmed' ? 'The current terminal pane could not be confirmed. Refresh its status before retrying.'
      : 'The original terminal changed. Refresh its status before retrying.');
    this.name = 'MuxMutationRefusedError';
  }
}
/**
 * @fileoverview Terminal multiplexer abstraction layer (tmux).
 *
 * Defines the TerminalMultiplexer interface that TmuxManager implements.
 *
 * @module mux-interface
 */

import type { EventEmitter } from 'node:events';
import type {ResourceWorkerLaunch} from './resource-worker-launch.js';
import type {
  NiceConfig,
  ClaudeMode,
  SessionMode,
  OpenCodeConfig,
  CodexConfig,
  EffortLevel,
  GeminiConfig,
  AntigravityConfig,
  PiConfig,
  GrokConfig,
  DeepSeekConfig,
  OmpConfig,
  SessionRemote,
  SessionDocker,
  PaneExit,
  StatusLineExporter,
} from './types.js';

/** Input authority remains distinct from exclusive composer/idle gates. */
export interface MuxInputOptions {
  /** One original registered write issued by the Rust attachment owner. */
  muxReceipt?: MuxInputTicket;
  /** The guarded composer kept the text and withheld its Enter. */
  onTypedUnsent?: () => void;
  opencode?: boolean | 'person';
  requireEmptyComposer?: boolean;
  stillIdle?: () => boolean;
  /** Original operation authority; distinct from exclusive composer/idle gates. */
  admitted?: () => boolean;
  /**
   * What must still hold once the keys are out, read then in place of `admitted`. For a write whose `admitted` also
   * carries a condition its own keys end: an Enter pressed only while the pane is idle starts a turn, and that turn is
   * no doubt about where the Enter went.
   */
  settled?: () => boolean;
}

/**
 * Multiplexer session metadata.
 *
 * A row saved in mux-sessions.json may also carry `respawnConfig` and `ralphEnabled`
 * from the retired auto-respawn and Ralph features. Nothing reads or produces them;
 * a loaded row keeps them and they are written back unchanged.
 */
export interface MuxSession {
  /** Reverie session ID */
  sessionId: string;
  /** Multiplexer session name (e.g., "reverie-abc12345") */
  muxName: string;
  /** Process PID */
  pid: number;
  /** Timestamp when created */
  createdAt: number;
  /** Working directory */
  workingDir: string;
  /** Remote execution metadata for local tmux sessions wrapping SSH */
  remote?: SessionRemote;
  /** Docker execution metadata for local tmux sessions wrapping `docker exec` */
  docker?: SessionDocker;
  /** Owning username in multi-user mode (round-tripped through recovery like remote/docker) */
  owner?: string;
  /** Session mode */
  mode: SessionMode;
  /** Whether webserver is attached to this session */
  attached: boolean;
  /** Session display name (tab name) */
  name?: string;
  /** Whether the current launch carries the statusLine exporter; set on every create and respawn. */
  statusLine?: StatusLineExporter;
  /**
   * This record was rebuilt from the tmux socket rather than from Reverie's own
   * bookkeeping, so everything on it but the name and the pid is a guess. Its
   * synthetic `restored-<fragment>` id cannot find the session's `state.json`
   * entry either, which means a remote or docker session rediscovered this way
   * arrives with no `remote`/`docker` metadata and looks local. Anything that
   * would be WRONG about such a session rather than merely vague must fail
   * closed on this flag.
   *
   * ⚠ It is PERMANENT, not merely true for the boot that rediscovered the
   * session: `saveSessions()` serializes the whole record to
   * `mux-sessions.json` and `loadSessions()` restores it, so a genuinely local
   * session rediscovered once stays opted out of everything keyed on this for
   * the life of that record. That is the safe direction to fail, and it costs
   * only the guess Reverie is declining to make.
   */
  discovered?: boolean;
}

/** Provider configuration projected for one pane launch. */
export interface ProviderLaunchOptions {
  model?: string;
  claudeMode?: ClaudeMode;
  allowedTools?: string;
  openCodeConfig?: OpenCodeConfig;
  codexConfig?: CodexConfig;
  geminiConfig?: GeminiConfig;
  antigravityConfig?: AntigravityConfig;
  piConfig?: PiConfig;
  grokConfig?: GrokConfig;
  deepSeekConfig?: DeepSeekConfig;
  ompConfig?: OmpConfig;
  /** Claude CLI defaults injected through `--settings`, overridable in the session. */
  effort?: EffortLevel;
  advisorModel?: string;
}

/** Options for creating a new multiplexer session. */
export interface CreateSessionOptions extends ProviderLaunchOptions {
  /** Actual private first-provider owner; never persisted or accepted over HTTP. */
  dockerContinuationLaunch?:DockerEmployeeProviderLaunch;
  dockerContinuationView?:DockerEmployeeProviderView;
  /** Internal, launch-only exact workspace trust for managed Codex. */
  codexTrustWorkspace?: string;
  /** Internal, launch-only trust for Reverie's own Codex hooks (shell-escaped --config value). */
  codexHookTrust?: string;
  /** Internal reconnect: the broker must never launch a new provider. */
  workerAttachOnly?: boolean;
  /** Process-local final admission (an owner stop holds the pane), checked right before the first process starts. */
  admitted?: () => boolean;
  /** Private, at-most-once boundary after final admission, immediately before the actual command. */
  onProviderDispatch?: () => void;
  /** Actual read-only viewer transport dispatch; never a provider receipt. */
  onViewerDispatch?: () => void;
  /** Actual original acknowledged writer owner, never supplied by a request DTO. */
  providerLaunch?: ProviderLaunchPublication;
  providerSubject?: Session;
  /** Process-local fixed resource actor join, never a persisted/wire option. */
  workerResourceLaunch?: ResourceWorkerLaunch;
  sessionId: string;
  workingDir: string;
  mode: SessionMode;
  name?: string;
  /**
   * Name pinned on a claude spawn as `--name` (version-gated, sanitized, local only).
   * Deliberately NOT `name`: `--name` owns the prompt-box label, the `/resume` picker
   * entry and the terminal title, and a pinned title stops Claude generating its own,
   * so only a user-chosen name belongs here (see `Session.cliPinnedName`).
   */
  cliName?: string;
  niceConfig?: NiceConfig;
  /** When restoring after reboot, resume a previous Claude conversation by its session ID */
  resumeSessionId?: string;
  /** Internal ordered candidates, checked only inside the actual launch namespace. */
  claudeResumeCandidates?: readonly string[];
  /** Extra env vars exported before launching the CLI (e.g., CLAUDE_CODE_EXPERIMENTAL_AGENT_TEAMS). Ephemeral — not written to disk. */
  envOverrides?: Record<string, string>;
  /** tmux history-limit (scrollback lines) allocated when this session is created. */
  historyLimit?: number;
  /** Remote execution metadata for local tmux sessions wrapping SSH */
  remote?: SessionRemote;
  /** Docker execution metadata for local tmux sessions wrapping `docker exec` */
  docker?: SessionDocker;
  /** Owning username in multi-user mode; persisted for recovery. */
  owner?: string;
}

/** Options for respawning a dead pane. */
export interface RespawnPaneOptions extends ProviderLaunchOptions {
  /** Actual private first-provider owner; never persisted or accepted over HTTP. */
  dockerContinuationLaunch?:DockerEmployeeProviderLaunch;
  dockerContinuationView?:DockerEmployeeProviderView;
  /** Reconnect an existing worker viewer only; the broker refuses any cold start. */
  workerAttachOnly?: boolean;
  /** Process-local final admission (an owner stop holds the pane), checked with stillCurrent right before the launch. */
  admitted?: () => boolean;
  /** Private, at-most-once boundary after final admission, immediately before the actual command. */
  onProviderDispatch?: () => void;
  /** Actual read-only viewer transport dispatch; never a provider receipt. */
  onViewerDispatch?: () => void;
  /** Actual original acknowledged writer owner, never supplied by a request DTO. */
  providerLaunch?: ProviderLaunchPublication;
  providerSubject?: Session;
  /** Internal, launch-only exact workspace trust for managed Codex. */
  codexTrustWorkspace?: string;
  /** Internal, launch-only trust for Reverie's own Codex hooks (shell-escaped --config value). */
  codexHookTrust?: string;
  sessionId: string;
  workingDir: string;
  mode: SessionMode;
  /** Refuse if the pane is running at respawn time; never kill a process that won a recovery race. */
  onlyIfDead?: boolean;
  /** Internal current-owner/binding guard, checked after awaited preparation. */
  stillCurrent?: () => boolean;
  /** Session display name (tab name). */
  name?: string;
  /**
   * Name pinned on a respawned claude as `--name` (version-gated, sanitized, local only).
   * Deliberately NOT `name`: `--name` owns the prompt-box label, the `/resume` picker
   * entry and the terminal title, and a pinned title stops Claude generating its own,
   * so only a user-chosen name belongs here (see `Session.cliPinnedName`).
   */
  cliName?: string;
  niceConfig?: NiceConfig;
  /** Resume a previous Claude conversation when respawning */
  resumeSessionId?: string;
  claudeResumeCandidates?: readonly string[];
  /** Extra env vars exported before launching the CLI (preserved across respawns). */
  envOverrides?: Record<string, string>;
  /**
   * Env vars to REMOVE from the tmux session (`setenv -u`) before `envOverrides` is
   * applied. `setenv` persists at the tmux-session level and is inherited by
   * `respawn-pane`, so a key that merely disappears from `envOverrides` stays set
   * for the relaunched CLI; clearing a custom-model selection has to name it.
   */
  unsetEnvKeys?: string[];
  /** Original tmux history-limit retained for config parity; respawn cannot resize the existing pane. */
  historyLimit?: number;
  /** Remote execution metadata for local tmux sessions wrapping SSH */
  remote?: SessionRemote;
  /** Docker execution metadata for local tmux sessions wrapping `docker exec` */
  docker?: SessionDocker;
  /** Owning username (multi-user); redundant on respawn since the Session object survives, kept for shape parity. */
  owner?: string;
}

/** Options for pane buffer capture (COD-47 full-history mode). */
export interface PaneCaptureOptions {
  /**
   * Capture the entire scrollback instead of just the visible frame, as linear
   * text ending with a cursor move back to the pane's caret position. An
   * implementation returns '' when the pane holds nothing visible, which the
   * caller reads as "nothing to replay" and keeps its existing history.
   */
  fullHistory?: boolean;
  /** Bound the full-history capture to this many scrollback lines (`-S -<N>`). */
  historyLimitLines?: number;
  /**
   * Full-history only: scrollback rows read from somewhere other than this pane
   * (raw `capture-pane -p -e -J` text, oldest first). The pane then contributes
   * only its visible frame and caret, and its own history is not read. A remote
   * session's real history lives in the REMOTE tmux (`remote-pane-history.ts`).
   */
  scrollbackOverride?: string;
  /**
   * With `scrollbackOverride`: the screen rows of the pane that history came
   * from, read right after it. The frame this pane captures later can have
   * scrolled past some of them, or show only part of a taller screen, so the
   * rows above where the frame's top overlaps them are kept between the
   * scrollback and the frame.
   */
  scrollbackOverrideScreen?: string;
  /**
   * Byte cap the consumer will keep from the capture. Sizes the child-process
   * stdout buffer (with slack) so multi-MB scrollback dumps aren't killed by
   * the 1MB execSync default (ENOBUFS).
   */
  maxCaptureBytes?: number;
  /**
   * Filled in by the implementation with the pane geometry the capture was
   * really taken at, which is not always the geometry the caller last asked
   * for: a resize and a capture can race, and a pane whose size a desktop
   * viewport has claimed ignores a smaller client's resize outright. A
   * visible-frame capture addresses every row absolutely, so a consumer
   * rendering it needs the real height to know the frame fits.
   */
  capturedGeometry?: { cols: number; rows: number };
  /**
   * Filled in by the implementation with the number of rows the pane holds in
   * scrollback ABOVE the visible frame (tmux `#{history_size}`), read in the
   * same query as the geometry. 0 means a full-history capture can return
   * nothing beyond the visible frame: a pane in the alternate screen (a
   * fullscreen CLI that keeps its transcript itself) never accumulates any.
   * A full-history capture bounded by `historyLimitLines` below this depth
   * left older lines behind in the multiplexer, which the caller must report
   * as recoverable. Absent when the pane could not be queried.
   */
  capturedHistoryLines?: number;
  /**
   * Filled in by the implementation with whether the pane was in the alternate
   * screen at capture time, when it can tell. tmux keeps no history for such a
   * pane (a nested tmux client puts it there), so a full-history capture of it
   * holds one screen plus whatever the pane held before.
   */
  capturedAlternateOn?: boolean;
}

/** Retain the registration as well as the OS and placement evidence used to stop this pane. */
export function captureMuxStopIdentity(
  mux: Pick<TerminalMultiplexer, 'capturePaneRegistration' | 'getSession'>, sessionId: string, original: MuxSession,
): () => boolean {
  const registration = mux.capturePaneRegistration?.(sessionId, original);
  if (mux.capturePaneRegistration && !registration) return () => false;
  const { muxName, pid, createdAt, owner, mode, remote, docker, discovered } = original;
  return () => original.sessionId === sessionId && mux.getSession(sessionId) === original
    && original.muxName === muxName && original.pid === pid && original.createdAt === createdAt
    && original.owner === owner && original.mode === mode && original.remote === remote
    && original.docker === docker && original.discovered === discovered && (!registration || registration());
}

export interface CapturedMuxEnd {
  current(): boolean;
  end(admitted: () => boolean): Promise<boolean>;
}

/**
 * Terminal multiplexer interface.
 *
 * Implemented by TmuxManager.
 *
 * Events emitted:
 * - `sessionCreated` (session: MuxSession) - New session created
 * - `sessionKilled` (data: { sessionId: string }) - Session terminated
 * - `sessionDied` (data: { sessionId: string }) - Session died unexpectedly
 * - `paneExitsUpdated` () - A pane read finished; ask `getPaneExit()` per session
 */
export interface TerminalMultiplexer extends EventEmitter {
  /** Which backend this instance uses */
  readonly backend: 'tmux';

  /** The dedicated tmux socket name all sessions live on (e.g. "reverie"). */
  readonly muxSocket: string;

  // ========== Lifecycle ==========

  /**
   * Create a new multiplexer session.
   * The session runs the appropriate command (claude, opencode, or shell) in detached mode.
   */
  createSession(options: CreateSessionOptions): Promise<MuxSession>;

  /**
   * Kill a session and all its child processes.
   * Uses a multi-strategy approach (children → process group → mux kill → SIGKILL).
   */
  killSession(sessionId: string): Promise<boolean>;
  /** Capture the registered row before a stop can wait on its terminal client. */
  captureSessionEnd?(sessionId: string, original: MuxSession): CapturedMuxEnd;
  /** Optional exact-record cleanup capability. Implementations must recheck admission at every effect boundary. */
  killSessionIfCurrent?(sessionId: string, original: MuxSession, admitted: () => boolean): Promise<boolean>;

  /** Clean up resources (stop stats collection, etc.) */
  destroy(): void;

  // ========== Queries ==========

  /** Get all tracked sessions */
  getSessions(): MuxSession[];

  /** Get a session by Reverie session ID */
  getSession(sessionId: string): MuxSession | undefined;

  publishLocalProviderHooks?(pane: MuxSession, generation: string, current: () => boolean): Promise<void>;
  clearLocalProviderHooks?(pane: MuxSession): void;

  /** Observe the current registration of this exact pane for queued input. */
  inputRegistration?(sessionId: string, pane: MuxSession): NativeMuxRegistration | undefined;
  capturePaneRegistration?(
    sessionId: string, pane: MuxSession, original?: NativeMuxRegistration
  ): (() => boolean) | undefined;
  /** Open a client for this exact row through the installed terminal owner. */
  attachClient?(pane: MuxSession, cols: number, rows: number, truecolor: boolean, display?: AttachmentOptions): Promise<FrontAttachment | undefined>;
  readonly awaitClaudeStartup?: (recording: number, attempt: number) => Promise<boolean>;

  // ========== Input ==========

  /**
   * Send input to a session via tmux send-keys.
   */
  sendInput(sessionId: string, input: string, options?: MuxInputOptions): Promise<boolean>;
  sendNewline(sessionId: string, chord: NewlineSequence, admitted: () => boolean): Promise<Effected>;

  // ========== Metadata ==========

  /** Update the display name of a session */
  updateSessionName(sessionId: string, name: string): boolean;

  /** Update the persisted mode of a session (the CLI its pane runs on the next launch) */
  updateSessionMode(sessionId: string, mode: SessionMode): boolean;

  /** Mark session as attached/detached */
  setAttached(sessionId: string, attached: boolean): void;

  /** Register an externally-created session for tracking */
  registerSession(session: MuxSession): void;

  /** Apply history-limit to live panes where tmux supports it, otherwise to future panes. */
  setHistoryLimit(limit: number): Promise<void>;

  // ========== Discovery ==========

  /**
   * Reconcile tracked sessions with actual running sessions.
   * Finds dead sessions and discovers unknown ones.
   */
  reconcileSessions(): Promise<{ alive: string[]; dead: string[]; discovered: string[] }>;

  // ========== PTY Attachment ==========

  /**
   * Get the command to spawn for attaching to a session ('tmux').
   */
  getAttachCommand(): string;

  /**
   * Get the arguments for attaching to a session by mux name.
   */
  getAttachArgs(muxName: string): string[];

  // ========== Availability ==========

  /** Check if the multiplexer binary is available on the system */
  isAvailable(): boolean;

  /** Check if a multiplexer session actually exists (process-level check, not just tracked) */
  muxSessionExists(muxName: string): boolean;

  /** Check if the pane in a session is dead (command exited but remain-on-exit keeps it alive) */
  isPaneDead(muxName: string): boolean;
  /** Read short-lived exit evidence bound to the original wait's mux registration. */
  waitPaneDead?(sessionId: string, muxName: string): boolean;
  /**
   * The pane process `pid` and its descendants, each with its start time, as the terminal owner reads them now. It
   * only reads: a mode switch takes it before a restart to report which processes outlived the old command.
   */
  paneTree(pid: number | null | undefined): Promise<import('./rust-front/tmux-effects.js').TreeProcess[]>;
  /** Which processes of a {@link paneTree} still run as the same process (same pid and start time). */
  survivors(tree: readonly import('./rust-front/tmux-effects.js').TreeProcess[]): Promise<import('./rust-front/tmux-effects.js').TreeProcess[]>;
  /** Positive exact-pane readback; unreadable must never count as connected. */
  readPaneLiveness?(muxName: string): Promise<import('./signal-target.js').PaneLiveness>;
  /** Hold the exact terminal owner registration for a later pane read. */
  captureRegisteredPaneRead?(pane: MuxSession): (() => Promise<PaneLiveness>) | undefined;
  observeProviderPane?(pane: MuxSession, captureScreen: boolean): Promise<ProviderPaneObservation | undefined>;
  observeStartupPane?(muxName: string): Promise<NativeMuxStartupPane>;
  /** Current process-local receipt of this manager's own original boxed pane dispatch. */
  dockerViewerPane?(sessionId: string, original: MuxSession): import('./docker-viewer-pane.js').DockerViewerPane | undefined;
  /** The tmux server's process id and socket path as `PID|PATH`, as the terminal owner reads them now. */
  viewerServer?(): string | null;
  /** Detach the console's own client of a Docker viewer row, when it is its terminal's only client. Sends no signal. */
  detachViewerClient?(row: MuxSession, client: import('./rust-front/tmux-effects.js').ViewerClient): Promise<boolean>;
  /** Whether tmux was read and lists no client with this process or terminal. */
  viewerClientGone?(row: MuxSession, client: import('./rust-front/tmux-effects.js').ViewerClient): Promise<boolean>;

  /**
   * What the last pane read saw of this session's agent, or `undefined` for
   * UNKNOWN (Ark0N/Codeman#446). Unlike `isPaneDead()` this costs nothing: it
   * reads a map the batched watcher fills, so it answers no fresher than that
   * watcher's interval and the three synchronous `isPaneDead()` callers still
   * need their own probe. See {@link PaneExit}.
   */
  getPaneExit?(muxName: string): PaneExit | undefined;

  /**
   * How many authoritative pane reads have agreed on the exit `getPaneExit()`
   * reports, or 0 when it reports none. The exited-agent sweep closes a session
   * after two confirmations, as required by Rust's `terminal_pane` policy.
   * A multiplexer without this method never has a session closed by it.
   */
  getPaneExitReadCount?(muxName: string): number;

  /** Forget a session's exit observation, e.g. once its pane has been respawned. */
  clearPaneExit?(muxName: string): void;

  /** Start polling every pane on the socket for an exited agent. */
  startPaneExitWatcher?(intervalMs?: number): void;

  /** Stop the pane-exit watcher. */
  stopPaneExitWatcher?(): void;

  /** Respawn a dead pane with a fresh command. Returns the new PID or null on failure. */
  respawnPane(options: RespawnPaneOptions): Promise<number | null>;

  /**
   * Capture a pane's current tmux buffer with ANSI escape codes preserved.
   * Pass `{ fullHistory: true }` to capture the entire scrollback as linear
   * text instead of just the visible single-screen frame (COD-47).
   */
  capturePaneBuffer?(muxName: string, paneTarget?: string, opts?: PaneCaptureOptions): Promise<string | null>;
  /** Type keystrokes into one pane of a session (a teammate's), literally, each carriage return as Enter. */
  sendInputToPane?(muxName: string, paneTarget: string, input: string): boolean;

  /**
   * Capture the active pane's current tmux buffer with ANSI escape codes preserved.
   * Pass `{ fullHistory: true }` to capture the entire scrollback (COD-47).
   */
  captureActivePaneBuffer?(muxName: string, opts?: PaneCaptureOptions, original?: MuxSession): Promise<string | null>;

  /**
   * Plain text of the visible frame: no styles, no cursor query, no repaint
   * reconstruction. Deliberately cheaper than `capturePaneBuffer` because idle
   * detection calls it on a timer: it only needs to read what the CLI is
   * currently rendering, never to replay it into an xterm. Returns null when the
   * pane cannot be read.
   */
  /** `escapes` keeps SGR codes (`capture-pane -e`), for readers that must see styling such as Codex's dim placeholder. */
  capturePaneText?(muxName: string, paneTarget?: string, options?: { escapes?: boolean }): string | null;
  /** `capturePaneText` without blocking live terminal I/O: the same capture, read for checks that may wait for it. */
  capturePaneTextAsync?(muxName: string, paneTarget?: string, options?: { escapes?: boolean }): Promise<string | null>;
  /** A screen from the original live pane. Undefined if its registration could not be confirmed. */
  captureActivityScreen?(pane: MuxSession, escapes?: boolean): Promise<string | null | undefined>;
  /** Whether the pane still shows a sign-in refusal for this exact registration. */
  observeSignedOut?(pane: MuxSession): Promise<boolean | null>;
}
