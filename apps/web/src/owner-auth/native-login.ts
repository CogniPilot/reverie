import { z } from 'zod';
import { runNativeCredential } from './native-credential.js';
import { passwordWorkers } from './native-password.js';
import type { OwnerAccount } from './store.js';

type ExpectedAccount = Pick<OwnerAccount, 'accountId' | 'epoch'>;
export type PasswordAttempt = { username: string; password: string; cookie?: string; bucket: string };

const receipt = z.discriminatedUnion('outcome', [
  z.strictObject({ outcome: z.literal('deferred'), retryAfterSeconds: z.number().int().positive(), locked: z.boolean() }),
  z.strictObject({ outcome: z.literal('changed') }),
  z.strictObject({ outcome: z.literal('invalid') }),
  z.strictObject({ outcome: z.literal('expired') }),
  z.strictObject({ outcome: z.literal('second_factor') }),
  z.strictObject({ outcome: z.literal('verified'), restricted: z.boolean(), remembered: z.boolean() }),
]);

export async function lookupLoginDevice(file: string, expected: ExpectedAccount, cookie: string, nowMs: number) {
  const result = await runNativeCredential('--owner-credential', ['login-device', file, '0'], {
    expected: { accountId: expected.accountId, epoch: expected.epoch }, cookie, nowMs,
  });
  return z.string().nullable().parse(result) ?? undefined;
}

export async function verifyOwnerLogin(
  file: string, waitSeconds: number, expected: ExpectedAccount, attempt: PasswordAttempt, now: () => number,
) {
  const { password, ...details } = attempt;
  return passwordWorkers.run(async () => receipt.parse(await runNativeCredential(
    '--owner-credential',
    ['login', file, String(Math.round(waitSeconds * 1000))],
    {
      request: { ...details, nowMs: now(), expected: { accountId: expected.accountId, epoch: expected.epoch } },
      password: Buffer.from(password, 'utf8').toString('base64'),
    },
  )));
}
