import { execFile } from 'node:child_process';
import { ownerNativeBinary } from './native-store.js';

/** Credential material goes through anonymous stdin, outside arguments and environment. */
export function runNativeCredential(
  command: '--owner-credential' | '--password-scrypt',
  args: readonly string[],
  input?: object,
): Promise<unknown> {
  const unavailable = command === '--owner-credential'
    ? 'The native owner credential service is unavailable'
    : 'The native password service is unavailable';
  return new Promise((resolve, reject) => {
    const child = execFile(ownerNativeBinary(), [command, ...args], {
      env: { PATH: process.env.PATH },
      timeout: command === '--owner-credential' && !['login', 'setup', 'change-password'].includes(args[0] ?? '') ? 15_000 : undefined,
      maxBuffer: command === '--owner-credential' && ['manage', 'status'].includes(args[0] ?? '') ? 64 * 1024 : 2048,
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
