import { z } from 'zod';
import { runNativeCredential } from './native-credential.js';

export type OwnerFactor = 'totp' | 'recovery';

export async function newTotpSecret(): Promise<string> {
  return z.string().regex(/^[A-Z2-7]{32}$/).parse(await runNativeCredential('--owner-factor', ['secret']));
}

export async function matchPendingTotp(secret: string, code: string, nowMs: number): Promise<number | undefined> {
  const result = await runNativeCredential('--owner-factor', ['pending'], { secret, code: Buffer.from(code, 'utf8').toString('utf8'), nowMs });
  return z.number().int().nonnegative().nullable().parse(result) ?? undefined;
}

const issuedCode = z.strictObject({
  code: z.string().regex(/^[a-z2-9]{4}-[a-z2-9]{4}-[a-z2-9]{4}$/),
  hash: z.string().regex(/^[a-f0-9]{64}$/),
});

export async function generateRecoveryCodes() {
  return z.array(issuedCode).length(10).parse(await runNativeCredential('--owner-factor', ['new-recovery']));
}

export async function consumeOwnerFactor(
  accountPath: string,
  waitSeconds: number,
  factor: OwnerFactor,
  attempt: { accountId?: string; epoch: number; enabledAt: number; secret: string; code: string; nowMs: number },
) {
  const result = await runNativeCredential(
    '--owner-factor',
    [`consume-${factor}`, accountPath, String(Math.round(waitSeconds * 1000))],
    { ...attempt, code: Buffer.from(attempt.code, 'utf8').toString('utf8') },
  );
  return z.enum(['accepted', 'bad_code', 'reused_code', 'changed']).parse(result);
}
