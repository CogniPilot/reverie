import { z } from 'zod';
import { runNativeCredential } from './native-credential.js';

type AccountRevision = { accountId?: string; epoch: number };
export type PasswordChange = { current: string; next: string; username?: string; code?: string; deviceCookie?: string };

const response = z.union([
  z.strictObject({ outcome: z.literal('updated'), epoch: z.number().int().positive(), keptDevice: z.boolean() }),
  z.strictObject({ outcome: z.literal('weak'), reason: z.string() }),
  z.strictObject({ outcome: z.enum(['changed', 'wrong_password', 'invalid_username', 'same_password', 'needs_factor', 'bad_code', 'reused_code']) }),
]);

export async function changeOwnerPassword(
  file: string, wait: number, expected: AccountRevision, input: PasswordChange, restricted: boolean, bucket: string, nowMs: number,
) {
  const { deviceCookie, ...password } = input;
  return response.parse(await runNativeCredential('--owner-credential', ['change-password', file, String(wait * 1000)], {
    expected: { accountId: expected.accountId, epoch: expected.epoch },
    input: password, restricted, bucket, nowMs, deviceCookie,
  }));
}

export async function endOwnerSessions(file: string, wait: number, expected: AccountRevision) {
  return z.boolean().parse(await runNativeCredential('--owner-credential', ['logout-everywhere', file, String(wait * 1000)], {
    accountId: expected.accountId, epoch: expected.epoch,
  }));
}
