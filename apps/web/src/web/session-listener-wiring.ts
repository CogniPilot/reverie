/**
 * @fileoverview Session event listener wiring — creates, attaches, and detaches session listeners.
 *
 * Extracted from server.ts for modularity. Provides:
 * - `SessionListenerRefs` interface (named listener references for leak-free cleanup)
 * - `createSessionListeners()` — builds all session listener handlers via dependency injection
 * - `attachSessionListeners()` / `detachSessionListeners()` — symmetric attach/detach
 *
 * The detach function deduplicates a pattern that was previously copy-pasted 3 times
 * in server.ts (_doCleanupSession, exit handler, stop()).
 *
 * @dependencies session.ts (Session, event types), sse-events.ts, types.ts
 * @consumedby web/server.ts (WebServer delegates listener lifecycle here)
 *
 * @module web/session-listener-wiring
 */

import type { Session, ClaudeMessage, BackgroundTask, ActiveBashTool } from '../session.js';
import { SseEvent } from './sse-events.js';
import { getLifecycleLog } from '../session-lifecycle-log.js';
import { fileStreamManager } from '../file-stream-manager.js';
import { sessionWaits } from './session-wait-registry.js';
import { approvalInbox } from './approval-inbox.js';
import { composeAutoSessionName, deriveAutoSessionName } from '../session-auto-name.js';
import { MAX_SESSION_NAME_LENGTH } from '../config/terminal-limits.js';

/** Stored listener references for session cleanup (prevents memory leaks) */
export interface SessionListenerRefs {
  terminal: (data: string, recordedByFront?: boolean) => void;
  clearTerminal: () => void;
  needsRefresh: () => void;
  message: (msg: ClaudeMessage) => void;
  error: (error: string) => void;
  completion: (result: string, cost: number) => void;
  exit: (code: number | null) => void;
  working: () => void;
  idle: () => void;
  watchingChanged: () => void;
  paneDialogChanged: () => void;
  displayModelChanged: () => void;
  taskCreated: (task: BackgroundTask) => void;
  taskUpdated: (task: BackgroundTask) => void;
  taskCompleted: (task: BackgroundTask) => void;
  taskFailed: (task: BackgroundTask, error: string) => void;
  autoClear: (data: { tokens: number; threshold: number }) => void;
  autoCompact: (data: { tokens: number; threshold: number; prompt?: string }) => void;
  limitPauseScheduled: (data: { resetAt: number; resumeAt: number; matched: string }) => void;
  compactingChanged: () => void;
  limitResume: (data: { attempt: number }) => void;
  limitResumeCancelled: (data: { reason: string }) => void;
  respawnBreakerTripped: (data: { count: number }) => void;
  cliInfoUpdated: (data: { version?: string; model?: string; accountType?: string; latestVersion?: string }) => void;
  mouseTrackingChanged: (active: boolean) => void;
  bashToolStart: (tool: ActiveBashTool) => void;
  bashToolEnd: (tool: ActiveBashTool) => void;
  bashToolsUpdate: (tools: ActiveBashTool[]) => void;
  attachmentRequested: (event: { path: string; source: 'external' | 'codex-generated' }) => void;
  promptSubmitted: (prompt: string) => void;
  fullAccessMissing: (data: FullAccessMissing) => void;
}

/** A local launch whose CLI argv lacks its expected bypass flag(s); see `Session._checkFullAccess`. */
export interface FullAccessMissing {
  pid: number;
  missing: string[];
  reason: 'flags' | 'no-cli';
}

/** Dependencies injected by WebServer — keeps listener creation decoupled from server internals. */
interface SessionListenerDeps {
  broadcast(event: string, data: unknown): void;
  batchTerminalData(sessionId: string, data: string): void;
  batchTaskUpdate(sessionId: string, task: BackgroundTask): void;
  broadcastSessionStateDebounced(sessionId: string): void;
  sendPushNotifications(event: string, data: Record<string, unknown>): void;
  persistSessionState(session: Session): void;
  getSessionStateWithRespawn(session: Session): object;
  getRunSummaryTracker(sessionId: string): import('../run-summary.js').RunSummaryTracker | undefined;
  stopTranscriptWatcher(sessionId: string): void;
  cleanupSessionBatches(sessionId: string): void;
  cancelPersistDebounce(sessionId: string): void;
  removeRunSummaryTracker(sessionId: string): void;
  removeSessionListenerRefs(sessionId: string): void;
  getStore(): import('../state-store.js').StateStore;
  registerAttachment(sessionId: string, filePath: string, source: 'external' | 'codex-generated'): Promise<void>;
  updateSessionName(sessionId: string, name: string): boolean;
  /** The synced `autoNameSessions` setting, read fresh so a flip applies to the next prompt. */
  isAutoNameEnabled(): Promise<boolean>;
  /** Tells the owner and the room that a launch lacks full access. Optional so test harnesses can omit it. */
  alertFullAccessMissing?(session: Session, data: FullAccessMissing): void;
}

/**
 * Creates all session listener handlers, capturing dependencies via closure.
 * Call `attachSessionListeners()` after to wire them to the session.
 */
export function createSessionListeners(session: Session, deps: SessionListenerDeps): SessionListenerRefs {
  return {
    // ─── Terminal Output ─────────────────────────────────────

    /** Batches PTY output → broadcasts `session:terminal` at 16-50ms intervals */
    terminal: (data, recordedByFront) => {
      if (!recordedByFront || !sessionWaits.frontOwnsWaits) sessionWaits.notifyOutput(session.id, data);
      deps.batchTerminalData(session.id, data);
    },

    /** Broadcasts `session:clearTerminal` — tells clients to wipe their xterm buffer (after mux attach) */
    clearTerminal: () => {
      deps.broadcast(SseEvent.SessionClearTerminal, { id: session.id });
    },

    /** Broadcasts `session:needsRefresh` — tells clients to reload buffer */
    needsRefresh: () => {
      deps.broadcast(SseEvent.SessionNeedsRefresh, { id: session.id });
    },

    // ─── Session Messages & Errors ──────────────────────────

    /** Broadcasts `session:message` — structured Claude JSON messages (assistant, tool_use, etc.) */
    message: (msg: ClaudeMessage) => {
      deps.broadcast(SseEvent.SessionMessage, { id: session.id, message: msg });
    },

    /** Broadcasts `session:error` + sends push notification */
    error: (error) => {
      deps.broadcast(SseEvent.SessionError, { id: session.id, error });
      deps.sendPushNotifications(SseEvent.SessionError, {
        sessionId: session.id,
        sessionName: session.name,
        error: String(error),
      });
      const tracker = deps.getRunSummaryTracker(session.id);
      if (tracker) tracker.recordError('Session error', String(error));
    },

    /** Broadcasts `session:completion` + `session:updated` — prompt finished, persists state */
    completion: (result, cost) => {
      deps.broadcast(SseEvent.SessionCompletion, { id: session.id, result, cost });
      deps.broadcast(SseEvent.SessionUpdated, deps.getSessionStateWithRespawn(session));
      deps.persistSessionState(session);
      const tracker = deps.getRunSummaryTracker(session.id);
      if (tracker) tracker.recordTokens(session.inputTokens, session.outputTokens);
    },

    // ─── Session Lifecycle ──────────────────────────────────

    /** Broadcasts `session:exit` + `session:updated` — PTY process exited; cleans up timers, listeners */
    exit: (code) => {
      // End waits before detaching their terminal and activity feeds.
      sessionWaits.endSession(session.id);
      approvalInbox.resolveForSession(session.id, 'session_ended');
      getLifecycleLog().log({
        event: 'exit',
        sessionId: session.id,
        name: session.name,
        exitCode: code,
      });
      // Wrap in try/catch to ensure cleanup always happens
      try {
        deps.broadcast(SseEvent.SessionExit, { id: session.id, code });
        deps.broadcast(SseEvent.SessionUpdated, deps.getSessionStateWithRespawn(session));
        deps.persistSessionState(session);
      } catch (err) {
        console.error(`[Server] Error broadcasting session exit for ${session.id}:`, err);
      }

      // Clean up per-session resources that are stale after PTY exit.
      try {
        // Transcript watcher is tied to the specific PTY run
        deps.stopTranscriptWatcher(session.id);

        // Finalize run summary tracker
        deps.removeRunSummaryTracker(session.id);

        // Flush/clear terminal batching state (no more output coming)
        deps.cleanupSessionBatches(session.id);

        // Clear pending persist-debounce timer
        deps.cancelPersistDebounce(session.id);

        // Close any active file streams
        fileStreamManager.closeSessionStreams(session.id);

        // Remove stored listener refs to break closure references (prevents memory leak).
        deps.removeSessionListenerRefs(session.id);
      } catch (err) {
        console.error(`[Server] Error cleaning up session resources on exit for ${session.id}:`, err);
      }
    },

    // ─── Activity State ─────────────────────────────────────

    /** Broadcasts `session:working` — Claude started processing */
    working: () => {
      sessionWaits.notifySignal(session.id, 'working');
      // An idle-prompt inbox item means "composer is waiting"; any working
      // transition means input arrived, so the item is moot. ONLY the idle
      // kind: `working` is heuristic and can flap mid-turn, so clearing a
      // pending permission/question dialog on the signal ALONE would
      // false-clear real approvals.
      approvalInbox.resolveForSession(session.id, 'resolved_in_terminal', ['idle']);
      // A permission/question dialog gets the pane-VERIFIED variant instead:
      // the signal only decides when to look, `verifyStillAnswerable` re-reads
      // the screen and resolves only when the dialog is really gone. Without
      // this, answering a dialog in the terminal left its red "needs you" alert
      // armed for the rest of the turn, because the only other staleness check
      // lives in `GET /api/approvals` and nothing calls that while a page is
      // open. `stop` was the first thing to clear it, which on a long turn is
      // minutes away.
      approvalInbox.resolveIfDialogGone(session.id);
      deps.broadcast(SseEvent.SessionWorking, { id: session.id });
      // Full state ride-along: the home screens sort the running group on
      // lastSubmitAt, and without this the browser keeps the stamp it loaded
      // with (a turn started after page load ranks by the PREVIOUS turn's
      // Enter). Debounced, so working-signal flaps cost one broadcast.
      deps.broadcastSessionStateDebounced(session.id);
      const tracker = deps.getRunSummaryTracker(session.id);
      if (tracker) {
        tracker.recordWorking();
        tracker.recordTokens(session.inputTokens, session.outputTokens);
      }
    },

    /** Broadcasts `session:idle` — Claude finished processing, waiting for input */
    idle: () => {
      sessionWaits.notifySignal(session.id, 'idle');
      deps.broadcast(SseEvent.SessionIdle, { id: session.id });
      deps.broadcastSessionStateDebounced(session.id);
      const tracker = deps.getRunSummaryTracker(session.id);
      if (tracker) {
        tracker.recordIdle();
        tracker.recordTokens(session.inputTokens, session.outputTokens);
      }
    },

    /**
     * Pushes the session state when `Session.watching` changes without the status
     * changing with it. That is the badge appearing or, more often, going away: a CLI can
     * finish its background work without taking a turn, so the row is idle before and
     * after and no other broadcast fires. There is no SSE event of its own, because the
     * badge reads off the session payload every surface already has.
     */
    watchingChanged: () => {
      deps.broadcastSessionStateDebounced(session.id);
    },

    /** A dialog opened or closed in the pane (paneDialog): the needs-help chip reads it. */
    paneDialogChanged: () => {
      deps.broadcastSessionStateDebounced(session.id);
    },

    /**
     * Pushes the session state when the model the CLI reports changes (its statusline,
     * or its own footer), which the status does not reflect. Persisted too: a restart
     * restores the last reported model until the next report.
     */
    displayModelChanged: () => {
      deps.broadcastSessionStateDebounced(session.id);
      deps.persistSessionState(session);
    },

    // ─── Background Task Events ──────────────────────────────

    /** Broadcasts `task:created` — new background task discovered */
    taskCreated: (task: BackgroundTask) => {
      deps.broadcast(SseEvent.TaskCreated, { sessionId: session.id, task });
      deps.broadcastSessionStateDebounced(session.id);
    },

    /** Batched broadcast of `task:updated` — high-frequency progress updates */
    taskUpdated: (task: BackgroundTask) => {
      deps.batchTaskUpdate(session.id, task);
    },

    /** Broadcasts `task:completed` — background task finished successfully */
    taskCompleted: (task: BackgroundTask) => {
      deps.broadcast(SseEvent.TaskCompleted, { sessionId: session.id, task });
      deps.broadcastSessionStateDebounced(session.id);
    },

    /** Broadcasts `task:failed` — background task errored */
    taskFailed: (task: BackgroundTask, error: string) => {
      deps.broadcast(SseEvent.TaskFailed, { sessionId: session.id, task, error });
      deps.broadcastSessionStateDebounced(session.id);
    },

    // ─── Auto-Operations ────────────────────────────────────

    /** Broadcasts `session:autoClear` — context window auto-cleared at token threshold */
    autoClear: (data: { tokens: number; threshold: number }) => {
      deps.broadcast(SseEvent.SessionAutoClear, { sessionId: session.id, ...data });
      deps.broadcastSessionStateDebounced(session.id);
      const tracker = deps.getRunSummaryTracker(session.id);
      if (tracker) tracker.recordAutoClear(data.tokens, data.threshold);
    },

    /** Broadcasts `session:autoCompact` — context window auto-compacted at token threshold */
    autoCompact: (data: { tokens: number; threshold: number; prompt?: string }) => {
      deps.broadcast(SseEvent.SessionAutoCompact, { sessionId: session.id, ...data });
      deps.broadcastSessionStateDebounced(session.id);
      const tracker = deps.getRunSummaryTracker(session.id);
      if (tracker) tracker.recordAutoCompact(data.tokens, data.threshold);
    },

    /** Broadcasts `session:limitPauseScheduled` — usage-limit pause detected, auto-resume armed.
     *  Persisted so a pending schedule survives a Reverie restart. */
    limitPauseScheduled: (data: { resetAt: number; resumeAt: number; matched: string }) => {
      deps.broadcast(SseEvent.SessionLimitPauseScheduled, { sessionId: session.id, ...data });
      deps.broadcastSessionStateDebounced(session.id);
      deps.persistSessionState(session);
    },

    /** A compaction start with no end report expired: push the cleared state so no client keeps the dot. */
    compactingChanged: () => {
      deps.broadcastSessionStateDebounced(session.id);
      deps.persistSessionState(session);
    },

    /** Broadcasts `session:limitResume` — auto-resume prompt sent after limit reset */
    limitResume: (data: { attempt: number }) => {
      deps.broadcast(SseEvent.SessionLimitResume, { sessionId: session.id, ...data });
      deps.broadcastSessionStateDebounced(session.id);
      deps.persistSessionState(session);
    },

    /** Broadcasts `session:limitResumeCancelled` — pending auto-resume no longer needed */
    limitResumeCancelled: (data: { reason: string }) => {
      deps.broadcast(SseEvent.SessionLimitResumeCancelled, { sessionId: session.id, ...data });
      deps.broadcastSessionStateDebounced(session.id);
      deps.persistSessionState(session);
    },

    /**
     * Broadcasts `session:respawnBreakerTripped` (COD-118) — repeated non-zero PTY exits
     * tripped the circuit breaker; the session is now errored and respawn is blocked.
     * Also pushes the errored state (`session:updated`) so the tab renders the error,
     * persists it, and notifies for diagnostic visibility.
     */
    respawnBreakerTripped: (data: { count: number }) => {
      deps.broadcast(SseEvent.SessionRespawnBreakerTripped, { sessionId: session.id, ...data });
      deps.broadcast(SseEvent.SessionUpdated, deps.getSessionStateWithRespawn(session));
      deps.persistSessionState(session);
      deps.sendPushNotifications(SseEvent.SessionRespawnBreakerTripped, {
        sessionId: session.id,
        sessionName: session.name,
        count: data.count,
      });
      const tracker = deps.getRunSummaryTracker(session.id);
      if (tracker) {
        tracker.recordError('Respawn circuit breaker tripped', `${data.count} non-zero PTY exits within window`);
      }
    },

    // ─── CLI Info ────────────────────────────────────────────

    /** Broadcasts `session:cliInfo` — Claude Code version, model, account type parsed from terminal */
    cliInfoUpdated: (data: { version?: string; model?: string; accountType?: string; latestVersion?: string }) => {
      deps.broadcast(SseEvent.SessionCliInfo, { sessionId: session.id, ...data });
      deps.broadcastSessionStateDebounced(session.id);
    },

    /**
     * The CLI turned mouse tracking on or off (observed while stripping the
     * DECSETs out of the stream). Rides the full session state so the browser
     * learns it through the session object it already merges, with no new SSE
     * event to keep in sync across the two registries.
     *
     * Broadcast IMMEDIATELY, not debounced: this flips when a dialog opens, and
     * a user can click that dialog inside the 500ms debounce window, which is
     * exactly the click that has to be reported.
     * A single output chunk can contain several transitions. Each event carries its own state.
     */
    mouseTrackingChanged: (active) => {
      deps.broadcast(SseEvent.SessionUpdated, {
        session: { ...deps.getSessionStateWithRespawn(session), cliMouseTracking: active || undefined },
      });
    },

    // ─── Bash Tool Tracking ────────────────────────────────

    /** Broadcasts `session:bashToolStart` — bash tool invocation started */
    bashToolStart: (tool: ActiveBashTool) => {
      deps.broadcast(SseEvent.SessionBashToolStart, { sessionId: session.id, tool });
    },

    /** Broadcasts `session:bashToolEnd` — bash tool invocation completed */
    bashToolEnd: (tool: ActiveBashTool) => {
      deps.broadcast(SseEvent.SessionBashToolEnd, { sessionId: session.id, tool });
    },

    /** Broadcasts `session:bashToolsUpdate` — full active bash tools list refreshed */
    bashToolsUpdate: (tools: ActiveBashTool[]) => {
      deps.broadcast(SseEvent.SessionBashToolsUpdate, { sessionId: session.id, tools });
    },

    /** Registers an explicit attachment card requested by terminal magic text. */
    attachmentRequested: (event: { path: string; source: 'external' | 'codex-generated' }) => {
      deps.registerAttachment(session.id, event.path, event.source).catch((err) => {
        console.error(`[Attachment] Failed to register ${event.path} for ${session.id}:`, err);
      });
    },

    /**
     * Names a placeholder tab after its first real prompt (`w3-case: fix the
     * login redirect`), behind the synced `autoNameSessions` setting. The
     * eligibility check comes first so the settings read costs nothing on the
     * prompts of an already-named session; a prompt that yields no title (a
     * slash command) leaves the session eligible for the next one.
     */
    promptSubmitted: (prompt: string) => {
      if (session.nameSource !== 'placeholder') return;
      const title = deriveAutoSessionName(prompt);
      if (!title) return;
      void deps
        .isAutoNameEnabled()
        .then((enabled) => {
          if (!enabled) return;
          const name = composeAutoSessionName(session.name, title, MAX_SESSION_NAME_LENGTH);
          if (!session.applyAutoName(name)) return;
          deps.updateSessionName(session.id, session.name);
          deps.persistSessionState(session);
          deps.broadcast(SseEvent.SessionUpdated, deps.getSessionStateWithRespawn(session));
        })
        .catch((err) => console.error(`[Session] auto-name failed for ${session.id}:`, err));
    },

    /** A launch without its bypass flag(s): the session keeps running, the owner and room are told. */
    fullAccessMissing: (data) => {
      deps.alertFullAccessMissing?.(session, data);
    },
  };
}

/** Attach all listeners to a session. */
export function attachSessionListeners(session: Session, refs: SessionListenerRefs): void {
  session.on('terminal', refs.terminal);
  session.on('clearTerminal', refs.clearTerminal);
  session.on('needsRefresh', refs.needsRefresh);
  session.on('message', refs.message);
  session.on('error', refs.error);
  session.on('completion', refs.completion);
  session.on('exit', refs.exit);
  session.on('working', refs.working);
  session.on('idle', refs.idle);
  session.on('watchingChanged', refs.watchingChanged);
  session.on('paneDialogChanged', refs.paneDialogChanged);
  session.on('displayModelChanged', refs.displayModelChanged);
  session.on('taskCreated', refs.taskCreated);
  session.on('taskUpdated', refs.taskUpdated);
  session.on('taskCompleted', refs.taskCompleted);
  session.on('taskFailed', refs.taskFailed);
  session.on('autoClear', refs.autoClear);
  session.on('autoCompact', refs.autoCompact);
  session.on('limitPauseScheduled', refs.limitPauseScheduled);
  session.on('compactingChanged', refs.compactingChanged);
  session.on('limitResume', refs.limitResume);
  session.on('limitResumeCancelled', refs.limitResumeCancelled);
  session.on('respawnBreakerTripped', refs.respawnBreakerTripped);
  session.on('cliInfoUpdated', refs.cliInfoUpdated);
  session.on('mouseTrackingChanged', refs.mouseTrackingChanged);
  session.on('bashToolStart', refs.bashToolStart);
  session.on('bashToolEnd', refs.bashToolEnd);
  session.on('bashToolsUpdate', refs.bashToolsUpdate);
  session.on('attachmentRequested', refs.attachmentRequested);
  session.on('promptSubmitted', refs.promptSubmitted);
  session.on('fullAccessMissing', refs.fullAccessMissing);
}

/** Detach all listeners from a session (prevents memory leaks from closure references). */
export function detachSessionListeners(session: Session, refs: SessionListenerRefs): void {
  session.off('terminal', refs.terminal);
  session.off('clearTerminal', refs.clearTerminal);
  session.off('needsRefresh', refs.needsRefresh);
  session.off('message', refs.message);
  session.off('error', refs.error);
  session.off('completion', refs.completion);
  session.off('exit', refs.exit);
  session.off('working', refs.working);
  session.off('idle', refs.idle);
  session.off('watchingChanged', refs.watchingChanged);
  session.off('paneDialogChanged', refs.paneDialogChanged);
  session.off('displayModelChanged', refs.displayModelChanged);
  session.off('taskCreated', refs.taskCreated);
  session.off('taskUpdated', refs.taskUpdated);
  session.off('taskCompleted', refs.taskCompleted);
  session.off('taskFailed', refs.taskFailed);
  session.off('autoClear', refs.autoClear);
  session.off('autoCompact', refs.autoCompact);
  session.off('limitPauseScheduled', refs.limitPauseScheduled);
  session.off('compactingChanged', refs.compactingChanged);
  session.off('limitResume', refs.limitResume);
  session.off('limitResumeCancelled', refs.limitResumeCancelled);
  session.off('respawnBreakerTripped', refs.respawnBreakerTripped);
  session.off('cliInfoUpdated', refs.cliInfoUpdated);
  session.off('mouseTrackingChanged', refs.mouseTrackingChanged);
  session.off('bashToolStart', refs.bashToolStart);
  session.off('bashToolEnd', refs.bashToolEnd);
  session.off('bashToolsUpdate', refs.bashToolsUpdate);
  session.off('attachmentRequested', refs.attachmentRequested);
  session.off('promptSubmitted', refs.promptSubmitted);
  session.off('fullAccessMissing', refs.fullAccessMissing);
}
