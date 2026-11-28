/**
 * @fileoverview A laptop's `reverie` runs the office's own client when the two differ.
 *
 * The client in a laptop is the capsule of the image the laptop was built from, and a laptop that outlives an office
 * update keeps it: before this module, its agent then lacked every command the office had gained since (an agent
 * asked to fix another employee's laptop could not run `reverie agent escalation …`). Now each agent command asks
 * the office which client it runs (`GET /api/worker-client`, worker-client-office.ts). The same client runs here.
 * A different one is fetched once (`GET /api/worker-client/bundle`), checked against the digest and size the
 * office named, kept in a private folder of this user under `/tmp`, and run in place of this script with the same
 * arguments, the same standard streams and the same environment, which the capsule's native entry has already
 * reduced to the worker API context. Its exit status is this command's.
 *
 * What never follows the office: the capsule's own roles (`worker-client …`, `worker-callback …`, and the native
 * credential install and plan protocol the entry runs without this script), which the office qualifies against the
 * laptop's bound manifest; any run as root; any run that is not the installed capsule script; and a run without the
 * laptop's private worker credential. The office's client gains nothing this one does not have: the same user, the
 * same credential and the same routes, each with its own checks.
 *
 * Degrade, never die: an office that does not answer (an older office has no such route, or it is restarting)
 * leaves this laptop's own client to run; so does an office client that cannot be fetched, checked or started,
 * with one line on standard error that says why.
 *
 * @module worker-client-follow
 */
import * as fs from 'node:fs';
import { spawn } from 'node:child_process';
import { createHash } from 'node:crypto';
import { join } from 'node:path';
import { constants as osConstants } from 'node:os';
import { httpRequest, resolveAgentContext, type AgentContext, type ApiRequest } from './cli-agent.js';
import { WORKER_CLIENT_PREFIX } from './worker-client-manifest.js';
import { OfficeWorkerClientDescriptor } from './worker-client-descriptor.js';

/** Set in the environment of the office's client while it runs, so that it does not follow again. */
export const FOLLOWING_ENV = 'REVERIE_WORKER_CLIENT_FOLLOWING';
/** The installed capsule script. Only it follows the office; a development or test run never does. */
export const INSTALLED_SCRIPT = WORKER_CLIENT_PREFIX + '/bin/reverie.mjs';
/** The capsule's own roles, which stay with the laptop's bound client. */
const OWN_ROLES = new Set(['worker-client', 'worker-callback']);
/** How long the office's answer is waited for before this laptop's own client runs. */
const DESCRIBE_TIMEOUT_MS = 3_000;
/** How long the office's client may take to arrive. */
const FETCH_DEADLINE_MS = 30_000;

export interface FollowDeps {
  /** The process arguments, `process.argv`. */
  readonly argv: readonly string[];
  readonly env: NodeJS.ProcessEnv;
  readonly uid: number;
  /** The Node major version this process runs. */
  readonly nodeMajor: number;
  /** The bytes of this laptop's own capsule manifest. */
  ownManifest(): Buffer;
  /** The worker API context, or a throw when this run has none. */
  context(env: NodeJS.ProcessEnv): AgentContext;
  readonly request: ApiRequest;
  /** The private folder that keeps the office's client; created with mode 0700 when it is missing. */
  readonly cacheDir: string;
  /** Run the script with these arguments and environment; its exit status, or undefined when it never started. */
  run(script: string, args: readonly string[], env: NodeJS.ProcessEnv): Promise<number | undefined>;
  /** One line on standard error. */
  note(line: string): void;
}

const sha256 = (bytes: Uint8Array) => createHash('sha256').update(bytes).digest('hex');

/** Whether this run may follow the office at all. */
export function followsOffice(deps: Pick<FollowDeps, 'argv' | 'env' | 'uid'>): boolean {
  const role = deps.argv[2];
  return (
    deps.argv[1] === INSTALLED_SCRIPT &&
    role !== undefined &&
    !role.startsWith('-') &&
    !OWN_ROLES.has(role) &&
    deps.env[FOLLOWING_ENV] === undefined &&
    !!deps.env.REVERIE_WORKER_IDENTITY_FILE &&
    deps.uid !== 0
  );
}

/**
 * Run the office's client when it differs from this laptop's. Resolves with its exit status, or with undefined when
 * this laptop's own client is to run: the two are the same, this run does not follow, or the office's cannot be used.
 */
export async function followOfficeClient(deps: FollowDeps): Promise<number | undefined> {
  if (!followsOffice(deps)) return undefined;
  let context: AgentContext, office: OfficeWorkerClientDescriptor;
  try {
    context = deps.context(deps.env);
    if (context.workerIdentity === undefined) return undefined;
    office = await describeOffice(deps, context);
    if (office.manifestDigest === sha256(deps.ownManifest())) return undefined;
  } catch {
    // An office without the route, or one that does not answer now: this client is the best there is.
    return undefined;
  }
  let script: string;
  try {
    if (office.nodeMajor !== deps.nodeMajor)
      throw Error(`it is built for Node ${office.nodeMajor} and this laptop has Node ${deps.nodeMajor}`);
    script = await officeScript(deps, context, office);
  } catch (error) {
    deps.note(
      "reverie: this laptop's client is not the office's, and the office's could not be used " +
        `(${error instanceof Error ? error.message : String(error)}); this laptop's own client runs instead.`
    );
    return undefined;
  }
  const status = await deps.run(script, deps.argv.slice(2), { ...deps.env, [FOLLOWING_ENV]: office.manifestDigest });
  if (status === undefined)
    deps.note("reverie: the office's client could not be started; this laptop's own client runs instead.");
  return status;
}

async function describeOffice(deps: FollowDeps, context: AgentContext): Promise<OfficeWorkerClientDescriptor> {
  const response = await deps.request(context, {
    method: 'GET',
    path: '/api/worker-client',
    timeoutMs: DESCRIBE_TIMEOUT_MS,
  });
  if (response.status !== 200 || !response.json?.success) throw Error('the office did not describe its client');
  return OfficeWorkerClientDescriptor.parse(response.json.data);
}

/** The private folder: this user's, mode 0700, no link. Made when it is missing. */
function privateFolder(deps: Pick<FollowDeps, 'cacheDir' | 'uid'>): string {
  try {
    fs.mkdirSync(deps.cacheDir, { mode: 0o700 });
  } catch (error) {
    if ((error as NodeJS.ErrnoException).code !== 'EEXIST') throw error;
  }
  const stat = fs.lstatSync(deps.cacheDir);
  if (!stat.isDirectory() || stat.uid !== deps.uid || (stat.mode & 0o077) !== 0)
    throw Error('its folder is not private to this user');
  return deps.cacheDir;
}

/** The bytes at `file` are the office's client, by digest and size. */
function holds(file: string, office: OfficeWorkerClientDescriptor): boolean {
  try {
    const bytes = fs.readFileSync(file);
    return bytes.length === office.bundle.bytes && sha256(bytes) === office.bundle.sha256;
  } catch {
    return false;
  }
}

/** The office's client as a checked file in the private folder: the one kept from before, or fetched now. */
async function officeScript(
  deps: FollowDeps,
  context: AgentContext,
  office: OfficeWorkerClientDescriptor
): Promise<string> {
  const folder = privateFolder(deps);
  const name = office.bundle.sha256 + '.mjs';
  const file = join(folder, name);
  if (holds(file, office)) return file;
  const response = await deps.request(context, {
    method: 'GET',
    path: '/api/worker-client/bundle',
    binary: { maxBytes: office.bundle.bytes, deadlineMs: FETCH_DEADLINE_MS },
  });
  const bytes = response.bytes;
  if (response.status !== 200 || !bytes) throw Error(`the office answered ${response.status} for its client`);
  if (bytes.length !== office.bundle.bytes || sha256(bytes) !== office.bundle.sha256)
    throw Error('the client the office sent is not the one it described');
  const temporary = `${file}.${process.pid}.tmp`;
  fs.rmSync(temporary, { force: true });
  fs.writeFileSync(temporary, bytes, { mode: 0o400, flag: 'wx' });
  fs.renameSync(temporary, file);
  // Only the office's current client is kept.
  for (const other of fs.readdirSync(folder))
    if (other !== name && other.endsWith('.mjs')) fs.rmSync(join(folder, other), { force: true });
  if (!holds(file, office)) throw Error('the client changed as it was kept');
  return file;
}

/** The real child: the same Node, with the flags the capsule's native entry gives this script. */
export function runScript(
  script: string,
  args: readonly string[],
  env: NodeJS.ProcessEnv
): Promise<number | undefined> {
  return new Promise((resolve) => {
    const child = spawn(process.execPath, ['--no-global-search-paths', '--no-addons', script, ...args], {
      env,
      stdio: 'inherit',
    });
    // A signal sent to this process is meant for the command, which the child now is.
    const forward = (signal: NodeJS.Signals) => () => child.kill(signal);
    const handlers = (['SIGINT', 'SIGTERM', 'SIGHUP'] as const).map((signal) => {
      const handler = forward(signal);
      process.on(signal, handler);
      return [signal, handler] as const;
    });
    const done = (status: number | undefined) => {
      for (const [signal, handler] of handlers) process.off(signal, handler);
      resolve(status);
    };
    // A child that never started reports an error and no exit.
    child.on('error', () => done(undefined));
    child.on('exit', (code, signal) => done(code ?? 128 + (signal ? (osConstants.signals[signal] ?? 0) : 0)));
  });
}

/** The real dependencies of one run of the installed client. */
export function liveFollowDeps(): FollowDeps {
  const uid = process.getuid?.() ?? 0;
  return {
    argv: process.argv,
    env: process.env,
    uid,
    nodeMajor: Number(process.versions.node.split('.')[0]),
    ownManifest: () => fs.readFileSync(join(WORKER_CLIENT_PREFIX, 'manifest.json')),
    context: (env) => resolveAgentContext(env, () => ({})),
    request: httpRequest,
    cacheDir: `/tmp/reverie-worker-client-${uid}`,
    run: runScript,
    note: (line) => console.error(line),
  };
}
