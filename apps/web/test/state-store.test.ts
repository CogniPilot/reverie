/**
 * @fileoverview Tests for StateStore
 *
 * Tests the persistent JSON state storage including
 * debounced saves and state CRUD operations.
 */

import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest';
import { existsSync, linkSync, statSync, symlinkSync, unlinkSync, mkdirSync, rmSync, readFileSync, chmodSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { tmpdir } from 'node:os';
import { useStateSaveTestClock } from './helpers/state-save-clock.js';

// Import types before mocking
import type { AppState, SessionState } from '../src/types.js';
import type { MuxSession } from '../src/mux-interface.js';
import { LiveSessionMap, type NativeSavedDeletion, type DetachedSessionRetirement } from '../src/rust-front/live-session-map.js';

// We need to import without mocking to test the actual implementation
import { StateStore, getStore } from '../src/state-store.js';
import { Session } from '../src/session.js';
import {
  dockerPlanSourceRetirementMatches,
  type DockerPlanSourceRetirementScope,
} from '../src/docker-plan-source-retirement.js';

describe('StateStore', () => {
  const testDir = join(tmpdir(), 'reverie-test-' + Date.now());
  const testFilePath = join(testDir, 'state.json');
  const testInnerPath = join(testDir, 'state-inner.json');

  beforeEach(() => {
    // Create test directory
    if (!existsSync(testDir)) {
      mkdirSync(testDir, { recursive: true });
    }

    // Clean up any existing test files
    try {
      if (existsSync(testFilePath)) unlinkSync(testFilePath);
      if (existsSync(testInnerPath)) unlinkSync(testInnerPath);
    } catch (e) {
      // Ignore cleanup errors
    }

    return useStateSaveTestClock();
  });

  afterEach(() => {
    vi.useRealTimers();

    // Clean up test directory
    try {
      rmSync(testDir, { recursive: true, force: true });
    } catch (e) {
      // Ignore cleanup errors
    }
  });

  it('preserves the current disk revision when an older store attempts a regular or acknowledged save', async () => {
    const original = new StateStore(testFilePath);
    original.setConfig({ maxConcurrentSessions: 3 });
    original.saveNow();
    const stale = new StateStore(testFilePath);
    original.setConfig({ maxConcurrentSessions: 4 });
    await original.saveNowAsync();
    const saved = readFileSync(testFilePath, 'utf8');
    stale.setConfig({ maxConcurrentSessions: 5 });
    await stale.saveNowAsync();
    expect(readFileSync(testFilePath, 'utf8')).toBe(saved);
    await expect(stale.commitCronWatch(() => {})).rejects.toThrow('delivery held');
    expect(stale.statePublicationHeld).toBe(false);
    expect(readFileSync(testFilePath, 'utf8')).toBe(saved);
    expect(JSON.parse(readFileSync(testFilePath + '.bak', 'utf8')).config.maxConcurrentSessions).toBe(3);
  });

  describe('native state recovery', () => {
    const backup = testFilePath + '.bak';
    const previous = JSON.stringify({
      sessions: { kept: { id: 'kept', name: 'saved', respawnEnabled: false } },
      config: { maxConcurrentSessions: 3 },
      legacy: { retained: true },
    });

    it.each(['sync', 'async'])('keeps the last usable backup through the first %s save after fallback', async (mode) => {
      writeFileSync(backup, previous);
      writeFileSync(testFilePath, '{"sessions":');
      const store = new StateStore(testFilePath);
      expect(store.getSession('kept')?.name).toBe('saved');
      store.setConfig({ maxConcurrentSessions: 7 });
      if (mode === 'sync') store.saveNow();
      else await store.saveNowAsync();
      const repaired = readFileSync(testFilePath, 'utf8');
      expect(JSON.parse(repaired)).toMatchObject({
        sessions: { kept: { respawnEnabled: false } },
        config: { maxConcurrentSessions: 7 },
        legacy: { retained: true },
      });
      expect(readFileSync(backup, 'utf8')).toBe(previous);
      store.setConfig({ maxConcurrentSessions: 8 });
      await store.saveNowAsync();
      expect(readFileSync(backup, 'utf8')).toBe(repaired);
    });

    it('checks the backup before acknowledging the first configuration save with a missing main file', async () => {
      writeFileSync(backup, previous);
      const store = new StateStore(testFilePath);
      expect(store.getSession('kept')?.name).toBe('saved');
      writeFileSync(backup, '{}');
      await expect(store.commitConfig({ maxConcurrentSessions: 7 })).rejects.toThrow('save not acknowledged');
      expect(store.getConfig().maxConcurrentSessions).toBe(3);
      expect(existsSync(testFilePath)).toBe(false);
      expect(readFileSync(backup, 'utf8')).toBe('{}');
      writeFileSync(backup, previous);
      await expect(store.commitConfig({ maxConcurrentSessions: 8 })).resolves.toMatchObject({
        maxConcurrentSessions: 8,
      });
      expect(JSON.parse(readFileSync(testFilePath, 'utf8')).sessions.kept.name).toBe('saved');
      expect(readFileSync(backup, 'utf8')).toBe(previous);
    });

    it('shows the backup but keeps ambiguous original records read-only', async () => {
      const ambiguous = '{"sessions":{},"sessions":{"other":{"id":"other"}}}';
      writeFileSync(testFilePath, ambiguous);
      writeFileSync(backup, previous);
      const store = new StateStore(testFilePath);
      expect(store.getSession('kept')?.name).toBe('saved');
      expect(store.statePublicationHeld).toBe(true);
      await expect(store.commitConfig({ maxConcurrentSessions: 8 })).rejects.toMatchObject({
        code: 'STATE_PUBLICATION_UNCONFIRMED',
      });
      expect(readFileSync(testFilePath, 'utf8')).toBe(ambiguous);
      expect(readFileSync(backup, 'utf8')).toBe(previous);
    });

    it('holds writes when neither the original nor its backup can supply a state document', async () => {
      writeFileSync(testFilePath, '{"sessions":');
      writeFileSync(backup, '{"kept":');
      const store = new StateStore(testFilePath);
      store.setConfig({ maxConcurrentSessions: 7 });
      await vi.advanceTimersByTimeAsync(600);
      await store['serializeWrite'](() => undefined);
      expect(readFileSync(testFilePath, 'utf8')).toBe('{"sessions":');
      expect(readFileSync(backup, 'utf8')).toBe('{"kept":');
      expect(store.statePublicationHeld).toBe(true);
      await expect(store.commitConfig({ maxConcurrentSessions: 8 })).rejects.toMatchObject({
        code: 'STATE_PUBLICATION_UNCONFIRMED',
      });
    });

    it.each(['sync', 'async'])('keeps the selected explicit restore source through its first %s save', async mode => {
      writeFileSync(testFilePath, '{}');
      writeFileSync(backup, previous);
      const store = new StateStore(testFilePath);
      expect(store.recoverFromBackup()).toBe(true);
      if (mode === 'sync') store.saveNow();
      else await store.saveNowAsync();
      expect(readFileSync(backup, 'utf8')).toBe(previous);
      const repaired = readFileSync(testFilePath, 'utf8');
      expect(JSON.parse(repaired).sessions.kept.name).toBe('saved');
      store.setConfig({ maxConcurrentSessions: 9 });
      await store.saveNowAsync();
      expect(readFileSync(backup, 'utf8')).toBe(repaired);
    });

    it('refuses a checked repair if the explicitly selected backup was replaced', async () => {
      const main = '{"config":{"maxConcurrentSessions":4}}';
      writeFileSync(testFilePath, main);
      writeFileSync(backup, previous);
      const store = new StateStore(testFilePath);
      expect(store.recoverFromBackup()).toBe(true);
      writeFileSync(backup, '{}');
      await expect(store.commitConfig({ maxConcurrentSessions: 7 })).rejects.toThrow('save not acknowledged');
      expect(readFileSync(testFilePath, 'utf8')).toBe(main);
      expect(readFileSync(backup, 'utf8')).toBe('{}');
      expect(store.getConfig().maxConcurrentSessions).toBe(3);
      writeFileSync(backup, previous);
      await expect(store.commitConfig({ maxConcurrentSessions: 8 })).resolves.toMatchObject({ maxConcurrentSessions: 8 });
      expect(readFileSync(backup, 'utf8')).toBe(previous);
    });

    it('rejects an explicit restore before discarding local edits after the primary changes', async () => {
      writeFileSync(testFilePath, '{}');
      writeFileSync(backup, previous);
      const store = new StateStore(testFilePath);
      store.setConfig({ maxConcurrentSessions: 19 });
      const newer = '{"sessions":{"new":{"id":"new"}}}';
      writeFileSync(testFilePath, newer);
      expect(store.recoverFromBackup()).toBe(false);
      expect(store.getConfig().maxConcurrentSessions).toBe(19);
      expect(store.getSession('kept')).toBeNull();
      await store.saveNowAsync();
      expect(readFileSync(testFilePath, 'utf8')).toBe(newer);
      expect(readFileSync(backup, 'utf8')).toBe(previous);
    });

    it.each(['primary', 'backup'])('never imports a symbolic link in the %s slot', async slot => {
      const foreign = join(testDir, 'other.json');
      writeFileSync(foreign, previous);
      symlinkSync(foreign, slot === 'primary' ? testFilePath : backup);
      const store = new StateStore(testFilePath);
      expect(store.getSession('kept')).toBeNull();
      expect(store.statePublicationHeld).toBe(true);
      await expect(store.commitConfig({ maxConcurrentSessions: 4 })).rejects.toMatchObject({
        code: 'STATE_PUBLICATION_UNCONFIRMED',
      });
      expect(readFileSync(foreign, 'utf8')).toBe(previous);
    });

    it('leaves the current view and pending edits intact when an explicit backup aliases another file', async () => {
      const foreign = join(testDir, 'other.json');
      writeFileSync(testFilePath, '{}');
      const store = new StateStore(testFilePath);
      store.setConfig({ maxConcurrentSessions: 11 });
      writeFileSync(foreign, previous);
      linkSync(foreign, backup);
      expect(store.recoverFromBackup()).toBe(false);
      expect(store.getSession('kept')).toBeNull();
      await store.saveNowAsync();
      expect(JSON.parse(readFileSync(testFilePath, 'utf8')).config.maxConcurrentSessions).toBe(11);
      expect(readFileSync(foreign, 'utf8')).toBe(previous);
    });

    it('refuses a malformed backup before replacing the registered sessions or pending edits', async () => {
      writeFileSync(testFilePath, previous);
      const store = new StateStore(testFilePath);
      store.setConfig({ maxConcurrentSessions: 8 });
      writeFileSync(backup, '{"sessions":"not a table"}');
      expect(store.recoverFromBackup()).toBe(false);
      expect(store.getSession('kept')?.name).toBe('saved');
      await store.saveNowAsync();
      expect(JSON.parse(readFileSync(testFilePath, 'utf8')).config.maxConcurrentSessions).toBe(8);
    });
  });

  describe('constructor', () => {
    it('refuses DTO source retirement before touching saved state or local runtime', async () => {
      const store = new StateStore(testFilePath);
      const saved = createMockSessionState('source');
      store.setSession(saved.id, saved);
      store.flush();
      const before = readFileSync(testFilePath, 'utf8');
      const session = new Session({ id: saved.id, workingDir: testDir, publicationStore: store });
      for (const proof of [{}, { oldSession: saved.id, phase: 'completed' }]) {
        expect(() => session.canRetireDockerPlanSourceView(proof)).toThrow('proof required');
        expect(() => session.retireDockerPlanSourceView(proof)).toThrow('proof required');
        await expect(store.commitDockerPlanSourceRetirement(proof, session, true, () => {})).rejects.toThrow(
          'proof required'
        );
        expect(readFileSync(testFilePath, 'utf8')).toBe(before);
        expect(store.getSession(saved.id)).toEqual(saved);
      }
      await session.stop(false);
    });

    it('matches every original Docker placement field before saved-view retirement', () => {
      const scope: DockerPlanSourceRetirementScope = {
        moveId: 'move',
        employeeId: 'employee',
        owner: 'owner',
        oldSession: 'old',
        newSession: 'new',
        source: {
          sessionGeneration: 2,
          operationId: 'operation',
          containerId: 'container',
          imageId: 'image',
          clientManifestDigest: 'manifest',
          planReplacement: { provider: 'anthropic', projectionDigest: 'projection' },
        },
        target: { sessionGeneration: 3, operationId: 'next', containerId: 'next-container', imageId: 'next-image' },
      };
      const docker: NonNullable<SessionState['docker']> = {
        hostId: 'boxed-runtime',
        engine: 'docker',
        containerName: 'container',
        image: 'image',
        label: 'old',
        hostWorkspacePath: '/workspace',
        containerWorkdir: '/work',
        network: 'bridge',
        mountCredentials: false,
        hooksEnabled: true,
        resumeOnStart: true,
        continuation: {
          operationId: 'operation',
          employeeId: 'employee',
          sessionGeneration: 2,
          clientManifestDigest: 'manifest',
          apiUrl: 'http://reverie:3000',
          planReplacement: { provider: 'anthropic', projectionDigest: 'projection' },
        },
      };
      expect(dockerPlanSourceRetirementMatches(docker, scope)).toBe(true);
      for (const patch of [
        { hostId: 'other' },
        { engine: 'podman' as const },
        { containerName: 'other' },
        { image: 'other' },
      ])
        expect(dockerPlanSourceRetirementMatches({ ...docker, ...patch }, scope)).toBe(false);
      for (const patch of [
        { operationId: 'other' },
        { employeeId: 'other' },
        { sessionGeneration: 3 },
        { clientManifestDigest: 'other' },
        { planReplacement: undefined },
        { planReplacement: { provider: 'anthropic' as const, projectionDigest: 'other' } },
      ])
        expect(
          dockerPlanSourceRetirementMatches({ ...docker, continuation: { ...docker.continuation!, ...patch } }, scope)
        ).toBe(false);
      const retired = {
        ...createMockSessionState('old'),
        docker,
        status: 'stopped' as const,
        pid: null,
        providerDispatchHeld: true,
        terminalInputHeld: true,
        nativePlanRetiredBy: 'move',
      };
      const mux: MuxSession = {
        sessionId: retired.id, muxName: 'reverie-original', pid: 42, createdAt: retired.createdAt,
        workingDir: retired.workingDir, mode: retired.mode, attached: false,
      };
      const store = new StateStore(testFilePath);
      store.setSession(retired.id, retired);
      expect(store.planSurvivingPane(mux)).toBeUndefined();
      for (const patch of [
        { status: 'idle' as const },
        { pid: 42 },
        { providerDispatchHeld: false },
        { terminalInputHeld: false },
        { nativePlanRetiredBy: undefined },
        { docker: undefined },
      ]) {
        store.setSession(retired.id, { ...retired, ...patch });
        expect(store.planSurvivingPane(mux)).toBeDefined();
      }
    });

    it('should create initial state when no file exists', () => {
      const store = new StateStore(testFilePath);

      const state = store.getState();
      expect(state).toBeDefined();
      expect(state.sessions).toBeDefined();
      expect(state.tasks).toBeDefined();
      expect(state.config).toBeDefined();
    });

    it('should set state file path in config', () => {
      const store = new StateStore(testFilePath);

      expect(store.getConfig().stateFilePath).toBe(testFilePath);
    });
  });

  describe('save and saveNow', () => {
    it('should debounce saves by default', () => {
      const store = new StateStore(testFilePath);

      store.setSession('test-1', createMockSessionState('test-1'));
      store.setSession('test-2', createMockSessionState('test-2'));

      // File should not exist yet (debounced — save is scheduled, not immediate)
      expect(existsSync(testFilePath)).toBe(false);

      // The debounced save uses async I/O (fs/promises writeFile/rename),
      // which can't be fully resolved under fake timers. Verify data is pending
      // by forcing a sync flush, which confirms the debounce delayed the write.
      store.flush();
      expect(existsSync(testFilePath)).toBe(true);
    });

    it('should write immediately with saveNow', () => {
      const store = new StateStore(testFilePath);

      store.setSession('test-1', createMockSessionState('test-1'));
      store.saveNow();

      expect(existsSync(testFilePath)).toBe(true);
    });

    it('should flush pending saves', () => {
      const store = new StateStore(testFilePath);

      store.setSession('test-1', createMockSessionState('test-1'));
      store.flush();

      expect(existsSync(testFilePath)).toBe(true);
    });
  });

  describe('session operations', () => {
    it('should set and get sessions', () => {
      const store = new StateStore(testFilePath);
      const sessionState = createMockSessionState('session-1');

      store.setSession('session-1', sessionState);

      expect(store.getSession('session-1')).toEqual(sessionState);
    });

    it('should return null for non-existent session', () => {
      const store = new StateStore(testFilePath);

      expect(store.getSession('non-existent')).toBeNull();
    });

    it('publishes the native saved record even if its input or a prior read is later mutated', () => {
      const store = new StateStore(testFilePath);
      const sessionState = createMockSessionState('original');
      sessionState.name = 'Saved name';
      store.setSession(sessionState.id, sessionState);

      sessionState.name = 'Late input mutation';
      const read = store.getSessions()[sessionState.id]!;
      read.name = 'Late read mutation';
      store.saveNow();

      expect(store.getSession(sessionState.id)?.name).toBe('Saved name');
      expect(JSON.parse(readFileSync(testFilePath, 'utf-8')).sessions.original.name).toBe('Saved name');
    });

    it('should remove sessions', () => {
      const store = new StateStore(testFilePath);
      store.setSession('session-1', createMockSessionState('session-1'));

      store.removeSession('session-1');

      expect(store.getSession('session-1')).toBeNull();
    });

    it('should get all sessions', () => {
      const store = new StateStore(testFilePath);
      store.setSession('session-1', createMockSessionState('session-1'));
      store.setSession('session-2', createMockSessionState('session-2'));

      const sessions = store.getSessions();

      expect(Object.keys(sessions)).toHaveLength(2);
      expect(sessions['session-1']).toBeDefined();
      expect(sessions['session-2']).toBeDefined();
    });
  });

  describe('detached session retirement and pinned cleanup (COD-142)', () => {
    it('refuses a stopped pin edit after byte-identical replacement during authorization', () => {
      const store = new StateStore(testFilePath);
      const original = { ...createMockSessionState('stopped'), owner: 'reader', pinned: true, pinnedAt: 42 };
      store.setSession('stopped', original);
      const edit = store.setSavedSessionPin('stopped', false, (owner) => {
        expect(owner).toBe('reader');
        store.removeSession('stopped');
        store.setSession('stopped', { ...original });
        return true;
      });
      expect(edit).toBeNull();
      expect(store.getSession('stopped')).toMatchObject({ pinned: true, pinnedAt: 42 });
      expect(store.setSavedSessionPin('stopped', false, (owner) => owner === 'reader')).toEqual({ pinned: false });
      store.saveNow();
      expect(new StateStore(testFilePath).getSession('stopped')).not.toHaveProperty('pinned');
    });

    it('refuses a mismatched saved id before authorizing a pin change', () => {
      const store = new StateStore(testFilePath);
      const original = createMockSessionState('different');
      store.setSession('stopped', original);
      const allow = vi.fn(() => true);
      expect(store.setSavedSessionPin('stopped', true, allow)).toBeNull();
      expect(allow).not.toHaveBeenCalled();
      expect(store.getSession('stopped')?.id).toBe('different');
    });

    it('uses the saved owner for a stopped pin and keeps a denied record untouched', () => {
      const store = new StateStore(testFilePath);
      store.setSession('stopped', { ...createMockSessionState('stopped'), owner: 'first' });
      expect(store.setSavedSessionPin('stopped', true, (owner) => owner === 'second')).toBeNull();
      expect(store.getSession('stopped')?.pinned).toBeFalsy();
      expect(store.setSavedSessionPin('stopped', true, (owner) => owner === 'first')).toEqual({
        pinned: true, pinnedAt: Date.now(),
      });
      store.saveNow();
      expect(new StateStore(testFilePath).getSession('stopped')).toMatchObject({
        owner: 'first', pinned: true, pinnedAt: Date.now(),
      });
    });

    function select(store: StateStore, live: LiveSessionMap, id: string, username?: string) {
      const decision = store.reviewSessionDeletion(live, { kind: 'single', id }, {
        username: username ?? 'fixture', admin: username === undefined, multiUser: true, query: '{}',
      });
      let spent: NativeSavedDeletion | undefined;
      return (registry = live) => {
        if (spent) return store.retireDetachedSession(registry, spent);
        let result: DetachedSessionRetirement | undefined;
        decision.dispatch(
          () => { throw new Error('Expected a saved session lookup'); },
          ticket => {
            expect(ticket.id).toBe(id);
            spent = ticket;
            result = store.retireDetachedSession(registry, ticket);
          },
          () => {},
        );
        if (!result) throw new Error('Saved session lookup was skipped');
        return result;
      };
    }

    it('should preserve a pinned session as a stopped record on kill', () => {
      const store = new StateStore(testFilePath);
      const pinnedAt = Date.now();
      store.setSession('pinned-1', {
        ...createMockSessionState('pinned-1'),
        name: 'My Pinned Session',
        workingDir: '/tmp/pinned',
        pinned: true,
        pinnedAt,
      });

      const live = new LiveSessionMap();
      const result = select(store, live, 'pinned-1')();

      expect(result).toBe('preserved');
      const preserved = store.getSession('pinned-1');
      expect(preserved).not.toBeNull();
      expect(preserved?.status).toBe('stopped');
      expect(preserved?.pid).toBeNull();
      expect(preserved?.pinned).toBe(true);
      expect(preserved?.pinnedAt).toBe(pinnedAt);
      expect(preserved?.name).toBe('My Pinned Session');
      expect(preserved?.workingDir).toBe('/tmp/pinned');
    });

    it('should fully remove an unpinned session on kill', () => {
      const store = new StateStore(testFilePath);
      store.setSession('plain-1', createMockSessionState('plain-1'));

      const live = new LiveSessionMap();
      const result = select(store, live, 'plain-1')();

      expect(result).toBe('removed');
      expect(store.getSession('plain-1')).toBeNull();
    });

    it('should report absent for an unknown session id', () => {
      const store = new StateStore(testFilePath);

      const live = new LiveSessionMap();
      expect(select(store, live, 'does-not-exist')()).toBe('absent');
    });

    it('spends an unsuccessful selection once and refuses a substitute live registry', () => {
      const store = new StateStore(testFilePath);
      const live = new LiveSessionMap();
      const id = 'original-registry';
      const row = { ...createMockSessionState(id), owner: 'first' };
      store.setSession(id, row);
      const ticket = select(store, live, id, 'first');
      expect(ticket(new LiveSessionMap())).toBe('held');
      expect(ticket()).toBe('changed');
      expect(store.getSession(id)).toEqual(row);
      const current = select(store, live, id, 'first');
      expect(current()).toBe('removed');
      expect(current()).toBe('changed');
    });

    it('keeps the saved row while its restore vacancy or live registration exists', () => {
      const store = new StateStore(testFilePath);
      const id = 'restore-active';
      const live = new LiveSessionMap();
      const row = createMockSessionState(id);
      const session = { id } as Session;
      store.setSession(id, row);
      const beforeRestore = select(store, live, id);
      const beforePublication = select(store, live, id);
      const vacancy = live.claimVacancy(id)!;

      expect(beforeRestore()).toBe('held');
      expect(store.getSession(id)).toEqual(row);
      expect(vacancy.current()).toBe(true);
      expect(vacancy.publish(session)).toBe(true);
      expect(vacancy.release()).toBe(true);
      expect(beforePublication()).toBe('held');
      expect(live.get(id)).toBe(session);
      expect(live.delete(id)).toBe(true);
      expect(select(store, live, id)()).toBe('removed');
    });

    it.each([
      { owner: 'previous' }, { owner: undefined }, { owner: 5 }, { owner: null },
      { id: 'different' }, { id: 5 },
    ])('keeps disputed saved settings out of the surviving pane (%j)', patch => {
      const store = new StateStore(testFilePath);
      const id = 'surviving';
      const mux: MuxSession = {
        sessionId: id, muxName: 'reverie-original', pid: 42, attached: false, createdAt: 1,
        workingDir: '/tmp', mode: 'shell', owner: 'current',
      };
      const saved = { ...createMockSessionState(id), owner: 'current', ...patch } as SessionState;
      store.setSession(id, saved);
      const original = store.getSession(id);
      expect(() => store.planSurvivingPane(mux)).toThrow(/saved session/i);
      expect(store.getSession(id)).toEqual(original);
    });

    it('requires the planned owner at publication even for a pane with no saved settings', async () => {
      const store = new StateStore(testFilePath);
      const id = 'restore-owner';
      const live = new LiveSessionMap();
      const mux: MuxSession = {
        sessionId: id, muxName: 'reverie-original', pid: 42, attached: false, createdAt: 1,
        workingDir: '/tmp', mode: 'shell', owner: 'current',
      };
      const refused = vi.fn();
      const failed = vi.fn();
      expect(await store.recoverPanes(live, { getSessions: () => [mux], getSession: () => mux }, [id], {
        offer: vi.fn(), hooks: vi.fn(), statistics: vi.fn(), watch: vi.fn(), failed,
        restore: async adoption => {
          expect(adoption.config.owner).toBe('current');
          expect(await adoption.run({
            'restore-saved': vi.fn(),
            publish: () => refused(adoption.publish({ id, owner: 'other' } as Session)),
            listen: vi.fn(), attach: vi.fn(), 'record-recovery': vi.fn(),
          })).toBe(false);
        },
      })).toBe(false);
      expect(failed).not.toHaveBeenCalled();
      expect(refused).toHaveBeenCalledExactlyOnceWith(false);
      expect(live.protectsSavedRecord(id)).toBe(false);
    });

    it('refuses to adopt a surviving pane after resetting the original saved store', async () => {
      const store = new StateStore(testFilePath);
      const id = 'restore-while-reset';
      const live = new LiveSessionMap();
      const mux: MuxSession = {
        sessionId: id, muxName: 'reverie-original', pid: 42, attached: false, createdAt: 1,
        workingDir: '/tmp', mode: 'shell', name: 'Surviving pane',
      };
      const publish = vi.fn();
      const listen = vi.fn();
      const failed = vi.fn();
      const source = { getSessions: () => [mux], getSession: () => mux };
      expect(await store.recoverPanes(live, source, [id], {
        offer: vi.fn(), hooks: vi.fn(), statistics: vi.fn(), watch: vi.fn(), failed,
        restore: async adoption => {
          const completed = await adoption.run({
            'restore-saved': vi.fn(),
            publish: () => {
              publish();
              store.reset();
              expect(adoption.unregistered()).toBe(false);
              expect(adoption.publish({ id } as Session)).toBe(false);
            },
            listen, attach: vi.fn(), 'record-recovery': vi.fn(),
          });
          expect(completed).toBe(false);
        },
      })).toBe(false);
      expect(failed).not.toHaveBeenCalled();
      expect(publish).toHaveBeenCalledOnce();
      expect(listen).not.toHaveBeenCalled();
      expect(live.has(id)).toBe(false);
      expect(live.protectsSavedRecord(id)).toBe(false);
    });

    it('leaves a byte-identical replacement after a saved owner changes back', () => {
      const store = new StateStore(testFilePath);
      const id = 'renewed-record';
      const live = new LiveSessionMap();
      const first = { ...createMockSessionState(id), owner: 'first' };
      store.setSession(id, first);
      const ticket = select(store, live, id, 'first');
      store.setSession(id, { ...first, owner: 'second' });
      store.setSession(id, first);
      const result = ticket();
      expect(result).toBe('changed');
      expect(store.getSession(id)).toEqual(first);
    });

    it('leaves a restored copy untouched when the saved registry resets', () => {
      const store = new StateStore(testFilePath);
      const id = 'restored-copy';
      const live = new LiveSessionMap();
      const row = createMockSessionState(id);
      store.setSession(id, row);
      const ticket = select(store, live, id);
      store.reset();
      store.setSession(id, row);
      expect(ticket()).toBe('changed');
      expect(store.getSession(id)).toEqual(row);
    });

    it('does not retire a saved record whose embedded id disagrees with its key', () => {
      const store = new StateStore(testFilePath);
      const id = 'wrong-record';
      const other = createMockSessionState('different-id');
      store.setSession(id, other);
      const live = new LiveSessionMap();
      const result = select(store, live, id)();
      expect(result).toBe('changed');
      expect(store.getSession(id)).toEqual(other);
    });

    it('refuses a replacement saved row after checking the original owner', () => {
      const store = new StateStore(testFilePath);
      const id = 'changed-saved';
      const live = new LiveSessionMap();
      const row = createMockSessionState(id);
      store.setSession(id, { ...row, owner: 'first' });
      const ticket = select(store, live, id, 'first');
      store.setSession(id, { ...row, owner: 'second' });
      const result = ticket();
      expect(result).toBe('changed');
      expect(store.getSession(id)?.owner).toBe('second');
      expect(select(store, live, id, 'first')()).toBe('absent');
      expect(store.getSession(id)?.owner).toBe('second');
    });

    it('should keep pinned records during cleanupStaleSessions but reap unpinned ones', () => {
      const store = new StateStore(testFilePath);
      store.setSession('pinned-1', {
        ...createMockSessionState('pinned-1'),
        pinned: true,
        pinnedAt: Date.now(),
      });
      store.setSession('plain-1', createMockSessionState('plain-1'));

      const excluded = new Set<string>();
      const result = store.commitStaleSessionCleanup(store.planStaleSessionCleanup(excluded), excluded);

      expect(result.cleaned).toHaveLength(1);
      expect(result.cleaned.map((c) => c.id)).toEqual(['plain-1']);
      expect(result.cleaned.some((c) => c.id === 'pinned-1')).toBe(false);
      expect(store.getSession('pinned-1')).not.toBeNull();
      expect(store.getSession('plain-1')).toBeNull();
    });

    it('cleans only unpinned rows outside the protected set', () => {
      const store = new StateStore(testFilePath);
      store.setSession('requested', createMockSessionState('requested'));
      store.setSession('pinned', { ...createMockSessionState('pinned'), pinned: true, pinnedAt: Date.now() });
      store.setSession('unrequested', createMockSessionState('unrequested'));

      const excluded = new Set(['unrequested']);
      const result = store.commitStaleSessionCleanup(store.planStaleSessionCleanup(excluded), excluded);

      expect(result.cleaned.map((session) => session.id)).toEqual(['requested']);
      expect(store.getSession('requested')).toBeNull();
      expect(store.getSession('pinned')).not.toBeNull();
      expect(store.getSession('unrequested')).not.toBeNull();
    });
    it('retains retired source history and acknowledgement across automatic stale cleanup and reload', () => {
      const store = new StateStore(testFilePath);
      const saved = {
        ...createMockSessionState('retired'),
        nativePlanRetiredBy: 'original-move',
        claudeSessionChain: ['old-thread'],
        lastSubmitAt: 123,
        providerDispatchHeld: true,
        terminalInputHeld: true,
        status: 'stopped' as const,
        pid: null,
      };
      store.setSession(saved.id, saved);
      store.flush();
      expect(store.planStaleSessionCleanup(new Set()).summaries()).toEqual([]);
      store.flush();
      expect(new StateStore(testFilePath).getSession(saved.id)).toEqual(saved);
    });

    it('retains archived SSH records when the stale-session sweep names them', () => {
      const store = new StateStore(testFilePath);
      const saved = {
        ...createMockSessionState('archived-ssh'),
        remote: {
          hostId: 'archive',
          label: 'Archived SSH case',
          host: 'historical.example.invalid',
          username: 'fixture',
          remotePath: '/owned/fixture',
          owned: false,
          remoteSessionName: 'reverie-legacy',
        },
      };
      store.setSession(saved.id, saved);
      store.setSession('scratch', createMockSessionState('scratch'));
      const excluded = new Set<string>();
      const { cleaned } = store.commitStaleSessionCleanup(store.planStaleSessionCleanup(excluded), excluded);
      expect(cleaned.map(({ id }) => id)).toEqual(['scratch']);
      store.flush();
      expect(new StateStore(testFilePath).getSession(saved.id)).toEqual(saved);
    });
  });

  describe('config operations', () => {
    it('should get and set config', () => {
      const store = new StateStore(testFilePath);

      store.setConfig({ maxConcurrentSessions: 10 });

      expect(store.getConfig().maxConcurrentSessions).toBe(10);
    });

    it('should merge partial updates', () => {
      const store = new StateStore(testFilePath);
      const originalPollInterval = store.getConfig().pollIntervalMs;

      store.setConfig({ maxConcurrentSessions: 10 });

      expect(store.getConfig().maxConcurrentSessions).toBe(10);
      expect(store.getConfig().pollIntervalMs).toBe(originalPollInterval);
    });
  });

  describe('reset', () => {
    it('persists reset of a freshly loaded clean store before a new reader observes it', () => {
      const before = new StateStore(testFilePath);
      before.setConfig({ maxConcurrentSessions: 19 });
      before.setSession('old-session', createMockSessionState('old-session'));
      before.saveNow();
      const loaded = new StateStore(testFilePath);
      expect(loaded.getConfig().maxConcurrentSessions).toBe(19);
      loaded.reset();
      const after = new StateStore(testFilePath);
      expect(after.getConfig().maxConcurrentSessions).toBe(5);
      expect(after.getSessions()).toEqual({});
      expect(JSON.parse(readFileSync(testFilePath, 'utf8')).__providerLaunchIntentsV1).toEqual({
        version: 1,
        kind: 'observed',
        rows: {},
      });
    });

    it('should reset state to initial values', () => {
      const store = new StateStore(testFilePath);

      store.setSession('session-1', createMockSessionState('session-1'));

      store.reset();

      expect(store.getSession('session-1')).toBeNull();
    });

    it('should preserve state file path in config', () => {
      const store = new StateStore(testFilePath);

      store.reset();

      expect(store.getConfig().stateFilePath).toBe(testFilePath);
    });
  });

  describe('flushAll', () => {
    it('should flush the main state and create no inner state file', () => {
      const store = new StateStore(testFilePath);

      store.setSession('session-1', createMockSessionState('session-1'));

      store.flushAll();

      expect(existsSync(testFilePath)).toBe(true);
      expect(existsSync(testInnerPath)).toBe(false);
    });
  });

  describe('persistence', () => {
    it('should persist and restore state across instances', () => {
      // Create and save state
      const store1 = new StateStore(testFilePath);
      store1.setSession('session-1', createMockSessionState('session-1'));
      store1.flushAll();

      // Create new instance and verify state is loaded
      const store2 = new StateStore(testFilePath);

      expect(store2.getSession('session-1')).toBeDefined();
    });
  });

  describe('save breaker reopens by itself', () => {
    // Wait for the timer's write without requesting another save.
    const settle = async (store: StateStore, ms: number) => {
      await vi.advanceTimersByTimeAsync(ms);
      await store['serializeWrite'](() => undefined);
    };
    const failSaves = async (store: StateStore, count: number) => {
      for (let i = 0; i < count; i++) {
        store.setSession(`full-${i}`, createMockSessionState(`full-${i}`));
        await store.saveNowAsync();
      }
    };

    it('keeps the original session save deadline across a refused configuration write', async () => {
      const store = new StateStore(testFilePath);
      store.setConfig({ maxConcurrentSessions: 3 });
      store.saveNow();
      store.setSession('pending', createMockSessionState('pending'));
      await settle(store, 400);
      chmodSync(testDir, 0o500);
      try {
        await expect(store.commitConfig({ maxConcurrentSessions: 7 })).rejects.toThrow('save not acknowledged');
      } finally {
        chmodSync(testDir, 0o700);
      }
      await settle(store, 99);
      expect(new StateStore(testFilePath).getSession('pending')).toBeFalsy();
      await settle(store, 1);
      const saved = new StateStore(testFilePath);
      expect(saved.getSession('pending')?.id).toBe('pending');
      expect(saved.getConfig().maxConcurrentSessions).toBe(3);
    });

    it('releases an unsaved edit after the breaker is reset without a new mutation', async () => {
      const store = new StateStore(testFilePath);
      store.setConfig({ maxConcurrentSessions: 3 });
      store.saveNow();
      chmodSync(testDir, 0o500);
      try {
        await failSaves(store, 3);
      } finally {
        chmodSync(testDir, 0o700);
      }
      store.resetCircuitBreaker();
      await settle(store, 500);
      expect(new StateStore(testFilePath).getSession('full-2')?.id).toBe('full-2');
    });

    const silence = () => {
      vi.spyOn(console, 'error').mockImplementation(() => {});
      vi.spyOn(console, 'warn').mockImplementation(() => {});
      vi.spyOn(console, 'log').mockImplementation(() => {});
    };
    it.each([
      { failures: 1, clockShift: 0 },
      { failures: 2, clockShift: 0 },
      { failures: 5, clockShift: 0 },
      { failures: 3, clockShift: -10_000 },
    ])('writes the unsaved state once space returns, with no further save requested ($failures failures, clock shift $clockShift)', async ({ failures, clockShift }) => {
      silence();
      const store = new StateStore(testFilePath);
      store.setSession('before', createMockSessionState('before'));
      await store.saveNowAsync();
      chmodSync(testDir, 0o500);
      try {
        await failSaves(store, failures);
      } finally {
        chmodSync(testDir, 0o700);
      }
      expect(Object.keys(JSON.parse(readFileSync(testFilePath, 'utf8')).sessions)).toEqual(['before']);
      if (clockShift) vi.setSystemTime(Date.now() + clockShift);
      await settle(store, 61_000);
      const sessions = Object.keys(JSON.parse(readFileSync(testFilePath, 'utf8')).sessions);
      expect(sessions).toEqual(expect.arrayContaining(['before', 'full-0', `full-${failures - 1}`]));
      store.setSession('after', createMockSessionState('after'));
      await store.saveNowAsync();
      expect(JSON.parse(readFileSync(testFilePath, 'utf8')).sessions.after).toBeDefined();
      vi.restoreAllMocks();
    });

    it('does not create a missing child through a parent link installed after opening the store', async () => {
      const parent = join(testDir, 'parent');
      const redirected = join(testDir, 'elsewhere');
      const path = join(parent, 'child', 'state.json');
      const store = new StateStore(path);
      store.setConfig({ maxConcurrentSessions: 17 });
      mkdirSync(redirected);
      symlinkSync(redirected, parent);
      await store.saveNowAsync().catch(() => undefined);
      expect(existsSync(join(redirected, 'child'))).toBe(false);
      unlinkSync(parent);
      await store.saveNowAsync();
      expect(JSON.parse(readFileSync(path, 'utf8')).config.maxConcurrentSessions).toBe(17);
      expect(statSync(parent).mode & 0o777).toBe(0o700);
      expect(statSync(join(parent, 'child')).mode & 0o777).toBe(0o700);
    });

    it('preserves a directory creation error and retries after access returns', async () => {
      const nested = join(testDir, 'missing', 'state.json');
      const store = new StateStore(nested);
      store.setSession('pending', createMockSessionState('pending'));
      chmodSync(testDir, 0o500);
      try {
        await expect(store.saveNowAsync()).rejects.toMatchObject({ code: 'EACCES' });
      } finally {
        chmodSync(testDir, 0o700);
      }
      expect(existsSync(nested)).toBe(false);
      await settle(store, 2_001);
      expect(JSON.parse(readFileSync(nested, 'utf8')).sessions.pending).toBeDefined();
    });

    it('lets an acknowledged write through an open breaker and closes it on success', async () => {
      silence();
      const store = new StateStore(testFilePath);
      await store.saveNowAsync();
      chmodSync(testDir, 0o500);
      try {
        await failSaves(store, 3);
      } finally {
        chmodSync(testDir, 0o700);
      }
      await store.commitCronWatch(() => {
        store.getState().cronJobs = {};
      });
      const saved = JSON.parse(readFileSync(testFilePath, 'utf8'));
      expect(saved.cronJobs).toEqual({});
      expect(saved.sessions['full-2']).toBeDefined();
      store.setSession('next', createMockSessionState('next'));
      await store.saveNowAsync();
      expect(JSON.parse(readFileSync(testFilePath, 'utf8')).sessions.next).toBeDefined();
      vi.restoreAllMocks();
    });
  });

  describe('global stats', () => {
    it('should initialize global stats with zero values', () => {
      const store = new StateStore(testFilePath);
      const stats = store.getGlobalStats();

      expect(stats.totalInputTokens).toBe(0);
      expect(stats.totalOutputTokens).toBe(0);
      expect(stats.totalCost).toBe(0);
      expect(stats.totalSessionsCreated).toBe(0);
      expect(stats.firstRecordedAt).toBeDefined();
      expect(stats.lastUpdatedAt).toBeDefined();
    });

    it('should add to global stats', () => {
      const store = new StateStore(testFilePath);

      store.addToGlobalStats(1000, 500, 0.05);

      const stats = store.getGlobalStats();
      expect(stats.totalInputTokens).toBe(1000);
      expect(stats.totalOutputTokens).toBe(500);
      expect(stats.totalCost).toBe(0.05);
    });

    it('should accumulate global stats across multiple calls', () => {
      const store = new StateStore(testFilePath);

      store.addToGlobalStats(1000, 500, 0.05);
      store.addToGlobalStats(2000, 1000, 0.1);

      const stats = store.getGlobalStats();
      expect(stats.totalInputTokens).toBe(3000);
      expect(stats.totalOutputTokens).toBe(1500);
      expect(stats.totalCost).toBeCloseTo(0.15, 10);
    });

    it('should increment sessions created counter', () => {
      const store = new StateStore(testFilePath);

      store.incrementSessionsCreated();
      store.incrementSessionsCreated();
      store.incrementSessionsCreated();

      const stats = store.getGlobalStats();
      expect(stats.totalSessionsCreated).toBe(3);
    });

    it('should compute aggregate stats combining global and active sessions', () => {
      const store = new StateStore(testFilePath);

      // Add global stats (from deleted sessions)
      store.addToGlobalStats(5000, 2500, 0.25);

      // Simulate active sessions
      const activeSessions = {
        'session-1': { inputTokens: 1000, outputTokens: 500, totalCost: 0.05 },
        'session-2': { inputTokens: 2000, outputTokens: 1000, totalCost: 0.1 },
      };

      const aggregate = store.getAggregateStats(activeSessions);

      expect(aggregate.totalInputTokens).toBe(8000); // 5000 + 1000 + 2000
      expect(aggregate.totalOutputTokens).toBe(4000); // 2500 + 500 + 1000
      expect(aggregate.totalCost).toBeCloseTo(0.4, 10); // 0.25 + 0.05 + 0.10
      expect(aggregate.activeSessionsCount).toBe(2);
    });

    it('should persist global stats across instances', () => {
      const store1 = new StateStore(testFilePath);
      store1.addToGlobalStats(10000, 5000, 0.5);
      store1.incrementSessionsCreated();
      store1.flushAll();

      const store2 = new StateStore(testFilePath);
      const stats = store2.getGlobalStats();

      expect(stats.totalInputTokens).toBe(10000);
      expect(stats.totalOutputTokens).toBe(5000);
      expect(stats.totalCost).toBe(0.5);
      expect(stats.totalSessionsCreated).toBe(1);
    });
  });

  describe('usage history integrity', () => {
    it('never shrinks a saved session count on the first report after restart', () => {
      const first = new StateStore(testFilePath);
      first.recordDailyUsage(3, 2, 'a');
      first.recordDailyUsage(4, 1, 'b');
      first.saveNow();
      const second = new StateStore(testFilePath);
      second.recordDailyUsage(1, 2, 'a');
      expect(second.getDailyStats()[0]).toMatchObject({ inputTokens: 8, outputTokens: 5, sessions: 2 });
      second.saveNow();
    });

    it('forgets observed session identities on reset', () => {
      const store = new StateStore(testFilePath);
      store.recordDailyUsage(1, 1, 'other');
      store.reset();
      store.recordDailyUsage(2, 3, 'new');
      expect(store.getDailyStats()[0]?.sessions).toBe(1);
      store.saveNow();
    });

    it('rejects non-finite daily updates without creating a row or corrupting saved data', () => {
      const store = new StateStore(testFilePath);
      store.recordDailyUsage(NaN, 2);
      expect(store.getState().tokenStats).toBeUndefined();
      store.recordDailyUsage(4, 6, 'session');
      const before = JSON.stringify(store.getTokenStats());
      store.recordDailyUsage(2, -Infinity, 'other');
      store.recordDailyUsage(3, NaN, 'other');
      store.saveNow();
      expect(JSON.stringify(new StateStore(testFilePath).getTokenStats())).toBe(before);
    });

    it('prevents mutation of stored values through global, daily and AppState views', () => {
      const store = new StateStore(testFilePath);
      store.recordDailyUsage(5, 4, 'a');
      store.getDailyStats()[0]!.inputTokens = 123;
      store.getTokenStats().daily.length = 0;
      store.getGlobalStats().totalCost = 50;
      store.getState().globalStats!.totalInputTokens = 32;
      store.saveNow();
      const restored = new StateStore(testFilePath);
      expect(restored.getDailyStats()[0]).toMatchObject({ inputTokens: 5, outputTokens: 4, sessions: 1 });
      expect(restored.getGlobalStats()).toMatchObject({ totalCost: 0, totalInputTokens: 0 });
    });

    it('rejects overflow without committing any part of a retired session', () => {
      const store = new StateStore(testFilePath);
      store.addToGlobalStats(2, 3, Number.MAX_VALUE);
      const before = JSON.stringify(store.getGlobalStats());
      store.addToGlobalStats(7, 8, Number.MAX_VALUE);
      store.saveNow();
      expect(JSON.stringify(new StateStore(testFilePath).getGlobalStats())).toBe(before);
    });
  });

  describe('assembleStateJson', () => {
    it('keeps the native tab order when a detached console view is replaced', () => {
      const store = new StateStore(testFilePath);
      store.setSessionOrder(['one', 'two']);
      const view = store.getState();
      Object.defineProperty(view, 'sessionOrder', { value: ['stale'] });
      Object.defineProperty(view, 'tabLayouts', { value: { stale: {} } });
      store.saveNow();
      const saved = JSON.parse(readFileSync(testFilePath, 'utf8'));
      expect(saved.sessionOrder).toEqual(['one', 'two']);
      expect(saved).not.toHaveProperty('tabLayouts');
      expect(store.getSessionOrder()).toEqual(['one', 'two']);
      expect(store.getTabLayouts()).toEqual({});
    });

    it('refuses a second sessions key from application metadata without rotating the good file', () => {
      const store = new StateStore(testFilePath);
      store.setSession('one', createMockSessionState('one'));
      store.saveNow();
      const original = readFileSync(testFilePath, 'utf8');
      Object.assign(store.getState(), { toJSON: () => ({ sessions: {} }) });
      store.setSession('two', createMockSessionState('two'));
      store.saveNow();
      expect(readFileSync(testFilePath, 'utf8')).toBe(original);
      expect(existsSync(testFilePath + '.bak')).toBe(false);
      Reflect.deleteProperty(store.getState(), 'toJSON');
      store.saveNow();
      expect(Object.keys(JSON.parse(readFileSync(testFilePath, 'utf8')).sessions)).toEqual(['one', 'two']);
    });

    it('should produce output identical to JSON.stringify(state)', () => {
      const store = new StateStore(testFilePath);

      // Add sessions and config changes
      store.setSession('s1', createMockSessionState('s1'));
      store.setSession('s2', createMockSessionState('s2'));
      store.setConfig({ maxConcurrentSessions: 5 });
      store.addToGlobalStats(1000, 500, 0.05);

      // Force a save so assembleStateJson is called
      store.saveNow();

      // Read persisted file and compare with full JSON.stringify
      const persisted = JSON.parse(readFileSync(testFilePath, 'utf-8'));
      const fullStringify = JSON.parse(JSON.stringify(store.getState()));

      expect(persisted).toEqual({
        ...fullStringify,
        __providerLaunchIntentsV1: { version: 1, kind: 'observed', rows: {} },
      });
      expect(Object.hasOwn(store.getState(), '__providerLaunchIntentsV1')).toBe(false);
    });

    it('keeps retained legacy fields when publishing the Rust session table', () => {
      const original = new StateStore(testFilePath);
      original.setSession('legacy', createMockSessionState('legacy'));
      original.saveNow();
      const previous = JSON.parse(readFileSync(testFilePath, 'utf8'));
      previous.legacyWorkspaceHints = { tab: 'legacy', entries: ['old workspace'] };
      writeFileSync(testFilePath, JSON.stringify(previous));

      const store = new StateStore(testFilePath);
      store.setSession('current', createMockSessionState('current'));
      store.saveNow();

      const saved = JSON.parse(readFileSync(testFilePath, 'utf8'));
      expect(Object.keys(saved.sessions)).toEqual(['legacy', 'current']);
      expect(saved.legacyWorkspaceHints).toEqual(previous.legacyWorkspaceHints);
    });

    it('keeps the verified disk revision if native main-state assembly fails', () => {
      const store = new StateStore(testFilePath);
      store.setSession('before', createMockSessionState('before'));
      store.saveNow();
      const previous = readFileSync(testFilePath, 'utf8');
      const assembly = vi.spyOn(store as unknown as { assembleStateJson(): string }, 'assembleStateJson');
      assembly.mockImplementationOnce(() => { throw new Error('synthetic assembly failure'); });
      store.setSession('after', createMockSessionState('after'));

      store.saveNow();
      expect(readFileSync(testFilePath, 'utf8')).toBe(previous);
      store.saveNow();
      expect(Object.keys(JSON.parse(readFileSync(testFilePath, 'utf8')).sessions)).toEqual(['before', 'after']);
    });

    it('should correctly persist all sessions after partial update', () => {
      const store = new StateStore(testFilePath);

      // Create 10 sessions
      for (let i = 0; i < 10; i++) {
        store.setSession(`s${i}`, createMockSessionState(`s${i}`));
      }
      store.saveNow();

      // Modify only 1 session
      const updated = createMockSessionState('s3');
      updated.status = 'idle';
      updated.pid = 99999;
      store.setSession('s3', updated);
      store.saveNow();

      // Read from disk and verify all 10 sessions are present and correct
      const persisted = JSON.parse(readFileSync(testFilePath, 'utf-8'));
      expect(Object.keys(persisted.sessions)).toHaveLength(10);

      // The updated session should have the new values
      expect(persisted.sessions['s3'].status).toBe('idle');
      expect(persisted.sessions['s3'].pid).toBe(99999);

      // Other sessions should be unchanged
      for (let i = 0; i < 10; i++) {
        if (i === 3) continue;
        expect(persisted.sessions[`s${i}`].id).toBe(`s${i}`);
        expect(persisted.sessions[`s${i}`].status).toBe('running');
      }
    });

    it('should handle session removal and prune cache correctly', () => {
      const store = new StateStore(testFilePath);

      store.setSession('s1', createMockSessionState('s1'));
      store.setSession('s2', createMockSessionState('s2'));
      store.setSession('s3', createMockSessionState('s3'));
      store.saveNow();

      // Remove s2
      store.removeSession('s2');
      store.saveNow();

      const persisted = JSON.parse(readFileSync(testFilePath, 'utf-8'));
      expect(Object.keys(persisted.sessions)).toHaveLength(2);
      expect(persisted.sessions['s1']).toBeDefined();
      expect(persisted.sessions['s2']).toBeUndefined();
      expect(persisted.sessions['s3']).toBeDefined();

      // Verify round-trip: state in memory matches what's on disk
      const fullStringify = JSON.parse(JSON.stringify(store.getState()));
      expect(persisted).toEqual({
        ...fullStringify,
        __providerLaunchIntentsV1: { version: 1, kind: 'observed', rows: {} },
      });
      expect(Object.hasOwn(store.getState(), '__providerLaunchIntentsV1')).toBe(false);
    });

    it('should persist the last value after rapid updates to the same session', () => {
      const store = new StateStore(testFilePath);

      // Rapidly update the same session 100 times
      for (let i = 0; i < 100; i++) {
        const session = createMockSessionState('rapid');
        session.pid = i;
        store.setSession('rapid', session);
      }

      // Only one save at the end
      store.saveNow();

      const persisted = JSON.parse(readFileSync(testFilePath, 'utf-8'));
      expect(persisted.sessions['rapid']).toBeDefined();
      expect(persisted.sessions['rapid'].pid).toBe(99); // Last value wins
    });
  });
});

// Helper functions to create mock state objects
function createMockSessionState(id: string): SessionState {
  return {
    id,
    workingDir: '/tmp/test',
    status: 'running',
    pid: 12345,
    createdAt: Date.now(),
    caseName: 'test-case',
    mode: 'claude',
  };
}
