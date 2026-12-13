import { execFile } from 'node:child_process';

/** One batch per feed read or debounced cursor flush. No Office credentials in the child. */
export function chatBackend(args: string[], input = '', maxBuffer = 64 * 1024): Promise<string> {
  return new Promise((resolve, reject) => {
    const child = execFile(process.env.REVERIE_CHAT_BACKEND ?? 'reverie-backend', args,
      { timeout: 5000, maxBuffer, env: { PATH: process.env.PATH } }, (error, stdout) => {
        if (error) reject(new Error('Native chat operation failed'));
        else resolve(stdout);
      });
    child.stdin?.on('error', reject);
    child.stdin?.end(input);
  });
}
