/**
 * @fileoverview The `reverie agent` commands the native client runs (crates/reverie-agent-cli).
 *
 * A laptop's entry runs them itself and never starts this script for them. This script still names each one, so
 * that `reverie agent --help`, the office's list of its client's commands (cli-command-list.ts) and the console
 * image keep them, and hands a call to whichever native client is here:
 *
 * - the office's client, run by a laptop whose own entry predates a command's move, runs that laptop's installed
 *   script, which still has the command;
 * - a laptop reached without its entry runs the entry;
 * - a console session runs `reverie-backend --agent`.
 *
 * The native client parses the arguments, prints the output and help, and sets the exit status; nothing of them
 * is decided here.
 *
 * @module cli-agent-native
 */
import { spawn } from 'node:child_process';
import { existsSync } from 'node:fs';
import { constants as osConstants } from 'node:os';
import type { Command } from 'commander';
import { AGENT_EXIT } from './agent-exit-codes.js';
import { ownerNativeBinary } from './owner-auth/native-store.js';
import { WORKER_CLIENT_ENTRY } from './worker-client-paths.js';

/**
 * Each native command path under `agent`, a group before its members, with the line `reverie agent --help` shows.
 * crates/reverie-agent-cli/command-paths.json is the same list, and both sides' tests hold it to their own tree.
 */
export const NATIVE_AGENT_COMMANDS: readonly (readonly [path: string, description: string])[] = [
  ['context', 'Read current self profile/core context; old startup is unknown without a harness receipt'],
  ['context receipt', 'Report an exact previously issued context snapshot as harness input'],
  ['capabilities', 'Read current authenticated grants, supported commands and credential references; writes nothing'],
  ['github', 'Read issue, comments (first 100), or job-log from GitHub as JSON'],
  ['credentials', 'List granted named PATs or explicitly install one private local copy; never prints material'],
  ['credentials list', 'List current named publication credential grants without secret values'],
  [
    'credentials status',
    'Inspect own registration/grant availability; expiry and repository access stay explicit unknowns',
  ],
  ['credentials install', 'Install one granted credential as a private local file; never print its value'],
  [
    'office',
    'Explicitly enter or leave office using your owner-granted manageOffice permission; saved identity and conversations remain',
  ],
  [
    'restart-employee',
    'Request a same-recipe employee restart using manageOffice; never edits runtime, plan or account',
  ],
  [
    'model',
    'Read an employee’s Claude model, or choose one with your owner-granted manageModels permission; it is applied with /model only at an idle, empty composer',
  ],
];

/** Run the program with these arguments, this process's streams and `env`; its exit status, or undefined when it never started. */
export function runInherited(
  program: string,
  args: readonly string[],
  env: NodeJS.ProcessEnv
): Promise<number | undefined> {
  return new Promise((resolve) => {
    const child = spawn(program, [...args], { env, stdio: 'inherit' });
    // A signal sent to this process is meant for the command, which the child now is.
    const handlers = (['SIGINT', 'SIGTERM', 'SIGHUP'] as const).map((signal) => {
      const handler = () => child.kill(signal);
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

/** `reverie <args>`, run by the native client; resolves with the exit status. */
export type NativeAgentRun = (args: readonly string[]) => Promise<number>;

/** The real hand-over. */
export const runNativeAgent: NativeAgentRun = async (args) => {
  let status: number | undefined;
  if (process.env.REVERIE_WORKER_IDENTITY_FILE) {
    const { FOLLOWING_ENV, INSTALLED_SCRIPT, runScript } = await import('./worker-client-follow.js');
    if (process.env[FOLLOWING_ENV] && process.argv[1] !== INSTALLED_SCRIPT)
      status = await runScript(INSTALLED_SCRIPT, args, process.env);
    else if (existsSync(WORKER_CLIENT_ENTRY)) status = await runInherited(WORKER_CLIENT_ENTRY, args, process.env);
  } else status = await runInherited(ownerNativeBinary(), ['--agent', ...args.slice(1)], process.env);
  if (status !== undefined) return status;
  console.error('The native reverie client could not be started; nothing was done.');
  return AGENT_EXIT.error;
};

/** Register each native command under `agent` as a hand-over that keeps its name and description. */
export function registerNativeAgentCommands(agent: Command, run: NativeAgentRun = runNativeAgent): void {
  const made = new Map<string, Command>();
  for (const [path, description] of NATIVE_AGENT_COMMANDS) {
    const words = path.split(' ');
    const parent = words.length === 1 ? agent : made.get(words.slice(0, -1).join(' '));
    if (!parent) throw Error(`native command ${path} is listed before its group`);
    const command = parent
      .command(words[words.length - 1]!)
      .description(description)
      // Options, operands and help belong to the native client.
      .helpOption(false)
      .allowUnknownOption()
      .allowExcessArguments()
      .action(async () => {
        process.exitCode = await run([agent.name(), ...words, ...command.args]);
      });
    made.set(path, command);
  }
}
