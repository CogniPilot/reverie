/**
 * @fileoverview The owner's self-contained sign-in pages (`/owner/setup`, `/owner/login`, `/owner/account`).
 *
 * The Rust front answers every `/api/owner/*` request itself, for every caller, and sets the cookies. This
 * console serves the pages only, and keeps its account lane to the front for the roster routes.
 */
import type { FastifyInstance, FastifyReply, FastifyRequest } from 'fastify';
import { ownerMutationsInFront } from '../rust-front/owner-mutations.js';
import type { OwnerAuthService } from './service.js';
import { LOGIN_PAGE, SETUP_PAGE, ACCOUNT_PAGE, OWNER_SCRIPT } from './pages.js';

export function registerOwnerRoutes(app: FastifyInstance, service: OwnerAuthService): void {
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
  // The account lane serves the roster routes and closes with the server. An app assembled without the
  // front (a route test) has none.
  if (!ownerMutationsInFront()) return;
  const lane = service.nativeAccountCommands();
  app.addHook('onClose', async () => lane?.close());
}
