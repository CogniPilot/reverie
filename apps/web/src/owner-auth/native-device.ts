import { z } from 'zod';
import { runNativeCredential } from './native-credential.js';
import type { OwnerAccount } from './store.js';

export type DeviceAction =
  | { kind: 'remember'; active: { secret: string; enabledAt: number }; label: string }
  | { kind: 'revoke'; id: string };

export type RememberedDevice = { cookie: string; maxAgeSeconds: number };

const status = z.object({
  twoFactor: z.boolean(),
  recoveryCodesLeft: z.number().int().nonnegative(),
  devices: z.array(z.object({
    id: z.string(),
    label: z.string(),
    createdAt: z.number(),
    lastSeenAt: z.number(),
    expiresAt: z.number(),
  }).strict()),
}).strict().nullable();

type AccountRevision = Pick<OwnerAccount, 'accountId' | 'epoch'>;

export async function readOwnerStatus(account: string, expected: AccountRevision, nowMs: number) {
  return status.parse(await runNativeCredential('--owner-credential', ['status', account, '0'], {
    expected: { accountId: expected.accountId, epoch: expected.epoch }, nowMs,
  }));
}

const receipt = z.discriminatedUnion('outcome', [
  z.object({ outcome: z.literal('remembered'), cookie: z.string().regex(/^[\da-f-]{36}\.[\w-]{43}$/), maxAgeSeconds: z.number().int().positive() }).strict(),
  z.object({ outcome: z.literal('revoked') }).strict(),
  z.object({ outcome: z.literal('absent') }).strict(),
  z.object({ outcome: z.literal('full') }).strict(),
  z.object({ outcome: z.literal('changed') }).strict(),
]);

export async function editOwnerDevice(
  account: string, wait: number, expected: AccountRevision, action: DeviceAction, nowMs: number
) {
  return receipt.parse(await runNativeCredential('--owner-credential', ['devices', account, String(wait * 1000)], {
    expected: { accountId: expected.accountId, epoch: expected.epoch }, action, nowMs,
  }));
}
