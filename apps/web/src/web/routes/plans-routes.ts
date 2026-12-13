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
 * - `POST /api/plans/accounts/:id/login`: start signing that account in (account-login.ts);
 *   `POST /api/plans/login-all`: start every signed-out account at once;
 *   `GET /api/plans/logins/:loginId` reads its state, `POST .../code {code}` passes Claude's
 *   authorization code back, `DELETE` cancels it.
 *
 * Admin-only in multi-user mode, like the subscription profiles they build on.
 */
import type { FastifyInstance, FastifyReply, FastifyRequest } from 'fastify';
import { z } from 'zod';
import { ApiErrorCode, createErrorResponse } from '../../types.js';
import type { PlanService } from '../../plan-accounts.js';
import { LoginError, type AccountLoginService } from '../../account-login.js';
import { nativeRequest } from '../../native-request.js';
import { isAdmin, ownerFor, parseBody } from '../route-helpers.js';

/** Who an agent caller is, for the read-only scoping of `GET /api/plans`. */
export interface PlansScope {
  /** The live session this request speaks as (X-Reverie-Parent-Session), undefined when it does not resolve. */
  callerSession(req: FastifyRequest): string | undefined;
  timeZone?(owner: string | undefined): string | undefined;
  /** Does this session hold plans.view_all (Admin, or Lead of a live room)? It sees every account. */
  canViewAll(sessionId: string): boolean;
  employees?(owner: string | undefined): Array<{
    id: string;
    name: string;
    sessionId?: string;
    icon?: string;
    avatar?: string;
  }>;
}

const SuggestSchema = z.object({ provider: z.enum(['anthropic', 'openai']).optional() }).strict();
const CodeSchema = z.object({ code: z.string().min(1).max(2048) }).strict();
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
    const stdout = await nativeRequest(process.env.REVERIE_CHAT_BACKEND ?? 'reverie-backend',
      ['--plan-report'], JSON.stringify({ accounts: data.accounts, timeZone: data.timeZone, name }), 4 * 1024 * 1024);
    const report = TerminalReport.parse(JSON.parse(stdout));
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
  logins?: AccountLoginService,
  scope?: PlansScope,
  verifiedOwner: OwnerVerifier = NO_OWNER
): void {
  const forbid = (reply: FastifyReply) =>
    reply.code(403).send(createErrorResponse(ApiErrorCode.FORBIDDEN, 'Plans are admin-only'));

  app.get('/api/plans/allocations', async (req, reply) => {
    reply.header('Cache-Control', 'no-store');
    if (!verifiedOwner(req) || !isAdmin(req)) return forbid(reply);
    return {
      success: true,
      data: { ...(await plans.allocations()), employees: scope?.employees?.(ownerFor(req)) ?? [] },
    };
  });

  // Read-only and role-scoped, server-side, for the page, `reverie plans` and the MCP tools alike:
  // - a verified full owner cookie (and admin in multi-user mode) sees everything;
  // - an agent holding plans.view_all (an Admin, or the Lead of a live room) sees every account;
  // - any other agent sees only the account its own session runs on (and no GPU line).
  // A header that does not resolve to a live session the caller may speak as is refused.
  // Add, remove and sign-in stay admin-only below; no token is ever part of a plan row.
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

  if (!logins) return;
  // Sign-in is the owner's alone: an agent caller (the parent-session header is present) never starts, reads or ends one.
  app.addHook('preHandler', async (req, reply) => {
    if (req.url.startsWith('/api/plans/accounts/') || req.url.startsWith('/api/plans/login') ) {
      if (!verifiedOwner(req)) {
        return reply.code(403).send(createErrorResponse(ApiErrorCode.FORBIDDEN, 'Signing in an account is the owner\'s alone'));
      }
    }
  });
  const loginError = (reply: FastifyReply, err: unknown) => {
    if (err instanceof LoginError) {
      const code =
        err.status === 404
          ? ApiErrorCode.NOT_FOUND
          : err.status === 409
            ? ApiErrorCode.CONFLICT
            : ApiErrorCode.INVALID_INPUT;
      return reply.code(err.status).send(createErrorResponse(code, err.message));
    }
    throw err;
  };

  app.post<{ Params: { id: string } }>('/api/plans/accounts/:id/login', async (req, reply) => {
    if (!isAdmin(req)) return forbid(reply);
    const account = await plans.account(req.params.id);
    if (!account) return reply.code(404).send(createErrorResponse(ApiErrorCode.NOT_FOUND, 'No such account'));
    try {
      return { success: true, data: await logins.start(account) };
    } catch (err) {
      if (err instanceof LoginError) return loginError(reply, err);
      return reply
        .code(500)
        .send(createErrorResponse(ApiErrorCode.OPERATION_FAILED, 'Could not start the sign-in helper'));
    }
  });

  app.post('/api/plans/login-all', async (req, reply) => {
    if (!isAdmin(req)) return forbid(reply);
    const { accounts, catalogue } = await plans.rows();
    const byId = new Map(catalogue.map((a) => [a.id, a]));
    const started: Array<{ accountId: string; label: string; provider: string; loginId: string; view: unknown }> = [];
    const errors: Array<{ accountId: string; label: string; provider: string; error: string }> = [];
    for (const row of accounts) {
      if (row.signedIn) continue;
      const account = byId.get(row.id);
      if (!account) continue;
      try {
        const view = await logins.start(account);
        started.push({ accountId: account.id, label: account.label, provider: account.provider, loginId: view.id, view });
      } catch (err) {
        errors.push({
          accountId: account.id,
          label: account.label,
          provider: account.provider,
          error: err instanceof LoginError ? err.message : 'Could not start the sign-in helper',
        });
      }
    }
    return { success: true, data: { logins: started, errors } };
  });

  app.get<{ Params: { loginId: string } }>('/api/plans/logins/:loginId', async (req, reply) => {
    if (!isAdmin(req)) return forbid(reply);
    const view = logins.get(req.params.loginId);
    if (!view) return reply.code(404).send(createErrorResponse(ApiErrorCode.NOT_FOUND, 'No such sign-in'));
    return { success: true, data: view };
  });

  app.post<{ Params: { loginId: string } }>('/api/plans/logins/:loginId/code', async (req, reply) => {
    if (!isAdmin(req)) return forbid(reply);
    const body = parseBody(CodeSchema, req.body ?? {});
    try {
      return { success: true, data: await logins.submitCode(req.params.loginId, body.code) };
    } catch (err) {
      return loginError(reply, err);
    }
  });

  app.delete<{ Params: { loginId: string } }>('/api/plans/logins/:loginId', async (req, reply) => {
    if (!isAdmin(req)) return forbid(reply);
    if (!(await logins.cancel(req.params.loginId))) {
      return reply.code(404).send(createErrorResponse(ApiErrorCode.NOT_FOUND, 'No such sign-in'));
    }
    return { success: true, data: logins.get(req.params.loginId) };
  });
}
