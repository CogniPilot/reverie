import { mkdtemp, rm, symlink, writeFile } from 'node:fs/promises';
import { createServer } from 'node:net';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { afterEach, beforeEach, describe, expect, it } from 'vitest';
import { pendingEmployeeTrial } from '../src/web/startup-employee-trial.js';

const operation = 'a'.repeat(32);
const proof = {
  employeeId: '11111111-1111-4111-8111-111111111111',
  sessionId: '22222222-2222-4222-8222-222222222222',
  sessionGeneration: 1,
  bindingDigest: 'b'.repeat(64),
};

describe('protected employee trial startup', () => {
  let directory: string;
  beforeEach(async () => {
    directory = await mkdtemp(join(tmpdir(), 'trial-'));
  });
  afterEach(async () => {
    await rm(directory, { recursive: true, force: true });
  });

  it.each(['VERIFIED\n', 'VERIFIED', 'DENIED\n'])(
    'requires a complete controller acknowledgement %j',
    async (reply) => {
      let presented = '';
      const server = createServer({ allowHalfOpen: true }, (stream) => {
        stream.setEncoding('utf8');
        stream.on('data', (chunk) => {
          presented += chunk;
        });
        stream.on('end', () => stream.end(reply));
      });
      await new Promise<void>((resolve) => server.listen(join(directory, `viewer-${operation}.sock`), resolve));
      try {
        const confirm = (await pendingEmployeeTrial(operation, directory))!;
        if (reply === 'VERIFIED\n') await expect(confirm(proof)).resolves.toBeUndefined();
        else await expect(confirm(proof)).rejects.toThrow('acknowledg');
        expect(JSON.parse(presented)).toEqual({ operation, ...proof });
      } finally {
        await new Promise<void>((resolve) => server.close(() => resolve()));
      }
    }
  );

  it('allows ordinary startup with a matching private completed receipt', async () => {
    const path = join(directory, `viewer-${operation}.ready`);
    await writeFile(path, JSON.stringify({ version: 1, operation }), { mode: 0o600 });
    await expect(pendingEmployeeTrial(operation, directory)).resolves.toBeUndefined();
    await expect(pendingEmployeeTrial(undefined, directory)).resolves.toBeUndefined();
    await expect(pendingEmployeeTrial('../wrong', directory)).rejects.toThrow(
      'Invalid startup employee trial operation'
    );
  });

  it('rejects completion for a different operation and refuses a linked receipt', async () => {
    const path = join(directory, `viewer-${operation}.ready`);
    await writeFile(path, JSON.stringify({ version: 1, operation: 'c'.repeat(32) }), { mode: 0o600 });
    await expect(pendingEmployeeTrial(operation, directory)).rejects.toThrow(
      'Invalid startup employee trial completion'
    );
    await rm(path);
    await symlink(join(directory, 'absent'), path);
    await expect(pendingEmployeeTrial(operation, directory)).rejects.toMatchObject({ code: 'ELOOP' });
  });
});
