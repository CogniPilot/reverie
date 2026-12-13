import { accessSync, constants } from 'node:fs';
import { mkdtemp, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join, delimiter } from 'node:path';
import { expect, it, vi } from 'vitest';
import { bootstrap } from '../src/owner-auth/admin.js';
import { OwnerAuthStore } from '../src/owner-auth/store.js';

it('bootstraps and updates through the packaged Rust writer without an external lock command', async () => {
  const executable = process.env.REVERIE_OWNER_STORE_BIN || (process.env.PATH || '').split(delimiter)
    .map(dir => join(dir, 'reverie-backend')).find(file => {
      try { accessSync(file, constants.X_OK); return true; } catch { return false; }
    });
  expect(executable, 'the packaged native owner account writer must be available').toBeTruthy();
  const directory = await mkdtemp(join(tmpdir(), 'owner-native-portability-'));
  vi.stubEnv('REVERIE_OWNER_STORE_BIN', executable!);
  vi.stubEnv('PATH', join(directory, 'empty-path'));
  try {
    const store = new OwnerAuthStore(join(directory, 'owner-auth.json'));
    await bootstrap(store, 'portable-owner');
    await store.update(account => { account.keepers = ['explicit-employee']; });
    expect(store.read()).toMatchObject({ username: 'portable-owner', keepers: ['explicit-employee'] });
    expect(store.readMarker()).toBe(store.read()!.policy);
  } finally {
    vi.unstubAllEnvs();
    await rm(directory, { recursive: true, force: true });
  }
});
