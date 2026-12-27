import { sessionProviderLeaseCurrent } from '../../session-provider-lease.js';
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
import { sessionWaits } from '../session-wait-registry.js';
import { approvalInbox } from '../approval-inbox.js';
import type { SessionPort, EventPort, ConfigPort, InfraPort } from '../ports/index.js';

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
    const session = ctx.sessions.get(sessionId);
    if (!session) return createErrorResponse(ApiErrorCode.NOT_FOUND, 'Session not found');
    const current = () => ctx.sessions.get(sessionId) === session;
    if (event === 'chat_wake')
      return acknowledge(req, reply, await chatWake(req, reply, session, current, delivery?.()));

    // A refused, preparing or retried report is acknowledged without effects.
    const accepted = session.acceptHookReport(report, req.headers['x-reverie-hook-generation'], current);
    if (!accepted) return acknowledge(req, reply);
    const { lease, effects } = accepted;
    const currentReport = () => sessionProviderLeaseCurrent(lease, session);
    if (!currentReport()) return acknowledge(req, reply);
    const signal = effects.signal;
    if (signal && !session.notifyAttachedHook(signal) && currentReport())
      sessionWaits.notifySignal(sessionId, signal);
    if (!currentReport()) return acknowledge(req, reply);
    if (effects.compaction && session.noteCompaction(effects.compaction)) {
      persistAndBroadcastSession(ctx, session, currentReport);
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
    const conversationId = typeof data?.session_id === 'string' ? data.session_id : undefined;
    const conversation = session.observeProviderHookConversation(event, conversationId);
    if (!currentReport()) return acknowledge(req, reply);
    if (conversation.recordChanged) ctx.persistSessionState(session);
    if (currentReport() && session.docker && conversationId && conversation.idChanged) {
      void persistDockerCaseClaudeSessionId(
        getDataDir(),
        session.docker.containerName,
        conversationId,
      ).catch(() => {});
    }

    if (!currentReport()) return acknowledge(req, reply);
    // Sanitize forwarded data: only include known safe fields, limit size
    const safeData = sanitizeHookData(data);
    const sessionName = session.name ?? sessionId.slice(0, 8);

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
    if (approvalKind) {
      const toolInput =
        safeData.tool_input && typeof safeData.tool_input === 'object'
          ? (safeData.tool_input as Record<string, unknown>)
          : undefined;
      const toolSummary = toolInput
        ? [toolInput.command, toolInput.file_path, toolInput.description].find((v) => typeof v === 'string')
        : undefined;
      const item = approvalInbox.notePrompt({
        providerLease: lease,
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
        answerInTerminal: effects.answerInTerminal,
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

    if (!currentReport()) return acknowledge(req, reply);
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
    if (!currentReport()) return acknowledge(req, reply);
    ctx.broadcastSessionStateDebounced(sessionId);

    // Send push notifications for hook events. Push Approve/Deny actions ride
    // on approvalId, and the answer route refuses keystrokes for dsh dialogs
    // (third-party TUI, unmeasured contract) — so a dsh push stays a plain
    // notification instead of offering buttons whose answer would be refused.
    // Nothing to push for a prompt that opened acknowledged: the agent is waiting for its
    // own monitor or backgrounded shell, and a phone buzzing about it is the same false
    // alarm as the tab alert, delivered where it is hardest to ignore.
    if (!acknowledgedReason && currentReport()) {
      ctx.sendPushNotifications(`hook:${event}`, {
        sessionId,
        sessionName,
        ...safeData,
        // Supervised-hook CLIs answer in the terminal: omit approvalId so push
        // cannot offer Approve/Deny that the answer route would refuse.
        ...(approvalId && !effects.answerInTerminal && { approvalId }),
      });
    }

    if (conversation.recordSummary && currentReport()) {
      ctx.runSummaryTrackers.get(sessionId)?.recordHookEvent(event, safeData);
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
  if (!delivery || !worker || worker.sessionId !== session.id || !usesManagedHookWake(session) ||
      !sessionCurrent())
    return 'closed';
  const admission = session.admitManagedHookPoll(req.headers['x-reverie-hook-generation']);
  if (admission.status !== 'open') return admission.status;
  const { lease } = admission;
  const current = () => sessionCurrent() && session.managedHookPollCurrent(lease);
  const abort = new AbortController();
  const close = () => abort.abort();
  reply.raw.once('close', close);
  if (reply.raw.destroyed) close();
  try {
    return await delivery.waitForHookWake(session, lease.generation, current, () => dockerWorkerIdentityOf(req) === worker, abort.signal);
  } finally {
    reply.raw.removeListener('close', close);
  }
}
