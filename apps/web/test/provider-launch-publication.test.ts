/** Actual Session + canonical state file, with only the physical PTY replaced. */
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import * as fs from 'node:fs';
import * as stateFile from '../src/state-file-publication.js';
import { StateFileWriteError } from '../src/state-file-publication.js';
import { join } from 'node:path';
import { tmpdir } from 'node:os';
import { inspect } from 'node:util';
import { execFile } from 'node:child_process';
import { promisify } from 'node:util';
import { fileURLToPath } from 'node:url';
import { Session, ProviderDispatchUnconfirmedError } from '../src/session.js';
import { runtimeSwitches } from '../src/session-restart-policy.js';
import { planTarget } from './helpers/plan-target.js';
import { sessionTerminal } from './helpers/session-terminal.js';
import { StateStore, StatePublicationUnconfirmedError, AcknowledgedStateWriteError } from '../src/state-store.js';
import * as storeModule from '../src/state-store.js';
import { nativeOffice } from '../src/owner-auth/native-module.js';
import { TmuxManager } from '../src/tmux-manager.js';
import type { CreateSessionOptions } from '../src/mux-interface.js';
import { prepareWorkspaceHooks } from '../src/workspace-hook-policy.js';
import {
  PROVIDER_LAUNCH_DISK_KEY,
  stageProviderLaunch,
  decodeProviderLaunchHistory,
  type ProviderLaunchIntent,
  type ProviderLaunchPublication,
  type ProviderLaunchExecution,
} from '../src/provider-launch-publication.js';
import { workerLaunchCommand } from '../src/worker-execution.js';
import { LiveSessionMap } from '../src/rust-front/live-session-map.js';
import { fakeTerminalOwner } from './helpers/fake-terminal-owner.js';
import { fakeTmuxEffects } from './helpers/fake-tmux-effects.js';

const transport = vi.hoisted(() => ({ before: () => {}, exits: [] as Array<(event: { exitCode: number }) => void> }));
vi.mock('../src/rust-front/direct-pty.js', async (importOriginal) => {
  const native = await importOriginal<typeof import('../src/rust-front/direct-pty.js')>();
  const { spawn } = await import('node-pty');
  const { directPtyFixture } = await import('./helpers/direct-pty-fixture.js');
  return { ...native, ...directPtyFixture(spawn) };
});
vi.mock('node-pty', () => ({
  spawn: vi.fn(() => {
    transport.before();
    return {
      pid: 999_999_997,
      onData: vi.fn(),
      onExit: (callback: (event: { exitCode: number }) => void) => {
        transport.exits.push(callback);
        return { dispose() {} };
      },
      kill: vi.fn(),
      write: vi.fn(),
      resize: vi.fn(),
    };
  }),
}));
vi.mock('../src/utils/claude-cli-resolver.js', async (original) => ({
  ...(await original<typeof import('../src/utils/claude-cli-resolver.js')>()),
  getClaudeBinaryPath: () => process.execPath,
  getClaudeCliVersion: () => 'synthetic',
}));
vi.mock('../src/state-file-publication.js', async (original) => {
  const actual = await original<typeof import('../src/state-file-publication.js')>();
  return { ...actual, publishStateFile: vi.fn(actual.publishStateFile), saveStateFile: vi.fn(actual.saveStateFile) };
});
import { spawn } from 'node-pty';
const writer = await vi.importActual<typeof import('../src/state-file-publication.js')>('../src/state-file-publication.js');
let root: string, file: string, store: StateStore;
const sessions: Session[] = [];
beforeEach(() => {
  vi.stubEnv('REVERIE_WORKER_SOCKET', '');
  root = fs.mkdtempSync(join(tmpdir(), 'provider-publication-'));
  file = join(root, 'state.json');
  store = new StateStore(file);
  transport.before = () => {};
  transport.exits.length = 0;
  vi.mocked(spawn).mockClear();
});
afterEach(async () => {
  vi.mocked(stateFile.publishStateFile).mockImplementation(writer.publishStateFile);
  vi.mocked(stateFile.saveStateFile).mockImplementation(writer.saveStateFile);
  for (const session of sessions.splice(0)) await session.stop(false);
  if (!store.statePublicationHeld) await store.saveNowAsync();
  fs.rmSync(root, { recursive: true, force: true });
  vi.restoreAllMocks();
  vi.unstubAllEnvs();
});
function session(extra: Partial<ConstructorParameters<typeof Session>[0]> = {}) {
  const result = new Session({
    workingDir: root,
    mode: 'shell',
    useMux: false,
    publicationStore: store,
    owner: 'original-owner',
    ...extra,
  });
  sessions.push(result);
  return result;
}
function disk() {
  return JSON.parse(fs.readFileSync(file, 'utf8')) as {
    sessions: Record<string, ReturnType<Session['toPersistedState']> & { __envOverrides?: Record<string, string> }>;
    [PROVIDER_LAUNCH_DISK_KEY]: {
      version: 1;
      kind: 'observed' | 'unconfirmed';
      rows: Record<string, ProviderLaunchIntent>;
    };
  };
}

it.each(['before', 'after'] as const)('refuses a direct launch after a temporary client left %s subscription during preparation', async when => {
  const original = session();
  const terminal = sessionTerminal(original);
  const prepare = vi.spyOn(original, 'applyFullAccessDefault').mockImplementationOnce(async () => {
    Object.assign(original, { ptyProcess: { pid: 123 } });
    if (when === 'after') terminal.bindClient('shell', terminal.clientSlot!);
    Object.assign(original, { ptyProcess: null });
    return false;
  });
  await expect(original.startInteractive()).rejects.toThrow('Session launch authorization changed');
  expect(prepare).toHaveBeenCalledOnce();
  expect(spawn).not.toHaveBeenCalled();
  expect(Object.hasOwn(store.getState(), PROVIDER_LAUNCH_DISK_KEY)).toBe(false);
});

it.each(['shell', 'interactive'] as const)('checks %s admission again after the dispatch notification', async kind => {
  const original = session({ mode: kind === 'shell' ? 'shell' : 'claude' });
  let allowed = true;
  original.once('workspaceHookGenerationChanged', () => { allowed = false; });
  const launch = kind === 'shell' ? original.startShell(() => allowed) : original.startInteractive(() => allowed);
  await expect(launch).rejects.toThrow();
  expect(allowed).toBe(false);
  expect(spawn).not.toHaveBeenCalled();
  expect(original.providerDispatchHeld).toBe(true);
  expect(disk()[PROVIDER_LAUNCH_DISK_KEY].rows[original.id].phase).toBe('dispatch-intent');
});

it('acknowledges the original intent and private full snapshot BEFORE the direct shell spawn', async () => {
  const original = session({ envOverrides: { CLAUDE_CONFIG_DIR: '/synthetic/original-account' } });
  transport.before = () => {
    expect(disk()[PROVIDER_LAUNCH_DISK_KEY].rows[original.id]).toMatchObject({
      version: 1,
      phase: 'dispatch-intent',
      sessionId: original.id,
      owner: 'original-owner',
      mode: 'shell',
      transport: 'local-pty',
    });
    expect(disk().sessions[original.id].__envOverrides).toEqual({ CLAUDE_CONFIG_DIR: '/synthetic/original-account' });
  };
  await original.startShell();
  expect(spawn).toHaveBeenCalledOnce();
  expect(Object.hasOwn(store.getState(), PROVIDER_LAUNCH_DISK_KEY)).toBe(false);
  expect(Object.hasOwn(original.toState(), '__envOverrides')).toBe(false);
});

it('keeps a deleted public row denied on reload and refuses a new same-SID object or false flags', async () => {
  const original = session();
  await original.startShell();
  const intent = disk()[PROVIDER_LAUNCH_DISK_KEY];
  store.removeSession(original.id);
  store.reset();
  await store.saveNowAsync();
  expect(disk()[PROVIDER_LAUNCH_DISK_KEY]).toEqual(intent);
  expect(disk().sessions[original.id]).toBeUndefined();
  const restoredStore = new StateStore(file);
  const successor = session({ id: original.id, publicationStore: restoredStore, providerDispatchHeld: false });
  expect(successor.providerDispatchHeld).toBe(true);
  await expect(successor.startShell()).rejects.toBeInstanceOf(ProviderDispatchUnconfirmedError);
  expect(spawn).toHaveBeenCalledOnce();
  expect(Object.hasOwn(restoredStore.getState(), PROVIDER_LAUNCH_DISK_KEY)).toBe(false);
});

it('checks the original owner at queue execution rather than before an older write completes', async () => {
  let entered!: () => void, release!: () => void;
  const arrived = new Promise<void>((resolve) => {
    entered = resolve;
  });
  const held = new Promise<void>((resolve) => {
    release = resolve;
  });
  vi.mocked(stateFile.saveStateFile).mockImplementationOnce(async (...args) => {
    entered();
    await held;
    return writer.saveStateFile(...args);
  });
  store.setConfig({ maxConcurrentSessions: 8 });
  const older = store.saveNowAsync();
  await arrived;
  const original = session();
  let enqueue!: () => void;
  const queued = new Promise<void>((resolve) => {
    enqueue = resolve;
  });
  const port = store as unknown as {
    commitProviderLaunch(s: Session, o: ProviderLaunchPublication, r: ProviderLaunchIntent): Promise<object>;
  };
  const commit = port.commitProviderLaunch.bind(store);
  vi.spyOn(port, 'commitProviderLaunch').mockImplementationOnce((...args) => {
    const pending = commit(...args);
    enqueue();
    return pending;
  });
  const start = original.startShell();
  try {
    await Promise.race([queued, start.then(() => {
      throw new Error('Shell returned before its publication entered the queue');
    })]);
    original.owner = 'replacement-owner';
  } finally {
    release();
  }
  await Promise.all([
    older,
    expect(start).rejects.toThrow('Original provider launch configuration or authority changed'),
  ]);
  expect(spawn).not.toHaveBeenCalled();
  expect(disk()[PROVIDER_LAUNCH_DISK_KEY].rows[original.id]).toBeUndefined();
  expect(original.providerDispatchHeld).toBe(false);

  await original.startShell();
  expect(spawn).toHaveBeenCalledOnce();
  expect(disk()[PROVIDER_LAUNCH_DISK_KEY].rows[original.id].owner).toBe('replacement-owner');
});

it('does not dispatch when a staged launch environment changes and returns to its original value', async () => {
  const original = session({ envOverrides: { FIXTURE_LAUNCH_SETTING: 'first' } });
  const actualStage = store.stageProviderLaunch.bind(store);
  const stage = vi.spyOn(store, 'stageProviderLaunch').mockImplementationOnce((subject, source) => {
    const operation = actualStage(subject, source);
    expect(source.current()).toBe(true);
    subject.mergeLaunchEnvironment({ FIXTURE_LAUNCH_SETTING: 'replacement' });
    subject.mergeLaunchEnvironment({ FIXTURE_LAUNCH_SETTING: 'first' });
    return operation;
  });
  await expect(original.startShell()).rejects.toThrow('Original provider launch configuration or authority changed');
  expect(stage).toHaveBeenCalledOnce();
  expect(spawn).not.toHaveBeenCalled();
  expect(original.providerDispatchHeld).toBe(false);
});

it.each(['rename-reply', 'directory-close'] as const)(
  'never dispatches or refunds an uncertain %s acknowledgement',
  async (fault) => {
    const original = session();
    vi.mocked(stateFile.publishStateFile).mockImplementationOnce((...args) => {
      writer.publishStateFile(...args);
      throw new StateFileWriteError(true, new Error('synthetic ' + fault));
    });
    await expect(original.startShell()).rejects.toBeInstanceOf(ProviderDispatchUnconfirmedError);
    expect(store.statePublicationHeld).toBe(true);
    expect(spawn).not.toHaveBeenCalled();
    const before = fs.readFileSync(file, 'utf8');
    expect(disk()[PROVIDER_LAUNCH_DISK_KEY].rows[original.id].phase).toBe('dispatch-intent');
    await expect(store.saveNowAsync()).rejects.toBeInstanceOf(StatePublicationUnconfirmedError);
    expect(fs.readFileSync(file, 'utf8')).toBe(before);
    const successor = session({ id: original.id, publicationStore: new StateStore(file) });
    expect(successor.providerDispatchHeld).toBe(true);
  }
);

it.each(['sync', 'async'] as const)(
  'a failing logger cannot replace an ambiguous ordinary %s writer fence',
  async (kind) => {
    const original = session();
    await original.startShell();
    for (const exit of transport.exits.splice(0)) exit({ exitCode: 0 });
    const rows = disk()[PROVIDER_LAUNCH_DISK_KEY];
    const fault = new Error('synthetic lost ordinary rename acknowledgement');
    vi.spyOn(console, 'error').mockImplementation(() => {
      throw new Error('synthetic logger failed');
    });
    store.setConfig({ maxConcurrentSessions: 7 });
    if (kind === 'sync') {
      vi.mocked(stateFile.publishStateFile).mockImplementationOnce((...args) => {
        writer.publishStateFile(...args);
        throw new StateFileWriteError(true, fault);
      });
      expect(() => store.saveNow()).toThrow(StatePublicationUnconfirmedError);
    } else {
      vi.mocked(stateFile.saveStateFile).mockImplementationOnce(async (...args) => {
        await writer.saveStateFile(...args);
        throw new StateFileWriteError(true, fault);
      });
      await expect(store.saveNowAsync()).rejects.toBeInstanceOf(StatePublicationUnconfirmedError);
    }
    expect(store.statePublicationHeld).toBe(true);
    expect(disk()[PROVIDER_LAUNCH_DISK_KEY]).toEqual(rows);
    await expect(store.saveNowAsync()).rejects.toMatchObject({ code: 'STATE_PUBLICATION_UNCONFIRMED' });
    const retained = await store.saveNowAsync().catch((error: unknown) => error);
    expect((retained as StatePublicationUnconfirmedError).getPrivateEvidenceForReconciliation()).toMatchObject({
      error: fault,
    });
    expect(spawn).toHaveBeenCalledOnce();
  }
);

it('uses the SAME acknowledged UUID and original native endpoint, without changing viewer or protected selectors', async () => {
  vi.stubEnv('REVERIE_WORKER_SOCKET', '/synthetic/original-broker');
  const original = session();
  const operation = store.stageProviderLaunch(original, {
    transport: 'native-ordinary',
    brokerSocket: process.env.REVERIE_WORKER_SOCKET,
    current: () => original.owner === 'original-owner',
    snapshot: () => original.toPersistedState(),
  });
  const selection = operation.nativeSelection()!;
  const command = workerLaunchCommand('fixed-command', root, original.id, false, undefined, operation);
  expect(command).toContain(`--attempt-id '${selection.attemptId}'`);
  expect(command).toContain("REVERIE_WORKER_SOCKET='/synthetic/original-broker'");
  const pty = JSON.parse(operation.directPtyExecution('fixed-program', [], '{}', {})) as ProviderLaunchExecution;
  const [binary, args] = JSON.parse(pty.command) as [string, string[]];
  expect(binary).toBe('reverie-worker-exec');
  expect(args.slice(0, 2)).toEqual(['--attempt-id', selection.attemptId]);
  expect(pty.environment).toEqual({ REVERIE_WORKER_SOCKET: '/synthetic/original-broker' });
  vi.stubEnv('REVERIE_WORKER_SOCKET', '');
  expect(() => workerLaunchCommand('fixed-command', root, original.id, false, undefined, operation))
    .toThrow('Original native launch endpoint is unavailable');
  expect(() => operation.directPtyExecution('fixed-program', [], '{}', {}))
    .toThrow('Original native launch endpoint is unavailable');
  vi.stubEnv('REVERIE_WORKER_SOCKET', '/synthetic/original-broker');
  const execution: ProviderLaunchExecution = {
    kind: 'mux',
    sessionId: original.id,
    owner: original.owner ?? null,
    mode: original.mode,
    command,
    cwd: root,
    environment: {},
  };
  await operation.prepare(original, execution);
  expect(disk()[PROVIDER_LAUNCH_DISK_KEY].rows[original.id].attemptId).toBe(selection.attemptId);
  operation.claim();
  operation.assertClaimed(original, execution);
  operation.settle(true);
  const next = store.stageProviderLaunch(original, {
    transport: 'native-ordinary',
    brokerSocket: process.env.REVERIE_WORKER_SOCKET,
    current: () => true,
    snapshot: () => original.toPersistedState(),
  });
  await expect(next.prepare(original, execution)).rejects.toThrow('unresolved');
  expect(workerLaunchCommand('fixed-command', root, original.id, true)).not.toContain('--attempt-id');
  expect(() => workerLaunchCommand('fixed-command', root, original.id, true, undefined, operation)).toThrow();
});

it('a prompt reserves the runtime before saving an intent and releases it after settlement', async () => {
  const original = session({ mode: 'claude' });
  const occupied: boolean[] = [];
  vi.mocked(stateFile.publishStateFile).mockImplementationOnce((...args) => {
    occupied.push(runtimeSwitches.has(original.id));
    return writer.publishStateFile(...args);
  });
  transport.before = () => {
    occupied.push(runtimeSwitches.has(original.id));
  };
  const result = original.runPrompt('synthetic prompt');
  try {
    await vi.waitFor(() => expect(transport.exits).toHaveLength(1));
    occupied.push(runtimeSwitches.has(original.id));
  } finally {
    for (const exit of transport.exits) exit({ exitCode: 0 });
    await result;
  }
  expect(occupied).toEqual([true, true, true]);
  expect(runtimeSwitches.has(original.id)).toBe(false);
});

it.each([
  ['attach-only viewer', '', '', true],
  ['new broker', '', '/synthetic/new.sock', false],
  ['removed broker', '/synthetic/selected.sock', '', false],
  ['replacement broker', '/synthetic/selected.sock', '/synthetic/new.sock', false],
] as const)('rejects a prompt on a different provider path before fencing hooks (%s)', async (_case, before, current, viewer) => {
  vi.stubEnv('REVERIE_WORKER_SOCKET', before);
  const original = session({ mode: 'claude', workerAttachOnly: viewer });
  const epoch = original.workspaceHookEpoch;
  const stage = vi.spyOn(store, 'stageProviderLaunch').mockImplementation(() => {
    throw new Error('Unexpected launch publication');
  });
  vi.stubEnv('REVERIE_WORKER_SOCKET', current);
  const reason = viewer ? /attach-only worker/i : /original provider placement/i;
  await expect(original.runPrompt('synthetic prompt')).rejects.toThrow(reason);
  expect(stage).not.toHaveBeenCalled();
  expect(original.workspaceHookEpoch).toBe(epoch);
  expect(original.providerDispatchHeld).toBe(false);
  expect(runtimeSwitches.has(original.id)).toBe(false);
  expect(spawn).not.toHaveBeenCalled();
});

it('records a direct prompt on its real PTY even when the session prefers mux', async () => {
  const original = session({ mode: 'claude', useMux: true });
  const stage = vi.spyOn(store, 'stageProviderLaunch').mockImplementation(() => {
    throw new Error('Stop at publication');
  });
  await expect(original.runPrompt('synthetic prompt')).rejects.toThrow('Stop at publication');
  expect(stage).toHaveBeenCalledOnce();
  expect(stage.mock.calls[0]?.[1].transport).toBe('local-pty');
  expect(spawn).not.toHaveBeenCalled();
});

it('rejects an overlapping prompt before altering a launch receipt or spawning a child', async () => {
  const original = session({ mode: 'claude' });
  const release = runtimeSwitches.claim(original.id);
  expect(release).toBeTypeOf('function');
  const before = original.workspaceHookEpoch;
  transport.before = () => { throw new Error('unexpected physical dispatch'); };
  try {
    await expect(original.runPrompt('synthetic prompt')).rejects.toThrow('Session is busy');
    expect(spawn).not.toHaveBeenCalled();
    expect(original.workspaceHookEpoch).toBe(before);
    expect(original.providerDispatchHeld).toBe(false);
    expect(store.getState().sessions[original.id]).toBeUndefined();
    expect(runtimeSwitches.has(original.id)).toBe(true);
  } finally {
    release?.();
  }
});

it('gives bare runPrompt the same before-effect receipt', async () => {
  const original = session({ mode: 'claude' });
  const log = vi.spyOn(console, 'log').mockImplementation(() => {});
  let entered!: () => void;
  const spawned = new Promise<void>((resolve) => {
    entered = resolve;
  });
  transport.before = () => {
    expect(disk()[PROVIDER_LAUNCH_DISK_KEY].rows[original.id]).toMatchObject({
      mode: 'claude',
      transport: 'local-pty',
    });
    entered();
  };
  const result = original.runPrompt('synthetic prompt').then(
    (value) => ({ value, error: undefined }),
    (error) => ({ value: undefined, error })
  );
  await Promise.race([
    spawned,
    result.then((outcome) => {
      throw new Error('Prompt ended before physical dispatch: ' + String(outcome.error));
    }),
  ]);
  expect(spawn).toHaveBeenCalledOnce();
  for (const exit of transport.exits) exit({ exitCode: 0 });
  const outcome = await result;
  expect(outcome.error).toBeUndefined();
  expect(inspect(log.mock.calls)).not.toContain('synthetic prompt');
});

it('withholds a one-shot PTY when its registration is replaced during publication', async () => {
  const original = session({ mode: 'claude' });
  const live = new LiveSessionMap().set(original.id, original);
  const admitted = live.captureRegistration(original);
  vi.mocked(stateFile.publishStateFile).mockImplementationOnce((...args) => {
    const result = writer.publishStateFile(...args);
    expect(live.delete(original.id)).toBe(true);
    live.set(original.id, original);
    return result;
  });

  await expect(original.runPrompt('synthetic prompt', { admitted })).rejects.toBeInstanceOf(
    ProviderDispatchUnconfirmedError
  );
  expect(admitted()).toBe(false);
  expect(live.get(original.id)).toBe(original);
  expect(runtimeSwitches.has(original.id)).toBe(false);
  expect(spawn).not.toHaveBeenCalled();
  expect(disk()[PROVIDER_LAUNCH_DISK_KEY].rows[original.id].phase).toBe('dispatch-intent');
});

it('keeps observing the original prompt child when the broker changes during spawn', async () => {
  vi.stubEnv('REVERIE_WORKER_SOCKET', '/synthetic/original-broker');
  const original = session({ mode: 'claude' });
  transport.before = () => vi.stubEnv('REVERIE_WORKER_SOCKET', '/synthetic/replacement-broker');

  await expect(original.runPrompt('synthetic prompt')).rejects.toBeInstanceOf(ProviderDispatchUnconfirmedError);
  expect(spawn).toHaveBeenCalledOnce();
  expect(original.providerDispatchHeld).toBe(true);
  expect(original.pid).not.toBeNull();
  expect(transport.exits).toHaveLength(1);
  for (const exit of transport.exits) exit({ exitCode: 0 });
  expect(original.pid).toBeNull();
  expect(original.providerDispatchHeld).toBe(true);
});

function plan(original: Session) {
  return {
    subject: original,
    transport: 'local-pty' as const,
    current: () => true,
    snapshot: () => original.toPersistedState(),
  };
}
function execution(original: Session): ProviderLaunchExecution {
  return {
    kind: 'pty',
    sessionId: original.id,
    owner: original.owner ?? null,
    mode: original.mode,
    command: 'synthetic-exact-command',
    cwd: root,
    environment: {},
  };
}
it.each(['noop', 'counterfeit'] as const)(
  'a public staging factory with %s writer cannot arm any provider effect',
  async (kind) => {
    const original = session();
    let called = 0;
    const operation = stageProviderLaunch(plan(original), async () => {
      called++;
      return kind === 'noop' ? undefined : Object.freeze({});
    });
    await expect(operation.prepare(original, execution(original))).rejects.toThrow('Canonical durable');
    expect(called).toBe(1);
    expect(() => operation.claim()).toThrow();
    expect(() => operation.assertClaimed(original, execution(original))).toThrow();
    expect(fs.existsSync(file)).toBe(false);
    expect(spawn).not.toHaveBeenCalled();
  }
);
it.each(['acknowledge', 'retireUnused', 'retireStopped'] as const)(
  'a writer admission and a bare boolean cannot %s a provider launch',
  (method) => {
    const original = session();
    const launch = original.createProviderLaunch('local-pty');
    const wire = JSON.stringify(execution(original));
    launch.checkPrepare(true, wire);
    launch.prepare(true, wire);
    const writer = new (nativeOffice().OfficeMainStatePublication)(file);
    writer.open('{}');
    launch.admitWriter(true, true, writer);
    // The original session is current, but no file has been published.
    if (method === 'acknowledge') expect(() => launch.acknowledge(true)).toThrow();
    else expect(Reflect.has(launch, method)).toBe(false);
    expect(() => launch.checkArmed()).toThrow();
    expect(launch.claimed).toBe(false);
    expect(fs.existsSync(file)).toBe(false);
    expect(spawn).not.toHaveBeenCalled();
  }
);
function publishedLaunch(transport: 'local-pty' | 'native-ordinary' = 'local-pty') {
  const original = session();
  const sessionId = original.id;
  const native = nativeOffice();
  const publication = new native.OfficeMainStatePublication(file);
  const base = '{"sessions":{}}';
  publication.open(base);
  const launch = original.createProviderLaunch(transport);
  const intent = launch.prepare(true, JSON.stringify(execution(original)));
  const admission = launch.admitWriter(true, true, publication);
  const snapshot = JSON.stringify(original.toPersistedState());
  publication.stageChecked();
  const { ticket, attempted } = publication.submitLaunch(admission, base, sessionId, snapshot);
  writer.publishStateFile(file, ticket, publication, () => {});
  publication.acknowledge(ticket);
  launch.acknowledge(true);
  expect(launch.acknowledgedUnused).toBe(true);
  return { publication, launch, sessionId, snapshot, attempted, intent };
}
it.each(['ordinary', 'config', 'watcher', 'plan-target', 'boxed-adoption'] as const)(
  '%s saves cannot drop, replace or hide a published launch denial',
  (purpose) => {
    const { publication, sessionId, attempted } = publishedLaunch('native-ordinary');
    const edited = { ...JSON.parse(attempted), unrelated: 'preserved' };
    const key = PROVIDER_LAUNCH_DISK_KEY;
    const history = edited[key];
    const absent = { ...edited };
    delete absent[key];
    const changed = { ...history.rows[sessionId], attemptId: '319b1f81-56b6-435b-91f1-b3b99d47ebb3' };
    if (purpose !== 'ordinary') publication.stageChecked();
    const submit = (base: string) => {
      if (purpose !== 'plan-target') return publication.submit(base, purpose);
      const { target, issued } = planTarget();
      return publication.submitPlanTarget(issued, base, JSON.stringify(target)).ticket;
    };
    for (const replacement of [
      absent,
      { ...edited, [key]: { ...history, rows: {} } },
      { ...edited, [key]: { ...history, rows: { [sessionId]: changed } } },
      { ...edited, [key]: { ...history, version: 99 } },
    ]) {
      expect(() => submit(JSON.stringify(replacement))).toThrow();
    }
    if (purpose === 'plan-target')
      expect(() => Reflect.apply(publication.submit, publication, [JSON.stringify(edited), purpose])).toThrow();
    const ticket = submit(JSON.stringify(edited));
    expect(ticket.acknowledged).toBe(false);
    expect(publication.rejectSubmission(false, ticket)).toBe(false);
    expect(disk()[key].rows[sessionId]).toEqual(history.rows[sessionId]);
  }
);
it('an ordinary rewrite cannot turn unconfirmed launch history into an empty observation', () => {
  const key = PROVIDER_LAUNCH_DISK_KEY;
  const state = { sessions: {}, [key]: { version: 1, kind: 'unconfirmed', rows: {} } };
  fs.writeFileSync(file, JSON.stringify(state));
  const publication = new (nativeOffice().OfficeMainStatePublication)(file);
  publication.open('{}');
  expect(() => publication.submit('{"sessions":{}}', 'ordinary')).toThrow();
  const saved = publication.submit(JSON.stringify(state), 'ordinary');
  expect(publication.rejectSubmission(false, saved)).toBe(false);
});
it.each(['retireUnused', 'retireStopped'] as const)(
  'a committed launch cannot %s on a boolean without publishing its removal',
  (method) => {
    const { launch, sessionId } = publishedLaunch();
    expect(Reflect.has(launch, method)).toBe(false);
    expect(launch.acknowledgedUnused).toBe(true);
    expect(launch.retiredStopped).toBe(false);
    expect(disk()[PROVIDER_LAUNCH_DISK_KEY].rows[sessionId].phase).toBe('dispatch-intent');
    expect(spawn).not.toHaveBeenCalled();
  }
);
it('only the original writer can retire its unused launch and only on final settlement', () => {
  const { publication, launch, sessionId, attempted, intent } = publishedLaunch();
  const other = new (nativeOffice().OfficeMainStatePublication)(file);
  other.open('{}');
  other.stageChecked();
  expect(() => other.submitUnused(launch, attempted, sessionId)).toThrow();
  publication.stageChecked();
  expect(() => publication.submitUnused(launch, attempted, sessionId, intent)).toThrow();
  expect(() => publication.submitUnused(launch, attempted, 'different')).toThrow();
  expect(() => publication.submitUnused(launch, '{"sessions":{}}', sessionId)).toThrow();
  const { ticket } = publication.submitUnused(launch, attempted, sessionId);
  expect(() => launch.claim(true)).toThrow();
  expect(() => publication.acknowledge(ticket)).toThrow();
  expect(ticket.acknowledged).toBe(false);
  writer.publishStateFile(file, ticket, publication, () => {});
  expect(launch.acknowledgedUnused).toBe(true);
  expect(() => other.acknowledge(ticket)).toThrow();
  expect(ticket.acknowledged).toBe(false);
  publication.acknowledge(ticket);
  expect(ticket.acknowledged).toBe(true);
  expect(launch.acknowledgedUnused).toBe(false);
  expect(() => launch.checkOpen()).toThrow('retired');
  expect(() => publication.acknowledge(ticket)).toThrow();
  expect(disk()[PROVIDER_LAUNCH_DISK_KEY].rows[sessionId]).toBeUndefined();
});

it('a refused unused retirement can retry without rearming the original launch', () => {
  const { publication, launch, sessionId, attempted } = publishedLaunch();
  publication.stageChecked();
  const first = publication.submitUnused(launch, attempted, sessionId);
  expect(() => writer.publishStateFile(file, first.ticket, publication, () => {
    throw new Error('stale guard');
  })).toThrow();
  expect(publication.rejectSubmission(false, first.ticket)).toBe(false);
  publication.declineChecked(performance.now());
  expect(launch.acknowledgedUnused).toBe(true);
  expect(() => launch.claim(true)).toThrow();
  expect(disk()[PROVIDER_LAUNCH_DISK_KEY].rows[sessionId].phase).toBe('dispatch-intent');
  publication.stageChecked();
  const retry = publication.submitUnused(launch, attempted, sessionId);
  writer.publishStateFile(file, retry.ticket, publication, () => {});
  publication.acknowledge(retry.ticket);
  expect(first.ticket.acknowledged).toBe(false);
  expect(retry.ticket.acknowledged).toBe(true);
  expect(launch.acknowledgedUnused).toBe(false);
});

it('a stopped write cannot swap the selected recovery for another with identical inputs', () => {
  const { publication, launch, sessionId, attempted, snapshot, intent } = publishedLaunch('native-ordinary');
  launch.claim(true);
  launch.settle(true);
  const selected = publication.selectStoppedRevision(sessionId, intent);
  const other = publication.selectStoppedRevision(sessionId, intent);
  publication.stageChecked(selected);
  expect(() => publication.submit(attempted, 'config')).toThrow();
  expect(() => publication.submitStopped(other, attempted, snapshot, launch)).toThrow();
  expect(launch.retiredStopped).toBe(false);
  const { ticket } = publication.submitStopped(selected, attempted, snapshot, launch);
  writer.publishStateFile(file, ticket, publication, () => {});
  publication.acknowledge(ticket);
  expect(launch.retiredStopped).toBe(true);
});

it('a live launch cannot be omitted to use recovery for a record loaded at startup', () => {
  const { publication, launch, sessionId, attempted, snapshot, intent } = publishedLaunch('native-ordinary');
  launch.claim(true);
  launch.settle(true);
  const recovery = publication.selectStoppedRevision(sessionId, intent);
  publication.stageChecked(recovery);
  expect(() => publication.submitStopped(recovery, attempted, snapshot)).toThrow();
  expect(launch.retiredStopped).toBe(false);
  const submitted = publication.submitStopped(recovery, attempted, snapshot, launch);
  writer.publishStateFile(file, submitted.ticket, publication, () => {});
  publication.acknowledge(submitted.ticket);
  expect(launch.retiredStopped).toBe(true);
});

it('a restarted writer can retire its loaded denial without claiming a live launch', () => {
  const { sessionId, attempted, snapshot, intent, launch } = publishedLaunch('native-ordinary');
  const restarted = new (nativeOffice().OfficeMainStatePublication)(file);
  restarted.open('{}');
  const recovery = restarted.selectStoppedRevision(sessionId, intent);
  restarted.stageChecked(recovery);
  expect(() => restarted.submitStopped(recovery, attempted, snapshot, launch)).toThrow();
  const { ticket } = restarted.submitStopped(recovery, attempted, snapshot);
  writer.publishStateFile(file, ticket, restarted, () => {});
  expect(ticket.acknowledged).toBe(false);
  restarted.acknowledge(ticket);
  expect(ticket.acknowledged).toBe(true);
  expect(disk()[PROVIDER_LAUNCH_DISK_KEY].rows[sessionId]).toBeUndefined();
  expect(launch.retiredStopped).toBe(false);
});

it('a lost stopped reply stays bound to the original session and retirement ticket', () => {
  const { publication, launch, sessionId, attempted, snapshot, intent } = publishedLaunch('native-ordinary');
  launch.claim(true);
  launch.settle(true);
  const recovery = publication.selectStoppedRevision(sessionId, intent);
  publication.stageChecked(recovery);
  const first = publication.submitStopped(recovery, attempted, snapshot, launch);
  writer.publishStateFile(file, first.ticket, publication, () => {});
  expect(launch.retiredStopped).toBe(false);
  expect(publication.rejectSubmission(true, first.ticket)).toBe(true);
  expect(() => publication.selectStoppedRevision('different', undefined, recovery)).toThrow();
  expect(() => publication.selectStoppedRevision(sessionId, undefined, recovery)).toThrow();
  const latest = publication.selectStoppedRevision(sessionId, intent, recovery);
  publication.stageChecked(latest);
  expect(() => publication.submitStopped(recovery, attempted, snapshot, launch)).toThrow();
  const retry = publication.submitStopped(latest, attempted, snapshot, launch);
  writer.publishStateFile(file, retry.ticket, publication, () => {});
  expect(() => publication.acknowledge(first.ticket)).toThrow();
  expect(launch.retiredStopped).toBe(false);
  publication.acknowledge(retry.ticket);
  expect(launch.retiredStopped).toBe(true);
  expect(publication.publicationHeld()).toBe(false);
  expect(disk()[PROVIDER_LAUNCH_DISK_KEY].rows[sessionId]).toBeUndefined();
  expect(first.ticket.acknowledged).toBe(false);
  expect(retry.ticket.acknowledged).toBe(true);
});

it('a provider write cannot be replayed through a second writer for the same file', () => {
  const original = session();
  const sessionId = original.id;
  const native = nativeOffice();
  const first = new native.OfficeMainStatePublication(file);
  const second = new native.OfficeMainStatePublication(file);
  const base = '{"sessions":{}}';
  first.open(base);
  second.open(base);
  const operation = original.createProviderLaunch('local-pty');
  operation.prepare(true, JSON.stringify(execution(original)));
  const admission = operation.admitWriter(true, true, first);
  const snapshot = JSON.stringify(original.toPersistedState());
  first.stageChecked();
  second.stageChecked();
  expect(() => second.submitLaunch(admission, base, sessionId, snapshot)).toThrow();
  expect(() => first.submitLaunch(admission, base, sessionId, snapshot)).toThrow();
  expect(() => operation.acknowledge(true)).toThrow();
  expect(() => operation.claim(true)).toThrow();
  expect(operation.acknowledgedUnused).toBe(false);
  expect(fs.existsSync(file)).toBe(false);
  expect(spawn).not.toHaveBeenCalled();
});
it('a genuine acknowledgement cannot be borrowed by another operation or consumed twice', async () => {
  const original = session();
  let captured: unknown;
  const port = store as unknown as {
    commitProviderLaunch(s: Session, o: ProviderLaunchPublication, r: ProviderLaunchIntent): Promise<object>;
  };
  const commit = port.commitProviderLaunch.bind(store);
  vi.spyOn(port, 'commitProviderLaunch').mockImplementation(async (...args) => {
    const ack = await commit(...args);
    captured = ack;
    return ack;
  });
  const first = store.stageProviderLaunch(original, {
    transport: 'local-pty',
    current: () => true,
    snapshot: () => original.toPersistedState(),
  });
  const actual = execution(original);
  await first.prepare(original, actual);
  const stolen = stageProviderLaunch(plan(original), async () => captured);
  await expect(stolen.prepare(original, actual)).rejects.toThrow('Canonical durable');
  first.claim();
  first.assertClaimed(original, actual);
  expect(() => first.claim()).toThrow();
  expect(spawn).not.toHaveBeenCalled();
});
it.each(['owner', 'runtime'] as const)('revokes provider execution after restoring the original %s', async (change) => {
  const original = session();
  const source = { transport: 'local-pty' as const, current: () => true, snapshot: () => original.toPersistedState() };
  const pending = store.stageProviderLaunch(original, source);
  await pending.prepare(original, execution(original));
  const before = disk()[PROVIDER_LAUNCH_DISK_KEY];
  replaceSelection(original, change);
  expect(() => pending.claim()).toThrow(/authority changed/);
  expect(pending.fenced).toBe(true);
  expect(pending.acknowledgedNeverClaimed(original)).toBe(true);
  expect(disk()[PROVIDER_LAUNCH_DISK_KEY]).toEqual(before);
  expect(spawn).not.toHaveBeenCalled();
});

function replaceSelection(original: Session, change: 'owner' | 'runtime'): void {
  if (change === 'owner') {
    const owner = original.owner;
    original.owner = 'temporary-owner';
    original.owner = owner;
  } else {
    const mode = original.mode;
    original.setMode('claude');
    original.setMode(mode);
  }
}

it.each(['owner', 'runtime'] as const)('revokes provider preparation after restoring the original %s', async (change) => {
  const original = session();
  const source = { transport: 'local-pty' as const, current: () => true, snapshot: () => original.toPersistedState() };
  const stale = store.stageProviderLaunch(original, source);
  replaceSelection(original, change);
  await expect(stale.prepare(original, execution(original))).rejects.toThrow(/authority changed/);
  expect(stale.fenced).toBe(false);
  expect(fs.existsSync(file)).toBe(false);
  const fresh = store.stageProviderLaunch(original, source);
  await fresh.prepare(original, execution(original));
  fresh.claim();
  fresh.assertClaimed(original, execution(original));
  expect(spawn).not.toHaveBeenCalled();
});

it.each(['owner', 'runtime'] as const)('revokes provider dispatch after restoring the original %s', async (change) => {
  const original = session();
  const pending = store.stageProviderLaunch(original, {
    transport: 'local-pty', current: () => true, snapshot: () => original.toPersistedState(),
  });
  await pending.prepare(original, execution(original));
  pending.claim();
  replaceSelection(original, change);
  expect(() => pending.assertClaimed(original, execution(original))).toThrow(/authority changed/);
  pending.settle(true);
  expect(pending.permitsNextLocal(original)).toBe(false);
  expect(pending.acknowledgedNeverClaimed(original)).toBe(false);
  expect(spawn).not.toHaveBeenCalled();
});

it('keeps a refusal before preparation terminal without inventing uncertain dispatch', async () => {
  const original = session();
  const source = { transport: 'local-pty' as const, current: () => true, snapshot: () => original.toPersistedState() };
  const refused = store.stageProviderLaunch(original, source);
  refused.settle(false);
  expect(refused.fenced).toBe(false);
  expect(() => refused.claim()).toThrow();
  expect(() => refused.assertCurrent()).toThrow();
  await expect(refused.prepare(original, execution(original))).rejects.toThrow();
  expect(refused.fenced).toBe(false);
  expect(fs.existsSync(file)).toBe(false);
  const next = store.stageProviderLaunch(original, source);
  await next.prepare(original, execution(original));
  next.claim();
  next.assertClaimed(original, execution(original));
  expect(spawn).not.toHaveBeenCalled();
});
it('never turns a prepared but unclaimed intent into a pre-preparation refusal', async () => {
  const original = session();
  const source = { transport: 'local-pty' as const, current: () => true, snapshot: () => original.toPersistedState() };
  const prepared = store.stageProviderLaunch(original, source);
  await prepared.prepare(original, execution(original));
  prepared.settle(false);
  expect(prepared.fenced).toBe(true);
  expect(() => prepared.claim()).toThrow();
  const next = store.stageProviderLaunch(original, source);
  await expect(next.prepare(original, execution(original))).rejects.toThrow('earlier provider launch intent');
  expect(spawn).not.toHaveBeenCalled();
});
it.each([{ value: ['local-pty'] }, { value: null }, { value: 0 }, { value: false }, { value: {} }])(
  'rejects non-string transport $value without coercing saved data',
  async ({ value: transportValue }) => {
    const original = session();
    await original.startShell();
    const history = disk()[PROVIDER_LAUNCH_DISK_KEY];
    const rows = history.rows;
    expect(() =>
      decodeProviderLaunchHistory({
        ...history, rows: { ...rows, [original.id]: { ...rows[original.id], transport: transportValue } },
      })
    ).toThrow();
  }
);
it('keeps pre-rename projections and consuming-close errors private under ordinary inspection and logging', async () => {
  const marker = 'PRIVATE_PROVIDER_STATE_' + Date.now();
  const original = session({ envOverrides: { CLAUDE_CONFIG_DIR: marker } });
  vi.mocked(stateFile.publishStateFile).mockImplementationOnce(() => {
    throw new StateFileWriteError(false, new Error('synthetic pre-rename failure'), [new Error('synthetic consuming close')]);
  });
  const operation = store.stageProviderLaunch(original, {
    transport: 'local-pty',
    current: () => true,
    snapshot: () => original.toPersistedState(),
  });
  const failure = await operation.prepare(original, execution(original)).catch((error: unknown) => error);
  expect(failure).toBeInstanceOf(AcknowledgedStateWriteError);
  const logs = vi.spyOn(console, 'error').mockImplementation(() => {});
  console.error(failure);
  expect(inspect(failure)).not.toContain(marker);
  expect(JSON.stringify(failure)).not.toContain(marker);
  expect(inspect(logs.mock.calls)).not.toContain(marker);
  expect(JSON.stringify((failure as AcknowledgedStateWriteError).getPrivateEvidenceForReconciliation())).toContain(
    marker
  );
  expect(spawn).not.toHaveBeenCalled();
});
it('an owner rewrite keeps the saved fields of retired features and drops private launch values', async () => {
  vi.spyOn(storeModule, 'getStore').mockReturnValue(store);
  const original = new Session({ workingDir: root, mode: 'shell' });
  sessions.push(original);
  const respawn = {
    enabled: true,
    idleTimeoutMs: 2345,
    updatePrompt: 'synthetic update',
    interStepDelayMs: 1000,
    sendClear: true,
    sendInit: true,
  };
  const saved = {
    respawnConfig: respawn,
    respawnEnabled: true,
    ralphEnabled: true,
    ralphAutoEnableDisabled: true,
    ralphCompletionPhrase: 'SYNTHETIC_DONE',
  };
  store.setSession(original.id, {
    ...original.toPersistedState(),
    ...saved,
    __envOverrides: { CLAUDE_CONFIG_DIR: 'stale-private' },
  } as ReturnType<Session['toState']>);
  store.setSessionFromOwner(original, original.toPersistedState());
  expect(store.getSession(original.id)).toMatchObject(saved);
  expect((store.getSession(original.id) as unknown as { __envOverrides?: unknown }).__envOverrides).toBeUndefined();
});

it.each(['shell', 'interactive', 'prompt'] as const)(
  'dispatches native direct %s only through A with the original UUID and endpoint',
  async (kind) => {
    vi.stubEnv('REVERIE_WORKER_SOCKET', '/synthetic/selected-native-broker');
    const proof = await prepareWorkspaceHooks(root, 'install', { scaffold: false, enabled: async () => true });
    const original = session({ mode: kind === 'shell' ? 'shell' : 'claude', workspaceHookPreparation: proof });
    let entered!: () => void;
    const reached = new Promise<void>((resolve) => {
      entered = resolve;
    });
    transport.before = () => {
      expect(disk()[PROVIDER_LAUNCH_DISK_KEY].rows[original.id].transport).toBe('native-ordinary');
      entered();
    };
    const started = (
      kind === 'shell'
        ? original.startShell()
        : kind === 'interactive'
          ? original.startInteractive()
          : original.runPrompt('synthetic')
    ).then(
      (value) => ({ value, error: undefined }),
      (error) => ({ value: undefined, error })
    );
    await Promise.race([
      reached,
      started.then((result) => {
        throw new Error('Start ended before native dispatch: ' + String(result.error));
      }),
    ]);
    const [binary, args, options] = vi.mocked(spawn).mock.calls[0];
    expect(binary).toBe('reverie-worker-exec');
    expect(args).toEqual(
      expect.arrayContaining([
        '--attempt-id',
        disk()[PROVIDER_LAUNCH_DISK_KEY].rows[original.id].attemptId,
        '--session-id',
        original.id,
      ])
    );
    expect(options?.env?.REVERIE_WORKER_SOCKET).toBe('/synthetic/selected-native-broker');
    if (kind === 'prompt') for (const exit of transport.exits) exit({ exitCode: 0 });
    const result = await started;
    if (kind !== 'prompt') expect(result.error).toBeInstanceOf(ProviderDispatchUnconfirmedError); // No mux/READY proof invented for a direct worker client.
    expect(spawn).toHaveBeenCalledOnce();
  }
);
it('an unavailable native executable never falls back to a website shell', async () => {
  vi.stubEnv('REVERIE_WORKER_SOCKET', '/synthetic/unavailable-broker');
  const original = session();
  vi.mocked(spawn).mockImplementationOnce(() => {
    throw new Error('synthetic unavailable worker client');
  });
  await expect(original.startShell()).rejects.toBeInstanceOf(ProviderDispatchUnconfirmedError);
  expect(spawn).toHaveBeenCalledOnce();
  expect(vi.mocked(spawn).mock.calls[0][0]).toBe('reverie-worker-exec');
  expect(original.providerDispatchHeld).toBe(true);
});
it.each(['same-owner', 'different-owner', 'same-sid'] as const)(
  'refuses borrowing a genuine B acknowledgement for A (%s)',
  async (relation) => {
    const a = session(),
      b = session({
        ...(relation === 'same-sid' ? { id: a.id } : {}),
        owner: relation === 'different-owner' ? 'other-owner' : a.owner,
      });
    const publication = store.stageProviderLaunch(b, {
      transport: 'local-pty',
      current: () => true,
      snapshot: () => b.toPersistedState(),
    });
    await publication.prepare(b, execution(b)); // A genuine canonical B file acknowledgement, not an invented receipt.
    const before = fs.readFileSync(file, 'utf8');
    const mux = new TmuxManager();
    await expect(
      mux.createSession({
        sessionId: a.id,
        workingDir: a.workingDir,
        mode: a.mode,
        owner: a.owner,
        providerLaunch: publication,
        providerSubject: a,
        onProviderDispatch: () => publication.claim(),
      })
    ).rejects.toThrow();
    expect(fs.readFileSync(file, 'utf8')).toBe(before);
    expect(mux.getSession(a.id)).toBeUndefined();
    expect(spawn).not.toHaveBeenCalled();
  }
);

it.each(['create', 'respawn'] as const)(
  'refuses SSH %s even when a container fallback is present',
  async (action) => {
    const original = session();
    const mux = new TmuxManager();
    const provider = vi.fn(),
      viewer = vi.fn();
    const options: CreateSessionOptions = {
      sessionId: original.id,
      workingDir: root,
      mode: 'shell',
      owner: original.owner,
      remote: {
        hostId: 'synthetic-remote',
        label: 'Synthetic',
        host: '192.0.2.1',
        username: 'synthetic',
        remotePath: '/work',
        owned: false,
      },
      docker: {
        hostId: 'synthetic-container',
        label: 'Synthetic',
        engine: 'docker',
        image: 'synthetic',
        containerName: 'synthetic',
        hostWorkspacePath: root,
        containerWorkdir: '/work',
        network: 'none',
        mountCredentials: false,
        hooksEnabled: false,
        resumeOnStart: false,
      },
      onProviderDispatch: provider,
      onViewerDispatch: viewer,
    };
    mux.registerSession({
      sessionId: original.id,
      muxName: 'reverie-synthetic',
      pid: 999_999_997,
      createdAt: Date.now(),
      workingDir: root,
      mode: 'shell',
      attached: false,
      owner: original.owner,
    });
    try {
      if (action === 'create') {
        await expect(mux.createSession(options)).rejects.toThrow('Remote SSH sessions are retired');
      } else {
        expect(await mux.respawnPane(options)).toBeNull();
      }
      expect(provider).not.toHaveBeenCalled();
      expect(viewer).not.toHaveBeenCalled();
      expect(fs.existsSync(file)).toBe(false);
    } finally {
      mux.destroy();
    }
  }
);

it.each(['same-row', 'replaced-row'] as const)(
  'holds the original respawn row while awaiting its real writer (%s)',
  async (kind) => {
    const panePid = 999_999_997;
    const original = session();
    const effects = fakeTmuxEffects(effect =>
      typeof effect === 'object' && 'panePid' in effect ? { pid: panePid } : undefined,
    );
    const mux = new TmuxManager(fakeTerminalOwner({ effects: effects.transport }));
    mux.registerSession({
      sessionId: original.id,
      muxName: `reverie-${original.id.slice(0, 8)}`,
      pid: panePid,
      createdAt: Date.now(),
      workingDir: root,
      mode: 'shell',
      attached: false,
      owner: original.owner,
    });
    const publication = store.stageProviderLaunch(original, {
      transport: 'local-mux',
      current: () => true,
      snapshot: () => original.toPersistedState(),
    });
    let entered!: () => void, release!: () => void;
    const arrived = new Promise<void>((resolve) => {
        entered = resolve;
      }),
      held = new Promise<void>((resolve) => {
        release = resolve;
      });
    vi.mocked(stateFile.saveStateFile).mockImplementationOnce(async (...args) => {
      entered();
      await held;
      return writer.saveStateFile(...args);
    });
    store.setConfig({ maxConcurrentSessions: 9 });
    const older = store.saveNowAsync();
    await arrived;
    const provider = vi.fn(() => publication.claim());
    let preparing!: () => void;
    const preparationEntered = new Promise<void>(resolve => { preparing = resolve; });
    const prepare = publication.prepare.bind(publication);
    vi.spyOn(publication, 'prepare').mockImplementation((...args) => {
      const result = prepare(...args);
      preparing();
      return result;
    });
    const options = { sessionId: original.id, workingDir: root, mode: 'shell' as const, owner: original.owner };
    const ordinary = mux.respawnPane({
      ...options,
      providerLaunch: publication,
      providerSubject: original,
      onProviderDispatch: provider,
    });
    try {
      await Promise.race([preparationEntered, ordinary.then(() => {
        throw new Error('Respawn returned before preparing its publication');
      })]);
      if (kind === 'replaced-row') {
        const successor = { ...mux.getSession(original.id)!, pid: 999_999_996 };
        mux.registerSession(successor);
        release();
        await older;
        expect(await ordinary).toBeNull();
        expect(provider).not.toHaveBeenCalled();
        expect(mux.getSession(original.id)).toBe(successor);
        expect(successor.pid).toBe(999_999_996);
        publication.settle(false);
        expect(publication.fenced).toBe(true);
        const restored = session({ id: original.id, publicationStore: new StateStore(file) });
        expect(restored.providerDispatchHeld).toBe(true);
        return;
      }
      await expect(mux.respawnPane(options)).rejects.toThrow('Another operation owns this terminal');
      expect(provider).not.toHaveBeenCalled();
      expect(fs.existsSync(file)).toBe(false);
      release();
      await older;
      expect(await ordinary).toBe(panePid);
      expect(provider).toHaveBeenCalledOnce();
      await expect(mux.respawnPane(options)).rejects.toThrow('Original acknowledged provider launch owner required');
    } finally {
      release();
      await Promise.allSettled([older, ordinary]);
      mux.destroy();
    }
  }
);

it.each(['structural', 'prototype', 'proxy', 'other-store'] as const)(
  'refuses a non-owning publication subject before getters or filesystem effects (%s)',
  (kind) => {
    const original = session();
    const getters = vi.fn(() => {
      throw new Error('Untrusted Session property accessed');
    });
    const structural = Object.defineProperty({}, 'id', { get: getters });
    const subject =
      kind === 'structural'
        ? structural
        : kind === 'prototype'
          ? Object.create(Session.prototype)
          : kind === 'proxy'
            ? new Proxy(original, {})
            : original;
    const target = kind === 'other-store' ? new StateStore(join(root, 'other-store.json')) : store;
    const source = {
      transport: 'local-pty' as const,
      current: () => true,
      snapshot: () => original.toPersistedState(),
    };
    expect(() => target.stageProviderLaunch(subject, source)).toThrow('Original Session state-store custody required');
    expect(() => target.providerLaunchHeldFor(subject)).toThrow('Original Session state-store custody required');
    expect(getters).not.toHaveBeenCalled();
    expect(fs.readdirSync(root)).toEqual([]);
    expect(spawn).not.toHaveBeenCalled();
  }
);

it('does not transfer a known-returned local continuation to a new principal', async () => {
  const original = session();
  await original.startShell();
  for (const exit of transport.exits.splice(0)) exit({ exitCode: 0 });
  const before = disk()[PROVIDER_LAUNCH_DISK_KEY];
  original.owner = 'successor-owner';
  await expect(original.startShell()).rejects.toBeInstanceOf(ProviderDispatchUnconfirmedError);
  expect(disk()[PROVIDER_LAUNCH_DISK_KEY]).toEqual(before);
  expect(spawn).toHaveBeenCalledOnce();
});

it('allows a same-owner explicit local mode change only through a new canonical acknowledgement', async () => {
  const original = session();
  await original.startShell();
  for (const exit of transport.exits.splice(0)) exit({ exitCode: 0 });
  const before = disk()[PROVIDER_LAUNCH_DISK_KEY].rows[original.id];
  original.setMode('claude');
  let entered!: () => void;
  const reached = new Promise<void>((resolve) => {
    entered = resolve;
  });
  transport.before = entered;
  const running = original.runPrompt('synthetic next local operation').then(
    (value) => ({ value, error: undefined }),
    (error) => ({ value: undefined, error })
  );
  await Promise.race([
    reached,
    running.then((result) => {
      throw result.error ?? new Error('Expected physical dispatch');
    }),
  ]);
  const after = disk()[PROVIDER_LAUNCH_DISK_KEY].rows[original.id];
  expect(after).toMatchObject({ owner: before.owner, mode: 'claude', transport: 'local-pty' });
  expect(after.attemptId).not.toBe(before.attemptId);
  for (const exit of transport.exits.splice(0)) exit({ exitCode: 0 });
  expect((await running).error).toBeUndefined();
  expect(spawn).toHaveBeenCalledTimes(2);
});

it('cannot erase the original denial by restoring an older backup without private rows', async () => {
  const prior = JSON.stringify(store.getState());
  const original = session();
  await original.startShell();
  for (const exit of transport.exits.splice(0)) exit({ exitCode: 0 });
  const before = disk()[PROVIDER_LAUNCH_DISK_KEY].rows[original.id];
  fs.writeFileSync(file + '.bak', prior);
  expect(store.recoverFromBackup()).toBe(true);
  await store.saveNowAsync();
  expect(disk()[PROVIDER_LAUNCH_DISK_KEY]).toEqual({
    version: 1,
    kind: 'unconfirmed',
    rows: { [original.id]: before },
  });
  await expect(original.startShell()).rejects.toThrow();
  const successor = session({ id: original.id, providerDispatchHeld: false });
  expect(successor.providerDispatchHeld).toBe(true);
  expect(spawn).toHaveBeenCalledOnce();
});

it('preserves a malformed private history as a durable denial without a public Session row', async () => {
  fs.writeFileSync(
    file,
    JSON.stringify({ ...store.getState(), [PROVIDER_LAUNCH_DISK_KEY]: { version: 1, kind: 'observed', rows: [] } })
  );
  const restored = new StateStore(file);
  const original = session({ publicationStore: restored });
  expect(original.providerDispatchHeld).toBe(true);
  restored.reset();
  expect(JSON.parse(fs.readFileSync(file, 'utf8'))[PROVIDER_LAUNCH_DISK_KEY]).toEqual({
    version: 1,
    kind: 'unconfirmed',
    rows: {},
  });
  // An ordinary subsequent replacement must preserve the denial too.
  restored.setConfig({ maxConcurrentSessions: 4 });
  await restored.saveNowAsync();
  expect(JSON.parse(fs.readFileSync(file, 'utf8'))[PROVIDER_LAUNCH_DISK_KEY]).toEqual({
    version: 1,
    kind: 'unconfirmed',
    rows: {},
  });
  expect(Object.hasOwn(restored.getState(), PROVIDER_LAUNCH_DISK_KEY)).toBe(false);
  await expect(original.startShell()).rejects.toBeInstanceOf(ProviderDispatchUnconfirmedError);
  expect(spawn).not.toHaveBeenCalled();
});

it('retains exactly the original local publication for its live Session lifetime', async () => {
  const fixture = fileURLToPath(new URL('./fixtures/provider-launch-lifetime.mts', import.meta.url));
  // The isolated V8 process loads the real Session graph with tsx before running the GC checks.
  const result = await promisify(execFile)(
    process.execPath,
    ['--expose-gc', '--experimental-test-module-mocks', '--import', 'tsx', fixture, root],
    { timeout: 45_000, maxBuffer: 64 * 1024, cwd: fileURLToPath(new URL('..', import.meta.url)) }
  );
  const line = result.stdout.trim().split('\n').at(-1);
  expect(JSON.parse(line!)).toEqual({
    retainedWhileLive: true,
    replacedLocalCollected: true,
    ownerCollected: true,
    successorDenied: true,
  });
}, 60_000);

it.each([
  'native',
  'options',
  'endpoint',
  'owner',
  'owner-aba',
  'same-owner',
  'storage',
  'busy-create',
  'create-late-row',
  'create-emit-row',
  'attach-unavailable',
  'respawn',
  'respawn-create',
  'respawn-row-entry',
  'respawn-row-write',
  'respawn-row-notify',
])('joins actual production mux dispatch and durable original ownership (%s)', async (scenario) => {
  const fixture = fileURLToPath(new URL('./fixtures/provider-launch-mux.mts', import.meta.url));
  const result = await promisify(execFile)(
    process.execPath,
    ['--experimental-test-module-mocks', '--import', 'tsx', fixture, root, scenario],
    { timeout: 15_000, maxBuffer: 128 * 1024, cwd: fileURLToPath(new URL('..', import.meta.url)) }
  );
  const line = result.stdout.trim().split('\n').at(-1);
  expect(JSON.parse(line!)).toEqual({
    scenario,
    ok: true,
    production: true,
    effects: ['endpoint', 'owner', 'owner-aba', 'storage'].includes(scenario)
      ? 0
      : scenario === 'respawn'
        ? 3
        : scenario === 'respawn-create'
          ? 4
          : 2,
  });
});

it('retains an armed unused publication independently of expired dispatch authority and denies a foreign Session', async () => {
  const original = session();
  let current = true;
  const operation = store.stageProviderLaunch(original, {
    transport: 'native-ordinary',
    brokerSocket: '/synthetic/original-broker',
    current: () => current,
    snapshot: () => original.toPersistedState(),
  });
  const execution: ProviderLaunchExecution = {
    kind: 'pty',
    sessionId: original.id,
    owner: original.owner ?? null,
    mode: original.mode,
    command: 'fixed',
    cwd: root,
    environment: {},
  };
  await operation.prepare(original, execution);
  const retained = original.captureEmployeeRecoveryRetention();
  expect(retained()).toBe(true);
  current = false;
  expect(() => operation.claim()).toThrow();
  expect(retained()).toBe(true);
  expect(store.providerLaunchHeldFor(session({ id: original.id }))).toBe(true);
  expect(store.captureProviderLaunchRetention(session({ id: original.id }))()).toBe(false);
  await expect(
    store
      .stageProviderLaunch(original, {
        transport: 'local-pty',
        current: () => true,
        snapshot: () => original.toPersistedState(),
      })
      .prepare(original, execution)
  ).rejects.toThrow('unresolved');
  // A second staged object cannot replace the strongly held, already armed original.
  expect(retained()).toBe(true);
});

it('stable recovery custody survives the actual original PTY exit callback but not a later launch publication', async () => {
  const original = session();
  await original.startShell();
  const live = original.captureEmployeeRecoveryCurrent();
  const retained = original.captureEmployeeRecoveryRetention();
  expect(live()).toBe(true);
  expect(retained()).toBe(true);
  transport.exits.at(-1)!({ exitCode: 0 });
  expect(live()).toBe(false);
  expect(retained()).toBe(true);
  await original.startShell();
  expect(retained()).toBe(false);
  expect(spawn).toHaveBeenCalledTimes(2);
});
it.each(['owner', 'runtime'] as const)('keeps recovery revoked after restoring the original %s', (change) => {
  const original = session();
  const loaded = original.captureEmployeeRecoveryLoadedRetention();
  const read = original.captureEmployeeRecoveryReadRetention();
  expect(loaded() && read()).toBe(true);
  replaceSelection(original, change);
  expect(loaded()).toBe(false);
  expect(read()).toBe(false);
  expect(original.captureEmployeeRecoveryLoadedRetention()()).toBe(true);
});

it.each(['owner', 'runtime'] as const)('revokes live recovery when the original %s returns', (change) => {
  const original = session();
  store.stageProviderLaunch(original, {
    transport: 'local-pty',
    current: () => true,
    snapshot: () => original.toPersistedState(),
  });
  const live = original.captureEmployeeRecoveryRetention();
  const read = original.captureEmployeeRecoveryReadRetention();
  expect(live() && read()).toBe(true);
  replaceSelection(original, change);
  expect(live()).toBe(false);
  expect(read()).toBe(false);
  expect(original.captureEmployeeRecoveryRetention()()).toBe(true);
});

it('cannot restore a superseded stage and revive a stale recovery selection', async () => {
  const original = session();
  const source = { transport: 'local-pty' as const, current: () => true, snapshot: () => original.toPersistedState() };
  const stale = store.stageProviderLaunch(original, source);
  const retained = original.captureEmployeeRecoveryRetention();
  const next = store.stageProviderLaunch(original, source);
  expect(retained()).toBe(false);
  expect(() => Session.retainProviderLaunchPublication(original, store, stale)).toThrow();
  expect(retained()).toBe(false);
  expect(Session.ownsPendingProviderLaunch(original, store, next)).toBe(true);
  await next.prepare(original, execution(original));
  expect(next.acknowledgedNeverClaimed(original)).toBe(true);
});

it('a public staging factory cannot replace the original Session pending slot', () => {
  const original = session();
  const forged = stageProviderLaunch(
    {
      subject: original,
      transport: 'native-ordinary',
      current: () => true,
      snapshot: () => original.toPersistedState(),
    },
    async () => {}
  );
  expect(() => Session.retainProviderLaunchPublication(original, store, forged)).toThrow('custody');
});

it('a queued superseded stage cannot publish after a newer original stage owns pending custody', async () => {
  const original = session();
  const source = { transport: 'local-pty' as const, current: () => true, snapshot: () => original.toPersistedState() };
  const old = store.stageProviderLaunch(original, source);
  const execution: ProviderLaunchExecution = {
    kind: 'pty',
    sessionId: original.id,
    owner: original.owner ?? null,
    mode: original.mode,
    command: 'fixed',
    cwd: root,
    environment: {},
  };
  const first = old.prepare(original, execution);
  const next = store.stageProviderLaunch(original, source);
  await expect(first).rejects.toThrow('unresolved');
  await next.prepare(original, execution);
  expect(store.providerLaunchHeldFor(original)).toBe(false);
  const retained = original.captureEmployeeRecoveryRetention();
  expect(retained()).toBe(true);
});
