/**
 * The private directories of a newly hired employee's first laptop.
 *
 * Every laptop binds four host directories of its employee (docs/employee-laptop-storage.md,
 * docs/portable-laptop-storage.md): the private home `<stateRoot>/employees/<id>/home`, the Nix store shared by all
 * laptops `<stateRoot>/nix`, and scratch `<scratchRoot>/employees/<id>` with its `tmp`. Each directory of an employee
 * is the laptop user's own with mode 0700. The Engine refuses a bind whose host directory is missing, and the office
 * can write neither directory itself (it does not have the employees' homes mounted), so one networkless helper from
 * the worker image makes them, as the laptop user, exactly as the seat helper makes the sign-in folder inside a home.
 *
 * The helper binds the two parents that every laptop of the office already uses: `<stateRoot>/employees` and the
 * scratch root. Neither bind is recursive, the root filesystem is read-only, the helper has no network and no
 * capability, and the program is fixed: its only argument is the canonical employee ID, which names the new
 * directories. It only ever adds what is missing. A directory that is already there is kept as it is when it is a
 * real directory (never a link) of the laptop user with mode 0700, and refused otherwise; nothing is ever removed,
 * replaced, chmod-ed or chown-ed. The Nix store is not made here: the worker image's own store preparation
 * (`prepareWorkerStore`) is.
 *
 * One stdout line: a JSON receipt, or `REFUSED <reason>` with exit status 3.
 */
import { z } from 'zod';
import { DockerEmployeeContinuationError } from './docker-employee-continuation.js';
import type { DockerEngineCommand } from './docker-engine-command.js';

const NODE = '/opt/reverie-worker-client/bin/node';
const PURPOSE = 'boxed-new-employee-storage-v1';
const UUID = /^[a-f0-9]{8}(?:-[a-f0-9]{4}){3}-[a-f0-9]{12}$/;

export const DOCKER_NEW_EMPLOYEE_STORAGE_PROGRAM = String.raw`
const fs = require('node:fs');
const id = process.argv[1];
class Refusal extends Error {}
const refuse = (reason) => { throw new Refusal(reason); };
const FLAGS = fs.constants.O_RDONLY | fs.constants.O_DIRECTORY | fs.constants.O_NOFOLLOW;
const created = [];
function held(path, label, exact) {
  let fd;
  try { fd = fs.openSync(path, FLAGS); } catch (error) {
    refuse(label + (error && (error.code === 'ELOOP' || error.code === 'ENOTDIR') ? '-not-directory' : '-unreadable'));
  }
  const stat = fs.fstatSync(fd, { bigint: true });
  if (!stat.isDirectory()) refuse(label + '-not-directory');
  if (stat.uid !== BigInt(process.getuid())) refuse(label + '-owner');
  const mode = stat.mode & 0o7777n;
  // A parent the office already uses is kept as it is, but nobody else may write in it.
  if (exact ? mode !== 0o700n : (mode & 0o022n) !== 0n) refuse(label + '-mode');
  return { fd, stat };
}
function child(parent, name, label) {
  const path = '/proc/self/fd/' + parent.fd + '/' + name;
  let made = false;
  try { fs.mkdirSync(path, 0o700); made = true; } catch (error) {
    if (!error || error.code !== 'EEXIST') refuse(label + '-create');
  }
  const next = held(path, label, true);
  if (made) { created.push(label); fs.fsyncSync(parent.fd); }
  return next;
}
const identity = (stat) => ({ dev: String(stat.dev), ino: String(stat.ino) });
try {
  if (process.argv.length !== 2 || !/^[a-f0-9]{8}(?:-[a-f0-9]{4}){3}-[a-f0-9]{12}$/.test(id || '')) refuse('arguments');
  if (process.platform !== 'linux' || !(process.getuid() > 0)) refuse('user');
  process.umask(0o077);
  const employees = held('/employees', 'employees', false);
  const root = child(employees, id, 'employee');
  const home = child(root, 'home', 'home');
  const laptops = held('/laptops', 'laptops', false);
  const scratchEmployees = child(laptops, 'employees', 'scratch-employees');
  const scratch = child(scratchEmployees, id, 'scratch');
  const tmp = child(scratch, 'tmp', 'tmp');
  process.stdout.write(JSON.stringify({
    version: 1,
    purpose: 'reverie-new-employee-storage-ready-v1',
    employee: id,
    created,
    home: identity(home.stat),
    scratch: identity(scratch.stat),
    tmp: identity(tmp.stat),
  }) + '\n');
} catch (error) {
  process.stdout.write('REFUSED ' + (error instanceof Refusal ? error.message : 'unexpected') + '\n');
  process.exitCode = 3;
}
`;

const decimal = z.string().regex(/^(0|[1-9][0-9]{0,19})$/);
const identity = z.object({ dev: decimal, ino: decimal }).strict();
const LABELS = ['employee', 'home', 'scratch-employees', 'scratch', 'tmp'] as const;
const Receipt = z
  .object({
    version: z.literal(1),
    purpose: z.literal('reverie-new-employee-storage-ready-v1'),
    employee: z.string().regex(UUID),
    created: z.array(z.enum(LABELS)).max(LABELS.length),
    home: identity,
    scratch: identity,
    tmp: identity,
  })
  .strict();
export type DockerNewEmployeeStorageReceipt = z.infer<typeof Receipt>;

export interface DockerNewEmployeeStorageSpec {
  readonly imageId: string;
  /** The laptop's own `uid:gid`; the directories are made by, and for, that user. */
  readonly user: string;
  /** Host directory that holds every employee's private directory: `<stateRoot>/employees`. */
  readonly employeesRoot: string;
  /** Host scratch root of the laptops (`<scratchRoot>`, whose `employees/<id>` is the laptop's scratch). */
  readonly scratchRoot: string;
  readonly employeeId: string;
}

function refuse(code: string): never {
  throw new DockerEmployeeContinuationError(code);
}

/** A refusal keeps only its closed class; what the helper printed is dropped. */
export function newEmployeeStorageRefusal(reason: string): string {
  if (/^(?:employees|laptops)-/.test(reason) || reason === 'user') return 'DOCKER_FIRST_LAPTOP_STORAGE_ROOT_FOREIGN';
  if (/^(?:employee|home|scratch-employees|scratch|tmp)-create$/.test(reason))
    return 'DOCKER_FIRST_LAPTOP_STORAGE_UNWRITABLE';
  if (/^(?:employee|home|scratch-employees|scratch|tmp)-/.test(reason)) return 'DOCKER_FIRST_LAPTOP_STORAGE_FOREIGN';
  return 'DOCKER_FIRST_LAPTOP_STORAGE_UNCONFIRMED';
}

/** What one exited helper said. Anything but one exact line is unconfirmed. */
export function readNewEmployeeStorageResult(
  exitCode: unknown,
  output: string,
  employeeId: string
): DockerNewEmployeeStorageReceipt {
  if (
    typeof output !== 'string' ||
    output.length > 1024 ||
    !output.endsWith('\n') ||
    output.indexOf('\n') !== output.length - 1
  )
    return refuse('DOCKER_FIRST_LAPTOP_STORAGE_UNCONFIRMED');
  const line = output.slice(0, -1);
  if (exitCode === 3 && line.startsWith('REFUSED ')) return refuse(newEmployeeStorageRefusal(line.slice(8)));
  if (exitCode !== 0) return refuse('DOCKER_FIRST_LAPTOP_STORAGE_UNCONFIRMED');
  let parsed: ReturnType<typeof Receipt.safeParse>;
  try {
    parsed = Receipt.safeParse(JSON.parse(line));
  } catch {
    return refuse('DOCKER_FIRST_LAPTOP_STORAGE_UNCONFIRMED');
  }
  if (!parsed.success || parsed.data.employee !== employeeId) return refuse('DOCKER_FIRST_LAPTOP_STORAGE_UNCONFIRMED');
  return parsed.data;
}

function hostPath(value: string): boolean {
  return (
    value.startsWith('/') &&
    value.length > 1 &&
    value.length <= 4096 &&
    !value.endsWith('/') &&
    !value.includes('//') &&
    // eslint-disable-next-line no-control-regex
    !/[\u0000-\u001f\u007f,]/.test(value) &&
    !value.split('/').some((part) => part === '..' || part === '.')
  );
}

function validSpec(name: string, spec: DockerNewEmployeeStorageSpec): boolean {
  return (
    /^reverie-boxed-home-prepare-[a-f0-9]{32}$/.test(name) &&
    /^sha256:[a-f0-9]{64}$/.test(spec.imageId) &&
    /^[1-9][0-9]{0,9}:[0-9]{1,10}$/.test(spec.user) &&
    UUID.test(spec.employeeId) &&
    hostPath(spec.employeesRoot) &&
    spec.employeesRoot.endsWith('/employees') &&
    hostPath(spec.scratchRoot)
  );
}

function bind(source: string, target: string): Record<string, unknown> {
  return {
    Type: 'bind',
    Source: source,
    Target: target,
    ReadOnly: false,
    BindOptions: { Propagation: 'rprivate', NonRecursive: true },
  };
}

/** No network, no capability, read-only root; only the two parents are writable, neither recursively. */
export function newEmployeeStorageHelperConfiguration(spec: DockerNewEmployeeStorageSpec): Record<string, unknown> {
  return {
    Image: spec.imageId,
    User: spec.user,
    WorkingDir: '/',
    Entrypoint: [NODE],
    Cmd: ['--input-type=commonjs', '-e', DOCKER_NEW_EMPLOYEE_STORAGE_PROGRAM, '--', spec.employeeId],
    Env: [],
    Healthcheck: { Test: ['NONE'] },
    Labels: { 'org.reverie.purpose': PURPOSE },
    NetworkDisabled: true,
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
      Mounts: [bind(spec.employeesRoot, '/employees'), bind(spec.scratchRoot, '/laptops')],
    },
  };
}

const Inspected = z
  .array(
    z
      .object({
        Id: z.string(),
        Name: z.string(),
        Image: z.string(),
        State: z
          .object({
            Status: z.string(),
            Running: z.boolean(),
            ExitCode: z.number().int().optional(),
            OOMKilled: z.boolean().optional(),
          })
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

export interface NewEmployeeStorageTiming {
  readonly waitMs: number;
  readonly pollMs: number;
  readonly sleep: (ms: number) => Promise<void>;
  readonly now: () => number;
}
const TIMING: NewEmployeeStorageTiming = {
  waitMs: 60_000,
  pollMs: 500,
  sleep: (ms) => new Promise((resolve) => setTimeout(resolve, ms)),
  now: Date.now,
};

/** Exactly this helper: same image, user, program, employee and the two binds. */
function sameHelper(
  row: z.infer<typeof Inspected>[number],
  id: string,
  name: string,
  spec: DockerNewEmployeeStorageSpec,
  wanted: readonly string[]
): boolean {
  const mounts = [...row.Mounts].sort((a, b) => a.Destination.localeCompare(b.Destination));
  return (
    row.Id === id &&
    row.Name === '/' + name &&
    row.Image === spec.imageId &&
    row.Config.User === spec.user &&
    row.Config.Labels?.['org.reverie.purpose'] === PURPOSE &&
    JSON.stringify(row.Config.Entrypoint) === JSON.stringify([NODE]) &&
    JSON.stringify(row.Config.Cmd) === JSON.stringify(wanted) &&
    row.HostConfig.Privileged !== true &&
    row.HostConfig.NetworkMode === 'none' &&
    mounts.length === 2 &&
    mounts.every((mount) => mount.Type === 'bind') &&
    mounts[0]!.Source === spec.employeesRoot &&
    mounts[0]!.Destination === '/employees' &&
    mounts[1]!.Source === spec.scratchRoot &&
    mounts[1]!.Destination === '/laptops'
  );
}

/** Create (or find by its fixed name), start, await and read one helper, then remove it. The program only adds
 * what is missing, so an exited helper of either outcome is removed and the same request may run it again; a
 * helper that has not exited is left alone and reported as unconfirmed. */
export async function prepareNewEmployeeStorage(
  command: Pick<DockerEngineCommand, 'run' | 'create'>,
  name: string,
  spec: DockerNewEmployeeStorageSpec,
  requireCurrent: () => void,
  timing: NewEmployeeStorageTiming = TIMING
): Promise<DockerNewEmployeeStorageReceipt> {
  if (!validSpec(name, spec)) throw Error('Fixed new employee storage preparation required');
  const configuration = newEmployeeStorageHelperConfiguration(spec),
    wanted = configuration.Cmd as string[];
  const unconfirmed = (): never => refuse('DOCKER_FIRST_LAPTOP_STORAGE_UNCONFIRMED');
  const state = async (id: string) => {
    const rows = Inspected.safeParse(JSON.parse(await command.run(['container', 'inspect', id])));
    const row = rows.success ? rows.data[0]! : unconfirmed();
    return sameHelper(row, id, name, spec, wanted) ? row.State : unconfirmed();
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
  if (value.Status !== 'exited' || typeof value.ExitCode !== 'number' || value.OOMKilled === true) unconfirmed();
  const output = await command.run(['container', 'logs', id]);
  await command.run(['container', 'rm', id]);
  return readNewEmployeeStorageResult(value.ExitCode, output, spec.employeeId);
}
