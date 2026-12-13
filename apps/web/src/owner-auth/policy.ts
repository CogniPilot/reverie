import { guardedCallback } from '../utils/guarded-callback.js';
import { dockerWorkerIdentityOf, dockerWorkerIdentityPresented } from '../docker-worker-identity.js';
import { limitedAsset } from './limited-access.js';
import { isEmbassyProtocolRoute, officeRoutePolicy, statusPageRoute } from './route-policy.js';
/**
 * @fileoverview Who may call what, once an owner account exists.
 *
 * Every request is classified by its MATCHED ROUTE PATTERN (`req.routeOptions.url`), never by the
 * raw URL: the router decodes `%61pi`, so a raw-prefix check would let `/%61pi/settings` reach
 * `/api/settings` as if it were a static path. Unmatched requests are classified on the decoded
 * path, and an undecodable path is owner-only.
 * - `public`: sign-in pages and endpoints, static assets, the app shell, capability URLs, and the
 *   hook endpoints that carry their own secret;
 * - `agent`: exactly what the `reverie agent` CLI, the MCP server and the plugins call. The
 *   session-acting ones (input, kill, terminal and output reads) are further limited to the
 *   caller itself, sessions it spawned (descendants), and sessions in rooms it coordinates;
 * - `service`: agent routes plus the few that host services (the runtime watcher, plan-usage) need;
 * - `owner`: everything else; every unclassified `/api` or `/ws` route is owner-only.
 * An agent bound to an employee on the owner-set admin list (`relations.ts` admin) may also call the
 * routes granted by the native admin list. The handlers ask `adminGrant(req)`.
 *
 * The caller is the owner (a valid owner session cookie), a service (a service token), an agent
 * (an `X-Reverie-Parent-Session` that resolves; a routing hint, not authentication), or anonymous.
 * An owner-cookie request that changes state, or opens a WebSocket, must come from the console's
 * own origin (the Origin's host equals the Host header): same-site pages on another port or tailnet
 * name cannot ride the cookie.
 *
 * Policy `off` changes nothing. `log` lets everything through and records each would-be refusal
 * (aggregated per route and caller, at most hourly, at most 500 keys). `enforce` refuses: 401 for
 * anonymous callers (a browser page load is sent to the sign-in page, with `next=`), 403 otherwise.
 * A session signed in with a one-time password reaches only the password change.
 */
import type { FastifyInstance, FastifyReply, FastifyRequest } from 'fastify';
import type { Socket } from 'node:net';
import { ApiErrorCode, createErrorResponse } from '../types.js';
import type { SessionPort } from '../web/ports/session-port.js';
import { ownerFor, resolveParentSessionId } from '../web/route-helpers.js';
import {
  claimDelegatedSessionCreate,
  consumeDelegatedSessionCreate,
  hasDelegatedSessionCreate,
  delegatedSessionStartCaller,
} from './delegated-session-create.js';
import type { OwnerAuthService } from './service.js';
import type { Relations } from './relations.js';
import { goalRouteAction, type GoalAction } from '../goal-route-policy.js';
import { credentiallessTransportCurrent, recheckTransportAuthentication } from '../web/middleware/auth.js';
import { Session } from '../session.js';
import { routeChannel } from '../rust-routes/config.js';
import { captureServiceIdentity, serviceIdentity } from './service-identity.js';

export const OWNER_COOKIE = 'reverie_owner';
export const DEVICE_COOKIE = 'reverie_owner_device';
export const SERVICE_HEADER = 'x-reverie-service-token';

export type RouteClass = 'public' | 'agent' | 'service' | 'owner';
export type CallerKind = 'owner' | 'restricted-owner' | 'limited' | 'service' | 'agent' | 'invalid' | 'anonymous';
export type Caller =
  | { kind: 'agent'; session: string }
  | { kind: 'service'; name: string }
  | { kind: Exclude<CallerKind, 'agent' | 'service'> };

/** The decoded, slash-collapsed path of an unmatched request, or undefined when it cannot be decoded. */
export function decodedPath(url: string): string | undefined {
  try {
    return decodeURIComponent(url.split('?')[0]).replace(/\/{2,}/g, '/');
  } catch {
    return undefined;
  }
}

const inTree = (path: string, root: string) => path === root || path.startsWith(root + '/');
const isPrivatePath = (path: string) => {
  const lower = path.toLowerCase();
  return officeRoutePolicy().paths.privateTrees.some(root => inTree(lower, root));
};

/** The router supplies the matched pattern, or the adapter decodes the unmatched path. */
export function classify(method: string, route: string | undefined, rawUrl: string): RouteClass {
  if (route !== undefined) {
    const { groups, paths } = officeRoutePolicy();
    const key = `${method} ${route}`;
    if (isEmbassyProtocolRoute(method, route)) return 'public';
    if (groups.public.has(key)) return 'public';
    if (inTree(route, paths.ownerPageTree)) return 'public';
    if (route.startsWith(paths.agentChatPrefix)) return 'agent'; // Chat handlers check room grants.
    if (groups.agent.has(key)) return 'agent';
    if (groups.service.has(key)) return 'service';
    if (isPrivatePath(route)) return 'owner';
    // A status page mints an html-view capability (status-page-routes.ts): owner-only, like the APIs.
    if (route === paths.statusPage) return 'owner';
    return 'public'; // the app shell, static assets, capability and QR paths
  }
  const path = decodedPath(rawUrl);
  if (path === undefined || isPrivatePath(path) || path.includes('/../') || path.endsWith('/..')) return 'owner';
  return 'public';
}

export function allowed(routeClass: RouteClass, caller: CallerKind): boolean {
  return officeRoutePolicy().allowed[routeClass].has(caller);
}

/** A browser loading the app: without an owner session in enforce mode it is sent to sign in. */
export function isAppPage(req: FastifyRequest, route: string | undefined): boolean {
  if (req.method !== 'GET') return false;
  // A status page is a bookmark (status-page-routes.ts): a signed-out browser goes to login and back, not a 401.
  if (route === '/' || route === '/index.html' || route === statusPageRoute()) return true;
  if (route !== undefined) return false;
  const path = decodedPath(req.url ?? '') ?? '';
  const accept = String(req.headers.accept ?? '');
  return accept.includes('text/html') && !isPrivatePath(path) && !path.startsWith(officeRoutePolicy().paths.ownerPageTree);
}

/** The Origin's host equals the Host header: the request comes from the console's own pages. */
export function sameOrigin(req: FastifyRequest): boolean {
  const origin = req.headers.origin;
  const host = req.headers.host;
  if (typeof origin !== 'string' || !host) return false;
  try {
    // Parse the Host with the Origin's scheme, so default ports (:80, :443) normalize the same way.
    const from = new URL(origin);
    return from.host === new URL(`${from.protocol}//${host}`).host;
  } catch {
    return false;
  }
}

export interface PolicyDeps {
  /** Only exact registered Goal routes defer to this purpose-auth/custody/action gate after raw-body verification.
   * Absence denies them even when ordinary owner policy is off/log. Never a generic agent allowlist. */
  goalRequest?: (request: FastifyRequest, action: GoalAction) => Promise<void>;
  service: OwnerAuthService;
  ctx: SessionPort;
  /** Capability-authenticated paths the existing auth middleware lets through (webview, html-view, QR). */
  isCapabilityRequest: (req: FastifyRequest) => boolean;
  /** Which agent session may act on which (see `relations.ts`). */
  relations: Relations;
  basePath?: string;
  now?: () => number;
}

export function callerOf(req: FastifyRequest, deps: Pick<PolicyDeps, 'service' | 'ctx'>): Caller {
  const machine = dockerWorkerIdentityOf(req);
  if (machine) return { kind: 'agent', session: machine.sessionId };
  if (dockerWorkerIdentityPresented(req)) return { kind: 'invalid' };
  const session = deps.service.session(req.cookies?.[OWNER_COOKIE]);
  if (session)
    return { kind: session.role === 'limited' ? 'limited' : session.restricted ? 'restricted-owner' : 'owner' };
  const token = req.headers[SERVICE_HEADER];
  const named = serviceIdentity(req, deps.service.store, token);
  if (named === false) return { kind: 'invalid' };
  if (named !== undefined) return { kind: 'service', name: named };
  if (req.headers['x-reverie-parent-session'] !== undefined) {
    const id = resolveParentSessionId(deps.ctx, req, undefined, ownerFor(req)) ?? delegatedSessionStartCaller(req);
    return id ? { kind: 'agent', session: id } : { kind: 'invalid' };
  }
  return { kind: 'anonymous' };
}

const MAX_LOG_KEYS = 500;

// The admin agent each granted request was let through for (set by the policy hook, read by handlers).
const adminGrants = new WeakMap<FastifyRequest, { sessionId: string; current(): Promise<boolean> }>();

/** One original request's owner-policy read continuation. This is not Basic/user
 * authentication or employee authority; those independent checks still apply.
 * Only the real policy hook records it, after the earlier authentication layer.
 */
export interface OwnerEventReadAdmission {
  current(): boolean;
}
const eventReadAdmissions = new WeakMap<FastifyRequest, OwnerEventReadAdmission>();
export function ownerEventReadAdmission(req: FastifyRequest): OwnerEventReadAdmission | undefined {
  return eventReadAdmissions.get(req);
}
/** The admin agent's session when the policy let this request through on the admin list. */
export function adminGrant(req: FastifyRequest): string | undefined {
  return adminGrants.get(req)?.sessionId;
}

/** Only the real policy hook records this original request's continuation. */
export function adminGrantContinuation(req: FastifyRequest): (() => Promise<boolean>) | undefined {
  return adminGrants.get(req)?.current;
}

function captureAdminContinuation(req: FastifyRequest, deps: PolicyDeps, sessionId: string) {
  const original = deps.ctx.sessions.get(sessionId);
  const originalOwner = original?.owner;
  const originalIdentity = req.authUser;
  const username = originalIdentity?.username,
    role = originalIdentity?.role;
  const legacy = credentiallessTransportCurrent(req);
  let originalEpoch: (() => boolean) | undefined;
  try {
    if (original instanceof Session) originalEpoch = Session.prototype.captureRuntimePublicationCurrent.call(original);
  } catch {
    /* Missing actual Session custody denies this continuation. */
  }
  let account: ReturnType<OwnerAuthService['store']['readCurrent']>;
  try {
    account = deps.service.store.readCurrent();
  } catch {
    /* Fail closed. */
  }
  const incarnation = account && [account.accountId, account.username, account.epoch, account.passwordChangedAt];
  let revoked = false;
  const current = () => {
    try {
      const caller = callerOf(req, deps),
        actual = deps.service.store.readCurrent();
      return (
        !!original &&
        !!originalEpoch?.() &&
        !!incarnation &&
        !!actual &&
        deps.ctx.sessions.get(sessionId) === original &&
        original.id === sessionId &&
        original.owner === originalOwner &&
        req.authUser === originalIdentity &&
        req.authUser?.username === username &&
        req.authUser?.role === role &&
        caller.kind === 'agent' &&
        caller.session === sessionId &&
        deps.relations.admin(sessionId) &&
        actual.accountId === incarnation[0] &&
        actual.username === incarnation[1] &&
        actual.epoch === incarnation[2] &&
        actual.passwordChangedAt === incarnation[3]
      );
    } catch {
      return false;
    }
  };
  return Object.freeze({
    sessionId,
    current: async () => {
      if (revoked || !current()) {
        revoked = true;
        return false;
      }
      const transport = legacy ? credentiallessTransportCurrent(req) : await recheckTransportAuthentication(req);
      if (!transport || !current()) {
        revoked = true;
        return false;
      }
      return true;
    },
  });
}

export function registerOwnerPolicy(app: FastifyInstance, deps: PolicyDeps): void {
  const groups = officeRoutePolicy().groups;
  const credentials = routeChannel(app);
  const logged = new Map<string, { at: number; count: number }>();
  const now = () => (deps.now ?? Date.now)();

  // Repeated events are audited at most hourly per key, with a count.
  const auditHourly = (event: string, key: string, detail: Record<string, unknown>) => {
    key = event + ' ' + key;
    const entry = logged.get(key) ?? { at: 0, count: 0 };
    if (!logged.has(key) && logged.size >= MAX_LOG_KEYS) return; // bounded: a flood of junk cannot grow it
    entry.count++;
    if (now() - entry.at >= 60 * 60 * 1000) {
      void deps.service.audit(event, { ...detail, count: entry.count });
      entry.at = now();
      entry.count = 0;
    }
    logged.set(key, entry);
  };

  const callers = new WeakMap<FastifyRequest, Caller>();

  // A new session's parent: an agent may name only itself or one of its own descendants. Anything
  // else would let it spawn a child "under" any session and reach it through the upward rule. The
  // body is parsed only after onRequest, so this check runs as a preHandler; a refused value is
  // dropped (the caller's own header then names the parent), not an error.
  app.addHook('preHandler', async (req: FastifyRequest, reply: FastifyReply) => {
    const goalAction = goalRouteAction(req);
    if (goalAction) {
      try {
        if (!deps.goalRequest) throw new Error('Goal integration unavailable');
        await deps.goalRequest(req, goalAction);
      } catch {
        return reply
          .code(403)
          .send(createErrorResponse(ApiErrorCode.FORBIDDEN, 'Goal integration is unavailable or refused'));
      }
      return;
    }
    if (consumeDelegatedSessionCreate(req) === false)
      return reply
        .code(403)
        .send(
          createErrorResponse(
            ApiErrorCode.FORBIDDEN,
            'The delegated session authorization changed or the session request did not match'
          )
        );
    const policy = deps.service.policy();
    const caller = callers.get(req);
    if (caller?.kind === 'service' && serviceIdentity(req, deps.service.store, req.headers[SERVICE_HEADER]) !== caller.name)
      return reply.code(403).send(createErrorResponse(ApiErrorCode.FORBIDDEN, 'Service authorization changed'));
    if (policy === 'off' || caller?.kind !== 'agent') return;
    const key = `${req.method} ${req.routeOptions?.url}`;
    const body = req.body as { parentSessionId?: unknown } | undefined;
    const declared = body && typeof body === 'object' ? body.parentSessionId : undefined;
    if (!groups.parentBody.has(key) || declared === undefined || declared === null || declared === '') return;
    if (typeof declared === 'string' && deps.relations.related(caller.session, declared)) return;
    const detail = { caller: caller.session, route: key, declared: String(declared).slice(0, 100) };
    if (policy === 'log')
      return auditHourly('policy_would_deny', `agent parent_declared ${key}`, { ...detail, reason: 'parent_declared' });
    delete body!.parentSessionId;
    auditHourly('parent_ignored', `${caller.session} ${key}`, detail);
  });

  // Read the policy once at startup, so a missing account file is reported now, not at the first request.
  deps.service.policy();

  // Long-lived owner connections are re-checked every minute (expiry, a CLI epoch bump).
  const sweep = setInterval(
    guardedCallback('owner session sweep', () => deps.service.closeEnded()),
    60_000
  );
  sweep.unref?.();
  app.addHook('onClose', async () => clearInterval(sweep));

  const refuse = (reply: FastifyReply, status: 401 | 403, message: string, code = ApiErrorCode.FORBIDDEN) =>
    reply.code(status).send(createErrorResponse(status === 401 ? ApiErrorCode.UNAUTHORIZED : code, message));

  app.addHook('onRequest', async (req: FastifyRequest, reply: FastifyReply) => {
    const originalToken = req.cookies?.[OWNER_COOKIE];
    eventReadAdmissions.set(
      req,
      Object.freeze({
        current: () => {
          const originalSession = deps.service.session(originalToken, false);
          // Neither a limited nor a password-change login admits the global stream.
          if (originalSession?.role === 'limited' || originalSession?.restricted) return false;
          return (
            !dockerWorkerIdentityPresented(req) &&
            (originalSession !== undefined || deps.service.policy() !== 'enforce')
          );
        },
      })
    );
    // Limited accounts remain limited even when an operator changes the owner policy to off/log.
    const signedIn = deps.service.session(req.cookies?.[OWNER_COOKIE]);
    if (signedIn?.role === 'limited') {
      const route = req.routeOptions?.url,
        path = decodedPath(req.url ?? '');
      const key = `${req.method} ${route}`;
      if (req.headers['x-reverie-parent-session'] !== undefined || req.headers[SERVICE_HEADER] !== undefined)
        return refuse(reply, 403, 'A human login cannot act as an agent or service');
      if ((!groups.safeMethods.has(req.method) || req.headers.upgrade) && !sameOrigin(req))
        return refuse(reply, 403, 'Requests must come from this console');
      if (path === '/' || path === '/index.html')
        return reply.redirect(`${deps.basePath ?? ''}${signedIn.restricted ? '/owner/account' : '/office'}`);
      if (
        signedIn.restricted &&
        !groups.restricted.has(key) &&
        !['/owner/account', '/owner/owner.js'].includes(path ?? '')
      )
        return refuse(reply, 403, 'Change the one-time password first', ApiErrorCode.PASSWORD_CHANGE_REQUIRED);
      if (groups.limited.has(key) || (path && limitedAsset(req.method, path))) return;
      return refuse(reply, 403, 'This login has limited channel access');
    }
    // Keep the current Limited-account boundary ahead of Goal's purpose-specific gate.
    // Exact Goal routes still require raw-body/provenance verification and the preHandler below.
    if (goalRouteAction(req)) return;
    const token = req.headers[SERVICE_HEADER];
    if (!signedIn && !dockerWorkerIdentityPresented(req) && typeof token === 'string') {
      try {
        await captureServiceIdentity(req, reply, credentials, deps.service.store, token);
      } catch {
        return reply.code(503).send(createErrorResponse(ApiErrorCode.INTERNAL_ERROR, 'Service authentication unavailable'));
      }
      if (reply.raw.destroyed) return reply.hijack();
    }
    // Machine credentials always keep agent scope, including human compatibility off/log modes.
    const policy = dockerWorkerIdentityPresented(req) ? 'enforce' : deps.service.policy();
    if (policy === 'off' && !hasDelegatedSessionCreate()) return;
    const route = req.routeOptions?.url;
    const rawUrl = req.url ?? '';
    const routeClass = deps.isCapabilityRequest(req) ? 'public' : classify(req.method, route, rawUrl);
    const caller = callerOf(req, deps);
    callers.set(req, caller);
    const delegatedHire = caller.kind === 'agent' && claimDelegatedSessionCreate(req, caller.session);
    if (policy === 'off') return;
    const key = route !== undefined ? `${req.method} ${route}` : `UNMATCHED ${req.method}`;
    const upgrade = String(req.headers.upgrade ?? '').toLowerCase() === 'websocket';
    const deny = (status: 401 | 403, message: string, reason: string, code?: ApiErrorCode) => {
      if (policy === 'log')
        return auditHourly('policy_would_deny', `${caller.kind} ${reason} ${key}`, {
          caller: caller.kind,
          reason,
          route: key,
        });
      return refuse(reply, status, message, code);
    };

    if (caller.kind === 'owner' || caller.kind === 'restricted-owner') {
      if ((!groups.safeMethods.has(req.method) || upgrade) && !sameOrigin(req)) {
        return deny(403, 'Owner requests must come from this console', 'cross_origin');
      }
      const token = req.cookies?.[OWNER_COOKIE];
      if (token && (upgrade || String(req.headers.accept ?? '').includes('text/event-stream'))) {
        deps.service.track(token, req.raw.socket as Socket);
      }
    }

    if (caller.kind === 'restricted-owner') {
      if (isAppPage(req, route)) {
        if (policy === 'enforce') return reply.redirect(`${deps.basePath ?? ''}/owner/account`);
        return;
      }
      if (routeClass === 'public') return;
      if (groups.restricted.has(key)) return;
      return deny(403, 'Change the one-time password first', 'restricted', ApiErrorCode.PASSWORD_CHANGE_REQUIRED);
    }
    if (isAppPage(req, route) && caller.kind !== 'owner') {
      if (policy === 'enforce') {
        const next = encodeURIComponent(rawUrl.startsWith('/') && !rawUrl.startsWith('//') ? rawUrl : '/');
        return reply.redirect(
          `${deps.basePath ?? ''}/owner/${deps.service.setupAvailable() ? 'setup' : 'login'}?next=${next}`
        );
      }
      return;
    }
    if (caller.kind === 'service' && groups.boardWrite.has(key)) {
      return deny(403, 'Only the verified owner or a permitted employee may update the board', 'decision_service');
    }
    const admin = caller.kind === 'agent' && groups.admin.has(key) && deps.relations.admin(caller.session);
    if (admin) {
      adminGrants.set(req, captureAdminContinuation(req, deps, caller.session));
      auditHourly('admin_action', `${caller.session} ${key}`, { caller: caller.session, route: key });
    }
    if (groups.routine.has(key) && caller.kind === 'service') {
      return deny(403, 'Service tokens cannot act as routine authors', 'routine_service');
    }
    if (!admin && !delegatedHire && !allowed(routeClass, caller.kind)) {
      if (caller.kind === 'anonymous') return deny(401, 'Sign in as the owner', 'anonymous');
      return deny(403, 'Only the owner may do this', 'owner_only');
    }
    if (caller.kind === 'agent' && groups.sessionScoped.has(key)) {
      const target = (req.params as { id?: string } | undefined)?.id;
      const self = caller.session;
      // A stopped session's persisted record counts too: ending it retires its restore record.
      if (target && target !== self && deps.relations.known(target)) {
        // Full control only over itself and its recorded descendants; everything else is input only.
        const input = groups.crossSessionInput.has(key);
        const grant = deps.relations.related(self, target)
          ? 'related'
          : !input
            ? undefined
            : deps.relations.coordinated(self, target)
              ? 'coordinated'
              : deps.relations.keeper(self)
                ? 'keeper'
                : deps.relations.upward(self, target)
                  ? 'upward'
                  : undefined;
        if (!grant) {
          return deny(
            403,
            input
              ? 'An agent may send input only to itself, sessions it spawned, its parent or coordinator, or members the owner placed in a room it coordinates'
              : 'An agent may read or end only itself and sessions it spawned',
            'not_related'
          );
        }
        if (grant === 'keeper' || grant === 'upward') {
          auditHourly(grant + '_action', `${self} ${key} ${target}`, { caller: self, route: key, target });
        }
      }
    }
  });
}
