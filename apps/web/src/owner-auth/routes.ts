/**
 * @fileoverview Owner sign-in endpoints (`/api/owner/*`) and two small self-contained pages
 * (`/owner/login`, `/owner/account`) that use them, independent of the chat app's bundle.
 *
 * Cookies: the session (`reverie_owner`) is HttpOnly, SameSite=Strict, Secure whenever the browser
 * reached us over HTTPS (directly or through a tunnel), and lives at most SESSION_MAX_MS, while the
 * server also enforces the idle timeout. The remembered-device cookie is the same but lasts 30 days
 * and is sent only to `/api/owner` (it skips the second factor at sign-in, nothing else).
 */
import type { FastifyInstance, FastifyReply, FastifyRequest } from 'fastify';
import { z } from 'zod';
import { OwnerMutationChannel, OwnerMutationFault, ownerMutationsInFront } from '../rust-front/owner-mutations.js';
import { DEVICE_COOKIE, OWNER_COOKIE, SERVICE_HEADER, sameOrigin } from './policy.js';
import { OwnerAuthError, SESSION_MAX_MS, type LoginResult, type OwnerAuthService } from './service.js';
import type { RememberedDevice } from './native-device.js';
import { authenticatorEnrollment, recoveryCodes } from './native-factor.js';
import { LOGIN_PAGE, SETUP_PAGE, ACCOUNT_PAGE, OWNER_SCRIPT } from './pages.js';

type Body = Record<string, unknown>;

function accountReadProof(req: FastifyRequest) {
  return {
    mixedIdentity: req.headers.authorization !== undefined || req.headers['x-reverie-parent-session'] !== undefined
      || req.headers[SERVICE_HEADER] !== undefined || req.headers['x-reverie-worker-identity'] !== undefined,
    crossSite: req.headers['sec-fetch-site'] === 'cross-site' || (req.headers.origin !== undefined && !sameOrigin(req)),
  };
}

const mutationRefusal = z.strictObject({ status: z.number().int().min(400).max(599), error: z.string(), retryAfter: z.number().int().positive().optional() });
const sessionToken = z.string().regex(/^[A-Za-z0-9_-]{43}$/);
const sessionReceipt = z.strictObject({ session: sessionToken });
const signedIn = {
  session: sessionToken,
  device: z.strictObject({
    cookie: z.string().regex(/^[\da-f-]{36}\.[\w-]{43}$/),
    maxAgeSeconds: z.number().int().positive(),
  }).optional(),
};
const loginReceipt = z.discriminatedUnion('next', [
  z.strictObject({ next: z.literal('second-factor'), challenge: sessionToken }),
  z.strictObject({ next: z.literal('done'), ...signedIn }),
  z.strictObject({ next: z.literal('change-password'), ...signedIn }),
]);
const logoutMutation = z.strictObject({ signedOut: z.literal(true) });
const recoveryMutation = z.strictObject({ recoveryCodes });
const disableFactorMutation = z.strictObject({ twoFactor: z.literal(false) });
const revokeDeviceMutation = z.strictObject({ revoked: z.literal(true) });

type FactorChange = 'begin' | 'confirm' | 'disable' | 'rotate';

/** A Host header naming this machine's loopback (where browsers accept Secure cookies over http too). */
export function isLoopbackHost(host: string): boolean {
  const name = host
    .replace(/:\d+$/, '')
    .replace(/^\[|\]$/g, '')
    .toLowerCase();
  return name === 'localhost' || name === '::1' || /^127\./.test(name);
}

export function registerOwnerRoutes(app: FastifyInstance, service: OwnerAuthService, https: boolean): void {
  const mutations = ownerMutationsInFront() ? new OwnerMutationChannel() : undefined;
  app.addHook('onClose', async () => {
    if (mutations) mutations.close();
    else await service.closeNativeChallenges();
  });
  const mutationProof = (req: FastifyRequest) => {
    const proof = accountReadProof(req);
    return {
      token: req.cookies?.[OWNER_COOKIE], blockedScopes: service.blockedBrowserScopes(), source: req.ip,
      sameOrigin: sameOrigin(req), crossSite: proof.crossSite, mixedIdentity: proof.mixedIdentity,
    };
  };
  const mutationResult = <T extends z.ZodType>(codec: T, reply: unknown): z.infer<T> => {
    const refusal = mutationRefusal.safeParse(reply);
    if (refusal.success) throw new OwnerAuthError(refusal.data.error, refusal.data.status, refusal.data.retryAfter);
    const receipt = codec.safeParse(reply);
    if (!receipt.success) throw new OwnerAuthError('Office account changes are unavailable', 503);
    return receipt.data;
  };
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
        const failure = error instanceof OwnerMutationFault ? new OwnerAuthError(error.message, error.status, error.retryAfter) : error;
        if (!(failure instanceof OwnerAuthError)) throw error;
        if (failure.retryAfterSeconds) reply.header('Retry-After', String(failure.retryAfterSeconds));
        reply.code(failure.status);
        return {
          success: false,
          error: failure.message,
          ...(failure.retryAfterSeconds ? { retryAfter: failure.retryAfterSeconds } : {}),
        };
      }
    };
  const text = (value: unknown, max = 1024): string => String(value ?? '').slice(0, max);
  const authenticatorMutation = async <T extends z.ZodType>(
    req: FastifyRequest, body: Body, change: FactorChange, codec: T,
  ): Promise<z.infer<T> | undefined> => {
    if (!mutations) return undefined;
    const input = {
      code: body.code === undefined ? undefined : text(body.code, 16),
      password: change === 'disable' ? text(body.password) : undefined,
    };
    return mutationResult(codec, await mutations.send({
      ...mutationProof(req), operation: 'changeAuthenticator', input: { change, input },
    }));
  };

  app.get('/api/owner/status', handle(async (req, reply) => {
    reply.header('Cache-Control', 'no-store');
    const token = req.cookies?.[OWNER_COOKIE];
    const status = await service.status(token, accountReadProof(req));
    if (!status.signedIn || status.identity) return status;
    const identity = service.identity(token);
    return identity ? { ...status, identity } : service.status(undefined);
  }));

  app.post(
    '/api/owner/setup',
    handle(async (req, reply, body) => {
      if (mutations) {
        const { username, password, confirmation } = body;
        const result = mutationResult(sessionReceipt, await mutations.send({
          ...mutationProof(req), operation: 'firstSetup', input: { username, password, confirmation },
        }));
        setSession(req, reply, result.session);
        return { created: true };
      }
      if (
        !sameOrigin(req) ||
        req.headers['x-reverie-parent-session'] !== undefined ||
        req.headers['x-reverie-service-token'] !== undefined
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
      const input = { username: text(body.username, 64), password: text(body.password) };
      const deviceCookie = req.cookies?.[DEVICE_COOKIE];
      const result = mutations
        ? mutationResult(loginReceipt, await mutations.send({ ...mutationProof(req), operation: 'signIn', input, deviceCookie }))
        : await service.login(input.username, input.password, req.ip, deviceCookie);
      return showSignIn(req, reply, result);
    })
  );

  app.post(
    '/api/owner/login/second-factor',
    handle(async (req, reply, body) => {
      const challenge = text(body.challenge, 128);
      const proof = {
        code: body.code === undefined ? undefined : text(body.code, 16),
        recoveryCode: body.recoveryCode === undefined ? undefined : text(body.recoveryCode, 32),
        remember: body.remember === true,
        label: text(body.label, 80),
      };
      const result = mutations
        ? mutationResult(loginReceipt, await mutations.send({ ...mutationProof(req), operation: 'completeSignIn', input: { challenge, ...proof } }))
        : await service.secondFactor(challenge, proof, req.ip);
      return showSignIn(req, reply, result);
    })
  );

  app.post(
    '/api/owner/password',
    handle(async (req, reply, body) => {
      const input = { current: text(body.current), next: text(body.next, 2048), username: body.username as string | undefined, code: body.code === undefined ? undefined : text(body.code, 16) };
      const deviceCookie = req.cookies?.[DEVICE_COOKIE];
      if (mutations) {
        const result = mutationResult(sessionReceipt, await mutations.send({
          ...mutationProof(req), operation: 'changePassword', input, deviceCookie,
        }));
        setSession(req, reply, result.session);
        return { changed: true };
      }
      if (body.username !== undefined && 'usernameAvailable' in service && !(service as import('./office.js').OfficeAuthService).usernameAvailable(String(body.username), req.cookies?.[OWNER_COOKIE])) throw new OwnerAuthError('That login username is already in use', 409);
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
      service.logout(req.cookies?.[OWNER_COOKIE], sameOrigin(req));
      clear(reply);
      return { signedOut: true };
    })
  );

  app.post(
    '/api/owner/logout-everywhere',
    handle(async (req, reply) => {
      if (mutations) mutationResult(logoutMutation, await mutations.send({ ...mutationProof(req), operation: 'logoutEverywhere' }));
      else {
        owner(req);
        await accountFor(req).logoutEverywhere(req.ip);
      }
      clear(reply, true);
      return { signedOut: true };
    })
  );

  app.post(
    '/api/owner/2fa/start',
    handle(async (req, reply, body) => {
      reply.header('Cache-Control', 'no-store');
      const native = await authenticatorMutation(req, body, 'begin', authenticatorEnrollment);
      if (native) return native;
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
      const native = await authenticatorMutation(req, body, 'confirm', recoveryMutation);
      if (native) return native;
      owner(req);
      return { recoveryCodes: await accountFor(req).confirmTotp(req.cookies?.[OWNER_COOKIE], text(body.code, 16), req.ip) };
    })
  );

  app.post(
    '/api/owner/2fa/disable',
    handle(async (req, _reply, body) => {
      const native = await authenticatorMutation(req, body, 'disable', disableFactorMutation);
      if (native) return native;
      owner(req);
      await accountFor(req).disableTotp(req.cookies?.[OWNER_COOKIE], text(body.password), text(body.code, 16), req.ip);
      return { twoFactor: false };
    })
  );

  app.post(
    '/api/owner/recovery-codes',
    handle(async (req, reply, body) => {
      reply.header('Cache-Control', 'no-store');
      const native = await authenticatorMutation(req, body, 'rotate', recoveryMutation);
      if (native) return native;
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
      return service.deviceList(req.cookies?.[OWNER_COOKIE], accountReadProof(req));
    })
  );

  app.delete(
    '/api/owner/devices/:id',
    handle(async (req) => {
      const id = text((req.params as { id: string }).id, 64);
      if (mutations) return mutationResult(revokeDeviceMutation, await mutations.send({
        ...mutationProof(req), operation: 'revokeDevice', input: id,
      }));
      owner(req);
      const revoked = await accountFor(req).revokeDevice(id, req.ip);
      if (!revoked) throw new OwnerAuthError('No such device', 404);
      return { revoked: true };
    })
  );

  const page = (html: string) => async (_req: FastifyRequest, reply: FastifyReply) =>
    reply.header('Cache-Control', 'no-store').type('text/html; charset=utf-8').send(html);
  app.get('/owner/setup', async (req, reply) => {
    if (!service.setupAvailable()) return reply.redirect('/owner/login');
    return page(SETUP_PAGE)(req, reply);
  });
  app.get('/owner/login', async (req, reply) => {
    if (service.setupAvailable()) return reply.redirect('/owner/setup');
    return page(LOGIN_PAGE)(req, reply);
  });
  app.get('/owner/account', page(ACCOUNT_PAGE));
  app.get('/owner/owner.js', async (_req, reply) =>
    reply.header('Cache-Control', 'no-store').type('text/javascript; charset=utf-8').send(OWNER_SCRIPT)
  );
}
