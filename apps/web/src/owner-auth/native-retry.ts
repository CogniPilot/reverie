import { z } from 'zod';
import { runNativeCredential } from './native-credential.js';
import type { OwnerAccount } from './store.js';

export type RetryAction = 'admit' | 'failure' | 'success';

const receipt = z.discriminatedUnion('outcome', [
  z.strictObject({ outcome: z.literal('admitted') }),
  z.strictObject({ outcome: z.literal('deferred'), retryAfterSeconds: z.number().int().positive(), locked: z.boolean() }),
  z.strictObject({ outcome: z.literal('failed'), lockout: z.strictObject({
    until: z.number().int().positive(),
    count: z.number().int().positive(),
  }).nullable() }),
  z.strictObject({ outcome: z.literal('cleared') }),
  z.strictObject({ outcome: z.literal('changed') }),
]);

export async function ownerRetry(
  accountPath: string, waitSeconds: number, expected: Pick<OwnerAccount, 'accountId' | 'epoch'>,
  action: RetryAction, bucket: string, nowMs: number,
) {
  return receipt.parse(await runNativeCredential(
    '--owner-credential',
    ['retry', accountPath, String(Math.round(waitSeconds * 1000))],
    { accountId: expected.accountId, epoch: expected.epoch, action, bucket, nowMs },
  ));
}
