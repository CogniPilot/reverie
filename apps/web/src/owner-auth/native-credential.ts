import { execFile } from 'node:child_process';
import { ownerNativeBinary } from './native-store.js';

/** Credential material goes through anonymous stdin, outside arguments and environment. */
export function runNativeCredential(
  command: '--owner-totp' | '--password-scrypt',
  args: readonly string[],
  input?: object,
): Promise<unknown> {
  const unavailable = command === '--owner-totp'
    ? 'The native owner authenticator is unavailable'
    : 'The native password service is unavailable';
  return new Promise((resolve, reject) => {
    const child = execFile(ownerNativeBinary(), [command, ...args], {
      env: { PATH: process.env.PATH },
      timeout: command === '--owner-totp' ? 15_000 : undefined,
      maxBuffer: 1024,
    }, (error, stdout) => {
      if (error) {
        reject(Error(error.code === 75
          ? 'The owner account is busy; nothing was written. Try again.'
          : unavailable));
        return;
      }
      try { resolve(JSON.parse(stdout)); }
      catch { reject(Error('Unexpected native credential response')); }
    });
    child.stdin?.on('error', () => {});
    child.stdin?.end(input === undefined ? undefined : JSON.stringify(input));
  });
}
