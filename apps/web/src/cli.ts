/**
 * @fileoverview Reverie CLI command definitions
 *
 * Defines all CLI commands and subcommands for managing Claude sessions
 * and the web server.
 *
 * @module cli
 */

import { Command } from 'commander';
import { createRequire } from 'module';
import http from 'node:http';
import https from 'node:https';
import { existsSync, readFileSync } from 'node:fs';
import { isAbsolute, join } from 'node:path';
import { homedir } from 'node:os';
import { dataPath, configuredDataDir } from './config/instance.js';
import { registerHelpCommands } from './cli-help.js';
import { readReverieCredentials } from './reverie-credentials.js';
import { casePath } from './config/cases-dir.js';
import { assertValidBasePath } from './config/base-path.js';
import {
  agentSkillDir,
  agentSkillDirFor,
  CLAUDE_AGENT_SKILL_DIR,
  installAgentSkillInto,
  removeAgentSkillFrom,
  type AgentSkillApplyResult,
} from './hooks-config.js';
import type { AgentSkillDir } from './config/cli-registry/types.js';
import { getCli, listClis } from './config/cli-registry/registry.js';
import { registerAgentCommands } from './cli-agent.js';
import { registerBoardCommands } from './cli-board.js';
import { resolveMcpConfig, runMcpStdio } from './mcp-server.js';
import { getStore } from './state-store.js';
import { getErrorMessage } from './types.js';
import { DOCUMENT_ATTACHMENT_EXTENSIONS, isSupportedAttachmentExtension } from './attachment-registry.js';
import { daemonStatus, startDaemon, stopDaemon, type WebLaunchOptions } from './daemon-control.js';
import { FRONT_UNAVAILABLE_EXIT, execFront, frontLaunch, restoreNodeOptions } from './rust-front/launch.js';
import { isLoopbackBindHost, isUnauthenticatedNetworkAcknowledged } from './web/network-auth-policy.js';
import { confirm, heading, isInteractive, kv, palette, rule, tint, withSpinner, type Tone } from './cli-style.js';
import type { ToolResult } from './utils/dependency-checker.js';
import type { ReportStyle } from './utils/dependency-report.js';

const require = createRequire(import.meta.url);
const pkg = require('../package.json') as { version: string };

const program = new Command();

program.name('reverie').description('Reverie company workspace and agent session manager').version(pkg.version);

function makeAttachmentMagicLink(filePath: string): string {
  return `reverie://attach?path=${encodeURIComponent(filePath)}`;
}

async function postAttachment(apiUrl: string, sessionId: string, filePath: string): Promise<boolean> {
  const { username, password } = readReverieCredentials();
  const url = new URL(`/api/sessions/${encodeURIComponent(sessionId)}/attachments`, apiUrl);
  const body = JSON.stringify({ path: filePath });
  const transport = url.protocol === 'https:' ? https : http;

  return new Promise((resolve) => {
    const headers: Record<string, string | number> = {
      Accept: 'application/json',
      'Content-Type': 'application/json',
      'Content-Length': Buffer.byteLength(body),
    };
    if (password) {
      headers.Authorization = `Basic ${Buffer.from(`${username}:${password}`).toString('base64')}`;
    }

    const req = transport.request(
      {
        protocol: url.protocol,
        hostname: url.hostname,
        port: url.port,
        method: 'POST',
        path: `${url.pathname}${url.search}`,
        rejectUnauthorized: false,
        headers,
      },
      (res) => {
        res.resume();
        res.on('end', () => resolve(Boolean(res.statusCode && res.statusCode >= 200 && res.statusCode < 300)));
      }
    );
    req.on('error', () => resolve(false));
    req.write(body);
    req.end();
  });
}

program
  .command('attach <path>')
  .description('Show an attachment card for a local file')
  .option('-s, --session <id>', 'Reverie session ID (defaults to REVERIE_SESSION_ID)')
  .option('--url <url>', 'Reverie API URL (defaults to REVERIE_API_URL or https://127.0.0.1:3000)')
  .action(async (filePath, options) => {
    const extension = String(filePath).split('.').pop()?.toLowerCase() || '';
    if (!isAbsolute(filePath) || !isSupportedAttachmentExtension(extension)) {
      console.error(
        palette.err(
          `✗ attach requires an absolute path to an image (png, jpg, gif, webp), document (${DOCUMENT_ATTACHMENT_EXTENSIONS.join(', ')}), audio, video, md, txt or other text file`
        )
      );
      process.exit(1);
    }

    const sessionId = options.session || process.env.REVERIE_SESSION_ID;
    const apiUrl = options.url || process.env.REVERIE_API_URL || 'https://127.0.0.1:3000';
    if (sessionId && (await postAttachment(apiUrl, sessionId, filePath))) {
      console.log(palette.ok('✓ Attachment card requested'));
      return;
    }

    console.log(makeAttachmentMagicLink(filePath));
  });

// ============ Skill Commands ============

/** Same registry the server resolves case names through (mirrors `case-routes.ts`). */
const LINKED_CASES_FILE = join(configuredDataDir(), 'linked-cases.json');
/** Graceful shutdown budget before the process force-exits (see the SIGTERM handler). */
const SHUTDOWN_FORCE_EXIT_MS = 10_000;

/**
 * Case name to directory, checking `linked-cases.json` FIRST and falling back to the
 * shared single-user cases dir. Mirrors `resolveCasePath()` in `case-routes.ts`, which
 * is what the web UI and `quick-start` use. Without the linked-cases lookup this
 * command rejected every case linked in from outside `~/reverie-cases` with
 * "Case not found", even though the server resolved the same name fine.
 *
 * Sync and tolerant on purpose: a missing or malformed registry means "no linked
 * cases", never a crash.
 */
export function resolveCliCasePath(name: string): string {
  try {
    const linked = JSON.parse(readFileSync(LINKED_CASES_FILE, 'utf-8')) as Record<string, string>;
    const target = linked?.[name];
    if (typeof target === 'string' && target) return target;
  } catch {
    // no registry yet, or unreadable/invalid JSON: fall through to the cases dir
  }
  // Same resolver the server uses, so REVERIE_CASES_PATH (Docker Compose) moves
  // the CLI's idea of a case with it instead of leaving it on the home default.
  return casePath(name);
}

/**
 * Resolve where `skill install` / `skill uninstall` operate. Global is
 * `~/.claude/skills/reverie` (Claude Code's user-scope skill dir, read by every new
 * session); `--case <name>` targets `<case>/<skillDir>/reverie` for the given skills
 * directory (default: Claude Code's, `<case>/.claude/skills/reverie`), resolved through
 * `resolveCliCasePath()` above. The web server's automatic per-case injection
 * (`agentSkillEnabled`) covers multi-user spaces; this CLI is a local operator tool
 * and stays single-user.
 *
 * A missing case is REPORTED, not exited on: the exit lives in the wrapper below so
 * this resolution (including the linked-cases lookup, which shipped unguarded) can be
 * unit-tested without `process.exit(1)` taking the test runner down with it.
 */
export function resolveSkillTargetPath(options: {
  case?: string;
  skillDir?: AgentSkillDir;
}): { target: string; missingCase?: undefined } | { target?: undefined; missingCase: string } {
  if (options.case) {
    const casePath = resolveCliCasePath(options.case);
    if (!existsSync(casePath)) return { missingCase: casePath };
    return { target: agentSkillDirFor(casePath, options.skillDir ?? CLAUDE_AGENT_SKILL_DIR) };
  }
  return { target: join(homedir(), '.claude', 'skills', 'reverie') };
}

/** Exit-owning wrapper around `resolveSkillTargetPath()` for the two commands below. */
function resolveSkillTarget(options: { case?: string; skillDir?: AgentSkillDir }): string {
  const resolved = resolveSkillTargetPath(options);
  if (resolved.missingCase !== undefined) {
    console.error(palette.err(`✗ Case not found: ${resolved.missingCase}`));
    process.exit(1);
  }
  return resolved.target;
}

/**
 * The skills directory `skill install --mode <mode>` writes into, or why it cannot: a
 * mode the registry gives no skill, or a user-level install for a CLI other than Claude
 * Code (each CLI keeps its user-level skills somewhere else, and `npx skills add`
 * already knows every one of those places).
 */
export function resolveSkillInstallDir(options: {
  mode?: string;
  case?: string;
}): { skillDir: AgentSkillDir; error?: undefined } | { skillDir?: undefined; error: string } {
  const mode = options.mode ?? 'claude';
  const cli = getCli(mode);
  if (!cli) return { error: `Unknown mode: ${mode}` };
  const skillDir = agentSkillDir(cli.capabilities);
  if (!skillDir) return { error: `Mode ${mode} takes no Reverie agent skill` };
  if (!options.case && skillDir !== CLAUDE_AGENT_SKILL_DIR) {
    return {
      error: `Install this fork's packaged skill with reverie skill install --case <name>`,
    };
  }
  return { skillDir };
}

/**
 * Every distinct skills directory the registry can inject into, so
 * `skill uninstall --case` removes whatever any CLI's session left there.
 */
export function registryAgentSkillDirs(): AgentSkillDir[] {
  const dirs = new Set<AgentSkillDir>();
  for (const cli of listClis()) {
    const dir = agentSkillDir(cli.capabilities);
    if (dir) dirs.add(dir);
  }
  return [...dirs];
}

/** An AgentSkillApplyResult in words, and whether it counts as success. */
function describeSkillResult(result: AgentSkillApplyResult, target: string): { ok: boolean; text: string } {
  const messages: Record<AgentSkillApplyResult, { ok: boolean; text: string }> = {
    installed: { ok: true, text: `Agent skill installed: ${target}` },
    refreshed: { ok: true, text: `Agent skill refreshed (was stale): ${target}` },
    unchanged: { ok: true, text: `Agent skill already up to date: ${target}` },
    removed: { ok: true, text: `Agent skill removed: ${target}` },
    absent: { ok: true, text: `Nothing to remove at ${target}` },
    foreign: {
      ok: false,
      text: `${target} exists but is not Reverie-managed (no marker), refusing to touch it. Remove it yourself if you want the packaged skill there.`,
    },
    symlink: {
      ok: false,
      text: `${target} (or its parent) is a symlink, refusing to write through it.`,
    },
  };
  return messages[result];
}

/** Print an AgentSkillApplyResult for humans; exit non-zero when nothing was done. */
function reportSkillResult(result: AgentSkillApplyResult, target: string): void {
  const message = describeSkillResult(result, target);
  if (message.ok) {
    console.log(palette.ok(`✓ ${message.text}`));
  } else {
    console.error(palette.err(`✗ ${message.text}`));
    process.exit(1);
  }
}

const skillCmd = program
  .command('skill')
  .description('Manage the Reverie agent skill (lets an agent inside a session drive the API)');

skillCmd
  .command('install')
  .description('Install the agent skill globally (~/.claude/skills/reverie) or into one case')
  .option('-g, --global', 'Install into ~/.claude/skills/reverie, picked up by every new session (the default)')
  .option('-c, --case <name>', 'Install into <case>/.claude/skills/reverie instead (linked cases resolve too)')
  .option(
    '-m, --mode <mode>',
    'With --case: install where that run mode looks for skills (codex: <case>/.agents/skills/reverie)',
    'claude'
  )
  .action(async (options: { global?: boolean; case?: string; mode?: string }) => {
    try {
      const resolved = resolveSkillInstallDir(options);
      if (resolved.error !== undefined) {
        console.error(palette.err(`✗ ${resolved.error}`));
        process.exit(1);
      }
      const target = resolveSkillTarget({ case: options.case, skillDir: resolved.skillDir });
      reportSkillResult(await installAgentSkillInto(target), target);
    } catch (err) {
      console.error(palette.err(`✗ Failed to install agent skill: ${getErrorMessage(err)}`));
      process.exit(1);
    }
  });

skillCmd
  .command('uninstall')
  .description('Remove Reverie-managed agent skill copies (never touches a user-authored one)')
  .option('-g, --global', 'Remove from ~/.claude/skills/reverie (the default)')
  .option(
    '-c, --case <name>',
    "Remove every Reverie-managed copy from that case instead, whichever CLI's directory it is in (linked cases resolve too)"
  )
  .action(async (options: { global?: boolean; case?: string }) => {
    try {
      if (!options.case) {
        const target = resolveSkillTarget(options);
        reportSkillResult(await removeAgentSkillFrom(target), target);
        return;
      }
      let failed = false;
      let removedAny = false;
      for (const skillDir of registryAgentSkillDirs()) {
        const target = resolveSkillTarget({ case: options.case, skillDir });
        const result = await removeAgentSkillFrom(target);
        if (result === 'absent') continue;
        if (result === 'symlink') {
          // A shared-skills layout (`.agents/skills -> ../.claude/skills`) is deliberate:
          // skip it rather than fail the whole sweep.
          console.log(palette.warn(`- Skipped ${target}: it (or its parent) is a symlink, so it was not touched`));
          continue;
        }
        removedAny = true;
        const message = describeSkillResult(result, target);
        if (message.ok) console.log(palette.ok(`✓ ${message.text}`));
        else {
          console.error(palette.err(`✗ ${message.text}`));
          failed = true;
        }
      }
      if (!removedAny) console.log(palette.ok(`✓ No Reverie-managed agent skill in case ${options.case}`));
      if (failed) process.exit(1);
    } catch (err) {
      console.error(palette.err(`✗ Failed to remove agent skill: ${getErrorMessage(err)}`));
      process.exit(1);
    }
  });

// ============ Agent Commands (session-to-session, any CLI mode) ============

registerAgentCommands(program);
registerBoardCommands(program);

// ============ MCP server (any MCP client drives Reverie) ============

program
  .command('mcp')
  .description(
    'Run a Model Context Protocol server on stdio, so MCP clients (Claude Code, Claude Desktop, Codex, Gemini CLI, Cursor, ...) can start, prompt, wait on, read and delete Reverie sessions'
  )
  .option('--url <url>', 'Reverie server URL (default: $REVERIE_API_URL; never guessed)')
  .option(
    '--allow-any-session',
    'Let the tools prompt, interrupt and delete sessions this server did not start (default: only its own)'
  )
  .option(
    '--chat',
    'Also offer the chat tools (rooms, say, read, who, join and leave, poll, vote), as the Reverie session this server runs in; off by default so a client carries none of their schemas'
  )
  .action(async (options: { url?: string; allowAnySession?: boolean; chat?: boolean }) => {
    await runMcpStdio(
      resolveMcpConfig({
        url: options.url,
        allowAnySession: options.allowAnySession,
        chat: options.chat,
        version: pkg.version,
      })
    );
    process.exit(0);
  });

// ============ Session Commands ============

const sessionCmd = program.command('session').alias('s').description('List saved sessions');

/** Session status in the shared vocabulary: idle is fine, busy is working, anything else is a problem. */
function sessionStatusLabel(status: string): string {
  if (status === 'idle') return palette.ok('idle');
  if (status === 'busy') return palette.warn('busy');
  return palette.err(status);
}

/**
 * The one session listing, read from the saved state the web server writes.
 * This process owns no sessions and never writes that file: the server is its
 * only writer. `reverie list` calls the same renderer without the stopped section.
 */
function printSessionList(options: { includeStopped: boolean }): void {
  const stored = Object.values(getStore().getSessions());
  if (stored.length === 0) {
    console.log(palette.warn('No sessions found'));
    return;
  }

  const activeSessions = stored.filter((s) => s.status !== 'stopped');
  console.log(heading('Active Sessions (from web server):'));
  if (activeSessions.length === 0) {
    console.log('  (none)');
  } else {
    for (const session of activeSessions) {
      const name = session.name ? ` (${session.name})` : '';
      const mode = session.mode === 'shell' ? palette.muted(' [shell]') : '';
      const cost = session.totalCost ? palette.muted(` $${session.totalCost.toFixed(4)}`) : '';
      console.log(
        `  ${palette.info(session.id.slice(0, 8))} ${sessionStatusLabel(session.status)}${name}${mode}${cost} ${session.workingDir}`
      );
    }
  }

  if (options.includeStopped) {
    const stoppedSessions = stored.filter((s) => s.status === 'stopped');
    if (stoppedSessions.length > 0) {
      console.log(heading('Stopped Sessions:'));
      for (const session of stoppedSessions) {
        const name = session.name ? ` (${session.name})` : '';
        console.log(
          `  ${palette.muted(session.id.slice(0, 8))} ${palette.muted('stopped')}${name} ${session.workingDir}`
        );
      }
    }
  }
  console.log('');
}

sessionCmd
  .command('list')
  .alias('ls')
  .description('List all sessions')
  .action(() => printSessionList({ includeStopped: true }));

// ============ Utility Commands ============

/** What probing the web server found. */
interface WebServerProbe {
  reachable: boolean;
  /** The URL that answered, or the first candidate when nothing did. */
  url: string;
  statusCode?: number;
  version?: string;
  authRequired?: boolean;
  /** Live session states from `/api/status`, when the probe could read them. */
  sessions?: Array<{ status?: string }>;
}

/**
 * GET `<base>/api/status` with a short timeout, tolerating the self-signed cert an
 * `--https` install uses. ANY HTTP answer proves the server is up: a 401 just
 * means it wants credentials (sent when available, same env → data-dir `.env`
 * fallback as `reverie attach`).
 */
function probeWebServerAt(base: string): Promise<WebServerProbe | null> {
  let url: URL;
  try {
    url = new URL('/api/status', base);
  } catch {
    return Promise.resolve(null);
  }
  const { username, password } = readReverieCredentials();
  const transport = url.protocol === 'https:' ? https : http;
  const headers: Record<string, string> = { Accept: 'application/json' };
  if (password) {
    headers.Authorization = `Basic ${Buffer.from(`${username}:${password}`).toString('base64')}`;
  }

  return new Promise((resolve) => {
    const req = transport.request(
      {
        protocol: url.protocol,
        hostname: url.hostname,
        port: url.port,
        method: 'GET',
        path: url.pathname,
        rejectUnauthorized: false,
        headers,
        timeout: 3000,
      },
      (res) => {
        const chunks: Buffer[] = [];
        let received = 0;
        res.on('data', (chunk: Buffer) => {
          received += chunk.length;
          if (received <= 1024 * 1024) chunks.push(chunk);
        });
        res.on('end', () => {
          const statusCode = res.statusCode ?? 0;
          if (statusCode === 401) {
            resolve({ reachable: true, url: base, statusCode, authRequired: true });
            return;
          }
          let version: string | undefined;
          let sessions: Array<{ status?: string }> | undefined;
          try {
            const parsed = JSON.parse(Buffer.concat(chunks).toString('utf-8')) as {
              data?: { version?: unknown; sessions?: unknown };
            };
            const data = parsed?.data ?? (parsed as { version?: unknown; sessions?: unknown });
            if (typeof data?.version === 'string') version = data.version;
            if (Array.isArray(data?.sessions)) sessions = data.sessions as Array<{ status?: string }>;
          } catch {
            // Not JSON, but still an answer, so still running.
          }
          resolve({ reachable: true, url: base, statusCode, version, sessions });
        });
      }
    );
    req.on('timeout', () => req.destroy(new Error('timeout')));
    req.on('error', () => resolve(null));
    req.end();
  });
}

program
  .command('status')
  .description('Show whether the Reverie web server is running, plus session state')
  .option('--url <url>', 'Server URL to probe (defaults to REVERIE_API_URL, then local port)')
  .action(async (options: { url?: string }) => {
    // Issue #230: this command runs in its own fresh process, so it reports the
    // real server, never this process's own (always empty) state.
    const port = process.env.REVERIE_PORT || '3000';
    const candidates = options.url
      ? [options.url]
      : process.env.REVERIE_API_URL
        ? [process.env.REVERIE_API_URL]
        : [`https://127.0.0.1:${port}`, `http://127.0.0.1:${port}`];
    let probe: WebServerProbe = { reachable: false, url: candidates[0] };
    for (const candidate of candidates) {
      const answer = await probeWebServerAt(candidate);
      if (answer) {
        probe = answer;
        break;
      }
    }

    console.log(heading('Reverie Status'));
    console.log(rule(40));

    console.log(heading('Web Server:'));
    if (probe.reachable) {
      const version = probe.version ? ` (v${probe.version})` : '';
      console.log(kv('Status', `${palette.ok('running')}${version} at ${probe.url}`));
      if (probe.authRequired) {
        console.log(palette.muted('  (answers 401: set REVERIE_PASSWORD/REVERIE_USERNAME to see session details)'));
      }
    } else {
      console.log(kv('Status', `${palette.err('not reachable')} at ${candidates.join(' or ')}`));
      console.log(
        palette.muted('  (start it with `reverie web`, or check your service: systemctl --user status reverie-web)')
      );
    }

    // Prefer the server's live view; fall back to the shared saved state, labeled
    // as such, so the numbers are never silently a different thing.
    if (probe.sessions) {
      const live = probe.sessions;
      console.log(heading('Sessions (live, from the server):'));
      console.log(kv('Total', String(live.length)));
      console.log(kv('Idle', String(live.filter((s) => s.status === 'idle').length)));
      console.log(kv('Busy', String(live.filter((s) => s.status === 'busy').length)));
    } else {
      const storedValues = Object.values(getStore().getSessions());
      console.log(heading('Sessions (from saved state):'));
      console.log(kv('Active', String(storedValues.filter((s) => s.status !== 'stopped').length)));
      console.log(kv('Idle', String(storedValues.filter((s) => s.status === 'idle').length)));
      console.log(kv('Busy', String(storedValues.filter((s) => s.status === 'busy').length)));
    }
    console.log('');
  });

program
  .command('reset')
  .description('Reset all state')
  .option('-f, --force', 'Skip confirmation')
  .action(async (options) => {
    if (!options.force) {
      console.log(palette.warn('This will clear all saved state.'));
      // Non-interactive callers keep the old refusal: a script piping into the
      // CLI must never be able to reset state by hanging on an unseen question.
      if (!isInteractive()) {
        console.log(palette.warn('Use --force to confirm.'));
        return;
      }
      if (!(await confirm('Reset all Reverie state?'))) {
        console.log(palette.muted('○ Cancelled, nothing was changed'));
        return;
      }
    }

    getStore().reset();

    console.log(palette.ok('✓ All state reset'));
  });

program
  .command('list')
  .alias('ls')
  .description('List active sessions (shorthand; `reverie session list` also shows stopped ones)')
  .action(() => printSessionList({ includeStopped: false }));

// ============ TUI ============

program
  .command('span [url]')
  .description('Open a Reverie window across all displays on this Mac (for a server elsewhere, pass its URL)')
  .action(async (url: string | undefined) => {
    if (process.platform !== 'darwin') {
      console.error('reverie span opens the window on this machine and needs macOS.');
      process.exitCode = 1;
      return;
    }
    const { spanDisplays, systemSpanHost } = await import('./span-displays.js');
    try {
      const launch = await spanDisplays(url ?? 'http://localhost:5000', systemSpanHost());
      const { x, y, width, height } = launch.union;
      console.log(`Display union: position ${x},${y}  size ${width}x${height}`);
      console.log(`Browser: ${launch.bin}`);
      console.log(`URL:     ${launch.url}`);
      console.log(`Launched spanning window (pid ${launch.pid ?? 'unknown'}).`);
      console.log(
        "If it filled only one monitor, turn off 'Displays have separate Spaces', log out and in, and run it again."
      );
    } catch (error) {
      console.error(error instanceof Error ? error.message : String(error));
      process.exitCode = 1;
    }
  });

program
  .command('tui')
  .argument('[n]', 'attach straight to the nth session of `reverie tui --list`')
  .description('Terminal dashboard for your sessions (the web UI remains the primary surface)')
  .option('-l, --list', 'Print the numbered session list and exit, instead of opening the dashboard')
  .action(async (position: string | undefined, options: { list?: boolean }) => {
    // Imported here, not at the top: the dashboard pulls in the whole TUI core,
    // and every other command would pay for it at startup.
    const { runTui, runTuiAttach, runTuiList } = await import('./tui/tui-app.js');

    if (options.list) {
      process.exitCode = await runTuiList();
      return;
    }
    if (position !== undefined) {
      const n = Number.parseInt(position, 10);
      if (!Number.isSafeInteger(n) || n < 1) {
        console.error(palette.err(`"${position}" is not a session number.`));
        console.error(`Run ${palette.info('reverie tui --list')} to see them.`);
        process.exitCode = 1;
        return;
      }
      process.exitCode = await runTuiAttach(n);
      return;
    }
    // The dashboard owns the terminal until it quits; exiting explicitly keeps a
    // stray handle (a socket mid-close) from stranding the user's shell.
    process.exit(await runTui());
  });

// ============ Web / daemon / service Commands ============

/** Shared option set for the commands that can launch a web server. */
function addWebLaunchOptions(cmd: Command): Command {
  return cmd
    .option('-H, --host <host>', 'Host to bind to', process.env.REVERIE_HOST || '127.0.0.1')
    .option('-p, --port <port>', 'Port to listen on (env: REVERIE_PORT)', process.env.REVERIE_PORT || '3000')
    .option('--https', 'Enable HTTPS with self-signed certificate (only needed for remote access, not localhost)')
    .option(
      '--base-url <path>',
      'Sub-path Reverie is mounted under behind a reverse proxy, e.g. /reverie (env: REVERIE_BASE_URL)',
      process.env.REVERIE_BASE_URL || '/'
    )
    .option('--title-hostname <hostname>', 'Override the hostname shown in the browser title')
    .option('--goal-private-config <path>', 'Explicit operator-private Goal bootstrap (absent means unavailable)')
    .option('--service-auth-config <path>', 'Explicit tracked service authentication config (absent means unavailable)')
    .option('--resource-replacement', 'Enable the installed protected resource actor (broker private bootstrap also required)')
    .option(
      '--allow-unauthenticated-network',
      'Allow non-loopback web access without REVERIE_PASSWORD (dangerous; terminal control is exposed)'
    )
    .option(
      '--multiuser',
      'Enable opt-in multi-user mode (named users in ~/.reverie/users.json; env: REVERIE_MULTIUSER)'
    );
}

/** Normalize commander's strings for the development web launcher. */
function toWebLaunchOptions(options: {
  host: string;
  port: string;
  https?: boolean;
  baseUrl?: string;
  titleHostname?: string;
  allowUnauthenticatedNetwork?: boolean;
  multiuser?: boolean;
  goalPrivateConfig?: string;
  serviceAuthConfig?: string;
  resourceReplacement?: boolean;
}): WebLaunchOptions {
  const port = parseInt(options.port, 10);
  if (!Number.isInteger(port) || port <= 0 || port > 65535) {
    console.error(palette.err(`✗ Invalid port: ${options.port}`));
    process.exit(1);
  }
  let basePath: string;
  try {
    basePath = assertValidBasePath(options.baseUrl);
  } catch (err) {
    console.error(palette.err(`✗ ${err instanceof Error ? err.message : String(err)}`));
    process.exit(1);
  }
  return {
    host: options.host,
    port,
    https: !!options.https,
    basePath,
    titleHostname: options.titleHostname,
    allowUnauthenticatedNetwork: !!options.allowUnauthenticatedNetwork,
    multiuser: !!options.multiuser,
    ...(options.goalPrivateConfig === undefined ? {} : { goalPrivateConfig: options.goalPrivateConfig }),
    ...(options.serviceAuthConfig === undefined ? {} : { serviceAuthConfig: options.serviceAuthConfig }),
    ...(options.resourceReplacement === true ? {resourceReplacement: true} : {}),
  };
}

/**
 * The server prints this itself, but into a log file nobody reads when it is
 * detached or supervised. Repeat it where the operator is actually looking.
 */
function warnIfUnauthenticatedNetwork(launch: WebLaunchOptions): void {
  if (isLoopbackBindHost(launch.host)) return;
  if (isUnauthenticatedNetworkAcknowledged(launch.allowUnauthenticatedNetwork)) return;
  console.log(
    palette.warn(
      `⚠ Binding ${launch.host} without REVERIE_PASSWORD: anyone who can reach this port gets terminal control.`
    )
  );
  console.log(palette.warn('  Set REVERIE_PASSWORD, or bind 127.0.0.1 and front it with tailscale serve.'));
}

// Web interface command
const webCmd = addWebLaunchOptions(program.command('web').description('Start the web interface'))
  .option('-d, --daemon', 'Run detached in the background; survives the shell, logs to <data dir>/web.log')
  .option('--stop', 'Stop a server started with --daemon')
  .option('--status', 'Report whether a detached server is running');

webCmd.action(async (options) => {
  // The flag is surfaced to the rest of the process via the env var so
  // isMultiUserMode() has a single source of truth (see config/multiuser.ts).
  if (options.multiuser) process.env.REVERIE_MULTIUSER = '1';
  const launch = toWebLaunchOptions(options);

  if (options.stop) {
    // stopDaemon waits for the process to actually exit (up to 15s).
    const result = await withSpinner('Stopping Reverie...', () => stopDaemon(launch));
    if (result.ok && result.reason === 'not-running') {
      console.log(palette.muted(`○ ${result.message}`));
      return;
    }
    if (result.ok) {
      console.log(palette.ok(`✓ ${result.message ?? `Stopped Reverie (pid ${result.pid})`}`));
      console.log(palette.muted('  Your agents keep running in tmux.'));
      return;
    }
    console.error(palette.err(`✗ ${result.message ?? 'Could not stop the server'}`));
    process.exit(1);
  }

  if (options.status) {
    const status = await daemonStatus(launch);
    if (status.responding) {
      const version = status.version ? ` (v${status.version})` : '';
      console.log(palette.ok(`✓ Responding at ${status.url}${version}`));
    } else {
      console.log(palette.warn(`○ Nothing answering at ${status.url}`));
    }
    console.log(kv('Daemon pid', status.running ? palette.ok(String(status.pid)) : palette.muted('not running'), 11));
    console.log(palette.muted(kv('Pidfile', status.pidFile, 11)));
    console.log(palette.muted(kv('Log', status.logPath, 11)));
    if (!status.running && status.responding) {
      console.log(palette.muted('  (running, but not started with --daemon: probably a service or a foreground run)'));
    }
    return;
  }

  if (options.daemon) {
    warnIfUnauthenticatedNetwork(launch);
    // The start polls /api/status for up to 30s; without this the shell just sits there.
    const result = await withSpinner('Starting Reverie in the background, waiting for it to answer...', () =>
      startDaemon(launch)
    );
    if (result.ok) {
      console.log(palette.ok(`\n✓ Reverie is running at ${result.url} (pid ${result.pid})`));
      console.log(palette.muted(`  Logs: ${result.logPath}`));
      console.log(palette.muted('  Stop it with: reverie web --stop'));
      console.log(palette.muted('  Production restart policy belongs to the Docker deployment.'));
      return;
    }
    console.error(palette.err(`\n✗ ${result.message ?? 'Failed to start'}`));
    process.exit(1);
  }

  const { startConfiguredWebServer } = await import('./goal-web-launch.js');
  const host = launch.host;
  const port = launch.port;
  const https = launch.https;
  const basePath = launch.basePath ?? '';
  // Single source of truth for subsystems that read it directly (e.g. renderers).
  if (basePath) process.env.REVERIE_BASE_URL = basePath;
  const displayHost = host === '0.0.0.0' ? 'localhost' : host;

  console.log(
    palette.info(
      `Starting Reverie web interface on ${displayHost}:${port}${basePath ? basePath + '/' : ''}${https ? ' (HTTPS)' : ''}...`
    )
  );

  // The native front owns every listener. This process becomes the front, which runs the real server as its child
  // (the branch below); with no front to start, it exits without serving at all.
  try {
    const front = frontLaunch(process.env, process.argv, process.execPath);
    if (front) execFront(front);
  } catch (err) {
    console.error(palette.err(`✗ ${getErrorMessage(err)}`));
    process.exit(FRONT_UNAVAILABLE_EXIT);
  }
  // The front's child from here on. Node flags the launcher carried in NODE_OPTIONS are for this process only.
  restoreNodeOptions();

  {
    // Graceful shutdown on SIGTERM/SIGINT/SIGHUP, or the native front's shutdown frame. Installed before startup,
    // so one that arrives while the server is starting is kept and acted on once it exists.
    const shutdown = webShutdown();
    for (const signal of ['SIGTERM', 'SIGINT', 'SIGHUP'] as const) process.on(signal, () => shutdown.request(signal));
    // The server prints its own "running at" line (it also covers the daemon and
    // service launch paths), so this one used to be a duplicate of it.
    const server = await startWebOrExit(() => startConfiguredWebServer(launch));
    shutdown.attach(server);
    if (https) {
      console.log(palette.warn('  Note: Accept the self-signed certificate in your browser on first visit'));
    }
    console.log(palette.muted('  Press Ctrl+C to stop\n'));
  }
});

/**
 * Start the web server, or say why not and exit 1. A start that throws (a chat database that fails its
 * check, a port in use) must end the process non-zero, so the supervisor counts it as a failed start.
 * The exit is injectable so this is tested without ending the test runner.
 */
export async function startWebOrExit<T>(
  start: () => Promise<T>,
  exit: (code: number) => never = process.exit
): Promise<T> {
  try {
    return await start();
  } catch (err) {
    console.error(palette.err(`✗ Failed to start web server: ${getErrorMessage(err)}`));
    return exit(1);
  }
}

/**
 * The web process's one shutdown. `request` may come before the server exists (a signal or the front's shutdown
 * frame during startup): it is kept, and the stop runs as soon as `attach` supplies the server. The forced exit is
 * armed at the first request either way, so a startup or stop that hangs cannot keep the process alive. A KeepAlive
 * LaunchDaemon only respawns the server once it EXITS (systemd would SIGKILL after TimeoutStopSec; launchd does
 * not); seen after a self-update on macOS: port closed, process alive, service down.
 */
export function webShutdown(
  exit: (code: number) => never = process.exit,
  forceMs: number = SHUTDOWN_FORCE_EXIT_MS
): { request(signal: string): void; attach(server: { stop(): Promise<unknown> }): void } {
  let server: { stop(): Promise<unknown> } | undefined;
  let requested = false;
  let stopping = false;
  const run = () => {
    if (!server || !requested || stopping) return;
    stopping = true;
    const target = server;
    void stopWebAndExit(() => target.stop(), exit).catch(() => undefined);
  };
  return {
    request(signal) {
      if (requested) return;
      requested = true;
      console.log(palette.warn(`\n${signal} received, shutting down gracefully...`));
      setTimeout(() => {
        console.error(palette.err(`Shutdown did not finish in ${forceMs / 1000}s, forcing exit`));
        exit(1);
      }, forceMs).unref();
      run();
    },
    attach(started) {
      server = started;
      run();
    },
  };
}

/**
 * Stop the web server and exit with its outcome: 0 only when stop() resolved. A stop that throws (a
 * flush or close that failed) makes this process exit 1 rather than 0. Whether the caller sees that status
 * is the caller's: `reverie web --stop` only waits for the pid to disappear and does not read it. The exit
 * is injectable so this is tested without ending the test runner.
 */
export async function stopWebAndExit(
  stop: () => Promise<unknown>,
  exit: (code: number) => never = process.exit
): Promise<never> {
  try {
    await stop();
  } catch (err) {
    console.error(palette.err(`Error during shutdown: ${getErrorMessage(err)}`));
    return exit(1);
  }
  return exit(0);
}

// Read-only: a deployment runs it from a new image, with the data mounted read-only, before it stops the office.
program
  .command('check-data')
  .description('Read the office data as this version would start on it, changing nothing; exit 3 names what it cannot read')
  .option('--data <dir>', 'Console data directory (defaults to REVERIE_DATA_DIR)')
  .action(async (options: { data?: string }) => {
    const { checkOfficeData } = await import('./data-check.js');
    const report = checkOfficeData(options.data ?? configuredDataDir());
    console.log(JSON.stringify(report));
    process.exitCode = report.ok ? 0 : 3;
  });

// A compatibility refusal only. No host service installer/control module is loaded.
program
  .command('service [retired-arguments...]', { hidden: true })
  .description('Retired host service command. Use the reviewed Docker deployment and its container restart policy.')
  .allowUnknownOption()
  .action(() => {
    console.error('The host service command is retired. Use the reviewed Docker deployment; no host service was changed.');
    process.exitCode = 2;
  });

// ============ Multi-user Commands ============
//
// Operate directly on ~/.reverie/users.json (via user-store) with NO running
// server, honoring REVERIE_INSTANCE. This is the headless bootstrap path and the
// recovery answer to "locked out: last admin forgot password".

/** Read a password from stdin without echoing. Falls back to plain read on non-TTY. */
function promptHiddenPassword(question: string): Promise<string> {
  const stdin = process.stdin;
  if (!stdin.isTTY || typeof stdin.setRawMode !== 'function') {
    // Non-interactive: read a single line from stdin.
    return new Promise((resolve) => {
      let buf = '';
      stdin.setEncoding('utf8');
      stdin.on('data', (d) => (buf += d));
      stdin.on('end', () => resolve(buf.replace(/\r?\n$/, '')));
    });
  }
  return new Promise((resolve) => {
    process.stdout.write(question);
    let input = '';
    stdin.setRawMode(true);
    stdin.resume();
    stdin.setEncoding('utf8');
    const onData = (chunk: string) => {
      for (const c of chunk) {
        if (c === '\n' || c === '\r' || c === '\u0004') {
          stdin.setRawMode!(false);
          stdin.pause();
          stdin.removeListener('data', onData);
          process.stdout.write('\n');
          resolve(input);
          return;
        } else if (c === '\u0003') {
          process.stdout.write('\n');
          process.exit(1);
        } else if (c === '\u007f' || c === '\b') {
          input = input.slice(0, -1);
        } else {
          input += c;
        }
      }
    };
    stdin.on('data', onData);
  });
}

function readAllStdin(): Promise<string> {
  return new Promise((resolve) => {
    let buf = '';
    process.stdin.setEncoding('utf8');
    process.stdin.on('data', (d) => (buf += d));
    process.stdin.on('end', () => resolve(buf.replace(/\r?\n$/, '')));
  });
}

// ── Owner account (host administration; never over HTTP) ──────────────────────
const ownerCmd = program
  .command('owner')
  .description('Owner sign-in: bootstrap, reset the password or two-step, unlock, policy, service tokens')
  .option('--host', 'Run even though this shell is inside an agent session (operator use only)');
async function ownerStore() {
  const { OwnerAuthStore } = await import('./owner-auth/store.js');
  return new OwnerAuthStore(dataPath('owner-auth.json'));
}
async function ownerAction(work: () => Promise<void>): Promise<void> {
  try {
    const { assertHostShell } = await import('./owner-auth/admin.js');
    assertHostShell(process.env, !!ownerCmd.opts().host);
    await work();
  } catch (err) {
    console.error(palette.err(`✗ ${err instanceof Error ? err.message : String(err)}`));
    process.exit(1);
  }
}
function printOneTime(username: string, password: string): void {
  // Printed once, to this terminal only; never written to a log or file.
  console.log(`Owner: ${username}`);
  console.log(`One-time password: ${password}`);
  console.log('Sign in at /owner/login; the first sign-in must choose a new password.');
}
ownerCmd
  .command('bootstrap')
  .description('Create the owner account with a one-time password (change forced at first sign-in)')
  .requiredOption('--username <name>', 'Owner username')
  .option('--force', 'Replace an existing owner account entirely (two-step, devices and sessions end)')
  .option('--enforce', 'Require owner sign-in from the start (policy enforce); use it on a fresh install')
  .action((options: { username: string; force?: boolean; enforce?: boolean }) =>
    ownerAction(async () => {
      const { bootstrap } = await import('./owner-auth/admin.js');
      const result = await bootstrap(await ownerStore(), options.username, {
        force: !!options.force,
        enforce: !!options.enforce,
      });
      printOneTime(result.username, result.oneTimePassword);
      if (options.enforce) console.log('Owner policy: enforce');
    })
  );
ownerCmd
  .command('reset-password')
  .description('Lockout recovery: issue a new one-time password and end every session')
  .action(() =>
    ownerAction(async () => {
      const { resetPassword, describe } = await import('./owner-auth/admin.js');
      const store = await ownerStore();
      const password = await resetPassword(store);
      printOneTime(String(describe(store).username), password);
    })
  );
ownerCmd
  .command('reset-2fa')
  .description('Lost authenticator: remove two-step, recovery codes and remembered devices; end every session')
  .action(() =>
    ownerAction(async () => {
      const { resetTwoFactor } = await import('./owner-auth/admin.js');
      await resetTwoFactor(await ownerStore());
      console.log('Two-step sign-in removed. Set it up again from /owner/account.');
    })
  );
ownerCmd
  .command('unlock')
  .description('Clear a sign-in lockout')
  .action(() =>
    ownerAction(async () => {
      const { unlock } = await import('./owner-auth/admin.js');
      await unlock(await ownerStore());
      console.log('Unlocked.');
    })
  );
ownerCmd
  .command('logout-all')
  .description('End every owner session and forget every remembered device')
  .action(() =>
    ownerAction(async () => {
      const { logoutEverywhere } = await import('./owner-auth/admin.js');
      await logoutEverywhere(await ownerStore());
      console.log('All owner sessions and remembered devices ended.');
    })
  );
ownerCmd
  .command('policy <mode>')
  .description(
    'off (no checks), log (allow, record what enforce would refuse), enforce (refused while it would lock you out)'
  )
  .option('--force-lockout-risk', 'turn enforce on although the checks fail (audited)')
  .action((mode: string, opts: { forceLockoutRisk?: boolean }) =>
    ownerAction(async () => {
      const { setPolicy } = await import('./owner-auth/admin.js');
      const { audited } = await setPolicy(await ownerStore(), mode as 'off' | 'log' | 'enforce', {
        forceLockoutRisk: !!opts.forceLockoutRisk,
      });
      console.log(`Owner policy: ${mode}`);
      if (!audited)
        console.error('Warning: the audit line for this change could not be written (owner-auth-audit.jsonl).');
    })
  );
ownerCmd
  .command('preflight')
  .description('What would lock you or the host services out if enforce went on now (no secrets)')
  .action(() =>
    ownerAction(async () => {
      const { enforceProblems } = await import('./owner-auth/admin.js');
      const problems = await enforceProblems(await ownerStore());
      console.log(problems.length ? 'Not ready:\n- ' + problems.join('\n- ') : 'Ready: enforce would lock no one out.');
    })
  );
ownerCmd
  .command('service-token <action> <name>')
  .description('issue (prints the token once) or revoke a service token, e.g. for the host watcher')
  .action((action: string, name: string) =>
    ownerAction(async () => {
      const { issueServiceToken, revokeServiceToken, OwnerAdminError } = await import('./owner-auth/admin.js');
      const store = await ownerStore();
      if (action === 'issue') console.log(await issueServiceToken(store, name));
      else if (action === 'revoke')
        console.log((await revokeServiceToken(store, name)) ? 'Revoked.' : 'No such service.');
      else throw new OwnerAdminError('Use issue or revoke');
    })
  );
ownerCmd
  .command('keepers [action] [entry]')
  .description(
    'list, add or remove a keeper: a company employee id that may nudge, interrupt and read any agent session'
  )
  .action((action: string | undefined, entry: string | undefined) =>
    ownerAction(async () => {
      const { addKeeper, removeKeeper, listKeepers, OwnerAdminError } = await import('./owner-auth/admin.js');
      const store = await ownerStore();
      if (!action || action === 'list') console.log(listKeepers(store).join('\n') || '(none)');
      else if (!entry) throw new OwnerAdminError('Name the keeper: a company employee id');
      else if (action === 'add') console.log((await addKeeper(store, entry)).join('\n'));
      else if (action === 'remove') console.log((await removeKeeper(store, entry)) ? 'Removed.' : 'Not a keeper.');
      else throw new OwnerAdminError('Use list, add or remove');
    })
  );
ownerCmd
  .command('admins [action] [entry]')
  .description(
    'list, add or remove an admin: a company employee id that may call the admin routes (session create, company recovery)'
  )
  .action((action: string | undefined, entry: string | undefined) =>
    ownerAction(async () => {
      const { addAdmin, removeAdmin, listAdmins, OwnerAdminError } = await import('./owner-auth/admin.js');
      const store = await ownerStore();
      if (!action || action === 'list') console.log(listAdmins(store).join('\n') || '(none)');
      else if (!entry) throw new OwnerAdminError('Name the admin: a company employee id');
      else if (action === 'add') console.log((await addAdmin(store, entry)).join('\n'));
      else if (action === 'remove') console.log((await removeAdmin(store, entry)) ? 'Removed.' : 'Not an admin.');
      else throw new OwnerAdminError('Use list, add or remove');
    })
  );
ownerCmd
  .command('status')
  .description('Show the owner account state (no secrets)')
  .action(() =>
    ownerAction(async () => {
      const { describe } = await import('./owner-auth/admin.js');
      console.log(JSON.stringify(describe(await ownerStore()), null, 2));
    })
  );

const usersCmd = program.command('users').description('Manage multi-user accounts (~/.reverie/users.json)');

usersCmd
  .command('add <name>')
  .description('Create a user (prompts for password; use --password-stdin for scripts)')
  .option('--admin', 'Create as an admin')
  .option('--password-stdin', 'Read the password from stdin instead of prompting')
  .action(async (name, options) => {
    const { createUser, isValidUsername } = await import('./user-store.js');
    if (!isValidUsername(name)) {
      console.error(palette.err('✗ Username must be lowercase, start alphanumeric, 2-32 chars ([a-z0-9_-])'));
      process.exit(1);
    }
    try {
      let password: string;
      if (options.passwordStdin) {
        password = await readAllStdin();
      } else {
        password = await promptHiddenPassword('New password: ');
        const confirm = await promptHiddenPassword('Confirm password: ');
        if (password !== confirm) {
          console.error(palette.err('✗ Passwords do not match'));
          process.exit(1);
        }
      }
      if (!password || password.length < 8) {
        console.error(palette.err('✗ Password must be at least 8 characters'));
        process.exit(1);
      }
      const user = await createUser({ username: name, role: options.admin ? 'admin' : 'user', password });
      console.log(palette.ok(`✓ Created ${user.role} "${user.username}"`));
    } catch (err) {
      console.error(palette.err(`✗ ${getErrorMessage(err)}`));
      process.exit(1);
    }
  });

usersCmd
  .command('passwd <name>')
  .description('Reset a user password')
  .option('--password-stdin', 'Read the new password from stdin instead of prompting')
  .action(async (name, options) => {
    const { setPassword } = await import('./user-store.js');
    try {
      let password: string;
      if (options.passwordStdin) {
        password = await readAllStdin();
      } else {
        password = await promptHiddenPassword('New password: ');
        const confirm = await promptHiddenPassword('Confirm password: ');
        if (password !== confirm) {
          console.error(palette.err('✗ Passwords do not match'));
          process.exit(1);
        }
      }
      await setPassword(name, password, { mustChangePassword: false });
      console.log(palette.ok(`✓ Password updated for "${name}"`));
    } catch (err) {
      console.error(palette.err(`✗ ${getErrorMessage(err)}`));
      process.exit(1);
    }
  });

usersCmd
  .command('list')
  .alias('ls')
  .description('List all users')
  .action(async () => {
    const { readUsers } = await import('./user-store.js');
    const users = await readUsers(true);
    if (users.length === 0) {
      console.log(palette.warn('No users defined (run: reverie users add <name> --admin)'));
      return;
    }
    console.log(palette.emph('\nUsers:'));
    for (const u of users) {
      const role = u.role === 'admin' ? palette.accent('admin') : palette.info('user ');
      const state = u.disabled ? palette.err('disabled') : palette.ok('enabled ');
      const flags = [u.mustChangePassword ? 'must-change-pw' : '', u.canBypassPermissions ? 'can-bypass' : '']
        .filter(Boolean)
        .join(' ');
      console.log(`  ${role} ${state} ${u.username}${flags ? palette.muted(`  [${flags}]`) : ''}`);
    }
    console.log('');
  });

usersCmd
  .command('rm <name>')
  .description('Delete a user')
  .option('--delete-space', "Also delete the user's ~/reverie-users/<name> space")
  .action(async (name, options) => {
    const { deleteUser, deleteUserSpace } = await import('./user-store.js');
    try {
      await deleteUser(name);
      if (options.deleteSpace) {
        await deleteUserSpace(name);
        console.log(palette.ok(`✓ Deleted user "${name}" and their space`));
      } else {
        console.log(palette.ok(`✓ Deleted user "${name}" (space left on disk)`));
      }
    } catch (err) {
      console.error(palette.err(`✗ ${getErrorMessage(err)}`));
      process.exit(1);
    }
  });

/**
 * Missing REQUIRED tools are failures; a missing optional one or a skipped check
 * is just absence, so it stays muted rather than shouting red at everyone
 * without LibreOffice installed.
 */
function dependencyTone(result: ToolResult): Tone {
  if (result.status === 'ok') return 'ok';
  if (result.status === 'skipped') return 'idle';
  return result.required ? 'err' : 'idle';
}

/**
 * The colorize hook `dependency-report.ts` was written for. Versions stay in the
 * default color (they are data, not a verdict); everything that IS a verdict is
 * painted, and the supporting detail is muted so the glyph column reads first.
 */
const DOCTOR_STYLE: ReportStyle = {
  title: (text) => palette.emph(text),
  heading: (text) => palette.emph(palette.info(text)),
  glyph: (result, glyph) => tint(dependencyTone(result), glyph),
  label: (text) => text,
  status: (result, text) => (result.status === 'ok' ? text : tint(dependencyTone(result), text)),
  path: (text) => palette.muted(text),
  meta: (text) => palette.muted(text),
  summary: (text) => palette.emph(text),
};

program
  .command('doctor')
  .alias('check-deps')
  .description('Check Reverie tool dependencies (Node, Claude CLI, tmux, LibreOffice, MS Office)')
  .option('--json', 'Output structured JSON instead of a table')
  .option('--category <name>', 'Only check one category (core|office|other)')
  .action(async (options) => {
    const { createRealHost, checkAll } = await import('./utils/dependency-checker.js');
    const { renderTable, renderJson, computeExitCode } = await import('./utils/dependency-report.js');
    const { dependencyRegistry, TOOL_CATEGORIES } = await import('./config/dependency-registry.js');

    if (options.category && !(TOOL_CATEGORIES as readonly string[]).includes(options.category)) {
      console.error(`Unknown category "${options.category}". Valid categories: ${TOOL_CATEGORIES.join(', ')}`);
      process.exit(2);
    }

    const host = createRealHost();
    const allTools = dependencyRegistry();
    const registry = options.category ? allTools.filter((t) => t.category === options.category) : allTools;
    const results = checkAll(registry, host);

    if (options.json) {
      // Raw JSON, never styled: this output is parsed, not read.
      console.log(JSON.stringify(renderJson(results, host.environment), null, 2));
    } else {
      console.log(renderTable(results, host.environment, DOCTOR_STYLE));
    }
    process.exit(computeExitCode(results));
  });

registerHelpCommands(program);

export { program };
