/** Where a stopped laptop's agent keeps its conversations, and the one fixed
 * helper that makes that history readable under the source read's custody.
 *
 * A laptop's provider folder is named by its CLAUDE_CONFIG_DIR or CODEX_HOME.
 * It is not always `~/.claude`: after an earlier plan move it is that move's
 * generation folder inside the home, and on a laptop with a sign-in seat it is
 * a bind of `<home>/.reverie/seat-auth/<profile>`. Both are inside the
 * employee's home, so the source read reaches them through the held home
 * itself (`dockerPlanSourceConfigRelative`). Only a folder outside the home is
 * read as an external account intake. */
import { createHash } from 'node:crypto';
import { posix } from 'node:path';
import { z } from 'zod';
import { DockerEmployeeContinuationError } from './docker-employee-continuation.js';
import type { DockerEngineCommand } from './docker-engine-command.js';

const NODE = '/opt/reverie-worker-client/bin/node';
const PURPOSE = 'plan-source-history-narrow-v1';
const HOME = '/home/agent';

function component(value: string): boolean {
  return (
    value.length > 0 &&
    Buffer.byteLength(value) <= 255 &&
    value !== '.' &&
    value !== '..' &&
    ![...value].some((c) => c.charCodeAt(0) < 32 || c.charCodeAt(0) === 127 || c === '\\')
  );
}
function normalAbsolute(value: string): boolean {
  return value.startsWith('/') && posix.normalize(value) === value && !value.endsWith('/');
}

/**
 * The provider folder `path` of a laptop as a path inside the employee's home `homeSource`, or undefined when it is
 * not inside that home (an external account folder). `mounts` are the laptop's own Engine mounts: the deepest bind
 * that holds `path` says which host folder it is.
 */
export function dockerPlanSourceConfigRelative(
  path: string,
  mounts: readonly Readonly<{ Type: string; Source: string; Destination: string }>[],
  homeSource: string
): string[] | undefined {
  if (!normalAbsolute(path) || !normalAbsolute(homeSource)) return undefined;
  const binds = mounts
    .filter((m) => m.Type === 'bind' && (path === m.Destination || path.startsWith(m.Destination + '/')))
    .sort((a, b) => b.Destination.length - a.Destination.length);
  const bind = binds[0];
  if (!bind || (binds[1] && binds[1].Destination === bind.Destination)) return undefined;
  if (!normalAbsolute(bind.Source) || !normalAbsolute(bind.Destination)) return undefined;
  const host = bind.Source + path.slice(bind.Destination.length);
  if (!host.startsWith(homeSource + '/')) return undefined;
  const parts = host.slice(homeSource.length + 1).split('/');
  if (parts.length > 32 || !parts.every(component) || parts.reduce((n, p) => n + Buffer.byteLength(p) + 1, 0) > 4096)
    return undefined;
  return parts;
}

/**
 * The provider folder a laptop's agent uses, as a path in the laptop. The laptop's own environment names it, unless
 * the agent was started with a sign-in seat: that folder is named only when the agent starts, and the laptop shows it
 * as the mount of the account. Otherwise it is the provider's default folder.
 */
export function dockerPlanSourceConfigPath(
  provider: 'anthropic' | 'openai',
  env: string | undefined,
  mounts: readonly Readonly<{ Type: string; Destination: string }>[],
  accountId: string
): string {
  if (env !== undefined) return env;
  const seats = mounts.filter((m) => m.Type === 'bind' && m.Destination.endsWith('/accounts/' + accountId));
  return seats.length === 1 ? seats[0]!.Destination : HOME + (provider === 'anthropic' ? '/.claude' : '/.codex');
}

/** Removes the group and other write bits from every directory of the history below one provider folder of the
 * home, as the laptop user, through held handles. Nothing else is changed: no file, no owner, no link target, no
 * folder on the way to the history and not the home. The source read and the plan installer refuse a history
 * directory that others may write (a laptop with umask 0 makes them so); after this they find the same directories
 * with the owner's own access unchanged. Running it again changes nothing, so a helper whose outcome was lost may
 * simply run again. One stdout line: a JSON receipt, or `REFUSED <reason>` with exit status 3. */
export const DOCKER_PLAN_HISTORY_NARROW_PROGRAM = String.raw`
const fs = require('node:fs');
const HOME = '/home/agent';
const FLAGS = fs.constants.O_RDONLY | fs.constants.O_DIRECTORY | fs.constants.O_NOFOLLOW;
class Refusal extends Error {}
const refuse = (reason) => { throw new Refusal(reason); };
const argv = process.argv.slice(1);
let narrowed = 0, visited = 0;
function component(s) {
  return typeof s === 'string' && s.length > 0 && Buffer.byteLength(s) <= 255 && s !== '.' && s !== '..' &&
    !/[\x00-\x1f\x7f/\\]/.test(s);
}
function held(path, label) {
  let fd;
  try { fd = fs.openSync(path, FLAGS); } catch { refuse(label + '-unreadable'); }
  const stat = fs.fstatSync(fd, { bigint: true });
  if (!stat.isDirectory()) refuse(label + '-not-directory');
  if (stat.uid !== BigInt(process.getuid())) refuse(label + '-owner');
  return { fd, stat };
}
function narrow(at) {
  if ((at.stat.mode & 0o022n) === 0n) return;
  try { fs.fchmodSync(at.fd, Number(at.stat.mode & 0o7755n)); } catch { refuse('history-mode'); }
  const after = fs.fstatSync(at.fd, { bigint: true });
  if ((after.mode & 0o022n) !== 0n || after.ino !== at.stat.ino || after.dev !== at.stat.dev) refuse('history-mode');
  narrowed++;
}
function walk(at, depth) {
  if (depth > 12 || ++visited > 4096) refuse('history-too-large');
  const names = fs.readdirSync('/proc/self/fd/' + at.fd);
  if (names.length > 4096) refuse('history-too-large');
  for (const name of names) {
    if (!component(name)) refuse('history-entries');
    const path = '/proc/self/fd/' + at.fd + '/' + name, seen = fs.lstatSync(path, { bigint: true });
    if (!seen.isDirectory()) continue;
    const child = held(path, 'history');
    try {
      if (child.stat.ino !== seen.ino || child.stat.dev !== seen.dev) refuse('history-changed');
      narrow(child);
      walk(child, depth + 1);
    } finally { fs.closeSync(child.fd); }
  }
}
try {
  if (argv.length !== 2 || !['projects', 'sessions'].includes(argv[1])) refuse('arguments');
  let relative;
  try { relative = JSON.parse(argv[0]); } catch { refuse('arguments'); }
  if (!Array.isArray(relative) || relative.length < 1 || relative.length > 32 || !relative.every(component))
    refuse('arguments');
  if (process.platform !== 'linux' || !(process.getuid() > 0)) refuse('user');
  process.umask(0o077);
  const home = held(HOME, 'home');
  if ((home.stat.mode & 0o777n) !== 0o700n) refuse('home-mode');
  const enter = (names) => {
    let at = home;
    for (const name of names) {
      at = held('/proc/self/fd/' + at.fd + '/' + name, 'config');
      if ((at.stat.mode & 0o022n) !== 0n) refuse('config-mode');
    }
    const path = '/proc/self/fd/' + at.fd + '/' + argv[1];
    let seen = null;
    try { seen = fs.lstatSync(path, { bigint: true }); } catch (error) {
      if (!error || error.code !== 'ENOENT') refuse('history-unreadable');
    }
    return { path, seen };
  };
  let { path, seen } = enter(relative);
  // The history link an earlier plan move installed, followed once and only into this home (as the read does).
  if (seen && seen.isSymbolicLink()) {
    const target = fs.readlinkSync(path), parts = target.split('/');
    if (!target.startsWith('/home/agent/') || parts.length < 5 || parts.pop() !== argv[1]) refuse('history-link');
    const names = parts.slice(3);
    if (names.length > 32 || !names.every(component)) refuse('history-link');
    ({ path, seen } = enter(names));
  }
  if (seen && seen.isDirectory()) {
    const history = held(path, 'history');
    if (history.stat.ino !== seen.ino || history.stat.dev !== seen.dev) refuse('history-changed');
    narrow(history);
    walk(history, 0);
  }
  process.stdout.write(JSON.stringify({
    version: 1,
    purpose: 'reverie-plan-history-narrowed-v1',
    narrowed,
    home: { dev: String(home.stat.dev), ino: String(home.stat.ino) },
  }) + '\n');
} catch (error) {
  process.stdout.write('REFUSED ' + (error instanceof Refusal ? error.message : 'unexpected') + '\n');
  process.exitCode = 3;
}
`;

export interface DockerPlanHistoryNarrowSpec {
  readonly imageId: string;
  readonly user: string;
  readonly homeSource: string;
  readonly relative: readonly string[];
  readonly provider: 'anthropic' | 'openai';
}
export type DockerPlanHistoryNarrowReceipt = Readonly<{ narrowed: number; home: { dev: string; ino: string } }>;

function refuse(code: string): never {
  throw new DockerEmployeeContinuationError(code);
}
function validSpec(name: string, spec: DockerPlanHistoryNarrowSpec): boolean {
  return (
    /^reverie-boxed-[a-f0-9]{64}$/.test(name) &&
    /^sha256:[a-f0-9]{64}$/.test(spec.imageId) &&
    /^[1-9][0-9]{0,9}:[0-9]{1,10}$/.test(spec.user) &&
    normalAbsolute(spec.homeSource) &&
    spec.relative.length >= 1 &&
    spec.relative.length <= 32 &&
    spec.relative.every(component) &&
    ['anthropic', 'openai'].includes(spec.provider)
  );
}
/** No network, no capability, read-only root; only the one home is writable. */
export function dockerPlanHistoryNarrowConfiguration(spec: DockerPlanHistoryNarrowSpec): Record<string, unknown> {
  return {
    Image: spec.imageId,
    User: spec.user,
    WorkingDir: '/',
    Entrypoint: [NODE],
    Cmd: [
      '--no-global-search-paths',
      '--no-addons',
      '--input-type=commonjs',
      '-e',
      DOCKER_PLAN_HISTORY_NARROW_PROGRAM,
      '--',
      JSON.stringify(spec.relative),
      spec.provider === 'anthropic' ? 'projects' : 'sessions',
    ],
    Env: [],
    Healthcheck: { Test: ['NONE'] },
    Labels: { 'org.reverie.purpose': PURPOSE },
    NetworkDisabled: true,
    AttachStdin: false,
    AttachStdout: false,
    AttachStderr: false,
    Tty: false,
    HostConfig: {
      Privileged: false,
      ReadonlyRootfs: true,
      CapDrop: ['ALL'],
      SecurityOpt: ['no-new-privileges'],
      NetworkMode: 'none',
      RestartPolicy: { Name: 'no' },
      Memory: 256 * 1024 * 1024,
      MemorySwap: 256 * 1024 * 1024,
      PidsLimit: 32,
      Mounts: [
        {
          Type: 'bind',
          Source: spec.homeSource,
          Target: HOME,
          ReadOnly: false,
          BindOptions: { Propagation: 'rprivate' },
        },
      ],
    },
  };
}
const inspected = z
  .array(
    z
      .object({
        Id: z.string(),
        Name: z.string(),
        Image: z.string(),
        State: z
          .object({ Status: z.string(), Running: z.boolean(), ExitCode: z.number().int().optional() })
          .passthrough(),
        Config: z
          .object({
            User: z.string(),
            Entrypoint: z.array(z.string()).nullable(),
            Cmd: z.array(z.string()).nullable(),
            Labels: z.record(z.string(), z.string()).nullable(),
          })
          .passthrough(),
        HostConfig: z.object({ Privileged: z.boolean().optional(), NetworkMode: z.string().optional() }).passthrough(),
        Mounts: z.array(z.object({ Type: z.string(), Source: z.string(), Destination: z.string() }).passthrough()),
      })
      .passthrough()
  )
  .length(1);
const receipt = z
  .object({
    version: z.literal(1),
    purpose: z.literal('reverie-plan-history-narrowed-v1'),
    narrowed: z.number().int().min(0).max(4097),
    home: z.object({ dev: z.string().regex(/^[0-9]{1,20}$/), ino: z.string().regex(/^[0-9]{1,20}$/) }).strict(),
  })
  .strict();
export interface DockerPlanHistoryNarrowTiming {
  readonly waitMs: number;
  readonly pollMs: number;
  readonly sleep: (ms: number) => Promise<void>;
  readonly now: () => number;
}
const TIMING: DockerPlanHistoryNarrowTiming = {
  waitMs: 60_000,
  pollMs: 500,
  sleep: (ms) => new Promise((resolve) => setTimeout(resolve, ms)),
  now: Date.now,
};
/** The fixed name of the one narrowing helper of one move: a later attempt finds a helper an earlier one left. */
export function dockerPlanHistoryNarrowName(boxId: string, moveId: string): string {
  return (
    'reverie-boxed-' +
    createHash('sha256')
      .update(JSON.stringify([boxId, PURPOSE, moveId]))
      .digest('hex')
  );
}
/** The program's last stdout line as a receipt, or its own refusal as a code. */
export function readDockerPlanHistoryNarrowResult(exitCode: number, output: string): DockerPlanHistoryNarrowReceipt {
  const line = output.trimEnd().split('\n').at(-1) ?? '',
    refused = /^REFUSED ([a-z][a-z0-9-]{0,63})$/.exec(line)?.[1];
  if (exitCode === 3 && refused) refuse('DOCKER_PLAN_HISTORY_NARROW_' + refused.toUpperCase().replaceAll('-', '_'));
  if (exitCode !== 0) refuse('DOCKER_PLAN_HISTORY_NARROW_UNCONFIRMED');
  let value: unknown;
  try {
    value = JSON.parse(line);
  } catch {
    refuse('DOCKER_PLAN_HISTORY_NARROW_UNCONFIRMED');
  }
  const parsed = receipt.safeParse(value);
  return parsed.success
    ? Object.freeze({ narrowed: parsed.data.narrowed, home: { ...parsed.data.home } })
    : refuse('DOCKER_PLAN_HISTORY_NARROW_UNCONFIRMED');
}
/** Create (or find by its fixed name), start, await and read one narrowing helper, then remove it. A helper that has
 * not exited by the deadline is left alone and reported as unconfirmed; the next attempt finds it by name. */
export async function narrowDockerPlanSourceHistory(
  command: Pick<DockerEngineCommand, 'run' | 'create'>,
  name: string,
  spec: DockerPlanHistoryNarrowSpec,
  requireCurrent: () => void,
  timing: DockerPlanHistoryNarrowTiming = TIMING
): Promise<DockerPlanHistoryNarrowReceipt> {
  if (!validSpec(name, spec)) throw Error('Fixed plan history narrowing required');
  const configuration = dockerPlanHistoryNarrowConfiguration(spec),
    wanted = configuration.Cmd as string[];
  const unconfirmed = (): never => refuse('DOCKER_PLAN_HISTORY_NARROW_UNCONFIRMED');
  const state = async (id: string) => {
    const rows = inspected.safeParse(JSON.parse(await command.run(['container', 'inspect', id])));
    const row = rows.success ? rows.data[0]! : unconfirmed();
    if (
      row.Id !== id ||
      row.Name !== '/' + name ||
      row.Image !== spec.imageId ||
      row.Config.User !== spec.user ||
      row.Config.Labels?.['org.reverie.purpose'] !== PURPOSE ||
      row.Config.Entrypoint?.length !== 1 ||
      row.Config.Entrypoint[0] !== NODE ||
      row.Config.Cmd?.length !== wanted.length ||
      row.Config.Cmd.some((value, index) => value !== wanted[index]) ||
      row.HostConfig.Privileged === true ||
      row.HostConfig.NetworkMode !== 'none' ||
      row.Mounts.length !== 1 ||
      row.Mounts[0]!.Type !== 'bind' ||
      row.Mounts[0]!.Source !== spec.homeSource ||
      row.Mounts[0]!.Destination !== HOME
    )
      return unconfirmed();
    return row.State;
  };
  requireCurrent();
  const listed = (
    await command.run([
      'container',
      'ls',
      '--all',
      '--no-trunc',
      '--filter',
      'name=^/' + name + '$',
      '--format',
      '{{.ID}}',
    ])
  )
    .split('\n')
    .filter((line) => line !== '');
  if (listed.length > 1 || listed.some((id) => !/^[a-f0-9]{64}$/.test(id))) unconfirmed();
  requireCurrent();
  const id = listed[0] ?? (await command.create(name, configuration, requireCurrent));
  let value = await state(id);
  if (value.Status === 'created') {
    requireCurrent();
    await command.run(['container', 'start', id]);
    value = await state(id);
  }
  const end = timing.now() + timing.waitMs;
  while (value.Running || value.Status === 'running') {
    if (timing.now() >= end) unconfirmed();
    await timing.sleep(timing.pollMs);
    value = await state(id);
  }
  if (value.Status !== 'exited' || typeof value.ExitCode !== 'number') unconfirmed();
  const output = await command.run(['container', 'logs', id]);
  await command.run(['container', 'rm', id]);
  requireCurrent();
  return readDockerPlanHistoryNarrowResult(value.ExitCode!, output);
}
