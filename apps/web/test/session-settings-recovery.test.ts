/**
 * @fileoverview The settings a user puts on a session survive a Reverie restart.
 *
 * `restoreMuxSessions()` (server.ts) rebuilds a Session around a surviving tmux pane from
 * `state.json`, and the same restore plan applies to a reboot restore. A
 * setting one of them forgets is silently reset on the next persist, which writes `toState()`
 * wholesale. Found live: after a restart a session came back with its name, auto-clear and
 * auto-compact but with its tab colour, pin and image watcher gone.
 *
 * The runtime fixture in owner-stop-restore-production.test.ts also exercises
 * settings installation before the surviving pane's listeners attach.
 */
import { describe, expect, it, vi } from 'vitest';
import { Session } from '../src/session.js';
import { rebootSessionConfig } from '../src/rust-front/session-restore.js';
import { survivingPaneConfig } from './helpers/surviving-pane.js';
import { WebServer } from '../src/web/server.js';
import { sessionTerminal } from './helpers/session-terminal.js';

describe('restoreMuxSessions() hands back every persisted user setting', () => {
  it('preserves the saved name and name source on either recovery path', () => {
    const saved = new Session({ workingDir: '/tmp', mode: 'shell', name: 'w8-case', nameSource: 'manual' }).toState();
    const mux = {
      sessionId: saved.id, muxName: 'reverie-original', pid: 42, attached: false, createdAt: saved.createdAt,
      workingDir: saved.workingDir, mode: saved.mode, name: 'old tmux name',
    };
    expect(survivingPaneConfig(mux, saved)).toMatchObject({ name: 'w8-case', nameSource: 'manual' });
    expect(rebootSessionConfig(saved)).toMatchObject({ name: 'w8-case', nameSource: 'manual' });
  });

  it('restores the accepted snapshot in order and seeds the usage baseline once', async () => {
    const server = Object.create(WebServer.prototype) as WebServer;
    const session = new Session({ workingDir: '/tmp', mode: 'shell' });
    const saved = { ...session.toState(), pinned: true, pinnedAt: 123, color: 'red' as const,
      imageWatcherEnabled: true, flickerFilterEnabled: true, inputTokens: 9, outputTokens: 4,
      niceEnabled: true, niceValue: 27,
      autoCompactEnabled: true, autoCompactThreshold: 20_000, autoCompactPrompt: 'Keep the task context',
      autoClearEnabled: true, autoClearThreshold: 42_000,
      autoResumeEnabled: true, autoResumeAt: 1234 };
    const restore = server.preparePersistedSessionRestore(session, saved);
    expect(() => restore.afterSpawn()).toThrow('completion is not available');
    await restore.beforeSpawn();
    expect(session.imageWatcherEnabled).toBe(true);
    expect(session.niceConfig).toEqual({ enabled: true, niceValue: 19 });
    expect(session.inputTokens).toBe(0);
    expect(() => restore.afterSpawn()).toThrow('completion is not available');
    try {
      await session.startShell();
      restore.afterSpawn();
      expect(session.toState()).toMatchObject({
        pinned: true, pinnedAt: 123, color: 'red', flickerFilterEnabled: true,
        autoCompactEnabled: true, autoCompactThreshold: 20_000, autoCompactPrompt: 'Keep the task context',
        autoClearEnabled: true, autoClearThreshold: 42_000,
        inputTokens: 9, outputTokens: 4, autoResumeEnabled: true,
      });
      expect(session.autoResumeAt).toBeNull();
      expect(session.pendingDailyUsage ?? null).toBeNull();
      expect(() => restore.afterSpawn()).toThrow('completion is not available');
    } finally {
      await session.stop();
    }
  });

  it('publishes a surviving pane resume schedule with usage and presentation already restored', async () => {
    const session = new Session({ workingDir: '/tmp', mode: 'shell' });
    const server = Object.create(WebServer.prototype) as WebServer;
    const observed = vi.fn();
    session.on('limitPauseScheduled', () => observed(session.toState()));
    const saved = { ...session.toState(), autoResumeEnabled: true, autoResumeAt: Date.now() + 60_000,
      color: 'blue' as const, inputTokens: 19, pinned: true, pinnedAt: 42 };
    const restore = server.preparePersistedSessionRestore(session, saved, { target: 'surviving-pane' });
    try {
      await restore.beforeSpawn();
      restore.afterSpawn();
      expect(observed).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({
        inputTokens: 19, color: 'blue', pinned: true, pinnedAt: 42, autoResumeAt: saved.autoResumeAt,
      }));
    } finally {
      await session.stop();
    }
  });

  it('keeps the previously accepted counters and baseline if saved usage is invalid', async () => {
    const server = Object.create(WebServer.prototype) as WebServer;
    const session = new Session({ workingDir: '/tmp', mode: 'shell' });
    const initial = server.preparePersistedSessionRestore(session, {
      ...session.toState(), inputTokens: 20, outputTokens: 4, totalCost: 0.5,
    }, { target: 'surviving-pane' });
    await initial.beforeSpawn();
    initial.afterSpawn();
    const saved = { ...session.toState(), inputTokens: 400_000, outputTokens: 150_000, totalCost: 1 };
    const restore = server.preparePersistedSessionRestore(session, saved, { target: 'surviving-pane' });
    await restore.beforeSpawn();
    restore.afterSpawn();
    const state = session.toState();
    expect(state).toMatchObject({ inputTokens: 20, outputTokens: 4, totalCost: 0.5 });
    expect(session.pendingDailyUsage ?? null).toBeNull();
    expect(Object.keys(state).filter(key => ['totalCost', 'inputTokens', 'outputTokens'].includes(key)))
      .toEqual(['totalCost', 'inputTokens', 'outputTokens']);
  });

  it('withholds settings when the original session changes during model preparation', async () => {
    const session = new Session({ workingDir: '/tmp', mode: 'shell' });
    let current = true;
    const rebuild = vi.fn(async () => { current = false; return {}; });
    const server = Object.assign(Object.create(WebServer.prototype) as WebServer, { _rebuildCustomModelEnv: rebuild });
    const saved = { ...session.toState(), imageWatcherEnabled: true, __customModel: {
      endpointId: 'synthetic-endpoint', modelId: 'fixture-model', label: 'Fixture', envKeys: [],
    } };
    const restore = server.preparePersistedSessionRestore(session, saved, { assertCurrent: () => {
      if (!current) throw new Error('original pane changed');
    } });
    await expect(restore.beforeSpawn()).rejects.toThrow('original pane changed');
    expect(session.customModel).toBeUndefined();
    expect(session.imageWatcherEnabled).toBe(false);
    current = true;
    expect(() => restore.afterSpawn()).toThrow('completion is not available');
  });

  it('revokes model preparation when ownership leaves and returns before the endpoint read finishes', async () => {
    const session = new Session({ workingDir: '/tmp', mode: 'shell', owner: 'first' });
    const write = vi.fn();
    const rebuild = vi.fn(async (_session: unknown, _saved: unknown, assertCurrent: () => void) => {
      session.owner = 'next';
      session.owner = 'first';
      assertCurrent();
      write();
      return { CLAUDE_CODE_FIXTURE: 'obsolete' };
    });
    const server = Object.assign(Object.create(WebServer.prototype) as WebServer, { _rebuildCustomModelEnv: rebuild });
    const restore = server.preparePersistedSessionRestore(session, {
      ...session.toState(), imageWatcherEnabled: true,
      __customModel: { endpointId: 'endpoint', modelId: 'model', envKeys: ['CLAUDE_CODE_FIXTURE'] },
    }, { target: 'surviving-pane' });
    await expect(restore.beforeSpawn()).rejects.toThrow('The original session changed during restore');
    expect(write).not.toHaveBeenCalled();
    expect(session.customModel).toBeUndefined();
    expect(session.imageWatcherEnabled).toBe(false);
    expect(() => restore.afterSpawn()).toThrow('The original session changed during restore');
  });

  it.each(['surviving-pane', 'launch'] as const)(
    'preserves a pending %s restore when replacement settings belong to another session or owner',
    async target => {
      const session = new Session({ workingDir: '/tmp', mode: 'shell', owner: 'original' });
      const server = Object.create(WebServer.prototype) as WebServer;
      const saved = { ...session.toState(), color: 'red' as const, inputTokens: 12, outputTokens: 1 };
      const current = server.preparePersistedSessionRestore(session, saved, { target });
      await current.beforeSpawn();
      for (const other of [{ id: 'other' }, { owner: 'other' }, { owner: undefined }]) {
        expect(() => server.preparePersistedSessionRestore(session, { ...saved, ...other }, { target }))
          .toThrow(/saved session/i);
      }
      if (target === 'launch') {
        const terminal = sessionTerminal(session);
        terminal.bindClient('shell', terminal.stageClient());
      }
      current.afterSpawn();
      expect(session.toState()).toMatchObject({ color: 'red', inputTokens: 12, outputTokens: 1 });
    }
  );

  it('revokes pending pane history after an ownership round trip and lets a fresh restore proceed', async () => {
    const session = new Session({ workingDir: '/tmp', mode: 'shell', owner: 'first' });
    const server = Object.create(WebServer.prototype) as WebServer;
    const saved = { ...session.toState(), color: 'red' as const, inputTokens: 67, outputTokens: 3 };
    const stale = server.preparePersistedSessionRestore(session, saved, { target: 'surviving-pane' });
    await stale.beforeSpawn();
    session.owner = undefined;
    session.owner = 'first';
    expect(() => stale.afterSpawn()).toThrow('The original session changed during restore');
    expect(session.inputTokens).toBe(0);
    const current = server.preparePersistedSessionRestore(session, saved, { target: 'surviving-pane' });
    session.owner = 'first';
    await current.beforeSpawn();
    current.afterSpawn();
    expect(session.toState()).toMatchObject({ color: 'red', inputTokens: 67, outputTokens: 3 });
  });

  it('rejects earlier pane history after a newer restore finishes on the same session', async () => {
    const session = new Session({ workingDir: '/tmp', mode: 'shell' });
    const server = Object.create(WebServer.prototype) as WebServer;
    const saved = { ...session.toState(), inputTokens: 5, outputTokens: 1 };
    const options = { target: 'surviving-pane' as const };
    const earlier = server.preparePersistedSessionRestore(session, { ...saved, color: 'red' }, options);
    await earlier.beforeSpawn();
    const later = server.preparePersistedSessionRestore(session, { ...saved, color: 'blue', inputTokens: 13 }, options);
    await later.beforeSpawn();
    later.afterSpawn();
    expect(() => earlier.afterSpawn()).toThrow('The original session changed during restore');
    expect(session.toState()).toMatchObject({ color: 'blue', inputTokens: 13 });
  });

  it('does not invoke endpoint injection after a launch environment change before preparation', async () => {
    const session = new Session({ workingDir: '/tmp', mode: 'shell' });
    const rebuild = vi.fn(async () => ({ CLAUDE_CODE_FIXTURE: 'old' }));
    const server = Object.assign(Object.create(WebServer.prototype) as WebServer, { _rebuildCustomModelEnv: rebuild });
    const restore = server.preparePersistedSessionRestore(session, {
      ...session.toState(), imageWatcherEnabled: true,
      __customModel: { endpointId: 'saved', modelId: 'model', envKeys: ['CLAUDE_CODE_FIXTURE'] },
    });
    expect(session.mergeLaunchEnvironment({ FIXTURE_LAUNCH_SETTING: 'current' })).toEqual(['FIXTURE_LAUNCH_SETTING']);
    await expect(restore.beforeSpawn()).rejects.toThrow('The original session changed during restore');
    expect(rebuild).not.toHaveBeenCalled();
    expect(session.imageWatcherEnabled).toBe(false);
    expect(session.getEnvOverridesForPersist()).toBeUndefined();
  });

  it.each(['launch', 'surviving-pane'] as const)(
    'rejects history after an unrelated client replaces the %s target',
    async target => {
      const session = new Session({ workingDir: '/tmp', mode: 'shell' });
      const server = Object.create(WebServer.prototype) as WebServer;
      const saved = { ...session.toState(), inputTokens: 12, outputTokens: 3 };
      const terminal = sessionTerminal(session);
      const restore = server.preparePersistedSessionRestore(session, saved, { target });
      await restore.beforeSpawn();
      if (target === 'launch') {
        const slot = terminal.stageClient();
        terminal.bindClient('shell', slot);
        terminal.clearClient(slot);
      }
      terminal.bindClient('shell', terminal.stageClient());
      expect(() => restore.afterSpawn()).toThrow(/original session changed|completion is not available/);
      expect(session.inputTokens).toBe(0);
      expect(session.outputTokens).toBe(0);

      const fresh = server.preparePersistedSessionRestore(session, saved, { target: 'surviving-pane' });
      await fresh.beforeSpawn();
      fresh.afterSpawn();
      expect(session.inputTokens).toBe(12);
      expect(session.outputTokens).toBe(3);
    },
  );

  it('rejects launch preparation after a client was installed and cleared during the wait', async () => {
    const session = new Session({ workingDir: '/tmp', mode: 'shell' });
    const server = Object.create(WebServer.prototype) as WebServer;
    const saved = { ...session.toState(), imageWatcherEnabled: true };
    const terminal = sessionTerminal(session);
    const restore = server.preparePersistedSessionRestore(session, saved, { target: 'launch' });
    const slot = terminal.stageClient();
    terminal.bindClient('shell', slot);
    terminal.clearClient(slot);
    await expect(restore.beforeSpawn()).rejects.toThrow(/original session changed|preparation was already taken/);
    expect(session.imageWatcherEnabled).toBe(false);
  });

  it('leaves the accepted restore current after a refused replacement', async () => {
    const session = new Session({ workingDir: '/tmp', mode: 'shell' });
    const server = Object.create(WebServer.prototype) as WebServer;
    const saved = { ...session.toState(), inputTokens: 12, outputTokens: 3 };
    const accepted = server.preparePersistedSessionRestore(session, saved, { target: 'surviving-pane' });
    await accepted.beforeSpawn();
    expect(() => server.preparePersistedSessionRestore(session, saved, {
      assertCurrent: () => { throw new Error('pane changed'); },
    })).toThrow('pane changed');
    accepted.afterSpawn();
    expect(session.inputTokens).toBe(12);
  });

  it('refuses recovery effects after the selected runtime changes away and back', async () => {
    const session = new Session({ workingDir: '/tmp', mode: 'shell' });
    const writeConfig = vi.fn();
    const rebuild = vi.fn(async (_session: unknown, _saved: unknown, assertCurrent: () => void) => {
      session.setMode('claude');
      session.setMode('shell');
      assertCurrent();
      writeConfig();
      return {};
    });
    const server = Object.assign(Object.create(WebServer.prototype) as WebServer, { _rebuildCustomModelEnv: rebuild });
    const restore = server.preparePersistedSessionRestore(session, {
      ...session.toState(), niceEnabled: true, niceValue: -8, imageWatcherEnabled: true,
      __customModel: { endpointId: 'fixture-endpoint', modelId: 'fixture-model', label: 'Fixture', envKeys: [] },
    });
    await expect(restore.beforeSpawn()).rejects.toThrow('The original session changed during restore');
    expect(writeConfig).not.toHaveBeenCalled();
    expect(session.customModel).toBeUndefined();
    expect(session.niceConfig).toEqual({ enabled: false, niceValue: 10 });
    expect(session.imageWatcherEnabled).toBe(false);
    expect(() => restore.afterSpawn()).toThrow('The original session changed during restore');
  });

  it('applies the saved model from the original receipt with the regenerated environment', async () => {
    const session = new Session({ workingDir: '/tmp', mode: 'shell' });
    const customModel = { endpointId: 'saved-endpoint', modelId: 'saved-model', envKeys: ['CLAUDE_CODE_FIXTURE'] };
    const rebuild = vi.fn(async (_session: Session, projection: { endpointId: string }) => {
      projection.endpointId = 'changed-projection';
      return { CLAUDE_CODE_FIXTURE: 'regenerated' };
    });
    const server = Object.assign(Object.create(WebServer.prototype) as WebServer, { _rebuildCustomModelEnv: rebuild });
    const restore = server.preparePersistedSessionRestore(session, {
      ...session.toState(), __customModel: customModel,
    });
    await restore.beforeSpawn();
    expect(session.getCustomModelForPersist()).toEqual(customModel);
    expect(session.getEnvOverridesForPersist()).toEqual({ CLAUDE_CODE_FIXTURE: 'regenerated' });
  });

  it.each([false, true])('refuses a superseded saved model (environment changed: %s)', async (changesEnvironment) => {
    const session = new Session({ workingDir: '/tmp', mode: 'shell' });
    const env = changesEnvironment ? { CLAUDE_CODE_FIXTURE: 'new' } : undefined;
    const newerModel = { endpointId: 'new-endpoint', modelId: 'new-model', envKeys: Object.keys(env ?? {}) };
    const rebuild = vi.fn(async () => {
      session.setCustomModel(newerModel, env);
      return { CLAUDE_CODE_FIXTURE: 'old' };
    });
    const server = Object.assign(Object.create(WebServer.prototype) as WebServer, { _rebuildCustomModelEnv: rebuild });
    const restore = server.preparePersistedSessionRestore(session, {
      ...session.toState(), imageWatcherEnabled: true,
      __customModel: { endpointId: 'saved-endpoint', modelId: 'saved-model', envKeys: ['CLAUDE_CODE_FIXTURE'] },
    });
    await expect(restore.beforeSpawn()).rejects.toThrow('The original session changed during restore');
    expect(session.getCustomModelForPersist()).toEqual(newerModel);
    expect(session.getEnvOverridesForPersist()).toEqual(env);
    expect(session.imageWatcherEnabled).toBe(false);
  });
});

describe('the setters round-trip through toState()', () => {
  it('keeps colour, pin, image watcher and name source', async () => {
    const original = new Session({ workingDir: '/tmp', mode: 'shell', name: 'custom name', nameSource: 'manual' });
    original.setColor('red');
    original.setPinned(true);
    original.imageWatcherEnabled = true;
    const state = original.toState();

    const rebuilt = new Session({ id: state.id, workingDir: '/tmp', mode: 'shell', name: state.name, nameSource: state.nameSource });
    const server = Object.create(WebServer.prototype) as WebServer;
    const restore = server.preparePersistedSessionRestore(rebuilt, state, { target: 'surviving-pane' });
    await restore.beforeSpawn();
    restore.afterSpawn();
    const after = rebuilt.toState();

    expect(after).toMatchObject({
      name: 'custom name',
      nameSource: 'manual',
      color: 'red',
      pinned: true,
      pinnedAt: state.pinnedAt,
      imageWatcherEnabled: true,
    });
  });
});
