/** Capture the native service principal for one actual Office request. */
import type { FastifyReply, FastifyRequest } from 'fastify';
import { lstatSync, realpathSync } from 'node:fs';
import { basename, dirname, join } from 'node:path';
import { z } from 'zod';
import type { RouteChannel } from '../rust-routes/channel.js';
import { OWNER_SERVICE } from '../rust-routes/frames.js';
import type { OwnerAuthStore } from './store.js';

const field = z.string().regex(/^-?\d{1,40}$/);
const result = z.strictObject({
  name: z.string().min(1),
  generation: z.tuple([field, field, field, field, field]),
}).nullable();

type Admission = { store: OwnerAuthStore; token: string; name: string; generation: string };
const admissions = new WeakMap<FastifyRequest, Admission | false>();

export async function captureServiceIdentity(
  req: FastifyRequest,
  reply: FastifyReply,
  getChannel: () => RouteChannel,
  store: OwnerAuthStore,
  token: string,
): Promise<void> {
  if (!token || Buffer.byteLength(token) > 16 * 1024) return;
  const account = join(realpathSync(dirname(store.file)), basename(store.file));
  const channel = getChannel();
  const ticket = channel.admit(OWNER_SERVICE, Buffer.from(JSON.stringify({ account, token })));
  const close = () => ticket.abandon();
  reply.raw.once('close', close);
  try {
    const step = await ticket.next();
    if (step.kind !== 'done') {
      ticket.abandon();
      throw Error('Unexpected service identity observation');
    }
    if (reply.raw.destroyed) return;
    const outcome = step.outcome;
    if (outcome.kind !== 'response' || !channel.isCurrent(outcome.generation))
      throw Error('Native service identity unavailable');
    const principal = result.parse(JSON.parse(outcome.body.toString('utf8')));
    if (principal) admissions.set(req, { store, token, name: principal.name, generation: principal.generation.join(':') });
  } finally {
    reply.raw.removeListener('close', close);
  }
}

/** Undefined means there was no receipt. False means a receipt lost its authority. */
export function serviceIdentity(req: FastifyRequest, store: OwnerAuthStore, token: unknown): string | false | undefined {
  const admission = admissions.get(req);
  if (admission === undefined || admission === false) return admission;
  try {
    const stat = lstatSync(store.file, { bigint: true });
    if (admission.store === store && admission.token === token && stat.isFile() &&
      [stat.dev, stat.ino, stat.size, stat.mtimeNs, stat.ctimeNs].join(':') === admission.generation)
      return admission.name;
  } catch { /* An unreadable account cannot support the receipt. */ }
  admissions.set(req, false);
  return false;
}
