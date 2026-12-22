import { nativeOffice, type NativeTerminalCommand } from './owner-auth/native-module.js';
import { MANAGED_CLAUDE_BRIEF } from './worker-client-paths.js';
import { guardedCallback } from './utils/guarded-callback.js';
import { DOCKER_CODEX_WORKSPACE_PROGRAM } from './docker-employee-codex-workspace.js';
import { dockerPlanDestinationEnvironment, dockerPlanGeneration } from './docker-plan-install-data.js';
import { DockerEmployeeProviderView } from './docker-employee-engine.js';
import { dockerProviderViewEnvironment, DOCKER_PROVIDER_VIEW_TMUX, dockerProviderProbeArguments, dockerProviderSocketLabel } from './docker-employee-provider-view-native.js';
import { tmuxSourceCommands } from './tmux-source-command.js';
import { BOXED_MODEL_SOCKET, takesBoxedModelEndpoint } from './docker-employee-local-model.js';
import {DockerEmployeeProviderLaunch} from './docker-employee-provider-launch.js';
import { DockerViewerPane, type DockerViewerCommand } from './docker-viewer-pane.js';
import { ProviderLaunchPublication } from './provider-launch-publication.js';
import type { MuxMetadataPublicationStatus, MuxMetadataReconciliation, MuxMetadataIncidentSelector, MuxPublication } from './rust-front/mux-publication.js';
import type { MuxRegistry } from './rust-front/mux-registry.js';
import { terminalOwner, type TerminalOwner } from './rust-front/terminal-owner.js';
import type { MuxReconciliation } from './rust-front/terminals.js';
import type { MuxInputTicket } from './rust-front/terminal-attachments.js';
import {
  TmuxEffects,
  type Effected,
  type TreeProcess,
  type ViewerClient,
} from './rust-front/tmux-effects.js';
import {TerminalInputAttempt, TerminalPaneRefusedError} from './terminal-input-outcome.js';
import { cliConfigContent } from './cli-config-content.js';
/**
 * @fileoverview tmux session manager for persistent Claude sessions.
 *
 * This module provides the TmuxManager class which creates and manages
 * tmux sessions that wrap Claude CLI processes. tmux provides:
 *
 * - **Persistence**: Sessions survive server restarts and disconnects
 * - **Ghost recovery**: Orphaned sessions are discovered and reattached on startup
 * - **Resource tracking**: Memory, CPU, and child process stats per session
 * - **Reliable input**: `send-keys -l` sends literal text in a single command
 * - **Teammate support**: Immutable pane IDs enable targeting individual teammates
 *
 * tmux sessions are named `reverie-{sessionId}` and stored in ~/.reverie/mux-sessions.json.
 *
 * Key features:
 * - `send-keys 'text' Enter` sends literal text in a single command
 * - `list-sessions -F` provides structured queries
 * - `display-message -p '#{pane_pid}'` for reliable PID discovery
 * - Single server architecture
 *
 * @module tmux-manager
 */

import { randomBytes } from 'node:crypto';
import { pasteDeliveryEnabled, typeIntoOpencode } from './opencode-input.js';
import { pastesInsteadOfKeys, typeAndSubmit, writeGateActive, writeGateOpen, writeGateTypedUnsent, type TurnSignals } from './submit-settle.js';
import { EventEmitter } from 'node:events';
import { parseLivePane } from './signal-target.js';
import { workerLaunchCommand, WorkerViewerEndpoint, WorkerViewerEndpointCustodyError } from './worker-execution.js';
import { MuxMutationRefusedError } from './mux-interface.js';

import { existsSync } from 'node:fs';
import { homedir } from 'node:os';
import {
  dataPath,
  DEFAULT_TMUX_SOCKET,
  REVERIE_INSTANCE,
  SAFE_TMUX_SOCKET_PATTERN,
  resolveTmuxSocketName,
} from './config/instance.js';
import {
  getErrorMessage,
  DEFAULT_NICE_CONFIG,
  type PaneInfo,
  type ClaudeMode,
  type SessionMode,
  type OpenCodeConfig,
  type CodexConfig,
  type EffortLevel,
  type GeminiConfig,
  type AntigravityConfig,
  type PiConfig,
  type GrokConfig,
  type DeepSeekConfig,
  type OmpConfig,
  type SessionRemote,
  type SessionDocker,
  type DockerCommandMode,
  type PaneExit,
  type StatusLineExporter,
} from './types.js';
import { getCli } from './config/cli-registry/registry.js';
import { renderClaudeLaunch } from './utils/claude-launch.js';
import { missingCliMessage } from './utils/cli-resolver.js';
import {
  buildSpawnCommandFromRegistry,
  configSetenvValues,
  legacyConfigForMode,
} from './session-cli-registry-bridge.js';
import type { CliEntry, NewlineSequence } from './config/cli-registry/types.js';
import {
  resolveStatusLineCliCommand,
  readPlanUsageTelemetryEnabled,
  findEffectiveUserStatusLineCommand,
} from './hooks-config.js';
import {
  buildSshConnectionArgs,
  defaultRemoteCommandForMode,
  remoteLoginShellCommand,
  remoteSshTarget,
} from './remote-hosts.js';
import {
  buildDockerBaseArgs,
  buildDockerCreateArgs,
  buildDockerMemoryCheck,
  containerApiUrl,
  CONTAINER_HOME,
  defaultDockerCommandForMode,
  hostGatewayAlias,
  resolveDockerClaudeArtifacts,
  resolveDockerCredentialArtifacts,
  resolveDockerDaemonMountSource,
  type DockerCreateContext,
  type DockerMount,
  type DockerSeedCopy,
} from './docker-hosts.js';
import {
  wrapWithNice,
  SAFE_PATH_PATTERN,
  resolveLocalShell,
  loginShellArgs,
} from './utils/index.js';
import type {
  TerminalMultiplexer,
  MuxInputOptions,
  MuxSession,
  CreateSessionOptions,
  RespawnPaneOptions,
  PaneCaptureOptions,
} from './mux-interface.js';

// ============================================================================
// Timing Constants
// ============================================================================

import { ensureDeepSeekStatusShim } from './deepseek-status-shim.js';

import { DEFAULT_TMUX_HISTORY_LIMIT, DEFAULT_TERMINAL_BUFFER_MAX_BYTES } from './config/terminal-history.js';

/** Delay after tmux session creation — enough for detached tmux to be queryable */
const TMUX_CREATION_WAIT_MS = 100;

/** Max retries for getPanePid — tmux server cold-start (e.g. macOS) may need extra time */
const GET_PID_MAX_RETRIES = 5;
const GET_PID_RETRY_MS = 200;

/**
 * How often the pane-exit watcher re-reads every pane on the socket. The
 * watcher owns this cadence: it does NOT ride the process-statistics sampler, whose
 * lifetime a browser panel controls (see {@link TmuxManager.startPaneExitWatcher}).
 * Matched to the statistics cadence because both cost one batched tmux read.
 * ⚠ It does NOT bound a read: EXEC_TIMEOUT_MS is 5000 ms, so a slow read can
 * outlive two ticks, so the native tracker admits just one outstanding read.
 */
const DEFAULT_PANE_EXIT_INTERVAL_MS = 2000;

/** Claude Code native macOS recommendation for avoiding low nofile startup failures. */
export const CLAUDE_CODE_NOFILE_LIMIT = 2147483646;

/** Copy launch DATA before awaits while retaining the actual private owners/callbacks. */
function captureLaunchOptions<T extends CreateSessionOptions | RespawnPaneOptions>(options: T): T {
  const data = { ...options };
  const continuations = new Map<string, unknown>();
  for (const key of [
    'providerLaunch',
    'providerSubject',
    'onProviderDispatch',
    'onViewerDispatch',
    'admitted',
    'stillCurrent',
    'workerResourceLaunch',
    'dockerContinuationLaunch',
    'dockerContinuationView',
  ]) {
    continuations.set(key, Reflect.get(data, key));
    Reflect.deleteProperty(data, key);
  }
  const captured = structuredClone(data);
  for (const [key, value] of continuations) Reflect.set(captured, key, value);
  return captured;
}

function notifyMuxDispatch(options: CreateSessionOptions | RespawnPaneOptions, provider: boolean): void {
  if (provider) options.onProviderDispatch?.();
  else options.onViewerDispatch?.();
}

function isRemoteViewerLaunch(options: CreateSessionOptions | RespawnPaneOptions): boolean {
  if (options.remote && options.docker) throw new Error('A launch cannot select both remote and container execution');
  return options.remote?.owned === false;
}

interface PaneMutation {
  readonly registration: MuxSession | undefined;
  current(): boolean;
  publishCreated(subject: MuxSession): void;
  publishRespawned(subject: MuxSession, pid: number): void;
  release(): void;
}

/** Dedicated tmux socket for new Reverie-owned sessions (instance-scoped:
 *  `reverie` for prod, `reverie-beta` on the beta branch). */
const DEFAULT_REVERIE_TMUX_SOCKET = DEFAULT_TMUX_SOCKET;

/**
 * 构建 pane 启动前的 nofile 修复命令。
 *
 * macOS launchd/tmux 组合有时会让 pane 继承 256 的 soft nofile；
 * 新版 Claude Code 会在这种环境下直接退出。这里避免使用 $变量
 * 或命令替换，因为 fullCmd 目前经由双引号 bash -c 传递，外层
 * shell 会提前展开它们。
 */
export function buildNofileLimitCommand(targetLimit = CLAUDE_CODE_NOFILE_LIMIT): string {
  const safeLimit = Number.isSafeInteger(targetLimit) && targetLimit > 0 ? targetLimit : CLAUDE_CODE_NOFILE_LIMIT;
  return `ulimit -Sn ${safeLimit} 2>/dev/null || ulimit -n ${safeLimit} 2>/dev/null || true`;
}

/**
 * Pick the active pane id from `tmux list-panes -F '#{pane_id}:#{pane_active}'`
 * output (lines like `%0:1`). Returns the pane id whose active flag is 1.
 */
export function resolveActivePaneTarget(output: string): string | null {
  for (const line of output.split('\n')) {
    const sep = line.indexOf(':');
    if (sep === -1) continue;
    const paneId = line.slice(0, sep).trim();
    const active = line.slice(sep + 1).trim();
    if (paneId && active === '1') return paneId;
  }
  return null;
}

/** Characters unsafe in paths — shell metacharacters, quotes, and control chars */
const UNSAFE_PATH_CHARS = /[;&|$`(){}<>'"\n\r]/;

/**
 * Validates that a session name contains only safe characters.
 * Prevents command injection via malformed session IDs.
 */
function isValidMuxName(name: string): boolean {
  return typeof name === 'string' && nativeOffice().officeValidLocalMuxName(name);
}

/**
 * Validates that a path contains only safe characters.
 * Prevents command injection via malformed paths.
 */
function isValidPath(path: string): boolean {
  if (UNSAFE_PATH_CHARS.test(path)) {
    return false;
  }
  if (path.includes('..')) {
    return false;
  }
  return SAFE_PATH_PATTERN.test(path);
}

// ===========================================================================
// Single-socket architecture: ALL Reverie sessions live on one dedicated tmux
// socket (`tmux -L reverie`), isolated from the user's default tmux server.
// The socket name is a process-wide constant (env-overridable for test/multi-
// instance isolation) — it is never stored per-session, so it cannot drift.
// ===========================================================================

/**
 * Resolve the process-wide Reverie tmux socket name. Always returns a valid
 * name: `REVERIE_TMUX_SOCKET` env override if safe, else the built-in default.
 */
function resolveConfiguredTmuxSocket(): string {
  const raw = process.env.REVERIE_TMUX_SOCKET ?? DEFAULT_REVERIE_TMUX_SOCKET;
  if (!SAFE_TMUX_SOCKET_PATTERN.test(raw)) {
    console.warn(`[TmuxManager] Ignoring invalid REVERIE_TMUX_SOCKET: ${JSON.stringify(raw)}`);
  }
  return resolveTmuxSocketName();
}

/**
 * Build Claude CLI permission flags for the tmux command string.
 * Validates allowedTools to prevent command injection.
 */
function buildClaudePermissionFlags(claudeMode?: ClaudeMode, allowedTools?: string): string {
  const mode = claudeMode || 'dangerously-skip-permissions';
  switch (mode) {
    case 'dangerously-skip-permissions':
      return ' --dangerously-skip-permissions';
    case 'auto':
      return ' --permission-mode auto';
    case 'allowedTools':
      if (allowedTools) {
        // Sanitize: allow tool names with patterns like Bash(git:*), space/comma-separated
        // Block shell metacharacters: ; & | $ ` \ { } < > ' " newlines
        const hasDangerousChars = /[;&|$`\\{}<>'"[\]\n\r]/.test(allowedTools);
        if (!hasDangerousChars) {
          return ` --allowedTools "${allowedTools}"`;
        }
      }
      // Fall back to normal mode if tools are invalid or missing
      return '';
    case 'normal':
      return '';
  }
}

/**
 * Build the codex CLI command.
 *
 * Kept as a named wrapper purely because callers (and `test/tmux-manager.test.ts`) reach for
 * it directly; the command itself is registry data now, like every other CLI's. The `??`
 * fallback covers a registry in which codex has been disabled or removed — this function
 * promises a string, so it degrades to the bare binary rather than throwing.
 */
export function buildCodexCommand(config?: CodexConfig): string {
  const entry = getCli('codex');
  if (!entry) return 'codex';
  return buildSpawnCommandFromRegistry(entry, { mode: 'codex', sessionId: '', codexConfig: config }) ?? 'codex';
}

export function buildSpawnCommand(options: {
  boxedWorkerHooks?:boolean;
  codexTrustWorkspace?: string;
  codexHookTrust?: string;
  mode: SessionMode;
  sessionId: string;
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
  resumeSessionId?: string;
  claudeResumeCandidates?: readonly string[];
  freshClaudeConversation?: string;
  effort?: EffortLevel;
  /** Claude advisor model, merged into the launch's one `--settings` JSON (see buildAdvisorSettings). */
  advisorModel?: string;
  /** Resolved by resolveStatusLineCliCommand (hooks-config.ts) — undefined skips the exporter. Claude only. */
  statusLineCommand?: string;
  /** Name pinned on claude as `--name` (version-gated, sanitized; local spawns only). Only a user-chosen name: see `Session.cliPinnedName`. */
  sessionName?: string;
  /**
   * Claude CLI version for the `--name` gate. Omitted = probe the local CLI
   * (getClaudeCliVersion; null under vitest). Tests inject a value here; the
   * docker/remote paths never see this builder's output, which is what keeps the
   * gate measuring the RIGHT binary, the local one.
   */
  claudeCliVersion?: string | null;
}): string {
  // Every CLI's command shape is registry DATA, rendered by the argv engine — see
  // config/cli-registry/argv.ts for why config can never contain shell text. A `shell`-kind
  // entry (or an unregistered mode) renders `undefined` and falls through to the local
  // login-shell resolution below, which cannot be templated because it varies per user.
  const entry = getCli(options.mode);
  if (entry) {
    const rendered = buildSpawnCommandFromRegistry(entry, options);
    if (rendered !== undefined) return rendered;
  }
  // #208: Resolve the login shell explicitly because $SHELL may be unset
  // in a container or service.
  // #209: launch it as a LOGIN shell, which is what tmux itself does for a pane
  // with no `default-command`, so a Reverie shell tab matches a hand-started tmux
  // one. That is what picks up /etc/profile and /etc/profile.d/* — a systemd
  // --user service never sourced them, so its PATH is what every pane inherited.
  // The flags come from loginShellArgs() rather than being hardcoded: they are
  // appended to a path that ultimately comes from the passwd entry, and a shell
  // that rejects an unknown flag exits on the spot, which is #208 all over again.
  const shell = resolveLocalShell();
  return `${shellescape(shell)}${loginShellArgs(shell)}`;
}

/**
 * Dedicated socket for Reverie-launched REMOTE tmux servers, distinct from the
 * canonical local `-L reverie` socket. A remote host that runs its OWN Reverie
 * would otherwise share the `-L reverie` socket AND the `reverie-<hex>` discovery
 * name, so its `reconcileSessions()` would ADOPT our session (attach a PTY,
 * resize, respawn-pane it locally) — the cross-machine form of the "2nd instance
 * attaches live sessions" hazard. A private socket keeps our remote sessions off
 * that instance's radar entirely.
 */
const REMOTE_TMUX_SOCKET = 'reverie-remote';

/**
 * Deterministic, reattach-stable remote tmux session name for a Reverie session.
 *
 * Derived from the same stable field the LOCAL muxName uses (the first 8 chars of
 * the sessionId), so reconnecting (which re-issues the exact same
 * `ssh … new-session -A`) lands back in the SAME remote session. Must NOT be
 * random/time-based — it has to be stable across reconnects.
 *
 * The `reverie-ssh-` prefix is deliberately chosen to FAIL a remote Reverie's
 * `SAFE_MUX_NAME_PATTERN` (`^reverie-[a-f0-9-]+$`) — the `s`/`h` letters mean a
 * remote instance's discovery never treats this as one of its own sessions (belt
 * to the dedicated-socket suspenders above).
 */
export function remoteTmuxSessionName(sessionId: string): string {
  return `reverie-ssh-${sessionId.slice(0, 8)}`;
}

/**
 * The remote tmux socket and session a remote Reverie session's pane is attached
 * to, matching the command that attached it: an owned session is the one
 * `buildRemoteLaunchCommand` created on the private socket, a non-owned one is the
 * discovered session `buildRemoteAttachCommand` joined on `-L reverie`.
 */
export function remoteTmuxLocation(remote: SessionRemote, sessionId: string): { socket: string; sessionName: string } {
  if (remote.owned === false) {
    return { socket: 'reverie', sessionName: remote.remoteSessionName || remoteTmuxSessionName(sessionId) };
  }
  return { socket: REMOTE_TMUX_SOCKET, sessionName: remoteTmuxSessionName(sessionId) };
}

/**
 * COD-104 — build the SSH command that launches (or reattaches) a remote
 * session INSIDE a tmux server on the remote host, so the remote agent survives
 * an SSH drop.
 *
 * Emits:
 *   ssh -o BatchMode=yes -t [<COD-107 connection opts>] user@host \
 *     'tmux -L reverie-remote new-session -A -s reverie-ssh-<id> -c <path> "cd <path> && exec <cli>" \
 *        \; set -t reverie-ssh-<id> status off \; set -t reverie-ssh-<id> mouse off \
 *        \; set -t reverie-ssh-<id> prefix C-q \; set -s escape-time 0'
 *
 * COD-107 — the connection options (`-p`, `-i`, `-J`, SOCKS `-o ProxyCommand`,
 * arbitrary `-o`) come from the shared `buildSshConnectionArgs(remote)`, so the
 * prereq tmux probe and this launch connect with identical options.
 *
 * - `new-session -A -s reverie-ssh-<id>` = attach-if-exists-else-create
 *   (idempotent), so reconnect re-runs the same command and reattaches the
 *   still-running agent.
 * - `-L reverie-remote` = a DEDICATED socket, NOT the canonical `-L reverie` a
 *   remote Reverie would use, so our session never collides with / gets adopted by
 *   an instance running on the remote host.
 * - The `set` options are scoped per-session (`set -t <name>` / server-level
 *   `set -s`), never `-g`, so they never mutate other sessions' prefix/mouse.
 * - The whole tmux invocation is a SINGLE ssh argument (the remote login shell
 *   runs it), so it is shell-quoted as one unit; the `cd && exec` command is in
 *   turn a single tmux argument (tmux runs it via `/bin/sh -c`), so the path is
 *   shell-quoted inside it too. This keeps escaping correct through every layer
 *   even when the remote path contains spaces.
 */
export function buildRemoteLaunchCommand(options: {
  mode: SessionMode;
  remote: SessionRemote;
  sessionId: string;
  claudeMode?: ClaudeMode;
  allowedTools?: string;
  /** OMP only — resume/continue overrides for the remote omp relaunch (dead-pane respawn). */
  ompConfig?: OmpConfig;
  resumeSessionId?: string;
  claudeResumeCandidates?: readonly string[];
}): string {
  const { mode, remote, sessionId, claudeMode, allowedTools, ompConfig, resumeSessionId, claudeResumeCandidates } = options;
  // §6.3: honor the session's EFFECTIVE claude permission mode on remote instead of
  // hardcoding --dangerously-skip-permissions, so a non-granted multi-user user's
  // downgraded 'auto' actually reaches the remote agent (the default command otherwise
  // ignored claudeMode). A per-host `commands.claude` override stays authoritative
  // (admin's explicit choice). Wrapped in `$SHELL -i -l -c` for the same reason as
  // `defaultRemoteCommandForMode`: `claude` lives under a per-user PATH entry that
  // only an interactive login shell resolves (see that function's comment).
  const override = remote.commands?.[mode];
  let modeCommand: string;
  if (override) {
    modeCommand = override;
  } else if (mode === 'claude') {
    // Select from metadata on the remote host, after its existing login shell
    // resolves the selected account. A provider exit is never a create fallback.
    const permFlags = buildClaudePermissionFlags(claudeMode, allowedTools);
    const cmd = `claude${permFlags}`;
    // Defense in depth, mirroring claudeDockerPaneCommand's own belt-and-braces check:
    // sessionId is server-minted and always safe in practice, but this command is built
    // as a single shellescaped string and then executed as shell code on the remote
    // host, so an unsafe value here is validated rather than trusted.
    if (!RESUME_ID_SAFE.test(sessionId)) {
      modeCommand = remoteLoginShellCommand(cmd);
    } else {
      const rid = resumeSessionId && RESUME_ID_SAFE.test(resumeSessionId) ? resumeSessionId : undefined;
      const ids = [...(claudeResumeCandidates ?? []), rid, sessionId].filter((id): id is string => !!id && RESUME_ID_SAFE.test(id));
      modeCommand = remoteLoginShellCommand(renderClaudeLaunch(
        ids.map((id) => ({ id, command: `${cmd} --resume ${id}` })),
        `${cmd} --session-id ${sessionId}`
      ));
    }
  } else if (mode === 'omp') {
    // Remote OMP respawn must RESUME the same conversation instead of
    // relaunching fresh (found live 2026-08-29: remote ctrl-c/ctrl-d relaunched
    // a brand-new omp session). The pinned id, when known, is passed as an
    // explicit --resume; otherwise fall back to omp's own "most recent"
    // --continue so a dead-pane respawn still lands back in the conversation.
    // Rendered through the CLI registry (buildSpawnCommandFromRegistry), the
    // SAME mode-agnostic path local/docker spawns use — not appendResumeFlag(),
    // which would hand the id to the login shell as $0 after the quoted `-c
    // 'omp'`, and not a raw buildOmpCommand() call, which the registry refactor
    // (#347) deleted. Gives every registry CLI with a resume form this
    // behaviour for free, and the flags can't drift from the local builder.
    const ompEntry = getCli('omp');
    const ompCmd = ompEntry
      ? (buildSpawnCommandFromRegistry(ompEntry, {
          mode: 'omp',
          sessionId,
          ompConfig: {
            ...ompConfig,
            resumeSessionId: resumeSessionId || ompConfig?.resumeSessionId,
          },
        }) ?? 'omp')
      : 'omp';
    modeCommand = remoteLoginShellCommand(ompCmd);
  } else {
    modeCommand = defaultRemoteCommandForMode(mode);
  }
  const remoteName = remoteTmuxSessionName(sessionId);

  // Innermost: the command tmux runs in the new pane. Run via `/bin/sh -c` by
  // tmux, so the path needs shell-quoting here. `exec` replaces the shell with
  // the CLI so the pane PID is the agent itself.
  const paneCommand = `cd ${shellescape(remote.remotePath)} && ${modeCommand}`;

  // The tmux command line, with `\;` separating commands so the config `set`s
  // apply on the SAME connection (and are idempotent on reattach). Options are
  // scoped per-session (`set -t <name>` / server `set -s`), NEVER `-g`, so a
  // shared remote tmux server's other sessions keep their own prefix/mouse.
  const tmuxInvocation = [
    `tmux -L ${REMOTE_TMUX_SOCKET} new-session -A -s ${remoteName} -c ${shellescape(remote.remotePath)} ${shellescape(paneCommand)}`,
    `set -t ${remoteName} status off`,
    `set -t ${remoteName} mouse off`,
    `set -t ${remoteName} prefix C-q`,
    'set -s escape-time 0',
    // COD-106 — shared/collaborative sessions: tmux defaults to sizing a window
    // to the SMALLEST attached client, so two Reveries at different viewports
    // would fight (clamp to the smaller). `window-size latest` sizes to the
    // most-recently-active client instead, so concurrent clients coexist.
    // Per-session scoped (`set -t <name>`, matching #145's hardening) so a shared
    // remote tmux server's other sessions keep their own sizing behavior.
    `set -t ${remoteName} window-size latest`,
    // #210: keep a CRASHED pane so the failure is still on screen. Without this,
    // tmux destroys the pane -> window -> session (and, being the only session,
    // the whole remote server) the instant the pane command exits, which tears the
    // local `ssh -t` attach down with it; reconnect's `-A` then builds a fresh
    // session and the cycle can repeat as a flap loop with no evidence surviving.
    // That is how the exit-127 PATH bug fixed above stayed invisible.
    //
    // `failed`, NOT `on`: `on` keeps the pane on a CLEAN exit too, so typing
    // `exit` in a remote shell leaves a dead pane behind, the session outlives it,
    // and the next launch's `-A` reattaches to that corpse ("Pane is dead (status
    // 0)") instead of starting a shell — verified against a real tmux. `failed`
    // keeps the pane only on a non-zero exit, which is exactly the diagnostic case.
    //
    // LAST in the chain on purpose: tmux aborts the remaining commands of a `\;`
    // sequence once one errors (also verified), and `failed` needs tmux >= 3.2 on
    // the REMOTE host. Trailing, a rejection costs only this option; leading, it
    // would silently drop status/mouse/prefix/escape-time/window-size with it.
    `set -t ${remoteName} remain-on-exit failed`,
  ].join(' \\; ');

  // ssh runs its trailing args through the remote login shell, so the entire
  // tmux invocation is passed as one shell-quoted argument.
  //
  // COD-107 — connection options (port, identity, SOCKS ProxyCommand, jump host,
  // arbitrary -o) come from the shared `buildSshConnectionArgs` so the launch and
  // the tmux-prereq probe connect IDENTICALLY. `-t` is inserted right after
  // `ssh -o BatchMode=yes` (preserving the historical token order), then the rest
  // of the connection args, then the target and the quoted tmux invocation.
  const [ssh, batchMode, ...connectionArgs] = buildSshConnectionArgs(remote);
  const sshParts = [ssh, batchMode, '-t', ...connectionArgs, remoteSshTarget(remote), shellescape(tmuxInvocation)];
  return sshParts.join(' ');
}

// ========== Docker cases (COD-Docker) ==========
//
// The docker analog of the remote-SSH launch above. Instead of a local tmux pane
// running `ssh -t host 'tmux new-session …'`, it runs `docker exec -it <container>
// sh -lc 'tmux new-session …'` into a DURABLE in-container tmux server. The
// container is per-CASE, so many sessions `docker exec` into the same one. See
// docs/docker-cases-plan.md.

/**
 * DEDICATED in-container tmux socket. A Reverie running INSIDE the container uses
 * `-L reverie`; ours is `-L reverie-docker` with a `reverie-dkr-*` session name
 * that deliberately FAILS SAFE_MUX_NAME_PATTERN, so an in-container Reverie never
 * adopts/resizes/respawns our session (same defence as the remote socket).
 */
const DOCKER_TMUX_SOCKET = 'reverie-docker';
/**
 * Deterministic, reattach-stable in-container tmux session name. Derived from the
 * same stable field the local muxName uses (first 8 chars of the sessionId), so a
 * reconnect re-issues the exact same `new-session -A` and lands back in the SAME
 * in-container session. The `dkr` letters make it fail SAFE_MUX_NAME_PATTERN.
 */
export function dockerTmuxSessionName(sessionId: string): string {
  return `reverie-dkr-${sessionId.slice(0, 8)}`;
}

/** Resume ids are UUID-ish; reject anything with shell metacharacters (defensive). */
const RESUME_ID_SAFE = /^[A-Za-z0-9._-]+$/;

/**
 * Append the CLI-specific resume flag to a pane command (codex/gemini/antigravity). Only fires
 * when the in-container tmux is RE-CREATED (`new-session -A` makes the flag inert
 * on a live reattach), i.e. exactly when the previous live agent was lost and we
 * want to resume the conversation from the bind-mounted transcript. Claude mode
 * uses claudeDockerPaneCommand instead.
 */
function appendResumeFlag(modeCommand: string, mode: SessionMode, resumeId: string): string {
  if (!RESUME_ID_SAFE.test(resumeId)) return modeCommand;
  // The append-only sibling of the full launch spec: this bolts a resume onto an ALREADY
  // built command, for the docker "the in-container tmux was re-created" path. An entry with
  // no `resumeAppend` has no resume form to append (shell, opencode — opencode's docker
  // resume rides its own config object instead).
  const append = getCli(mode)?.launch.resumeAppend;
  if (!append) return modeCommand;
  return append.style === 'flag'
    ? `${modeCommand} ${append.flag} ${resumeId}`
    : `${modeCommand} ${append.token} ${resumeId}`;
}

/** Same metadata selector as local/worker/remote, executed inside the container.
 * The argv includes the original configured command/flags; no transcript is read
 * from the website and no nonzero provider exit retries under a new identity.
 */
export function claudeDockerPaneCommand(modeCommand: string, sessionId: string, resumeId?: string, candidates?: readonly string[], customShell = false): string {
  if (!RESUME_ID_SAFE.test(sessionId)) return modeCommand;
  const cmd = modeCommand.replace(/^exec\s+/, '');
  const ids = [...(candidates ?? []), resumeId, sessionId].filter((id): id is string => !!id && RESUME_ID_SAFE.test(id));
  // Owner-selected Docker commands already permit shell syntax. Preserve each
  // selected leg's existing shell semantics, without adding an exit fallback.
  const leg = (args: string): string => customShell ? `/bin/sh -c ${shellescape(`${cmd} ${args}`)}` : `${cmd} ${args}`;
  return renderClaudeLaunch(ids.map((id) => ({ id, command: leg(`--resume ${id}`) })), leg(`--session-id ${sessionId}`));
}

/** Fully-resolved inputs for buildDockerLaunchCommand (pure). */
export interface DockerLaunchOptions {
  mode: SessionMode;
  docker: SessionDocker;
  sessionId: string;
  resumeSessionId?: string;
  claudeResumeCandidates?: readonly string[];
  createContext: DockerCreateContext;
  /** exec-time inline env (non-secret): TERM, COLORTERM, REVERIE_SESSION_ID, REVERIE_MUX */
  execEnv: Record<string, string>;
  /** exec-time NAME-ONLY env forwarded from Reverie's process env (codex/gemini keys) */
  execEnvNames: string[];
  /**
   * Files to copy from read-only seed mounts into the container's writable HOME once
   * before launch (guarded so reconnects never clobber). Isolates Claude state: the
   * merged `~/.claude.json`, plus `~/.claude/.credentials.json` + `settings.json`,
   * are writable copies (not host mounts), so the container never re-auths and never
   * writes its runtime state back into the host `~/.claude`.
   */
  seedCopies?: DockerSeedCopy[];
  canonicalCommand?: string;
  continuationLaunch?: DockerEmployeeProviderLaunch;
  continuationView?: DockerEmployeeProviderView;
  /** Private Manager issuance metadata; never supplied by HTTP or saved JSON. */
  captureExecution?: (command: DockerViewerCommand) => void;
}

/** One boxed renderer for the actual dispatcher and its recording test port. */
function boxedMuxCommand(options: CreateSessionOptions | RespawnPaneOptions,
  captureExecution: (command: DockerViewerCommand) => void, statusLineCommand?: string): string {
  const docker = options.docker;
  if (!docker?.continuation) throw Error('Original boxed placement required');
  const launch = options.dockerContinuationLaunch;
  const freshClaudeConversation = launch && DockerEmployeeProviderLaunch.prototype.freshConversationForCommand.call(
    launch, options.sessionId, docker,
  );
  const command = wrapWithNice(buildSpawnCommand({ ...options, boxedWorkerHooks: true,
    sessionName: options.cliName, statusLineCommand, freshClaudeConversation }), options.niceConfig ?? DEFAULT_NICE_CONFIG);
  return buildDockerLaunchCommand({
    ...resolveDockerLaunchOptions(options.mode, docker, options.sessionId, options.resumeSessionId, options.claudeResumeCandidates),
    canonicalCommand: buildNofileLimitCommand() + ' && ' + command,
    continuationLaunch: options.dockerContinuationLaunch, continuationView: options.dockerContinuationView,
    execEnvNames: [...new Set([...(getCli(options.mode)?.env.dockerExecEnvNames ?? []), ...Object.keys(options.envOverrides ?? {})])],
    captureExecution,
  });
}

/**
 * Build the ONE `bash -c` launch string for a docker session: image-check ->
 * ensure (inspect-or-create) -> start -> `exec docker exec -it` into the durable
 * in-container tmux (resume-aware). PURE and unit-testable. The escaping survives
 * four layers: shell-escaped outer `bash -c` argument -> the joined
 * command -> `docker exec … sh -lc '<tmux>'` -> tmux `'<paneCommand>'`.
 */
export function buildDockerLaunchCommand(opts: DockerLaunchOptions): string {
  for (const key of [...opts.execEnvNames, ...Object.keys(opts.execEnv)]) {
    if (typeof key !== 'string' || !/^[A-Za-z_][A-Za-z0-9_]*$/.test(key))
      throw Error('Invalid Docker environment name');
  }
  if(opts.docker.continuation)return buildDockerEmployeeContinuationCommand(opts);
  const { mode, docker, sessionId, resumeSessionId, createContext, execEnv, execEnvNames, seedCopies } = opts;
  const base = buildDockerBaseArgs(docker).join(' ');
  // ADOPTED container (docker.owned === false): the user built it and runs it, so
  // this chain may only LOOK and then exec. No image check (the image is theirs),
  // no create, and above all no `start` — starting a container we do not own is
  // exactly the lifecycle mutation adoption promises never to perform. A missing
  // or stopped container fails closed with an actionable message instead.
  const adopted = docker.owned === false;
  // Built lazily: an adopted case has no meaningful create-config, so computing
  // create args for it would demand a context the adopt path never assembles.
  const createArgs = adopted ? '' : buildDockerCreateArgs(createContext).join(' ');
  const name = shellescape(docker.containerName);
  const workdir = shellescape(docker.containerWorkdir);
  const image = shellescape(docker.image);
  const dkrName = dockerTmuxSessionName(sessionId);
  const sid = sessionId.slice(0, 8);

  let modeCommand =
    docker.commands?.[mode as DockerCommandMode] || defaultDockerCommandForMode(mode, !!docker.runsAsRoot);
  if (mode === 'claude') {
    modeCommand = claudeDockerPaneCommand(modeCommand, sessionId, resumeSessionId, opts.claudeResumeCandidates, !!docker.commands?.claude);
  } else if (resumeSessionId) {
    modeCommand = appendResumeFlag(modeCommand, mode, resumeSessionId);
  }
  // Run by tmux via /bin/sh -c, so the path is shell-quoted here. `exec` makes the
  // pane PID the agent itself.
  const paneCommand = `cd ${workdir} && ${modeCommand}`;

  // `setenv -g` primes the session id so reattaches / newly-created panes inherit
  // it. `new-session -A` = attach-or-create (idempotent + resume-aware). Options
  // are scoped per-session (`set -t`) or server (`set -s`), never `-g`, so a shared
  // in-container tmux server's other sessions keep their own prefix/mouse.
  const tmuxInvocation = [
    `tmux -L ${DOCKER_TMUX_SOCKET} setenv -g REVERIE_SESSION_ID ${shellescape(sid)}`,
    'setenv -g REVERIE_MUX 1',
    `new-session -A -s ${dkrName} -c ${workdir} ${shellescape(paneCommand)}`,
    `set -t ${dkrName} status off`,
    `set -t ${dkrName} mouse off`,
    `set -t ${dkrName} prefix C-q`,
    'set -s escape-time 0',
  ].join(' \\; ');

  const execEnvFlags: string[] = [];
  for (const [k, v] of Object.entries(execEnv)) execEnvFlags.push('--env', shellescape(`${k}=${v}`));
  // NAME-ONLY forwards: docker reads the VALUE from Reverie's own process env, so
  // the secret never appears in argv (no `ps` leak) and is not committed.
  for (const n of execEnvNames) execEnvFlags.push('--env', shellescape(n));
  for (const extra of docker.extraExecArgs ?? []) execEnvFlags.push(shellescape(extra));

  const imageMissingMsg = shellescape(
    `Reverie: base image ${docker.image} not present (it is normally auto-built on first use)`
  );
  const startFailMsg = shellescape(`Reverie: container ${docker.containerName} failed to start (docker daemon down?)`);

  const notFoundMsg = shellescape(
    `Reverie: container ${docker.containerName} not found. Adopted containers are never created by Reverie - start it yourself, then reopen this session.`
  );
  const notRunningMsg = shellescape(
    `Reverie: container ${docker.containerName} is not running. Reverie never starts a container it does not own - start it yourself, then reopen this session.`
  );

  const imageCheck = adopted
    ? ''
    : `${base} image inspect ${image} >/dev/null 2>&1 || { echo ${imageMissingMsg}; exit 1; }`;
  // create-if-missing (idempotent): reconnect / boot recovery re-runs this exact
  // chain. A daemon without swap accounting warns whenever --memory is present,
  // even when --memory-swap is omitted. In compatibility mode, retain the memory
  // cap and filter ONLY that exact warning; all other stdout/stderr and the real
  // create exit status are preserved so mount/config failures remain visible.
  // A session-unique file avoids shell variables and command substitution, both
  // of which would be expanded too early by the nested bash/tmux launch layers.
  const createOutputPath = shellescape(`/tmp/reverie-create-${sessionId}.log`);
  const filteredCreateOutput = `sed '/^WARNING: Your kernel does not support swap limit capabilities or the cgroup is not mounted\\. Memory limited without swap\\.$/d' ${createOutputPath}`;
  const removeCreateOutput = `rm -f ${createOutputPath}`;
  const createCommand = createContext.disableSwapLimit
    ? `{ if ${base} ${createArgs} >${createOutputPath} 2>&1; ` +
      `then ${filteredCreateOutput}; ${removeCreateOutput}; ` +
      `elif ${base} inspect ${name} >/dev/null 2>&1; then ${removeCreateOutput}; ` +
      `else ${filteredCreateOutput} >&2; ${removeCreateOutput}; false; fi; }`
    : `${base} ${createArgs}`;
  const ensure = adopted
    ? `${base} inspect ${name} >/dev/null 2>&1 || { echo ${notFoundMsg}; exit 1; }`
    : `${base} inspect ${name} >/dev/null 2>&1 || ${createCommand}`;
  // Inspecting an adopted container never starts it; the fixed pipeline only
  // accepts an already-running container.
  const start = adopted
    ? `${base} inspect -f ${shellescape('{{.State.Running}}')} ${name} 2>/dev/null | grep -qx true || { echo ${notRunningMsg}; exit 1; }`
    : `${base} start ${name} >/dev/null 2>&1 || { echo ${startFailMsg}; exit 1; }`;
  // Seed writable credential config from read-only host mounts ONCE per container
  // (guarded by [ -e ] so reconnects never clobber in-container config; `cp -a` for
  // whole-dir credential seeds). mkdir -p the parent so a file seed works even when
  // no sibling share-mount pre-created the dir. Paths are fixed CONTAINER_HOME
  // constants (no shell metachars), so the whole inner command is shell-quoted once.
  // An ADOPTED container gets NO seed copies: those read from create-time
  // read-only mounts that do not exist here, and writing host credentials into a
  // container the user owns is a mutation adoption does not permit. Its CLIs must
  // already be authenticated inside it.
  const seedSteps = (adopted ? [] : (seedCopies ?? [])).map((s) => {
    const cp = s.recursive ? 'cp -a' : 'cp';
    const parent = s.to.slice(0, s.to.lastIndexOf('/'));
    return `mkdir -p ${parent} 2>/dev/null; [ -e ${s.to} ] || ${cp} ${s.from} ${s.to} 2>/dev/null || true`;
  });
  const innerCmd = seedSteps.length ? `${seedSteps.join(' ; ')} ; ${tmuxInvocation}` : tmuxInvocation;
  const execCmd = `exec ${base} exec -it --workdir ${workdir} ${execEnvFlags.join(' ')} ${name} sh -lc ${shellescape(innerCmd)}`;

  const memoryCheck = buildDockerMemoryCheck(docker, createContext.disableSwapLimit);
  return [imageCheck, ensure, memoryCheck, start, execCmd].filter(Boolean).join(' ; ');
}

/** Environment selection is DATA only; the caller still needs the original
 * private view or one-attempt launch owner before creating any command. */
function replacementExecutionEnvironment(opts: DockerLaunchOptions) {
  const placement = opts.docker.continuation!, plan = placement.planReplacement;
  if (!plan) return { env: opts.execEnv, names: opts.execEnvNames, identityFile: '/home/agent/.reverie/docker-worker-identity' };
  const selector = { operationId: placement.operationId, provider: plan.provider, projectionDigest: plan.projectionDigest };
  const paths = dockerPlanGeneration({ ...selector, containerId: opts.docker.containerName });
  const env = Object.fromEntries(dockerPlanDestinationEnvironment(
    Object.entries(opts.execEnv).map(([key,value]) => key+'='+value), selector
  ).map(entry => { const at=entry.indexOf('='); return [entry.slice(0,at),entry.slice(at+1)]; }));
  const names = new Set(dockerPlanDestinationEnvironment(opts.execEnvNames.map(key => key+'='),selector)
    .map(entry => entry.slice(0,entry.indexOf('='))));
  // This value comes from the current Session's reserved managed hook epoch,
  // unlike source image account/identity environment removed above.
  if (opts.continuationLaunch && opts.execEnv.REVERIE_HOOK_GENERATION !== undefined)
    env.REVERIE_HOOK_GENERATION = opts.execEnv.REVERIE_HOOK_GENERATION;
  return { env, names: opts.execEnvNames.filter(key => names.has(key) || key === 'REVERIE_HOOK_GENERATION'), identityFile: paths.identityFile };
}
/** A provider that exits non-zero within this long of its launch keeps its pane. */
export const DOCKER_PROVIDER_LAUNCH_WINDOW_SECONDS = 120;
/** How long that dead pane, with the provider's last screen, is kept in the laptop. */
export const DOCKER_PROVIDER_EXIT_EVIDENCE_SECONDS = 900;
/**
 * tmux commands, run before the provider's session exists, that keep evidence
 * of a launch that dies at once. Without them the laptop's tmux server exits
 * with the provider and nothing it printed survives.
 *
 * Only a non-zero exit inside the launch window is kept, as a dead pane holding
 * the last screen and the exit status, and only for a bounded time; the session
 * is then closed exactly as it always was. A clean exit, and any exit after the
 * window, closes at once as before. The options are global because they must
 * be in force before the pane can die; this server hosts this one provider.
 */
export function dockerProviderExitEvidenceCommands(target: string): string[][] {
  if (!/^reverie-dkr-[0-9a-f-]{36}$/.test(target)) throw Error('Fixed boxed provider session required');
  const close = 'kill-session -t ' + target;
  const early = '#{e|<:#{e|-:#{pane_dead_time},#{session_created}},' + DOCKER_PROVIDER_LAUNCH_WINDOW_SECONDS + '}';
  const keep = "run-shell -d " + DOCKER_PROVIDER_EXIT_EVIDENCE_SECONDS + " -C '" + close + "'";
  return [
    ['set-option', '-g', 'remain-on-exit', 'failed'],
    ['set-hook', '-g', 'pane-died', 'if-shell -F "' + early + '" "' + keep + '" "' + close + '"'],
  ];
}
/** First provider is private one-attempt authority; normal restores only attach. */
function buildDockerEmployeeContinuationCommand(opts:DockerLaunchOptions):string {
 const {docker,sessionId}=opts,placement=docker.continuation!;
 if(!/^[a-f0-9]{64}$/.test(docker.containerName)||!/^sha256:[a-f0-9]{64}$/.test(docker.image)||
   !/^[0-9a-f-]{36}$/.test(sessionId)||docker.owned!==false)throw Error('Exact boxed Docker placement required');
 if(opts.continuationLaunch && opts.continuationView) throw Error('One original Docker transport owner required');
 if(!opts.continuationLaunch && !opts.continuationView) throw Error('Original boxed provider view required');
 if(opts.continuationView) DockerEmployeeProviderView.prototype.require.call(opts.continuationView,sessionId,docker);
 const selectedEnvironment=replacementExecutionEnvironment(opts);
 if(docker.engine!=='docker'||docker.context!==undefined||docker.daemonHost!=='unix:///run/reverie-engine/docker.sock')throw Error('Fixed boxed Docker command required');
 const rawBase=['/bin/docker','--host','unix:///run/reverie-engine/docker.sock'];
 const base=rawBase.map(shellescape).join(' '),name=shellescape(docker.containerName),target='reverie-dkr-'+sessionId;
 const runtimeNamespace=placement.planReplacement?.runtimeNamespace, socket=shellescape(dockerProviderSocketLabel(sessionId,runtimeNamespace));
 const env={...selectedEnvironment.env,LD_PRELOAD:'',LD_AUDIT:'',LD_LIBRARY_PATH:'',GCONV_PATH:'',LOCPATH:'',GLIBC_TUNABLES:'',OPENSSL_CONF:'',OPENSSL_MODULES:'',OPENSSL_ENGINES:'',LOCALE_ARCHIVE:'/opt/reverie-worker-tools/share/locale/locale-archive',LC_ALL:'C.UTF-8',TMUX:'',TMUX_TMPDIR:'/tmp',TERMINFO:'/opt/reverie-worker-tools/share/terminfo',TERMINFO_DIRS:'/opt/reverie-worker-tools/share/terminfo',REVERIE_SESSION_ID:sessionId,REVERIE_MUX:'1',REVERIE_DOCKER_OPERATION_ID:placement.operationId,
   REVERIE_WORKER_IDENTITY_FILE:selectedEnvironment.identityFile,REVERIE_CLI:'/opt/reverie-worker-client/bin/reverie',REVERIE_API_URL:placement.apiUrl};
 const flags=Object.entries(env).flatMap(([key,value])=>['--env',key+'='+value]);
 if (opts.continuationLaunch && getCli(opts.mode)?.capabilities.continuationBrief === 'managed-claude-brief') flags.push('--env', MANAGED_CLAUDE_BRIEF + '=1');
 // Office REVERIE_* state never enters a laptop, except the names this CLI's
 // own registry entry declares as its provider inputs.
 const declared=getCli(opts.mode)?.env.dockerExecEnvNames??[];
 flags.push(...selectedEnvironment.names.filter(key=>!Object.hasOwn(env,key)&&(!key.startsWith('REVERIE_')||key==='REVERIE_HOOK_GENERATION'||declared.includes(key))).flatMap(key=>['--env',key]));
 let inner:string;
 let innerArgs:string[];
 if(opts.continuationLaunch){
   if(!opts.canonicalCommand)throw Error('Canonical saved provider command required');
   const workspace = DockerEmployeeProviderLaunch.prototype.workspaceForCommand.call(opts.continuationLaunch, sessionId, docker);
   const nativeEnv = dockerProviderViewEnvironment().filter((_, i) => i % 2 === 1).map(value => { const n=value.indexOf('='); return value.slice(0,n)+'='+shellescape(value.slice(n+1)); }).join(' ');
   const cwdCheck = workspace ? nativeEnv + ' ' + ['/opt/reverie-worker-client/bin/node', '--input-type=commonjs', '-e', DOCKER_CODEX_WORKSPACE_PROGRAM, '--', 'verify', workspace.realPath, workspace.dev, workspace.ino].map(shellescape).join(' ') + ' && ' : '';
   // The legacy worker runtime served the mounted model socket on loopback;
   // a boxed laptop starts the same fixed image relay for a CLI whose registry
   // entry takes its model endpoint from the launch environment.
   const modelRelay = takesBoxedModelEndpoint(getCli(opts.mode))
     ? '{ [ -S ' + BOXED_MODEL_SOCKET + ' ] && REVERIE_MODEL_SOCKET=' + BOXED_MODEL_SOCKET + ' /bin/reverie-model-relay >/dev/null 2>&1 & } ; '
     : '';
   const source = tmuxSourceCommands([
    ...dockerProviderExitEvidenceCommands(target),
    ['new-session', '-d', '-s', target, '-c', docker.containerWorkdir, cwdCheck + modelRelay + opts.canonicalCommand],
    ['setenv', '-t', target, 'REVERIE_SESSION_ID', sessionId],
    ['setenv', '-t', target, 'REVERIE_DOCKER_OPERATION_ID', placement.operationId],
    ['set', '-t', target, 'status', 'off'],
   ]);
   inner='printf %s '+shellescape(source)+' | '+shellescape(DOCKER_PROVIDER_VIEW_TMUX)+' -u -L '+socket+' start-server '+shellescape(';')+' source-file - && exec '+shellescape(DOCKER_PROVIDER_VIEW_TMUX)+' -u -L '+socket+' attach-session -t '+shellescape(target);
   innerArgs=['sh','-lc','export PATH=/opt/reverie-worker-client/bin:"$PATH"; '+inner];
 }else {
   const descriptor=opts.continuationView!.descriptor;
   flags.push(...dockerProviderViewEnvironment(), '--env', 'ENV=', '--env', 'BASH_ENV=');
   innerArgs=[
     ...dockerProviderProbeArguments('attach',sessionId,placement.operationId,descriptor.hooks.kind,runtimeNamespace,descriptor.nativeProbe),
     descriptor.paneId,String(descriptor.panePid),descriptor.paneStartTicks,descriptor.hooks.kind==='generation'?descriptor.hooks.generation:'',
   ];
 }
 const expected=shellescape(docker.image+' true '+docker.containerName);
 const checked=base+' inspect -f '+shellescape('{{.Image}} {{.State.Running}} {{.Id}}')+' '+name+' | grep -Fx '+expected;
 const argv=[...rawBase,'exec','-it','--workdir',docker.containerWorkdir,...flags,docker.containerName,...innerArgs];
 const command = checked+' && exec '+argv.map(shellescape).join(' ');
 tmuxSourceCommands([['bash', '-c', command]]);
 opts.captureExecution?.(Object.freeze({argv:Object.freeze(argv),shellCommand:command}));
 opts.continuationLaunch?.claim(sessionId,docker);
 return command;
}

/**
 * Kill ONLY this session's in-container tmux session. The container is shared by
 * the case's other sessions, so this NEVER `docker stop`s it — stopping/removing
 * the container is an explicit teardown (buildDockerStopCommand) or case-delete
 * (buildDockerRemoveCommand). Fired best-effort on session kill.
 */
export function buildDockerKillCommand(options: { docker: SessionDocker; sessionId: string }): string {
  const { docker, sessionId } = options;
  const base = buildDockerBaseArgs(docker).join(' ');
  const dkrName = docker.continuation?'reverie-dkr-'+sessionId:dockerTmuxSessionName(sessionId);
  const socket = docker.continuation ? dockerProviderSocketLabel(sessionId, docker.continuation.planReplacement?.runtimeNamespace) : DOCKER_TMUX_SOCKET;
  return `${base} exec ${shellescape(docker.containerName)} tmux -L ${shellescape(socket)} kill-session -t ${shellescape(dkrName)}`;
}

/**
 * Guard for the two builders that mutate CONTAINER lifecycle. They are pure
 * string builders, so refusing here means an adopted container cannot even have
 * a stop/remove command constructed for it — there is no shape of caller bug
 * that turns into a `docker stop`/`rm` on something we do not own.
 */
function assertOwnedContainer(docker: SessionDocker, action: string): void {
  if (docker.owned === false) {
    throw new Error(
      `Refusing to ${action} adopted container "${docker.containerName}": Reverie does not own its lifecycle.`
    );
  }
}

/** Explicit container stop (frees RAM/CPU; conversation resumes on next launch via --resume). */
export function buildDockerStopCommand(docker: SessionDocker): string {
  assertOwnedContainer(docker, 'stop');
  return `${buildDockerBaseArgs(docker).join(' ')} stop -t 10 ${shellescape(docker.containerName)}`;
}

/** Explicit container removal (case-delete). Destroys in-image state; bind mounts survive. */
export function buildDockerRemoveCommand(docker: SessionDocker): string {
  assertOwnedContainer(docker, 'remove');
  return `${buildDockerBaseArgs(docker).join(' ')} rm -f ${shellescape(docker.containerName)}`;
}

/**
 * Resolve the environment-dependent bits of a docker launch (host uid, existing
 * credential mounts, derived api url, hook-secret mount, Desktop detection) into
 * the pure buildDockerLaunchCommand inputs while preparing a launch.
 */
export function resolveDockerLaunchOptions(
  mode: SessionMode,
  docker: SessionDocker,
  sessionId: string,
  resumeSessionId?: string,
  claudeResumeCandidates?: readonly string[]
): DockerLaunchOptions {
  const home = homedir();
  const isDesktop = process.platform === 'darwin'; // Docker Desktop translates uids + native host.docker.internal
  const uid = typeof process.getuid === 'function' ? process.getuid() : 1000;
  const userArgs: string[] =
    docker.engine === 'podman'
      ? ['--userns=keep-id:uid=2000,gid=2000', '--user', '2000:2000'] // shared Nix runtime identity
      : isDesktop
        ? [] // Desktop: run as the image's baked uid (a mac uid wouldn't own /home/agent)
        : ['--user', `${uid}:0`]; // Linux: host uid + GID 0 (OpenShift arbitrary-uid writable HOME)
  const gatewayAlias = hostGatewayAlias(docker.engine);

  const credentialMounts: DockerMount[] = [];
  const extraMounts: DockerMount[] = [];
  // Isolated credential state (Claude + codex/gemini/gcloud/opencode): each store
  // shares ONLY what a host feature / --resume needs (Claude projects/, codex
  // sessions/+history) and seeds everything else (tokens, settings, configs) as
  // writable copies, so the container is authed WITHOUT re-auth and WITHOUT writing
  // its runtime state back into the host dirs. Only when credentials are mounted.
  let seedCopies: DockerSeedCopy[] = [];
  if (docker.mountCredentials) {
    const claudeArtifacts = resolveDockerClaudeArtifacts(home, docker.containerName, docker.containerWorkdir);
    const credArtifacts = resolveDockerCredentialArtifacts(home);
    extraMounts.push(...claudeArtifacts.mounts, ...credArtifacts.mounts);
    seedCopies = [...claudeArtifacts.seedCopies, ...credArtifacts.seedCopies];
  }
  const envCreate: Record<string, string> = {
    HOME: CONTAINER_HOME,
    TERM: 'xterm-256color',
    COLORTERM: 'truecolor',
    // Force a UTF-8 locale (the base image defaults to POSIX/C). Without this, tmux
    // runs in non-UTF-8 mode and renders Claude's Unicode box-drawing (─│┌┐) as raw
    // VT100 ACS glyphs (`qqqq…`). `C.UTF-8` is built into glibc (no locale-gen).
    LANG: 'C.UTF-8',
    LC_ALL: 'C.UTF-8',
    // Give claude a temp dir it will own inside HOME. Its default `/tmp/claude-<uid>`
    // is refused when that path pre-exists root-owned — which happens when the
    // workspace bind-mount path traverses it (e.g. a workspace under /tmp/claude-<uid>).
    // A nonexistent HOME subpath is created+owned by the running uid, so this is robust
    // to any workspace location. Non-secret path, safe to be committed on export.
    CLAUDE_CODE_TMPDIR: `${CONTAINER_HOME}/.cache/reverie-claude-tmp`,
  };
  if (docker.hooksEnabled) {
    // Derive a container-reachable API url (scheme + port preserved; host swapped
    // for the engine gateway alias). Prod is HTTPS on 3000.
    envCreate.REVERIE_API_URL = containerApiUrl(process.env.REVERIE_API_URL, docker.engine);
    const hookSecretPath = dataPath('hook-secret');
    if (existsSync(hookSecretPath)) {
      const dst = `${CONTAINER_HOME}/.reverie/hook-secret`;
      extraMounts.push({ src: hookSecretPath, dst, readonly: true });
      envCreate.REVERIE_HOOK_SECRET_FILE = dst; // a path is non-secret; the bytes ride the bind mount
    }
  }

  const createContext: DockerCreateContext = {
    docker,
    sessionId,
    instance: REVERIE_INSTANCE,
    userArgs,
    credentialMounts: credentialMounts.map((mount) => ({
      ...mount,
      src: resolveDockerDaemonMountSource(mount.src, home, process.env.REVERIE_DOCKER_HOST_HOME),
    })),
    extraMounts: extraMounts.map((mount) => ({
      ...mount,
      src: resolveDockerDaemonMountSource(mount.src, home, process.env.REVERIE_DOCKER_HOST_HOME),
    })),
    envCreate,
    addHostGateway: !isDesktop,
    gatewayAlias,
    disableSwapLimit: process.env.REVERIE_DOCKER_DISABLE_SWAP_LIMIT === '1',
  };

  const execEnv: Record<string, string> = {
    TERM: 'xterm-256color',
    COLORTERM: 'truecolor',
    // UTF-8 at exec time too, so the tmux CLIENT this exec launches is UTF-8 and
    // renders box-drawing correctly even when reattaching to a container created
    // before this fix (client_utf8 is per-client, resolved from the exec's locale).
    LANG: 'C.UTF-8',
    LC_ALL: 'C.UTF-8',
    REVERIE_SESSION_ID: sessionId.slice(0, 8),
    REVERIE_MUX: '1',
  };
  // NAME-ONLY exec env forwarded from Reverie's process env (the docker client
  // inherits it), so API-key CLIs get their key without it appearing in argv.
  const execEnvNames = getCli(mode)?.env.dockerExecEnvNames ?? [];

  return { mode, docker, sessionId, resumeSessionId, claudeResumeCandidates, createContext, execEnv, execEnvNames, seedCopies };
}

/**
 * COD-105 — build the SSH command that ATTACHES to an EXISTING `reverie-*` tmux
 * session on the remote host (one this Reverie didn't create — discovered via
 * `listRemoteReverieSessions`). Sibling of `buildRemoteLaunchCommand`.
 *
 * Emits:
 *   ssh -o BatchMode=yes -t [<COD-107 connection opts>] user@host \
 *     'tmux -L reverie attach -t <session>'
 *
 * - `attach` (NOT `new-session -A`) so we only join an existing session; the
 *   remote session keeps running independent of us, which is exactly why the
 *   resulting Reverie session is NON-OWNED (see `SessionRemote.owned`): closing
 *   the local tab must detach, never `kill-session` the remote.
 * - The remote session name is shell-escaped so a value with metachars stays a
 *   single token inside the quoted tmux invocation.
 * - COD-107 — connection options (`-p`, `-i`, `-J`, SOCKS `-o ProxyCommand`,
 *   arbitrary `-o`) come from the shared `buildSshConnectionArgs`, so attach
 *   connects identically to launch / discovery / the prereq probe. `-t` sits
 *   right after `ssh -o BatchMode=yes` (a PTY is required for interactive tmux).
 */
export function buildRemoteAttachCommand(remote: SessionRemote, remoteSessionName: string): string {
  const tmuxInvocation = `tmux -L reverie attach -t ${shellescape(remoteSessionName)}`;
  const [ssh, batchMode, ...connectionArgs] = buildSshConnectionArgs(remote);
  const sshParts = [ssh, batchMode, '-t', ...connectionArgs, remoteSshTarget(remote), shellescape(tmuxInvocation)];
  return sshParts.join(' ');
}

/**
 * COD-105 — choose the right remote ssh command for a session's ownership:
 *   - NON-owned (`remote.owned === false`): ATTACH to a discovered remote tmux
 *     session by its EXISTING name (`remote.remoteSessionName`, falling back to
 *     this session's deterministic name). We only join — never create.
 *   - owned (default): LAUNCH/attach-or-create via `buildRemoteLaunchCommand`
 *     (COD-104), which we then own and may explicitly kill.
 */
function buildRemoteSessionCommand(options: {
  mode: SessionMode;
  remote: SessionRemote;
  sessionId: string;
  claudeMode?: ClaudeMode;
  allowedTools?: string;
  /** OMP only — resume/continue overrides for a remote omp relaunch. */
  ompConfig?: OmpConfig;
  resumeSessionId?: string;
  claudeResumeCandidates?: readonly string[];
}): string {
  const { remote, sessionId } = options;
  if (remote.owned === false) {
    const target = remote.remoteSessionName || remoteTmuxSessionName(sessionId);
    return buildRemoteAttachCommand(remote, target);
  }
  return buildRemoteLaunchCommand(options);
}

/**
 * Push one environment variable into a tmux session with `setenv`.
 *
 * ⚠️ `setenv` rather than the spawn command line is the whole point: a value set this way is
 * inherited by panes but never appears in `ps` output or tmux history, so an API key cannot
 * be read by every other process on the box. Nothing that carries a secret may move to the
 * command line.
 *
 * A failure is deliberately swallowed — a key the CLI does not need is not an error, and a
 * CLI that does need it will say so far more usefully than a spawn failure here would.
 */
function setTmuxEnvVar(effects: TmuxEffects, muxName: string, key: string, value: string): void {
  effects.setEnvironment(muxName, key, value);
}

/**
 * Forward this CLI's declared sensitive env vars from the SERVER's own environment into the
 * tmux session. Names come from `env.tmuxSetenvKeys`; values are never in config.
 *
 * Was three near-identical per-CLI functions whose only difference was the key list.
 */
function setCliSensitiveEnvVars(effects: TmuxEffects, muxName: string, keys: readonly string[], environment: Readonly<NodeJS.ProcessEnv>): void {
  for (const key of keys) {
    const val = environment[key];
    if (val) setTmuxEnvVar(effects, muxName, key, val);
  }
}

/**
 * Implementations of the named profiles a CLI may select via `env.setenvProfile` — the escape
 * hatch for setup that genuinely needs to RUN CODE rather than name a list of env keys.
 *
 * Keyed by PROFILE NAME, never by CLI id: a second launcher-style CLI adds an entry here and
 * names it from its registry entry, and nothing else in this file learns about it. The names
 * themselves are declared (and schema-validated at load) in `config/cli-registry/profiles.ts`.
 *
 * Returns the env vars to set; the caller does the actual `tmux setenv` calls.
 */
const SETENV_PROFILES: Record<
  string,
  (sessionId: string, entry: CliEntry, rawConfig?: Record<string, unknown>) => Record<string, string>
> = {
  /**
   * DeepSeek's Herdr-compatible status bridge.
   *
   * Pointing `HERDR_BIN_PATH` at our own generated shim is what upgrades this mode from
   * output-stabilization guessing to DEFINITIVE idle/working/blocked events (see
   * deepseek-status-shim.ts). The pane id IS the Reverie session id, which is how the shim
   * attributes a report without trusting anything the agent could influence.
   *
   * Needs a profile rather than key names because it writes an executable to disk and then
   * exports that file's path — neither a name list nor a config value could express it.
   */
  'deepseek-status-bridge': (sessionId, entry, rawConfig) => {
    // Opt-OUT, not opt-in: an absent flag means the bridge is armed, so a caller who says
    // nothing gets the better signals. Only an explicit `false` disarms it, which is exactly
    // what `hooksAvailableForMode()` reads to decide whether `stop` can ever fire.
    const field = entry.launch.legacyConfigAliases?.statusReporting ?? 'statusReporting';
    if (rawConfig?.[field] === false) return {};
    const shim = ensureDeepSeekStatusShim();
    if (!shim) return {};
    const vars: Record<string, string> = { HERDR_ENV: '1', HERDR_BIN_PATH: shim, HERDR_PANE_ID: sessionId };
    return vars;
  },
};

/**
 * Set a CLI's JSON config-content env var on a tmux session via setenv.
 *
 * The var NAME comes from `env.configContentVar` rather than being hardcoded, so this is not
 * an opencode special case — but opencode is its only user today. `setenv` (rather than the
 * command line) is what keeps user-supplied JSON away from shell metacharacter parsing.
 */
function setCliConfigContent(effects: TmuxEffects, muxName: string, varName: string, config?: OpenCodeConfig): void {
  if (!config) return;

  let jsonContent: string | undefined;

  if (config.autoAllowTools) {
    const permConfig: Record<string, unknown> = { permission: { '*': 'allow' } };
    if (config.configContent) {
      try {
        const existing = JSON.parse(config.configContent) as Record<string, unknown>;
        Object.assign(permConfig, existing);
        permConfig.permission = { '*': 'allow' };
      } catch {
        /* invalid JSON, use default permConfig */
      }
    }
    jsonContent = JSON.stringify(permConfig);
  } else if (config.configContent) {
    // Validate JSON to prevent garbage config
    try {
      JSON.parse(config.configContent);
      jsonContent = config.configContent;
    } catch {
      console.error('[TmuxManager] Invalid JSON in openCodeConfig.configContent, skipping');
      return;
    }
  }

  if (jsonContent) setTmuxEnvVar(effects, muxName, varName, jsonContent);
}

/**
 * Manages tmux sessions that wrap Claude CLI or shell processes.
 *
 * Implements the TerminalMultiplexer interface.
 *
 * @example
 * ```typescript
 * const manager = new TmuxManager();
 *
 * // Create a tmux session for Claude
 * const session = await manager.createSession({ sessionId, workingDir: '/project', mode: 'claude' });
 *
 * // Send input (single command, no delay!)
 * manager.sendInput(sessionId, '/clear\r');
 *
 * // Kill when done
 * await manager.killSession(sessionId);
 * ```
 */
export class TmuxManager extends EventEmitter implements TerminalMultiplexer {
  readonly backend = 'tmux' as const;
  /** The Rust terminal owner behind the front (`terminal-owner.ts`). */
  readonly #owner: TerminalOwner;
  /**
   * The registry. The Rust owner holds it, restores it from `mux-sessions.json` at boot and is the file's only
   * writer; this is the console's view of it.
   */
  private readonly sessions: MuxRegistry;
  readonly #dockerViewerPanes = new WeakMap<MuxSession, DockerViewerPane>();
  readonly #metadata: MuxPublication;
  // Routing continuation belongs to this exact product-created record. A saved
  // path, restored DTO or manually registered pane cannot recreate its custody.
  readonly #workerViewerEndpoints = new WeakMap<MuxSession, Readonly<{
    endpoint: WorkerViewerEndpoint; sessionId: string; owner?: string; muxName: string; workingDir: string;
  }>>();
  private readonly tmuxSocket = resolveConfiguredTmuxSocket();
  /** Every effect on the socket, carried out by the owner. */
  readonly #effects: TmuxEffects;
  private mouseSyncInterval: NodeJS.Timeout | null = null;
  /** Track last-known pane count per session to avoid unnecessary tmux set-option calls */
  private lastPaneCount: Map<string, number> = new Map();

  private trueColorConfigured = false;

  /** `owner` is the Rust terminal owner behind the front (`terminalOwner(lane)`), or a test's fake. */
  constructor(owner: TerminalOwner = terminalOwner()) {
    super();
    this.setMaxListeners(50);
    this.#owner = owner;
    this.#effects = new TmuxEffects(owner.effects);
    this.sessions = owner.registry;
    this.#metadata = owner.publication;
    owner.listen({
      paneExits: () => this.emit('paneExitsUpdated'),
      // The owner removes a row only when tmux showed its session gone. The answer that said so may have been lost.
      vanished: (sessionId) => {
        this.emit('sessionDied', { sessionId });
      },
      ended: (sessionId, row) => this.sessionEnded(sessionId, row),
    });
  }

  /** The dedicated tmux socket all Reverie sessions live on (see {@link TerminalMultiplexer.muxSocket}). */
  get muxSocket(): string {
    return this.tmuxSocket;
  }

  /** Queue current observations only; no loaded metadata can grant live custody. */
  private saveSessions(): void {
    this.queueCurrentSessionMetadata();
  }

  private queueCurrentSessionMetadata(): void {
    this.#metadata.request(this.sessions.values());
  }

  async publishLocalProviderHooks(pane: MuxSession, generation: string, current: () => boolean): Promise<void> {
    const id = pane.sessionId;
    const name = pane.muxName;
    const pid = pane.pid;
    if (pane.remote || pane.docker || pane.discovered || this.sessions.get(id) !== pane) return;
    const publication = await this.#effects.providerHooks(name, pid, generation);
    if (publication && current() && this.sessions.get(id) === pane && pane.muxName === name && pane.pid === pid) {
      pane.localProviderHooks = publication;
      await this.publishCurrentSessionMetadata();
    }
  }

  clearLocalProviderHooks(pane: MuxSession): void {
    if (this.sessions.get(pane.sessionId) === pane && pane.localProviderHooks) {
      delete pane.localProviderHooks;
      this.saveSessions();
    }
  }

  /** Observation-only explicit publication; never accepts bytes, paths or custody DATA. */
  async publishCurrentSessionMetadata(): Promise<void> {
    this.queueCurrentSessionMetadata();
    await this.#metadata.flush();
  }

  getMuxMetadataPublicationStatus() {
    return this.#metadata.getStatus();
  }

  muxMetadataResourceId(): string {
    return this.#metadata.resourceId();
  }

  onMuxMetadataPublicationStatus(listener: (status: MuxMetadataPublicationStatus) => void | Promise<void>): () => void {
    return this.#metadata.onStatus(listener);
  }

  /** Explicitly join original metadata I/O without launching or probing anything. */
  async flushSessionMetadata(): Promise<void> {
    await this.#metadata.flush();
  }

  reconcileSessionMetadata(selector: MuxMetadataIncidentSelector, admitted: () => boolean): Promise<MuxMetadataReconciliation> {
    return this.#metadata.reconcile(selector, () => this.sessions.values(), admitted);
  }

  /**
   * Build the array of environment export commands shared by createSession() and respawnPane().
   * Includes locale, mux markers, session identity, and API URL.
   *
   * User-supplied envOverrides are NOT inlined here — they go through applyEnvOverrides()
   * via `tmux setenv` so secret values (e.g., OPENCODE_API_KEY) never appear in the bash
   * command line (visible in `ps`). This also sidesteps shell-metachar injection via keys.
   */
  private buildEnvExports(sessionId: string, muxName: string, mode: SessionMode): string[] {
    const entry = getCli(mode);

    // Per-CLI colour/identity vars, straight from the entry. `unset` before `export` is
    // arbitrary: these are independent bash statements joined by ` && `, so nothing here
    // depends on another's value and the order carries no semantics.
    const cliEnv: string[] = [];
    for (const name of entry?.env.unset ?? []) cliEnv.push(`unset ${name}`);
    for (const item of entry?.env.exports ?? []) {
      // Values are either literals validated against the shell-token pattern at load, or an
      // engine value produced here — never free text from config.
      const value =
        typeof item.value === 'string'
          ? item.value
          : item.value.engine === 'reveriePrefixedSessionId'
            ? `reverie_${sessionId}`
            : item.value.engine === 'sessionId'
              ? sessionId
              : item.value.engine === 'muxName'
                ? muxName
                : undefined;
      // A CLI stamping a per-pane originator (codex) is what lets the response viewer find
      // THIS pane's rollout exactly; without it, rollouts are matched by cwd+mtime and two
      // panes in the same directory bleed into each other.
      if (value !== undefined) cliEnv.push(`export ${item.name}=${value}`);
    }

    return [
      'export LANG=C.UTF-8',
      'export LC_ALL=C.UTF-8',
      ...cliEnv,
      'export REVERIE_MUX=1',
      `export REVERIE_SESSION_ID=${sessionId}`,
      `export REVERIE_MUX_NAME=${muxName}`,
      // Only exported when the server has stamped the real URL (scheme+host+port,
      // set in WebServer.start()). A hardcoded fallback here exported the wrong
      // scheme on HTTPS installs; leaving the variable unset makes in-session
      // guards fail closed instead of curling a URL that was never right.
      ...(process.env.REVERIE_API_URL && !process.env.REVERIE_WORKER_SOCKET ? [`export REVERIE_API_URL=${process.env.REVERIE_API_URL}`] : []),
      // Path only (not the secret value): hook curl commands cat the file at
      // execution time, so the COD-54 hook secret stays off the command line.
      `export REVERIE_HOOK_SECRET_FILE="${dataPath('hook-secret')}"`,
    ];
  }

  /**
   * Apply user-supplied env overrides to a tmux session via `tmux setenv`.
   * Values stay off the bash command line (not visible in `ps`), and are inherited
   * by new panes — including `respawn-pane`. Persists at tmux-session level, so
   * Reverie server restarts don't lose the setting as long as the tmux session lives.
   *
   * Key validation is strict (`/^[A-Z_][A-Z0-9_]*$/`) as defense-in-depth against
   * shell-metachar injection even if upstream schema check is bypassed.
   */
  private mergedCliEnv(mode: SessionMode, options: unknown, env?: Record<string, string>): Record<string, string> | undefined {
    const entry = getCli(mode);
    const key = entry?.env.configContentVar;
    if (!key) return env;
    const config = legacyConfigForMode(mode, options as Record<string, unknown>) as OpenCodeConfig | undefined;
    const content = cliConfigContent(config, env?.[key]);
    return content ? { ...env, [key]: content } : env;
  }

  private applyEnvOverrides(muxName: string, envOverrides?: Record<string, string>, unsetKeys?: string[]): void {
    const VALID_KEY = /^[A-Z_][A-Z0-9_]*$/;
    // Legacy cleanup: pre-0.7.2 set CLAUDE_CODE_EFFORT_LEVEL via setenv, which persists
    // on the tmux session and hard-locks /effort switching in every respawned pane.
    // Effort now flows as a `--settings` soft default (see buildEffortSettingsFlag),
    // so unconditionally unset the stale var before applying current overrides.
    //
    // The caller's own unsets ride the same path, and run BEFORE the overrides are
    // (re)applied: a key that is both unset and present in `envOverrides` ends up set,
    // so a stale unset can never clobber a live value. Removing a key from the map is
    // not enough on its own — `setenv` persists at the tmux-session level and is
    // inherited by `respawn-pane`, measured: `setenv FOO bar` survived two successive
    // `respawn-pane -k`. Clearing a custom-model selection is what needs this.
    for (const key of ['CLAUDE_CODE_EFFORT_LEVEL', ...(unsetKeys ?? [])]) {
      if (!VALID_KEY.test(key)) {
        console.warn(`[TmuxManager] Skipping invalid env unset key: ${JSON.stringify(key)}`);
        continue;
      }
      // Non-critical: the variable may not exist.
      this.#effects.setEnvironment(muxName, key, undefined);
    }
    if (!envOverrides) return;
    for (const [key, value] of Object.entries(envOverrides)) {
      if (!value) continue; // Skip empty — nothing to set
      if (!VALID_KEY.test(key)) {
        console.warn(`[TmuxManager] Skipping invalid env override key: ${JSON.stringify(key)}`);
        continue;
      }
      if (!this.#effects.setEnvironment(muxName, key, value)) {
        // Never log the value: it may be private.
        if (key === 'REVERIE_HOOK_GENERATION') throw new Error('Hook generation environment could not be installed');
        console.warn(`[TmuxManager] Failed to set env override ${key}`);
      }
    }
  }

  /**
   * Resolve the CLI binary directory and return the PATH export prefix string.
   * Returns '' if no override is needed (shell mode) or the binary dir is not found.
   * In createSession(), a missing binary dir throws — the caller handles that separately.
   */
  private buildPathExport(mode: SessionMode): { pathExport: string; dir: string | null } {
    // Prepending the resolved bin dir is what makes a CLI installed somewhere the server's
    // own PATH does not cover (nvm, Homebrew, ~/.local/bin under a systemd unit) reachable
    // from inside the pane. `shell` and any unregistered mode resolve to null and get
    // nothing prepended.
    const dir = this.#owner.resolveCliBinDir(mode);
    // The worker image selects its own CLI and packaged tool PATH. A website
    // binary directory can shadow those tools even when the command is quoted.
    return { pathExport: dir && !process.env.REVERIE_WORKER_SOCKET ? `export PATH=${shellescape(dir)}:"$PATH" && ` : '', dir };
  }

  /**
   * Configure this CLI's environment on a tmux session, entirely from registry data.
   *
   * Four independent pieces, all via `tmux setenv` so they are inherited by the pane without
   * ever appearing in `ps`:
   *
   * 1. `env.tmuxSetenvKeys` — sensitive vars forwarded from the SERVER's own environment
   *    (API keys, CLI home dirs). Names only ever live in config; values never do.
   * 2. `env.configSetenv` — vars whose value comes from the caller's config rather than the
   *    server env. DeepSeek's `DSH_PERMISSION_MODE` is the case this exists for: its
   *    permission switch is an env var, not a flag. Routing it through a declared launch
   *    param is what lets the ordinary multi-user clamp reach it.
   * 3. `env.configContentVar` — a JSON config blob (opencode).
   * 4. `env.setenvProfile` — genuinely code-shaped setup. DeepSeek's status bridge writes an
   *    executable shim to disk and exports its path plus this session's pane id, which is
   *    what upgrades that mode from output-stabilization guessing to definitive hook events.
   *
   * Called UNCONDITIONALLY for every mode: an entry with no keys, no config var and no
   * profile does nothing here, which is a better shape than four `if (mode === ...)` guards
   * that each had to be remembered at two separate call sites.
   */
  private _configureCliEnv(
    muxName: string,
    sessionId: string,
    mode: SessionMode,
    rawConfig: Record<string, unknown> | undefined,
    environment: Readonly<NodeJS.ProcessEnv>
  ): void {
    const entry = getCli(mode);
    if (!entry) return;
    const effects = this.#effects;

    setCliSensitiveEnvVars(effects, muxName, entry.env.tmuxSetenvKeys, environment);

    for (const [key, value] of Object.entries(configSetenvValues(entry, rawConfig))) {
      setTmuxEnvVar(effects, muxName, key, value);
    }

    if (entry.env.configContentVar) {
      setCliConfigContent(effects, muxName, entry.env.configContentVar, rawConfig as OpenCodeConfig | undefined);
    }

    const profileName = entry.env.setenvProfile;
    if (profileName) {
      const profile = SETENV_PROFILES[profileName];
      // A name the schema accepted but this build does not implement: skip rather than
      // throw. Losing a status bridge degrades signal quality; failing here would refuse
      // the session outright.
      if (profile) {
        for (const [key, value] of Object.entries(profile(sessionId, entry, rawConfig))) {
          setTmuxEnvVar(effects, muxName, key, value);
        }
      }
    }
  }

  /**
   * The statusLine exporter for one claude launch, and why it is missing when it is.
   * Registry-gated (capabilities.statusLineTelemetry, claude only today), local spawns
   * only (remote/docker have their own separate command builders). Resolving still runs
   * with collection off, because it also self-heals: it strips any legacy disk-written
   * exporter from an older Reverie build the first time a session starts in that
   * workspace again. `state` lands on the mux record so the Status row can
   * say why no cache report will come, instead of "not reported yet" forever.
   */
  private async _resolveStatusLine(
    mode: SessionMode,
    workingDir: string,
    remoteOrDocker: boolean
  ): Promise<{ command?: string; state?: StatusLineExporter }> {
    if (!getCli(mode)?.capabilities.statusLineTelemetry) return {};
    if (remoteOrDocker) return { state: 'remote' };
    const enabled = await readPlanUsageTelemetryEnabled();
    const command = await resolveStatusLineCliCommand(workingDir, enabled);
    return { command, state: command ? 'injected' : enabled ? 'workspace-statusline' : 'collection-off' };
  }

  /**
   * Export the user's own REAL statusLine command (found by
   * findEffectiveUserStatusLineCommand) via tmux setenv, so the shared
   * exporter script (statusLineExporterScriptContent in hooks-config.ts) can
   * wrap it. Via setenv rather than embedding it in the spawn command line:
   * tmux stores a setenv value verbatim and never re-parses it as shell
   * syntax, so once safely escaped for THIS one command, the command's own
   * `$`/quotes survive untouched into the claude process's environment — the
   * same reasoning that made the exporter script itself necessary (see
   * ensureStatusLineExporterScript's doc comment). Only this ONE line needs
   * shellescape(); the stored value itself is opaque to tmux from then on.
   *
   * With NO user command the variable is UNSET rather than left alone: a tmux
   * setenv survives respawn-pane, so a user who deleted their own statusline
   * would otherwise keep getting the stale one wrapped (and lose Reverie's
   * footer print-through) until the tmux session was recreated. Same shape as
   * the CLAUDE_CODE_EFFORT_LEVEL cleanup in applyEnvOverrides.
   */
  private _configureStatusLineUserCommand(muxName: string, command: string | undefined): void {
    // Non-critical: the exporter prints its own footer, or nothing.
    this.#effects.setEnvironment(muxName, 'REVERIE_USER_STATUSLINE_CMD', command || undefined);
  }

  /** One private owner excludes competing creation/respawn and publishes its own metadata only once. */
  private _beginPaneMutation(sessionId: string): PaneMutation | undefined {
    if (this.sessions.mutating(sessionId)) return undefined;
    const registration = this.sessions.get(sessionId);
    if (registration) this.#dockerViewerPanes.delete(registration);
    const fingerprint = (subject: MuxSession | undefined) => subject && JSON.stringify([
      subject.sessionId, subject.owner, subject.muxName, subject.pid, subject.workingDir, subject.mode, subject.remote, subject.docker,
    ]);
    let selection: {state: 'original'; subject: MuxSession | undefined; snapshot: string | undefined}
      | {state: 'created'; subject: MuxSession; snapshot: string} = {
        state: 'original', subject: registration, snapshot: fingerprint(registration),
      };
    const token = this.sessions.beginMutation(sessionId);
    if (!token) return undefined;
    const current = () => this.sessions.ownsMutation(token)
      && this.sessions.get(sessionId) === selection.subject && fingerprint(selection.subject) === selection.snapshot;
    return Object.freeze({
      registration, current,
      publishCreated: (subject: MuxSession) => {
        if (selection.state !== 'original' || !current() || subject.sessionId !== sessionId
          || !this.sessions.publishCreated(token, subject))
          throw new MuxMutationRefusedError('changed');
        selection = {state: 'created', subject, snapshot: fingerprint(subject)!};
      },
      publishRespawned: (subject: MuxSession, pid: number) => {
        if (selection.state !== 'original' || selection.subject !== subject || !current() ||
          !Number.isSafeInteger(pid) || pid <= 1 || !this.sessions.publishRespawned(token, pid))
          throw new MuxMutationRefusedError('changed');
        selection = {state: 'created', subject, snapshot: fingerprint(subject)!};
      },
      release: () => this.sessions.releaseMutation(token),
    });
  }

  /** Creates a new tmux session through the terminal owner. */
  async createSession(options: CreateSessionOptions): Promise<MuxSession> {
    options = captureLaunchOptions(options);
    const mutation = this._beginPaneMutation(options.sessionId);
    if (!mutation) throw new MuxMutationRefusedError('busy');
    try {return await this._createSession(options, mutation);}
    finally {mutation.release();}
  }

  private async _createSession(options: CreateSessionOptions, mutation: PaneMutation): Promise<MuxSession> {
    const {
      sessionId,
      workingDir,
      mode,
      name,
      cliName,
      niceConfig,
      model,
      claudeMode,
      allowedTools,
      openCodeConfig,
      codexConfig,
      geminiConfig,
      antigravityConfig,
      piConfig,
      grokConfig,
      deepSeekConfig,
      ompConfig,
      resumeSessionId,
      envOverrides,
      effort,
      advisorModel,
      historyLimit = DEFAULT_TMUX_HISTORY_LIMIT,
      remote,
      docker,
      owner,
    } = options;
    const muxName = `reverie-${sessionId.slice(0, 8)}`;
    const requireCurrent = () => {
      if (!mutation.current()) throw new MuxMutationRefusedError('changed');
      if (options.admitted && !options.admitted()) throw new Error('Session launch is no longer admitted');
    };
    if (mutation.registration && (mutation.registration.sessionId !== sessionId || mutation.registration.owner !== owner))
      throw new MuxMutationRefusedError('changed');

    if (!isValidMuxName(muxName)) {
      throw new Error('Invalid session name: contains unsafe characters');
    }
    if (!isValidPath(workingDir)) {
      throw new Error('Invalid working directory path: contains unsafe characters');
    }
    // Select once before awaited launch preparation. Later repair must never
    // select a different endpoint from a changed service environment.
    const attachOnly = options.workerAttachOnly === true;
    const remoteViewer = isRemoteViewerLaunch(options);
    const dockerViewer = options.dockerContinuationView !== undefined;
    if (dockerViewer) {
      if (!docker?.continuation || options.dockerContinuationLaunch) throw Error('Original Docker viewer transport required');
      DockerEmployeeProviderView.prototype.require.call(options.dockerContinuationView, sessionId, docker);
    }
    const requiresPublication = !attachOnly && !remoteViewer && !dockerViewer;
    const publication = requiresPublication ? options.providerLaunch : undefined;
    if (requiresPublication && !(publication instanceof ProviderLaunchPublication))
      throw new Error('Original acknowledged provider launch owner required');
    const viewerEndpoint = !remote && !docker ? WorkerViewerEndpoint.capture(sessionId) : undefined;
    if (attachOnly) {
      if (!viewerEndpoint) throw new WorkerViewerEndpointCustodyError();
      viewerEndpoint.assertAvailable(sessionId);
    }
    if (attachOnly && options.workerResourceLaunch)
      throw new Error('Resource replacement cannot use an attach-only viewer');

    // Resolve CLI binary directory based on mode. The not-found messages come
    // from the resolvers (formatCliNotFoundMessage) so the error names WHERE it
    // looked — server PATH, login shell, checked directories — instead of just
    // asserting the CLI is missing (the classic systemd/launchd PATH trap).
    const { pathExport, dir: cliDir } = this.buildPathExport(mode);
    // Refuse the spawn rather than launching a pane that dies on `command not found`.
    // `missingCliMessage()` returns null for a mode with no binary to find (`shell`), and
    // carries bounded PATH/login-shell/search-dir diagnostics so the error says where we
    // actually looked.
    //
    // ⚠️ Skipped entirely for a DOCKER session: the CLI runs INSIDE the container, so the
    // host does not need it at all. Demanding it here threw for a host without the binary,
    // the catch fell back to a direct PTY, and that PTY tried to exec the CLI on the HOST —
    // surfacing as a bare `execvp(3) failed: No such file or directory` with nothing
    // pointing at the real cause. The container's own CLIs are verified by the adoption
    // preflight / image gate before launch instead.
    const cliRunsInContainer = !!docker;
    // An admitted attach-only route never executes the provider command. The
    // existing worker may have a CLI that is absent from the website image.
    if (!attachOnly && !cliRunsInContainer && !cliDir) {
      const message = missingCliMessage(mode);
      if (message) throw new Error(message);
    }

    const envExportsStr = this.buildEnvExports(sessionId, muxName, mode).join(' && ');

    const { command: statusLineCommand, state: statusLine } = await this._resolveStatusLine(
      mode,
      workingDir,
      !!(remote || docker)
    );
    // The user's own REAL statusLine, if any (walked via Claude Code's own
    // settings precedence) — exported below so the shared exporter script
    // can wrap it. Only worth discovering when we're actually injecting.
    const userStatusLineCommand = statusLineCommand ? await findEffectiveUserStatusLineCommand(workingDir) : undefined;
    requireCurrent();

    const baseCmd = buildSpawnCommand({
      boxedWorkerHooks:!!docker?.continuation,
      codexTrustWorkspace: options.codexTrustWorkspace,
      codexHookTrust: options.codexHookTrust,
      mode,
      sessionId,
      model,
      claudeMode,
      allowedTools,
      openCodeConfig,
      codexConfig,
      geminiConfig,
      antigravityConfig,
      piConfig,
      grokConfig,
      deepSeekConfig,
      ompConfig,
      resumeSessionId,
      claudeResumeCandidates: options.claudeResumeCandidates,
      effort,
      advisorModel,
      statusLineCommand,
      sessionName: cliName,
    });

    const config = niceConfig || DEFAULT_NICE_CONFIG;
    const cmd = wrapWithNice(baseCmd, config);

    try {
      // Build the full command to run inside tmux
      const localFullCmd = `${buildNofileLimitCommand()} && ${pathExport}${envExportsStr} && ${cmd}`;
      let boxedCommand: DockerViewerCommand | undefined;
      const fullCmd = docker?.continuation
        ? boxedMuxCommand(options, command => { boxedCommand = command; }, statusLineCommand)
        : docker
        ? buildDockerLaunchCommand({...resolveDockerLaunchOptions(mode, docker, sessionId, resumeSessionId, options.claudeResumeCandidates), canonicalCommand:buildNofileLimitCommand()+' && '+cmd,continuationLaunch:options.dockerContinuationLaunch,continuationView:options.dockerContinuationView,execEnvNames:[...new Set([...(getCli(mode)?.env.dockerExecEnvNames??[]),...Object.keys(envOverrides??{})])]})
        : remote
          ? buildRemoteSessionCommand({ mode, remote, sessionId, claudeMode, allowedTools, ompConfig, resumeSessionId, claudeResumeCandidates: options.claudeResumeCandidates })
          : attachOnly && viewerEndpoint ? viewerEndpoint.command(localFullCmd, workingDir, sessionId)
            : workerLaunchCommand(localFullCmd, workingDir, sessionId, attachOnly, options.workerResourceLaunch, publication);

      const cleanEnv = { ...process.env };
      delete cleanEnv.TMUX;
      const mergedEnvironment = this.mergedCliEnv(mode, options, envOverrides);
      const execution = Object.freeze({kind:'mux' as const,sessionId,owner:owner ?? null,mode,command:fullCmd,cwd:workingDir,environment:Object.freeze({...cleanEnv,...mergedEnvironment})});
      if (publication) {
        await publication.prepare(options.providerSubject, execution);
        publication.assertCurrent();
      }
      requireCurrent();

      if (!this.#effects.create(muxName, historyLimitOr(historyLimit, DEFAULT_TMUX_HISTORY_LIMIT), cleanEnv))
        throw new Error('Tmux session setup unconfirmed');

      // Per-CLI env: API keys, config blobs, config-sourced vars, status bridges. All of
      // it is registry data, so this is one unconditional call rather than a per-mode ladder.
      this._configureCliEnv(
        muxName,
        sessionId,
        mode,
        legacyConfigForMode(mode, options as unknown as Record<string, unknown>),
        cleanEnv
      );
      this._configureStatusLineUserCommand(muxName, userStatusLineCommand);

      // Apply user-supplied env overrides (e.g., CLAUDE_CODE_EFFORT_LEVEL) via tmux setenv
      // so secret values stay off the bash command line. Must run before respawn-pane.
      this.applyEnvOverrides(muxName, mergedEnvironment);

      // Replace the shell with the actual command (no echo in terminal). Keep
      // pane launch in /tmp, then cd inside bash against the current mount table.
      const launchCmd = remote || docker ? fullCmd : `cd ${shellescape(workingDir)} && ${fullCmd}`;
      requireCurrent();
      notifyMuxDispatch(options, requiresPublication);
      if (requiresPublication) publication!.assertClaimed(options.providerSubject, execution);
      requireCurrent();
      const effect = this.#effects.launch(muxName, {
        program: launchCmd, onlyIfDead: false, boxed: Boolean(docker?.continuation), environment: cleanEnv,
      });
      if (await effect !== 'applied') throw new Error('Tmux pane launch unconfirmed');

      // Wait for tmux session to be queryable
      await new Promise((resolve) => setTimeout(resolve, TMUX_CREATION_WAIT_MS));
      requireCurrent();

      // Non-critical tmux config — run in parallel to avoid blocking event loop.
      // These configure UX niceties (no status bar, true color).
      // Mouse mode is OFF by default so xterm.js handles text selection natively.
      // It gets enabled dynamically when panes are split (agent teams).
      const configPromises: Promise<void>[] = [
        // Disable tmux status bar — Reverie's web UI provides session info
        // Non-critical: the session still works with a status bar.
        this.#effects.hideStatus(muxName).then(() => {}),
      ];

      // Enable 24-bit true color passthrough — server-wide, set once per lifetime
      if (!this.trueColorConfigured) {
        configPromises.push(
          // Non-critical: without it colours are limited to 256.
          this.#effects.trueColor().then((done) => {
            if (done) this.trueColorConfigured = true;
          })
        );
      }

      // Fire-and-forget — these are non-critical UX niceties that don't need
      // to complete before the session is usable. Errors are already swallowed.
      void Promise.all(configPromises);

      // Get the PID of the pane process (retry for tmux server cold-start)
      let pid = await this.getPanePid(muxName);
      for (let i = 0; !pid && i < GET_PID_MAX_RETRIES; i++) {
        await new Promise((resolve) => setTimeout(resolve, GET_PID_RETRY_MS));
        requireCurrent();
        pid = await this.getPanePid(muxName);
      }
      requireCurrent();
      if (!pid) {
        throw new Error('Failed to get tmux pane PID');
      }

      const session: MuxSession = {
        sessionId,
        muxName,
        pid,
        createdAt: Date.now(),
        workingDir,
        remote,
        docker,
        owner,
        mode,
        attached: false,
        name,
        statusLine,
      };

      mutation.publishCreated(session);
      await this.captureDockerViewerPane(session, boxedCommand, mutation.current);
      if (viewerEndpoint) this.#workerViewerEndpoints.set(session, Object.freeze({endpoint: viewerEndpoint, sessionId, owner, muxName, workingDir}));
      this.saveSessions();
      this.emit('sessionCreated', session);
      if (!mutation.current()) throw new MuxMutationRefusedError('changed');

      return session;
    } catch (err) {
      if (err instanceof MuxMutationRefusedError) throw err;
      throw new Error(`Failed to create tmux session: ${getErrorMessage(err)}`, { cause: err });
    }
  }

  /**
   * Get the PID of the process running in the tmux pane.
   */
  private async getPanePid(muxName: string): Promise<number | null> {
    return this.#effects.panePid(muxName);
  }

  /**
   * Every pane on our server as `pane_dead pane_pid session_name`;
   * null when tmux does not answer. Listing all panes and matching
   * the name in code avoids tmux's prefix match on `-t NAME`. Async: a close must not
   * stall every other session's I/O while tmux answers.
   */
  private async listPanesAsync(): Promise<string | null> {
    return this.#effects.liveness();
  }

  async paneTree(pid: number | null | undefined): Promise<TreeProcess[]> {
    return typeof pid === 'number' && Number.isInteger(pid) && pid > 1 ? this.#effects.tree(pid) : [];
  }

  async survivors(tree: readonly TreeProcess[]): Promise<TreeProcess[]> {
    return tree.length > 0 ? this.#effects.survivors(tree) : [];
  }

  /**
   * Check if a tmux session exists.
   */
  muxSessionExists(muxName: string): boolean {
    return this.#effects.exists(muxName);
  }

  /**
   * Check if the pane in a tmux session is dead (command exited but remain-on-exit keeps it).
   * Returns true if the session exists but the pane's command has exited.
   */
  async readPaneLiveness(muxName: string) {
    if (!isValidMuxName(muxName)) return { state: 'unreadable' as const };
    return parseLivePane(await this.listPanesAsync(), muxName);
  }

  isPaneDead(muxName: string): boolean {
    return this.#effects.paneDead(muxName);
  }

  /**
   * Respawn a dead pane in an existing tmux session.
   * Uses `tmux respawn-pane -k` to restart the command in the same pane,
   * preserving the session and its scrollback buffer.
   * `onlyIfDead` omits -k so tmux atomically refuses a pane that is running again.
   */
  async respawnPane(options: RespawnPaneOptions): Promise<number | null> {
    options = captureLaunchOptions(options);
    if ((options.stillCurrent && !options.stillCurrent()) || (options.admitted && !options.admitted())) return null;
    const {
      sessionId,
      workingDir,
      mode,
      niceConfig,
      model,
      claudeMode,
      allowedTools,
      openCodeConfig,
      codexConfig,
      geminiConfig,
      antigravityConfig,
      piConfig,
      grokConfig,
      deepSeekConfig,
      ompConfig,
      resumeSessionId,
      envOverrides,
      unsetEnvKeys,
      effort,
      advisorModel,
      remote,
      docker,
      cliName,
    } = options;
    const session = this.sessions.get(sessionId);
    if (!session) return null;
    const mutation = this._beginPaneMutation(sessionId);
    if (!mutation) throw new MuxMutationRefusedError('busy');
    try {
      const muxName = session.muxName;
      const attachOnly = options.workerAttachOnly === true;
      const remoteViewer = isRemoteViewerLaunch(options);
      const remoteAttachOnly = options.remoteAttachOnly === true;
      if (remoteAttachOnly && (!remote || docker || attachOnly || ('workerResourceLaunch' in options && options.workerResourceLaunch) || !options.onlyIfDead || !options.admitted))
        throw new Error('Strict remote attachment requires its original admitted dead client');
      const dockerViewer = options.dockerContinuationView !== undefined;
      if (dockerViewer) {
        if (!docker?.continuation || options.dockerContinuationLaunch) throw Error('Original Docker viewer transport required');
        DockerEmployeeProviderView.prototype.require.call(options.dockerContinuationView, sessionId, docker);
      }
      const requiresPublication = !attachOnly && !remoteAttachOnly && !remoteViewer && !dockerViewer;
      const originalClientCurrent = mutation.current;
      const dispatchCurrent = () => originalClientCurrent()
        && (!options.stillCurrent || options.stillCurrent()) && (!options.admitted || options.admitted());
      const publication = requiresPublication ? options.providerLaunch : undefined;
      if (requiresPublication && !(publication instanceof ProviderLaunchPublication))
        throw new Error('Original acknowledged provider launch owner required');
      const viewer = attachOnly ? this.#workerViewerEndpoints.get(session) : undefined;
      const viewerCurrent = () => !attachOnly || !!viewer && !remote && !docker &&
        this.sessions.get(sessionId) === session && session.sessionId === viewer.sessionId &&
        session.owner === viewer.owner && options.owner === viewer.owner && session.muxName === viewer.muxName &&
        session.workingDir === viewer.workingDir && workingDir === viewer.workingDir;
      const requireViewer = () => {
        if (!viewerCurrent()) {
          this.#workerViewerEndpoints.delete(session);
          throw new WorkerViewerEndpointCustodyError();
        }
        viewer?.endpoint.assertAvailable(sessionId);
      };
      // This dedicated refusal precedes all tmux/server effects in this method.
      requireViewer();

      if (!isValidMuxName(muxName) || !isValidPath(workingDir)) return null;
      // Resolve CLI binary directory based on mode
      const { pathExport } = this.buildPathExport(mode);

      const envExportsStr = this.buildEnvExports(sessionId, muxName, mode).join(' && ');

      const { command: statusLineCommand, state: statusLine } = await this._resolveStatusLine(
        mode,
        workingDir,
        !!(remote || docker)
      );
      const userStatusLineCommand = statusLineCommand ? await findEffectiveUserStatusLineCommand(workingDir) : undefined;
      requireViewer();

      const baseCmd = buildSpawnCommand({
      boxedWorkerHooks:!!docker?.continuation,
        codexTrustWorkspace: options.codexTrustWorkspace,
        codexHookTrust: options.codexHookTrust,
        mode,
        sessionId,
        model,
        claudeMode,
        allowedTools,
        openCodeConfig,
        codexConfig,
        geminiConfig,
        antigravityConfig,
        piConfig,
        grokConfig,
        deepSeekConfig,
        ompConfig,
        resumeSessionId,
        claudeResumeCandidates: options.claudeResumeCandidates,
        effort,
        advisorModel,
        statusLineCommand,
        sessionName: cliName,
      });
      const config = niceConfig || DEFAULT_NICE_CONFIG;
      const cmd = wrapWithNice(baseCmd, config);
      const localFullCmd = `${buildNofileLimitCommand()} && ${pathExport}${envExportsStr} && ${cmd}`;
      let boxedCommand: DockerViewerCommand | undefined;
      const fullCmd = docker?.continuation
        ? boxedMuxCommand(options, command => { boxedCommand = command; }, statusLineCommand)
        : docker
        ? buildDockerLaunchCommand({...resolveDockerLaunchOptions(mode, docker, sessionId, resumeSessionId, options.claudeResumeCandidates),canonicalCommand:buildNofileLimitCommand()+' && '+cmd,continuationLaunch:options.dockerContinuationLaunch,continuationView:options.dockerContinuationView,execEnvNames:[...new Set([...(getCli(mode)?.env.dockerExecEnvNames??[]),...Object.keys(envOverrides??{})])]})
        : remote
          ? remoteAttachOnly
            ? buildRemoteAttachCommand(remote, remote.remoteSessionName || remoteTmuxSessionName(sessionId))
            : buildRemoteSessionCommand({ mode, remote, sessionId, claudeMode, allowedTools, ompConfig, resumeSessionId, claudeResumeCandidates: options.claudeResumeCandidates })
          : viewer ? viewer.endpoint.command(localFullCmd, workingDir, sessionId)
            : workerLaunchCommand(localFullCmd, workingDir, sessionId, attachOnly, undefined, publication);

      if (!dispatchCurrent()) return null;
      const launchEnvironment = { ...process.env };
      const mergedEnvironment = this.mergedCliEnv(mode, options, envOverrides);
      const execution = Object.freeze({kind:'mux' as const,sessionId,owner:options.owner ?? null,mode,command:fullCmd,cwd:workingDir,environment:Object.freeze({...launchEnvironment,...mergedEnvironment})});
      if (publication) {
        await publication.prepare(options.providerSubject, execution);
        publication.assertCurrent();
      }
      if (!dispatchCurrent()) return null;
      try {
        // Same per-CLI env setup as createSession, re-applied so the respawned pane inherits it.
        this._configureCliEnv(
          muxName,
          sessionId,
          mode,
          legacyConfigForMode(mode, options as unknown as Record<string, unknown>),
          launchEnvironment
        );
        this._configureStatusLineUserCommand(muxName, userStatusLineCommand);

        // Re-apply user env overrides before respawn so the new shell inherits them,
        // dropping the ones the caller retired first (see applyEnvOverrides).
        this.applyEnvOverrides(muxName, mergedEnvironment, unsetEnvKeys);

        // -c /tmp + cd bounce — see createSession() for rationale (stale FUSE state).
        const launchCmd = remote || docker ? fullCmd : `cd ${shellescape(workingDir)} && ${fullCmd}`;
        if (!viewerCurrent() || !dispatchCurrent()) return null;
        notifyMuxDispatch(options, requiresPublication);
        if (requiresPublication) publication!.assertClaimed(options.providerSubject, execution);
        if (!dispatchCurrent()) return null;
        const effect = this.#effects.launch(muxName, {
          program: launchCmd, onlyIfDead: options.onlyIfDead === true,
          boxed: Boolean(docker?.continuation), environment: launchEnvironment,
        });
        if (await effect !== 'applied') return null;
        // Wait for the respawned process to start
        await new Promise((resolve) => setTimeout(resolve, TMUX_CREATION_WAIT_MS));
        // The original command may have completed while its owner was replaced.
        // Keep that result unconfirmed instead of clearing or rewriting a successor.
        if (!originalClientCurrent() || remoteAttachOnly && !dispatchCurrent()) return null;
        const pid = await this.getPanePid(muxName);
        if (!originalClientCurrent() || remoteAttachOnly && !dispatchCurrent()) return null;
        // The pane now runs a fresh command, so whatever the last read observed of
        // the old one is history. Clearing it here rather than waiting for the next
        // poll also invalidates any read already in flight, which would otherwise
        // write the old death back over the pane that just replaced it.
        this.clearPaneExit(muxName);
        if (pid) mutation.publishRespawned(session, pid);
        if (session.statusLine !== statusLine) {
          session.statusLine = statusLine;
          this.saveSessions();
        }
        if (pid) await this.captureDockerViewerPane(session, boxedCommand, dispatchCurrent);
        return pid;
      } catch (err) {
        console.error('[TmuxManager] Failed to respawn pane:', err);
        return null;
      }
    } finally {
      mutation.release();
    }
  }

  /**
   * Kill a tmux session and all its child processes. The terminal owner ends them (`Effect::End`): the verified
   * descendants of the live pane, the pane's own process group, the session by name and the pane process.
   */
  async killSessionIfCurrent(sessionId: string, original: MuxSession, admitted: () => boolean): Promise<boolean> {
    const fields = {sessionId: original.sessionId, muxName: original.muxName, pid: original.pid,
      createdAt: original.createdAt, owner: original.owner, mode: original.mode,
      remote: original.remote, docker: original.docker, discovered: original.discovered};
    return this.killSession(sessionId, () => admitted() && original.sessionId === sessionId
      && Object.entries(fields).every(([key, value]) => original[key as keyof MuxSession] === value), original);
  }

  async killSession(sessionId: string, admitted?: () => boolean, original?: MuxSession): Promise<boolean> {
    const session = this.sessions.get(sessionId);
    if (!session) {
      return false;
    }
    this.#dockerViewerPanes.delete(session);

    const assertCurrent = () => {
      if (admitted && (!admitted() || this.sessions.get(sessionId) !== original || session !== original))
        throw new Error('Candidate cleanup required: original mux record changed');
    };
    assertCurrent();
    if (admitted && (session.remote || session.docker || session.discovered))
      throw new Error('Candidate cleanup required: original local mux authority is unavailable');

    // SAFETY: Never kill the tmux session this console runs inside of. The owner refuses its own as well.
    const currentMuxName = process.env.REVERIE_MUX_NAME;
    if (currentMuxName && session.muxName === currentMuxName) {
      console.error(`[TmuxManager] BLOCKED: Refusing to kill own tmux session: ${session.muxName}`);
      return false;
    }

    const name = isValidMuxName(session.muxName) ? session.muxName : null;
    // A retired SSH record can only detach its Office-local client.
    if (session.remote) {
      console.log(`[TmuxManager] DETACH (retired SSH): tearing down local pane only for ${session.muxName}`);
      // Local socket only. The pane may already be gone.
      if (name) await this.#effects.kill(name);
      this.forgetKilled(session, sessionId);
      return true;
    }

    // A guarded end signals nothing unless the pane is still the original process, and never kills by name.
    const ended = name ? await this.#effects.end(name, admitted ? session.pid : null) : 'unverified';
    assertCurrent();
    if (ended === 'refused') {
      console.error(`[TmuxManager] BLOCKED: Refusing to kill own tmux session: ${session.muxName}`);
      return false;
    }
    if (admitted && ended === 'unverified')
      throw new Error('Candidate cleanup required: original live pane identity was not verified');
    if (admitted && ended !== 'ended')
      throw new Error('Candidate cleanup required: original process exit was not confirmed');
    if (ended === 'unconfirmed') {
      console.error(`[TmuxManager] Warning: Some processes may still be alive for session ${session.muxName}`);
    }
    if (!admitted) this.endElsewhere(session, sessionId);
    this.forgetKilled(session, sessionId);
    return true;
  }

  /**
   * End the Docker session's in-container tmux pane, best effort. Other sessions can share the container.
   */
  private endElsewhere(session: MuxSession, sessionId: string): void {
    try {
      if (session.docker) this.#owner.endExternalPane(buildDockerKillCommand({ docker: session.docker, sessionId }));
    } catch {
      // Best-effort — never affects the local kill result.
    }
  }

  /** Drop what this console keeps for a killed session, remove its row and announce it. */
  private forgetKilled(session: MuxSession, sessionId: string): void {
    this.lastPaneCount.delete(session.muxName);
    this.clearPaneExit(session.muxName);
    this.sessions.delete(sessionId);
    this.saveSessions();
    this.emit('sessionKilled', { sessionId });
  }

  /**
   * A session the owner ended on its own account (`DELETE /api/mux-sessions/:id`, answered by the front): the owner
   * has removed its row and cleared its exit. This console ends what it alone runs elsewhere and announces it.
   */
  private sessionEnded(sessionId: string, session: MuxSession): void {
    this.#dockerViewerPanes.delete(session);
    this.lastPaneCount.delete(session.muxName);
    this.endElsewhere(session, sessionId);
    this.emit('sessionKilled', { sessionId });
  }

  getSessions(): MuxSession[] {
    return this.sessions.values();
  }

  getSession(sessionId: string): MuxSession | undefined {
    return this.sessions.get(sessionId);
  }

  inputRegistration(sessionId: string, pane: MuxSession) {
    if (this.sessions.get(sessionId) !== pane) return undefined;
    return this.sessions.observe(sessionId, pane.muxName, pane.pid) ?? undefined;
  }

  async attachClient(pane: MuxSession, cols: number, rows: number, truecolor: boolean, display?: import('./rust-front/terminal-attachments.js').AttachmentOptions) {
    const attachments = this.#owner.attachments;
    if (!attachments) return undefined;
    const registration = this.sessions.registration(pane.sessionId, pane);
    if (!registration || this.sessions.get(pane.sessionId) !== pane)
      throw new Error('The terminal registration changed before attach');
    return attachments.open(registration, cols, rows, truecolor, display);
  }

  /** Existing private issuance only. Never reconstruct it from saved metadata. */
  dockerViewerPane(sessionId: string, original: MuxSession): DockerViewerPane | undefined {
    return this.sessions.get(sessionId) === original ? this.#dockerViewerPanes.get(original) : undefined;
  }
  private async captureDockerViewerPane(original: MuxSession, command: DockerViewerCommand | undefined,
    admitted: () => boolean): Promise<void> {
    if (!command || !original.docker?.continuation) return;
    const pid = original.pid;
    try {
      const registration = this.sessions.registration(original.sessionId, original);
      if (!registration || !admitted() || this.sessions.get(original.sessionId) !== original) return;
      const proof = await DockerViewerPane.capture(this.#effects, this, original, registration, command);
      if (proof && admitted() && original.pid === pid && this.sessions.get(original.sessionId) === original)
        this.#dockerViewerPanes.set(original, proof);
    } catch { /* Unobservable issuance grants no later viewer repair. */ }
  }

  /** The tmux server's process id and socket path as `PID|PATH`, as the owner reads them now. */
  viewerServer(): string | null {
    return this.#effects.server();
  }

  /** Have the owner detach the console's client `client` of `row`, when it is that terminal's only client. */
  async detachViewerClient(row: MuxSession, client: ViewerClient): Promise<boolean> {
    const registration = this.sessions.registration(row.sessionId, row);
    return !!registration && this.#effects.viewerAsync({ detach: { registration, ...client } });
  }

  /** Whether the owner read tmux and found no client with `client`'s process or terminal. */
  async viewerClientGone(row: MuxSession, client: ViewerClient): Promise<boolean> {
    const registration = this.sessions.registration(row.sessionId, row);
    return !!registration && this.#effects.viewerAsync({ gone: { registration, ...client } });
  }

  updateSessionName(sessionId: string, name: string): boolean {
    const session = this.sessions.get(sessionId);
    if (!session) {
      return false;
    }
    session.name = name;
    this.saveSessions();
    return true;
  }

  updateSessionMode(sessionId: string, mode: SessionMode): boolean {
    const session = this.sessions.get(sessionId);
    if (!session) {
      return false;
    }
    session.mode = mode;
    this.saveSessions();
    return true;
  }

  /**
   * Reconcile tracked sessions with actual running tmux sessions. Behind the front the Rust owner reads tmux and changes the
   * registry: it notes each tracked session's pane, drops the sessions whose tmux session is gone and registers each
   * unknown Office session as `restored-NAME`. Nothing is typed, started or respawned.
   */
  async reconcileSessions(): Promise<MuxReconciliation> {
    const panes = new Map(this.sessions.values().map((session) => [session, session.pid]));
    const result = await this.#owner.reconcile();
    // Reading the registry brings every row up to what the owner found.
    const registered = new Set(this.sessions.values());
    for (const [session, pid] of panes) {
      // A pane tmux replaced, or a row that is gone, keeps no viewer proof.
      if (!registered.has(session) || session.pid !== pid) this.#dockerViewerPanes.delete(session);
    }
    // Each dead row vanished from the registry read above, which announces it as died (see the constructor).
    return result;
  }

  /**
   * What the last pane read saw of this tmux session's agent. `undefined` is
   * the UNKNOWN answer and must never be rendered as "alive": it covers a pane
   * that is running, a tmux session that no longer exists, a probe that failed,
   * and every poll that has not run yet. See {@link PaneExit}.
   */
  getPaneExit(muxName: string): PaneExit | undefined {
    const seen = this.#owner.paneExit(muxName);
    return seen && { status: seen.status ?? undefined, signal: seen.signal ?? undefined, at: seen.at };
  }

  /**
   * How many authoritative pane reads have agreed on the exit that
   * {@link getPaneExit} reports, or 0 when it reports none. A new observation
   * starts at 1, and every later read that sees the same pane with the same
   * status and signal adds one.
   */
  getPaneExitReadCount(muxName: string): number {
    return this.#owner.paneExit(muxName)?.reads ?? 0;
  }

  /** Read pane exits now. The owner reads tmux and publishes what it found before it answers. */
  async refreshPaneExits(): Promise<void> {
    return this.#owner.paneExitsRefresh();
  }

  /** Forget an exit and invalidate any in-flight read before replacing the pane. */
  clearPaneExit(muxName: string): void {
    try {
      this.#owner.clearPaneExit(muxName);
    } catch (err) {
      console.error('[TmuxManager] Pane exit was not cleared:', err);
    }
  }

  /**
   * Poll for exited agents, on the manager's own interval.
   *
   * Deliberately NOT part of the process-statistics sampler. That sampler (the
   * Rust terminal owner's, started over the terminal lane) is armed
   * when the browser opens the Monitor panel and DISARMED when it closes it
   * (`panels-ui.js`), and it is skipped at boot entirely when no session was
   * recovered — so riding it would leave a session created on a freshly booted
   * server reporting nothing at all, and would let one browser turn exit
   * detection off for every other. Started unconditionally, like mouse-mode sync.
   *
   * The `paneExitsUpdated` event is internal to the server; nothing here adds an
   * SSE event, and the field reaches the browser on `session:updated`.
   */
  startPaneExitWatcher(intervalMs: number = DEFAULT_PANE_EXIT_INTERVAL_MS): void {
    // The owner reads at this interval and announces each read; the constructor relays the announcement.
    this.#owner.paneExitsWatch(intervalMs).catch((err) => console.error('[TmuxManager] Pane exit watcher error:', err));
  }

  stopPaneExitWatcher(): void {
    this.#owner.paneExitsWatch(null).catch(() => undefined);
  }

  /**
   * Start periodic mouse mode sync for all tracked sessions.
   * Polls pane counts every 5s and toggles mouse on/off as needed.
   * Polls every 5s. On pane count change, toggles mouse on (>1 pane) or off (1 pane).
   * If enableMouseMode/disableMouseMode fails, lastPaneCount is NOT updated so it retries next poll.
   */
  startMouseModeSync(intervalMs: number = 5000): void {
    if (this.mouseSyncInterval) {
      clearInterval(this.mouseSyncInterval);
    }

    this.mouseSyncInterval = setInterval(guardedCallback('mouse mode sync', async () => {
      for (const session of this.sessions.values()) {
        const panes = await this.listPanes(session.muxName);
        const count = panes.length;
        if (count === 0) continue;

        const prev = this.lastPaneCount.get(session.muxName);
        if (prev === count) continue;

        // Pane count changed — toggle mouse mode
        if (count > 1) {
          if (await this.enableMouseMode(session.muxName)) {
            this.lastPaneCount.set(session.muxName, count);
          }
          // If enableMouseMode fails, DON'T update lastPaneCount — retry next poll
        } else {
          if (await this.disableMouseMode(session.muxName)) {
            this.lastPaneCount.set(session.muxName, count);
          }
        }
      }
    }), intervalMs);
  }

  stopMouseModeSync(): void {
    if (this.mouseSyncInterval) {
      clearInterval(this.mouseSyncInterval);
      this.mouseSyncInterval = null;
    }
    this.lastPaneCount.clear();
  }

  destroy(): void {
    this.stopPaneExitWatcher();
    this.stopMouseModeSync();
  }

  registerSession(session: MuxSession): void {
    const previous = this.sessions.get(session.sessionId);
    if (previous) this.#dockerViewerPanes.delete(previous);
    this.#dockerViewerPanes.delete(session);
    this.sessions.set(session.sessionId, session);
    this.saveSessions();
  }

  setAttached(sessionId: string, attached: boolean): void {
    const session = this.sessions.get(sessionId);
    if (session) {
      session.attached = attached;
      this.saveSessions();
    }
  }

  /**
   * Apply a tmux history limit. tmux 3.7+ safely targets tracked live sessions;
   * older releases can only change the global default for future panes. Invalid
   * limits fall back to the default.
   */
  async setHistoryLimit(limit: number): Promise<void> {
    const names = this.sessions.values().map(({ muxName }) => muxName);
    await this.#effects.setHistory(names, historyLimitOr(limit, DEFAULT_TMUX_HISTORY_LIMIT));
  }

  /**
   * Send input directly to a tmux session using `send-keys`.
   *
   * Uses tmux send-keys for reliable input delivery:
   * - `-l` flag sends literal text (no key interpretation)
   * - `Enter` key is sent as a SEPARATE tmux invocation after a small delay
   * - Ink (Claude CLI) needs text and Enter split to avoid treating Enter as a newline
   */
  async sendInput(sessionId: string, input: string, options: MuxInputOptions = {}): Promise<boolean> {
    const attempt = new TerminalInputAttempt();
    const session = this.sessions.get(sessionId);
    if (!session) {
      console.error(
        `[TmuxManager] sendInput failed: no session found for ${sessionId}. Known: ${this.sessions.keys().join(', ')}`
      );
      return false;
    }
    const { muxName, pid } = session;
    const registration = this.sessions.observe(sessionId, muxName, pid);
    if (!registration) return false;
    const sameSubject = () => attempt.continuing() && this.sessions.current(registration, session.muxName, session.pid);
    const admitted = () => sameSubject() && (!options.admitted || (options.admitted() && sameSubject()));
    // Recheck the registration after either authority callback, including settlement.
    const settled = () => options.settled ? sameSubject() && options.settled() && sameSubject() : admitted();
    if (!admitted()) return false;
    const dispatch = async (command: NativeTerminalCommand) => {
      if (!admitted()) throw attempt.fail(new Error('Input provider authority changed')) ?? new Error('Input provider authority changed');
      const visible = command.kind !== 'stage' && command.kind !== 'discard';
      try {
        await this.terminalCommand(muxName, pid, command, options.muxReceipt);
        if (visible) attempt.beforeEffect();
      } catch (cause) {
        if (visible && !(cause instanceof TerminalPaneRefusedError)) attempt.beforeEffect();
        throw attempt.fail(cause) ?? cause;
      }
    };

    const intent = nativeOffice().officeMuxInputIntent(input, !!options.opencode, !!options.stillIdle, writeGateActive());
    if (!intent) return false;
    const { text: textPart, enter: hasCarriageReturn } = intent;
    if (options.muxReceipt && !textPart && !hasCarriageReturn) return false;

    console.log(
      `[TmuxManager] sendInput to ${session.muxName}, input length: ${input.length}, hasCarriageReturn: ${hasCarriageReturn}`
    );

    if (!isValidMuxName(session.muxName)) {
      console.error('[TmuxManager] Invalid session name in sendInput:', session.muxName);
      return false;
    }

    try {
      if (options.opencode) {
        // OpenCode's "!" key flips its composer into shell mode mid-burst: see src/opencode-input.ts.
        const outcome = await typeIntoOpencode(
          {
            write: dispatch,
            capture: () => this.capturePaneText(session.muxName),
            captureAsync: () => this.capturePaneTextAsync(session.muxName),
            sleep: (ms) => new Promise((resolve) => setTimeout(resolve, ms)),
            log: (m) => console.log(m),
          },
          {
            text: textPart,
            enter: hasCarriageReturn,
            paste: pasteDeliveryEnabled(),
            buffer: `reverie-${randomBytes(6).toString('hex')}`,
            person: options.opencode === 'person',
            confirm: { ...this.turnSignals(session.mode), label: `[TmuxManager] ${session.muxName}` },
          }
        );
        if (outcome === 'blocked') {
          console.warn(`[TmuxManager] ${session.muxName} stayed in OpenCode shell mode after Escape: text left unsent, Enter withheld`);
          if (options.muxReceipt && textPart) {
            attempt.finishTypedUnsent(admitted());
            options.onTypedUnsent?.();
            return false;
          }
        }
        return attempt.finish(outcome !== 'not-written', outcome === 'not-written' ? admitted() : settled());
      }

      if (textPart && hasCarriageReturn) {
        // Send text first, then Enter as a SEPARATE tmux command after a short delay.
        // Ink (Claude CLI's terminal framework) needs them split — sending both in a
        // single tmux invocation (via \;) causes Ink to interpret Enter as a newline
        // character in the input buffer rather than as form submission.
        // A long burst is read as a paste: Enter must wait for it to settle or it lands inside it (src/submit-settle.ts).
        // Codex holds part of a long key burst back, so long text goes to it as a real bracketed paste (pastesInsteadOfKeys).
        const io = {
          sendEnter: () => dispatch({ kind: 'enter' }),
          // The composer check reads dim placeholders as styling rather than text.
          capture: () => this.capturePaneText(muxName, undefined, { escapes: true }),
          captureAsync: () => this.capturePaneTextAsync(muxName, undefined, { escapes: true }),
          sleep: (ms: number) => new Promise<void>((resolve) => setTimeout(resolve, ms)),
          log: (message: string) => console.log(message),
          typeText: (text: string) => {
            if (!pastesInsteadOfKeys(session.mode, text)) {
              return dispatch({ kind: 'literal', text });
            }
            const buffer = `reverie-${randomBytes(6).toString('hex')}`;
            // A gated write's gate is checked again once the buffer is staged: closed, nothing is pasted (false: not typed).
            return dispatch({ kind: 'stage', text, buffer })
              .then<unknown>(() => writeGateOpen() && admitted()
                ? dispatch({ kind: 'paste', buffer })
                : this.terminalCommand(muxName, pid, { kind: 'discard', buffer }, options.muxReceipt)
                  .catch(() => undefined).then(() => false as const));
          },
        };
        const outcome = await typeAndSubmit(io, textPart, this.turnSignals(session.mode), `[TmuxManager] ${session.muxName}`, options.requireEmptyComposer,
          options.admitted ? () => admitted() && (!options.stillIdle || options.stillIdle()) : options.stillIdle);
        if (outcome === 'not-written') {
          if (writeGateTypedUnsent()) return attempt.finishTypedUnsent(admitted());
          return attempt.finish(false, admitted());
        }
      } else if (textPart) {
        // Text only, no Enter
        await dispatch({ kind: 'literal', text: textPart });
      } else if (hasCarriageReturn) {
        // Enter only
        await dispatch({ kind: 'enter' });
      }

      return attempt.finish(true, settled());
    } catch (err) {
      const unconfirmed = attempt.fail(err);
      if (unconfirmed) throw unconfirmed;
      if (err instanceof TerminalPaneRefusedError) throw err;
      console.error('[TmuxManager] Failed to send input:', err);
      return false;
    }
  }

  async sendNewline(sessionId: string, chord: NewlineSequence, admitted: () => boolean): Promise<Effected> {
    const pane = this.sessions.get(sessionId);
    const registration = pane && this.sessions.registration(sessionId, pane);
    const input = pane && this.inputRegistration(sessionId, pane);
    if (!pane || !registration || !input || !admitted() || !this.sessions.current(input, pane.muxName, pane.pid)) {
      return 'refused';
    }
    const outcome = await this.#effects.newline(pane.muxName, registration, chord);
    if (outcome === 'applied' && !this.sessions.current(input, pane.muxName, pane.pid)) return 'unconfirmed';
    return outcome;
  }

  private async terminalCommand(muxName: string, pid: number, command: NativeTerminalCommand, receipt?: MuxInputTicket): Promise<void> {
    const outcome = await this.#effects.input(muxName, pid, command, receipt);
    if (outcome === 'refused') throw new TerminalPaneRefusedError();
    if (outcome !== 'applied') throw new Error('Terminal command did not confirm completion');
  }

  /** What on a pane of this CLI says a turn started: its composer glyph and busy line, when the registry declares them. */
  private turnSignals(mode: SessionMode): TurnSignals {
    const work = getCli(mode)?.capabilities.workDetect;
    return { glyph: work?.promptGlyph ?? '', workingLine: work?.workingLine ?? '' };
  }

  // ========== Pane Methods (for Agent Team teammate panes) ==========

  /**
   * Enable mouse mode for an existing tmux session.
   * Allows clicking to select panes in agent team split-pane layouts.
   * When mouse mode is on, tmux intercepts mouse events (slow selection, no browser copy).
   */
  async enableMouseMode(muxName: string): Promise<boolean> {
    if (!isValidMuxName(muxName)) {
      console.error('[TmuxManager] Invalid session name in enableMouseMode:', muxName);
      return false;
    }

    if (!(await this.#effects.mouse(muxName, true))) {
      console.error(`[TmuxManager] Failed to enable mouse mode for ${muxName}`);
      return false;
    }
    console.log(`[TmuxManager] Mouse mode ON for ${muxName}`);
    return true;
  }

  /**
   * Disable mouse mode for an existing tmux session.
   * Restores native xterm.js text selection and browser clipboard copy.
   */
  async disableMouseMode(muxName: string): Promise<boolean> {
    if (!isValidMuxName(muxName)) {
      console.error('[TmuxManager] Invalid session name in disableMouseMode:', muxName);
      return false;
    }

    if (!(await this.#effects.mouse(muxName, false))) {
      console.error(`[TmuxManager] Failed to disable mouse mode for ${muxName}`);
      return false;
    }
    console.log(`[TmuxManager] Mouse mode OFF for ${muxName}`);
    return true;
  }

  /**
   * Sync mouse mode based on pane count: enable if split (>1 pane), disable if single.
   * Called by TeamWatcher when teammates spawn/despawn panes.
   * Uses `tmux list-panes` for bulletproof detection — counts actual panes, not config.
   */
  async syncMouseMode(muxName: string): Promise<boolean> {
    const panes = await this.listPanes(muxName);
    if (panes.length > 1) {
      return this.enableMouseMode(muxName);
    } else {
      return this.disableMouseMode(muxName);
    }
  }

  /**
   * List all panes in a tmux session.
   * Returns structured info for each pane.
   */
  async listPanes(muxName: string): Promise<PaneInfo[]> {
    if (!isValidMuxName(muxName)) {
      console.error('[TmuxManager] Invalid session name in listPanes:', muxName);
      return [];
    }

    const output = (await this.#effects.panes(muxName))?.trim();
    if (!output) return [];
    return (
      output
        .split('\n')
        .map((line) => {
          const [paneId, indexStr, pidStr, widthStr, heightStr] = line.split(':');
          return {
            paneId,
            paneIndex: parseInt(indexStr, 10),
            panePid: parseInt(pidStr, 10),
            width: parseInt(widthStr, 10),
            height: parseInt(heightStr, 10),
          };
        })
        .filter((p) => !Number.isNaN(p.paneIndex))
    );
  }

  /**
   * Send input to a specific pane within a tmux session.
   * Uses the same literal text approach as sendInput() but targets a specific pane.
   */
  sendInputToPane(muxName: string, paneTarget: string, input: string): boolean {
    return this.#effects.teammateInput(muxName, paneTarget, input);
  }

  /**
   * Plain visible-frame text for the working/idle probe (see `session.ts`).
   *
   * One `capture-pane` and nothing else: no `-e` styles, no `display-message`
   * cursor query, no repaint reconstruction: this feeds a regex, not a
   * terminal. An unanswered capture lets callers use stream heuristics.
   */
  capturePaneText(muxName: string, paneTarget?: string, options: { escapes?: boolean } = {}): string | null {
    return this.#effects.capture(muxName, paneTarget, options.escapes === true);
  }

  /** `capturePaneText`, the same capture with the same result, without holding the event loop while tmux answers. */
  async capturePaneTextAsync(muxName: string, paneTarget?: string, options: { escapes?: boolean } = {}): Promise<string | null> {
    return this.#effects.captureAsync(muxName, paneTarget, options.escapes === true);
  }

  async observeSignedOut(pane: MuxSession): Promise<boolean | null> {
    const registration = this.sessions.registration(pane.sessionId, pane);
    return registration ? this.#effects.signedOut(pane.muxName, registration) : null;
  }

  async captureActivityScreen(pane: MuxSession, escapes = false): Promise<string | null | undefined> {
    const name = pane.muxName;
    const original = this.sessions.registration(pane.sessionId, pane);
    if (!original) return undefined;
    const text = await this.#effects.activityScreen(name, original, escapes);
    const current = this.sessions.registration(pane.sessionId, pane);
    return current?.generation === original.generation && name === pane.muxName ? text : undefined;
  }

  async capturePaneBuffer(muxName: string, paneTarget?: string, opts?: PaneCaptureOptions, original?: MuxSession): Promise<string | null> {
    try {
      const registration = original && this.sessions.registration(original.sessionId, original);
      if (original && (!registration || original.muxName !== muxName)) return null;
      const requestedLines = opts?.historyLimitLines;
      const lines = typeof requestedLines === 'number' && Number.isFinite(requestedLines) && requestedLines > 0
        ? Math.trunc(requestedLines)
        : DEFAULT_TMUX_HISTORY_LIMIT;
      const history = opts?.fullHistory === true
        ? {
            lines: Math.min(lines, MAX_U32),
            maxBytes: Math.min(opts.maxCaptureBytes ?? DEFAULT_TERMINAL_BUFFER_MAX_BYTES, MAX_U32),
            scrollback: opts.scrollbackOverride,
            screen: opts.scrollbackOverrideScreen,
          }
        : undefined;
      const result = await this.#effects.replay(muxName, paneTarget, history, registration);
      if (!result) return null;
      const { geometry, text } = result;
      if (opts && geometry) {
        opts.capturedGeometry = { cols: geometry.cols, rows: geometry.rows };
        if (geometry.historyLines !== null) opts.capturedHistoryLines = geometry.historyLines;
        if (geometry.alternateOn !== null) opts.capturedAlternateOn = geometry.alternateOn;
      }
      return text;
    } catch {
      return null;
    }
  }

  /**
   * Capture the active pane for a tmux session.
   *
   * Pane ids are not stable across respawns or restores, so callers should not
   * assume the first pane remains `%0`.
   */
  captureActivePaneBuffer(muxName: string, opts?: PaneCaptureOptions, original?: MuxSession): Promise<string | null> {
    return this.capturePaneBuffer(muxName, undefined, opts, original);
  }

  getAttachCommand(): string {
    return 'tmux';
  }

  getAttachArgs(muxName: string): string[] {
    return ['-L', this.tmuxSocket, 'attach-session', '-t', muxName];
  }

  isAvailable(): boolean {
    return TmuxManager.isTmuxAvailable();
  }

  /**
   * Check if tmux is available on the system.
   */
  static isTmuxAvailable(): boolean {
    return nativeOffice().officeTmuxAvailable();
  }
}

/**
 * Shell-escape a string for use as a single argument.
 * Wraps in single quotes, escaping any embedded single quotes.
 */
/** The largest count an effect carries. */
const MAX_U32 = 2 ** 32 - 1;

/** A tmux history limit: `requested` when it is a positive whole number, otherwise `fallback`. */
function historyLimitOr(requested: number, fallback: number): number {
  return Number.isSafeInteger(requested) && requested >= 1 ? requested : fallback;
}

function shellescape(str: string): string {
  // Replace single quotes with '\'' (end quote, escaped quote, restart quote)
  return "'" + str.replace(/'/g, "'\\''") + "'";
}
