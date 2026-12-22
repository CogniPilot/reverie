import {sessionProviderLeaseCurrent} from '../../session-provider-lease.js';
/**
 * @fileoverview Hook event route.
 * Receives Claude Code hook events and broadcasts to SSE clients.
 * The server authenticates the callback before applying a provider observation.
 * Prompt events (permission_prompt / elicitation_dialog / idle_prompt) also
 * open Approvals Inbox items; stop and the elicitation-closed events clear
 * them (see web/approval-inbox.ts and docs/approvals-inbox-plan.md).
 */

import { FastifyInstance, type FastifyReply, type FastifyRequest } from 'fastify';
import { usesManagedHookWake, type ChatroomDelivery } from '../../chatroom-delivery.js';
import { dockerWorkerIdentityOf } from '../../docker-worker-identity.js';
import type { Session } from '../../session.js';
import { ApiErrorCode, createErrorResponse } from '../../types.js';
import { isValidWorkingDir } from '../schemas.js';
import { sanitizeHookData, invalidBody, persistAndBroadcastSession } from '../route-helpers.js';
import { readProviderHookReport } from '../../provider-hook-report.js';
import { persistDockerCaseClaudeSessionId } from '../../docker-hosts.js';
import { getDataDir } from '../../config/instance.js';
import { getCli } from '../../config/cli-registry/registry.js';
import { nativeOffice } from '../../owner-auth/native-module.js';
import { sessionWaits, hooksAvailableForMode, sessionHookOptions } from '../session-wait-registry.js';
import { approvalInbox } from '../approval-inbox.js';
import type { SessionPort, EventPort, ConfigPort, InfraPort } from '../ports/index.js';

/**
 * Last DeepSeek status-bridge sequence number seen per session.
 *
 * The Herdr contract the dsh TUI speaks stamps every report with `--seq <n>`
 * and RETRIES failed deliveries with backoff — so a stale report can land
 * AFTER a newer one, and applying it in arrival order resolves an approval
 * with a retried `working` while the harness sits blocked, or releases a wait
 * with a retried `idle` mid-turn. A report whose seq is not newer than the
 * last accepted one is dropped, but only inside a short window: the TUI's
 * retry backoff is seconds, so a LOWER seq arriving after the window is a
 * restarted TUI's fresh numbering (same pane, new generation), not a stale
 * retry, and must be accepted. Insertion-order eviction bounds the map.
 */
let supervisedReports: InstanceType<ReturnType<typeof nativeOffice>['OfficeSupervisedHookReports']> | undefined;

const CALLBACK_OUTCOME = 'x-reverie-provider-callback';
type HookWake = Awaited<ReturnType<ChatroomDelivery['waitForHookWake']>>;

function acknowledge(req: FastifyRequest, reply: FastifyReply, wake?: HookWake) {
  if (process.env.REVERIE_FRONT_CHILD === '1' && req.headers[CALLBACK_OUTCOME] === 'project')
    return reply.code(204).header(CALLBACK_OUTCOME, wake ?? 'observed').send();
  return wake === undefined ? {} : { success: true, data: wake };
}

export function registerHookEventRoutes(
  app: FastifyInstance,
  ctx: SessionPort & EventPort & ConfigPort & InfraPort,
  delivery?: () => ChatroomDelivery | undefined
): void {
  app.post('/api/hook-event', async (req, reply) => {
    const report = readProviderHookReport(req.body);
    if (typeof report === 'string') invalidBody(report);
    const { event, sessionId, data } = report;
    if (!ctx.sessions.has(sessionId)) {
      return createErrorResponse(ApiErrorCode.NOT_FOUND, 'Session not found');
    }

    const waitSession = ctx.sessions.get(sessionId)!;
    if (event === 'chat_wake')
      return acknowledge(req, reply,
        await chatWake(req, reply, waitSession, () => ctx.sessions.get(sessionId) === waitSession, delivery?.()));
    const admission = waitSession.admitHookReport(req.headers['x-reverie-hook-generation']);
    // Matching reports received before start settlement are deliberately dropped.
    // They cannot prove loaded configuration, readiness, or completion. In
    // particular, fenced/failed/stopped starts never fall back to legacy effects.
    if (admission === 'refused' || admission === 'preparing') return acknowledge(req, reply);
    const originalProviderLease = waitSession.captureApprovalProviderLease(() => ctx.sessions.get(sessionId) === waitSession);
    const currentReport = () => sessionProviderLeaseCurrent(originalProviderLease, waitSession);
    if (!currentReport()) return acknowledge(req, reply);
    const reportHooksAvailable = admission === 'legacy-attachment'
      ? hooksAvailableForMode(waitSession.mode)
      : hooksAvailableForMode(waitSession.mode, sessionHookOptions(waitSession));

    // DeepSeek status-bridge ordering: drop a stale retried report. Success
    // rather than an error, so the shim exits 0
    // and the TUI does not keep retrying a report that will stay stale.
    if (data && data.source === 'dsh-status-shim' && typeof data.seq === 'number') {
      supervisedReports ??= new (nativeOffice().OfficeSupervisedHookReports)();
      if (!supervisedReports.admit(sessionId, data.seq, Date.now())) return acknowledge(req, reply);
    }

    // Native effect selection and current-start evidence gate wait signals.
    // The attachment lane also checks which terminal may publish the report.
    const effects = nativeOffice().officeProviderHookEffects(admission, event, reportHooksAvailable);
    const signal = effects.signal;
    if ((signal === 'stop' || signal === 'blocked') && currentReport() && !waitSession.notifyAttachedHook(signal))
      sessionWaits.notifySignal(sessionId, signal);
    if (effects.compaction && waitSession.noteCompaction(effects.compaction)) {
      persistAndBroadcastSession(ctx, waitSession);
    }

    if (!currentReport()) return acknowledge(req, reply);
    // Start transcript watching if transcript_path is provided and safe
    if (data && 'transcript_path' in data) {
      const transcriptPath = String(data.transcript_path);
      if (transcriptPath && isValidWorkingDir(transcriptPath)) {
        ctx.startTranscriptWatcher(sessionId, transcriptPath);
      }
    }

    if (!currentReport()) return acknowledge(req, reply);
    // Sync Claude's current conversation id. Interactive PTY mode never emits
    // `session_id` on stdout, so hooks are the only reliable way to learn that
    // the user ran `/clear` (which spins up a new conversation jsonl).
    let conversationChanged = false;
    if (data && typeof data.session_id === 'string' && data.session_id) {
      // FIRST-HAND: this payload came from the CLI process itself and reached us
      // because the pane's own $REVERIE_SESSION_ID addressed it. No cwd, no
      // timestamp, nothing a sibling pane on the same folder could win — so the
      // response viewer can stop guessing entirely (see
      // resolveActiveClaudeSessionIdFromHistory).
      const change = waitSession.adoptClaudeSessionId(data.session_id, { firstHand: true });
      if (event === 'prompt_submitted') {
        // Repairs `lastSubmitAt` for a pane driven straight from tmux: it was
        // bumped only by input that flowed through Reverie's own write path, so
        // it read 0 forever for those panes and every consumer of "when did this
        // pane last submit" silently degraded.
        waitSession.markPromptSubmitted();
      }
      // The CLI itself reports a conversation that is not the one it was on: a fresh launch, `/clear`, or a switch to
      // another conversation. Its context is new, so it is told to reread the rules room (assignment-goal-service.ts).
      if (change.tailChanged) waitSession.noteContextReset('new-conversation');
      // Persist when the conversation actually moved: `/clear` emits no
      // completion event, so without this the successor id is lost on restart
      // and recovery falls back to the launch conversation.
      conversationChanged = change.recordChanged;
      if (conversationChanged) ctx.persistSessionState(waitSession);
      // Docker sessions: keep the case's resume seed following the LIVE
      // conversation (post-/clear id switches), so a container stop/reboot
      // relaunch resumes the right transcript.
      if (waitSession.docker && change.idChanged) {
        void persistDockerCaseClaudeSessionId(
          getDataDir(),
          waitSession.docker.containerName,
          data.session_id
        ).catch(() => {});
      }
    }

    if (!currentReport()) return acknowledge(req, reply);
    // Sanitize forwarded data: only include known safe fields, limit size
    const safeData = sanitizeHookData(data);
    const session = ctx.sessions.get(sessionId);
    const sessionName = session?.name ?? sessionId.slice(0, 8);

    // Approvals Inbox: prompt events open an item, dialog-closed/stop events
    // clear it. Mode-gated like the wait signals above (hook events carry no
    // identity beyond the shared per-instance secret, so a prompt claimed for a
    // session that can never show one must not create an answerable item).
    let approvalId: string | undefined;
    // Set when the item opened ALREADY acknowledged, which today means the session is
    // watching work it started itself. It rides the broadcast so a live page declines to
    // arm the alert (a reloading page learns the same thing from `acknowledgedAt` when it
    // seeds from /api/approvals), and it suppresses the push: an alert nobody can answer
    // is worth even less on a phone than in a tab.
    let acknowledgedReason: string | undefined;
    const approvalKind = effects.prompt;
    if (session && reportHooksAvailable) {
      if (approvalKind) {
        const toolInput =
          safeData.tool_input && typeof safeData.tool_input === 'object'
            ? (safeData.tool_input as Record<string, unknown>)
            : undefined;
        const toolSummary = toolInput
          ? [toolInput.command, toolInput.file_path, toolInput.description].find((v) => typeof v === 'string')
          : undefined;
        const item = approvalInbox.notePrompt({
          providerLease: originalProviderLease,
          sessionId,
          sessionName,
          kind: approvalKind,
          toolName: typeof safeData.tool_name === 'string' ? safeData.tool_name : undefined,
          toolSummary: typeof toolSummary === 'string' ? toolSummary : undefined,
          message: typeof safeData.message === 'string' ? safeData.message : undefined,
          cwd: typeof safeData.cwd === 'string' ? safeData.cwd : undefined,
          // Supervised-hook CLIs (DeepSeek Harness): dialog keystrokes are unverifiable,
          // so the item is an alert — answer in the terminal. Capability-gated, not by
          // mode id, so a future supervised CLI inherits the same shape.
          answerInTerminal: getCli(session.mode)?.capabilities.hooks === 'supervised',
          // What the pane says is still running in the background. An idle prompt from a
          // session that is watching its own work opens acknowledged, so it never arms an
          // alert nobody can answer; notePrompt() carries the whole reasoning.
          watching: session.watching,
          // Visible tmux frame first (it IS the dialog); raw byte-buffer tail as
          // the fallback for direct-PTY sessions and the no-op test mux.
          capture: () => {
            const muxName = session.muxName;
            const frame = muxName ? ctx.mux.capturePaneText?.(muxName) : null;
            return frame ?? session.terminalBuffer.slice(-8192) ?? null;
          },
        });
        if (!item) return acknowledge(req, reply);
        approvalId = item.id;
        acknowledgedReason = item.acknowledgedReason;
      } else if (effects.clearsPrompt) {
        approvalInbox.resolveForSession(sessionId, 'resolved_in_terminal');
      }
    }

    ctx.broadcast(`hook:${event}`, {
      sessionId,
      timestamp: Date.now(),
      ...safeData,
      ...(approvalId && { approvalId }),
      ...(acknowledgedReason && { acknowledgedReason }),
    });
    // Full state ride-along, same shape as the working/idle handlers: the home
    // screens rank the blocked group on lastActivityAt, and without this a
    // permission prompt raised after page load kept ranking by whatever stamp
    // the browser loaded with. Debounced, so a hook burst costs one broadcast.
    ctx.broadcastSessionStateDebounced(sessionId);

    // Send push notifications for hook events. Push Approve/Deny actions ride
    // on approvalId, and the answer route refuses keystrokes for dsh dialogs
    // (third-party TUI, unmeasured contract) — so a dsh push stays a plain
    // notification instead of offering buttons whose answer would be refused.
    // Nothing to push for a prompt that opened acknowledged: the agent is waiting for its
    // own monitor or backgrounded shell, and a phone buzzing about it is the same false
    // alarm as the tab alert, delivered where it is hardest to ignore.
    if (!acknowledgedReason) {
      ctx.sendPushNotifications(`hook:${event}`, {
        sessionId,
        sessionName,
        ...safeData,
        // Supervised-hook CLIs answer in the terminal: omit approvalId so push
        // cannot offer Approve/Deny that the answer route would refuse.
        ...(approvalId && session && getCli(session.mode)?.capabilities.hooks !== 'supervised' && { approvalId }),
      });
    }

    // Track in run summary. `prompt_submitted` fires on EVERY prompt of every
    // Claude pane; only the ones where the conversation actually moved (a /clear
    // successor) carry information, and recording the rest would push a row into
    // the Summary timeline and /api/search per turn and evict useful rows from
    // the 1000-event FIFO (#367 merge-time fix).
    const summaryTracker = ctx.runSummaryTrackers.get(sessionId);
    if (summaryTracker && (event !== 'prompt_submitted' || conversationChanged)) {
      summaryTracker.recordHookEvent(event, safeData);
    }

    return acknowledge(req, reply);
  });
}

async function chatWake(
  req: FastifyRequest,
  reply: FastifyReply,
  session: Session,
  sessionCurrent: () => boolean,
  delivery?: ChatroomDelivery
): Promise<HookWake> {
  const worker = dockerWorkerIdentityOf(req);
  const generation = req.headers['x-reverie-hook-generation'];
  if (!delivery || !worker || worker.sessionId !== session.id || !usesManagedHookWake(session) ||
      typeof generation !== 'string')
    return 'closed';
  const current = () => sessionCurrent() && session.admitHookReport(generation) === 'current';
  if (!current()) {
    return session.admitHookReport(generation) === 'preparing' ? 'wait' : 'closed';
  }
  const abort = new AbortController();
  const close = () => abort.abort();
  reply.raw.once('close', close);
  if (reply.raw.destroyed) close();
  try {
    return await delivery.waitForHookWake(session, generation, current, () => dockerWorkerIdentityOf(req) === worker, abort.signal);
  } finally {
    reply.raw.removeListener('close', close);
  }
}
