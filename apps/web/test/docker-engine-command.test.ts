import { afterEach, describe, expect, it, vi } from 'vitest';
import type { nativeOffice } from '../src/owner-auth/native-module.js';
import { PackagedDockerEngineCommand } from '../src/docker-engine-command.js';
import {
  DockerEmployeeContinuationError,
  dockerContinuationFailureCauses,
} from '../src/docker-employee-continuation.js';

const { prepared, issue } = vi.hoisted(() => ({ prepared: vi.fn(), issue: vi.fn() }));
vi.mock('../src/owner-auth/native-module.js', async (original) => {
  const module = await original<typeof import('../src/owner-auth/native-module.js')>();
  class OfficeDockerCreate {
    constructor(...args: ConstructorParameters<ReturnType<typeof nativeOffice>['OfficeDockerCreate']>) {
      prepared(...args);
    }
    issue = issue;
  }

  return {
    ...module,
    nativeOffice: () => ({ ...module.nativeOffice(), OfficeDockerCreate }),
  };
});

const name = 'reverie-boxed-' + 'a'.repeat(64);
const id = 'b'.repeat(64);
const unconfirmed = 'DOCKER_CONTINUATION_CREATE_UNCONFIRMED';

afterEach(() => {
  prepared.mockReset();
  issue.mockReset();
});

describe('packaged Engine create adapter', () => {
  it('passes the private JSON to the Rust request and checks authority before issue and publication', async () => {
    const changes: string[] = [];
    const spec = { Env: ['TOKEN=private'] };
    prepared.mockImplementation(() => changes.push('prepare'));
    issue.mockImplementation(async () => {
      changes.push('issue');
      return { containerId: id };
    });

    const command = new PackagedDockerEngineCommand();
    expect(await command.create(name, spec, () => changes.push('check'))).toBe(id);
    expect(changes).toEqual(['prepare', 'check', 'issue', 'check']);
    expect(prepared).toHaveBeenCalledExactlyOnceWith(name, Buffer.from(JSON.stringify(spec)), false);
  });

  it('does not issue when the current workflow is revoked', () => {
    const command = new PackagedDockerEngineCommand();
    const revoked = new DockerEmployeeContinuationError('DOCKER_CONTINUATION_RUNTIME_CHANGED');
    expect(() =>
      command.create(name, {}, () => {
        throw revoked;
      })
    ).toThrow(revoked);
    expect(issue).not.toHaveBeenCalled();
  });

  it('does not publish a confirmed id into revoked authority', async () => {
    const command = new PackagedDockerEngineCommand();
    const revoked = new DockerEmployeeContinuationError('DOCKER_CONTINUATION_RUNTIME_CHANGED');
    let current = true;
    issue.mockImplementation(async () => {
      current = false;
      return { containerId: id };
    });

    await expect(
      command.create(name, {}, () => {
        if (!current) throw revoked;
      })
    ).rejects.toBe(revoked);
    expect(issue).toHaveBeenCalledOnce();
  });

  it('keeps a native transport rejection private and holds without retry', async () => {
    const sentinel = 'PRIVATE_SENTINEL';
    issue.mockRejectedValue(Error(sentinel));

    const error = await new PackagedDockerEngineCommand().create(name, {}, () => {}).catch(error => error);
    expect(error).toBeInstanceOf(DockerEmployeeContinuationError);
    expect(error).toMatchObject({ code: unconfirmed, message: unconfirmed });
    expect(error.cause).toBeUndefined();
    expect(String(error.stack)).not.toContain(sentinel);
    expect(issue).toHaveBeenCalledOnce();
  });

  it('reports only the sanitized mount target and allowlisted failure locations', async () => {
    const code = 'DOCKER_CONTINUATION_CREATE_BIND_SOURCE_MISSING';
    issue.mockResolvedValue({ code, missingMountTarget: '/reverie_workspace' });

    const error = await new PackagedDockerEngineCommand().create(name, {}, () => {}).catch(error => error);
    expect(error).toMatchObject({ code, status: 409, cause: { missingMountTarget: '/reverie_workspace' } });
    const diagnostic = dockerContinuationFailureCauses(error);
    expect(diagnostic[0]!.locations.some(x => x.module === 'docker-engine-command')).toBe(true);
    expect(JSON.stringify(diagnostic)).not.toContain('message');
    expect(issue).toHaveBeenCalledOnce();
  });

  it('selects the dedicated Rust preparation mode for the office model', async () => {
    issue.mockResolvedValue({ containerId: id });
    expect(await new PackagedDockerEngineCommand().createOfficeModel('office-model', {})).toBe(id);
    expect(prepared).toHaveBeenCalledExactlyOnceWith('office-model', Buffer.from('{}'), true);
    expect(() => new PackagedDockerEngineCommand('unix:///tmp/other.sock')).toThrow();
  });
});

describe('removal of a never-started reprovision source', () => {
  const source = 'reverie-boxed-source-' + 'a'.repeat(64);
  const setup = (row: Record<string, unknown> | null) => {
    const command = new PackagedDockerEngineCommand(),
      calls: string[][] = [];
    command.run = async (args) => {
      calls.push([...args]);
      if (args[1] === 'inspect') {
        if (!row) throw Error('No such container');
        return JSON.stringify([row]);
      }
      return '';
    };
    return { command, calls };
  };
  const created = { Id: id, Name: '/' + source, State: { Status: 'created', Running: false, Pid: 0 } };
  it('removes exactly the named created container, never by force', async () => {
    const { command, calls } = setup(created);
    const current = vi.fn();
    await command.removeCreatedSource(source, id, current);
    expect(calls).toEqual([
      ['container', 'inspect', id],
      ['container', 'rm', id],
    ]);
    expect(current).toHaveBeenCalledTimes(2);
  });
  it.each([
    ['another name', { ...created, Name: '/reverie-boxed-' + 'a'.repeat(64) }],
    ['another container', { ...created, Id: 'c'.repeat(64) }],
    ['a running container', { ...created, State: { Status: 'running', Running: true, Pid: 7 } }],
    ['an exited container', { ...created, State: { Status: 'exited', Running: false, Pid: 0 } }],
  ])('refuses %s', async (_name, row) => {
    const { command, calls } = setup(row);
    await expect(command.removeCreatedSource(source, id, () => {})).rejects.toMatchObject({
      code: 'DOCKER_REPROVISION_SOURCE_NOT_REMOVABLE',
    });
    expect(calls).toEqual([['container', 'inspect', id]]);
  });
  it('refuses any other container family and revoked authority before the Engine', async () => {
    for (const other of [name, 'reverie-boxed-storage-' + 'a'.repeat(64), 'reverie-boxed-source-short']) {
      const { command, calls } = setup(created);
      await expect(command.removeCreatedSource(other, id, () => {})).rejects.toThrow('Fixed reprovision source');
      expect(calls).toEqual([]);
    }
    const { command, calls } = setup(created);
    await expect(
      command.removeCreatedSource(source, id, () => {
        throw Error('revoked');
      })
    ).rejects.toThrow('revoked');
    expect(calls).toEqual([]);
  });
});
