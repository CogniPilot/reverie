/**
 * Running `reverie web` behind the native front. There is no other way to serve.
 *
 * `reverie web` replaces its own process with the front (process.execve), with this same Node, entry and web
 * arguments, so the service's main process is the front itself. The front owns the listeners and their TLS, answers
 * the routes Rust has taken over, and runs the real server as its child, which finds the channel on fd 3 by
 * REVERIE_FRONT_CHILD (see frontFromEnvironment in web/server.ts).
 *
 * The front's binary is the one REVERIE_NATIVE_FRONT_BIN names, which the Nix launcher exports. A source checkout
 * has no launcher, so there the default is the Cargo workspace's own build: the newer of
 * `<target>/release/reverie-front` and `<target>/debug/reverie-front`, where `<target>` is CARGO_TARGET_DIR or the
 * workspace's `target`. Build it with `cargo build -p reverie-front`. Nothing is built here, and with no front the
 * command exits FRONT_UNAVAILABLE_EXIT without serving.
 */
import { existsSync, statSync } from 'node:fs';
import { dirname, isAbsolute, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { configuredDataDir } from '../config/instance.js';
import { envValue } from '../config/reverie-env.js';

/** The exit status when the front cannot be started: nothing listens. */
export const FRONT_UNAVAILABLE_EXIT = 78;

/** Set by the front's launcher when it moved Node flags into NODE_OPTIONS; holds the value to restore. */
const INHERITED_NODE_OPTIONS = 'REVERIE_FRONT_INHERITED_NODE_OPTIONS';

export interface FrontLaunch {
  command: string;
  args: string[];
}

type Execve = (file: string, args?: readonly string[], env?: NodeJS.ProcessEnv) => never;

/** The Cargo workspace this source tree belongs to, or null for an installed copy. */
export function frontWorkspace(from: string = dirname(fileURLToPath(import.meta.url))): string | null {
  for (let directory = resolve(from); ; directory = dirname(directory)) {
    if (existsSync(join(directory, 'Cargo.toml')) && existsSync(join(directory, 'crates', 'reverie-front')))
      return directory;
    if (dirname(directory) === directory) return null;
  }
}

/** Where the workspace's Cargo builds put the front: release, then debug. */
export function frontBuilds(workspace: string, env: NodeJS.ProcessEnv): string[] {
  const configured = env.CARGO_TARGET_DIR;
  const target = configured
    ? isAbsolute(configured)
      ? configured
      : resolve(workspace, configured)
    : join(workspace, 'target');
  return ['release', 'debug'].map((profile) => join(target, profile, 'reverie-front'));
}

function modified(file: string): number | undefined {
  try {
    const stats = statSync(file);
    return stats.isFile() ? stats.mtimeMs : undefined;
  } catch {
    return undefined;
  }
}

/**
 * The front binary for this process: REVERIE_NATIVE_FRONT_BIN, or else the newest build in this source tree's Cargo
 * workspace. It throws, saying what to do, when there is neither.
 */
export function frontBinary(env: NodeJS.ProcessEnv, workspace: string | null = frontWorkspace()): string {
  if (env.REVERIE_NATIVE_FRONT_BIN) return env.REVERIE_NATIVE_FRONT_BIN;
  const builds = workspace ? frontBuilds(workspace, env) : [];
  const built = builds
    .map((file) => ({ file, at: modified(file) }))
    .filter((build): build is { file: string; at: number } => build.at !== undefined)
    .sort((a, b) => b.at - a.at)[0];
  if (built) return built.file;
  throw new Error(
    workspace
      ? `Reverie serves only behind its native front, and none is built. Run \`cargo build -p reverie-front\` in ${workspace} ` +
          `(looked for ${builds.join(' and ')}), or set REVERIE_NATIVE_FRONT_BIN to a reverie-front binary`
      : 'Reverie serves only behind its native front, but REVERIE_NATIVE_FRONT_BIN names no front binary'
  );
}

/** The data directory the front and its child share. */
export function frontDataDir(env: NodeJS.ProcessEnv): string {
  return resolve(envValue(env, 'DATA_DIR') ?? configuredDataDir());
}

/**
 * The front's own arguments for a server on `dataDir`: its data directory, and the certificate the server creates
 * there for `--https`. The front reads the certificate only when it is asked for a TLS listener.
 */
export function frontArguments(dataDir: string): string[] {
  const certs = join(dataDir, 'certs');
  return ['--data-dir', dataDir, '--tls-cert', join(certs, 'server.crt'), '--tls-key', join(certs, 'server.key')];
}

/**
 * The front command for this `reverie web`, or undefined when this process is already the front's child and serves.
 * It throws when there is no front binary or no entry script.
 */
export function frontLaunch(
  env: NodeJS.ProcessEnv,
  argv: readonly string[],
  execPath: string,
  workspace: string | null = frontWorkspace()
): FrontLaunch | undefined {
  if (env.REVERIE_FRONT_CHILD === '1') return undefined;
  const command = frontBinary(env, workspace);
  const entry = argv[1];
  if (!entry) throw new Error('The reverie entry script is unknown, so the native front cannot start it');
  return {
    command,
    args: ['--node', execPath, '--entrypoint', entry, ...frontArguments(frontDataDir(env)), '--', ...argv.slice(2)],
  };
}

/** One NODE_OPTIONS word: quoted when it holds a space, as Node parses the variable. */
function optionWord(flag: string): string {
  return /[\s"\\]/.test(flag) ? `"${flag.replace(/["\\]/g, '\\$&')}"` : flag;
}

/**
 * The environment the front, and through it the child, starts with. The front runs `node <entry>` with no Node flags
 * of its own, so the flags this Node was started with (a development run's TypeScript loader) travel in NODE_OPTIONS.
 * The child restores the original value before it starts anything else (restoreNodeOptions), so the flags reach the
 * server only. A packaged start has no such flags and its environment is passed on unchanged.
 */
export function frontEnvironment(env: NodeJS.ProcessEnv, execArgv: readonly string[]): NodeJS.ProcessEnv {
  const marked = { ...env, REVERIE_FRONT_CHILD: '1' };
  if (execArgv.length === 0) return marked;
  const inherited = env.NODE_OPTIONS ?? '';
  return {
    ...marked,
    [INHERITED_NODE_OPTIONS]: inherited,
    NODE_OPTIONS: [inherited, ...execArgv.map(optionWord)].filter(Boolean).join(' '),
  };
}

/** In the front's child: put NODE_OPTIONS back as the operator had it, so the server's own children are unaffected. */
export function restoreNodeOptions(env: NodeJS.ProcessEnv = process.env): void {
  const inherited = env[INHERITED_NODE_OPTIONS];
  if (inherited === undefined) return;
  delete env[INHERITED_NODE_OPTIONS];
  if (inherited) env.NODE_OPTIONS = inherited;
  else delete env.NODE_OPTIONS;
}

/**
 * Replace this process with the front. It returns only by throwing: when this Node has no process.execve, or the
 * exec itself fails (a missing or non-executable front). The front's child is marked REVERIE_FRONT_CHILD.
 */
export function execFront(
  launch: FrontLaunch,
  env: NodeJS.ProcessEnv = process.env,
  execve: Execve | null = (process as { execve?: Execve }).execve?.bind(process) ?? null,
  execArgv: readonly string[] = process.execArgv
): never {
  if (typeof execve !== 'function') {
    throw new Error(`This Node (${process.version}) cannot replace its process; the native front is not started`);
  }
  return execve(launch.command, [launch.command, ...launch.args], frontEnvironment(env, execArgv));
}
