import { execFile } from 'node:child_process';
import { Readable } from 'node:stream';
import { pipeline } from 'node:stream/promises';

/** A bounded request to a packaged native helper. The child receives no Office credentials. */
export function nativeRequest(executable: string, args: string[], input: string | Iterable<string>, maxBuffer: number): Promise<string> {
  return new Promise((resolve, reject) => {
    const child = execFile(executable, args,
      { timeout: 5000, maxBuffer, env: { PATH: process.env.PATH } }, (error, stdout) => {
        if (error) reject(new Error('Native service request failed'));
        else resolve(stdout);
      });
    if (!child.stdin) return;
    if (typeof input === 'string') {
      child.stdin.on('error', reject);
      // Close stdin without a zero-byte write when the helper needs no input.
      child.stdin.end(input === '' ? undefined : input);
    } else void pipeline(Readable.from(input, { objectMode: false }), child.stdin).catch(reject);
  });
}
