/**
 * @fileoverview Centralized SSE event type registry — single source of truth.
 *
 * All Server-Sent Event type strings used by the backend (`broadcast()` calls)
 * and referenced by the frontend (`SSE_EVENTS` in `constants.js`).
 * Both files MUST be kept in sync.
 *
 * 117 event constants organized by category:
 * - **Core** (1): init
 * - **Transport** (1): sse:heartbeat
 * - **Session lifecycle** (24): created, updated, deleted, terminal, idle, working, ...
 * - **Session: Bash tools** (3): bashToolStart, bashToolEnd, bashToolsUpdate
 * - **Tasks** (4): created, completed, failed, updated
 * - **Mux** (4): created, killed, died, statsUpdated
 * - **Remote auto-reconnect / wake** (5): sessionDropped, sessionReconnected, reconnectExhausted, hostWaking, hostWakeFailed
 * - **Subagents** (7): discovered, updated, tool_call, tool_result, progress, message, completed
 * - **Workflow runs** (3): run_discovered, run_updated, run_removed (ultracode / Workflow tool)
 * - **Scheduled** (6): created, updated, completed, stopped, log, deleted
 * - **Cron jobs** (4): jobsChanged, jobDeleted, runCreated, runUpdated
 * - **Teams** (4): created, updated, removed, taskUpdated
 * - **Transcript** (4): complete, plan_mode, tool_start, tool_end
 * - **Tunnel** (7): started, stopped, progress, error, qrRotated, qrRegenerated, qrAuthUsed
 * - **Image / attachments** (2): image:detected, attachment:detected
 * - **Hooks** (10): idle_prompt, permission_prompt, elicitation_dialog, elicitation_complete, elicitation_response, stop, agent_working, teammate_idle, task_completed, prompt_submitted
 *   (agent_working is the odd one out: reported by the DeepSeek Harness status bridge, not by a Claude Code hook)
 * - **Approvals** (3): pending, updated, resolved (cross-session Approvals Inbox)
 * - **Custom Model Endpoint Profiles** (1): swapped-out (a session's model got evicted by another session on the same llama-swap endpoint)
 * - **Clipboard** (1): write
 * - **Cases** (4): created, linked, deleted, order-changed
 * - **Docker cases** (8): exportComplete/Failed, importComplete, imageBuild*, containerRecreated
 * - **Multi-user** (3): admin:usersChanged, auth:passwordChangeRequired, session:orderChanged
 * - **Web tabs** (2): webview:changed, tab:layoutChanged
 * - **Chatrooms** (4): chatroom:message, chatroom:changed, chatroom:reaction, chatroom:turn
 *
 * Naming convention: `domain:action` (e.g., `session:created`, `mux:statsUpdated`)
 *
 * Key export: `SseEvent` namespace object — import for destructured access.
 *
 * Usage:
 *   import { SseEvent } from './sse-events.js';
 *   ctx.broadcast(SseEvent.SessionCreated, { id: session.id });
 *
 * When adding a new event:
 * 1. Add the constant here with JSDoc
 * 2. Add the matching entry in `src/web/public/constants.js` SSE_EVENTS object
 * 3. Add the frontend listener in the appropriate `addListener()` call
 */

// ─── Core ────────────────────────────────────────────────────────────────────

/** Sent to each SSE client on initial connection with full app state. */
export const Init = 'init' as const;
/** Fixed read-only notice that the original StateStore writer cannot confirm a publication. */
export const StatePublicationHeld = 'state:publicationHeld' as const;
/** Metadata-only incident/known repair observation; never provider or main-state health. */
export const MuxMetadataPublication = 'mux:metadataPublication' as const;

// ─── Transport ───────────────────────────────────────────────────────────────

/**
 * Liveness frame written to every SSE client every `SSE_HEARTBEAT_INTERVAL`.
 * Payload: `{ t: <epoch ms> }`.
 *
 * Carries no application data; its only job is to be *observable*. This was a
 * `:keepalive` SSE **comment**, and comments are invisible to `EventSource` by
 * spec, so a stream that stopped delivering without erroring (a proxy that
 * idle-closed it, a laptop resumed from sleep, a tailnet reconnect) was
 * undetectable to the client: `onerror` never fires and the UI freezes until a
 * reload. A named event reaches a listener, which is what lets the client's
 * staleness watchdog notice the silence and force a reconnect.
 */
export const Heartbeat = 'sse:heartbeat' as const;

// ─── Session Lifecycle ───────────────────────────────────────────────────────

/** New session spawned. */
export const SessionCreated = 'session:created' as const;
/** Session state changed (status, config, tokens, etc.). */
export const SessionUpdated = 'session:updated' as const;
/** Session permanently removed. */
export const SessionDeleted = 'session:deleted' as const;
/** Raw PTY terminal output chunk. */
export const SessionTerminal = 'session:terminal' as const;
/** Client should re-fetch the full terminal buffer (e.g. after reconnect). */
export const SessionNeedsRefresh = 'session:needsRefresh' as const;
/** Terminal buffer cleared (e.g. /clear command). */
export const SessionClearTerminal = 'session:clearTerminal' as const;
/** Claude finished a prompt — includes result and cost. */
export const SessionCompletion = 'session:completion' as const;
/** Session-level error. */
export const SessionError = 'session:error' as const;
/** Claude CLI process exited. */
export const SessionExit = 'session:exit' as const;
/** Session transitioned to idle (waiting for input). */
export const SessionIdle = 'session:idle' as const;
/** Session transitioned to working (Claude is processing). */
export const SessionWorking = 'session:working' as const;
/** Auto-clear triggered for the session. */
export const SessionAutoClear = 'session:autoClear' as const;
/** Auto-compact triggered for the session. */
export const SessionAutoCompact = 'session:autoCompact' as const;
/** Usage-limit pause detected; auto-resume scheduled. */
export const SessionLimitPauseScheduled = 'session:limitPauseScheduled' as const;
/** Auto-resume prompt sent after a usage-limit reset. */
export const SessionLimitResume = 'session:limitResume' as const;
/** Pending usage-limit auto-resume cancelled (session resumed or feature disabled). */
export const SessionLimitResumeCancelled = 'session:limitResumeCancelled' as const;
/** Interactive-PTY exit circuit breaker tripped (COD-118): repeated non-zero exits; respawn blocked, session errored. */
export const SessionRespawnBreakerTripped = 'session:respawnBreakerTripped' as const;
/** CLI version/model info detected from session output. */
export const SessionCliInfo = 'session:cliInfo' as const;
/** Session pin state changed (COD-139): pinned/unpinned in the session manager list. */
export const SessionPinned = 'session:pinned' as const;
/** General session message (e.g. status text). */
export const SessionMessage = 'session:message' as const;
/** Session entered interactive mode (claude or shell). */
export const SessionInteractive = 'session:interactive' as const;
/** Prompt sent to session for execution. */
export const SessionRunning = 'session:running' as const;
/** Combined Claude and main Codex plan-usage telemetry for the shared header chip. */
export const SessionStatusTelemetry = 'session:statusTelemetry' as const;
/** Prompt-cache state of one session's main conversation changed (`{ sessionId, ...PromptCacheStatus }`). */
export const SessionPromptCache = 'session:promptCache' as const;

// ─── Session: Bash Tools ─────────────────────────────────────────────────────

/** Bash tool invocation started. */
export const SessionBashToolStart = 'session:bashToolStart' as const;
/** Bash tool invocation completed. */
export const SessionBashToolEnd = 'session:bashToolEnd' as const;
/** Active bash tools list changed. */
export const SessionBashToolsUpdate = 'session:bashToolsUpdate' as const;

// ─── Tasks ───────────────────────────────────────────────────────────────────

/** Background task created. */
export const TaskCreated = 'task:created' as const;
/** Background task completed successfully. */
export const TaskCompleted = 'task:completed' as const;
/** Background task failed. */
export const TaskFailed = 'task:failed' as const;
/** Background task state updated. */
export const TaskUpdated = 'task:updated' as const;

// ─── Mux (tmux) ──────────────────────────────────────────────────────────────

/** tmux session created. */
export const MuxCreated = 'mux:created' as const;
/** tmux session killed. */
export const MuxKilled = 'mux:killed' as const;
/** tmux session died unexpectedly. */
export const MuxDied = 'mux:died' as const;
/** tmux session stats refreshed. */
export const MuxStatsUpdated = 'mux:statsUpdated' as const;

// ─── Subagents ───────────────────────────────────────────────────────────────

/** New subagent (background agent) discovered. */
export const SubagentDiscovered = 'subagent:discovered' as const;
/** Subagent state updated. */
export const SubagentUpdated = 'subagent:updated' as const;
/** Subagent tool call detected. */
export const SubagentToolCall = 'subagent:tool_call' as const;
/** Subagent tool result received. */
export const SubagentToolResult = 'subagent:tool_result' as const;
/** Subagent progress update. */
export const SubagentProgress = 'subagent:progress' as const;
/** Subagent message (assistant text). */
export const SubagentMessage = 'subagent:message' as const;
/** Subagent finished. */
export const SubagentCompleted = 'subagent:completed' as const;

// ─── Workflow Runs (ultracode / Workflow tool) ───────────────────────────────

/** A workflow run was discovered (first time seen). Payload: WorkflowRunInfo. */
export const WorkflowRunDiscovered = 'workflow:run_discovered' as const;
/** A workflow run changed (agent state/token tick). Payload: WorkflowRunInfo. */
export const WorkflowRunUpdated = 'workflow:run_updated' as const;
/** A workflow run's file disappeared. Payload: { runId: string }. */
export const WorkflowRunRemoved = 'workflow:run_removed' as const;

// ─── Scheduled Runs ──────────────────────────────────────────────────────────

/** Scheduled run created. */
export const ScheduledCreated = 'scheduled:created' as const;
/** Scheduled run state updated. */
export const ScheduledUpdated = 'scheduled:updated' as const;
/** Scheduled run completed. */
export const ScheduledCompleted = 'scheduled:completed' as const;
/** Scheduled run stopped. */
export const ScheduledStopped = 'scheduled:stopped' as const;
/** Scheduled run log entry added. */
export const ScheduledLog = 'scheduled:log' as const;
/** Scheduled run deleted. */
export const ScheduledDeleted = 'scheduled:deleted' as const;

// ─── Cron Jobs ───────────────────────────────────

/** The scheduled-jobs list changed (created/updated/enabled/run-status). Payload: { jobs }. */
export const CronJobsChanged = 'cron:jobsChanged' as const;
/** A scheduled job was deleted. Payload: { id }. */
export const CronJobDeleted = 'cron:jobDeleted' as const;
/** A scheduled-job run (history record) was created. Payload: CronJobRun. */
export const CronRunCreated = 'cron:runCreated' as const;
/** A scheduled-job run (history record) was updated. Payload: CronJobRun. */
export const CronRunUpdated = 'cron:runUpdated' as const;

// ─── Teams ───────────────────────────────────────────────────────────────────

/** Agent team created. */
export const TeamCreated = 'team:created' as const;
/** Agent team config updated (e.g. new member joined). */
export const TeamUpdated = 'team:updated' as const;
/** Agent team removed. */
export const TeamRemoved = 'team:removed' as const;
/** Agent team task updated. */
export const TeamTaskUpdated = 'team:taskUpdated' as const;

// ─── Transcript ──────────────────────────────────────────────────────────────

/** Transcript complete event detected. */
export const TranscriptComplete = 'transcript:complete' as const;
/** Plan mode detected in transcript. */
export const TranscriptPlanMode = 'transcript:plan_mode' as const;
/** Tool invocation started in transcript. */
export const TranscriptToolStart = 'transcript:tool_start' as const;
/** Tool invocation ended in transcript. */
export const TranscriptToolEnd = 'transcript:tool_end' as const;

// ─── Tunnel ──────────────────────────────────────────────────────────────────

/** Cloudflare tunnel started. */
export const TunnelStarted = 'tunnel:started' as const;
/** Cloudflare tunnel stopped. */
export const TunnelStopped = 'tunnel:stopped' as const;
/** Tunnel startup progress. */
export const TunnelProgress = 'tunnel:progress' as const;
/** Tunnel error. */
export const TunnelError = 'tunnel:error' as const;
/** QR code rotated (new token generated). */
export const TunnelQrRotated = 'tunnel:qrRotated' as const;
/** QR code force-regenerated. */
export const TunnelQrRegenerated = 'tunnel:qrRegenerated' as const;
/** QR auth token consumed by a client. */
export const TunnelQrAuthUsed = 'tunnel:qrAuthUsed' as const;

// ─── Image ───────────────────────────────────────────────────────────────────

/** New image file detected (e.g. screenshot upload). */
export const ImageDetected = 'image:detected' as const;
/** New document/image attachment detected in a session working directory. */
export const AttachmentDetected = 'attachment:detected' as const;

// ─── Hooks ───────────────────────────────────────────────────────────────────

/** Claude Code hook: session idle, waiting for input. */
export const HookIdlePrompt = 'hook:idle_prompt' as const;
/** Claude Code hook: tool requesting permission. */
export const HookPermissionPrompt = 'hook:permission_prompt' as const;
/** Claude Code hook: elicitation dialog (Claude asking a question). */
export const HookElicitationDialog = 'hook:elicitation_dialog' as const;
/** Claude Code hook: elicitation dialog closed (question answered in the terminal). */
export const HookElicitationComplete = 'hook:elicitation_complete' as const;
/** Claude Code hook: elicitation answer submitted. */
export const HookElicitationResponse = 'hook:elicitation_response' as const;
/** Claude Code hook: response complete. */
export const HookStop = 'hook:stop' as const;
/**
 * Agent started a turn. NOT a Claude Code hook: this one is reported by the
 * DeepSeek Harness status bridge, which is why the name is agent-generic. It
 * exists so a dialog answered in the terminal clears its alert immediately
 * instead of waiting for the turn to end.
 */
export const HookAgentWorking = 'hook:agent_working' as const;
/** Claude Code hook: teammate went idle. */
export const HookTeammateIdle = 'hook:teammate_idle' as const;
/** Claude Code hook: teammate task completed. */
export const HookTaskCompleted = 'hook:task_completed' as const;
/** UserPromptSubmit fired in a Claude pane (#367): the pane learned its live conversation id first-hand. */
export const HookPromptSubmitted = 'hook:prompt_submitted' as const;

// ─── Approvals Inbox ─────────────────────────────────────────────────────────

/** A prompt is waiting on a human (permission dialog, question, idle prompt). */
export const ApprovalPending = 'approval:pending' as const;
/** A pending approval's captured context/options were refreshed. */
export const ApprovalUpdated = 'approval:updated' as const;
/** A pending approval left the inbox (answered, superseded, expired, ...). */
export const ApprovalResolved = 'approval:resolved' as const;

// ─── Custom Model Endpoint Profiles ──────────────────────────────────────────

/**
 * A session's own custom-model selection is no longer the model llama-swap has loaded —
 * ANOTHER session's activity on the same endpoint evicted it (llama.cpp/llama-swap runs
 * one model at a time). Detected after the fact by a periodic sweep (`server.ts`), never
 * at the moment of eviction itself, since llama-swap has no push notification of its own;
 * this session's next prompt will trigger reloading its model, evicting whatever displaced
 * it in turn. Fires at most once per displacement (cleared once the sweep sees the
 * session's own model loaded again), so it can't spam on every sweep interval.
 */
export const CustomModelSwappedOut = 'custom-model:swapped-out' as const;

// ─── Clipboard ──────────────────────────────────────────────────────────────

/** Clipboard content pushed to browser. */
export const ClipboardWrite = 'clipboard:write' as const;

// ─── Cases ───────────────────────────────────────────────────────────────────

/** New case directory created. */
export const CaseCreated = 'case:created' as const;
/** Existing directory linked as a case. */
export const CaseLinked = 'case:linked' as const;
/** Case deleted or unlinked. */
export const CaseDeleted = 'case:deleted' as const;
/** Case ordering changed. */
export const CaseOrderChanged = 'case:order-changed' as const;

// ─── Docker cases ────────────────────────────────────────────────────────────
/** A docker case export bundle finished writing. */
export const DockerExportComplete = 'docker:exportComplete' as const;
/** A docker case export failed. */
export const DockerExportFailed = 'docker:exportFailed' as const;
/** A docker bundle was imported into a new case. */
export const DockerImportComplete = 'docker:importComplete' as const;
/** The agent base image started building (first Docker case; auto-build on first use). */
export const DockerImageBuildStarted = 'docker:imageBuildStarted' as const;
/** A line of agent base-image build output (progress surfacing). */
export const DockerImageBuildProgress = 'docker:imageBuildProgress' as const;
/** The agent base image finished building successfully. */
export const DockerImageBuildComplete = 'docker:imageBuildComplete' as const;
/** The agent base image build failed. */
export const DockerImageBuildFailed = 'docker:imageBuildFailed' as const;
/** A case container was removed after a config-drift confirm (recreated with the new config on next launch). */
export const DockerContainerRecreated = 'docker:containerRecreated' as const;

// ─── Multi-user (admin-only / targeted) ──────────────────────────────────────

/** The user roster changed (admin-only); the Users panel re-fetches. */
export const AdminUsersChanged = 'admin:usersChanged' as const;
/** A user must change their password (targeted); the frontend shows the modal. */
export const AuthPasswordChangeRequired = 'auth:passwordChangeRequired' as const;

/** Global session tab order changed (synced across devices). COD-131. */
export const SessionOrderChanged = 'session:orderChanged' as const;

/** A saved web tab (dashboard URL) was created, updated or deleted.
 *  Payload: `{ action: 'created' | 'updated' | 'deleted', id, owner }`. The client
 *  re-fetches the list rather than patching from the payload. `owner` is the web
 *  tab's owner (`'@single'` when multi-user mode is off); in multi-user mode the
 *  event is delivered only to that owner and admins (`deriveWebviewSseHint`). */
export const WebviewChanged = 'webview:changed' as const;
/** Owner-scoped layout invalidation. Payload contains only `{ owner, version }`. */
export const TabLayoutChanged = 'tab:layoutChanged' as const;

// ─── Chatrooms ───────────────────────────────────────────────────────────────

/** A message was posted to a chatroom (by the user, a member session, or the system).
 *  Payload: `{ owner, roomId, message }`. Routed to the room's owner plus admins. */
export const ChatroomMessage = 'chatroom:message' as const;
/** A chatroom was created, renamed, deleted, or its members, roles or synopses changed.
 *  Payload: `{ owner, roomId, action }`; the client re-fetches the room. */
export const ChatroomChanged = 'chatroom:changed' as const;
/** A message's reactions changed. Payload: `{ owner, roomId, messageId, reactions }`. */
export const ChatroomReaction = 'chatroom:reaction' as const;
/** A message woke a member (it was typed into the member's pane, so a turn is starting). Payload: `{ owner, roomId, sessionId, at }`;
 *  one event per room the waking line was about. Carries no text: the page uses it for the "is thinking" line. */
export const ChatroomTurn = 'chatroom:turn' as const;

// ─── Namespace Re-export ─────────────────────────────────────────────────────

/**
 * All SSE event types as a namespace object.
 * Convenient for destructured imports or passing as a group.
 */
export const SseEvent = {
  // Core
  Init,
  StatePublicationHeld,
  MuxMetadataPublication,

  // Transport
  Heartbeat,

  // Session lifecycle
  SessionCreated,
  SessionUpdated,
  SessionDeleted,
  SessionTerminal,
  SessionNeedsRefresh,
  SessionClearTerminal,
  SessionCompletion,
  SessionError,
  SessionExit,
  SessionIdle,
  SessionWorking,
  SessionAutoClear,
  SessionAutoCompact,
  SessionLimitPauseScheduled,
  SessionLimitResume,
  SessionLimitResumeCancelled,
  SessionRespawnBreakerTripped,
  SessionCliInfo,
  SessionPinned,
  SessionMessage,
  SessionInteractive,
  SessionRunning,
  SessionStatusTelemetry,
  SessionPromptCache,

  // Session: Bash tools
  SessionBashToolStart,
  SessionBashToolEnd,
  SessionBashToolsUpdate,

  // Tasks
  TaskCreated,
  TaskCompleted,
  TaskFailed,
  TaskUpdated,

  // Mux
  MuxCreated,
  MuxKilled,
  MuxDied,
  MuxStatsUpdated,

  // Subagents
  SubagentDiscovered,
  SubagentUpdated,
  SubagentToolCall,
  SubagentToolResult,
  SubagentProgress,
  SubagentMessage,
  SubagentCompleted,

  // Workflow runs (ultracode)
  WorkflowRunDiscovered,
  WorkflowRunUpdated,
  WorkflowRunRemoved,

  // Scheduled runs
  ScheduledCreated,
  ScheduledUpdated,
  ScheduledCompleted,
  ScheduledStopped,
  ScheduledLog,
  ScheduledDeleted,

  // Cron jobs
  CronJobsChanged,
  CronJobDeleted,
  CronRunCreated,
  CronRunUpdated,

  // Teams
  TeamCreated,
  TeamUpdated,
  TeamRemoved,
  TeamTaskUpdated,

  // Transcript
  TranscriptComplete,
  TranscriptPlanMode,
  TranscriptToolStart,
  TranscriptToolEnd,

  // Tunnel
  TunnelStarted,
  TunnelStopped,
  TunnelProgress,
  TunnelError,
  TunnelQrRotated,
  TunnelQrRegenerated,
  TunnelQrAuthUsed,

  // Image
  ImageDetected,
  AttachmentDetected,

  // Hooks
  HookIdlePrompt,
  HookPermissionPrompt,
  HookElicitationDialog,
  HookElicitationComplete,
  HookElicitationResponse,
  HookStop,
  HookAgentWorking,
  HookTeammateIdle,
  HookTaskCompleted,

  // Approvals Inbox
  ApprovalPending,
  ApprovalUpdated,
  ApprovalResolved,

  // Custom Model Endpoint Profiles
  CustomModelSwappedOut,

  // Clipboard
  ClipboardWrite,

  // Cases
  CaseCreated,
  CaseLinked,
  CaseDeleted,
  CaseOrderChanged,

  // Docker cases
  DockerExportComplete,
  DockerExportFailed,
  DockerImportComplete,
  DockerImageBuildStarted,
  DockerImageBuildProgress,
  DockerImageBuildComplete,
  DockerImageBuildFailed,
  AdminUsersChanged,
  AuthPasswordChangeRequired,
  DockerContainerRecreated,

  // Session order (global tab order sync)
  SessionOrderChanged,

  // Web tabs (dashboard URLs)
  WebviewChanged,
  TabLayoutChanged,

  // Chatrooms
  ChatroomMessage,
  ChatroomChanged,
  ChatroomReaction,
  ChatroomTurn,
} as const;
