/**
 * @fileoverview `reverie agent api METHOD ROUTE`: one office route, called with the laptop's own credential.
 *
 * Every `reverie agent …` command is a client of one office HTTP route, and the office's sentences name both forms
 * (an escalation brief, for one). A client that is older than the office lacks the newest commands; with this one it
 * can still call the route the sentence names. It is no new access: only a laptop's agent may use it, with its
 * machine identity, to the office's own origin, and the route keeps every check it has for the matching command.
 * An agent outside a laptop holds a person's sign-in instead, which this command never sends.
 *
 * When a client lacks a command, `explainMissingCommands` says so in those terms instead of commander's bare
 * "unknown command".
 *
 * @module cli-agent-api
 */
import type { Command } from 'commander';
import type { AgentDeps } from './cli-agent.js';
import { AGENT_EXIT as EXIT } from './agent-exit-codes.js';

const METHODS = ['GET', 'POST', 'PUT', 'PATCH', 'DELETE'] as const;
type Method = (typeof METHODS)[number];
type Run = (json: boolean, work: (deps: AgentDeps) => Promise<number>) => Promise<void>;
/** Long enough for the routes that wait for the supervisor's next pass (a rebuild asks for up to a minute). */
const API_TIMEOUT_MS = 120_000;
/** An office route: an absolute path under /api, without a dot segment, a scheme or a fragment. */
const ROUTE = /^\/api\/[A-Za-z0-9._~!$&'()*+,;=:@%/-]*(\?[A-Za-z0-9._~!$&'()*+,;=:@%/?-]*)?$/;

/** The hint shown wherever a command is missing: the route form, and how to call it. */
export const ROUTE_HINT =
  "Every reverie agent command calls one office route, and the office's own sentences name it (an escalation " +
  "brief names each step's route). Call that route with `reverie agent api <METHOD> <route> [--data '<json>']`, " +
  'for example `reverie agent api POST /api/company/escalations/<id>/rebuild`.';

function parseRoute(method: string, route: string, data: string | undefined) {
  const verb = method.toUpperCase();
  if (!(METHODS as readonly string[]).includes(verb)) return { error: `The method is one of ${METHODS.join(', ')}.` };
  if (!ROUTE.test(route) || route.split(/[/?]/).some((part) => part === '.' || part === '..'))
    return { error: 'The route is an office path that starts with /api/, as the office names it.' };
  if (data === undefined) return { method: verb as Method, route };
  let body: unknown;
  try {
    body = JSON.parse(data);
  } catch {
    return { error: '--data is one JSON object.' };
  }
  if (!body || typeof body !== 'object' || Array.isArray(body)) return { error: '--data is one JSON object.' };
  return { method: verb as Method, route, body: body as Record<string, unknown> };
}

/** Call one office route as this laptop's agent; prints what the route answered. */
export async function agentApi(
  deps: AgentDeps,
  options: { method: string; route: string; data?: string }
): Promise<number> {
  if (deps.ctx.workerIdentity === undefined) {
    deps.io.err('reverie agent api is for an agent in its laptop, which calls the office with its own credential.');
    return EXIT.refused;
  }
  const parsed = parseRoute(options.method, options.route, options.data);
  if ('error' in parsed) {
    deps.io.err(parsed.error!);
    return EXIT.refused;
  }
  const [path, search] = parsed.route.split('?', 2) as [string, string | undefined];
  const query = search ? Object.fromEntries(new URLSearchParams(search)) : undefined;
  let response;
  try {
    response = await deps.request(deps.ctx, {
      method: parsed.method,
      path,
      ...(query ? { query } : {}),
      ...(parsed.body ? { body: parsed.body } : {}),
      timeoutMs: API_TIMEOUT_MS,
    });
  } catch (error) {
    deps.io.err(
      parsed.method === 'GET'
        ? `The office could not be read: ${error instanceof Error ? error.message : String(error)}`
        : 'The outcome is unconfirmed. It was not retried; read the state before asking again.'
    );
    return EXIT.error;
  }
  deps.io.out(response.json === undefined ? response.text : JSON.stringify(response.json));
  if (response.status >= 200 && response.status < 300 && response.json?.success !== false) return EXIT.ok;
  return [400, 401, 403, 404, 409].includes(response.status) ? EXIT.refused : EXIT.error;
}

export function registerApiCommand(agent: Command, run: Run): void {
  agent
    .command('api <method> <route>')
    .description(
      "Call one office route with this laptop's credential, as the office names it; for a command this client lacks"
    )
    .option('--data <json>', 'The JSON object the route takes')
    .action((method: string, route: string, options: { data?: string }) =>
      run(true, (deps) =>
        agentApi(deps, { method, route, ...(options.data === undefined ? {} : { data: options.data }) })
      )
    );
}

/**
 * Every command group under `root` answers a subcommand it does not know with what the client can do instead: the
 * route form. A group that has an action of its own takes unknown words as its arguments, as before (commander
 * runs the action first and never reaches this answer).
 */
export function explainMissingCommands(
  root: Command,
  io: { err(line: string): void; exit(code: number): void } = {
    err: (line) => console.error(line),
    exit: (code) => {
      process.exitCode = code;
    },
  }
): void {
  const walk = (command: Command, names: readonly string[]) => {
    const path = [...names, command.name()];
    if (command.commands.length)
      command.on('command:*', (operands: string[]) => {
        io.err(
          `This reverie client has no command '${[...path.slice(1), operands[0]].join(' ')}'; it may be older ` +
            `than the office. ${ROUTE_HINT}`
        );
        io.exit(EXIT.refused);
      });
    for (const child of command.commands) walk(child, path);
  };
  walk(root, []);
}
