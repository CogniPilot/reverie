import { isDeepStrictEqual } from 'node:util';
import type { FastifyReply } from 'fastify';
import { z } from 'zod';
import { isPublicRoom, type ChatRoom } from '../../chatroom-store.js';
import type { ChatroomService } from '../../chatroom-service.js';
import type { DockerWorkerRequestIdentity } from '../../docker-worker-identity.js';
import type { RouteChannel } from '../../rust-routes/channel.js';
import { CHANNEL_DIRECTORY } from '../../rust-routes/frames.js';

export interface DirectoryActor {
  owner?: string;
  admin: boolean;
  session?: string;
  verifiedOwner: boolean;
  worker?: DockerWorkerRequestIdentity;
}

const BATCH_SIZE = 32;
const indices = z.array(z.number().int().nonnegative()).max(BATCH_SIZE);

function observe(room: ChatRoom, session: string | undefined, member: string | undefined) {
  return {
    owner: room.owner,
    public: isPublicRoom(room),
    archived: !!room.archivedAt,
    joined: !!session && room.members.some(row => row.sessionId === session),
    memberMatches: !!member && room.members.some(row => row.sessionId === member),
  };
}

async function requestRows(channel: RouteChannel, reply: FastifyReply, json: Buffer): Promise<number[]> {
  const ticket = channel.admit(CHANNEL_DIRECTORY, json);
  const close = () => ticket.abandon();
  reply.raw.once('close', close);
  try {
    const step = await ticket.next();
    if (step.kind !== 'done') {
      ticket.abandon();
      throw Error('Unexpected channel directory observation');
    }
    const outcome = step.outcome;
    if (outcome.kind !== 'response' || !channel.isCurrent(outcome.generation))
      throw Error('Channel directory handler unavailable');
    return indices.parse(JSON.parse(outcome.body.toString('utf8')));
  } finally {
    reply.raw.removeListener('close', close);
  }
}

/** The Rust service decides which rows are visible. Recheck the credential and the
 * facts it used on the selected rooms before reading any fields for publication. */
export async function readChannelDirectory(
  channel: RouteChannel,
  reply: FastifyReply,
  service: ChatroomService,
  current: () => DirectoryActor,
  query: { kind: 'public' } | { kind: 'listed'; member?: string; reply: boolean },
) {
  const actor = current();
  const member = query.kind === 'listed' ? (query.member === 'self' ? actor.session : query.member) : undefined;
  const view = query.kind === 'public'
    ? { kind: 'public', owner: actor.owner }
    : { kind: 'listed', owner: actor.admin ? undefined : actor.owner, agent: !!actor.session, filtered: !!member, reply: query.reply };
  const snapshot = service.rooms().map(room => ({ id: room.id, facts: observe(room, actor.session, member) }));
  const selected: typeof snapshot = [];
  for (let offset = 0; offset < snapshot.length; offset += BATCH_SIZE) {
    if (reply.raw.destroyed) throw Error('Channel directory request closed');
    const batch = snapshot.slice(offset, offset + BATCH_SIZE);
    const response = await requestRows(channel, reply, Buffer.from(JSON.stringify({ view, rooms: batch.map(row => row.facts) })));
    for (const [position, index] of response.entries()) {
      const row = batch[index];
      if (!row || index <= (response[position - 1] ?? -1)) throw Error('Invalid channel directory row');
      selected.push(row);
    }
  }
  return () => {
    const latest = current();
    if (actor.worker !== latest.worker || !isDeepStrictEqual(actor, latest))
      throw Error('Channel directory identity changed');
    return selected.map(({ id, facts }) => {
      const room = service.room(id);
      if (!room || !isDeepStrictEqual(facts, observe(room, actor.session, member)))
        throw Error('Channel directory membership changed');
      return { room, joined: facts.joined };
    });
  };
}
