import { afterEach, describe, expect, it, vi } from 'vitest';
import { spawnSync } from 'node:child_process';
import { DOCKER_NATIVE_PROVIDER_PROBE } from '../src/docker-employee-provider-view-native.js';
import { dockerPlanSourceFixture as fixture, PLAN_INIT_ROLE } from './helpers/docker-plan-source-fixture.js';
const hex = (c: string) => c.repeat(64),
  uuid = (n: number) => n.toString().padStart(8, '0') + '-0000-4000-8000-000000000001';
describe('native plan source observation independent of disposable viewer', () => {
  it('uses the fixed native init role twice for its bound image', async () => {
    const f = fixture(true, undefined, 'v1');
    const proof = await f.reader.capture(f.row, f.binding, () => {}, true);
    expect(proof.observation(f.row, f.binding)).toMatchObject({ init: { startTicks: '123' } });
    const commands = vi.mocked(f.command.run).mock.calls.map(([args]) => args);
    expect(commands.filter((args) => args.includes(PLAN_INIT_ROLE)).map((args) => args.slice(-3)))
      .toEqual(Array.from({ length: 2 }, () => [f.binding.containerId, DOCKER_NATIVE_PROVIDER_PROBE, PLAN_INIT_ROLE]));
    expect(commands.some((args) => args.includes('-e'))).toBe(false);
  });
  it('holds a labelled source when its declared native probe fails', async () => {
    const f = fixture(true, undefined, 'v1');
    const original = vi.mocked(f.command.run).getMockImplementation()!;
    vi.mocked(f.command.run).mockImplementation(async (args) => {
      if (args.includes(PLAN_INIT_ROLE)) throw Error('native unavailable');
      return original(args);
    });
    await expect(f.reader.capture(f.row, f.binding, () => {}, true)).rejects.toThrow('DOCKER_PLAN_SOURCE_UNCONFIRMED');
    expect(vi.mocked(f.command.run).mock.calls.some(([args]) => args.includes('-e'))).toBe(false);
  });
  it('keeps actual dynamic-loader output from corrupting the fixed init JSON', async () => {
    const f = fixture();
    const original = vi.mocked(f.command.run).getMockImplementation()!;
    vi.mocked(f.command.run).mockImplementation(async (args) => {
      if (args.at(-1) !== PLAN_INIT_ROLE) return original(args);
      const env: Record<string, string> = {};
      for (let i = 1; args[i] === '--env'; i += 2) {
        const value = args[i + 1]!;
        const equals = value.indexOf('=');
        // Docker exec's Env entries without '=' remove an inherited key.
        if (equals >= 0) env[value.slice(0, equals)] = value.slice(equals + 1);
      }
      const child = spawnSync(process.execPath, ['-e', 'process.stdout.write(JSON.stringify({startTicks:"123"}))'], {
        env,
        encoding: 'utf8',
        timeout: 5000,
      });
      expect(child.error).toBeUndefined();
      expect(child.status).toBe(0);
      expect(child.stderr).toBe('');
      return child.stdout;
    });
    const proof = await f.reader.capture(f.row, f.binding, () => {}, true);
    expect(proof.observation(f.row, f.binding)).toMatchObject({ init: { startTicks: '123' } });
    expect(f.command.create).not.toHaveBeenCalled();
  });
  it.each([
    'AT_SYSINFO: PRIVATE_NATIVE_OUTPUT',
    '{"startTicks":"0"}',
    '{"startTicks":"123","extra":"PRIVATE_NATIVE_OUTPUT"}',
  ])('reports malformed native init output as a bounded refusal (%s)', async (output) => {
    const f = fixture();
    const original = vi.mocked(f.command.run).getMockImplementation()!;
    vi.mocked(f.command.run).mockImplementation(async (args) =>
      args.at(-1) === PLAN_INIT_ROLE ? output : original(args)
    );
    const error = await f.reader.capture(f.row, f.binding, () => {}, true).catch((error: unknown) => error);
    expect(error).toMatchObject({ code: 'DOCKER_PLAN_SOURCE_UNCONFIRMED', message: 'DOCKER_PLAN_SOURCE_UNCONFIRMED' });
    expect(String(error)).not.toContain('PRIVATE_NATIVE_OUTPUT');
    expect(f.command.create).not.toHaveBeenCalled();
  });
  it('permits explicit force when actual bound init is healthy and viewer is absent', async () => {
    const f = fixture();
    const proof = await f.reader.capture(f.row, f.binding, () => {}, true);
    expect(proof.observation(f.row, f.binding)).toEqual({
      kind: 'running',
      init: { pid: 100, startTicks: '123' },
      provider: { kind: 'unobserved' },
    });
    expect(f.qualifyImage).toHaveBeenCalledOnce();
    expect(f.command.create).not.toHaveBeenCalled();
    expect(
      vi
        .mocked(f.command.run)
        .mock.calls.every(([a]) => ['exec', 'container'].includes(a[0]!) && a[1] !== 'start' && a[1] !== 'stop')
    ).toBe(true);
  });
  it('accepts a genuinely stopped CID for force without inventing a birth or viewer', async () => {
    const f = fixture(false),
      proof = await f.reader.capture(f.row, f.binding, () => {}, true);
    expect(proof.observation(f.row, f.binding)).toMatchObject({
      kind: 'stopped',
      terminalStateDigest: expect.any(String),
    });
    expect(f.view).not.toHaveBeenCalled();
    expect(vi.mocked(f.command.run).mock.calls.every(([a]) => a[0] === 'container' && a[1] === 'inspect')).toBe(true);
  });
  it('accepts Docker re-encoding unset DNS on a stopped source without relaxing its binding', async () => {
    const f = fixture(false, null);
    f.raw.HostConfig.Dns = [];
    const proof = await f.reader.capture(f.row, f.binding, () => {}, true);
    expect(proof.observation(f.row, f.binding).kind).toBe('stopped');
    f.raw.HostConfig.Dns = ['192.0.2.1'];
    await expect(f.reader.capture(f.row, f.binding, () => {}, true)).rejects.toThrow('DOCKER_PLAN_SOURCE_UNCONFIRMED');
    f.raw.HostConfig.Dns = [];
    f.raw.HostConfig.Privileged = true;
    await expect(f.reader.capture(f.row, f.binding, () => {}, true)).rejects.toThrow();
  });
  it.each([true, false])(
    'refuses cooperative move when source has no genuine busy/idle provider proof (running=%s)',
    async (running) => {
      const f = fixture(running);
      await expect(f.reader.capture(f.row, f.binding, () => {}, false)).rejects.toThrow();
    }
  );
  it.each([
    'CID',
    'operation',
    'generation',
    'image',
    'home',
    'restart',
    'manifest',
    'malformed',
    'init-change',
  ] as const)('refuses changed actual %s without effects', async (change) => {
    const f = fixture();
    if (change === 'CID') f.raw.Id = hex('0');
    if (change === 'operation') f.raw.Config.Labels!['reverie.boxed.operation'] = uuid(7);
    if (change === 'generation') f.raw.Config.Labels!['reverie.boxed.generation'] = '2';
    if (change === 'image') f.raw.Image = 'sha256:' + hex('0');
    if (change === 'home') f.raw.Mounts[0]!.Source = '/foreign';
    if (change === 'restart') f.raw.HostConfig.RestartPolicy = { Name: 'always' };
    if (change === 'manifest') f.raw.Config.Labels!['org.reverie.worker-client.manifest'] = hex('0');
    if (change === 'malformed') f.raw.State.Pid = 'unknown';
    if (change === 'init-change') f.afterInit(() => f.ticks('456'));
    await expect(f.reader.capture(f.row, f.binding, () => {}, true)).rejects.toThrow();
    expect(f.command.create).not.toHaveBeenCalled();
  });
  it('cannot downgrade a revocation during failed view capture to force authority', async () => {
    const f = fixture();
    let current = true;
    f.view.mockImplementation(async () => {
      current = false;
      throw Error('viewer absent');
    });
    await expect(
      f.reader.capture(
        f.row,
        f.binding,
        () => {
          if (!current) throw Error('revoked');
        },
        true
      )
    ).rejects.toThrow('revoked');
  });
  it('uses actual bound source image and revokes a retained proof when canonical scope changes', async () => {
    const f = fixture();
    let current = true;
    const proof = await f.reader.capture(
      f.row,
      f.binding,
      () => {
        if (!current) throw Error('changed');
      },
      true
    );
    current = false;
    expect(() => proof.require(f.row, f.binding)).toThrow('changed');
    current = true;
    expect(() => proof.require(f.row, f.binding)).toThrow();
  });
});
describe('native source fact origin after image qualification', () => {
  afterEach(() => vi.restoreAllMocks());

  it('logs one bounded static expiry stack without source or credential data', async () => {
    const f = fixture(),
      warning = vi.spyOn(console, 'warn').mockImplementation(() => {});
    let clock = 1000;
    vi.spyOn(performance, 'now').mockImplementation(() => clock);
    const proof = await f.reader.capture(f.row, f.binding, () => {}, true);
    clock += 20_000;
    expect(() => proof.require(f.row, f.binding)).not.toThrow();
    expect(warning).not.toHaveBeenCalled();
    clock++;
    expect(() => proof.require(f.row, f.binding)).toThrow('DOCKER_PLAN_SOURCE_UNCONFIRMED');
    expect(warning).toHaveBeenCalledOnce();
    const [message, detail] = warning.mock.calls[0]!;
    expect(message).toBe('[docker-plan-source] proof expired');
    expect(Object.keys(detail).sort()).toEqual(['ageMs', 'stack']);
    expect(detail.ageMs).toBe(20_001);
    expect(Number.isFinite(detail.ageMs)).toBe(true);
    expect(detail.stack).toContain('DockerPlanSourceProof.require');
    expect(detail.stack.length).toBeLessThanOrEqual(4096);
    expect(detail.stack.split('\n').length).toBeLessThanOrEqual(9);
    const serialized = JSON.stringify(warning.mock.calls);
    for (const value of [
      f.binding.containerId,
      f.binding.sessionId,
      f.row.employeeId,
      f.row.workerImage.clientManifestDigest,
    ])
      expect(serialized).not.toContain(value);
    clock = 1000;
    expect(() => proof.require(f.row, f.binding)).toThrow('DOCKER_PLAN_SOURCE_UNCONFIRMED');
    expect(warning).toHaveBeenCalledOnce();
  });

  it('preserves the original sticky refusal when the diagnostic sink fails', async () => {
    const f = fixture(),
      warning = vi.spyOn(console, 'warn').mockImplementation(() => {
        throw Error('sink unavailable');
      });
    let clock = 1000;
    vi.spyOn(performance, 'now').mockImplementation(() => clock);
    const proof = await f.reader.capture(f.row, f.binding, () => {}, true);
    clock += 20_001;
    expect(() => proof.require(f.row, f.binding)).toThrow('DOCKER_PLAN_SOURCE_UNCONFIRMED');
    expect(() => proof.require(f.row, f.binding)).toThrow('DOCKER_PLAN_SOURCE_UNCONFIRMED');
    expect(warning).toHaveBeenCalledOnce();
  });

  it('does not log arbitrary current-scope failures as proof expiry', async () => {
    const f = fixture(),
      warning = vi.spyOn(console, 'warn').mockImplementation(() => {});
    let current = true;
    const proof = await f.reader.capture(
      f.row,
      f.binding,
      () => {
        if (!current) throw Error('private current-scope diagnostic sentinel');
      },
      true
    );
    current = false;
    expect(() => proof.require(f.row, f.binding)).toThrow('private current-scope diagnostic sentinel');
    expect(warning).not.toHaveBeenCalled();
  });

  it.each([true, false])('samples fresh native facts after a long prerequisite (running=%s)', async (running) => {
    const f = fixture(running);
    let clock = 1000;
    vi.spyOn(performance, 'now').mockImplementation(() => clock);
    f.qualifyImage.mockImplementation(async () => {
      // Image qualification may make preliminary native reads. Returned facts
      // still come from the subsequent fresh SourceReader first/last samples.
      await f.command.run(['container', 'inspect', f.binding.containerId]);
      clock += 21_000;
    });
    const proof = await f.reader.capture(f.row, f.binding, () => {}, true);
    expect(proof.observation(f.row, f.binding).kind).toBe(running ? 'running' : 'stopped');
    clock += 20_000;
    expect(() => proof.require(f.row, f.binding)).not.toThrow();
    clock++;
    expect(() => proof.require(f.row, f.binding)).toThrow('DOCKER_PLAN_SOURCE_UNCONFIRMED');
    clock = 7000;
    expect(() => proof.require(f.row, f.binding)).toThrow('DOCKER_PLAN_SOURCE_UNCONFIRMED');
    expect(f.command.create).not.toHaveBeenCalled();
  });

  it.each([true, false])(
    'counts a slow first native sample inside the same five seconds (running=%s)',
    async (running) => {
      const f = fixture(running);
      let clock = 1000;
      vi.spyOn(performance, 'now').mockImplementation(() => clock);
      const read = vi.mocked(f.command.run).getMockImplementation()!;
      let first = true;
      vi.mocked(f.command.run).mockImplementation(async (args) => {
        const reply = await read(args);
        if (first && args[0] === 'container' && args[1] === 'inspect') {
          first = false;
          clock += 20_001;
        }
        return reply;
      });
      await expect(f.reader.capture(f.row, f.binding, () => {}, true)).rejects.toThrow(
        'DOCKER_PLAN_SOURCE_UNCONFIRMED'
      );
      expect(f.command.create).not.toHaveBeenCalled();
    }
  );

  it.each(['installed-client', 'provider-read'] as const)('keeps %s within the native fact lifetime', async (phase) => {
    const f = fixture();
    let clock = 1000;
    vi.spyOn(performance, 'now').mockImplementation(() => clock);
    if (phase === 'installed-client') {
      const read = vi.mocked(f.command.run).getMockImplementation()!;
      vi.mocked(f.command.run).mockImplementation(async (args) => {
        const reply = await read(args);
        if (args.includes('status')) clock += 20_001;
        return reply;
      });
    } else {
      f.view.mockImplementation(async () => {
        clock += 20_001;
        throw Error('viewer absent');
      });
    }
    await expect(f.reader.capture(f.row, f.binding, () => {}, true)).rejects.toThrow('DOCKER_PLAN_SOURCE_UNCONFIRMED');
    expect(f.command.create).not.toHaveBeenCalled();
  });

  it.each(['image-failure', 'revoked', 'row-changed'] as const)(
    'refuses a prerequisite %s before fresh native sampling',
    async (change) => {
      const f = fixture();
      let clock = 1000,
        admitted = true;
      vi.spyOn(performance, 'now').mockImplementation(() => clock);
      f.qualifyImage.mockImplementation(async () => {
        clock += 21_000;
        if (change === 'image-failure') throw Error('image qualification refused');
        if (change === 'revoked') admitted = false;
        else f.row.sourceDigest = hex('0');
      });
      await expect(
        f.reader.capture(
          f.row,
          f.binding,
          () => {
            if (!admitted) throw Error('revoked');
          },
          true
        )
      ).rejects.toThrow();
      expect(f.command.run).not.toHaveBeenCalled();
      expect(f.command.create).not.toHaveBeenCalled();
    }
  );
});
