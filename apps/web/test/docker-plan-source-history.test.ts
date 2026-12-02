/** Where a stopped laptop keeps its conversations, and the fixed helper that takes write access to that history away
 * from others before the source read. The programs run for real on private test folders; only the fixed home path
 * is projected. This does not claim Docker mount or image acceptance. */
import { afterEach, describe, it, expect, vi } from 'vitest';
import fs from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { spawnSync } from 'node:child_process';
import {
  DOCKER_PLAN_HISTORY_NARROW_PROGRAM,
  dockerPlanHistoryNarrowConfiguration,
  dockerPlanHistoryNarrowName,
  dockerPlanSourceConfigPath,
  dockerPlanSourceConfigRelative,
  narrowDockerPlanSourceHistory,
  readDockerPlanHistoryNarrowResult,
  type DockerPlanHistoryNarrowSpec,
} from '../src/docker-plan-source-history.js';
import { DOCKER_PLAN_SOURCE_READ_PROGRAM } from '../src/docker-plan-source-native.js';

const HOME_SOURCE = '/home/owner/reverie/runtime/workers/employees/e1/home';
const nativeId = '12345678-1234-4234-8234-123456789abc';
const roots: string[] = [];
afterEach(() => {
  for (const root of roots.splice(0)) fs.rmSync(root, { recursive: true, force: true });
});
const bind = (Source: string, Destination: string) => ({ Type: 'bind', Source, Destination });

describe('the provider folder of a stopped laptop', () => {
  it('is the folder of a sign-in seat inside the home, read through the home', () => {
    const mounts = [
      bind(HOME_SOURCE, '/home/agent'),
      bind(HOME_SOURCE + '/.reverie/seat-auth/anthropic-a', '/instances/default/console/accounts/anthropic-a'),
    ];
    expect(
      dockerPlanSourceConfigRelative('/instances/default/console/accounts/anthropic-a', mounts, HOME_SOURCE)
    ).toEqual(['.reverie', 'seat-auth', 'anthropic-a']);
  });
  it('is the seat of the account when only the agent, not the laptop, was told of it', () => {
    const seat = '/instances/default/console/accounts/anthropic-a',
      mounts = [bind(HOME_SOURCE, '/home/agent'), bind(HOME_SOURCE + '/.reverie/seat-auth/anthropic-a', seat)];
    expect(dockerPlanSourceConfigPath('anthropic', undefined, mounts, 'anthropic-a')).toBe(seat);
    expect(dockerPlanSourceConfigPath('anthropic', '/home/agent/x', mounts, 'anthropic-a')).toBe('/home/agent/x');
    expect(dockerPlanSourceConfigPath('anthropic', undefined, mounts, 'anthropic-b')).toBe('/home/agent/.claude');
  });
  it('is the generation folder an earlier move left in the home', () => {
    const path = '/home/agent/.reverie/plan-moves/op/generation-abc/claude';
    expect(dockerPlanSourceConfigRelative(path, [bind(HOME_SOURCE, '/home/agent')], HOME_SOURCE)).toEqual([
      '.reverie',
      'plan-moves',
      'op',
      'generation-abc',
      'claude',
    ]);
    expect(
      dockerPlanSourceConfigRelative('/home/agent/.claude', [bind(HOME_SOURCE, '/home/agent')], HOME_SOURCE)
    ).toEqual(['.claude']);
  });
  it('is not in the home when an office account folder is bound to the laptop', () => {
    const mounts = [
      bind(HOME_SOURCE, '/home/agent'),
      bind(
        '/home/owner/reverie/companies/default/accounts/anthropic-a',
        '/instances/default/console/accounts/anthropic-a'
      ),
    ];
    expect(
      dockerPlanSourceConfigRelative('/instances/default/console/accounts/anthropic-a', mounts, HOME_SOURCE)
    ).toBeUndefined();
  });
  it.each([
    ['an unnormalized path', '/home/agent/../agent/.claude', [bind(HOME_SOURCE, '/home/agent')]],
    ['the home itself', '/home/agent', [bind(HOME_SOURCE, '/home/agent')]],
    ['no bind', '/elsewhere/.claude', [bind(HOME_SOURCE, '/home/agent')]],
    ['a home prefix that is another folder', '/x', [bind(HOME_SOURCE + '-other', '/x')]],
    [
      'two binds at one place',
      '/home/agent/.claude',
      [bind(HOME_SOURCE, '/home/agent'), bind(HOME_SOURCE, '/home/agent')],
    ],
  ])('is refused for %s', (_label, path, mounts) => {
    expect(dockerPlanSourceConfigRelative(path, mounts, HOME_SOURCE)).toBeUndefined();
  });
});

/** A home like a laptop with umask 0 leaves it: the provider folder is private, the history below it is not. */
function home(relative: string[]) {
  const root = fs.mkdtempSync(join(tmpdir(), 'plan-history-'));
  roots.push(root);
  const dir = join(root, 'home');
  fs.mkdirSync(dir, { mode: 0o700 });
  const config = join(dir, ...relative);
  fs.mkdirSync(config, { recursive: true, mode: 0o700 });
  const project = join(config, 'projects', '-reverie-workspace-cases-expert');
  fs.mkdirSync(join(project, nativeId, 'subagents'), { recursive: true });
  for (const path of [join(config, 'projects'), project, join(project, nativeId), join(project, nativeId, 'subagents')])
    fs.chmodSync(path, 0o777);
  const file = join(project, nativeId + '.jsonl');
  fs.writeFileSync(file, 'SYNTHETIC_THREAD\n', { mode: 0o600 });
  fs.writeFileSync(join(project, 'notes.md'), 'x');
  fs.chmodSync(join(project, 'notes.md'), 0o666);
  const stat = fs.statSync(dir, { bigint: true });
  return { root, dir, config, project, file, dev: String(stat.dev), ino: String(stat.ino) };
}
function narrow(h: ReturnType<typeof home>, relative: unknown, history = 'projects') {
  const declaration = "const HOME = '/home/agent';";
  expect(DOCKER_PLAN_HISTORY_NARROW_PROGRAM.split(declaration)).toHaveLength(2);
  const program = DOCKER_PLAN_HISTORY_NARROW_PROGRAM.replace(
    declaration,
    'const HOME = ' + JSON.stringify(h.dir) + ';'
  );
  const r = spawnSync(
    process.execPath,
    ['--input-type=commonjs', '-e', program, '--', JSON.stringify(relative), history],
    {
      encoding: 'utf8',
      timeout: 11000,
      env: { PATH: process.env.PATH },
    }
  );
  return { status: r.status ?? -1, stdout: r.stdout };
}
function read(h: ReturnType<typeof home>, relative: string[]) {
  const declaration = "const HOME='/home/agent',ACCOUNT='/source-account';";
  const program = DOCKER_PLAN_SOURCE_READ_PROGRAM.replace(
    declaration,
    'const HOME=' + JSON.stringify(h.dir) + ",ACCOUNT='/nonexistent';"
  );
  const values = [
    'context',
    h.dev,
    h.ino,
    'anthropic',
    'legacy',
    '',
    '',
    '',
    nativeId,
    '',
    '',
    '',
    JSON.stringify(relative),
  ];
  const r = spawnSync(
    'setpriv',
    [
      '--no-new-privs',
      '--inh-caps=-all',
      '--ambient-caps=-all',
      process.execPath,
      '--input-type=commonjs',
      '-e',
      program,
      '--',
      ...values,
    ],
    {
      encoding: 'utf8',
      timeout: 11000,
      env: { PATH: process.env.PATH },
    }
  );
  return { status: r.status ?? -1, stdout: r.stdout, stderr: r.stderr };
}
const mode = (path: string) => fs.statSync(path).mode & 0o7777;

describe('making a stopped source history readable', () => {
  const seat = ['.reverie', 'seat-auth', 'anthropic-a'];
  it('lets the source read take a seat history that a laptop with umask 0 left writable to others', () => {
    const h = home(seat);
    // Before: the read refuses the history, as it did for the held moves.
    expect(read(h, seat).stderr).toBe('Source metadata refused: custody\n');
    const r = narrow(h, seat);
    expect(r.status).toBe(0);
    expect(JSON.parse(r.stdout)).toEqual({
      version: 1,
      purpose: 'reverie-plan-history-narrowed-v1',
      narrowed: 4,
      home: { dev: h.dev, ino: h.ino },
    });
    const after = read(h, seat);
    expect(after.status, after.stderr).toBe(0);
    expect(JSON.parse(after.stdout).context).toMatchObject({
      source: { kind: 'home', relative: seat },
      roles: ['claude-projects'],
      conversation: { nativeId, relative: ['projects', '-reverie-workspace-cases-expert', nativeId + '.jsonl'] },
    });
  });
  it('takes away only the write access of others, and nothing but directories', () => {
    const h = home(seat);
    narrow(h, seat);
    expect(mode(join(h.config, 'projects'))).toBe(0o755);
    expect(mode(join(h.project, nativeId, 'subagents'))).toBe(0o755);
    expect(mode(join(h.project, 'notes.md'))).toBe(0o666);
    expect(mode(h.file)).toBe(0o600);
    expect(mode(h.config)).toBe(0o700);
    expect(mode(h.dir)).toBe(0o700);
    expect(fs.readFileSync(h.file, 'utf8')).toBe('SYNTHETIC_THREAD\n');
  });
  it('changes nothing when it runs again', () => {
    const h = home(seat);
    narrow(h, seat);
    const again = narrow(h, seat);
    expect(again.status).toBe(0);
    expect(JSON.parse(again.stdout).narrowed).toBe(0);
  });
  it('reads a laptop rebuilt after an earlier plan move, whose history is that move\'s link to a seat', () => {
    const h = home(seat),
      moved = ['.reverie', 'plan-moves', 'op', 'generation-a', 'claude'],
      config = join(h.dir, ...moved);
    fs.mkdirSync(config, { recursive: true, mode: 0o700 });
    fs.symlinkSync('/home/agent/' + seat.join('/') + '/projects', join(config, 'projects'));
    const r = narrow(h, moved);
    expect(r.status, r.stdout).toBe(0);
    expect(JSON.parse(r.stdout).narrowed).toBe(4);
    const after = read(h, moved);
    expect(after.status, after.stderr).toBe(0);
    // The source is the folder that holds the history, so the next move links to it directly.
    expect(JSON.parse(after.stdout).context).toMatchObject({
      source: { kind: 'home', relative: seat, ino: String(fs.statSync(h.config, { bigint: true }).ino) },
      conversation: { nativeId, relative: ['projects', '-reverie-workspace-cases-expert', nativeId + '.jsonl'] },
    });
  });
  it.each([
    ['/instances/default/projects', 'history-link'],
    ['/home/agent/../outside/projects', 'history-link'],
    ['/home/agent/projects', 'history-link'],
    ['/home/agent/.reverie/seat-auth/anthropic-a/sessions', 'history-link'],
    ['../../../../seat-auth/anthropic-a/projects', 'history-link'],
  ])('refuses a history link to %s', (target, reason) => {
    const h = home(seat),
      moved = ['.reverie', 'plan-moves', 'op', 'claude'],
      config = join(h.dir, ...moved);
    fs.mkdirSync(config, { recursive: true, mode: 0o700 });
    fs.symlinkSync(target, join(config, 'projects'));
    expect(narrow(h, moved).stdout).toBe('REFUSED ' + reason + '\n');
    expect(read(h, moved).stderr).toMatch(/^Source metadata refused: (history-link|path)\n$/);
    expect(mode(join(h.config, 'projects'))).toBe(0o777);
  });
  it('never follows a link out of the history', () => {
    const h = home(seat),
      outside = join(h.root, 'outside');
    fs.mkdirSync(outside);
    fs.chmodSync(outside, 0o777);
    fs.symlinkSync(outside, join(h.project, 'linked'));
    expect(narrow(h, seat).status).toBe(0);
    expect(mode(outside)).toBe(0o777);
  });
  it('reports a provider folder without history as nothing to do', () => {
    const h = home(seat);
    fs.rmSync(join(h.config, 'projects'), { recursive: true });
    const r = narrow(h, seat);
    expect(r.status).toBe(0);
    expect(JSON.parse(r.stdout).narrowed).toBe(0);
  });
  it.each([
    [
      'a provider folder others may write',
      'config-mode',
      (h: ReturnType<typeof home>) => fs.chmodSync(h.config, 0o777),
    ],
    ['a home that is not private', 'home-mode', (h: ReturnType<typeof home>) => fs.chmodSync(h.dir, 0o755)],
    [
      'a missing provider folder',
      'config-unreadable',
      (h: ReturnType<typeof home>) => fs.rmSync(h.config, { recursive: true }),
    ],
  ])('refuses %s and changes nothing', (_label, reason, change) => {
    const h = home(seat);
    change(h);
    const r = narrow(h, seat);
    expect(r.status).toBe(3);
    expect(r.stdout).toBe('REFUSED ' + reason + '\n');
    if (fs.existsSync(join(h.config, 'projects'))) expect(mode(join(h.config, 'projects'))).toBe(0o777);
  });
  it.each([[['..']], [['a/b']], [[]], ['not-a-list']])('refuses the folder path %j', (relative) => {
    const h = home(seat);
    expect(narrow(h, relative).stdout).toBe('REFUSED arguments\n');
    expect(narrow(h, seat, 'other').stdout).toBe('REFUSED arguments\n');
  });
});

describe('the narrowing helper container', () => {
  const name = dockerPlanHistoryNarrowName('7'.repeat(64), 'force-move'),
    id = 'c'.repeat(64),
    spec: DockerPlanHistoryNarrowSpec = {
      imageId: 'sha256:' + 'a'.repeat(64),
      user: '1000:100',
      homeSource: HOME_SOURCE,
      relative: ['.reverie', 'seat-auth', 'anthropic-a'],
      provider: 'anthropic',
    },
    ok = JSON.stringify({
      version: 1,
      purpose: 'reverie-plan-history-narrowed-v1',
      narrowed: 2,
      home: { dev: '1', ino: '2' },
    });
  const timing = (deadline = 1000) => {
    let now = 0;
    return { waitMs: deadline, pollMs: 100, sleep: async (ms: number) => void (now += ms), now: () => now };
  };
  function engine(
    options: { listed?: boolean; status?: string; exitCode?: number; output?: string; foreign?: boolean } = {}
  ) {
    const configuration = dockerPlanHistoryNarrowConfiguration(spec);
    let status = options.status ?? 'created';
    const calls: string[] = [];
    const row = () => ({
      Id: id,
      Name: '/' + name,
      Image: spec.imageId,
      State: { Status: status, Running: status === 'running', ExitCode: options.exitCode ?? 0 },
      Config: {
        User: spec.user,
        Entrypoint: configuration.Entrypoint,
        Cmd: options.foreign ? ['-e', 'other'] : configuration.Cmd,
        Labels: configuration.Labels,
      },
      HostConfig: { Privileged: false, NetworkMode: 'none' },
      Mounts: [{ Type: 'bind', Source: spec.homeSource, Destination: '/home/agent' }],
    });
    const command = {
      create: vi.fn(async () => {
        calls.push('create');
        return id;
      }),
      run: vi.fn(async (args: readonly string[]) => {
        calls.push(args.slice(0, 2).join(' '));
        if (args[1] === 'ls') return options.listed ? id + '\n' : '';
        if (args[1] === 'inspect') return JSON.stringify([row()]);
        if (args[1] === 'start') {
          if (status === 'created') status = 'exited';
          return id;
        }
        if (args[1] === 'logs') return options.output ?? ok + '\n';
        if (args[1] === 'rm') return id;
        throw Error('Unexpected operation');
      }),
    };
    return { command, calls };
  }
  it('makes one networkless helper of the target image with only the home writable', () => {
    const c = dockerPlanHistoryNarrowConfiguration(spec);
    expect(c).toMatchObject({ Image: spec.imageId, User: '1000:100', NetworkDisabled: true, Env: [] });
    expect(c.HostConfig).toMatchObject({
      ReadonlyRootfs: true,
      CapDrop: ['ALL'],
      SecurityOpt: ['no-new-privileges'],
      NetworkMode: 'none',
      Mounts: [{ Type: 'bind', Source: HOME_SOURCE, Target: '/home/agent', ReadOnly: false }],
    });
    expect(name).toMatch(/^reverie-boxed-[a-f0-9]{64}$/);
  });
  it('creates, starts, reads and removes the helper', async () => {
    const e = engine();
    await expect(narrowDockerPlanSourceHistory(e.command, name, spec, () => {}, timing())).resolves.toEqual({
      narrowed: 2,
      home: { dev: '1', ino: '2' },
    });
    expect(e.calls).toEqual([
      'container ls',
      'create',
      'container inspect',
      'container start',
      'container inspect',
      'container logs',
      'container rm',
    ]);
  });
  it('settles a helper an earlier attempt left by its name, without a second one', async () => {
    const e = engine({ listed: true, status: 'exited' });
    await narrowDockerPlanSourceHistory(e.command, name, spec, () => {}, timing());
    expect(e.command.create).not.toHaveBeenCalled();
    expect(e.calls).toContain('container rm');
  });
  it('leaves a helper that has not exited and says the outcome is unconfirmed', async () => {
    const e = engine({ listed: true, status: 'running' });
    await expect(narrowDockerPlanSourceHistory(e.command, name, spec, () => {}, timing())).rejects.toMatchObject({
      code: 'DOCKER_PLAN_HISTORY_NARROW_UNCONFIRMED',
    });
    expect(e.calls).not.toContain('container rm');
  });
  it('refuses a helper of that name that is not exactly this one', async () => {
    const e = engine({ listed: true, foreign: true });
    await expect(narrowDockerPlanSourceHistory(e.command, name, spec, () => {}, timing())).rejects.toMatchObject({
      code: 'DOCKER_PLAN_HISTORY_NARROW_UNCONFIRMED',
    });
    expect(e.calls).not.toContain('container start');
  });
  it('names the refusal the program printed', async () => {
    const e = engine({ exitCode: 3, output: 'REFUSED config-mode\n' });
    await expect(narrowDockerPlanSourceHistory(e.command, name, spec, () => {}, timing())).rejects.toMatchObject({
      code: 'DOCKER_PLAN_HISTORY_NARROW_CONFIG_MODE',
    });
    expect(() => readDockerPlanHistoryNarrowResult(0, 'not json')).toThrow('DOCKER_PLAN_HISTORY_NARROW_UNCONFIRMED');
    expect(() => readDockerPlanHistoryNarrowResult(1, 'REFUSED config-mode')).toThrow(
      'DOCKER_PLAN_HISTORY_NARROW_UNCONFIRMED'
    );
  });
  it('refuses a request that is not one fixed narrowing', async () => {
    const e = engine();
    await expect(
      narrowDockerPlanSourceHistory(e.command, name, { ...spec, relative: ['..'] }, () => {}, timing())
    ).rejects.toThrow('Fixed plan history narrowing required');
    await expect(narrowDockerPlanSourceHistory(e.command, 'other', spec, () => {}, timing())).rejects.toThrow(
      'Fixed plan history narrowing required'
    );
    expect(e.calls).toEqual([]);
  });
});
