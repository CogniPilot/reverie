import { acknowledgeMuxFixture } from './helpers/acknowledged-mux-fixture.js';
import { registeredMuxAccess } from './helpers/registered-mux-fixture.js';
/**
 * @fileoverview A session's launch model survives recovery.
 *
 * `Session._model` is what becomes `claude --model <id>`: the caller's per-session `model`
 * from POST /api/sessions, or the app-wide default. It lives in memory, so it reaches a
 * relaunch after a Reverie restart or a reboot restore only if `toState()` persists it and
 * both recovery constructors hand it back. Without that, a recovered session silently
 * relaunches on the account default.
 *
 * Both paths use the same native projections as the server. The round trips
 * drive a real `Session` against the in-memory tmux layer and check the launch options.
 */
import { mkdirSync, mkdtempSync, readFileSync, rmSync } from 'node:fs';
import { homedir, tmpdir } from 'node:os';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { afterEach, describe, expect, it, vi } from 'vitest';
import ts from 'typescript';

import { captureClaudeLaunch } from './helpers/capture-claude-launch.js';
import { Session } from '../src/session.js';
import { stopTestSessions } from './helpers/session-terminal.js';
import { StateStore } from '../src/state-store.js';
import { captureDockerEmployeeProviderLaunch } from '../src/docker-employee-provider-launch.js';
import { bindInitialLaunchAdmission } from '../src/initial-launch-admission.js';
import { shellescape } from '../src/docker-hosts.js';
import { installRecordedDockerViewer } from './helpers/recorded-docker-viewer.js';
import { TmuxManager, buildSpawnCommand } from '../src/tmux-manager.js';
import { rebootSessionConfig } from '../src/rust-front/session-restore.js';
import { survivingPaneConfig } from './helpers/surviving-pane.js';
import type { MuxSession, RespawnPaneOptions, TerminalMultiplexer } from '../src/mux-interface.js';
import type { EffortLevel, SessionDocker } from '../src/types.js';

// The original renderer runs; the recorded fake owner answers the server and viewer proof. No tmux/Docker starts.
vi.mock('node:child_process', async (original) => {
  const actual = await original<typeof import('node:child_process')>();
  const execFile = () => {
    throw Error('Unexpected fixture process');
  };
  return { ...actual, execFile };
});

const SRC = fileURLToPath(new URL('../src', import.meta.url));

describe('the launch model survives recovery', () => {
  const workingDir = join(homedir(), 'reverie-cases', 'session-model-recovery');
  const sessions: Session[] = [];

  afterEach(async () => {
    await stopTestSessions(sessions);
    rmSync(workingDir, { recursive: true, force: true });
  });

  it('persists the model in the session state', () => {
    const session = new Session({ workingDir: '/tmp', mode: 'claude', model: 'claude-fable-5-1' });
    sessions.push(session);
    expect(session.toState().model).toBe('claude-fable-5-1');
  });

  it('keeps saved Claude permissions and an intrinsic hold while stripping live observations', () => {
    const session = new Session({
      workingDir: '/tmp', mode: 'claude', claudeMode: 'allowedTools', allowedTools: 'Read,Edit',
      providerDispatchHeld: true,
    });
    sessions.push(session);
    expect(session.toPersistedState()).not.toHaveProperty('claudeMode');
    session.retainPermissionRecipe();

    const saved = session.toPersistedState();
    expect(saved).toMatchObject({
      claudeMode: 'allowedTools', allowedTools: 'Read,Edit', providerDispatchHeld: true,
    });
    expect(saved).not.toHaveProperty('providerDispatchHoldKind');
    expect(saved).not.toHaveProperty('providerInputHeld');
    expect(saved).not.toHaveProperty('providerPresence');
    expect(Object.hasOwn(saved, '__customModel')).toBe(true);
    expect(JSON.stringify(saved)).not.toContain('__customModel');
    expect(session.toState()).toMatchObject({providerDispatchHoldKind: 'intrinsic', providerInputHeld: true});
    expect(session.toState()).not.toHaveProperty('__customModel');
  });

  it('relaunches a session rebuilt from that state on the same model', async () => {
    mkdirSync(workingDir, { recursive: true });
    const original = new Session({ workingDir, mode: 'claude', model: 'claude-fable-5-1' });
    sessions.push(original);
    const state = original.toPersistedState();

    const mux = new TmuxManager();
    const createSession = vi.spyOn(mux, 'createSession');
    const rebuilt = new Session({
      ...rebootSessionConfig(state),
      mux,
      useMux: true,
    });
    sessions.push(rebuilt);
    await rebuilt.startInteractive();

    expect(createSession).toHaveBeenCalledWith(expect.objectContaining({ model: 'claude-fable-5-1' }));
  });

  it('is neither published nor persisted for a CLI that keeps its model in its own config', () => {
    // Cron hands the app-wide default (a Claude id) to every CLI that has a model at all.
    // codex never launches on the top-level field, so publishing it would report a model the
    // session never ran on, and recovery would carry that wrong value forward.
    for (const mode of ['codex', 'opencode', 'shell'] as const) {
      const session = new Session({ workingDir: '/tmp', mode, model: 'claude-fable-5-1' });
      sessions.push(session);
      expect(session.toState().model, mode).toBeUndefined();
    }
  });
});

/**
 * #514 (per-session `model` → `--model`) and #530 (`advisorModel` → the launch's ONE
 * `--settings` JSON) landed together and touch the same launch and recovery code. A claude
 * session carrying both, with or without ultracode (whose blob shares that `--settings`
 * object), must relaunch with both on every recovery path.
 */
describe('a launch model and an advisor survive recovery together', () => {
  const MODEL = 'claude-fable-5-1';
  const ADVISOR = 'opus';
  const sessions: Session[] = [];

  afterEach(async () => {
    await stopTestSessions(sessions);
  });

  /** The settings JSON actually received by the synthetic provider. */
  function settingsOf(cmd: string): unknown {
    const args = captureClaudeLaunch(cmd);
    expect(args.filter((arg) => arg === '--settings')).toHaveLength(1);
    return JSON.parse(args[args.indexOf('--settings') + 1]);
  }

  /** Render what tmux-manager hands buildSpawnCommand for these options. */
  function launchLine(options: Pick<RespawnPaneOptions, 'sessionId' | 'model' | 'effort' | 'advisorModel'>): string {
    return buildSpawnCommand({
      mode: 'claude',
      sessionId: options.sessionId,
      model: options.model,
      effort: options.effort,
      advisorModel: options.advisorModel,
      claudeCliVersion: null,
    });
  }

  function expectBoth(cmd: string, effort: EffortLevel | undefined, boxed = false): void {
    const args = captureClaudeLaunch(cmd);
    expect(args[args.indexOf('--model') + 1]).toBe(MODEL);
    expect(cmd).not.toContain('--advisor ');
    const settings = settingsOf(cmd),
      expected = effort === 'ultracode' ? { ultracode: true, advisorModel: ADVISOR } : { advisorModel: ADVISOR };
    if (boxed) {
      expect(settings).toMatchObject(expected);
      expect(settings).toHaveProperty('hooks');
    } else expect(settings).toEqual(expected);
    if (effort && effort !== 'ultracode') expect(args[args.indexOf('--effort') + 1]).toBe(effort);
  }

  function persistedRecord(effort: EffortLevel | undefined) {
    const original = new Session({ workingDir: '/tmp', mode: 'claude', model: MODEL, advisorModel: ADVISOR, effort });
    sessions.push(original);
    const state = original.toPersistedState();
    expect(state.model).toBe(MODEL);
    expect(state.advisorModel).toBe(ADVISOR);
    return state;
  }

  it.each([['ultracode'], ['high'], [undefined]] as const)(
    'reboot restore (fresh pane) relaunches on both, effort %s',
    async (effort) => {
      const state = persistedRecord(effort);
      // The reboot-restore constructor: no muxSession, so startInteractive() creates a pane.
      const mux = new TmuxManager();
      const createSession = vi.spyOn(mux, 'createSession');
      const rebuilt = new Session({
        ...rebootSessionConfig(state),
        mux,
        useMux: true,
      });
      sessions.push(rebuilt);
      await rebuilt.startInteractive();

      expect(createSession).toHaveBeenCalledTimes(1);
      const options = createSession.mock.calls[0][0];
      expect(options).toEqual(expect.objectContaining({ model: MODEL, advisorModel: ADVISOR }));
      expect(options.effort).toBe(effort);
      expectBoth(launchLine(options), effort);
    }
  );

  it.each([['ultracode'], ['high'], [undefined]] as const)(
    'restoreMuxSessions onto a dead pane respawns on both, effort %s',
    async (effort) => {
      const state = persistedRecord(effort);
      const respawns: RespawnPaneOptions[] = [];
      const subject: MuxSession = {
        muxName: 'reverie-aaaa',
        sessionId: state.id,
        owner: state.owner,
        pid: 4241,
        createdAt: Date.now(),
        workingDir: '/tmp',
        mode: state.mode ?? 'claude',
        attached: false,
      };
      const registered = new Map([[subject.sessionId, subject]]);
      const mux = {
        ...registeredMuxAccess(registered),
        isAvailable: () => true,
        muxSessionExists: () => true,
        isPaneDead: () => true,
        setAttached: () => {},
        respawnPane: async (options: RespawnPaneOptions) => {
          respawns.push(options);
          if (options.admitted && !options.admitted()) return null;
          await acknowledgeMuxFixture(options); // The fake pane now actually dispatches.
          subject.pid = 4242;
          return 4242;
        },
      } as unknown as TerminalMultiplexer;
      // The restoreMuxSessions() constructor: an existing muxSession, whose pane is dead, so
      // startInteractive() takes the dead-pane respawn.
      const config = survivingPaneConfig(subject, state);
      const rebuilt = new Session({
        ...config,
        mux,
        useMux: true,
        muxSession: subject,
      });
      sessions.push(rebuilt);
      let selected: () => boolean = () => subject.pid === 4241;
      await rebuilt.startInteractive(() => selected(), undefined, current => { selected = current; });
      expect(selected()).toBe(true);
      subject.pid = 4243;
      expect(selected()).toBe(false);

      expect(respawns).toHaveLength(1);
      expect(respawns[0]).toEqual(expect.objectContaining({ model: MODEL, advisorModel: ADVISOR }));
      expect(respawns[0]?.effort).toBe(effort);
      expectBoth(launchLine(respawns[0]), effort);
    }
  );

  it.each(['_createSession', 'respawnPane'] as const)(
    'the production legacy %s branch forwards its original model, effort and advisor',
    (methodName) => {
      // Ordinary test-mode transport intentionally skips rendering. Keep this
      // method-scoped source guard alongside the real builder consumers above;
      // global helper/call counts supply no forwarding evidence.
      const source = readFileSync(join(SRC, 'tmux-manager.ts'), 'utf8');
      const requireForwarding = (text: string) => {
        const tree = ts.createSourceFile('tmux-manager.ts', text, ts.ScriptTarget.Latest, true);
        const manager = tree.statements.find(
          (statement) => ts.isClassDeclaration(statement) && statement.name?.text === 'TmuxManager'
        );
        if (!manager || !ts.isClassDeclaration(manager)) throw Error('Original Manager class missing');
        const method = manager.members.find(
          (member) => ts.isMethodDeclaration(member) && ts.isIdentifier(member.name) && member.name.text === methodName
        );
        if (!method || !ts.isMethodDeclaration(method) || !method.body) throw Error('Original Manager method missing');
        let args: ts.ObjectLiteralExpression | undefined;
        const visit = (node: ts.Node): void => {
          if (
            ts.isVariableDeclaration(node) &&
            ts.isIdentifier(node.name) &&
            node.name.text === 'baseCmd' &&
            node.initializer &&
            ts.isCallExpression(node.initializer) &&
            ts.isIdentifier(node.initializer.expression) &&
            node.initializer.expression.text === 'buildSpawnCommand' &&
            node.initializer.arguments[0] &&
            ts.isObjectLiteralExpression(node.initializer.arguments[0])
          )
            args = node.initializer.arguments[0];
          ts.forEachChild(node, visit);
        };
        visit(method.body);
        if (!args) throw Error('Original legacy launch call missing');
        for (const field of ['model', 'effort', 'advisorModel']) {
          if (
            !args.properties.some(
              (property) => ts.isShorthandPropertyAssignment(property) && property.name.text === field
            )
          )
            throw Error('Legacy ' + methodName + ' does not forward original ' + field);
        }
        return { tree, args };
      };
      const { tree, args } = requireForwarding(source);
      const model = args.properties.find(
        (property) => ts.isShorthandPropertyAssignment(property) && property.name.text === 'model'
      )!;
      const omitted = source.slice(0, model.getStart(tree)) + 'model: undefined' + source.slice(model.getEnd());
      expect(() => requireForwarding(omitted)).toThrow('does not forward original model');
    }
  );

  it.each([['ultracode'], ['high'], [undefined]] as const)(
    'the actual boxed Manager renderer carries model, advisor and effort %s to the synthetic provider',
    async (effort) => {
      const root = mkdtempSync(join(tmpdir(), 'boxed-model-render-'));
      const custody = installRecordedDockerViewer();
      custody.recordCapture();
      const state = persistedRecord(effort),
        mux = new TmuxManager();
      const operationId = '30000000-0000-4000-8000-000000000003',
        containerId = 'd'.repeat(64),
        imageId = 'sha256:' + 'c'.repeat(64);
      const docker: SessionDocker = {
        hostId: 'boxed-runtime',
        label: 'fixture',
        engine: 'docker',
        image: imageId,
        containerName: containerId,
        hostWorkspacePath: '/',
        containerWorkdir: root,
        network: 'bridge',
        mountCredentials: false,
        hooksEnabled: false,
        resumeOnStart: true,
        owned: false,
        daemonHost: 'unix:///run/reverie-engine/docker.sock',
        continuation: {
          operationId,
          employeeId: '10000000-0000-4000-8000-000000000001',
          sessionGeneration: 1,
          clientManifestDigest: '4'.repeat(64),
          apiUrl: 'http://synthetic.invalid',
        },
      };
      const session = new Session({
        ...state,
        workingDir: root,
        mode: 'claude',
        useMux: true,
        mux,
        docker,
        niceConfig: { enabled: false, niceValue: 10 },
        publicationStore: new StateStore(join(root, 'state.json')),
      });
      sessions.push(session);
      bindInitialLaunchAdmission(session, () => true);
      session.bindDockerContinuationLaunch(
        captureDockerEmployeeProviderLaunch(
          session,
          {
            version: 1,
            operationId,
            credentialId: '40000000-0000-4000-8000-000000000004',
            sessionId: session.id,
            sessionGeneration: 1,
            containerId,
            imageId,
            originalDigest: '1'.repeat(64),
            policyDigest: '2'.repeat(64),
          },
          () => {}
        )
      );
      try {
        await session.startInteractive();
        expect(custody.issued).toHaveLength(1);
        const issued = custody.issued[0]!;
        expect(issued.row).toBe(mux.getSession(session.id));
        expect(issued.command.argv.slice(0, 3)).toEqual([
          '/bin/docker',
          '--host',
          'unix:///run/reverie-engine/docker.sock',
        ]);
        const inner = issued.command.argv.at(-1)!;
        const prefix = 'export PATH=/opt/reverie-worker-client/bin:"$PATH"; printf %s ';
        expect(inner.startsWith(prefix)).toBe(true);
        const end = inner.indexOf(" | '/opt/reverie-worker-tools/bin/tmux'", prefix.length);
        expect(end).toBeGreaterThan(prefix.length);
        const literal = inner.slice(prefix.length, end);
        const source = literal.slice(1, -1).replaceAll("'\\''", "'");
        expect(shellescape(source)).toBe(literal); // Decode DATA only; execute no Docker/tmux program.
        // The provider exit-evidence options are set before the session exists; the launch line follows them.
        const lines = source.split('\n');
        const launch = lines.findIndex((line) => line.startsWith('"new-session"'));
        expect(lines.slice(0, launch).map((line) => line.split(' ')[0])).toEqual(['"set-option"', '"set-hook"']);
        const first = lines[launch]!;
        const words = [...first.matchAll(/"((?:[^"\\]|\\[0-7]{3})*)"/g)];
        expect(words.map((word) => word[0]).join(' ')).toBe(first);
        const argv = words.map((word) =>
          word[1]!.replace(/\\([0-7]{3})/g, (_match, octal: string) => String.fromCharCode(Number.parseInt(octal, 8)))
        );
        expect(argv.slice(0, 5)).toEqual(['new-session', '-d', '-s', 'reverie-dkr-' + session.id, '-e']);
        expect(argv[5]).toMatch(/^REVERIE_DOCKER_PANE_KEY=[a-f0-9]{32}$/);
        expect(argv.slice(6, 8)).toEqual(['-c', root]);
        expect(argv).toHaveLength(9);
        expectBoth(argv[8]!, effort, true);
        expect(session.toState()).toMatchObject({ model: MODEL, advisorModel: ADVISOR, effort });
      } finally {
        await session.stop();
        mux.destroy();
        vi.restoreAllMocks();
        rmSync(root, { recursive: true, force: true });
      }
    }
  );
});
