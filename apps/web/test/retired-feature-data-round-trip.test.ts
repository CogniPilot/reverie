/**
 * Saved data of the retired auto-respawn, Ralph and task-queue features (SPEC_0007).
 *
 * Nothing reads or produces these values any more. A file saved while the features
 * existed must still load, and writing it back must reproduce it byte for byte.
 */
import { mkdtempSync, readFileSync, rmSync, writeFileSync, existsSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { afterEach, expect, it } from 'vitest';
import { Session } from '../src/session.js';
import { StateStore } from '../src/state-store.js';

const directories: string[] = [];
const sessions: Session[] = [];

afterEach(async () => {
  for (const session of sessions.splice(0)) await session.stop().catch(() => {});
  for (const directory of directories.splice(0)) rmSync(directory, { recursive: true, force: true });
});

function directory(): string {
  const created = mkdtempSync(join(tmpdir(), 'retired-data-'));
  directories.push(created);
  return created;
}

const RESPAWN_CONFIG = {
  enabled: true,
  idleTimeoutMs: 10000,
  updatePrompt: 'continue with the synthetic task',
  interStepDelayMs: 2000,
  sendClear: true,
  sendInit: true,
  kickstartPrompt: 'synthetic kickstart',
  durationMinutes: 90,
};

const RETIRED_SESSION = {
  respawnEnabled: true,
  respawnConfig: RESPAWN_CONFIG,
  ralphEnabled: true,
  ralphAutoEnableDisabled: true,
  ralphCompletionPhrase: 'SYNTHETIC_COMPLETE',
};

/** A state.json as the writer produced it while the retired features existed. */
function oldStateJson(file: string, sessionId: string): string {
  const session = {
    id: sessionId,
    pid: null,
    status: 'stopped',
    workingDir: '/synthetic/case',
    currentTaskId: null,
    createdAt: 1_700_000_000_000,
    lastActivityAt: 1_700_000_100_000,
    name: 'Synthetic saved session',
    mode: 'claude',
    ...RETIRED_SESSION,
    inputTokens: 12,
    outputTokens: 34,
    totalCost: 0.5,
  };
  const tasks = {
    'synthetic-task': {
      id: 'synthetic-task',
      prompt: 'a queued prompt',
      workingDir: '/synthetic/case',
      priority: 3,
      dependencies: [],
      status: 'pending',
      assignedSessionId: null,
      createdAt: 1_700_000_000_500,
      startedAt: null,
      completedAt: null,
      output: '',
      error: null,
    },
  };
  const ralphLoop = {
    status: 'paused',
    startedAt: 1_700_000_000_900,
    minDurationMs: 3_600_000,
    tasksCompleted: 4,
    tasksGenerated: 2,
    lastCheckAt: 1_700_000_050_000,
  };
  const config = {
    pollIntervalMs: 1000,
    defaultTimeoutMs: 300000,
    maxConcurrentSessions: 7,
    stateFilePath: file,
    respawn: {
      idleTimeoutMs: 5000,
      updatePrompt: 'update the docs and CLAUDE.md',
      interStepDelayMs: 1000,
      enabled: false,
      sendClear: true,
      sendInit: true,
    },
    lastUsedCase: 'synthetic-case',
    ralphEnabled: true,
  };
  return (
    '{' +
    [
      `"sessions":{${JSON.stringify(sessionId)}:${JSON.stringify(session)}}`,
      `"tasks":${JSON.stringify(tasks)}`,
      `"ralphLoop":${JSON.stringify(ralphLoop)}`,
      `"config":${JSON.stringify(config)}`,
      '"__providerLaunchIntentsV1":{"version":1,"kind":"observed","rows":{}}',
      '"globalStats":{"totalInputTokens":100,"totalOutputTokens":200,"totalCost":1.5,"totalSessionsCreated":3,"firstRecordedAt":1700000000000,"lastUpdatedAt":1700000200000}',
    ].join(',') +
    '}'
  );
}

it('writes an old state.json back byte for byte', () => {
  const file = join(directory(), 'state.json');
  const saved = oldStateJson(file, 'synthetic-saved');
  writeFileSync(file, saved);

  const store = new StateStore(file);
  expect(store.getSession('synthetic-saved')).toMatchObject(RETIRED_SESSION);
  store.saveNow();
  expect(readFileSync(file, 'utf8')).toBe(saved);

  // A second load of what was written, and a write forced by a real change that is then undone.
  const reloaded = new StateStore(file);
  reloaded.setConfig({ maxConcurrentSessions: 9 });
  reloaded.saveNow();
  expect(readFileSync(file, 'utf8')).not.toBe(saved);
  expect(JSON.parse(readFileSync(file, 'utf8'))).toMatchObject({
    tasks: JSON.parse(saved).tasks,
    ralphLoop: JSON.parse(saved).ralphLoop,
    config: { respawn: JSON.parse(saved).config.respawn, ralphEnabled: true },
    sessions: { 'synthetic-saved': RETIRED_SESSION },
  });
  reloaded.setConfig({ maxConcurrentSessions: 7 });
  reloaded.saveNow();
  expect(readFileSync(file, 'utf8')).toBe(saved);
});

it('keeps the retired fields of a session that is live again and rewritten by its owner', () => {
  const file = join(directory(), 'state.json');
  const session = new Session({ workingDir: '/tmp', mode: 'shell' });
  sessions.push(session);
  writeFileSync(file, oldStateJson(file, session.id));

  const store = new StateStore(file);
  store.setSessionFromOwner(session, session.toPersistedState());
  store.saveNow();

  expect(Object.keys(session.toPersistedState())).not.toEqual(expect.arrayContaining(Object.keys(RETIRED_SESSION)));
  expect(JSON.parse(readFileSync(file, 'utf8')).sessions[session.id]).toMatchObject(RETIRED_SESSION);
  expect(new StateStore(file).getSession(session.id)).toMatchObject(RETIRED_SESSION);
});

it('produces no value of a retired feature in a new state.json', () => {
  const file = join(directory(), 'state.json');
  const session = new Session({ workingDir: '/tmp', mode: 'shell' });
  sessions.push(session);

  const store = new StateStore(file);
  store.setSessionFromOwner(session, session.toPersistedState());
  store.saveNow();

  const written = JSON.parse(readFileSync(file, 'utf8'));
  expect(Object.keys(written)).not.toContain('ralphLoop');
  expect(Object.keys(written.config)).not.toEqual(expect.arrayContaining(['respawn', 'ralphEnabled']));
  expect(Object.keys(written.sessions[session.id])).not.toEqual(expect.arrayContaining(Object.keys(RETIRED_SESSION)));
  expect(existsSync(join(file, '..', 'state-inner.json'))).toBe(false);
});

it('leaves a saved state-inner.json as found', () => {
  const root = directory();
  const file = join(root, 'state.json');
  const innerFile = join(root, 'state-inner.json');
  const inner = JSON.stringify({
    'synthetic-saved': {
      sessionId: 'synthetic-saved',
      enabled: true,
      loopActive: true,
      totalTodos: 2,
      completedTodos: 1,
      completionPhrase: 'SYNTHETIC_COMPLETE',
      expectedPhrase: null,
      todoItems: [{ id: 'todo-1', content: 'a saved todo', status: 'completed', detectedAt: 1_700_000_000_000 }],
      lastUpdated: 1_700_000_100_000,
      messageId: null,
    },
  });
  writeFileSync(file, oldStateJson(file, 'synthetic-saved'));
  writeFileSync(innerFile, inner);

  const store = new StateStore(file);
  store.setConfig({ maxConcurrentSessions: 9 });
  store.flushAll();
  const excluded = new Set<string>();
  expect(store.commitStaleSessionCleanup(store.planStaleSessionCleanup(excluded), excluded).cleaned).toHaveLength(1);
  store.flushAll();

  expect(readFileSync(innerFile, 'utf8')).toBe(inner);
});
