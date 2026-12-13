/** The Rust handler owns GET /api/settings and never writes defaults on read. */
import { routeChannel } from '../../rust-routes/config.js';
import type { FastifyInstance, FastifyReply, FastifyRequest } from 'fastify';
import type { OwnerVerifier } from '../../owner-auth/marks.js';
import type { RouteChannel } from '../../rust-routes/channel.js';
import { SETTINGS } from '../../rust-routes/frames.js';
import { publishOutcome } from '../../rust-routes/publish.js';
import { ApiErrorCode, createErrorResponse } from '../../types.js';

export interface SettingsGetDeps {
  /** The configured settings file; it may be relative to this process's working directory. */
  settingsPath: string;
  verifiedOwner: OwnerVerifier;
  rust?: RouteChannel;
}

export function registerSettingsGet(app: FastifyInstance, deps: SettingsGetDeps): void {
  const channel = routeChannel(app, deps.rust);
  app.get('/api/settings', async (req, reply) => forwardSettings(channel(), deps, req, reply));
}

/**
 * The moved GET. The global hooks already admitted the request; this route has no check of its own,
 * so the only authorization to re-check is an owner session that admitted it and has since ended.
 * The Rust handler sends the final envelope bytes and their media, so no hook rewraps them.
 */
async function forwardSettings(
  channel: RouteChannel,
  deps: SettingsGetDeps,
  req: FastifyRequest,
  reply: FastifyReply
): Promise<unknown> {
  const owner = deps.verifiedOwner(req);
  const ticket = channel.admit(SETTINGS, Buffer.from(JSON.stringify({ settingsPath: deps.settingsPath })));
  const gone = () => {
    if (!reply.raw.writableFinished) ticket.abandon();
  };
  reply.raw.once('close', gone);
  try {
    const step = await ticket.next();
    if (step.kind !== 'done') throw new Error('the Rust settings handler asked for an observation');
    return publishOutcome(
      channel,
      step.outcome,
      req,
      reply,
      () => !owner || deps.verifiedOwner(req),
      () => createErrorResponse(ApiErrorCode.FORBIDDEN, 'The owner session ended while settings were read')
    );
  } catch (error) {
    ticket.abandon();
    throw error;
  } finally {
    reply.raw.removeListener('close', gone);
  }
}
