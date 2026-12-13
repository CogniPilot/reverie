import { z } from 'zod';
import type { RouteChannel } from '../rust-routes/channel.js';
import { OWNER_CHALLENGE } from '../rust-routes/frames.js';
import type { OwnerFactor } from './native-factor.js';
import type { OwnerAccount } from './store.js';

export type ChallengeAction =
  | { kind: 'issue'; bucket: string }
  | { kind: 'inspect'; challenge: string }
  | { kind: 'verify'; challenge: string; factor: OwnerFactor; code: string };

const receipt = z.discriminatedUnion('outcome', [
  z.strictObject({ outcome: z.literal('issued'), challenge: z.string().regex(/^[A-Za-z0-9_-]{43}$/) }),
  z.strictObject({ outcome: z.literal('active'), bucket: z.string().startsWith('src:') }),
  z.strictObject({ outcome: z.literal('route'), subject: z.string().min(1) }),
  z.strictObject({ outcome: z.literal('verified'), result: z.enum(['accepted', 'bad_code', 'reused_code', 'changed']) }),
  z.strictObject({ outcome: z.literal('expired') }),
  z.strictObject({ outcome: z.literal('changed') }),
  z.strictObject({ outcome: z.literal('full') }),
]);

export async function nativeChallenge(
  channel: RouteChannel, file: string, waitSeconds: number, subject: string, expected: Pick<OwnerAccount, 'accountId' | 'epoch'>,
  action: ChallengeAction, nowMs: number,
) {
  const payload = {
    account: file, subject,
    expected: { accountId: expected.accountId, epoch: expected.epoch },
    lockWaitMs: Math.round(waitSeconds * 1000),
    nowMs,
    action: action.kind === 'verify' ? { ...action, code: Buffer.from(action.code, 'utf8').toString('utf8') } : action,
  };
  return ownerChallengeCall(channel, { op: 'scoped', request: payload });
}

export async function resolveNativeChallenge(channel: RouteChannel, challenge: string, nowMs: number) {
  const result = await ownerChallengeCall(channel, { op: 'resolve', challenge, nowMs });
  return result.outcome === 'route' ? result.subject : undefined;
}

async function ownerChallengeCall(channel: RouteChannel, request: object) {
  const ticket = channel.admit(OWNER_CHALLENGE, Buffer.from(JSON.stringify(request)));
  const step = await ticket.next();
  if (step.kind !== 'done') {
    ticket.abandon();
    throw new Error('Unexpected owner challenge observation');
  }
  if (step.outcome.kind !== 'response' || !channel.isCurrent(step.outcome.generation))
    throw new Error('Native owner challenge service unavailable');
  return receipt.parse(JSON.parse(step.outcome.body.toString('utf8')));
}
