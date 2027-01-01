/**
 * @fileoverview Unit + integration tests for TmuxManager
 *
 * Unit tests (mocked): validation, command construction, parsing logic.
 * Integration tests (real tmux): session creation, input, kill, reconciliation.
 *
 * Port: N/A (no server needed)
 */

import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest';
import { useFakeSubmitTimers, useRealSubmitTimers } from './helpers/submit-verifier-clock.js';
import {
  TmuxManager,
  buildCodexCommand,
  resolveActivePaneTarget,
} from '../src/tmux-manager.js';
import { execSync, exec } from 'node:child_process';
import type { MuxSession, CreateSessionOptions, RespawnPaneOptions } from '../src/mux-interface.js';
import type { SessionDocker } from '../src/types.js';
import { withWriteGate } from '../src/submit-settle.js';
import { acknowledgeMuxFixture } from './helpers/acknowledged-mux-fixture.js';
import { nativeOffice } from '../src/owner-auth/native-module.js';
import { useTerminalOwner } from '../src/rust-front/terminal-owner.js';
import { TmuxEffects } from '../src/rust-front/tmux-effects.js';
import { fakeTerminalOwner } from './helpers/fake-terminal-owner.js';
import { fakeTmuxEffects, terminalCommand, type InputHandler } from './helpers/fake-tmux-effects.js';
import { DEFAULT_TMUX_HISTORY_LIMIT } from '../src/config/terminal-history.js';
import { captureLocalMuxStartup, muxStartupProgram } from '../src/config/cli-registry/startup.js';

type PaneLaunch = { program: string; onlyIfDead: boolean; boxed: boolean; environment: Record<string, string> };
type StartPane = (socket: string, name: string, launch: PaneLaunch) => { outcome(): Promise<string> };

// ============================================================================
// Unit Tests (mocked)
// ============================================================================

// Mock child_process
vi.mock('node:child_process', async () => {
  const actual = await vi.importActual('node:child_process');
  return {
    ...actual,
    exec: vi.fn((_cmd: string, optionsOrCallback?: unknown, maybeCallback?: unknown) => {
      const callback = typeof optionsOrCallback === 'function' ? optionsOrCallback : maybeCallback;
      if (typeof callback === 'function') {
        setImmediate(() => callback(null, '', ''));
      }
      return {
        on: vi.fn(),
        kill: vi.fn(),
        pid: 12345,
      };
    }),
    execSync: vi.fn(),
    spawn: vi.fn(() => ({
      unref: vi.fn(),
      on: vi.fn(),
      pid: 12345,
    })),
  };
});

// Keep tmux metadata existence/writes controlled, but preserve the real read
// contract for the owned StateStore fixtures: actual ENOENT or original bytes.
// The test setup isolates HOME; these reads confer no publication authority.
vi.mock('node:fs', async () => {
  const actual = await vi.importActual<typeof import('node:fs')>('node:fs');
  return {
    ...actual,
    existsSync: vi.fn().mockReturnValue(false),
    readFileSync: vi.fn(actual.readFileSync),
    mkdirSync: vi.fn(),
    writeFile: vi.fn((_path: string, _data: string, cb: (err: Error | null) => void) => cb(null)),
  };
});

vi.mock('node:fs/promises', async () => {
  const actual = await vi.importActual('node:fs/promises');
  return {
    ...actual,
    writeFile: vi.fn(() => Promise.resolve()),
    rename: vi.fn(() => Promise.resolve()),
  };
});

describe('TmuxManager (unit)', () => {
  let manager: TmuxManager;
  const publications: Array<{ session: import('../src/session.js').Session; store: import('../src/state-store.js').StateStore; root: string }> = [];
  const mockedExecSync = vi.mocked(execSync);
  const mockedExec = vi.mocked(exec);
  const startPane = vi.fn<StartPane>();
  const resolveCliBinDir = vi.fn<ReturnType<typeof fakeTerminalOwner>['resolveCliBinDir']>();
  // What tmux says of a pane, keystrokes and their outcome: answered by each test.
  const terminalInput = vi.fn<InputHandler>();
  const panePid = vi.fn<(socket: string, name: string) => Promise<number | null>>();
  const paneDead = vi.fn<(socket: string, name: string) => boolean>();
  const sessionExists = vi.fn<(socket: string, name: string) => boolean>();
  const createTmux = vi.fn<(name: string, history: number, fallback: number, environment: Record<string, string>) => boolean>();
  const setTmuxHistory = vi.fn<(names: string[], history: number, fallback: number) => Promise<void>>();
  /** What the owner's end of a session came to: `ended` unless a test says otherwise. */
  const endPane = vi.fn<(socket: string, name: string, only: number | null) => Promise<string | undefined> | undefined>();
  let restoreEffects = () => {};
  const quote = (text: string) => "'" + text.replace(/'/g, "'\\''") + "'";
  /**
   * The fake owner answers each tmux effect through the seams these tests control: the functions above, and the tmux
   * command a setenv, set-option or kill-session once was.
   */
  const owner = (socket: string) =>
    fakeTmuxEffects((effect) => {
      const native = nativeOffice();
      if (effect === 'available') return { done: native.officeTmuxAvailable() };
      if (typeof effect !== 'object') return undefined;
      const command = terminalCommand(effect);
      if (command && 'input' in effect)
        return (terminalInput(socket, effect.input.name, effect.input.pid, command)?.outcome() ?? Promise.resolve('applied'))
          .then((effected) => ({ effected }));
      if ('launch' in effect) {
        const { name, program, ...launch } = effect.launch;
        return startPane(socket, name, { ...launch, program: program as string }).outcome().then((effected) => ({ effected }));
      }
      if ('create' in effect)
        return { done: createTmux(effect.create.name, effect.create.historyLimit, DEFAULT_TMUX_HISTORY_LIMIT, effect.create.environment) };
      if ('setHistory' in effect)
        return setTmuxHistory(effect.setHistory.names, effect.setHistory.limit, DEFAULT_TMUX_HISTORY_LIMIT).then(() => ({ done: true }));
      if ('panePid' in effect) return Promise.resolve(panePid(socket, effect.panePid.name)).then((pid) => ({ pid: pid ?? null }));
      if ('paneDead' in effect) return { done: paneDead(socket, effect.paneDead.name) === true };
      if ('exists' in effect) return { done: sessionExists(socket, effect.exists.name) === true };
      if ('setEnvironment' in effect) {
        const { name, key, value } = effect.setEnvironment;
        try {
          mockedExecSync(`tmux -L ${socket} setenv -t ${quote(name)} ${value === null ? `-u ${key}` : `${key} ${quote(value as string)}`}`);
          return { done: true };
        } catch {
          return { done: false };
        }
      }
      if ('kill' in effect) mockedExec(`tmux -L ${socket} kill-session -t "=${effect.kill.name}"`);
      if ('end' in effect)
        return Promise.resolve(endPane(socket, effect.end.name, effect.end.only)).then((ended) => ({ ended: ended ?? 'ended' }));
      if ('hideStatus' in effect) mockedExec(`tmux -L ${socket} set-option -t "${effect.hideStatus.name}" status off`);
      return undefined;
    }).transport;

  beforeEach(() => {
    vi.clearAllMocks();
    startPane.mockReset();
    endPane.mockReset();
    startPane.mockReturnValue({ outcome: async () => 'applied' });
    terminalInput.mockReset();
    createTmux.mockReset().mockReturnValue(true);
    setTmuxHistory.mockReset().mockResolvedValue(undefined);
    resolveCliBinDir.mockReset().mockImplementation(mode => mode === 'shell' ? null : '/usr/local/bin');
    restoreEffects = useTerminalOwner(() => fakeTerminalOwner({
      effects: owner('reverie'),
      resolveCliBinDir,
    }));
    // Default: which claude returns /usr/local/bin/claude
    mockedExecSync.mockImplementation((cmd: string) => {
      if (typeof cmd === 'string' && cmd.includes('which claude')) {
        return '/usr/local/bin/claude\n';
      }
      return '';
    });
    manager = new TmuxManager();
  });

  afterEach(async () => {
    restoreEffects();
    manager.destroy();
    const fs = await vi.importActual<typeof import('node:fs')>('node:fs');
    for (const owner of publications.splice(0)) {
      await owner.session.stop(false);
      if (!owner.store.statePublicationHeld) await owner.store.saveNowAsync();
      fs.rmSync(owner.root, { recursive: true, force: true });
    }
  });

  it('rejects an in-flight registered liveness read when the same pane PID gets a new row', async () => {
    let report!: (value: { state: 'live'; pid: number }) => void;
    const mux = new TmuxManager({
      ...fakeTerminalOwner(),
      registeredLiveness: () => new Promise(resolve => { report = resolve; }),
    });
    try {
      const original: MuxSession = {
        sessionId: 'same-pid',
        muxName: 'reverie-abcdef',
        pid: 71,
        workingDir: '/synthetic',
        createdAt: 1,
        mode: 'shell',
        attached: false,
      };
      mux.registerSession(original);
      const observe = mux.captureRegisteredPaneRead!(original)!;
      const pending = observe();
      mux.registerSession({ ...original });
      report({ state: 'live', pid: original.pid });
      await expect(pending).resolves.toEqual({ state: 'unreadable' });
    } finally {
      mux.destroy();
    }
  });

  it('publishes a local hook receipt only while the application still admits it', async () => {
    const observe = vi.fn().mockResolvedValue({ localHookObservation: 12 });
    const commit = vi.fn().mockReturnValue({ done: true });
    const terminal = fakeTerminalOwner({
      effects: {
        maxPart: 8192,
        run: observe,
        runSync: commit,
      },
    });
    const flush = vi.spyOn(terminal.publication, 'flush').mockResolvedValue();
    const mux = new TmuxManager(terminal);
    try {
      const pane: MuxSession = {
        sessionId: 'local-hooks',
        muxName: 'reverie-abcdef',
        pid: 71,
        workingDir: '/synthetic',
        createdAt: 1,
        mode: 'claude',
        attached: false,
      };
      mux.registerSession(pane);
      const registration = terminal.registry.registration(pane.sessionId, pane);
      let admitted = true;
      const previous = mux.publishLocalProviderHooks(pane, 'old-provider', () => admitted);
      admitted = false;
      await previous;
      expect(observe).toHaveBeenCalledWith({
        observeLocalHooks: { registration, generation: 'old-provider' },
      });
      expect(commit).not.toHaveBeenCalled();

      await mux.publishLocalProviderHooks(pane, 'new-provider', () => true);
      expect(commit).toHaveBeenCalledExactlyOnceWith({
        publishLocalHooks: { registration, ticket: 12 },
      });
      expect(flush).toHaveBeenCalledOnce();
    } finally {
      mux.destroy();
    }
  });

  /** A fresh private real store per original Session. Reused DATA session IDs
   * in unrelated cases must not inherit another case's deliberately held row. */
  async function sessionOwner(config: ConstructorParameters<typeof import('../src/session.js').Session>[0]) {
    const fs = await vi.importActual<typeof import('node:fs')>('node:fs');
    const { join } = await import('node:path');
    const { tmpdir } = await import('node:os');
    const { Session } = await import('../src/session.js');
    const { StateStore } = await import('../src/state-store.js');
    const root = fs.mkdtempSync(join(tmpdir(), 'mux-publication-'));
    const store = new StateStore(join(root, 'state.json'));
    const session = new Session({ ...config, publicationStore: store });
    const owner = { session, store, root };
    publications.push(owner);
    return owner;
  }

  /** Fresh real Session/Store owners for the existing synthetic command executor.
   * Neither this helper nor the fake executor supplies a durability receipt. */
  async function publicationOptions<T extends CreateSessionOptions | RespawnPaneOptions>(options: T): Promise<T> {
    if (options.workerAttachOnly || options.remote?.owned === false) return options;
    const { session: subject, store } = await sessionOwner({
      id: options.sessionId,
      owner: options.owner,
      mode: options.mode,
      workingDir: options.workingDir,
    });
    const socket = process.env.REVERIE_WORKER_SOCKET;
    const publication = store.stageProviderLaunch(subject, {
      transport: socket ? 'native-ordinary' : 'local-mux',
      brokerSocket: socket,
      current: () => true,
      snapshot: () => subject.toPersistedState(),
    });
    const onDispatch = options.onProviderDispatch;
    return {
      ...options,
      providerSubject: subject,
      providerLaunch: publication,
      onProviderDispatch: () => {
        publication.claim();
        onDispatch?.();
      },
    };
  }

  async function ownedCreate(instance: TmuxManager, options: CreateSessionOptions) {
    return instance.createSession(await publicationOptions(options));
  }
  async function ownedRespawn(instance: TmuxManager, options: RespawnPaneOptions) {
    return instance.respawnPane(await publicationOptions(options));
  }

  it.each(['create', 'respawn'] as const)('withholds a stale %s while the viewer observation is pending', async action => {
    const options: CreateSessionOptions = {
      sessionId: '73300000-0000-4000-8000-000000000001', workingDir: '/synthetic/workspace', mode: 'shell',
    };
    const original = {
      ...options, mode: 'shell' as const, muxName: 'reverie-73300000', pid: 12345, createdAt: 1, attached: false,
    };
    if (action === 'respawn') manager.registerSession(original);
    const replacement = { ...original, pid: 4242 };
    const created = vi.fn();
    manager.on('sessionCreated', created);
    panePid.mockResolvedValueOnce(replacement.pid);
    const observer = vi.spyOn(
      manager as unknown as { captureDockerViewerPane(): Promise<void> }, 'captureDockerViewerPane'
    ).mockImplementationOnce(async () => {
      await Promise.resolve();
      manager.registerSession(replacement);
    });
    try {
      if (action === 'create') {
        await expect(ownedCreate(manager, options)).rejects.toThrow(/changed/i);
      } else {
        await expect(ownedRespawn(manager, options)).resolves.toBeNull();
      }
      expect(observer).toHaveBeenCalledOnce();
      expect(manager.getSession(options.sessionId)).toBe(replacement);
      expect(startPane).toHaveBeenCalledOnce();
      expect(created).not.toHaveBeenCalled();
    } finally {
      observer.mockRestore();
    }
  });

  it.each(['create', 'respawn'] as const)('binds the one-use %s receipt to the exact pane program', async (action) => {
    const options: CreateSessionOptions = await publicationOptions({
      sessionId: '70000000-0000-4000-8000-000000000001',
      workingDir: '/synthetic/workspace',
      mode: 'shell',
    });
    const publication = options.providerLaunch!;
    const prepare = vi.spyOn(publication, 'prepare');
    panePid.mockResolvedValueOnce(4242);
    if (action === 'create') {
      await manager.createSession(options);
    } else {
      manager.registerSession({
        sessionId: options.sessionId,
        muxName: 'reverie-70000000',
        pid: 12345,
        createdAt: 1,
        workingDir: options.workingDir,
        mode: 'shell',
        attached: false,
      });
      expect(await manager.respawnPane(options)).toBe(4242);
    }
    expect(prepare).toHaveBeenCalledOnce();
    expect(startPane).toHaveBeenCalledOnce();
    const execution = prepare.mock.calls[0][1];
    expect(execution.command).toBe(startPane.mock.calls[0][2].program);
    expect(execution.command).toMatch(/^cd '\/synthetic\/workspace' && /);
    expect(() => publication.takeMuxDispatch(options.providerSubject, {
      ...execution,
      command: `${execution.command} # different program`,
    })).toThrow('Original provider execution changed');
    expect(() => publication.takeMuxDispatch(options.providerSubject, execution)).toThrow('already issued');
  });


  it('keeps actual corrupt owned state unknown instead of treating the read as a missing file', async () => {
    const options: CreateSessionOptions = await publicationOptions({
      sessionId: '70000000-0000-4000-8000-000000000001',
      workingDir: '/synthetic',
      mode: 'shell',
    });
    const original = publications.at(-1)!;
    const actual = await vi.importActual<typeof import('node:fs')>('node:fs');
    const { join } = await import('node:path');
    const { StateStore } = await import('../src/state-store.js');
    const { Session } = await import('../src/session.js');
    const file = join(original.root, 'state.json');
    actual.writeFileSync(file, 'corrupt-original-state', { mode: 0o600 });
    const loadedStore = new StateStore(file);
    const loaded = new Session({
      id: options.sessionId,
      workingDir: options.workingDir,
      mode: options.mode,
      useMux: false,
      publicationStore: loadedStore,
    });
    try {
      expect(loaded.providerDispatchHeld).toBe(true);
      const publication = loadedStore.stageProviderLaunch(loaded, {
        transport: 'local-mux',
        current: () => true,
        snapshot: () => loaded.toPersistedState(),
      });
      await expect(
        publication.prepare(loaded, {
          kind: 'mux',
          sessionId: loaded.id,
          owner: null,
          mode: loaded.mode,
          command: 'fixture-with-no-physical-dispatch',
          cwd: loaded.workingDir,
          environment: {},
        })
      ).rejects.toThrow('Original provider launch');
      expect(actual.readFileSync(file, 'utf8')).toBe('corrupt-original-state');
      expect(mockedExec.mock.calls).toHaveLength(0);
    } finally {
      await loaded.stop(false);
    }
  });

  it('reads real retained launch bytes as a denial without recreating their private owner', async () => {
    const options: CreateSessionOptions = await publicationOptions({
      sessionId: '70000000-0000-4000-8000-000000000002',
      workingDir: '/synthetic',
      mode: 'shell',
    });
    const original = publications.at(-1)!;
    const actual = await vi.importActual<typeof import('node:fs')>('node:fs');
    const { join } = await import('node:path');
    const { StateStore } = await import('../src/state-store.js');
    const { Session } = await import('../src/session.js');
    await options.providerLaunch!.prepare(options.providerSubject, {
      kind: 'mux',
      sessionId: options.sessionId,
      owner: null,
      mode: options.mode,
      command: 'fixture-with-no-physical-dispatch',
      cwd: options.workingDir,
      environment: {},
    });
    const file = join(original.root, 'state.json'),
      bytes = actual.readFileSync(file, 'utf8');
    expect(JSON.parse(bytes).__providerLaunchIntentsV1.rows[options.sessionId]).toMatchObject({
      sessionId: options.sessionId,
      phase: 'dispatch-intent',
      transport: 'local-mux',
    });
    const loadedStore = new StateStore(file);
    const loaded = new Session({
      id: options.sessionId,
      workingDir: options.workingDir,
      mode: options.mode,
      useMux: false,
      publicationStore: loadedStore,
    });
    try {
      expect(loadedStore.providerLaunchHeldFor(loaded)).toBe(true);
      expect(loaded.providerDispatchHeld).toBe(true);
      expect(loaded.canAcceptChatInput()).toBe(false);
      expect(actual.readFileSync(file, 'utf8')).toBe(bytes);
      expect(mockedExec.mock.calls).toHaveLength(0);
    } finally {
      await loaded.stop(false);
    }
  });

  it('refuses a failed private hook environment write without logging its value', async () => {
    const token = 'synthetic-private-generation';
    const warn = vi.spyOn(console, 'warn').mockImplementation(() => {});
    mockedExecSync.mockImplementation((command: string) => {
      if (command.includes(' REVERIE_HOOK_GENERATION ')) throw new Error('setenv failed: ' + token);
      return '';
    });
    try {
      await expect(ownedCreate(manager, {
        sessionId: '70000000-0000-4000-8000-000000000003',
        workingDir: '/synthetic',
        mode: 'shell',
        envOverrides: { REVERIE_HOOK_GENERATION: token },
      })).rejects
        .toThrow('Hook generation environment could not be installed');
      expect(JSON.stringify(warn.mock.calls)).not.toContain(token);
      expect(startPane).not.toHaveBeenCalled();
    } finally {warn.mockRestore();}
  });

  describe('backend', () => {
    it('should report tmux as backend', () => {
      expect(manager.backend).toBe('tmux');
    });
  });

  describe('statusline user-command env', () => {
    function setUserStatusLine(command?: string) {
      const effects = new TmuxEffects(owner(manager.muxSocket));
      const fixture = manager as unknown as {
        _configureStatusLineUserCommand(name: string, command: string | undefined, effects: TmuxEffects): void;
      };
      fixture._configureStatusLineUserCommand('reverie-abc', command, effects);
    }
    // A tmux setenv survives respawn-pane, so the absence of a user statusline
    // must UNSET the variable rather than leave a stale one for the exporter
    // to wrap.
    it('unsets REVERIE_USER_STATUSLINE_CMD when the user has no statusline', () => {
      mockedExecSync.mockClear();
      setUserStatusLine();
      const cmds = mockedExecSync.mock.calls.map((c) => String(c[0]));
      expect(cmds.some((c) => c.includes("setenv -t 'reverie-abc' -u REVERIE_USER_STATUSLINE_CMD"))).toBe(true);
    });

    it('sets REVERIE_USER_STATUSLINE_CMD, shell-escaped, when the user has one', () => {
      mockedExecSync.mockClear();
      setUserStatusLine(`printf '%s' "$1" | jq -r .model`);
      const cmds = mockedExecSync.mock.calls.map((c) => String(c[0]));
      const setCmd = cmds.find((c) => c.includes('REVERIE_USER_STATUSLINE_CMD'));
      expect(setCmd).toBeDefined();
      expect(setCmd).not.toContain(' -u ');
      expect(setCmd).toContain("setenv -t 'reverie-abc' REVERIE_USER_STATUSLINE_CMD ");
    });
  });

  describe('Codex command builder', () => {
    it('controls decorative TUI animation through Codex config', () => {
      expect(buildCodexCommand({ animations: false })).toBe('codex --config check_for_update_on_startup=false --config tui.animations=false');
      expect(buildCodexCommand({ animations: true })).toBe('codex --config check_for_update_on_startup=false --config tui.animations=true');
      expect(buildCodexCommand()).toBe('codex --config check_for_update_on_startup=false');
    });
  });

  describe('getAttachCommand', () => {
    it('should return tmux', () => {
      expect(manager.getAttachCommand()).toBe('tmux');
    });
  });

  describe('getAttachArgs', () => {
    it('should attach every session through the dedicated Reverie socket', () => {
      const args = manager.getAttachArgs('reverie-00000030');
      expect(args).toEqual(['-L', 'reverie', 'attach-session', '-t', 'reverie-00000030']);
    });

    it('refuses every key shape but text + Enter for a gated write, before any transport', async () => {
      manager.registerSession({ sessionId: 'gated', muxName: 'reverie-00000031', pid: 12345, createdAt: Date.now(), workingDir: '/tmp', mode: 'codex', attached: false });
      const gated = (input: string, options = {}) => withWriteGate(() => true, () => manager.sendInput('gated', input, options));
      expect((await gated('\r')).result).toBe(false); // a bare Enter
      expect((await gated('wake')).result).toBe(false); // text without Enter
      expect(await manager.sendInput('gated', 'wake\r', { opencode: true, stillIdle: () => true })).toBe(false); // OpenCode has no idle check
      expect(await manager.sendInput('gated', 'wake', { stillIdle: () => true })).toBe(false);
      // OpenCode's own typer follows a write gate key by key (typeIntoOpencode), so a gated OpenCode text + Enter goes on.
      expect((await gated('wake\r', { opencode: true })).result).toBe(true);
      expect((await gated('\r', { opencode: true })).result).toBe(true); // OpenCode's bare Enter (a verifier's) follows the gate too
      expect(await manager.sendInput('gated', '\r', { opencode: true, stillIdle: () => true })).toBe(false);
      // Text + Enter goes on to the (test-mode) transport; an ungated write is not affected.
      expect((await gated('wake\r')).result).toBe(true);
      expect(await manager.sendInput('gated', '\r')).toBe(true);
    });

    it('should attach registered sessions on the same dedicated socket (no per-session socket)', () => {
      manager.registerSession({
        sessionId: 'some-session',
        muxName: 'reverie-00000030',
        pid: 12345,
        createdAt: Date.now(),
        workingDir: '/tmp',
        mode: 'claude',
        attached: false,
      });

      const args = manager.getAttachArgs('reverie-00000030');
      expect(args).toEqual(['-L', 'reverie', 'attach-session', '-t', 'reverie-00000030']);
    });
  });

  describe('environment exports', () => {
    const callBuildEnvExports = (mode: string) => muxStartupProgram('exec shell', undefined, captureLocalMuxStartup({
      mode, sessionId: 'session-1', muxName: 'reverie-00000030', cliDir: null,
    })).split(' && ');

    it('uses the built-in UTF-8 locale for newly launched panes', () => {
      for (const mode of ['claude', 'codex', 'opencode', 'shell']) {
        const exports = callBuildEnvExports(mode);
        expect(exports).toContain('export LANG=C.UTF-8');
        expect(exports).toContain('export LC_ALL=C.UTF-8');
      }
    });

    it('keeps COLORTERM unset for OpenCode sessions', () => {
      expect(callBuildEnvExports('opencode')).toContain('unset COLORTERM');
    });

    // Claude renders its themed backgrounds as RGB. Without this the pane inherits
    // tmux's TERM=screen, supports-color reads 16 colors, and every dark background
    // quantizes to ESC[40m — the terminal's own black — so the block goes invisible.
    it('exports truecolor for Claude sessions', () => {
      expect(callBuildEnvExports('claude')).toContain('export COLORTERM=truecolor');
    });

    it('exports the server-stamped REVERIE_API_URL verbatim', () => {
      const original = process.env.REVERIE_API_URL;
      process.env.REVERIE_API_URL = 'https://127.0.0.1:3199';
      try {
        expect(callBuildEnvExports('claude')).toContain('export REVERIE_API_URL=https://127.0.0.1:3199');
      } finally {
        if (original === undefined) delete process.env.REVERIE_API_URL;
        else process.env.REVERIE_API_URL = original;
      }
    });

    // A hardcoded fallback exported the wrong scheme on HTTPS installs; unset must
    // stay unset so in-session guards fail closed instead of curling a bad URL.
    it('exports no REVERIE_API_URL at all when the server has not stamped one', () => {
      const original = process.env.REVERIE_API_URL;
      delete process.env.REVERIE_API_URL;
      try {
        const exports = callBuildEnvExports('claude');
        expect(exports.some((line) => line.startsWith('export REVERIE_API_URL'))).toBe(false);
        expect(exports.join(' ')).not.toContain('localhost:3000');
      } finally {
        if (original === undefined) delete process.env.REVERIE_API_URL;
        else process.env.REVERIE_API_URL = original;
      }
    });
  });

  describe('resolveActivePaneTarget', () => {
    it('selects the active pane instead of assuming pane zero', () => {
      expect(resolveActivePaneTarget('%1:0\n%18:1\n')).toBe('%18');
    });
  });

  describe('isAvailable', () => {
    it.each([true, false])('reports the native tmux probe result %s', (available) => {
      const probe = vi.spyOn(nativeOffice(), 'officeTmuxAvailable').mockReturnValue(available);
      try {
        expect(TmuxManager.isTmuxAvailable()).toBe(available);
      } finally {
        probe.mockRestore();
      }
    });
  });

  describe('sendInput through the terminal owner', () => {
    beforeEach(() => {
      manager.registerSession({
        sessionId: 'test-id',
        muxName: 'reverie-1e571234',
        pid: 12345,
        createdAt: Date.now(),
        workingDir: '/tmp',
        mode: 'claude',
        attached: false,
      });
    });

    it('submits input for a registered session', async () => {
      expect(await manager.sendInput('test-id', '/clear\r')).toBe(true);
    });

    it('should return false for unknown session', async () => {
      expect(await manager.sendInput('nonexistent', 'hello\r')).toBe(false);
    });

    it('does not execute local tmux commands', async () => {
      mockedExecSync.mockClear();
      await manager.sendInput('test-id', 'hello\r');
      const sendKeyCalls = mockedExecSync.mock.calls.filter(
        ([cmd]) => typeof cmd === 'string' && cmd.includes('send-keys')
      );
      expect(sendKeyCalls).toHaveLength(0);
    });
  });

  describe('reconcileSessions through the terminal owner', () => {
    it('should return all registered sessions as alive', async () => {
      manager.registerSession({
        sessionId: 'alive-1',
        muxName: 'reverie-a11ce111',
        pid: 100,
        createdAt: Date.now(),
        workingDir: '/tmp',
        mode: 'claude',
        attached: false,
      });

      const result = await manager.reconcileSessions();
      expect(result.alive).toContain('alive-1');
      expect(result.dead).toHaveLength(0);
      expect(result.discovered).toHaveLength(0);
    });

    it('should never discover real tmux sessions', async () => {
      const result = await manager.reconcileSessions();
      expect(result.discovered).toHaveLength(0);
    });

    it('does not probe local tmux while reconciling', async () => {
      mockedExecSync.mockClear();
      await manager.reconcileSessions();
      const tmuxCalls = mockedExecSync.mock.calls.filter(
        ([cmd]) => typeof cmd === 'string' && (cmd.includes('has-session') || cmd.includes('list-sessions'))
      );
      expect(tmuxCalls).toHaveLength(0);
    });
  });

  describe('killSession through the terminal owner', () => {
    it('removes the registration after the owner ends the pane', async () => {
      manager.registerSession({
        sessionId: 'kill-test',
        muxName: 'reverie-5e1f1111',
        pid: 999,
        createdAt: Date.now(),
        workingDir: '/tmp',
        mode: 'claude',
        attached: false,
      });

      const result = await manager.killSession('kill-test');
      expect(result).toBe(true);
      expect(endPane).toHaveBeenCalledWith('reverie', 'reverie-5e1f1111', null);
      expect(manager.getSession('kill-test')).toBeUndefined();
    });

    it('should allow kill when session does NOT match REVERIE_MUX_NAME', async () => {
      const originalEnv = process.env.REVERIE_MUX_NAME;
      process.env.REVERIE_MUX_NAME = 'reverie-0ther1111';

      try {
        manager.registerSession({
          sessionId: 'other-kill-test',
          muxName: 'reverie-d1ff1111',
          pid: 888,
          createdAt: Date.now(),
          workingDir: '/tmp',
          mode: 'claude',
          attached: false,
        });

        // Mock the kill flow
        mockedExecSync.mockImplementation(() => '');

        const result = await manager.killSession('other-kill-test');
        expect(result).toBe(true);

        // Session should be removed
        expect(manager.getSession('other-kill-test')).toBeUndefined();
      } finally {
        if (originalEnv === undefined) {
          delete process.env.REVERIE_MUX_NAME;
        } else {
          process.env.REVERIE_MUX_NAME = originalEnv;
        }
      }
    });

    it('should allow kill when REVERIE_MUX_NAME is not set', async () => {
      const originalEnv = process.env.REVERIE_MUX_NAME;
      delete process.env.REVERIE_MUX_NAME;

      try {
        manager.registerSession({
          sessionId: 'no-env-test',
          muxName: 'reverie-aaa11111',
          pid: 777,
          createdAt: Date.now(),
          workingDir: '/tmp',
          mode: 'claude',
          attached: false,
        });

        mockedExecSync.mockImplementation(() => '');

        const result = await manager.killSession('no-env-test');
        expect(result).toBe(true);
      } finally {
        if (originalEnv === undefined) {
          delete process.env.REVERIE_MUX_NAME;
        } else {
          process.env.REVERIE_MUX_NAME = originalEnv;
        }
      }
    });
  });

  describe('metadata operations', () => {
    beforeEach(() => {
      manager.registerSession({
        sessionId: 'meta-test',
        muxName: 'reverie-ae1a1234',
        pid: 300,
        createdAt: Date.now(),
        workingDir: '/tmp',
        mode: 'claude',
        attached: false,
      });
    });

    it('should update session name', () => {
      const result = manager.updateSessionName('meta-test', 'My Session');
      expect(result).toBe(true);
      expect(manager.getSession('meta-test')?.name).toBe('My Session');
    });

    it('should return false for unknown session name update', () => {
      const result = manager.updateSessionName('nonexistent', 'Name');
      expect(result).toBe(false);
    });

    it('should set attached status', () => {
      manager.setAttached('meta-test', true);
      expect(manager.getSession('meta-test')?.attached).toBe(true);
      manager.setAttached('meta-test', false);
      expect(manager.getSession('meta-test')?.attached).toBe(false);
    });

    it('offers no writer for the retired respawn and Ralph row fields', () => {
      for (const writer of ['updateRespawnConfig', 'clearRespawnConfig', 'updateRalphEnabled']) {
        expect(writer in manager).toBe(false);
      }
    });
  });

  describe('getSessions', () => {
    it('should return all registered sessions', () => {
      manager.registerSession({
        sessionId: 's1',
        muxName: 'reverie-51111111',
        pid: 1,
        createdAt: Date.now(),
        workingDir: '/tmp',
        mode: 'claude',
        attached: false,
      });
      manager.registerSession({
        sessionId: 's2',
        muxName: 'reverie-52222222',
        pid: 2,
        createdAt: Date.now(),
        workingDir: '/tmp',
        mode: 'shell',
        attached: true,
      });

      const sessions = manager.getSessions();
      expect(sessions).toHaveLength(2);
      expect(sessions.map((s) => s.sessionId)).toContain('s1');
      expect(sessions.map((s) => s.sessionId)).toContain('s2');
    });
  });

  describe('tmux launch cwd hardening', () => {
    // The owner ends the processes (`Effect::End`); a guarded cleanup binds the end to the original pane process and
    // never asks for a kill by the reusable name.
    it.each(['ended', 'unverified', 'unconfirmed'] as const)('guarded cleanup the owner reports %s never kills a pane by reusable name', async ended => {
      const instance = new TmuxManager();
      instance.registerSession({sessionId: 'readback123', muxName: 'reverie-abcd5678', pid: 12345,
        createdAt: Date.now(), workingDir: '/synthetic', mode: 'claude', attached: true});
      const tracked = instance.getSession('readback123')!;
      endPane.mockResolvedValue(ended);
      const count = vi.mocked(exec).mock.calls.length;
      try {
        const stopped = instance.killSessionIfCurrent('readback123', tracked, () => true);
        if (ended === 'ended') {expect(await stopped).toBe(true); expect(instance.getSession('readback123')).toBeUndefined();}
        else {await expect(stopped).rejects.toThrow(/cleanup.*required/i); expect(instance.getSession('readback123')).toBe(tracked);}
        expect(endPane).toHaveBeenCalledWith(expect.any(String), 'reverie-abcd5678', 12345);
        expect(vi.mocked(exec).mock.calls.slice(count).filter(([command]) => /kill-session|ssh|docker/.test(String(command)))).toEqual([]);
      } finally {instance.destroy();}
    });

    it.each(['owner', 'record', 'pid'] as const)('refuses guarded cleanup changed %s while the owner ends the pane', async change => {
      const instance = new TmuxManager();
      const original: MuxSession = {sessionId: 'cleanup123', muxName: 'reverie-abcd5678', pid: 12345,
        createdAt: Date.now(), workingDir: '/synthetic', mode: 'claude', attached: true};
      instance.registerSession(original);
      const tracked = instance.getSession(original.sessionId)!;
      let entered!: () => void, release!: () => void;
      const waiting = new Promise<void>(resolve => {entered = resolve;});
      const held = new Promise<void>(resolve => {release = resolve;});
      endPane.mockImplementation(async () => {entered(); await held; return 'ended';});
      let allowed = true;
      try {
        const stopping = instance.killSessionIfCurrent(original.sessionId, tracked, () => allowed);
        await waiting;
        if (change === 'owner') allowed = false;
        else if (change === 'pid') tracked.pid++;
        else instance.registerSession({...tracked, pid: tracked.pid + 1});
        release();
        await expect(stopping).rejects.toThrow(/cleanup.*required/i);
        expect(instance.getSession(original.sessionId)).toBeDefined();
      } finally {release(); instance.destroy();}
    });

    it('refuses a captured session stop after the mux registration is replaced and restored', async () => {
      const instance = new TmuxManager();
      const original: MuxSession = {sessionId: 'stale-stop', muxName: 'reverie-abcd5678', pid: 12345,
        createdAt: Date.now(), workingDir: '/tmp', mode: 'claude', attached: true};
      try {
        instance.registerSession(original);
        const stop = instance.captureSessionEnd(original.sessionId, original);
        instance.registerSession({...original});
        instance.registerSession(original);
        expect(stop.current()).toBe(false);
        await expect(stop.end(() => true)).rejects.toThrow(/original mux record changed/i);
        expect(endPane).not.toHaveBeenCalled();
        expect(instance.getSession(original.sessionId)).toBe(original);
      } finally {instance.destroy();}
    });

    it.each(['registration', 'mode'])('refuses candidate cleanup after the original mux %s changes', async change => {
      const instance = new TmuxManager();
      const record: MuxSession = {sessionId: 'candidate-stop', muxName: 'reverie-abcd5678', pid: 12345,
        createdAt: Date.now(), workingDir: '/tmp', mode: 'claude', attached: true};
      instance.registerSession(record);
      const {session} = await sessionOwner({id: record.sessionId, mode: 'claude', workingDir: '/tmp',
        useMux: true, mux: instance, muxSession: record});
      try {
        const capture = session.captureCleanupStop(() => true);
        if (change === 'registration') {
          instance.registerSession({...record});
          instance.registerSession(record);
        } else {
          record.mode = 'shell';
        }
        expect(() => capture.require()).toThrow(/original provider generation or transport changed/i);
        await expect(async () => capture.stop()).rejects.toThrow(/original provider generation or transport changed/i);
        expect(endPane).not.toHaveBeenCalled();
        expect(instance.getSession(record.sessionId)).toBe(record);
        expect(session.status).not.toBe('stopped');
      } finally {instance.destroy();}
    });

    it('holds one native Session stop until the mux removal settles', async () => {
      const instance = new TmuxManager();
      const record: MuxSession = {sessionId: 'overlapping-stop', muxName: 'reverie-abcd5678', pid: 12345,
        createdAt: Date.now(), workingDir: '/tmp', mode: 'claude', attached: true};
      instance.registerSession(record);
      const {session} = await sessionOwner({id: record.sessionId, mode: 'claude', workingDir: '/tmp',
        useMux: true, mux: instance, muxSession: record});
      let release!: () => void;
      const pending = new Promise<void>(resolve => {release = resolve;});
      endPane.mockImplementation(async () => {await pending; return 'ended';});
      const stopping = session.stop();
      try {
        await expect(session.stop()).rejects.toThrow(/stop is already in progress/i);
        expect(endPane).toHaveBeenCalledExactlyOnceWith(expect.any(String), record.muxName, null);
        release();
        await stopping;
        expect(instance.getSession(record.sessionId)).toBeUndefined();
        await expect(session.stop(false)).resolves.toBeUndefined();
      } finally {
        release();
        await stopping.catch(() => undefined);
        instance.destroy();
      }
    });

    it.each(['unconfirmed', 'unverified'] as const)('preserves the original session and child links on an %s stop', async status => {
      const instance = new TmuxManager();
      const record: MuxSession = {sessionId: 'uncertain-stop', muxName: 'reverie-abcd5678', pid: 12345,
        createdAt: Date.now(), workingDir: '/tmp', mode: 'claude', attached: true};
      instance.registerSession(record);
      const { session } = await sessionOwner({id: record.sessionId, mode: 'claude', workingDir: '/tmp',
        useMux: true, mux: instance, muxSession: record});
      session.addChildAgentId('child');
      const killed = vi.fn();
      instance.on('sessionKilled', killed);
      endPane.mockResolvedValue(status);
      try {
        const stop = session.captureStop(true, () => true);
        await expect(stop()).rejects.toThrow(/Session stop required/);
        await expect(stop()).rejects.toThrow(/original session changed/);
        expect(endPane).toHaveBeenCalledOnce();
        expect(instance.getSession(record.sessionId)).toBe(record);
        expect(session.childAgentIds).toEqual(['child']);
        expect(killed).not.toHaveBeenCalled();
      } finally {instance.destroy();}
    });

    it('preserves the session when its mux registration changes before cleanup starts', async () => {
      const instance = new TmuxManager();
      const record: MuxSession = {sessionId: 'deferred-stop', muxName: 'reverie-abcd5678', pid: 12345,
        createdAt: Date.now(), workingDir: '/tmp', mode: 'claude', attached: true};
      instance.registerSession(record);
      const {session} = await sessionOwner({id: record.sessionId, mode: 'claude', workingDir: '/tmp',
        useMux: true, mux: instance, muxSession: record});
      try {
        const stop = session.captureStop(true, () => true);
        const replacement = {...record, pid: 12346};
        instance.registerSession(replacement);
        await expect(stop()).rejects.toThrow(/original mux record changed/i);
        expect(endPane).not.toHaveBeenCalled();
        expect(instance.getSession(record.sessionId)).toBe(replacement);
        expect(session.status).not.toBe('stopped');
      } finally {instance.destroy();}
    });

    it('detaches during Office shutdown without ending the original mux pane', async () => {
      const instance = new TmuxManager();
      const record: MuxSession = {sessionId: 'shutdown-stop', muxName: 'reverie-abcd5678', pid: 12345,
        createdAt: Date.now(), workingDir: '/tmp', mode: 'claude', attached: true};
      instance.registerSession(record);
      const {session} = await sessionOwner({id: record.sessionId, mode: 'claude', workingDir: '/tmp',
        useMux: true, mux: instance, muxSession: record});
      try {
        await session.stop(false);
        expect(instance.getSession(record.sessionId)).toBe(record);
        expect(endPane).not.toHaveBeenCalled();
      } finally {instance.destroy();}
    });

    it('withholds Enter if the original registration is replaced and restored during a write', async () => {
      const instance = new TmuxManager();
      const original: MuxSession = {
        sessionId: 'registration-replaced', muxName: 'reverie-abcd5678', pid: 12345,
        createdAt: Date.now(), workingDir: '/tmp', mode: 'claude', attached: true,
      };
      instance.registerSession(original);
      vi.spyOn(instance, 'capturePaneText').mockReturnValue(null);
      const commands: string[] = [];
      const send = terminalInput.mockImplementation((_socket, _target, _pid, command) => {
        commands.push(command.kind);
        if (command.kind === 'literal') {
          instance.registerSession({ ...original });
          instance.registerSession(original);
        }
        return { outcome: async () => 'applied' };
      });
      try {
        await expect(instance.sendInput(original.sessionId, 'one message\r'))
          .rejects.toMatchObject({ name: 'TerminalInputUnconfirmedError' });
        expect(instance.getSession(original.sessionId)).toBe(original);
        expect(commands).toEqual(['literal']);
      } finally {
        send.mockRestore();
        instance.destroy();
      }
    });

    it.each(['text', 'paste'] as const)('rechecks private admission after async %s staging and withholds remaining keys', async stage => {
      const instance = new TmuxManager();
      instance.registerSession({sessionId: 'admission123', muxName: 'reverie-abcd5678', pid: 12345,
        createdAt: Date.now(), workingDir: '/tmp', mode: stage === 'paste' ? 'codex' : 'claude', attached: true});
      let allowed = true;
      const commands: string[] = [];
      const send = terminalInput.mockImplementation((_socket, _muxName, _pid, command) => {
        commands.push(command.kind);
        if (command.kind === (stage === 'paste' ? 'stage' : 'literal')) allowed = false;
        return { outcome: async () => 'applied' };
      });
      vi.spyOn(instance, 'capturePaneText').mockReturnValue('');
      try {
        const sending = instance.sendInput('admission123', (stage === 'paste' ? 'x'.repeat(2000) : 'synthetic') + '\r', {admitted: () => allowed});
        if (stage === 'paste') expect(await sending).toBe(false);
        else await expect(sending).rejects.toMatchObject({name: 'TerminalInputUnconfirmedError'});
        expect(commands).toEqual(stage === 'paste' ? ['stage', 'discard'] : ['literal']);
      } finally {send.mockRestore(); instance.destroy();}
    });
    it.each(['held', 'epoch', 'owner'] as const)('ordinary Session input withholds later Enter when %s changes during physical text IO', async change => {
      const instance = new TmuxManager();

      const record = {owner: 'original', sessionId: 'ordinary-admission123', muxName: 'reverie-abcd5678', pid: 12345,
        createdAt: Date.now(), workingDir: '/tmp', mode: 'opencode' as const, attached: true};
      instance.registerSession(record);
      const { session } = await sessionOwner({
        id: record.sessionId,
        workingDir: '/tmp',
        mode: 'opencode',
        useMux: true,
        mux: instance,
        muxSession: record,
        owner: 'original',
      });
      const commands: string[] = [];
      let release: (() => void) | undefined;
      let reached!: () => void;
      const firstKey = new Promise<void>(resolve => {reached = resolve;});
      const send = terminalInput.mockImplementation((_socket, _muxName, _pid, command) => {
        commands.push(command.kind);
        return { outcome: () => new Promise<'applied'>(resolve => {
          if (command.kind === 'literal' && !release) {release = () => resolve('applied'); reached();}
          else resolve('applied');
        }) };
      });
      vi.spyOn(instance, 'capturePaneText').mockReturnValue('');
      try {
        const writing = session.writeViaMux('synthetic ordinary text\r', {admitted: () => true})
          .then(value => ({value,error:undefined}),error => ({value:undefined,error}));
        await firstKey;
        if (change === 'held') {
          vi.spyOn(instance, 'respawnPane').mockImplementation(async options => {await acknowledgeMuxFixture(options); return null;});
          await expect(session.restartCli()).rejects.toMatchObject({name: 'ProviderDispatchUnconfirmedError'});
        } else if (change === 'epoch') {session.setMode('shell'); session.setMode('opencode');}
        else session.owner = 'successor';
        release!(); expect((await writing).error).toMatchObject({name: 'TerminalInputUnconfirmedError'});
        expect(commands).toEqual(['literal']);
      } finally {release?.(); send.mockRestore(); await session.stop(false); instance.destroy();}
    });
    it.each(['epoch', 'owner', 'mux', 'mux-record', 'subject', 'held', 'caller', 'new-arm', 'unchanged'] as const)(
      'delayed verifier admission across %s while its real Escape IO awaits', async change => {
        const instance = new TmuxManager(), replacement = new TmuxManager();

        const record = {owner: 'original', sessionId: 'verifier-admission123', muxName: 'reverie-abcd5678', pid: 12345,
          createdAt: Date.now(), workingDir: '/tmp', mode: 'opencode' as const, attached: true};
        instance.registerSession(record);
        const { session } = await sessionOwner({
          id: record.sessionId,
          workingDir: '/tmp',
          mode: 'opencode',
          useMux: true,
          mux: instance,
          muxSession: record,
          owner: 'original',
        });
        const commands: string[] = [];
        let release: (() => void) | undefined, allowed = true;
        let frame = '┃ synthetic draft\n────────────────\nesc exit shell mode';
        const capture = vi.spyOn(instance, 'capturePaneText').mockImplementation(() => frame);
        const send = terminalInput.mockImplementation((_socket, _muxName, _pid, command) => {
          commands.push(command.kind);
          return { outcome: () => new Promise<'applied'>(resolve => {
            if (command.kind === 'escape' && !release) release = () => resolve('applied');
            else resolve('applied');
          }) };
        });
        const originalOutcome = vi.fn(), nextOutcome = vi.fn();
        useFakeSubmitTimers({toFake: ['setTimeout', 'clearTimeout', 'Date']});
        try {
          session.verifySubmitted('synthetic draft', originalOutcome, () => allowed);
          await vi.advanceTimersByTimeAsync(2_200);
          expect(release).toBeTypeOf('function');
          expect(commands).toEqual(['escape']);
          if (change === 'epoch') {session.setMode('shell'); session.setMode('opencode');}
          else if (change === 'owner') session.owner = 'successor';
          else if (change === 'mux') Object.assign(session, {_mux: replacement});
          else if (change === 'mux-record') instance.registerSession({...record, pid: record.pid + 1});
          else if (change === 'subject') Object.assign(session, {_muxSession: {...record, muxName: 'reverie-new12345'}});
          else if (change === 'held') {
            vi.spyOn(instance, 'respawnPane').mockImplementation(async options => {await acknowledgeMuxFixture(options); return null;});
            await expect(session.restartCli()).rejects.toMatchObject({name: 'ProviderDispatchUnconfirmedError'});
          } else if (change === 'caller') allowed = false;
          else if (change === 'new-arm') {frame = '┃ successor draft\n────────────────\nnormal'; session.verifySubmitted('successor draft', nextOutcome);}
          if (change !== 'new-arm') frame = '┃ synthetic draft\n────────────────\nnormal';
          release!(); await vi.advanceTimersByTimeAsync(500);
          if (change === 'unchanged') {
            expect(commands).toEqual(['escape', 'enter']);
            expect(originalOutcome).not.toHaveBeenCalled();
            frame = '┃ \n────────────────\nnormal';
            await vi.advanceTimersByTimeAsync(3_000);
            expect(originalOutcome).toHaveBeenCalledExactlyOnceWith('submitted');
          } else {
            expect(commands).toEqual(['escape']);
            expect(originalOutcome).toHaveBeenCalledExactlyOnceWith('unverified');
          }
          if (change === 'new-arm') {
            expect(session.terminalInputHeld).toBe(true);
            expect(nextOutcome).toHaveBeenCalledExactlyOnceWith('unverified');
            frame = '┃ \n────────────────\nnormal';
            await vi.advanceTimersByTimeAsync(2_000);
            expect(nextOutcome).toHaveBeenCalledExactlyOnceWith('unverified');
          }
          expect(capture).toHaveBeenCalled();
        } finally {release?.(); send.mockRestore(); await session.stop(false);
          instance.destroy(); replacement.destroy(); useRealSubmitTimers();}
      });
    it.each(['ordinary', 'verifier'] as const)('refuses a manager successor before the original %s dispatch', async path => {
      const instance = new TmuxManager();
      const {Session} = await import('../src/session.js');
      const {exec: currentExec} = await import('node:child_process');
      const record = {sessionId: 'pre-dispatch-subject', muxName: 'reverie-abcd5678', pid: 12345,
        createdAt: Date.now(), workingDir: '/tmp', mode: 'opencode' as const, attached: true};
      instance.registerSession(record);
      const session = new Session({id: record.sessionId, workingDir: '/tmp', useMux: true, mux: instance, muxSession: record});
      const original = session.captureInputAdmission(); const outcome = vi.fn();
      const previous = vi.mocked(currentExec).getMockImplementation(); vi.mocked(currentExec).mockClear();
      const send = terminalInput.mockReturnValue({ outcome: async () => 'applied' });
      vi.spyOn(instance, 'capturePaneText').mockReturnValue('┃ original draft\n────────────────\nesc exit shell mode');
      useFakeSubmitTimers({toFake: ['setTimeout', 'clearTimeout', 'Date']});
      try {
        if (path === 'verifier') session.verifySubmitted('original draft', outcome);
        instance.registerSession({...record, pid: 23456});
        expect(original()).toBe(false);
        if (path === 'ordinary') expect(await session.writeViaMux('original draft\r')).toBe(false);
        else {await vi.advanceTimersByTimeAsync(3_000); expect(outcome).toHaveBeenCalledExactlyOnceWith('unverified');}
        expect(vi.mocked(currentExec)).not.toHaveBeenCalled(); expect(send).not.toHaveBeenCalled(); expect(session.terminalInputHeld).toBe(false);
      } finally {send.mockRestore(); vi.mocked(currentExec).mockImplementation(previous!); await session.stop(false); instance.destroy(); useRealSubmitTimers();}
    });
    it('preserves the input subject across viewer changes but retires it on pane withdrawal', async () => {
      const instance = new TmuxManager();
      const {Session} = await import('../src/session.js');
      const record = {sessionId: 'retained-input-row', muxName: 'reverie-abcd5678', pid: 12345,
        createdAt: Date.now(), workingDir: '/tmp', mode: 'claude' as const, attached: true};
      instance.registerSession(record);
      const session = new Session({id: record.sessionId, workingDir: '/tmp', useMux: true, mux: instance, muxSession: record});
      const adapter = session as unknown as { ptyProcess: object | null; _muxSession: typeof record | null };
      try {
        const original = session.captureInputAdmission();
        expect(original()).toBe(true);
        adapter.ptyProcess = { pid: 42 };
        adapter.ptyProcess = null;
        expect(original()).toBe(true);
        adapter._muxSession = null;
        adapter._muxSession = record;
        expect(original()).toBe(false);
        expect(session.captureInputAdmission()()).toBe(true);
      } finally {await session.stop(false); instance.destroy();}
    });
    it('retires a queued stop after the original row is withdrawn and restored', async () => {
      const instance = new TmuxManager();
      const {Session} = await import('../src/session.js');
      const record = {sessionId: 'reinstalled-stop-row', muxName: 'reverie-abcd5678', pid: 12345,
        createdAt: Date.now(), workingDir: '/tmp', mode: 'claude' as const, attached: true};
      instance.registerSession(record);
      const session = new Session({id: record.sessionId, workingDir: '/tmp', useMux: true, mux: instance, muxSession: record});
      const adapter = session as unknown as { _muxSession: typeof record | null };
      try {
        const stop = session.captureStop(false, () => true);
        adapter._muxSession = null;
        adapter._muxSession = record;
        await expect(stop()).rejects.toThrow(/original session changed/);
        expect(adapter._muxSession).toBe(record);
      } finally {await session.stop(false); instance.destroy();}
    });
    it('revokes a queued Session write when the same row is registered again', async () => {
      const instance = new TmuxManager();
      const {Session} = await import('../src/session.js');
      const record = {sessionId: 'republished-input-row', muxName: 'reverie-abcd5678', pid: 12345,
        createdAt: Date.now(), workingDir: '/tmp', mode: 'claude' as const, attached: true};
      instance.registerSession(record);
      const session = new Session({id: record.sessionId, workingDir: '/tmp', useMux: true, mux: instance, muxSession: record});
      const send = terminalInput.mockReturnValue({ outcome: async () => 'applied' });
      try {
        const original = session.captureInputAdmission();
        expect(original()).toBe(true);
        instance.registerSession(record);
        expect(instance.getSession(record.sessionId)).toBe(record);
        expect(await session.writeViaMux('queued draft\r', {admitted: original})).toBe(false);
        expect(send).not.toHaveBeenCalled();
        expect(session.captureInputAdmission()()).toBe(true);
        expect(original()).toBe(false);
      } finally {send.mockRestore(); await session.stop(false); instance.destroy();}
    });
    it.each(['missing-subject', 'record-owner'] as const)('refuses a pre-dispatch %s mismatch without adopting its manager authority', async change => {
      const instance = new TmuxManager();
      const {Session} = await import('../src/session.js'); const {exec: currentExec} = await import('node:child_process');
      const record = {owner: 'original', sessionId: 'original-input-owner', muxName: 'reverie-abcd5678', pid: 12345,
        createdAt: Date.now(), workingDir: '/tmp', mode: 'claude' as const, attached: true};
      if (change === 'record-owner') instance.registerSession(record);
      const session = new Session({id: record.sessionId, owner: 'original', workingDir: '/tmp', useMux: true, mux: instance,
        ...(change === 'record-owner' ? {muxSession: record} : {})});
      const raw = vi.fn(); Object.assign(session, {ptyProcess: {pid: 999_999_972, write: raw, kill: vi.fn()}});
      const admission = session.captureInputAdmission(); expect(admission()).toBe(true);
      vi.mocked(currentExec).mockClear();
      const send = terminalInput.mockReturnValue({ outcome: async () => 'applied' });
      try {
        if (change === 'record-owner') record.owner = 'successor'; else instance.registerSession(record);
        expect(admission()).toBe(false); expect(session.captureInputAdmission()()).toBe(false);
        expect(await session.writeViaMux('original input\r')).toBe(false);
        expect(session.write('original input', {admitted: admission})).toBe(false);
        expect(session.write('original input')).toBe(false);
        expect(raw).not.toHaveBeenCalled(); expect(vi.mocked(currentExec)).not.toHaveBeenCalled(); expect(send).not.toHaveBeenCalled();
        expect(session.terminalInputHeld).toBe(false);
      } finally {send.mockRestore(); await session.stop(false); instance.destroy();}
    });
    it.each(['text', 'enter', 'enter-refused', 'authority', 'persistence'] as const)('actual HTTP input never falls back or replays after %s uncertainty', async failure => {
      const instance = new TmuxManager();
      const {Session} = await import('../src/session.js');
      const {default: Fastify} = await import('fastify');
      const {default: cookie} = await import('@fastify/cookie');
      const {registerSessionRoutes} = await import('../src/web/routes/session-routes.js');
      const {installResponseEnvelope} = await import('../src/web/response-envelope.js');
      const {installRouteErrorHandler} = await import('../src/web/route-error-handler.js');
      const {createMockRouteContext} = await import('./mocks/index.js');
      const {trustedFixtureOwner} = await import('./helpers/trusted-owner-fixture.js');
      const record = {sessionId: 'http-admission123', muxName: 'reverie-abcd5678', pid: 12345,
        createdAt: Date.now(), workingDir: '/tmp', mode: 'claude' as const, attached: true};
      instance.registerSession(record);
      const session = new Session({id: record.sessionId, workingDir: '/tmp', useMux: true, mux: instance, muxSession: record});
      const rawWrites: string[] = [];
      Object.assign(session, {ptyProcess: {pid: 999_999_980, write: (data: string) => rawWrites.push(data), kill: vi.fn()}, _pid: 999_999_980});
      const commands: string[] = [];
      const send = terminalInput.mockImplementation((_socket, _muxName, pid, command) => {
        expect(pid).toBe(record.pid);
        commands.push(command.kind);
        const text = command.kind === 'literal';
        if (text && failure === 'authority') {session.setMode('shell'); session.setMode('claude');}
        const failed = (text && (failure === 'text' || failure === 'persistence')) || (command.kind === 'enter' && failure === 'enter');
        if (failure === 'enter-refused' && command.kind === 'enter') {
          return { outcome: async () => 'refused' };
        }
        return { outcome: async () => failed ? 'unconfirmed' : 'applied' };
      });
      vi.spyOn(instance, 'capturePaneText').mockReturnValue('❯ synthetic line\n────────────────');
      const ctx = createMockRouteContext(); ctx.sessions.clear(); ctx.sessions.set(session.id, session as never);
      Object.assign(ctx, {mux: instance});
      if (failure === 'persistence') ctx.persistSessionStateNow.mockImplementation(() => {throw new Error('synthetic state write failed');});
      const app = Fastify(); await app.register(cookie);
      registerSessionRoutes(app, ctx as never, {verifiedOwner: trustedFixtureOwner});
      installResponseEnvelope(app, ''); installRouteErrorHandler(app); await app.ready();
      const request = () => app.inject({method: 'POST', url: `/api/sessions/${session.id}/input`,
        payload: {input: 'synthetic line\r', clientId: 'synthetic-client', seq: 1}});
      try {
        const first = await request(); expect(first.statusCode, first.body).toBe(422);
        expect(first.json().error).toContain('unconfirmed');
        expect(first.json().recoveryRequired).toBe(true);
        if (failure === 'persistence') expect(first.json().sessionPersistence).toBe('unconfirmed');
        expect(rawWrites).toEqual([]);
        expect(commands).toEqual(failure.startsWith('enter') ? ['literal', 'enter'] : ['literal']);
        expect(session.terminalInputHeld).toBe(true); expect(session.providerDispatchHeld).toBe(false);
        expect(session.toState().terminalInputHeld).toBe(true);
        expect(ctx.persistSessionStateNow).toHaveBeenCalledWith(session);
        const effects = commands.length;
        const duplicate = await request(); expect(duplicate.statusCode).toBe(409);
        expect(duplicate.json().error).toContain('Do not replay'); expect(commands).toHaveLength(effects);
        expect(rawWrites).toEqual([]); expect(ctx.broadcast.mock.calls.some(([event]) => event === 'session:error')).toBe(true);
        const fresh = await app.inject({method: 'POST', url: `/api/sessions/${session.id}/input`,
          payload: {input: 'different input', clientId: 'fresh-client', seq: 1}});
        expect(fresh.statusCode).toBe(409); expect(commands).toHaveLength(effects); expect(rawWrites).toEqual([]);
        ctx.broadcast.mockClear();
        const run = await app.inject({method: 'POST', url: `/api/sessions/${session.id}/run`, payload: {prompt: 'do not run'}});
        expect(run.statusCode).toBe(409); expect(ctx.broadcast.mock.calls.some(([event]) => event === 'session:running')).toBe(false);

        const successor = new Session({id: session.id, workingDir: '/tmp', useMux: false});
        const successorWrite = vi.fn(); Object.assign(successor, {ptyProcess: {pid: 999_999_977, write: successorWrite, kill: vi.fn()}});
        ctx.sessions.set(session.id, successor as never);
        try {
          const replaced = await app.inject({method: 'POST', url: `/api/sessions/${session.id}/input`,
            payload: {input: 'different input', clientId: 'successor-client', seq: 1}});
          expect(replaced.statusCode).toBe(422); expect(replaced.json().error).toContain('unconfirmed');
          expect(successorWrite).not.toHaveBeenCalled(); expect(commands).toHaveLength(effects);
        } finally {await successor.stop(false);}

      } finally {await app.close(); send.mockRestore(); await session.stop(false); instance.destroy();}
    });
    it('private admission never bypasses existing menu-key writeGate restrictions', async () => {
      const instance = new TmuxManager();
      instance.registerSession({sessionId: 'admission123', muxName: 'reverie-abcd5678', pid: 12345,
        createdAt: Date.now(), workingDir: '/tmp', mode: 'claude', attached: true});
      const {withWriteGate: originalGate} = await import('../src/submit-settle.js');
      const {exec: currentExec} = await import('node:child_process');
      vi.mocked(currentExec).mockClear();
      const send = terminalInput.mockReturnValue({ outcome: async () => 'applied' });
      try {
        expect((await originalGate(() => true, () => instance.sendInput('admission123', '1', {admitted: () => true}))).result).toBe(false);
        expect(vi.mocked(currentExec).mock.calls).toHaveLength(0);
        expect(send).not.toHaveBeenCalled();
      } finally {send.mockRestore(); instance.destroy();}
    });

    beforeEach(() => {
      panePid.mockResolvedValue(4242);
      paneDead.mockReturnValue(false);
      sessionExists.mockReturnValue(true);
    });

    afterEach(() => {
      panePid.mockReset();
      paneDead.mockReset();
      sessionExists.mockReset();
    });

    async function launchFixture() {
      const fs = await vi.importActual<typeof import('node:fs')>('node:fs');
      const child = await vi.importActual<typeof import('node:child_process')>('node:child_process');
      const bash = child.execFileSync('/bin/sh', ['-c', 'command -v bash'], { encoding: 'utf8', env: { PATH: process.env.PATH } }).trim();
      const path = await import('node:path');
      const os = await import('node:os');
      const root = fs.mkdtempSync(path.join(fs.realpathSync(os.tmpdir()), 'tmux-launch-'));
      const tools = path.join(root, 'tools');
      fs.mkdirSync(tools);
      const envProgram = child.execFileSync('/bin/sh', ['-c', 'command -v env'], {encoding:'utf8',env:{PATH:process.env.PATH}}).trim();
      fs.symlinkSync(envProgram,path.join(tools,'env'));
      const script = (file: string, body: string) => {
        fs.writeFileSync(file, `#!${process.execPath}\n${body}\n`, { mode: 0o700 });
      };
      return { fs, child, bash, path, root, tools, script, close: () => fs.rmSync(root, { recursive: true, force: true }) };
    }

    it.each([
      ['dedicated', 'changed', true], ['dedicated', 'removed', false], ['broker', 'changed', false], ['broker', 'removed', false],
    ] as const)('viewer repair preserves original %s routing when global configuration is %s (normal launch %s)', async (kind, change, normalLaunch) => {
      const f = await launchFixture();
      vi.stubEnv('REVERIE_WORKER_SOCKET', '/run/synthetic-broker.sock');
      vi.stubEnv('REVERIE_WORKER_VIEWER_SOCKET', kind === 'dedicated' ? "/run/synthetic-viewer 'quoted'.sock" : '');
      const instance = new TmuxManager();
      const id = '12345678-1234-4123-8123-123456789abc';
      const result = f.path.join(f.root, 'viewer.json');
      const envProgram = f.child.execFileSync('/bin/sh',['-c','command -v env'],{encoding:'utf8',env:{PATH:process.env.PATH}}).trim();
      expect(f.fs.realpathSync(f.path.join(f.tools,'env'))).toBe(f.fs.realpathSync(envProgram));
      f.script(f.path.join(f.tools, 'reverie-worker-exec'), `require('node:fs').writeFileSync(process.env.VIEWER_RESULT, JSON.stringify({socket:process.env.REVERIE_WORKER_SOCKET,args:process.argv.slice(2)}))`);
      try {
        if (normalLaunch) vi.spyOn(instance as unknown as {_resolveStatusLine():Promise<{state:undefined}>},'_resolveStatusLine')
          .mockImplementationOnce(async () => {
            vi.stubEnv('REVERIE_WORKER_VIEWER_SOCKET','/run/changed-during-launch.sock');
            return {state:undefined};
          });
        const record = await ownedCreate(instance, {sessionId:id,workingDir:f.root,mode:'shell',workerAttachOnly:!normalLaunch});
        const original = {...record};
        const serialized = JSON.stringify(record);
        expect(serialized).not.toContain('sock');
        expect(startPane.mock.lastCall![2].program.includes('--attach-only')).toBe(!normalLaunch);
        vi.stubEnv('REVERIE_WORKER_SOCKET', change === 'removed' ? '' : '/run/replacement-broker.sock');
        vi.stubEnv('REVERIE_WORKER_VIEWER_SOCKET', change === 'removed' ? '' : '/run/replacement-viewer.sock');
        mockedExec.mockClear(); mockedExecSync.mockClear(); startPane.mockClear();
        expect(await ownedRespawn(instance, {sessionId:id,workingDir:f.root,mode:'shell',workerAttachOnly:true,onlyIfDead:true})).toBe(4242);
        expect(startPane.mock.calls).toHaveLength(1);
        const launch = startPane.mock.lastCall![2];
        expect(launch.onlyIfDead).toBe(true);
        expect(launch.program).not.toContain('replacement-');
        f.child.execFileSync(f.bash, ['--noprofile','--norc','-c',launch.program], {
          env:{HOME:f.root,PATH:f.tools+':/bin',VIEWER_RESULT:result,REVERIE_WORKER_SOCKET:'/run/stale-tmux-server.sock'},
        });
        expect(JSON.parse(f.fs.readFileSync(result,'utf8'))).toMatchObject({
          socket:kind === 'dedicated' ? "/run/synthetic-viewer 'quoted'.sock" : '/run/synthetic-broker.sock',
          args:['--attach-only','--session-id',id,'--cwd',f.root,'--command',expect.any(String)],
        });
        expect(instance.getSession(id)).toBe(record); expect(record).toEqual(original);
        expect([...mockedExec.mock.calls,...mockedExecSync.mock.calls].some(([cmd]) => /kill-|stop-laptops|new-session/.test(String(cmd)))).toBe(false);
      } finally {instance.destroy();vi.unstubAllEnvs();f.close();}
    });

    it.each(['replaced-record','changed-owner','manual-record'] as const)('refuses %s without adopting an endpoint or issuing tmux effects', async change => {
      vi.stubEnv('REVERIE_WORKER_SOCKET','/run/original.sock');
      const instance = new TmuxManager(), id = '12345678-1234-4123-8123-123456789abc';
      try {
        const record = await ownedCreate(instance, {sessionId:id,workingDir:'/synthetic',mode:'shell',workerAttachOnly:true});
        if (change === 'manual-record') instance.registerSession({...JSON.parse(JSON.stringify(record))});
        else vi.spyOn(instance as never, '_resolveStatusLine').mockImplementationOnce(async () => {
          if (change === 'replaced-record') instance.registerSession({...record,pid:record.pid+1});
          else record.owner = 'successor';
          return {state:undefined};
        });
        mockedExec.mockClear(); mockedExecSync.mockClear(); startPane.mockClear();
        await expect(ownedRespawn(instance, {sessionId:id,workingDir:'/synthetic',mode:'shell',workerAttachOnly:true,onlyIfDead:true}))
          .rejects.toMatchObject({name:'WorkerViewerEndpointCustodyError'});
        expect(mockedExec.mock.calls).toHaveLength(0);
        expect(mockedExecSync.mock.calls.filter(([cmd]) => /setenv|new-session|kill-/.test(String(cmd)))).toHaveLength(0);
        expect(startPane).not.toHaveBeenCalled();
      } finally {instance.destroy();vi.unstubAllEnvs();}
    });

    it('does not make normal provider creation depend on invalid viewer-only configuration', async () => {
      vi.stubEnv('REVERIE_WORKER_SOCKET','/run/original.sock');
      vi.stubEnv('REVERIE_WORKER_VIEWER_SOCKET','invalid-relative-viewer.sock');
      const instance = new TmuxManager(), id = '12345678-1234-4123-8123-123456789abc';
      try {
        const record = await ownedCreate(instance, {sessionId:id,workingDir:'/synthetic',mode:'shell'});
        const original = startPane.mock.lastCall![2].program;
        expect(original).toContain('exec env REVERIE_WORKER_SOCKET=');
        expect(original).toContain('reverie-worker-exec --attempt-id');
        expect(original).not.toContain('invalid-relative-viewer'); expect(original).not.toContain('--attach-only');
        mockedExec.mockClear(); mockedExecSync.mockClear(); startPane.mockClear();
        // Fixing global config does not silently replace the denied original routing admission.
        vi.stubEnv('REVERIE_WORKER_VIEWER_SOCKET','/run/changed.sock');
        await expect(ownedRespawn(instance, {sessionId:id,workingDir:'/synthetic',mode:'shell',workerAttachOnly:true,onlyIfDead:true}))
          .rejects.toMatchObject({name:'WorkerViewerEndpointCustodyError',reason:'viewer-endpoint-configuration-invalid'});
        expect(mockedExec.mock.calls).toHaveLength(0); expect(mockedExecSync.mock.calls).toHaveLength(0);
        expect(startPane).not.toHaveBeenCalled();
        expect(instance.getSession(id)).toBe(record);
      } finally {instance.destroy();vi.unstubAllEnvs();}
    });

    it('does not require a website CLI binary to attach an existing worker provider', async () => {
      vi.stubEnv('REVERIE_WORKER_SOCKET', '/run/original.sock');
      const instance = new TmuxManager();
      resolveCliBinDir.mockReturnValue(null);
      try {
        const sessionId = '12345678-1234-4123-8123-123456789abc';
        const record = await ownedCreate(instance, {sessionId, workingDir: '/synthetic', mode: 'codex', workerAttachOnly: true});
        expect(record.mode).toBe('codex');
        const launch = startPane.mock.lastCall![2].program;
        expect(launch).toContain('reverie-worker-exec --attach-only');
        await expect(ownedCreate(instance, {sessionId: '22345678-1234-4123-8123-123456789abc', workingDir: '/synthetic', mode: 'codex'}))
          .rejects.toThrow('Codex CLI not found');
      } finally {instance.destroy(); vi.unstubAllEnvs();}
    });

    it.each([false, true])('launches a docker session without a host CLI and retains local refusal (owned=%s)', async owned => {
      vi.stubEnv('REVERIE_WORKER_SOCKET', '');
      vi.stubEnv('REVERIE_WORKER_VIEWER_SOCKET', '');
      const instance = new TmuxManager();
      resolveCliBinDir.mockReturnValue(null);
      const docker: SessionDocker = {
        hostId:'fixture',label:'Fixture',engine:'docker',image:'fixture:immutable',
        containerName:'fixture-container',hostWorkspacePath:'/synthetic',containerWorkdir:'/work',
        network:'none',mountCredentials:false,hooksEnabled:false,resumeOnStart:false,owned,
      };
      try {
        const record = await ownedCreate(instance, {sessionId:'32345678-1234-4123-8123-123456789abc',
          workingDir:'/synthetic',mode:'codex',docker});
        expect(record.docker).toEqual(docker);
        const launch = startPane.mock.lastCall![2].program;
        expect(launch).toContain('docker');
        expect(launch).toContain('fixture-container');
        expect(launch).toContain('exec codex');
        expect(launch).not.toContain('reverie-worker-exec');
        await expect(ownedCreate(instance, {sessionId:'42345678-1234-4123-8123-123456789abc',
          workingDir:'/synthetic',mode:'codex'})).rejects.toThrow('Codex CLI not found');
      } finally {instance.destroy(); vi.unstubAllEnvs();}
    });

    it.each(['unconfigured','docker','invalid-viewer'] as const)('initial attach-only %s refuses before any tmux effect', async kind => {
      vi.stubEnv('REVERIE_WORKER_SOCKET',kind === 'unconfigured' ? '' : '/run/original.sock');
      vi.stubEnv('REVERIE_WORKER_VIEWER_SOCKET',kind === 'invalid-viewer' ? 'invalid-relative.sock' : '');
      const instance = new TmuxManager();
      mockedExec.mockClear(); mockedExecSync.mockClear();
      try {
        await expect(ownedCreate(instance, {sessionId:'12345678-1234-4123-8123-123456789abc',workingDir:'/synthetic',mode:'shell',workerAttachOnly:true,
          ...(kind === 'docker' ? {docker:{container:'synthetic',owned:false} as never} : {}),
        })).rejects.toMatchObject({name:'WorkerViewerEndpointCustodyError'});
        expect(mockedExec.mock.calls).toHaveLength(0); expect(mockedExecSync.mock.calls).toHaveLength(0);
        expect(instance.getSessions()).toHaveLength(0);
      } finally {instance.destroy();vi.unstubAllEnvs();}
    });

    it('preserves ordinary local creation without native worker configuration', async () => {
      vi.stubEnv('REVERIE_WORKER_SOCKET',''); vi.stubEnv('REVERIE_WORKER_VIEWER_SOCKET','');
      const instance = new TmuxManager();
      mockedExec.mockClear();
      try {
        const record = await ownedCreate(instance, {sessionId:'12345678-1234-4123-8123-123456789abc',workingDir:'/synthetic',mode:'shell'});
        expect(record.pid).toBe(4242);
        const command = startPane.mock.lastCall![2].program;
        expect(command).not.toContain('reverie-worker-exec'); expect(command).not.toContain('--attach-only');
      } finally {instance.destroy();vi.unstubAllEnvs();}
    });

    it('treats a native CLI directory with spaces and shell metacharacters as literal data', async () => {
      const f = await launchFixture();
      const originalWorker = process.env.REVERIE_WORKER_SOCKET;
      delete process.env.REVERIE_WORKER_SOCKET;
      const nonTestManager = new TmuxManager();
      const cliDir = f.path.join(f.root, 'CLI $NAME $(printf SUB) `printf TICK` with spaces');
      f.fs.mkdirSync(cliDir);
      const output = f.path.join(f.root, 'native-provider.json');
      f.script(f.path.join(cliDir, 'codex'), `require('node:fs').writeFileSync(process.env.PROVIDER_RESULT, JSON.stringify({cwd:process.cwd(),path:process.env.PATH,args:process.argv.slice(2)}))`);
      resolveCliBinDir.mockReturnValue(cliDir);
      mockedExecSync.mockClear();
      try {
        await ownedCreate(nonTestManager, { sessionId: '11111111-1234-4123-8123-123456789abc', workingDir: f.root, mode: 'codex' });
        const launch = startPane.mock.lastCall![2];
        f.child.execFileSync(f.bash, ['--noprofile', '--norc', '-c', launch.program], { env: { HOME: f.root, PATH: '/pane-base', NAME: 'CHILD_EXPANSION', PROVIDER_RESULT: output } });
        expect(JSON.parse(f.fs.readFileSync(output, 'utf8'))).toMatchObject({cwd: f.root, path: cliDir + ':/pane-base'});
      } finally {
        if (originalWorker === undefined) delete process.env.REVERIE_WORKER_SOCKET;
        else process.env.REVERIE_WORKER_SOCKET = originalWorker;
        nonTestManager.destroy(); f.close();
      }
    });

    it.each(['create', 'respawn'] as const)('%s preserves worker image shims and private profile selection in the pane program', async (action) => {
      const f = await launchFixture();
      const originalWorker = process.env.REVERIE_WORKER_SOCKET;
      const nonTestManager = new TmuxManager();
      const serverBin = f.path.join(f.root, 'server-bin');
      const profileBin = f.path.join(f.root, 'private-profile-bin');
      const shimBin = f.path.join(f.root, 'image-autoenv-bin');
      const plainBin = f.path.join(f.root, 'image-bin');
      for (const dir of [serverBin, profileBin, shimBin, plainBin]) f.fs.mkdirSync(dir);
      resolveCliBinDir.mockReturnValue(serverBin);
      const output = f.path.join(f.root, 'provider.json');
      const workerArgs = f.path.join(f.root, 'worker-argv.json');
      const cwd = f.path.join(f.root, 'project with spaces');
      f.fs.mkdirSync(cwd);
      const provider = (selection: string) => `
const cp = require('node:child_process');
require('node:fs').writeFileSync(process.env.PROVIDER_RESULT, JSON.stringify({
  selection: ${JSON.stringify(selection)}, cwd: process.cwd(), args: process.argv.slice(2),
  cargo: cp.execFileSync(${JSON.stringify(f.bash)}, ['--noprofile', '--norc', '-c', 'command -v cargo'], {encoding:'utf8'}).trim(),
  profile: cp.execFileSync(${JSON.stringify(f.bash)}, ['--noprofile', '--norc', '-c', 'command -v profile-tool'], {encoding:'utf8'}).trim()
}));`;
      f.script(f.path.join(serverBin, 'codex'), provider('website'));
      f.script(f.path.join(profileBin, 'codex'), provider('private-profile'));
      for (const file of [f.path.join(serverBin, 'cargo'), f.path.join(plainBin, 'cargo'), f.path.join(shimBin, 'cargo'), f.path.join(profileBin, 'profile-tool')]) f.script(file, '');
      f.script(f.path.join(f.tools, 'reverie-worker-exec'), `
const fs = require('node:fs'); const cp = require('node:child_process'); const args = process.argv.slice(2);
fs.writeFileSync(process.env.WORKER_ARGV, JSON.stringify(args));
const command = args[args.indexOf('--command') + 1];
const result = cp.spawnSync(${JSON.stringify(f.bash)}, ['--noprofile', '--norc', '-c', command], {cwd: args[args.indexOf('--cwd') + 1], env:{...process.env, PATH:process.env.WORKER_IMAGE_PATH}, stdio:'inherit'});
process.exit(result.status === null ? 1 : result.status);`);
      process.env.REVERIE_WORKER_SOCKET = '/fixture/broker.sock';
      mockedExecSync.mockClear(); mockedExec.mockClear();
      try {
        const sessionId = '12345678-1234-4123-8123-123456789abc';
        if (action === 'create') await ownedCreate(nonTestManager, { sessionId, workingDir: cwd, mode: 'codex' });
        else {
          nonTestManager.registerSession({ sessionId, muxName: 'reverie-12345678', pid: 1000, createdAt: Date.now(), workingDir: cwd, mode: 'codex', attached: false });
          expect(await ownedRespawn(nonTestManager, { sessionId, workingDir: cwd, mode: 'codex', onlyIfDead: true })).toBe(4242);
        }
        const launch = startPane.mock.lastCall![2];
        const env = { PATH: f.tools + ':' + serverBin + ':/bin', WORKER_IMAGE_PATH: [shimBin, profileBin, plainBin].join(':'), WORKER_ARGV: workerArgs, PROVIDER_RESULT: output };
        f.child.execFileSync(f.bash, ['--noprofile', '--norc', '-c', launch.program], { env: { HOME: f.root, ...env } });
        const sent = JSON.parse(f.fs.readFileSync(workerArgs, 'utf8')) as string[];
        const owner = publications.at(-1)!;
        const intent = JSON.parse(f.fs.readFileSync(f.path.join(owner.root,'state.json'),'utf8')).__providerLaunchIntentsV1.rows[sessionId];
        expect(sent.slice(0, 6)).toEqual(['--attempt-id',intent.attemptId,'--session-id', sessionId, '--cwd', cwd]);
        expect(sent.at(-1)).not.toContain(serverBin);
        const result = JSON.parse(f.fs.readFileSync(output, 'utf8'));
        expect(result).toMatchObject({ selection: 'private-profile', cwd, cargo: f.path.join(shimBin, 'cargo'), profile: f.path.join(profileBin, 'profile-tool') });
      } finally {
        if (originalWorker === undefined) delete process.env.REVERIE_WORKER_SOCKET;
        else process.env.REVERIE_WORKER_SOCKET = originalWorker;
        nonTestManager.destroy(); f.close();
      }
    });

    it('starts new tmux sessions from /tmp and cd-bounces into the requested workspace', async () => {
      const nonTestManager = new TmuxManager();

      try {
        const session = await ownedCreate(nonTestManager, {
          sessionId: '00000030-003b-4000-8000-000000000055',
          workingDir: '/mnt/gdrive/project with spaces',
          mode: 'shell',
          historyLimit: 250_000,
        });

        expect(session.workingDir).toBe('/mnt/gdrive/project with spaces');
        expect(session.pid).toBe(4242);

        const [target, history, fallback, environment] = createTmux.mock.lastCall!;
        expect([target, history, fallback]).toEqual(['reverie-00000030', 250_000, 100_000]);
        expect(environment.TMUX).toBeUndefined();
        expect(createTmux.mock.invocationCallOrder[0]).toBeLessThan(startPane.mock.invocationCallOrder[0]);

        const [socket, name, launch] = startPane.mock.lastCall!;
        expect(socket).toBe('reverie');
        expect(name).toBe('reverie-00000030');
        expect(launch.onlyIfDead).toBe(false);
        expect(launch.program).toContain("cd '/mnt/gdrive/project with spaces' &&");
      } finally {
        nonTestManager.destroy();
      }
    });

    it('passes the history change and tracked session names to Rust', async () => {
      const instance = new TmuxManager();
      try {
        await instance.setHistoryLimit(20_000);
        expect(setTmuxHistory).toHaveBeenLastCalledWith([], 20_000, 100_000);
        await ownedCreate(instance, {
          sessionId: '00000044-0056-4000-8000-000000000082',
          workingDir: '/project',
          mode: 'shell',
        });
        await instance.setHistoryLimit(200_000);
        expect(setTmuxHistory).toHaveBeenLastCalledWith(['reverie-00000044'], 200_000, 100_000);
      } finally {
        instance.destroy();
      }
    });

    it('holds provider dispatch when native session setup is unconfirmed', async () => {
      const instance = new TmuxManager();
      createTmux.mockReturnValue(false);
      try {
        await expect(ownedCreate(instance, {
          sessionId: '00000044-0056-4000-8000-000000000082',
          workingDir: '/project',
          mode: 'shell',
        })).rejects.toThrow('Tmux session setup unconfirmed');
        expect(startPane).not.toHaveBeenCalled();
      } finally {
        instance.destroy();
      }
    });

    it('respawns existing panes from /tmp and cd-bounces into the requested workspace', async () => {
      const nonTestManager = new TmuxManager();
      nonTestManager.registerSession({
        sessionId: 'respawn1234',
        muxName: 'reverie-abcd1234',
        pid: 1000,
        createdAt: Date.now(),
        workingDir: '/tmp',
        mode: 'shell',
        attached: false,
      });

      try {
        const pid = await ownedRespawn(nonTestManager, {
          sessionId: 'respawn1234',
          workingDir: '/mnt/gdrive/project',
          mode: 'shell',
        });

        expect(pid).toBe(4242);
        const [socket, name, launch] = startPane.mock.lastCall!;
        expect(socket).toBe('reverie');
        expect(name).toBe('reverie-abcd1234');
        expect(launch.onlyIfDead).toBe(false);
        expect(launch.program).toContain("cd '/mnt/gdrive/project' &&");
      } finally {
        nonTestManager.destroy();
      }
    });

    it.each([false, true])('onlyIfDead=%s controls whether tmux may kill a pane that became live', async (onlyIfDead) => {
      const nonTestManager = new TmuxManager();
      nonTestManager.registerSession({
        sessionId: 'recovery1234', muxName: 'reverie-abcd1234', pid: 1000,
        createdAt: Date.now(), workingDir: '/tmp', mode: 'shell', attached: true,
      });
      try {
        expect(await ownedRespawn(nonTestManager, { sessionId: 'recovery1234', workingDir: '/tmp', mode: 'shell', onlyIfDead })).toBe(4242);
        const dispatches = startPane.mock.calls.map(([socket, name, launch]) => [socket, name, launch.onlyIfDead]);
        expect(dispatches).toEqual([['reverie', 'reverie-abcd1234', onlyIfDead]]);
      } finally { nonTestManager.destroy(); }
    });

    it.each([false, true])('emits workerAttachOnly=%s in the actual canonical respawn command only for this call', async workerAttachOnly => {
      vi.stubEnv('REVERIE_WORKER_SOCKET', '/run/fixture/worker.sock');
      const nonTestManager = new TmuxManager();
      try {
        const sessionId = '12345678-1234-4123-8123-123456789abc';
        await ownedCreate(nonTestManager, {sessionId,workingDir:'/tmp',mode:'shell',workerAttachOnly:true});
        mockedExec.mockClear();
        expect(await ownedRespawn(nonTestManager, { sessionId, workingDir: '/tmp', mode: 'shell',
          onlyIfDead: true, workerAttachOnly })).toBe(4242);
        const launch = startPane.mock.lastCall![2];
        expect(launch.program).toContain('reverie-worker-exec');
        expect(launch.program.includes('--attach-only')).toBe(workerAttachOnly);
        expect(launch.onlyIfDead).toBe(true);
      } finally { nonTestManager.destroy(); }
    });

    it('does not restart a registered pane with a provider owned by someone else', async () => {
      const instance = new TmuxManager();
      const sessionId = 'ea053a32';
      const pane = {
        sessionId, muxName: 'reverie-ea053a32', owner: 'original', pid: 1000,
        createdAt: Date.now(), workingDir: '/tmp', mode: 'shell' as const, attached: true,
      };
      try {
        instance.registerSession(pane);
        const options: RespawnPaneOptions = await publicationOptions({ sessionId, workingDir: '/tmp', mode: 'shell', owner: 'other' });
        const prepare = vi.spyOn(options.providerLaunch!, 'prepare');
        expect(await instance.respawnPane(options)).toBeNull();
        expect(prepare).not.toHaveBeenCalled();
        expect(startPane).not.toHaveBeenCalled();
        expect(instance.getSession(sessionId)).toBe(pane);
        expect(pane.pid).toBe(1000);
      } finally { instance.destroy(); }
    });

    it('does not let an attach-only worker viewer force a live pane to restart', async () => {
      vi.stubEnv('REVERIE_WORKER_SOCKET', '/run/fixture/worker.sock');
      const instance = new TmuxManager();
      const viewer = {
        sessionId: '12345678-1234-4123-8123-123456789abc', workingDir: '/tmp', mode: 'shell' as const, workerAttachOnly: true,
      };
      try {
        await instance.createSession(viewer);
        startPane.mockClear();
        expect(await instance.respawnPane(viewer)).toBe(4242);
        expect(startPane.mock.lastCall![2].onlyIfDead).toBe(true);
      } finally { instance.destroy(); }
    });

    it('returns failure without retrying forcefully when tmux refuses a pane that became live', async () => {
      const nonTestManager = new TmuxManager();
      nonTestManager.registerSession({
        sessionId: 'recovery5678', muxName: 'reverie-abcd5678', pid: 1000,
        createdAt: Date.now(), workingDir: '/tmp', mode: 'shell', attached: true,
      });
      startPane.mockReturnValue({ outcome: async () => 'unconfirmed' });
      try {
        expect(await ownedRespawn(nonTestManager, { sessionId: 'recovery5678', workingDir: '/tmp', mode: 'shell', onlyIfDead: true })).toBeNull();
        const dispatches = startPane.mock.calls.map(([socket, name, launch]) => [socket, name, launch.onlyIfDead]);
        expect(dispatches).toEqual([['reverie', 'reverie-abcd5678', true]]);
      } finally {
        nonTestManager.destroy();
      }
    });

    it('unsets retired env keys on the tmux session BEFORE re-applying the live overrides', async () => {
      // `tmux setenv` persists at the session level and is inherited by `respawn-pane`, so
      // a key that merely disappears from envOverrides comes back in the relaunched CLI
      // (measured: `setenv FOO bar` survived two `respawn-pane -k`). Clearing a custom-model
      // selection names the keys to drop; a key both dropped and re-set must end up SET.
      const nonTestManager = new TmuxManager();
      nonTestManager.registerSession({
        sessionId: 'respawn5678',
        muxName: 'reverie-abcd5678',
        pid: 1000,
        createdAt: Date.now(),
        workingDir: '/tmp',
        mode: 'shell',
        attached: false,
      });

      try {
        const pid = await ownedRespawn(nonTestManager, {
          sessionId: 'respawn5678',
          workingDir: '/tmp',
          mode: 'shell',
          envOverrides: { CLAUDE_CODE_KEEP: '1', ANTHROPIC_API_KEY: 'again' },
          unsetEnvKeys: ['ANTHROPIC_BASE_URL', 'ANTHROPIC_API_KEY', 'not-a-key; rm -rf /'],
        });
        expect(pid).toBe(4242);

        const setenvCalls = mockedExecSync.mock.calls
          .map(([cmd]) => cmd)
          .filter((cmd): cmd is string => typeof cmd === 'string' && cmd.includes(" setenv -t 'reverie-abcd5678'"));
        const unsetBase = setenvCalls.findIndex((cmd) => cmd.endsWith(' -u ANTHROPIC_BASE_URL'));
        const unsetKey = setenvCalls.findIndex((cmd) => cmd.endsWith(' -u ANTHROPIC_API_KEY'));
        const setKeep = setenvCalls.findIndex((cmd) => cmd.includes(' CLAUDE_CODE_KEEP '));
        const setKey = setenvCalls.findIndex((cmd) => cmd.includes(' ANTHROPIC_API_KEY ') && !cmd.includes(' -u '));
        expect(unsetBase).toBeGreaterThanOrEqual(0);
        expect(unsetKey).toBeGreaterThanOrEqual(0);
        expect(setKeep).toBeGreaterThan(unsetBase);
        // Re-set AFTER its own unset, so the live value wins.
        expect(setKey).toBeGreaterThan(unsetKey);
        // The shell-metachar key never reaches tmux at all.
        expect(setenvCalls.some((cmd) => cmd.includes('rm -rf'))).toBe(false);
      } finally {
        nonTestManager.destroy();
      }
    });
  });
});

describe('terminal input effect and replay owners', () => {
  it('retains the original error after a possible effect and forbids settlement/replay', async () => {
    const {TerminalInputAttempt, TerminalInputUnconfirmedError} = await import('../src/terminal-input-outcome.js');
    const attempt = new TerminalInputAttempt();
    expect(attempt.fail(new Error('before dispatch'))).toBeUndefined();
    attempt.beforeEffect(); const cause = new Error('RPC completion lost'); const error = attempt.fail(cause);
    expect(error).toBeInstanceOf(TerminalInputUnconfirmedError); expect(error?.cause).toBe(cause);
    expect(attempt.continuing()).toBe(false); expect(() => attempt.beforeEffect()).toThrow(error!);
    expect(() => attempt.finish(true, true)).toThrow(error!); expect(attempt.fail(new Error('later'))).toBe(error);
    const refused = new TerminalInputAttempt(); expect(refused.finish(false, false)).toBe(false);
    expect(() => refused.beforeEffect()).toThrow('already settled');
    const confirmed = new TerminalInputAttempt(); confirmed.beforeEffect(); expect(confirmed.finish(true, true)).toBe(true);
  });
  it('never transfers original pending/positive proof to another object or owner, or expires unknown', async () => {
    const {TerminalInputReceipts} = await import('../src/terminal-input-outcome.js');
    const Subject = nativeOffice().OfficeInputSubject;
    const receipts = new TerminalInputReceipts(2, 3), original = new Subject(), successor = new Subject();
    const first = receipts.reserve('original', 'sid', 'request', original, 'original-intent')!;
    expect(receipts.lookup('original', 'sid', 'new', successor, 'original-intent')).toBe('held');
    expect(first.start(true)).toBe(true);
    expect(first.settle(true, true, false, true)).toBe('confirmed');
    expect(receipts.lookup('original', 'sid', 'request', original, 'original-intent')).toBe('confirmed');
    expect(receipts.lookup('original', 'sid', 'request', successor, 'original-intent')).toBe('held');
    expect(receipts.lookup('successor', 'sid', 'request', original, 'original-intent')).toBe('held');
    first.unconfirmed();
    expect(first.settle(true, true, false, true)).toBe('unconfirmed');
    expect(first.refuse(true)).toBe(false);
    vi.useFakeTimers(); try {
      vi.advanceTimersByTime(365 * 24 * 60 * 60 * 1000);
      expect(receipts.lookup('successor', 'sid', 'different', successor, 'original-intent')).toBe('held');
    } finally {vi.useRealTimers();}
    const typedSubject = new Subject();
    const typed = receipts.reserve('original', 'other', 'second', typedSubject, 'original-intent')!;
    expect(typed.start(true)).toBe(true);
    expect(typed.settle(true, false, true, false)).toBe('refused');
    expect(receipts.lookup('original', 'other', 'second', typedSubject, 'original-intent')).toBe('typed-unsent');
    expect(receipts.reserve('original', 'new', 'third', new Subject(), 'original-intent')).toBeUndefined();
    receipts.reserve('other-owner', 'third', 'fourth', new Subject(), 'original-intent')!.unconfirmed();
    expect(receipts.reserve('third-owner', 'fourth', 'fifth', new Subject(), 'original-intent')).toBeUndefined();
    expect(receipts.lookup('original', 'sid', 'request', original, 'original-intent')).toBe('held');
  });
  it('evicts only confirmed entries and stale closures cannot release a successor', async () => {
    const {TerminalInputReceipts} = await import('../src/terminal-input-outcome.js');
    const Subject = nativeOffice().OfficeInputSubject;
    const receipts = new TerminalInputReceipts(1, 1), subject = new Subject();
    const old = receipts.reserve('owner', 'sid', 'first', subject, 'original-intent')!;
    expect(old.start(true)).toBe(true);
    expect(old.settle(true, true, false, true)).toBe('confirmed');
    expect(old.start(false)).toBe(false);
    expect(old.refuse(true)).toBe(false);
    expect(receipts.lookup('owner', 'sid', 'first', subject, 'original-intent')).toBe('confirmed');
    const next = receipts.reserve('owner', 'sid', 'second', subject, 'original-intent')!;
    next.unconfirmed();
    expect(old.refuse(true)).toBe(false);
    expect(old.settle(true, true, false, true)).toBe('dispatch-changed');
    expect(receipts.lookup('owner', 'sid', 'second', subject, 'original-intent')).toBe('held');
    expect(receipts.reserve('owner', 'other', 'third', new Subject(), 'original-intent')).toBeUndefined();
  });
  it('restores only a deny-only input marker, separate from launch/viewer health and opaque subjects', async () => {
    const {Session} = await import('../src/session.js');
    const {inputAdmissionSubject, TerminalInputReceipts} = await import('../src/terminal-input-outcome.js');
    const session = new Session({workingDir: '/tmp', useMux: false, owner: 'original'});
    const first = session.captureInputAdmission();
    const receipts = new TerminalInputReceipts();
    const original = receipts.reserve('original', session.id, 'input', inputAdmissionSubject(first), 'intent')!;
    expect(original.start(false)).toBe(true);
    expect(original.settle(false, true, false, true)).toBe('confirmed');
    expect(receipts.lookup('original', session.id, 'input', inputAdmissionSubject(session.captureInputAdmission()), 'intent'))
      .toBe('confirmed');
    session.owner = 'successor';
    expect(receipts.lookup('successor', session.id, 'input', inputAdmissionSubject(session.captureInputAdmission()), 'intent'))
      .toBe('held');
    expect(first()).toBe(false);
    const refresh = vi.fn();
    session.on('needsRefresh', refresh);
    const originalCause = new Error('partial terminal input');
    const error = session.holdUnconfirmedInput(originalCause);
    expect(session.holdUnconfirmedInput(new Error('later observation'))).toBe(error);
    expect(error.cause).toBe(originalCause);
    expect(refresh).toHaveBeenCalledOnce();
    expect(session.toState().terminalInputHeld).toBe(true);
    const state = session.toPersistedState();
    expect(state.terminalInputHeld).toBe(true);
    expect(state.providerDispatchHeld).not.toBe(true);
    expect(JSON.stringify(state)).not.toContain('partial terminal input');
    const restored = new Session({workingDir: '/tmp', useMux: false, terminalInputHeld: state.terminalInputHeld});
    try {
      expect(restored.terminalInputHeld).toBe(true); expect(restored.providerDispatchHeld).toBe(false);
      expect(restored.toPersistedState().terminalInputHeld).toBe(true);
      expect(restored.write('new input')).toBe(false); expect(await restored.writeViaMux('new input')).toBe(false);
      expect(restored.captureInputAdmission()()).toBe(false);
      (restored as unknown as {clearPaneExitForNewPane: () => void}).clearPaneExitForNewPane(); expect(restored.terminalInputHeld).toBe(true);
      await expect(restored.runPrompt('new launch')).rejects.toThrow('unconfirmed');
      const mode = restored.mode; expect(() => restored.setMode('shell')).toThrow('unconfirmed'); expect(restored.mode).toBe(mode);
    } finally {await session.stop(false); await restored.stop(false);}
  });
});
