import { randomUUID } from 'node:crypto';
import { readFileSync } from 'node:fs';
import { spawn, type ChildProcess } from 'node:child_process';
import { setTimeout as delay } from 'node:timers/promises';
import type { Command } from 'commander';
import type { AgentDeps, runAgentVerb } from './cli-agent.js';

// Provider startup deliberately clears loader overrides. Restore only the
// driver's own read-only CDI mount for the user command, never for the provider.
export function jobGpuPaths(mounts: string, env: NodeJS.ProcessEnv): NodeJS.ProcessEnv {
  const libraries = new Set<string>();
  let tools = false;
  for (const row of mounts.split('\n')) {
    const [, , , , path, options] = row.split(' ', 6);
    if (!options?.split(',').includes('ro')) continue;
    if (path === '/usr/bin/nvidia-smi') tools = true;
    const lib = /^(\/nix\/store\/[a-z0-9]{32}-nvidia-(?:x11|driver)-[0-9.]+\/lib)\/libcuda\.so\.[0-9.]+$/.exec(path);
    if (lib) libraries.add(lib[1]);
  }
  const paths: NodeJS.ProcessEnv = {};
  if (tools && env.PATH && !env.PATH.split(':').includes('/usr/bin')) paths.PATH = env.PATH + ':/usr/bin';
  if (libraries.size === 1) {
    for (const path of env.LD_LIBRARY_PATH?.split(':') ?? []) if (path) libraries.add(path);
    paths.LD_LIBRARY_PATH = [...libraries].join(':');
  }
  return paths;
}

async function update(deps: AgentDeps, body: Record<string, unknown>) {
  const reply = await deps.request(deps.ctx, { path: '/api/company/jobs', method: 'POST', body, timeoutMs: 5000 });
  const data = reply.json?.data as { id?: string; admitted?: boolean; slots?: number; ended?: boolean } | undefined;
  if (!reply.json?.success || !data || (body.id && data.id !== body.id))
    throw Error('Job reservation unconfirmed. Check reverie job status and the current laptop.');
  return data;
}

export async function runJob(deps: AgentDeps, slots: number, argv: string[], cache = false): Promise<number> {
  if (!Number.isSafeInteger(slots) || slots < 1 || !argv[0] || process.platform === 'win32')
    throw Error('Use job run --slots N -- command [args...] in a Linux laptop.');
  const id = randomUUID();
  let interrupted = false, reserved = false, code = 1;
  let child: ChildProcess | undefined;
  const interrupt = (signal: NodeJS.Signals) => {
    interrupted = true;
    // Only the process group this invocation created, while the leader is alive.
    if (child?.pid && child.exitCode === null && child.signalCode === null) {
      try { process.kill(-child.pid, signal); } catch { /* already exited */ }
    }
  };
  const signals = ['SIGINT', 'SIGTERM', 'SIGHUP'] as const;
  for (const s of signals) process.on(s, interrupt);
  try {
    let result = await update(deps, { action: 'queue', id, slots });
    reserved = true;
    if (!result.admitted) deps.io.err(`JOB WAIT ${id} slots=${slots}`);
    while (!interrupted && result.admitted === false) {
      await delay(3000);
      result = await update(deps, { action: 'renew', id });
    }
    if (interrupted) return code = 130;
    if (result.admitted !== true || result.slots !== slots) throw Error('Unexpected slot grant.');
    const env = { ...process.env, CARGO_BUILD_JOBS: String(slots), RAYON_NUM_THREADS: String(slots) };
    try { Object.assign(env, jobGpuPaths(readFileSync('/proc/self/mountinfo', 'utf8'), env)); }
    catch { /* CPU-only jobs do not require procfs. */ }
    if (cache) Object.assign(env, { RUSTC_WRAPPER: 'sccache' });
    child = spawn(argv[0], argv.slice(1), { detached: true, stdio: 'inherit', env });
    const done = new Promise<number>((resolve, reject) => {
      child!.once('error', reject);
      child!.once('exit', status => resolve(status ?? (interrupted ? 130 : 1)));
    });
    const pgid = child.pid;
    if (!pgid) return code = await done;
    deps.io.err(`JOB START ${id} pgid=${pgid} slots=${slots}`);
    let renewing = false;
    const renew = async () => {
      if (renewing) return;
      renewing = true;
      try { await update(deps, { action: 'renew', id, pgid }); }
      catch { deps.io.err(`Job ${id} may have lost its reservation. The local process is still supervised.`); }
      finally { renewing = false; }
    };
    const timer = setInterval(() => void renew(), 15000);
    try {
      const started = renew();
      code = await done;
      await started;
      return code;
    } finally { clearInterval(timer); }
  } finally {
    for (const s of signals) process.off(s, interrupt);
    if (reserved) {
      deps.io.err(`JOB END ${id} pgid=${child?.pid ?? '-'} code=${code}`);
      try { await update(deps, { action: 'end', id, code }); }
      catch { deps.io.err('Release unconfirmed. The reservation expires after 60 seconds without renewal.'); }
    }
  }
}

export function registerJobCommands(program: Command, run: typeof runAgentVerb) {
  const job = program.command('job').description('Share cooperative build slots across office laptops');
  job.command('status').description('Show current queue and recent laptop-reported events')
    .action(() => run(true, async deps => {
      deps.io.out(JSON.stringify(await update(deps, { action: 'status' }), null, 2));
      return 0;
    }));
  job.command('run <argv...>').description('Reserve slots and run a local command after --')
    .requiredOption('--slots <n>', 'Cargo and Rayon parallelism')
    .option('--sccache', 'Use the laptop’s sccache across worktrees')
    .action((argv: string[], options: { slots: string; sccache?: boolean }) =>
      run(false, deps => runJob(deps, Number(options.slots), argv, options.sccache)));
}
