import { displayTimeZone } from '../../display-time.js';
import { NO_OWNER, type OwnerVerifier } from '../../owner-auth/marks.js';
/**
 * @fileoverview Plans: subscription accounts paced against their weekly windows.
 *
 * - `GET /api/plans`: every account (Reverie profiles and `acct` accounts) with login
 *   state, 5-hour and weekly usage, the weekly window, elapsed percent, pace, burn rate,
 *   projected end-of-week usage, the sessions on it, the orchestrator mark and a
 *   recommendation (push / steady / ease / stop / login), plus the local GPU.
 * - `POST /api/plans/suggest {provider?}`: the account a new session should use (most
 *   headroom by pace) and how to launch on it, as the same `subscriptionProfileId` and
 *   `envOverrides` the Run menu and `acct spawn` already send to `POST /api/sessions`.
 *
 * Signing an account in (`/api/plans/accounts/:id/login`, `/api/plans/login-all` and
 * `/api/plans/logins/:loginId`) is answered by the Rust Office, which holds the sign-ins.
 *
 * Admin-only in multi-user mode, like the subscription profiles they build on.
 */
import type { FastifyInstance, FastifyReply, FastifyRequest } from 'fastify';
import { z } from 'zod';
import { ApiErrorCode, createErrorResponse } from '../../types.js';
import type { PlanService } from '../../plan-accounts.js';
import { nativeOffice } from '../../owner-auth/native-module.js';
import { isAdmin, ownerFor, parseBody } from '../route-helpers.js';

/** Who an agent caller is, for the read-only scoping of `GET /api/plans`. */
export interface PlansScope {
  /** The live session this request speaks as (X-Reverie-Parent-Session), undefined when it does not resolve. */
  callerSession(req: FastifyRequest): string | undefined;
  timeZone?(owner: string | undefined): string | undefined;
  /** Does this session hold plans.view_all (Admin, or Lead of a live room)? It sees every account. */
  canViewAll(sessionId: string): boolean;
}

const SuggestSchema = z.object({ provider: z.enum(['anthropic', 'openai']).optional() }).strict();
const MoveImpactSchema = z.object({ session: z.string().min(1).max(200), to: z.string().min(1).max(200) }).strict();
const TerminalQuery = z.object({ view: z.literal('terminal'), name: z.string().max(200).optional() }).strict();
const TerminalReport = z.discriminatedUnion('kind', [
  z.object({ kind: z.literal('list'), text: z.string() }),
  z.object({ kind: z.literal('selected'), text: z.string(), index: z.number().int().nonnegative() }),
  z.object({ kind: z.literal('missing'), text: z.string() }),
  z.object({ kind: z.literal('ambiguous'), text: z.string() }),
]);

async function plansResponse(
  req: FastifyRequest,
  reply: FastifyReply,
  data: { accounts: Awaited<ReturnType<PlanService['plans']>>['accounts']; timeZone: string },
) {
  const query = req.query as { view?: unknown } | undefined;
  if (query?.view === undefined) return { success: true, data };
  const selection = TerminalQuery.safeParse(query);
  if (!selection.success) {
    return reply.code(400).send(createErrorResponse(ApiErrorCode.INVALID_INPUT, 'Invalid terminal Plans query'));
  }
  const { name } = selection.data;
  try {
    const wire = await nativeOffice().officePlanTerminalReport(JSON.stringify({ accounts: data.accounts, timeZone: data.timeZone, name }));
    const report = TerminalReport.parse(JSON.parse(wire));
    if ((name === undefined) !== (report.kind === 'list')) throw Error('unexpected terminal plan selection');
    if (report.kind === 'list') return { success: true, data: { result: data.accounts, text: report.text } };
    if (report.kind === 'missing') return reply.code(404).send(createErrorResponse(ApiErrorCode.NOT_FOUND, report.text));
    if (report.kind === 'ambiguous') return reply.code(409).send(createErrorResponse(ApiErrorCode.CONFLICT, report.text));
    const result = data.accounts[report.index];
    if (!result) throw Error('invalid plan selection');
    return { success: true, data: { result, text: report.text } };
  } catch {
    return reply.code(503).send(createErrorResponse(ApiErrorCode.INTERNAL_ERROR, 'Terminal Plans report unavailable'));
  }
}

export function registerPlansRoutes(
  app: FastifyInstance,
  plans: PlanService,
  scope?: PlansScope,
  verifiedOwner: OwnerVerifier = NO_OWNER
): void {
  const forbid = (reply: FastifyReply) =>
    reply.code(403).send(createErrorResponse(ApiErrorCode.FORBIDDEN, 'Plans are admin-only'));

  // Read-only and role-scoped, server-side, for the page, `reverie plans` and the MCP tools alike:
  // - a verified full owner cookie (and admin in multi-user mode) sees everything;
  // - an agent holding plans.view_all (an Admin, or the Lead of a live room) sees every account;
  // - any other agent sees only the account its own session runs on (and no GPU line).
  // A header that does not resolve to a live session the caller may speak as is refused.
  // No token is ever part of a plan row.
  app.get('/api/plans', async (req, reply) => {
    reply.header('Cache-Control', 'no-store');
    if (verifiedOwner(req)) {
      if (!isAdmin(req)) return forbid(reply);
      return plansResponse(req, reply, { ...(await plans.plans()), timeZone: displayTimeZone(scope?.timeZone?.(ownerFor(req))) });
    }
    if (req.headers['x-reverie-service-token'] !== undefined) return forbid(reply);
    const self = scope?.callerSession(req);
    if (!self) {
      return reply
        .code(403)
        .send(createErrorResponse(ApiErrorCode.FORBIDDEN, 'X-Reverie-Parent-Session does not name a live session you may speak as'));
    }
    const all = { ...(await plans.plans()), timeZone: displayTimeZone(scope?.timeZone?.(ownerFor(req))) };
    if (scope?.canViewAll(self)) return plansResponse(req, reply, all);
    const { gpu: _gpu, ...rest } = all;
    return plansResponse(req, reply, { ...rest, accounts: all.accounts.filter((a) => a.sessions.some((s) => s.id === self)) });
  });

  // Plan-move impact for one session (owner, or an agent with plans.view_all): both plans' projected end-of-window use.
  app.get('/api/plans/move-impact', async (req, reply) => {
    reply.header('Cache-Control', 'no-store');
    if (verifiedOwner(req)) {
      if (!isAdmin(req)) return forbid(reply);
    } else {
      const self = req.headers['x-reverie-service-token'] === undefined ? scope?.callerSession(req) : undefined;
      if (!self || !scope?.canViewAll(self)) return forbid(reply);
    }
    const query = MoveImpactSchema.safeParse(req.query ?? {});
    if (!query.success) return reply.code(400).send(createErrorResponse(ApiErrorCode.INVALID_INPUT, 'session and to are required'));
    const impact = await plans.moveImpact(query.data.session, query.data.to);
    if (!impact) {
      return reply
        .code(404)
        .send(createErrorResponse(ApiErrorCode.NOT_FOUND, 'No work rate for that session yet, or the session or plan is unknown'));
    }
    return { success: true, data: impact };
  });

  app.post('/api/plans/suggest', async (req, reply) => {
    if (!verifiedOwner(req) || !isAdmin(req)) return forbid(reply);
    const body = parseBody(SuggestSchema, req.body ?? {});
    const suggestion = await plans.suggest(body.provider ?? 'anthropic');
    if (!suggestion) {
      return reply
        .code(409)
        .send(createErrorResponse(ApiErrorCode.CONFLICT, 'No signed-in account of that provider has room right now'));
    }
    return { success: true, data: suggestion };
  });
}
