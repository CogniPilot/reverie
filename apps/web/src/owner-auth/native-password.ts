import { z } from 'zod';
import type { PasswordHash } from '../types.js';
import { createConcurrencyLimiter } from '../utils/concurrency-limiter.js';
import { runNativeCredential } from './native-credential.js';

const costValue = z.number().int().positive();
const passwordRecord = z.strictObject({
  algo: z.literal('scrypt'),
  N: costValue,
  r: costValue,
  p: costValue,
  salt: z.string().regex(/^[a-f0-9]{64}$/),
  hash: z.string().regex(/^[a-f0-9]{128}$/),
});

// The original scrypt calls shared libuv's bounded worker pool.
const poolSize = Number.parseInt(process.env.UV_THREADPOOL_SIZE ?? '', 10);
export const passwordWorkers = createConcurrencyLimiter(Math.min(1024, poolSize > 0 ? poolSize : 4));

export function derivePasswordHash(
  password: string,
  cost: Pick<PasswordHash, 'N' | 'r' | 'p'>,
): Promise<PasswordHash> {
  return passwordWorkers.run(async () => passwordRecord.parse(await runNativeCredential('--password-scrypt', [], {
    op: 'derive',
    password: Buffer.from(password, 'utf8').toString('base64'),
    cost,
  })));
}

export async function verifyPasswordHash(password: string, record: PasswordHash): Promise<boolean> {
  if (!record || record.algo !== 'scrypt') return false;
  try {
    return await passwordWorkers.run(async () => (await runNativeCredential('--password-scrypt', [], {
      op: 'verify',
      password: Buffer.from(password, 'utf8').toString('base64'),
      record,
    })) === true);
  } catch {
    return false;
  }
}
