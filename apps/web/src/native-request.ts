import { execFile } from 'node:child_process';

/** A bounded request to a packaged native helper. The child receives no Office credentials. */
export function nativeRequest(executable: string, args: string[], input: string, maxBuffer: number): Promise<string> {
  return new Promise((resolve, reject) => {
    const child = execFile(executable, args,
      { timeout: 5000, maxBuffer, env: { PATH: process.env.PATH } }, (error, stdout) => {
        if (error) reject(new Error('Native service request failed'));
        else resolve(stdout);
      });
    child.stdin?.on('error', reject);
    child.stdin?.end(input);
  });
}
