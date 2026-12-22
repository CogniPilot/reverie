import { describe, expect, it, vi } from 'vitest';
import { PackagedDockerEngineCommand } from '../src/docker-engine-command.js';
import { DockerTaskFailure } from '../src/docker-continuation-task.js';
import { nativeOffice } from '../src/owner-auth/native-module.js';

const { inspect } = vi.hoisted(() => ({ inspect: vi.fn() }));
vi.mock('../src/owner-auth/native-module.js', async (original) => {
  const actual = await original<typeof import('../src/owner-auth/native-module.js')>();
  return {
    ...actual,
    nativeOffice: () => ({
      ...actual.nativeOffice(),
      officeDockerHelperFailure: inspect,
    }),
  };
});

describe('reading an exited helper through the packaged Engine port', () => {
  it('reads exactly the selected container and forwards the native class', async () => {
    const id = 'c'.repeat(64);
    inspect.mockResolvedValue('lost-process');
    expect(await new PackagedDockerEngineCommand().helperFailure(id)).toBe('lost-process');
    expect(inspect).toHaveBeenCalledExactlyOnceWith(id);
  });

  it('rejects non-container arguments before starting native command capture', async () => {
    const actual = await vi.importActual<typeof import('../src/owner-auth/native-module.js')>(
      '../src/owner-auth/native-module.js'
    );
    const office = actual.nativeOffice();
    await expect(office.officeDockerHelperFailure('--follow')).rejects.toThrow('Fixed resource helper');
    await expect(office.officeDockerHelperFailure('c'.repeat(63))).rejects.toThrow('Fixed resource helper');
  });

  it('accepts the Rust result codes as journaled failure classes', () => {
    for (const line of [
      'BOXED_RESOURCE_PID_EXITED; effectIssued=false\n',
      'BOXED_RESOURCE_DEADLINE; effectIssued=false\n',
      'BOXED_RESOURCE_CLOSE_UNCONFIRMED',
      'BOXED_RESOURCE_HARD_POLICY_MISMATCH; effectIssued=false\n',
      'secret token\n',
    ]) {
      expect(DockerTaskFailure.options).toContain(nativeOffice().officeResourceHelperFailure(line));
    }
  });
});
