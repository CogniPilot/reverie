import { z } from 'zod';
import { runNativeCredential } from './native-credential.js';
import type { OwnerAccount } from './store.js';

export type OwnerFactor = 'totp' | 'recovery';
type FactorAccount = Pick<OwnerAccount, 'accountId' | 'epoch' | 'totp'>;
type Pending = OwnerAccount['totpPending'];

export type FactorAction =
  | { kind: 'begin'; code?: string }
  | { kind: 'confirm'; code: string; pending?: Pending }
  | { kind: 'rotate'; code: string }
  | { kind: 'disable'; code: string; password: string };

export const authenticatorEnrollment = z.strictObject({ secret: z.string().regex(/^[A-Z2-7]{32}$/), url: z.string(), qr: z.string() });
export const recoveryCodes = z.array(z.string().regex(/^[a-z2-9]{4}-[a-z2-9]{4}-[a-z2-9]{4}$/)).length(10);
const refusal = z.enum(['changed', 'needs_code', 'bad_code', 'reused_code', 'wrong_password', 'not_enabled', 'restart_enrollment']);
const managementReceipt = z.union([
  z.strictObject({ outcome: z.literal('begun'), ...authenticatorEnrollment.shape }),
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
      action: {
        kind: action.kind,
        code: action.code === undefined ? undefined : Buffer.from(action.code.trim(), 'utf8').toString('utf8'),
        pending: action.kind === 'confirm' ? action.pending : undefined,
      },
      password: action.kind === 'disable' ? action.password : undefined,
      nowMs,
    },
  );
  return managementReceipt.parse(result);
}
