/** The `reverie agent` commands the native client runs: named here, parsed and run there. */
import { describe, expect, it } from 'vitest';
import { spawnSync } from 'node:child_process';
import { readFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import { Command } from 'commander';
import { NATIVE_AGENT_COMMANDS, registerNativeAgentCommands } from '../src/cli-agent-native.js';
import { agentCommandPaths, commandPaths } from '../src/cli-command-list.js';

/** The list both clients are held to; the Nix check copies it beside the other crate fixtures. */
const listed = (() => {
  const read = (relative: string) => readFileSync(fileURLToPath(new URL(relative, import.meta.url)), 'utf8');
  let text: string;
  try {
    text = read('../../../crates/reverie-agent-cli/command-paths.json');
  } catch {
    text = read('./fixtures/agent-cli/command-paths.json');
  }
  return JSON.parse(text) as { native: string[]; console: string[] };
})();

function program(seen: string[][], status = 0) {
  const root = new Command('reverie').exitOverride();
  const agent = root.command('agent');
  registerNativeAgentCommands(agent, async (args) => {
    seen.push([...args]);
    return status;
  });
  return root;
}

describe('native agent commands', () => {
  it('lists the real registered command paths, parents included', async () => {
    const paths = await agentCommandPaths();
    for (const path of ['agent', 'agent journal', 'agent journal save', 'agent chat read', 'plans', 'plans show'])
      expect(paths).toContain(path);
    const root = new Command('x');
    root.command('a').command('b');
    expect(commandPaths(root)).toEqual(['a', 'a b']);
  });

  it('names exactly the commands the native client parses, and the two lists are the whole client', async () => {
    expect(NATIVE_AGENT_COMMANDS.map(([path]) => 'agent ' + path).sort()).toEqual(listed.native);
    // What the office reports as its client's commands is unchanged by which client runs each one.
    expect(await agentCommandPaths()).toEqual([...listed.native, ...listed.console].sort());
    expect(listed.console.filter((path) => listed.native.includes(path))).toEqual([]);
  });

  it('hands the words over unparsed, help and unknown options included', async () => {
    const previous = process.exitCode;
    try {
      for (const words of [
        ['agent', 'capabilities', '--json'],
        ['agent', 'credentials', 'install', 'repo-code', '--json'],
        ['agent', 'credentials', 'list', '--help'],
        ['agent', 'credentials'],
        ['agent', 'credentials', '--help'],
        ['agent', 'credentials', 'unknown-member', '--flag'],
        ['agent', 'github', 'issue', 'owner/repo', '7', '--credential', 'repo-code'],
        ['agent', 'github', '-h'],
        ['agent', 'context', '--json'],
        ['agent', 'context', 'receipt', '--digest', 'sha256:abc', '--stage', 'startup'],
        ['agent', 'office', 'b70db8c4-2f39-43d0-95e6-6c1851bea5b9', '--in', '--json'],
        ['agent', 'restart-employee', 'b70db8c4-2f39-43d0-95e6-6c1851bea5b9', '--force'],
        ['agent', 'model', 'b70db8c4-2f39-43d0-95e6-6c1851bea5b9', 'claude-opus-5-5', '--effort', 'high'],
      ]) {
        const seen: string[][] = [];
        await program(seen, 4).parseAsync(words, { from: 'user' });
        expect(seen).toEqual([words]);
        expect(process.exitCode).toBe(4);
      }
    } finally {
      process.exitCode = previous;
    }
  });

  it('keeps each command in the help of its group', () => {
    const root = program([]);
    const agent = root.commands[0]!;
    expect(agent.helpInformation()).toContain('capabilities');
    expect(agent.helpInformation()).toMatch(/github\s+Read issue, comments \(first 100\), or job-log from GitHub/);
    const credentials = agent.commands.find((command) => command.name() === 'credentials')!;
    expect(credentials.commands.map((command) => command.name())).toEqual(['list', 'status', 'install']);
  });

  const backend = process.env.NIX_REVERIE_TEST_OWNER_STORE;
  it.skipIf(!backend)('the console binary runs them, and refuses outside a session before any request', () => {
    const run = (args: string[], env: NodeJS.ProcessEnv = {}) =>
      spawnSync(backend!, ['--agent', ...args], { encoding: 'utf8', env: { PATH: process.env.PATH, ...env } });
    for (const args of [
      ['capabilities', '--json'],
      ['credentials', 'list'],
      ['credentials', 'install', 'repo-code'],
      ['context'],
      ['office', 'b70db8c4-2f39-43d0-95e6-6c1851bea5b9', '--out'],
      ['model', 'b70db8c4-2f39-43d0-95e6-6c1851bea5b9'],
    ]) {
      const refused = run(args);
      expect(refused.status).toBe(4);
      expect(refused.stdout).toBe('');
      expect(refused.stderr).toContain('Not inside a Reverie-managed session');
    }
    const help = run(['credentials', 'install', '--help']);
    expect(help.status).toBe(0);
    expect(help.stdout).toContain('Install one granted credential as a private local file; never print its value');
    const unknown = run(['credentials', 'absent']);
    expect(unknown.status).toBe(4);
    expect(unknown.stderr).toContain("This reverie client has no command 'agent credentials absent'");
    // An unreachable office is an error of the command, never a guess.
    const session = {
      REVERIE_MUX: '1',
      REVERIE_API_URL: 'http://127.0.0.1:1',
      REVERIE_SESSION_ID: '11111111-1111-4111-8111-111111111111',
      HOME: '/nonexistent',
    };
    const neither = run(['office', 'b70db8c4-2f39-43d0-95e6-6c1851bea5b9', '--json'], session);
    expect(neither.status).toBe(4);
    expect(JSON.parse(neither.stdout)).toEqual({ success: false, error: 'Choose exactly one of --in or --out.' });
    const both = run(['office', 'b70db8c4-2f39-43d0-95e6-6c1851bea5b9', '--in', '--out'], session);
    expect(both.status).toBe(4);
    expect(both.stderr).toContain('\u2717 Choose exactly one of --in or --out.');
    const down = run(['credentials', 'list', '--json'], session);
    expect(down.status).toBe(4);
    expect(JSON.parse(down.stdout)).toEqual({
      success: false,
      error: 'Credential access or private destination refused. Existing files were not replaced.',
    });
  });
});
