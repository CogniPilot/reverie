import { afterEach, describe, expect, it, vi } from 'vitest';
import { chmodSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { planMoveDestination } from '../src/plan-move-destination.js';
import { nativeOffice } from '../src/owner-auth/native-module.js';
import type { PlanAccount } from '../src/plan-accounts.js';

const fixtures: string[] = [];
afterEach(() => {
  vi.restoreAllMocks();
  vi.unstubAllEnvs();
  for (const path of fixtures.splice(0)) rmSync(path, { recursive: true, force: true });
});

function fixture(credential: { signedIn: boolean; rotate?: boolean }) {
  const directory = mkdtempSync(join(tmpdir(), 'destination-login-'));
  fixtures.push(directory);
  chmodSync(directory, 0o700);
  writeFileSync(join(directory, 'auth.json'), JSON.stringify(credential), { mode: 0o600 });
  const executable = join(directory, 'fixture-login.mjs');
  writeFileSync(executable, `#!${process.execPath}
import { readFileSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
if (process.argv.slice(2).join(' ') !== 'login status' ||
  process.env.CODEX_HOME !== ${JSON.stringify(directory)} ||
  process.env.OPENAI_API_KEY !== undefined) process.exit(7);
const file = join(process.env.CODEX_HOME, 'auth.json');
const account = JSON.parse(readFileSync(file, 'utf8'));
if (account.rotate) writeFileSync(file, JSON.stringify({ signedIn: true, rotated: true }));
process.stderr.write(account.signedIn ? 'Logged in using a fixture account\\n' : 'Not logged in\\n');
process.exitCode = account.signedIn ? 0 : 1;
`, { mode: 0o700 });
  const account: PlanAccount = {
    id: 'test-plan', label: 'Test plan', provider: 'openai', configDir: directory,
    realDir: directory, profileId: 'test-plan', isDefault: false,
    profile: {
      id: 'test-plan', label: 'Test plan', provider: 'openai', configDir: directory,
      openCodeDataDir: directory,
    },
  };
  const office = nativeOffice();
  const check = office.officeCheckPlanDestination;
  vi.spyOn(office, 'officeCheckPlanDestination').mockImplementation((wire) => check(wire, executable));
  return { account, plans: { account: vi.fn(async () => account) } };
}

describe('selected plan sign-in', () => {
  it('checks only the named plan, with credentials routed to its canonical directory', async () => {
    const { plans } = fixture({ signedIn: true });
    vi.stubEnv('OPENAI_API_KEY', 'synthetic-unrelated-key');
    await expect(planMoveDestination(plans, 'test-plan')).resolves.toMatchObject({ mode: 'codex' });
    expect(plans.account.mock.calls).toEqual([['test-plan'], ['test-plan']]);
  });

  it('rejects credential replacement during the successful CLI probe', async () => {
    const { plans } = fixture({ signedIn: true, rotate: true });
    await expect(planMoveDestination(plans, 'test-plan')).rejects.toThrow('changed while checking sign-in');
  });

  it('rejects a changed catalogue row after a successful probe', async () => {
    const { account, plans } = fixture({ signedIn: true });
    plans.account.mockResolvedValueOnce(account).mockResolvedValueOnce({
      ...account, profile: { ...account.profile, label: 'Updated profile' },
    });
    await expect(planMoveDestination(plans, 'test-plan')).rejects.toThrow('changed while checking sign-in');
  });

  it('reports a sign-out without accepting the credential file as proof', async () => {
    const { plans } = fixture({ signedIn: false });
    await expect(planMoveDestination(plans, 'test-plan')).rejects.toThrow('Sign in to the destination plan');
    expect(plans.account).toHaveBeenCalledOnce();
  });

  it('ties a reservation to the exact checked login and refreshes its catalogue selection', async () => {
    const { account, plans } = fixture({ signedIn: true });
    const { reservation } = await planMoveDestination(plans, account.id);
    const snapshot = nativeOffice().OfficePlanAccountSnapshot.capture(JSON.stringify(account));
    const candidate = {
      accountId: account.id,
      provider: account.provider,
      accountSnapshotDigest: JSON.parse(snapshot.descriptor()).canonicalSnapshotDigest,
    };
    snapshot.close();
    await expect(reservation!.refresh()).resolves.toBeUndefined();
    expect(() => reservation!.require(candidate)).not.toThrow();
    expect(() => reservation!.require({ ...candidate, provider: 'anthropic' })).toThrow('destination plan changed');
    plans.account.mockResolvedValueOnce({ ...account, profile: { ...account.profile, label: 'changed' } });
    await expect(reservation!.refresh()).rejects.toThrow('destination plan changed');
    writeFileSync(join(account.realDir, 'auth.json'), '{"signedIn":true,"rotated":true}');
    expect(() => reservation!.require(candidate)).toThrow('destination plan changed');
  });
});
