import { z } from 'zod';
import { runNativeCredential } from './native-credential.js';

export async function newTotpSecret(): Promise<string> {
  return z.string().regex(/^[A-Z2-7]{32}$/).parse(await runNativeCredential('--owner-totp', ['secret']));
}

export async function matchPendingTotp(secret: string, code: string, nowMs: number): Promise<number | undefined> {
  if (code.length !== 6) return undefined;
  const result = await runNativeCredential('--owner-totp', ['pending'], { secret, code, nowMs });
  return z.number().int().nonnegative().nullable().parse(result) ?? undefined;
}

export async function consumeTotp(
  accountPath: string,
  waitSeconds: number,
  attempt: { accountId?: string; epoch: number; enabledAt: number; secret: string; code: string; nowMs: number },
) {
  if (attempt.code.length !== 6) return 'bad_code' as const;
  const result = await runNativeCredential('--owner-totp', ['consume', accountPath, String(Math.round(waitSeconds * 1000))], attempt);
  return z.enum(['accepted', 'bad_code', 'reused_code', 'changed']).parse(result);
}
