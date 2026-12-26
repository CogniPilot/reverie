import { spawn } from 'node:child_process';
import { existsSync } from 'node:fs';
import { createInterface } from 'node:readline';
import { ownerNativeBinary } from './owner-auth/native-store.js';
import { WORKER_CLIENT_ENTRY } from './worker-client-paths.js';
import type { AgentDeps, ApiResponse, RequestOptions } from './cli-agent.js';

type Request = { kind: 'request'; path: string; query?: Record<string, string | number>; body?: string; bounds?: RequestOptions['bounds'] };
export type ChatReadDisplay<T> = { kind: 'display'; roomId: string; members: unknown[]; data: T; exact: boolean; part?: number; text?: string };
type Done = { kind: 'done'; acknowledged: boolean; error?: string };
type NoticeDone = { kind: 'done'; error?: string; output?: { data: unknown; text: string; partial?: boolean } };
type Installed = { kind: 'installed'; status: number };
type BriefDone = { kind: 'done'; status: number; output?: string | null; error?: string | null };

async function request(deps: AgentDeps, step: Request): Promise<{ status: number; raw: string }> {
  let response: ApiResponse;
  try {
    response = await deps.request(deps.ctx, {
      method: step.body === undefined ? 'GET' : 'POST',
      path: step.path,
      query: step.query,
      body: step.body === undefined ? undefined : JSON.parse(step.body) as Record<string, unknown>,
      bounds: step.bounds,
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
  return runOfficeProtocol(deps, 'chat-read', { ...options, json: deps.json }, display,
    { kind: 'done', acknowledged: false, error: 'Office chat read was not confirmed' });
}

export async function runChatPins<T>(
  deps: AgentDeps, options: { room?: string }, display: (view: ChatReadDisplay<T>) => Promise<void>,
): Promise<Done | Installed> {
  return runOfficeProtocol(deps, 'chat-pins', { ...options, json: deps.json }, display,
    { kind: 'done', acknowledged: false, error: 'Office pins read was not confirmed' });
}

export async function runChatNotice(deps: AgentDeps, options: object): Promise<NoticeDone | Installed> {
  return runOfficeProtocol<never, NoticeDone>(deps, 'chat-notice', options, undefined,
    { kind: 'done', error: 'Office notice operation unconfirmed. Inspect its current disposition before retrying.' });
}

export async function runJournalBrief(deps: AgentDeps, hookEvent?: string): Promise<BriefDone | Installed | undefined> {
  const disconnected: BriefDone = { kind: 'done', status: 4 };
  const result = await runOfficeProtocol<never, BriefDone>(deps, 'journal-brief',
    { json: deps.json, hookEvent }, undefined, disconnected);
  return result === disconnected ? undefined : result;
}

async function runOfficeProtocol<T, Result extends { kind: 'done' }>(
  deps: AgentDeps, protocol: 'chat-read' | 'chat-pins' | 'chat-notice' | 'journal-brief', options: object,
  display: ((view: ChatReadDisplay<T>) => Promise<void>) | undefined, disconnected: Result,
): Promise<Result | Installed> {
  const binary = deps.ctx.workerIdentity !== undefined && existsSync(WORKER_CLIENT_ENTRY) ? WORKER_CLIENT_ENTRY : ownerNativeBinary();
  const child = spawn(binary, [`--office-${protocol}-protocol`], {
    env: { PATH: process.env.PATH }, stdio: ['pipe', 'pipe', 'ignore'],
  });
  const lines = createInterface({ input: child.stdout, crlfDelay: Infinity });
  const disconnect = () => {
    lines.close();
    child.stdout.destroy();
  };
  child.once('error', disconnect);
  child.stdin.once('error', disconnect);
  const send = (frame: object | boolean) => child.stdin.write(JSON.stringify(frame) + '\n');
  let started = false;
  try {
    send(options);
    for await (const line of lines) {
      started = true;
      const step = JSON.parse(line) as Request | ChatReadDisplay<T> | Result;
      switch (step.kind) {
        case 'request':
          send(await request(deps, step));
          break;
        case 'display':
          if (!display) return disconnected;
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
  return disconnected;
}
