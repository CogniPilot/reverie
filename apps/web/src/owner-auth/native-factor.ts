import { z } from 'zod';
import { runNativeCredential } from './native-credential.js';
import type { OwnerAccount } from './store.js';

export type OwnerFactor = 'totp' | 'recovery';
type FactorAccount = Pick<OwnerAccount, 'accountId' | 'epoch' | 'totp'>;
type Pending = OwnerAccount['totpPending'];

export type FactorAction =
  | { kind: 'begin'; code?: string }
  | { kind: 'confirm'; code: string; pending?: Pending }
  | { kind: 'rotate' | 'disable'; code: string };

const recoveryCodes = z.array(z.string().regex(/^[a-z2-9]{4}-[a-z2-9]{4}-[a-z2-9]{4}$/)).length(10);
const refusal = z.enum(['changed', 'needs_code', 'bad_code', 'reused_code', 'not_enabled', 'restart_enrollment']);
const managementReceipt = z.union([
  z.strictObject({ outcome: z.literal('begun'), secret: z.string().regex(/^[A-Z2-7]{32}$/) }),
  z.strictObject({ outcome: z.literal('confirmed'), codes: recoveryCodes, replaced: z.boolean() }),
  z.strictObject({ outcome: z.literal('rotated'), codes: recoveryCodes }),
  z.strictObject({ outcome: z.literal('disabled') }),
  z.strictObject({ outcome: refusal }),
]);

export async function manageOwnerFactor(
  accountPath: string, waitSeconds: number, expected: FactorAccount, action: FactorAction, nowMs: number,
) {
  const active = expected.totp && { secret: expected.totp.secret, enabledAt: expected.totp.enabledAt };
  const result = await runNativeCredential(
    '--owner-credential',
    ['manage', accountPath, String(Math.round(waitSeconds * 1000))],
    {
      expected: { accountId: expected.accountId, epoch: expected.epoch, active },
      action: { ...action, code: action.code === undefined ? undefined : Buffer.from(action.code.trim(), 'utf8').toString('utf8') },
      nowMs,
    },
  );
  return managementReceipt.parse(result);
}

export async function consumeOwnerFactor(
  accountPath: string,
  waitSeconds: number,
  factor: OwnerFactor,
  attempt: { accountId?: string; epoch: number; enabledAt: number; secret: string; code: string; nowMs: number },
) {
  const result = await runNativeCredential(
    '--owner-credential',
    [`consume-${factor}`, accountPath, String(Math.round(waitSeconds * 1000))],
    { ...attempt, code: Buffer.from(attempt.code, 'utf8').toString('utf8') },
  );
  return z.enum(['accepted', 'bad_code', 'reused_code', 'changed']).parse(result);
}
