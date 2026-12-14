import { spawn } from 'node:child_process';
import { existsSync } from 'node:fs';
import { createInterface } from 'node:readline';
import { ownerNativeBinary } from './owner-auth/native-store.js';
import { WORKER_CLIENT_ENTRY } from './worker-client-manifest.js';
import type { AgentDeps, ApiResponse } from './cli-agent.js';

type Request = { kind: 'request'; path: string; query?: Record<string, string | number>; body?: string };
export type ChatReadDisplay<T> = { kind: 'display'; roomId: string; members: unknown[]; data: T; exact: boolean; part?: number };
type Done = { kind: 'done'; acknowledged: boolean; error?: string };
type Installed = { kind: 'installed'; status: number };

async function request(deps: AgentDeps, step: Request): Promise<{ status: number; raw: string }> {
  let response: ApiResponse;
  try {
    response = await deps.request(deps.ctx, {
      method: step.body === undefined ? 'GET' : 'POST',
      path: step.path,
      query: step.query,
      body: step.body === undefined ? undefined : JSON.parse(step.body) as Record<string, unknown>,
    });
  } catch {
    return { status: 0, raw: '' };
  }
  return { status: response.status, raw: JSON.stringify(response.json ?? null) };
}

/** Existing agent HTTP transport and renderer, driven by the same Rust read as Clap. */
export async function runChatRead<T>(
  deps: AgentDeps, options: object, display: (view: ChatReadDisplay<T>) => Promise<void>,
): Promise<Done | Installed> {
  const binary = deps.ctx.workerIdentity !== undefined && existsSync(WORKER_CLIENT_ENTRY) ? WORKER_CLIENT_ENTRY : ownerNativeBinary();
  const child = spawn(binary, ['--office-chat-read-protocol'], {
    env: { PATH: process.env.PATH }, stdio: ['pipe', 'pipe', 'ignore'],
  });
  child.on('error', () => child.stdout.destroy());
  child.stdin.on('error', () => child.stdout.destroy());
  const lines = createInterface({ input: child.stdout, crlfDelay: Infinity });
  const send = (frame: object | boolean) => child.stdin.write(JSON.stringify(frame) + '\n');
  let started = false;
  try {
    send({ ...options, json: deps.json });
    for await (const line of lines) {
      started = true;
      const step = JSON.parse(line) as Request | ChatReadDisplay<T> | Done;
      switch (step.kind) {
        case 'request':
          send(await request(deps, step));
          break;
        case 'display':
          await display(step);
          send(true);
          break;
        case 'done':
          return step;
      }
    }
  } finally {
    lines.close();
    child.stdin.end();
    child.kill();
  }
  // An office bundle can reach a laptop before its capsule does. It is safe
  // to run the installed command only before this run made any API request.
  if (!started && deps.ctx.workerIdentity !== undefined) {
    const { FOLLOWING_ENV, INSTALLED_SCRIPT, runScript } = await import('./worker-client-follow.js');
    if (process.env[FOLLOWING_ENV] && process.argv[1] !== INSTALLED_SCRIPT) {
      const status = await runScript(INSTALLED_SCRIPT, process.argv.slice(2), process.env);
      if (status !== undefined) return { kind: 'installed', status };
    }
  }
  return { kind: 'done', acknowledged: false, error: 'Office chat read was not confirmed' };
}
