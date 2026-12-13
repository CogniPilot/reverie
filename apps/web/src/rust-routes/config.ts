/** Route registration owns the lifetime of the native handler. */
import type { FastifyInstance } from 'fastify';
import { RouteChannel } from './channel.js';
import { isAbsolute } from 'node:path';
import { envValue } from '../config/reverie-env.js';
import { ApiErrorCode, httpStatusForErrorCode } from '../types/api.js';
import { isExecutableRegularFile } from '../utils/cli-executable-resolver.js';
import { CHANNEL_DIRECTORY, OWNER_CHALLENGE, OWNER_SERVICE, SETTINGS, SUBSCRIPTION_PROFILES, type Media } from './frames.js';

/** 200, 400, 500 and every status the error-code table maps to, ascending. */
function settingsStatuses(): number[] {
  const statuses = new Set([200, 400, 500, ...Object.values(ApiErrorCode).map(httpStatusForErrorCode)]);
  return [...statuses].sort((a, b) => a - b);
}

/** Statuses each route's handler may answer with; mirrors `route_frames_v1::ROUTES`. */
export const ROUTE_STATUSES: Record<string, readonly number[]> = {
  [SUBSCRIPTION_PROFILES]: [200, 500],
  [SETTINGS]: settingsStatuses(),
  [CHANNEL_DIRECTORY]: [200],
  [OWNER_SERVICE]: [200],
  [OWNER_CHALLENGE]: [200],
};

/** The routes answered with typed responses and their media; mirrors `route_frames_v1::Reply::Typed`. */
export const ROUTE_MEDIA: Record<string, readonly Media[]> = {
  [SETTINGS]: [1, 2],
};

export function handlerPath(env: NodeJS.ProcessEnv): string {
  const path = envValue(env, 'RUST_ROUTE_HANDLER');
  if (!path || !isAbsolute(path) || !isExecutableRegularFile(path))
    throw new Error('REVERIE_RUST_ROUTE_HANDLER must be the absolute path of an executable handler file');
  return path;
}

export function nativeRouteChannel(log: (message: string) => void, timeoutMs?: number): RouteChannel {
  return new RouteChannel({
    handlerPath: handlerPath(process.env),
    statuses: ROUTE_STATUSES,
    media: ROUTE_MEDIA,
    log,
    timeoutMs,
  });
}

/** Separate bounded queues prevent a slow profile observation from blocking settings. */
export function routeChannel(app: FastifyInstance, injected?: RouteChannel): () => RouteChannel {
  let channel = injected;
  app.addHook('onClose', async () => { if (!injected) await channel?.close(); });
  return () => channel ??= nativeRouteChannel(message => app.log.warn(message));
}
