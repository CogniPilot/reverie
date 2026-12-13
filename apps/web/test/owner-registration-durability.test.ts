/** Enrollment requires the native writer's receipt for this browser session. */
import { promises as filesystem } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { OwnerAccountTransaction } from '../src/owner-auth/native-store.js';
import { OwnerAuthService } from '../src/owner-auth/service.js';
import { OwnerAuthStore } from '../src/owner-auth/store.js';

const password = 'Synthetic-durable-registration-fixture-42!';
let directory: string, store: OwnerAuthStore, auth: OwnerAuthService, legacy: string;

beforeEach(async () => {
  directory = await filesystem.mkdtemp(join(tmpdir(), 'owner-registration-write-'));
  store = new OwnerAuthStore(join(directory, 'owner-auth.json'));
  auth = new OwnerAuthService({ store, auditFile: join(directory, 'audit.jsonl'), setupEnabled: true });
  const first = await auth.setup('fixture-owner', password, password, '127.0.0.1');
  await store.update((account) => {
    delete account.accountId;
  });
  auth.logout(first);
  legacy = (await auth.login('fixture-owner', password, '127.0.0.1')).session!;
  expect(store.readCurrent()!.accountId).toBeUndefined();
});

afterEach(async () => {
  vi.restoreAllMocks();
  auth?.logout(legacy);
  await filesystem.rm(directory, { recursive: true, force: true });
});

it('preserves the canonical account when a native transaction ends before submission', async () => {
  const original = await filesystem.readFile(store.file, 'utf8');
  const submit = vi.spyOn(OwnerAccountTransaction.prototype, 'submit').mockImplementationOnce(async function (this: OwnerAccountTransaction) {
    await this.close();
    throw Error('Native owner account transaction did not confirm publication');
  });
  try {
    await expect(auth.enrollRegistrationIdentity(legacy)).rejects.toThrow(/did not confirm publication/);
  } finally {
    submit.mockRestore();
  }
  expect(await filesystem.readFile(store.file, 'utf8')).toBe(original);
  expect(auth.identity(legacy)).toMatchObject({ id: 'owner', role: 'owner' });
  expect(() => auth.registrationIdentity(legacy)).toThrow();
});

it('a legacy session cannot adopt a published UUID when the native receipt was lost', async () => {
  const original = store.readCurrent()!;
  const send = OwnerAccountTransaction.prototype.submit;
  const submit = vi.spyOn(OwnerAccountTransaction.prototype, 'submit').mockImplementationOnce(async function (this: OwnerAccountTransaction, update) {
    expect(await send.call(this, update)).toBe(true);
    throw Error('Native owner account transaction did not confirm publication');
  });
  try {
    await expect(auth.enrollRegistrationIdentity(legacy)).rejects.toThrow(/did not confirm publication/);
  } finally {
    submit.mockRestore();
  }
  const published = store.readCurrent()!;
  expect(published.accountId).toMatch(/^[a-f0-9]{8}(?:-[a-f0-9]{4}){3}-[a-f0-9]{12}$/);
  expect(published).toEqual({ ...original, accountId: published.accountId });
  const raw = await filesystem.readFile(store.file, 'utf8');
  expect(() => auth.registrationIdentity(legacy)).toThrow();
  await expect(auth.enrollRegistrationIdentity(legacy)).rejects.toThrow();
  expect(await filesystem.readFile(store.file, 'utf8')).toBe(raw);
  const fresh = (await auth.login('fixture-owner', password, '127.0.0.1')).session!;
  try {
    expect(auth.registrationIdentity(fresh).accountId).toBe(published.accountId);
    expect(() => auth.registrationIdentity(legacy)).toThrow();
    await expect(auth.enrollRegistrationIdentity(legacy)).rejects.toThrow();
  } finally {
    auth.logout(fresh);
  }
});
