import { spawn } from 'node:child_process';
import { existsSync } from 'node:fs';
import { createInterface } from 'node:readline';
import { EXIT, type AgentDeps } from './cli-agent.js';
import { ownerNativeBinary } from './owner-auth/native-store.js';
import { GLYPH, palette } from './cli-style.js';
import { WORKER_CLIENT_ENTRY } from './worker-client-paths.js';

type Request = { kind: 'request'; path: string; method: 'GET' | 'POST' | 'PATCH'; body?: string; timeoutMs?: number };
type Done = { kind: 'done'; data: string; text: string; warning?: string };
type Refused = { kind: 'refused'; error: string };

async function forward(deps: AgentDeps, step: Request): Promise<{ status: number; raw: string }> {
  try {
    const base = 'http://reverie.local';
    const url = new URL(step.path, base);
    if (url.origin !== base) return { status: 0, raw: '' };
    const response = await deps.request(deps.ctx, {
      method: step.method, path: url.pathname,
      ...(step.timeoutMs === undefined ? {} : { timeoutMs: step.timeoutMs }),
      ...(url.search ? { query: Object.fromEntries(url.searchParams) } : {}),
      ...(step.body === undefined ? {} : { body: JSON.parse(step.body) as Record<string, unknown> }),
    });
    return { status: response.status, raw: JSON.stringify(response.json ?? null) };
  } catch {
    return { status: 0, raw: '' };
  }
}

function show(deps: AgentDeps, result: Done | Refused, plain: boolean): number {
  if (result.kind === 'done') {
    if (deps.json) deps.io.out(result.data);
    else {
      const [first, ...lines] = result.text.split('\n');
      deps.io.out(plain ? first : palette.ok(`${GLYPH.ok} ${first}`));
      lines.forEach(line => deps.io.out(line));
      if (result.warning) deps.io.err(palette.err(`${GLYPH.fail} ${result.warning}`));
    }
    return result.warning ? EXIT.refused : EXIT.ok;
  }
  if (deps.json) deps.io.out(JSON.stringify({ success: false, error: result.error }));
  else deps.io.err(palette.err(`${GLYPH.fail} ${result.error}`));
  return EXIT.error;
}

/** Send the same Clap arguments used by the installed native client through the scoped transport. */
export async function runBoardCardWrite(deps: AgentDeps, args: string[], group: 'card' | 'track' | 'decision' | 'schedule' = 'card'): Promise<number> {
  const installed = deps.ctx.workerIdentity !== undefined;
  const binary = installed && existsSync(WORKER_CLIENT_ENTRY) ? WORKER_CLIENT_ENTRY : ownerNativeBinary();
  const child = spawn(binary, ['--office-board-write-protocol'], {
    env: { PATH: process.env.PATH, TZDIR: process.env.TZDIR }, stdio: ['pipe', 'pipe', 'ignore'],
  });
  child.on('error', () => child.stdout.destroy());
  child.stdin.on('error', () => child.stdout.destroy());
  const lines = createInterface({ input: child.stdout, crlfDelay: Infinity });
  const send = (frame: object) => child.stdin.write(JSON.stringify(frame) + '\n');
  let started = false;
  const plain = group !== 'card' && args[0] === 'show';
  try {
    send({ args, worker: true, ...(group === 'track' ? { track: true } : group !== 'card' ? { group } : {}) });
    for await (const line of lines) {
      started = true;
      const step = JSON.parse(line) as Request | Done | Refused;
      if (step.kind === 'request') send(await forward(deps, step));
      else return show(deps, step, plain);
    }
  } finally {
    lines.close();
    child.stdin.end();
    child.kill();
  }
  if (!started && installed) {
    const { FOLLOWING_ENV, INSTALLED_SCRIPT, runScript } = await import('./worker-client-follow.js');
    if (process.env[FOLLOWING_ENV] && process.argv[1] !== INSTALLED_SCRIPT) {
      const status = await runScript(INSTALLED_SCRIPT, process.argv.slice(2), process.env);
      if (status !== undefined) return status;
    }
  }
  return show(deps, { kind: 'refused', error: 'Office Board command was not confirmed. Read the current Board before retrying.' }, plain);
}
