/** @fileoverview Authenticated owner-scoped tab-layout read/write API. */
import type { FastifyInstance, FastifyReply, FastifyRequest } from 'fastify';
import { nativeOffice } from '../../owner-auth/native-module.js';
import { ownerLayoutKey } from '../../tab-layout-persistence.js';
import { TabLayoutValidationError } from '../../tab-layout.js';
import { getAuthUser, ownerFor } from '../route-helpers.js';
import type { TabLayoutPort } from '../ports/index.js';

function parseWriteBody(body: unknown): { baseVersion: number; layout: unknown } {
  try {
    return JSON.parse(nativeOffice().officeDecodeTabLayoutWrite(JSON.stringify(body) ?? 'null')) as {
      baseVersion: number;
      layout: unknown;
    };
  } catch (error) {
    throw new TabLayoutValidationError(error instanceof Error ? error.message : 'Invalid tab layout request');
  }
}

function send(
  req: FastifyRequest,
  reply: FastifyReply,
  paired: boolean,
  outcome: 'layout' | 'conflict' | 'order' | 'invalid',
  value: unknown
): FastifyReply {
  const { selection, project } = nativeOffice().officeTabLayoutHttp();
  const payload = JSON.stringify(value);
  reply.type('application/json; charset=utf-8');
  if (paired && req.headers[selection] === project) {
    return reply.header(selection, outcome).send(Buffer.from(payload));
  }
  const response = nativeOffice().officeTabLayoutReply(outcome, payload);
  return reply.code(response.status).send(Buffer.from(response.body));
}

export function registerTabLayoutRoutes(app: FastifyInstance, ctx: TabLayoutPort, paired = false): void {
  const { path, bodyLimit } = nativeOffice().officeTabLayoutHttp();

  app.get(path, async (req, reply) =>
    send(req, reply, paired, 'layout', await ctx.tabLayouts.get(ownerLayoutKey(ownerFor(req))))
  );

  app.put(path, { bodyLimit }, async (req, reply) => {
    try {
      const { baseVersion, layout } = parseWriteBody(req.body);
      const result = await ctx.tabLayouts.put(ownerLayoutKey(ownerFor(req)), layout, baseVersion);
      return send(req, reply, paired, result.status === 'conflict' ? 'conflict' : 'layout', result.layout);
    } catch (error) {
      if (error instanceof TabLayoutValidationError) {
        return send(req, reply, paired, 'invalid', error.message);
      }
      throw error;
    }
  });
}

export function registerLegacySessionOrderRoute(app: FastifyInstance, ctx: TabLayoutPort, paired: boolean): void {
  const { orderPath } = nativeOffice().officeTabLayoutHttp();
  app.put(orderPath, async (req, reply) => {
    let order: string[];
    try {
      order = JSON.parse(nativeOffice().officeDecodeLegacySessionOrder(JSON.stringify(req.body) ?? 'null'));
    } catch {
      return send(req, reply, paired, 'invalid', 'Invalid session order');
    }
    const user = getAuthUser(req);
    const actor = { owner: ownerLayoutKey(ownerFor(req)), isAdmin: user.role === 'admin' };
    try {
      const result = await ctx.tabLayouts.putLegacyOrder(actor, order);
      return send(req, reply, paired, 'order', result.order);
    } catch (error) {
      if (error instanceof TabLayoutValidationError) return send(req, reply, paired, 'invalid', error.message);
      throw error;
    }
  });
}
