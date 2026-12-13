import { execFile } from 'node:child_process';
import { z } from 'zod';
import { ownerNativeBinary } from './native-store.js';

function run(args: readonly string[], input?: object): Promise<unknown> {
  return new Promise((resolve, reject) => {
    const child = execFile(ownerNativeBinary(), ['--owner-totp', ...args], {
      env: { PATH: process.env.PATH }, timeout: 15_000, maxBuffer: 1024,
    }, (error, stdout) => {
      if (error) {
        reject(Error(error.code === 75
          ? 'The owner account is busy; nothing was written. Try again.'
          : 'The native owner authenticator is unavailable'));
        return;
      }
      try { resolve(JSON.parse(stdout)); }
      catch { reject(Error('Unexpected native owner authenticator response')); }
    });
    child.stdin?.on('error', () => {});
    child.stdin?.end(input === undefined ? undefined : JSON.stringify(input));
  });
}

export async function newTotpSecret(): Promise<string> {
  return z.string().regex(/^[A-Z2-7]{32}$/).parse(await run(['secret']));
}

export async function matchPendingTotp(secret: string, code: string, nowMs: number): Promise<number | undefined> {
  if (code.length !== 6) return undefined;
  return z.number().int().nonnegative().nullable().parse(await run(['pending'], { secret, code, nowMs })) ?? undefined;
}

export async function consumeTotp(
  accountPath: string,
  waitSeconds: number,
  attempt: { accountId?: string; epoch: number; enabledAt: number; secret: string; code: string; nowMs: number },
) {
  if (attempt.code.length !== 6) return 'bad_code' as const;
  const result = await run(['consume', accountPath, String(Math.round(waitSeconds * 1000))], attempt);
  return z.enum(['accepted', 'bad_code', 'reused_code', 'changed']).parse(result);
}
