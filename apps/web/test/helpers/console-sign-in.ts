/**
 * @fileoverview Sign-in for a test that assembles the console's routes in its own process, with no front.
 *
 * The Rust front answers every `/api/owner/*` request, and the console registers none of them. A test that
 * calls a hand-assembled app through `inject` has no front to sign in at. This registers the endpoints such
 * a test signs in through, served from the console's own account service, which those tests still construct.
 * It is a fixture: nothing the product serves. The product's sign-in is tested in
 * `crates/reverie-front/src/office_http/account_routes.rs` and through `startBehindFront`.
 */
import type { FastifyInstance, FastifyReply, FastifyRequest } from 'fastify';
import { DEVICE_COOKIE, OWNER_COOKIE, SERVICE_HEADER, sameOrigin } from '../../src/owner-auth/policy.js';
import { OwnerAuthError, SESSION_MAX_MS, type LoginResult, type OwnerAuthService } from '../../src/owner-auth/service.js';
import type { RememberedDevice } from '../../src/owner-auth/native-device.js';

type Body = Record<string, unknown>;

/** A Host header naming this machine's loopback (where browsers accept Secure cookies over http too). */
function isLoopbackHost(host: string): boolean {
  const name = host
    .replace(/:\d+$/, '')
    .replace(/^\[|\]$/g, '')
    .toLowerCase();
  return name === 'localhost' || name === '::1' || /^127\./.test(name);
}

export function registerConsoleSignIn(app: FastifyInstance, service: OwnerAuthService, https: boolean): void {
  app.addHook('onClose', async () => service.closeNativeChallenges());
  const accountFor = (req: FastifyRequest) => service.forSession(req.cookies?.[OWNER_COOKIE]);
  // Secure everywhere except a loopback Host (browsers accept Secure cookies on http://localhost),
  // so the flag does not depend on a proxy's X-Forwarded-Proto.
  const secure = (req: FastifyRequest): boolean => https || !isLoopbackHost(String(req.headers.host ?? ''));
  const setSession = (req: FastifyRequest, reply: FastifyReply, token: string) =>
    reply.setCookie(OWNER_COOKIE, token, {
      httpOnly: true,
      sameSite: 'strict',
      secure: secure(req),
      path: '/',
      maxAge: SESSION_MAX_MS / 1000,
    });
  const setDevice = (req: FastifyRequest, reply: FastifyReply, device: RememberedDevice) =>
    reply.setCookie(DEVICE_COOKIE, device.cookie, {
      httpOnly: true,
      sameSite: 'strict',
      secure: secure(req),
      path: '/api/owner',
      maxAge: device.maxAgeSeconds,
    });
  const showSignIn = (req: FastifyRequest, reply: FastifyReply, result: LoginResult) => {
    if (result.session) setSession(req, reply, result.session);
    if (result.device) setDevice(req, reply, result.device);
    return { next: result.next, challenge: result.challenge };
  };
  const clear = (reply: FastifyReply, devices = false) => {
    reply.clearCookie(OWNER_COOKIE, { path: '/' });
    if (devices) reply.clearCookie(DEVICE_COOKIE, { path: '/api/owner' });
  };
  /** Account management needs a full owner session, whatever the enforcement policy. */
  const owner = (req: FastifyRequest): void => service.requireFullBrowser(req.cookies?.[OWNER_COOKIE]);
  const handle =
    (work: (req: FastifyRequest, reply: FastifyReply, body: Body) => Promise<unknown>) =>
    async (req: FastifyRequest, reply: FastifyReply) => {
      try {
        const data = await work(req, reply, (req.body ?? {}) as Body);
        return { success: true, data };
      } catch (error) {
        if (!(error instanceof OwnerAuthError)) throw error;
        if (error.retryAfterSeconds) reply.header('Retry-After', String(error.retryAfterSeconds));
        reply.code(error.status);
        return {
          success: false,
          error: error.message,
          ...(error.retryAfterSeconds ? { retryAfter: error.retryAfterSeconds } : {}),
        };
      }
    };
  const text = (value: unknown, max = 1024): string => String(value ?? '').slice(0, max);

  app.get('/api/owner/status', handle(async (req, reply) => {
    reply.header('Cache-Control', 'no-store');
    const token = req.cookies?.[OWNER_COOKIE];
    const status = await service.status(token);
    if (!status.signedIn || status.identity) return status;
    const identity = service.identity(token);
    return identity ? { ...status, identity } : service.status(undefined);
  }));

  app.post(
    '/api/owner/setup',
    handle(async (req, reply, body) => {
      if (
        !sameOrigin(req) ||
        req.headers['x-reverie-parent-session'] !== undefined ||
        req.headers[SERVICE_HEADER] !== undefined
      )
        throw new OwnerAuthError('Setup must come from this console in your browser', 403);
      const token = await service.setup(
        body.username as string,
        body.password as string,
        body.confirmation as string,
        req.ip
      );
      setSession(req, reply, token);
      return { created: true };
    })
  );

  app.post(
    '/api/owner/login',
    handle(async (req, reply, body) => {
      const result = await service.login(text(body.username, 64), text(body.password), req.ip, req.cookies?.[DEVICE_COOKIE]);
      return showSignIn(req, reply, result);
    })
  );

  app.post(
    '/api/owner/login/second-factor',
    handle(async (req, reply, body) => {
      const proof = {
        code: body.code === undefined ? undefined : text(body.code, 16),
        recoveryCode: body.recoveryCode === undefined ? undefined : text(body.recoveryCode, 32),
        remember: body.remember === true,
        label: text(body.label, 80),
      };
      return showSignIn(req, reply, await service.secondFactor(text(body.challenge, 128), proof, req.ip));
    })
  );

  app.post(
    '/api/owner/password',
    handle(async (req, reply, body) => {
      const input = { current: text(body.current), next: text(body.next, 2048), username: body.username as string | undefined, code: body.code === undefined ? undefined : text(body.code, 16) };
      const deviceCookie = req.cookies?.[DEVICE_COOKIE];
      if (body.username !== undefined && 'usernameAvailable' in service && !(service as import('../../src/owner-auth/office.js').OfficeAuthService).usernameAvailable(String(body.username), req.cookies?.[OWNER_COOKIE])) throw new OwnerAuthError('That login username is already in use', 409);
      const session = await accountFor(req).changePassword(
        req.cookies?.[OWNER_COOKIE],
        { ...input, deviceCookie },
        req.ip
      );
      setSession(req, reply, session);
      return { changed: true };
    })
  );

  app.post(
    '/api/owner/logout',
    handle(async (req, reply) => {
      service.logout(req.cookies?.[OWNER_COOKIE]);
      clear(reply);
      return { signedOut: true };
    })
  );

  app.post(
    '/api/owner/logout-everywhere',
    handle(async (req, reply) => {
      owner(req);
      await accountFor(req).logoutEverywhere(req.ip);
      clear(reply, true);
      return { signedOut: true };
    })
  );

  app.post(
    '/api/owner/2fa/start',
    handle(async (req, reply, body) => {
      reply.header('Cache-Control', 'no-store');
      owner(req);
      return accountFor(req).startTotp(
        req.cookies?.[OWNER_COOKIE],
        body.code === undefined ? undefined : text(body.code, 16),
        req.ip
      );
    })
  );

  app.post(
    '/api/owner/2fa/confirm',
    handle(async (req, reply, body) => {
      reply.header('Cache-Control', 'no-store');
      owner(req);
      return { recoveryCodes: await accountFor(req).confirmTotp(req.cookies?.[OWNER_COOKIE], text(body.code, 16), req.ip) };
    })
  );

  app.post(
    '/api/owner/2fa/disable',
    handle(async (req, _reply, body) => {
      owner(req);
      await accountFor(req).disableTotp(req.cookies?.[OWNER_COOKIE], text(body.password), text(body.code, 16), req.ip);
      return { twoFactor: false };
    })
  );

  app.post(
    '/api/owner/recovery-codes',
    handle(async (req, reply, body) => {
      reply.header('Cache-Control', 'no-store');
      owner(req);
      return {
        recoveryCodes: await accountFor(req).newRecoveryCodes(req.cookies?.[OWNER_COOKIE], text(body.code, 16), req.ip),
      };
    })
  );

  app.get(
    '/api/owner/devices',
    handle(async (req, reply) => {
      reply.header('Cache-Control', 'no-store');
      return service.deviceList(req.cookies?.[OWNER_COOKIE]);
    })
  );

  app.delete(
    '/api/owner/devices/:id',
    handle(async (req) => {
      const id = text((req.params as { id: string }).id, 64);
      owner(req);
      const revoked = await accountFor(req).revokeDevice(id, req.ip);
      if (!revoked) throw new OwnerAuthError('No such device', 404);
      return { revoked: true };
    })
  );
}

type OwnerRoutes = typeof import('../../src/owner-auth/routes.js');

/**
 * For `vi.mock('../src/owner-auth/routes.js', ...)` in a test that builds a whole `WebServer` and calls it
 * through `inject` without starting it: that server registers the fixture sign-in beside its pages.
 */
export function withConsoleSignIn(actual: OwnerRoutes): OwnerRoutes {
  return {
    ...actual,
    registerOwnerRoutes(app, service) {
      actual.registerOwnerRoutes(app, service);
      registerConsoleSignIn(app, service, false);
    },
  };
}
