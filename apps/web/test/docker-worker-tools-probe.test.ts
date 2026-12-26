import { afterEach, describe, expect, it } from 'vitest';
import { spawnSync } from 'node:child_process';
import { chmod, mkdtemp, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { DockerEmployeeContinuationError } from '../src/docker-employee-continuation.js';
import {
  DOCKER_NATIVE_PROVIDER_PROBE,
  DOCKER_PROVIDER_VIEW_NO_TOOLS,
  DOCKER_PROVIDER_VIEW_PROGRAM,
  DOCKER_PROVIDER_VIEW_TMUX,
} from '../src/docker-employee-provider-view-native.js';
import {
  DOCKER_WORKER_TOOLS_PROBE_PROGRAM,
  probeWorkerTools,
  readWorkerToolsProbe,
  workerToolsProbeConfiguration,
  workerToolsProbeName,
} from '../src/docker-worker-tools-probe.js';
import { nativeOffice } from '../src/owner-auth/native-module.js';

const image = 'sha256:' + 'e'.repeat(64),
  cid = 'c'.repeat(64),
  name = 'reverie-boxed-tools-probe-' + 'e'.repeat(32),
  purpose = 'boxed-worker-tools-probe-v1';
const cleanups: (() => Promise<void>)[] = [];
afterEach(async () => {
  for (const cleanup of cleanups.splice(0)) await cleanup();
});
function report(presence: Record<string, unknown>, tmux: Record<string, unknown>): string {
  return (
    JSON.stringify({
      version: 1,
      purpose: 'reverie-worker-tools-probe-v1',
      presence: { status: 0, output: 'ABSENT\n', failed: false, ...presence },
      tmux: { status: 0, output: 'tmux 3.6a\n', failed: false, missing: false, ...tmux },
    }) + '\n'
  );
}

describe('reading the probe of a laptop image', () => {
  it('uses the native image qualification command for the v1 provider probe', () => {
    expect(workerToolsProbeConfiguration(image, true)).toMatchObject({
      Entrypoint: [DOCKER_NATIVE_PROVIDER_PROBE],
      Cmd: ['probe-provider-tools'],
      NetworkDisabled: true,
      HostConfig: { ReadonlyRootfs: true, CapDrop: ['ALL'], SecurityOpt: ['no-new-privileges'] },
    });
  });

  it('recognizes the image builder label through native image observation', async () => {
    const client = 'b'.repeat(64);
    const tools = 'a'.repeat(64);
    const observed = await nativeOffice().officeObserveLaptopImage(
      JSON.stringify({ imageId: image, clientManifestDigest: client }),
      async (args) => args[1] === 'ls' ? image + '\n' : JSON.stringify([{
        Id: image,
        Config: { Labels: {
          'org.reverie.worker-client.manifest': client,
          'org.reverie.worker-tools.manifest': tools,
        } },
      }])
    );
    expect(JSON.parse(observed)).toEqual({ kind: 'labelled', toolsManifestDigest: tools, nativeProbe: false, planSource: false });
  });

  it('takes the presence read that answers and a tmux that gives its version for an image an agent can run in', () => {
    expect(readWorkerToolsProbe(report({}, {}))).toEqual({ kind: 'usable', tmux: 'tmux 3.6a' });
    // Whatever node printed before the report is not the report.
    expect(readWorkerToolsProbe('(node:1) Warning: something\n' + report({}, {}))).toEqual({
      kind: 'usable',
      tmux: 'tmux 3.6a',
    });
  });

  it('says the image cannot host an agent only for the two answers that show it', () => {
    // The laptop image of 2026-12-10: the presence read finds no tmux, and none can be executed.
    expect(
      readWorkerToolsProbe(
        report({ output: DOCKER_PROVIDER_VIEW_NO_TOOLS }, { status: null, output: '', failed: true, missing: true })
      )
    ).toEqual({
      kind: 'no-tools',
      why: 'it has no tmux under /opt/reverie-worker-tools (the worker tools were not built in)',
    });
    expect(readWorkerToolsProbe(report({}, { status: null, output: '', failed: true, missing: true }))).toEqual({
      kind: 'no-tools',
      why: 'its tmux under /opt/reverie-worker-tools cannot be executed',
    });
  });

  it('calls everything else unknown, which no caller takes for a refusal', () => {
    for (const output of [
      '',
      'Error: Cannot find module\n',
      '{"version":2}\n',
      report({ status: 1, output: '' }, {}),
      report({ output: '{"paneId":"%0"}\n' }, {}),
      report({ failed: true }, {}),
      report({}, { status: 1, output: '' }),
      report({}, { output: 'tmux: need UTF-8 locale (LC_CTYPE) but have ANSI_X3.4-1968\n', status: 1 }),
      report({}, { output: 'something else\n' }),
    ])
      expect(readWorkerToolsProbe(output).kind, output).toBe('unknown');
  });
});

describe('the probe program itself', () => {
  /** Runs the fixed program as the probe container does, with a stand-in for the presence read and for tmux. */
  async function run(presence: string, tmux: string | null) {
    const directory = await mkdtemp(join(tmpdir(), 'tools-probe-'));
    cleanups.push(() => rm(directory, { recursive: true, force: true }));
    const program = join(directory, 'tmux');
    if (tmux !== null) {
      // An executable that answers as tmux would; made here, never part of the repository.
      await writeFile(program, `#!${process.execPath}\n${tmux}\n`);
      await chmod(program, 0o755);
    }
    const result = spawnSync(
      process.execPath,
      [
        '--input-type=commonjs',
        '-e',
        DOCKER_WORKER_TOOLS_PROBE_PROGRAM,
        '--',
        presence,
        program,
        '00000000-0000-4000-8000-000000000001',
        '00000000-0000-4000-8000-000000000002',
      ],
      { encoding: 'utf8', timeout: 20_000 }
    );
    expect(result.status, result.stderr).toBe(0);
    return readWorkerToolsProbe(result.stdout);
  }
  const absent = `if (process.argv.slice(1).join(' ') !== 'presence 00000000-0000-4000-8000-000000000001 00000000-0000-4000-8000-000000000002 none') process.exit(9); process.stdout.write('ABSENT\\n');`;
  const version = `if (process.argv[2] !== '-V' || process.env.LC_ALL !== 'C.UTF-8' || process.env.LOCALE_ARCHIVE !== '/opt/reverie-worker-tools/share/locale/locale-archive') process.exit(1); process.stdout.write('tmux 3.6a\\n');`;

  it('asks the presence read exactly as the office does and tmux for its version with a UTF-8 locale', async () => {
    expect(await run(absent, version)).toEqual({ kind: 'usable', tmux: 'tmux 3.6a' });
  });

  it('reports an image without tmux and one whose read says so', async () => {
    expect(await run(absent, null)).toMatchObject({ kind: 'no-tools' });
    expect(await run(`process.stdout.write(${JSON.stringify(DOCKER_PROVIDER_VIEW_NO_TOOLS)});`, null)).toEqual({
      kind: 'no-tools',
      why: 'it has no tmux under /opt/reverie-worker-tools (the worker tools were not built in)',
    });
  });

  it('reports a read that refuses, or a tmux that does not answer, as unknown', async () => {
    expect(await run(`throw Error('Existing Docker provider view unavailable');`, version)).toMatchObject({
      kind: 'unknown',
    });
    expect(await run(absent, `process.exit(1);`)).toMatchObject({ kind: 'unknown' });
  });
});

describe('running the probe in a throwaway container', () => {
  interface Fake {
    listed: string[];
    state: Record<string, unknown>[];
    logs: string;
    fail?: string;
    calls: string[];
    created: Record<string, unknown>[];
  }
  function engine(overrides: Partial<Fake> = {}) {
    const fake: Fake = {
      listed: [],
      state: [{ Status: 'exited', Running: false, ExitCode: 0 }],
      logs: report({}, {}),
      calls: [],
      created: [],
      ...overrides,
    };
    const inspected = (state: Record<string, unknown>) =>
      JSON.stringify([
        {
          Id: cid,
          Name: '/' + name,
          Image: image,
          State: state,
          Config: { Labels: { 'org.reverie.purpose': purpose } },
        },
      ]);
    return {
      fake,
      command: {
        run: async (args: readonly string[]) => {
          const call = args.slice(0, 2).join(' ');
          fake.calls.push(args[0] === 'container' && args[1] === 'ls' ? 'container ls' : args.join(' '));
          if (fake.fail === call) throw Error('Cannot connect to the Docker daemon');
          if (call === 'container ls') return fake.listed.join('\n') + (fake.listed.length ? '\n' : '');
          if (call === 'container inspect')
            return inspected(fake.state.length > 1 ? fake.state.shift()! : fake.state[0]!);
          if (call === 'container logs') return fake.logs;
          return '';
        },
        create: async (given: string, configuration: Readonly<Record<string, unknown>>, current: () => void) => {
          current();
          fake.calls.push('create ' + given);
          fake.created.push({ ...configuration });
          if (fake.fail === 'create') throw new DockerEmployeeContinuationError('DOCKER_CONTINUATION_CREATE_UNCONFIRMED');
          return cid;
        },
      },
    };
  }
  const noWait = async () => {};

  it('runs the office’s own presence read and tmux in the image, with nothing of any employee, and removes it', async () => {
    const { fake, command } = engine();
    expect(await probeWorkerTools(command, image, () => {}, noWait)).toEqual({ kind: 'usable', tmux: 'tmux 3.6a' });
    expect(fake.calls).toEqual([
      'container ls',
      'create ' + name,
      'container start ' + cid,
      'container inspect ' + cid,
      'container logs ' + cid,
      'container rm ' + cid,
    ]);
    expect(workerToolsProbeName(image)).toBe(name);
    const [created] = fake.created;
    expect(created).toEqual(workerToolsProbeConfiguration(image));
    expect(created).toMatchObject({
      Image: image,
      Entrypoint: ['/opt/reverie-worker-client/bin/node'],
      NetworkDisabled: true,
      Labels: { 'org.reverie.purpose': purpose },
    });
    const cmd = created!.Cmd as string[];
    expect(cmd.slice(0, 4)).toEqual(['--input-type=commonjs', '-e', DOCKER_WORKER_TOOLS_PROBE_PROGRAM, '--']);
    // The very program whose failure took the employee down, and the very tmux it looks for.
    expect(cmd.slice(4, 6)).toEqual([DOCKER_PROVIDER_VIEW_PROGRAM, DOCKER_PROVIDER_VIEW_TMUX]);
    const host = created!.HostConfig as Record<string, unknown>;
    expect(host).toMatchObject({
      ReadonlyRootfs: true,
      CapDrop: ['ALL'],
      SecurityOpt: ['no-new-privileges'],
      NetworkMode: 'none',
      RestartPolicy: { Name: 'no' },
    });
    // No mount, no pool, no user of an employee, no GPU: it is not a laptop and touches nothing of one.
    for (const key of ['Mounts', 'Binds', 'CgroupParent', 'DeviceRequests'])
      expect(host[key], key).toBeUndefined();
    expect(created!.User).toBeUndefined();
  });

  it('answers what the probe found, and removes the container whatever that was', async () => {
    const { fake, command } = engine({
      logs: report({ output: DOCKER_PROVIDER_VIEW_NO_TOOLS }, { status: null, output: '', failed: true, missing: true }),
    });
    expect(await probeWorkerTools(command, image, () => {}, noWait)).toMatchObject({ kind: 'no-tools' });
    expect(fake.calls.at(-1)).toBe('container rm ' + cid);
  });

  it('waits for a probe that still runs, and gives one up at its deadline without forcing anything', async () => {
    const running = { Status: 'running', Running: true };
    const waited = engine({ state: [running, running, { Status: 'exited', Running: false, ExitCode: 0 }] });
    expect(await probeWorkerTools(waited.command, image, () => {}, noWait)).toMatchObject({ kind: 'usable' });
    let clock = 0;
    const stuck = engine({ state: [running] });
    expect(
      await probeWorkerTools(
        stuck.command,
        image,
        () => {},
        async () => void (clock += 10_000),
        () => clock
      )
    ).toEqual({ kind: 'unknown', why: 'the check did not finish in time' });
    expect(stuck.fake.calls.some((call) => call.includes('--force'))).toBe(false);
  });

  it('is unknown, never a refusal of the image, when the container engine fails at any step', async () => {
    for (const fail of ['container ls', 'create', 'container start', 'container inspect', 'container logs']) {
      const { command } = engine({ fail });
      expect((await probeWorkerTools(command, image, () => {}, noWait)).kind, fail).toBe('unknown');
    }
  });

  it('removes what an office that stopped mid-probe left behind, and only that', async () => {
    const left = engine({ listed: [cid] });
    expect(await probeWorkerTools(left.command, image, () => {}, noWait)).toMatchObject({ kind: 'usable' });
    expect(left.fake.calls.slice(0, 4)).toEqual([
      'container ls',
      'container inspect ' + cid,
      'container rm ' + cid,
      'create ' + name,
    ]);
    const running = engine({ listed: [cid], state: [{ Status: 'running', Running: true }] });
    expect(await probeWorkerTools(running.command, image, () => {}, noWait)).toMatchObject({ kind: 'unknown' });
    expect(running.fake.calls).toEqual(['container ls', 'container inspect ' + cid]);
    const many = engine({ listed: [cid, 'd'.repeat(64)] });
    expect(await probeWorkerTools(many.command, image, () => {}, noWait)).toMatchObject({ kind: 'unknown' });
    expect(many.fake.calls).toEqual(['container ls']);
  });

  it('stops when the office is no longer the one that began the probe', async () => {
    const { command } = engine();
    await expect(
      probeWorkerTools(
        command,
        image,
        () => {
          throw new DockerEmployeeContinuationError('DOCKER_CONTINUATION_RUNTIME_CHANGED');
        },
        noWait
      )
    ).rejects.toMatchObject({ code: 'DOCKER_CONTINUATION_RUNTIME_CHANGED' });
    expect(() => workerToolsProbeConfiguration('reverie-boxed-worker:latest')).toThrow();
  });
});
