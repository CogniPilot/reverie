/**
 * The step a laptop's set-up takes before it starts the agent: the laptop's copy of its plan sign-in is made
 * current (plan-signin-reconciler.ts `prepare`). It is best effort and holds no launch.
 */
import { describe, expect, it, vi } from 'vitest';
import { DockerEmployeeSessionProvider } from '../src/docker-employee-session-provider.js';
import type { DockerEmployeeContinuationRecord } from '../src/docker-employee-continuation-data.js';

const row = (version: number) => ({ version, employeeId: 'vale' }) as unknown as DockerEmployeeContinuationRecord;
function provider(launchSignIn?: (row: DockerEmployeeContinuationRecord) => Promise<void>) {
  return new DockerEmployeeSessionProvider(
    {} as never,
    {} as never,
    'http://reverie:3000',
    undefined,
    undefined,
    launchSignIn
  );
}

describe('the sign-in step before an agent is started in a laptop', () => {
  it('asks for the laptop of the set-up that is about to launch', async () => {
    const step = vi.fn(async () => undefined);
    await provider(step).beforeLaunch(row(2), () => undefined);
    expect(step).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({ employeeId: 'vale' }));
  });

  it('leaves a plan replacement to its move, which reserved its own account material', async () => {
    const step = vi.fn(async () => undefined);
    await provider(step).beforeLaunch(row(3), () => undefined);
    expect(step).not.toHaveBeenCalled();
  });

  it('holds no launch when it fails or is not there, and stops with a set-up that is no longer current', async () => {
    const failing = vi.fn(async () => {
      throw Error('laptop did not answer');
    });
    await expect(provider(failing).beforeLaunch(row(2), () => undefined)).resolves.toBeUndefined();
    await expect(provider().beforeLaunch(row(2), () => undefined)).resolves.toBeUndefined();
    const stale = vi.fn(async () => undefined);
    await expect(
      provider(stale).beforeLaunch(row(2), () => {
        throw Error('changed');
      })
    ).rejects.toThrow('changed');
    expect(stale).not.toHaveBeenCalled();
  });
});
