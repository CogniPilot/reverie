import { z } from 'zod';
import { runNativeCredential } from './native-credential.js';

export type SetupInput = { username: string; password: string; confirmation: string };

const receipt = z.discriminatedUnion('outcome', [
  z.object({ outcome: z.literal('claimed'), accountId: z.string().uuid() }).strict(),
  z.object({ outcome: z.literal('already_claimed') }).strict(),
  z.object({ outcome: z.literal('invalid_username') }).strict(),
  z.object({ outcome: z.literal('password_mismatch') }).strict(),
  z.object({ outcome: z.literal('weak'), reason: z.string() }).strict(),
]);
const problem = z.string().nullable();

export async function claimOwner(account: string, wait: number, input: SetupInput, nowMs: number) {
  return receipt.parse(await runNativeCredential('--owner-credential', ['setup', account, String(wait * 1000)], {
    input, nowMs,
  }));
}

export async function passwordProblem(password: string, username: string): Promise<string | undefined> {
  return problem.parse(await runNativeCredential('--owner-credential', ['password-policy'], {
    password, username,
  })) ?? undefined;
}
