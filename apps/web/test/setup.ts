/**
 * @fileoverview Global test setup for Reverie tests
 *
 * SAFETY: The suite gets a temporary HOME and explicitly enables runtime test
 * mode before application modules load. Tests therefore cannot touch the real
 * Reverie state/cases tree or launch external tmux-backed agent sessions.
 *
 * This setup file strips shell-level configuration that can leak from a running
 * Reverie instance — auth (`REVERIE_PASSWORD`/`REVERIE_USERNAME`), the gesture
 * flag, and the three INSTANCE-selection vars that would otherwise point the
 * suite at a real data dir or tmux socket — then handles mock/timer cleanup
 * between tests.
 */

import { existsSync, mkdtempSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { afterAll, afterEach, vi } from 'vitest';
import { tempTeardown } from './helpers/settle-children.js';

const originalHome = process.env.HOME;
const originalUserProfile = process.env.USERPROFILE;
const originalVitest = process.env.VITEST;
const originalTemp = {
  TMPDIR: process.env.TMPDIR,
  TMP: process.env.TMP,
  TEMP: process.env.TEMP,
  TMUX_TMPDIR: process.env.TMUX_TMPDIR,
};
const originalXdg = {
  XDG_CONFIG_HOME: process.env.XDG_CONFIG_HOME,
  XDG_CACHE_HOME: process.env.XDG_CACHE_HOME,
  XDG_DATA_HOME: process.env.XDG_DATA_HOME,
};
const originalPlaywrightBrowsersPath = process.env.PLAYWRIGHT_BROWSERS_PATH;
// Refuse to run against a live instance. A data dir holding `state.json` belongs
// to a running Reverie, so this run shares that instance's memory limit and can
// reach live state through anything the env strip below misses. On 2026-10-15
// a run in the live container OOM-killed the CTO pane and wrote fixtures into
// live state. Run the suite in a development container instead.
const liveDataDir = [process.env.REVERIE_DATA_DIR].find((dir) => !!dir && existsSync(join(dir, 'state.json')));
if (liveDataDir) {
  throw new Error(
    `Refusing to run tests inside a live Reverie instance (data dir ${liveDataDir}). ` +
      'Use a development container without REVERIE_DATA_DIR.'
  );
}

const testHome = mkdtempSync(join(tmpdir(), 'reverie-vitest-'));

if (originalPlaywrightBrowsersPath === undefined && originalHome) {
  process.env.PLAYWRIGHT_BROWSERS_PATH =
    process.platform === 'darwin'
      ? join(originalHome, 'Library', 'Caches', 'ms-playwright')
      : process.platform === 'win32'
        ? join(process.env.LOCALAPPDATA || join(originalHome, 'AppData', 'Local'), 'ms-playwright')
        : join(originalHome, '.cache', 'ms-playwright');
}
process.env.HOME = testHome;
process.env.USERPROFILE = testHome;
process.env.XDG_CONFIG_HOME = join(testHome, '.config');
process.env.XDG_CACHE_HOME = join(testHome, '.cache');
process.env.XDG_DATA_HOME = join(testHome, '.local', 'share');
// Temp dirs too: tests make their own with mkdtemp(tmpdir()) and many never remove them (about 12k dirs, 1.9 GB on
// one laptop in six days). Point the temp dir at one per-file directory that the teardown below removes, so it takes
// them all with it; os.tmpdir() reads these on every call, so this covers every test file and helper. It is a short
// sibling of the HOME, not nested inside it: tests bind Unix sockets under it, and macOS allows only 103 characters
// for a socket path, which a longer prefix would push past.
const testTmp = mkdtempSync(join(tmpdir(), 'rvt-'));
process.env.TMPDIR = testTmp;
process.env.TMP = testTmp;
process.env.TEMP = testTmp;
// tmux ignores TMPDIR and puts its default socket under TMUX_TMPDIR (else /tmp), so without this every test file that
// starts a real tmux shares one server. Under the same per-file directory, files running side by side never meet.
process.env.TMUX_TMPDIR = testTmp;
const tempDirs = tempTeardown([testHome, testTmp]);
process.env.VITEST = 'true';

for (const key of Object.keys(process.env)) {
  if (key.startsWith('REVERIE_')) delete process.env[key];
}
if (process.env.NIX_REVERIE_TEST_RUST_ROUTE_HANDLER)
  process.env.REVERIE_RUST_ROUTE_HANDLER = process.env.NIX_REVERIE_TEST_RUST_ROUTE_HANDLER;
if (process.env.NIX_REVERIE_TEST_OWNER_STORE)
  process.env.REVERIE_OWNER_STORE_BIN = process.env.NIX_REVERIE_TEST_OWNER_STORE;
// A test that runs `reverie web` as a process gets the front the check built. A checkout without this
// uses its own Cargo build (see src/rust-front/launch.ts).
if (process.env.NIX_REVERIE_TEST_FRONT) process.env.REVERIE_NATIVE_FRONT_BIN = process.env.NIX_REVERIE_TEST_FRONT;

// Explicitly document the most consequential inherited settings below. The
// loop above intentionally also catches future container/deployment variables.
delete process.env.REVERIE_PASSWORD;
delete process.env.REVERIE_USERNAME;
// Gesture availability changes renderIndexHtml output (injects the
// __reverieGestureAvailable flag), breaking byte-identity assertions
// (test/server-index-title.test.ts) when the shell exports REVERIE_GESTURE=1.
delete process.env.REVERIE_GESTURE;
// REVERIE_BASE_URL (#381) is read by the WebServer constructor as a fallback; an
// operator who exports it (exactly who the feature is for) would otherwise see the
// root-install byte-identity assertions fail.
delete process.env.REVERIE_BASE_URL;
// CLAUDE_CONFIG_DIR (#255) relocates Claude's whole tree, transcripts included, and
// `claudeProjectsDir()` reads it before it ever looks at `homedir()`. A developer who runs
// Reverie against a separate Claude account exports exactly this, and every test that writes
// a transcript fixture under the temp HOME's `~/.claude/projects` then reads "no transcript"
// (found at merge of #467: test/session-custom-model-restart.test.ts went red).
delete process.env.CLAUDE_CONFIG_DIR;
// These override HOME or contain provider configuration/credentials. Strip them
// before importing application modules, just as for the Claude account above.
delete process.env.CODEX_HOME;
delete process.env.DSH_HOME;
delete process.env.GEMINI_CLI_HOME;
delete process.env.GROK_HOME;
delete process.env.PI_CODING_AGENT_DIR;
delete process.env.OPENCODE_CONFIG;
delete process.env.OPENCODE_CONFIG_DIR;
delete process.env.OPENCODE_CONFIG_CONTENT;
delete process.env.GOOGLE_APPLICATION_CREDENTIALS;
delete process.env.ANTHROPIC_AUTH_TOKEN;
delete process.env.CLAUDE_CODE_OAUTH_TOKEN;
delete process.env.OPENAI_ACCESS_TOKEN;
delete process.env.CODEX_AUTH_TOKEN;
delete process.env.GOOGLE_OAUTH_ACCESS_TOKEN;
delete process.env.OMP_AUTH_BROKER_TOKEN;
// Covers built-in and custom providers without inheriting a developer's key.
// Native fixture opt-ins, Nix bindings and browser/tool installation paths stay.
for (const key of Object.keys(process.env)) {
  if (key.endsWith('_API_KEY')) delete process.env[key];
}

// Instance selection is PROCESS-WIDE and is what `src/config/instance.ts` derives
// both the data dir and the tmux socket from, so a shell that exports any of these
// three reaches straight past the temp HOME above and undoes the isolation this
// file exists to provide:
//
//   - REVERIE_DATA_DIR is the dangerous one. It is an ABSOLUTE override read in
//     `getDataDir()`, so it bypasses HOME entirely: a developer who exports it
//     (or a shell left over from `reverie web -d`) has the suite reading and
//     WRITING their real `state.json`, `users.json`, `intents.json` and
//     `hook-secret` instead of a throwaway tree. Found live 2026-08-29 (#356):
//     `session-routes-workspace-hooks.test.ts` overwrote a production
//     `remote-hosts.json` with its `h1/box/10.0.0.5` fixture. `os.homedir()`
//     itself DOES follow `$HOME`, so with this var gone `getDataDir()` lands
//     under the temp HOME like everything else. (#356 first answered this by
//     pointing the var at a second throwaway dir; deleting it is the same
//     protection with one tree to clean up.)
//   - REVERIE_INSTANCE moves the data dir to `~/.reverie-<name>` and the socket to
//     `reverie-<name>`. Inside the temp HOME that is not a data-loss risk, but it
//     silently changes the paths tests assert on — and `scripts/run-beta.sh`
//     exports it, so any shell that has run a beta carries it.
//   - REVERIE_TMUX_SOCKET renames the socket `resolveTmuxSocketName()` returns.
//     `TmuxManager` no-ops its shell commands under vitest, so this is assertion
//     drift rather than a stray `tmux -L` against prod — but it is the same class
//     of leak and the same one-line fix.
//
// ⚠️ These must be deleted HERE rather than in a test, because `REVERIE_INSTANCE`
// is captured into a module-level const the first time `config/instance.ts` is
// imported. A setup file runs before any application module loads; a beforeEach
// would already be too late.
delete process.env.REVERIE_INSTANCE;
delete process.env.REVERIE_DATA_DIR;
delete process.env.REVERIE_TMUX_SOCKET;
// Docker Compose binds cases outside HOME. Leaving this set makes route tests
// write into the deployment's real case root instead of their temp HOME.
delete process.env.REVERIE_CASES_PATH;

// A manager built without a front's terminal lanes takes a fake terminal owner (test/helpers/fake-terminal-owner.ts):
// no manager in the suite reaches tmux unless its test runs it behind a real front.
const { useTerminalOwner } = await import('../src/rust-front/terminal-owner.js');
const { fakeTerminalOwner } = await import('./helpers/fake-terminal-owner.js');
useTerminalOwner(() => fakeTerminalOwner());

afterEach(() => {
  vi.clearAllMocks();
  vi.useRealTimers();
});

afterAll(async () => {
  // Let in-flight console-log rpc forwards drain before the worker environment
  // tears down. On loaded CI runners the channel otherwise closes while the last
  // "onUserConsoleLog" call is still pending, and that single unhandled
  // EnvironmentTeardownError fails the run after every test has passed
  // (observed twice on the PR #175/#176 merge commit; never locally).
  const { promise: drained, resolve: drainDone } = Promise.withResolvers<void>();
  setTimeout(drainDone, 50);
  await drained;

  if (originalHome === undefined) delete process.env.HOME;
  else process.env.HOME = originalHome;

  if (originalUserProfile === undefined) delete process.env.USERPROFILE;
  else process.env.USERPROFILE = originalUserProfile;

  if (originalVitest === undefined) delete process.env.VITEST;
  else process.env.VITEST = originalVitest;

  if (originalPlaywrightBrowsersPath === undefined) delete process.env.PLAYWRIGHT_BROWSERS_PATH;
  else process.env.PLAYWRIGHT_BROWSERS_PATH = originalPlaywrightBrowsersPath;

  for (const [key, value] of Object.entries(originalTemp)) {
    if (value === undefined) delete process.env[key];
    else process.env[key] = value;
  }
  for (const [key, value] of Object.entries(originalXdg)) {
    if (value === undefined) delete process.env[key];
    else process.env[key] = value;
  }

  // A child a test spawned can still be writing into the temp directories; removing them under it fails with
  // ENOTEMPTY after every test passed. Wait for the children to exit first (bounded), stop any that do not, and keep
  // the directories (failing by name) rather than delete under one that cannot be stopped.
  await tempDirs.finish();
});

// afterAll never fires for a fully-skipped test file (no tests execute), which
// would leak the temp home created above. The exit hook is the backstop: a no-op
// when afterAll already removed or kept the directories, and it never removes
// them under a live child.
process.on('exit', () => tempDirs.backstop());
