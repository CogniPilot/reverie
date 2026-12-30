import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import * as fs from 'node:fs';
import * as stateFile from '../src/state-file-publication.js';
import { StateFileWriteError } from '../src/state-file-publication.js';
import { tmpdir } from 'node:os';
import { useStateSaveTestClock } from './helpers/state-save-clock.js';
import { dirname, join } from 'node:path';
import { inspect } from 'node:util';
import { spawnSync } from 'node:child_process';
import {
  captureDockerPlanSourceRetirement,
  dockerPlanSourceRetirementMatches,
  dockerPlanSourceRetirementSubject,
  requireDockerPlanSourceRetirement,
} from '../src/docker-plan-source-retirement.js';
import { dockerPlanRetirementFixture } from './helpers/docker-plan-retirement-fixture.js';
import { planTarget } from './helpers/plan-target.js';
import { sessionTerminal } from './helpers/session-terminal.js';
import { AcknowledgedStateWriteError, StateStore, StatePublicationUnconfirmedError } from '../src/state-store.js';
import { Session } from '../src/session.js';
import type { CronJob } from '../src/types/cron.js';
import { createInitialState } from '../src/types.js';
import { nativeOffice, officeModulePath } from '../src/owner-auth/native-module.js';
import { dockerEmployeeProviderSourceDigest } from '../src/docker-employee-source-correlation.js';
import { EmployeeSchema } from '../src/company-types.js';
import type { SessionDocker } from '../src/types.js';

vi.mock('../src/state-file-publication.js', async (original) => {
  const actual = await original<typeof import('../src/state-file-publication.js')>();
  return { ...actual, publishStateFile: vi.fn(actual.publishStateFile), saveStateFile: vi.fn(actual.saveStateFile) };
});
const writer = await vi.importActual<typeof import('../src/state-file-publication.js')>('../src/state-file-publication.js');
const owned: StateStore[] = [];
const retirementFixtures: Awaited<ReturnType<typeof dockerPlanRetirementFixture>>[] = [];
beforeEach(() => {
  vi.mocked(stateFile.publishStateFile).mockImplementation(writer.publishStateFile);
  vi.mocked(stateFile.saveStateFile).mockImplementation(writer.saveStateFile);
  return useStateSaveTestClock();
});
afterEach(async () => {
  vi.mocked(stateFile.publishStateFile).mockImplementation(writer.publishStateFile);
  vi.mocked(stateFile.saveStateFile).mockImplementation(writer.saveStateFile);
  for (const store of owned.splice(0)) if (!store.statePublicationHeld) await store.saveNowAsync();
  for (const f of retirementFixtures.splice(0)) { await f.old.stop(false); await f.target.stop(false); f.engine.close(); }
  vi.useRealTimers();
});

async function pending(file = join(fs.mkdtempSync(join(tmpdir(), 'publication-')), 'state.json')) {
  const store = new StateStore(file);
  owned.push(store);
  const job: CronJob = {
    id: 'watch', name: 'Synthetic watcher', agentType: 'shell', workingDir: '/synthetic',
    promptMode: 'inline_text', inputMode: 'paste', scheduleType: 'interval', intervalMinutes: 60,
    enabled: false, concurrencyPolicy: 'skip_if_same_agent_running', createdAt: 1, updatedAt: 1,
    lastRunAt: null, nextRunAt: null, lastStatus: null, lastDueKey: null,
    watchState: { generation: 'original', failures: 0, pending: { receipt: 'one', utc: 1, events: [] } },
  };
  await store.commitCronWatch(() => store.setCronJob(job.id, job));
  fs.writeFileSync(file + '.bak', fs.readFileSync(file));
  const acknowledge = () => {
    const current = store.getCronJob(job.id)!;
    current.postLastText = 'acknowledged cursor';
    current.watchState = { generation: 'original', failures: 0 };
    store.setCronJob(job.id, current);
  };
  return { file, store, acknowledge };
}

it('refuses a returned checked write without an actual native publication', async () => {
  const { store, file, acknowledge } = await pending();
  const before = fs.readFileSync(file);
  vi.mocked(stateFile.publishStateFile).mockImplementationOnce(() => {});
  await expect(store.commitCronWatch(acknowledge)).rejects.toBeInstanceOf(StatePublicationUnconfirmedError);
  expect(store.statePublicationHeld).toBe(true);
  expect(store.getCronJob('watch')?.watchState?.pending?.receipt).toBe('one');
  expect(fs.readFileSync(file)).toEqual(before);
});

it.each(['async', 'sync'] as const)('refuses a returned %s save without a native publication', async mode => {
  const { store, file } = await pending();
  const before = fs.readFileSync(file);
  store.setConfig({ maxConcurrentSessions: 19 });
  if (mode === 'async') {
    vi.mocked(stateFile.saveStateFile).mockResolvedValueOnce(undefined);
    await expect(store.saveNowAsync()).rejects.toBeInstanceOf(StatePublicationUnconfirmedError);
  } else {
    vi.mocked(stateFile.publishStateFile).mockImplementationOnce(() => {});
    expect(() => store.saveNow()).toThrow(StatePublicationUnconfirmedError);
  }
  expect(store.statePublicationHeld).toBe(true);
  expect(fs.readFileSync(file)).toEqual(before);
});

it('retains a checked hold when the transport reports a definite refusal after native commit', async () => {
  const { store, file, acknowledge } = await pending();
  vi.mocked(stateFile.publishStateFile).mockImplementationOnce((...args) => {
    writer.publishStateFile(...args);
    throw new StateFileWriteError(false, Error('misclassified reply'));
  });
  await expect(store.commitCronWatch(acknowledge)).rejects.toBeInstanceOf(StatePublicationUnconfirmedError);
  expect(store.statePublicationHeld).toBe(true);
  expect(new StateStore(file).getCronJob('watch')?.postLastText).toBe('acknowledged cursor');
  await expect(store.saveNowAsync()).rejects.toBeInstanceOf(StatePublicationUnconfirmedError);
});

it('keeps an ordinary commit held after its transport throws an unclassified error', async () => {
  const { store, file } = await pending();
  store.setConfig({ maxConcurrentSessions: 24 });
  vi.mocked(stateFile.saveStateFile).mockImplementationOnce(async (...args) => {
    await writer.saveStateFile(...args);
    throw new Error('after commit');
  });
  await expect(store.saveNowAsync()).rejects.toBeInstanceOf(StatePublicationUnconfirmedError);
  expect(store.statePublicationHeld).toBe(true);
  expect(new StateStore(file).getConfig().maxConcurrentSessions).toBe(24);
});

it('refuses an earlier checked transport replay even when the state bytes are identical', async () => {
  const { store, file } = await pending();
  const saved = vi.mocked(stateFile.publishStateFile);
  let replay: (() => void) | undefined;
  saved.mockImplementationOnce((...args) => {
    writer.publishStateFile(...args);
    replay = () => writer.publishStateFile(...args);
  });
  await store.commitConfig({ maxConcurrentSessions: 17 });
  const before = fs.statSync(file, { bigint: true }).ino;
  expect(replay).toBeDefined();
  expect(() => replay!()).toThrow();
  expect(fs.statSync(file, { bigint: true }).ino).toBe(before);
  await store.commitConfig({ maxConcurrentSessions: 18 });
  expect(new StateStore(file).getConfig().maxConcurrentSessions).toBe(18);
});

it('persists only explicitly submitted job changes, including nested receipt state', async () => {
  const { store, file } = await pending();
  const job = store.getCronJob('watch')!;
  job.name = 'submitted';
  store.setCronJob(job.id, job);
  job.name = 'after submission';
  store.getCronJobs().watch.name = 'table view';
  delete store.getCronJob(job.id)!.watchState;
  store.setConfig({ maxConcurrentSessions: 12 });
  await store.saveNowAsync();
  for (const saved of [store, new StateStore(file)]) {
    expect(saved.getCronJob(job.id)?.name).toBe('submitted');
    expect(saved.getCronJob(job.id)?.watchState?.pending?.receipt).toBe('one');
  }
});

it('keeps cron keys as own data even when an id has a prototype name', async () => {
  const { store, file } = await pending();
  expect(store.getCronJob('constructor')).toBeNull();
  const job = { ...store.getCronJob('watch')!, id: '__proto__' };
  store.setCronJob(job.id, job);
  await store.saveNowAsync();
  const reopened = new StateStore(file);
  expect(Object.hasOwn(reopened.getCronJobs(), job.id)).toBe(true);
  expect(reopened.getCronJob(job.id)?.name).toBe(job.name);
  reopened.removeCronJob(job.id);
  await reopened.saveNowAsync();
  expect(new StateStore(file).getCronJob(job.id)).toBeNull();
});

it('rejects an older config patch when serialization selects a newer revision', async () => {
  const { store, file } = await pending();
  const initial = store.getConfig();
  const patch = {
    get pollIntervalMs() {
      store.setConfig({ maxConcurrentSessions: 11 });
      return initial.pollIntervalMs + 10;
    },
  };
  expect(() => store.setConfig(patch)).toThrow(/changed/i);
  await store.saveNowAsync();
  expect(new StateStore(file).getConfig()).toEqual({ ...initial, maxConcurrentSessions: 11 });
});

it('rejects an old job patch even after a byte-identical replacement during serialization', async () => {
  const { store, file } = await pending();
  const current = store.getCronJob('watch')!;
  const update = {
    ...current,
    get name() {
      store.setCronJob(current.id, current);
      return 'stale';
    },
  };
  expect(() => store.setCronJob(current.id, update)).toThrow(/changed/i);
  await store.saveNowAsync();
  expect(new StateStore(file).getCronJob(current.id)?.name).toBe(current.name);
});

it('acknowledges the selected configuration even if a later edit arrives before the reply', async () => {
  const { store, file } = await pending();
  vi.mocked(stateFile.publishStateFile).mockImplementationOnce((...args) => {
    writer.publishStateFile(...args);
    store.setConfig({ maxConcurrentSessions: 13 });
  });
  const accepted = await store.commitConfig({ maxConcurrentSessions: 12 });
  expect(accepted.maxConcurrentSessions).toBe(12);
  expect(new StateStore(file).getConfig().maxConcurrentSessions).toBe(12);
  expect(store.getConfig().maxConcurrentSessions).toBe(13);
  await store.saveNowAsync();
  expect(new StateStore(file).getConfig().maxConcurrentSessions).toBe(13);
});

it('refuses to roll back a newer job after an older checked publication fails', async () => {
  const { store, file, acknowledge } = await pending();
  vi.mocked(stateFile.publishStateFile).mockImplementationOnce(() => {
    store.setCronJob('watch', { ...store.getCronJob('watch')!, name: 'newer' });
    throw new StateFileWriteError(false, new Error('synthetic refusal after later edit'));
  });
  await expect(store.commitCronWatch(acknowledge)).rejects.toBeInstanceOf(StatePublicationUnconfirmedError);
  expect(store.statePublicationHeld).toBe(true);
  expect(store.getCronJob('watch')?.name).toBe('newer');
  expect(new StateStore(file).getCronJob('watch')?.watchState?.pending?.receipt).toBe('one');
});

it('preserves retired and extension records independently of the console view', async () => {
  const file = join(fs.mkdtempSync(join(tmpdir(), 'retained-fields-')), 'state.json');
  const wire = { tasks: { one: { name: 'kept' } }, ralphLoop: { data: 3 }, extension: { value: 'kept' } };
  fs.writeFileSync(file, JSON.stringify(wire));
  const store = new StateStore(file);
  owned.push(store);
  Object.assign(store.getState(), { tasks: {}, ralphLoop: null, extension: { value: 'overwritten' } });
  store.setConfig({ maxConcurrentSessions: 42 });
  await store.saveNowAsync();
  expect(JSON.parse(fs.readFileSync(file, 'utf8'))).toMatchObject(wire);
});

it('retains submitted run history and the live watcher during explicit backup recovery', async () => {
  const { store, file } = await pending();
  const run = {
    id: 'r', cronJobId: 'watch', sessionId: null, sessionName: null,
    startedAt: 1, finishedAt: 2, status: 'posted' as const,
    triggerType: 'scheduled' as const, createdSessionUrl: null,
  };
  store.setCronJobRun(run.id, run);
  run.finishedAt = 3;
  store.getCronJobRuns().r.finishedAt = 4;
  delete store.getState().cronJobs!.watch;
  expect(store.recoverFromBackup()).toBe(true);
  await store.saveNowAsync();
  const restored = new StateStore(file);
  expect(restored.getCronJobRuns().r.finishedAt).toBe(2);
  expect(restored.getCronJob('watch')?.watchState?.pending?.receipt).toBe('one');
  expect(restored.getCronJob('watch')?.enabled).toBe(false);
});

it('rejects a pre-reset job edit selected during serialization', async () => {
  const { store, file } = await pending();
  const current = store.getCronJob('watch')!;
  const job = {
    ...current,
    get name() {
      store.reset();
      return 'stale';
    },
  };
  expect(() => store.setCronJob('watch', job)).toThrow(/changed/i);
  await store.saveNowAsync();
  expect(new StateStore(file).getCronJob('watch')).toBeNull();
});

it('consumes each native edit, checkpoint and rollback ticket at most once', async () => {
  const { store } = await pending();
  const records = store['savedSessions'];
  const previous = records.checkpointFields('watcher');
  const edit = records.selectField('cronJobs', 'watch');
  expect(() => records.patchField(edit, '[]')).toThrow();
  expect(() => records.patchField(edit)).toThrow();
  expect(store.getCronJob('watch')).toBeTruthy();
  store.removeCronJob('watch');
  const rollback = records.sealFields(previous);
  expect(() => records.sealFields(previous)).toThrow();
  expect(records.rollbackFields(rollback)).toBe(true);
  expect(records.rollbackFields(rollback)).toBe(false);
  expect(store.getCronJob('watch')?.watchState?.pending?.receipt).toBe('one');
});

it('keeps a plan target invisible until its own state ticket settles', async () => {
  const { store } = await pending();
  const { target, issued } = planTarget();
  const observed: unknown[] = [];
  await store.commitDockerPlanTarget(target, issued, () => observed.push(store.getSession(target.id)));
  expect(observed.length).toBeGreaterThanOrEqual(3);
  expect(observed.every((value) => value === null)).toBe(true);
  expect(store.getSession(target.id)?.name).toBe('replacement');
});

it('pins a queued plan target to the same wire in memory and on disk', async () => {
  const { store, file } = await pending();
  const { target, issued } = planTarget();
  const writing = store.commitDockerPlanTarget(target, issued, () => {});
  target.name = 'changed while queued';
  await writing;
  expect(JSON.parse(fs.readFileSync(file, 'utf8')).sessions[target.id].name).toBe('replacement');
  expect(store.getSession(target.id)?.name).toBe('replacement');
});

it('preserves a target introduced by the guard instead of rolling it back or overwriting it', async () => {
  const { store, file } = await pending();
  const { target, issued } = planTarget();
  const before = fs.readFileSync(file, 'utf8');
  let checks = 0;
  await expect(store.commitDockerPlanTarget(target, issued, () => {
    if (++checks === 2) store.setSession(target.id, { ...target, name: 'later occupant' });
  })).rejects.toThrow('Target saved session publication unconfirmed');
  expect(store.getSession(target.id)?.name).toBe('later occupant');
  expect(fs.readFileSync(file, 'utf8')).toBe(before);
});

it('re-observes the exact published target and refuses a changed target or a foreign session', async () => {
  const { store, file } = await pending();
  const { target, issued } = planTarget();
  const publish = (row: typeof target) => store.commitDockerPlanTarget(row, issued, () => {});
  await publish(target);
  const before = fs.readFileSync(file, 'utf8');
  await publish(target);
  for (const changed of [{ name: 'new occupant' }, { id: 'different-session' }, { owner: 'different-owner' }]) {
    await expect(publish({ ...target, ...changed })).rejects.toThrow('Target saved session publication unconfirmed');
  }
  expect(store.getSession(target.id)?.name).toBe('replacement');
  expect(store.getSession('different-session')).toBeNull();
  expect(fs.readFileSync(file, 'utf8')).toBe(before);
});

it('acknowledges the replacement only after the queued main-state save and its own checked write', async () => {
  const { file, store } = await pending();
  const { target, issued } = planTarget();
  const release = Promise.withResolvers<void>();
  const entered = Promise.withResolvers<void>();
  vi.mocked(stateFile.saveStateFile).mockImplementationOnce(async (...args) => {
    entered.resolve();
    await release.promise;
    await writer.saveStateFile(...args);
  });
  store.save();
  const ordinary = store.saveNowAsync();
  await entered.promise;
  const acknowledge = vi.fn(() => {
    expect(JSON.parse(fs.readFileSync(file, 'utf8')).sessions[target.id]).toMatchObject({ id: target.id });
  });
  const replacement = store.commitDockerPlanTarget(target, issued, () => {}).then(acknowledge);
  try {
    await vi.advanceTimersByTimeAsync(0);
    expect(store.getSession(target.id)).toBeNull();
    expect(acknowledge).not.toHaveBeenCalled();
    expect(JSON.parse(fs.readFileSync(file, 'utf8')).sessions[target.id]).toBeUndefined();
  } finally {
    release.resolve();
  }
  await Promise.all([ordinary, replacement]);
  expect(acknowledge).toHaveBeenCalledOnce();
});

it('holds the plan move and restores its in-memory target when the main write is refused', async () => {
  const { file, store } = await pending();
  const { target, issued } = planTarget();
  const before = fs.readFileSync(file, 'utf8');
  vi.mocked(stateFile.publishStateFile).mockImplementationOnce(() => {
    throw new StateFileWriteError(false, new Error('synthetic state write refusal'));
  });
  await expect(store.commitDockerPlanTarget(target, issued, () => {}))
    .rejects.toThrow('Target saved session publication unconfirmed');
  expect(store.getSession(target.id)).toBeNull();
  expect(fs.readFileSync(file, 'utf8')).toBe(before);
});

const adoptionIds = {
  employee: '10000000-0000-4000-8000-000000000001',
  session: '20000000-0000-4000-8000-000000000002',
  operation: '30000000-0000-4000-8000-000000000003',
  credential: '40000000-0000-4000-8000-000000000004',
  earlier: '50000000-0000-4000-8000-000000000005',
  fresh: '60000000-0000-4000-8000-000000000006',
  generation: '70000000-0000-4000-8000-000000000007',
};

async function awaitingBoxedAdoption(root: string) {
  const ids = adoptionIds;
  const store = new StateStore(join(root, 'state.json'));
  const destination = {
    imageId: 'sha256:' + 'a'.repeat(64),
    containerId: 'b'.repeat(64),
    home: { type: 'bind', source: '/synthetic/home', destination: '/home/agent', readWrite: true },
  };
  const docker: SessionDocker = {
    hostId: 'boxed', label: 'Boxed', engine: 'docker', image: destination.imageId, containerName: destination.containerId,
    hostWorkspacePath: '/', containerWorkdir: '/synthetic/work', network: 'bridge', mountCredentials: false,
    hooksEnabled: false, resumeOnStart: true, owned: false, daemonHost: 'unix:///run/reverie-engine/docker.sock',
    continuation: {
      operationId: ids.operation, employeeId: ids.employee, sessionGeneration: 5,
      clientManifestDigest: 'c'.repeat(64), apiUrl: 'http://boxed-office:3000',
    },
  };
  const session = new Session({
    id: ids.session, workingDir: docker.containerWorkdir, mode: 'claude',
    docker, publicationStore: store, claudeSessionChain: [ids.earlier],
  });
  const saved = { ...session.toPersistedState(), status: 'idle' as const };
  store.setSession(ids.session, saved);
  await store.saveNowAsync();

  const policy = { pool: { minimum: 1, maximum: 8 } };
  const native = nativeOffice();
  const employee = EmployeeSchema.parse({
    id: ids.employee, name: 'Casey', sessionId: ids.session, sessionGeneration: 5,
    createdAt: 1, icon: 'C', position: 'Engineer', expertise: ['Testing'],
    desiredRunning: true, runtimeRecipe: { mode: 'claude', workingDir: docker.containerWorkdir },
    dockerBinding: {
      version: 1, operationId: ids.operation, credentialId: ids.credential, sessionId: ids.session,
      sessionGeneration: 5, containerId: destination.containerId, imageId: destination.imageId,
      originalDigest: native.officeDockerDigest(JSON.stringify(destination)),
      policyDigest: native.officeDockerDigest(JSON.stringify(policy)),
    },
  });
  const sourceDigest = dockerEmployeeProviderSourceDigest(employee, saved);
  fs.writeFileSync(join(root, 'company.json'), JSON.stringify({
    employees: [employee],
    dockerEmployeeContinuations: [{
      version: 2, employeeId: ids.employee, credentialId: ids.credential, phase: 'ready', destination, policy,
      request: { sessionId: ids.session, sessionGeneration: 5, operationId: ids.operation },
      sourceDigest, providerSourceDigest: sourceDigest,
    }],
  }), { mode: 0o600 });
  fs.writeFileSync(join(root, `boxed-provider-recovery-${ids.session}.json`), JSON.stringify({
    version: 1, session: ids.session, continuation: ids.operation, originalConversation: ids.earlier,
    binding: Array<number>(32).fill(4), freshConversation: ids.fresh, phase: 'freshObserved',
    originalDecision: {
      pane: JSON.stringify({ paneId: '%2', panePid: 41, paneStartTicks: '156',
        hooks: { kind: 'generation', generation: 'earlier-hook' } }),
      selection: 'exit',
    },
    start: {
      generation: ids.generation, launchBinding: Array<number>(32).fill(5), providerBinding: Array<number>(32).fill(6),
      replacement: {
        paneId: '%2', panePid: 42, paneStartTicks: '160', incarnation: '{"Pid":8,"Running":true}', sourceDigest,
      },
    },
  }), { mode: 0o600 });
  const offer = native.officeBoxedRecoveryAdoption(root, ids.session);
  if (offer == null) throw Error('The native store did not observe the synthetic adoption offer');
  return { store, session, offer };
}

it.each([true, false])('reopens the boxed adoption writer only when the lost reply left the exact revision (%s)', async committed => {
  const root = fs.mkdtempSync(join(tmpdir(), 'boxed-adoption-'));
  let original: Session | undefined;
  try {
    const { store, session, offer } = await awaitingBoxedAdoption(root);
    original = session;
    const ids = adoptionIds;
    vi.mocked(stateFile.publishStateFile).mockImplementationOnce((...args) => {
      if (committed) writer.publishStateFile(...args);
      throw new StateFileWriteError(true, new Error('synthetic boxed adoption reply loss'));
    });
    const publish = store.commitBoxedRecoveryAdoption(session, offer, () => {
      session.adoptClaudeSessionId(ids.fresh, { firstHand: true });
    }, () => {});
    if (committed) {
      await publish;
      expect(store.statePublicationHeld).toBe(false);
      expect(store.getSession(ids.session)?.claudeSessionChain).toEqual([ids.earlier, ids.fresh]);
      await store.commitConfig({ maxConcurrentSessions: 7 });
      const reopened = new StateStore(join(root, 'state.json'));
      expect(reopened.getConfig().maxConcurrentSessions).toBe(7);
      expect(reopened.getSession(ids.session)?.claudeSessionChain).toEqual([ids.earlier, ids.fresh]);
    } else {
      await expect(publish).rejects.toBeInstanceOf(StatePublicationUnconfirmedError);
      expect(store.statePublicationHeld).toBe(true);
      await expect(store.commitConfig({ maxConcurrentSessions: 7 })).rejects.toBeInstanceOf(StatePublicationUnconfirmedError);
      expect(new StateStore(join(root, 'state.json')).getSession(ids.session)?.claudeSessionChain).toEqual([ids.earlier]);
    }
    expect(nativeOffice().officeBoxedRecoveryPending(root, ids.session)).toBe(true);
  } finally {
    await original?.stop(false);
    fs.rmSync(root, { recursive: true, force: true });
  }
});

it.each(['rename-reply', 'directory-sync', 'directory-close'] as const)(
  'retains an uncertain acknowledged %s publication against every cached main-state writer', async (fault) => {
    const x = await pending();
    vi.mocked(stateFile.publishStateFile).mockImplementationOnce((...args) => {
      writer.publishStateFile(...args);
      throw new StateFileWriteError(true, new Error('synthetic ' + fault));
    });
    const commit = x.store.commitCronWatch(x.acknowledge);
    const queued = x.store.saveNowAsync();
    await expect(commit).rejects.toBeInstanceOf(StatePublicationUnconfirmedError);
    await expect(queued).rejects.toBeInstanceOf(StatePublicationUnconfirmedError);
    expect(x.store.statePublicationHeld).toBe(true);
    expect(x.store.getCronJob('watch')?.watchState?.pending?.receipt).toBe('one');
    expect(x.store.getCronJob('watch')?.postLastText).toBeUndefined();
    const published = fs.readFileSync(x.file, 'utf8');
    expect(JSON.parse(published).cronJobs.watch.postLastText).toBe('acknowledged cursor');
    // Ordinary mutation, debounce, explicit flush, backup and circuit reset cannot replay old memory.
    x.store.setConfig({ maxConcurrentSessions: 7 });
    await vi.advanceTimersByTimeAsync(1000);
    await expect(x.store.saveNowAsync()).rejects.toBeInstanceOf(StatePublicationUnconfirmedError);
    expect(() => x.store.saveNow()).toThrow(StatePublicationUnconfirmedError);
    expect(() => x.store.flush()).toThrow(StatePublicationUnconfirmedError);
    expect(x.store.recoverFromBackup()).toBe(false);
    expect(() => x.store.resetCircuitBreaker()).toThrow(StatePublicationUnconfirmedError);
    const beforeReset = x.store.getState();
    expect(() => x.store.reset()).toThrow(StatePublicationUnconfirmedError);
    expect(x.store.getState()).toBe(beforeReset);
    const mutate = vi.fn();
    await expect(x.store.commitCronWatch(mutate)).rejects.toBeInstanceOf(StatePublicationUnconfirmedError);
    expect(mutate).not.toHaveBeenCalled();
    expect(fs.readFileSync(x.file, 'utf8')).toBe(published);
    expect(fs.readFileSync(x.file + '.bak', 'utf8')).not.toBe(published);
  }
);

it.each([false, true])('routes consuming-close uncertainty to the hold only after publication (%s)', async uncertain => {
  const x = await pending();
  vi.mocked(stateFile.publishStateFile).mockImplementationOnce((...args) => {
    if (uncertain) writer.publishStateFile(...args);
    throw new StateFileWriteError(uncertain, new Error('synthetic consuming close failure'));
  });
  await expect(x.store.commitCronWatch(x.acknowledge)).rejects.toThrow();
  expect(x.store.statePublicationHeld).toBe(uncertain);
});

it('a known pre-rename sync refusal retains pending evidence and allows a later checked commit', async () => {
  const x = await pending(), before = fs.readFileSync(x.file, 'utf8');
  vi.mocked(stateFile.publishStateFile).mockImplementationOnce(() => {
    throw new StateFileWriteError(false, new Error('synthetic temp sync error'));
  });
  await expect(x.store.commitCronWatch(x.acknowledge)).rejects.toThrow('delivery held');
  expect(x.store.statePublicationHeld).toBe(false);
  expect(fs.readFileSync(x.file, 'utf8')).toBe(before);
  expect(x.store.getCronJob('watch')?.watchState?.pending?.receipt).toBe('one');
  await x.store.commitCronWatch(x.acknowledge);
  expect(new StateStore(x.file).getCronJob('watch')?.postLastText).toBe('acknowledged cursor');
});

it('a refused mutation does not acquire a publication fence or publish a new cursor', async () => {
  const x = await pending(), before = fs.readFileSync(x.file, 'utf8');
  const rename = vi.mocked(stateFile.publishStateFile).mock.calls.length;
  await expect(x.store.commitCronWatch(() => { x.acknowledge(); throw new Error('authority revoked'); })).rejects.toThrow();
  expect(x.store.statePublicationHeld).toBe(false);
  expect(stateFile.publishStateFile).toHaveBeenCalledTimes(rename);
  expect(fs.readFileSync(x.file, 'utf8')).toBe(before);
  await x.store.commitCronWatch(x.acknowledge);
});

it('retains both exact states when a first intent may have committed before its reply was lost', async () => {
  const x = await pending();
  const old = x.store.getCronJob('watch')!;
  delete old.watchState;
  x.store.setCronJob(old.id, old);
  await x.store.saveNowAsync();
  vi.mocked(stateFile.publishStateFile).mockImplementationOnce((...args) => {
    writer.publishStateFile(...args); throw new StateFileWriteError(true, new Error('synthetic first intent reply loss'));
  });
  const error = await x.store.commitCronWatch(() => {
    const job = x.store.getCronJob('watch')!;
    job.watchState = { generation: 'original', failures: 0,
      pending: { receipt: 'original-attempt', utc: 1, events: [] } };
    x.store.setCronJob(job.id, job);
  }).catch((failure: unknown) => failure);
  expect(error).toBeInstanceOf(StatePublicationUnconfirmedError);
  const cause = (error as StatePublicationUnconfirmedError).getPrivateEvidenceForReconciliation() as {
    watcherPublication: { before: string; attempted: string }; cleanupErrors: readonly unknown[];
  };
  expect(Object.isFrozen(cause)).toBe(true);
  expect(Object.isFrozen(cause.watcherPublication)).toBe(true);
  expect(inspect(error)).not.toContain('original-attempt');
  expect(JSON.stringify(error)).not.toContain('original-attempt');
  expect(JSON.parse(cause.watcherPublication.before).cronJobs.watch.watchState).toBeUndefined();
  expect(JSON.parse(cause.watcherPublication.attempted).cronJobs.watch.watchState.pending.receipt)
    .toBe('original-attempt');
  expect(x.store.statePublicationHeld).toBe(true);
  expect(JSON.parse(fs.readFileSync(x.file, 'utf8')).cronJobs.watch.watchState.pending.receipt)
    .toBe('original-attempt');
});

it('a checked write preserves an edit made by the native publication guard after the snapshot', async () => {
  const { store, file } = await pending();
  const { target, issued } = planTarget('registered');
  let checks = 0;
  await store.commitDockerPlanTarget(target, issued, () => {
    if (++checks === 2) store.setConfig({ maxConcurrentSessions: 73 });
  });
  expect(checks).toBeGreaterThanOrEqual(3);
  expect(new StateStore(file).getConfig().maxConcurrentSessions).not.toBe(73);
  await vi.advanceTimersByTimeAsync(500);
  await store['serializeWrite'](() => undefined);
  const reopened = new StateStore(file);
  expect(reopened.getConfig().maxConcurrentSessions).toBe(73);
  expect(reopened.getSession(target.id)?.name).toBe('registered');
});

it('holds ordinary saves when the checked mutation cannot be rolled back', async () => {
  const { store, file } = await pending();
  const before = fs.readFileSync(file, 'utf8');
  store.setConfig({ maxConcurrentSessions: 73 });
  const failure = await store.commitCronWatch(() => {
    vi.spyOn(store['savedSessions'], 'rollbackFields').mockReturnValueOnce(false);
    throw new Error('synthetic mutation failure');
  }).catch((error: unknown) => error);
  expect(failure).toBeInstanceOf(StatePublicationUnconfirmedError);
  const evidence = (failure as StatePublicationUnconfirmedError).getPrivateEvidenceForReconciliation() as {
    error: Error; cleanupErrors: unknown[];
  };
  expect(evidence.error.message).toBe('synthetic mutation failure');
  expect(evidence.cleanupErrors).toHaveLength(1);
  await vi.advanceTimersByTimeAsync(61_000);
  await expect(store.saveNowAsync()).rejects.toBe(failure);
  expect(fs.readFileSync(file, 'utf8')).toBe(before);
});

it('invalidates queued timer deliveries on staging, replacement, cancellation and hold', () => {
  const publication = new (nativeOffice().OfficeMainStatePublication)(join(tmpdir(), 'synthetic-timer.json'));
  const first = publication.requestSave(0)!;
  expect(first.delayMs).toBe(500);
  expect(publication.requestSave(100)).toBeFalsy();
  publication.stageChecked();
  expect(first.consume()).toBe(false);
  const restored = publication.declineChecked(200)!;
  expect(restored.delayMs).toBe(300);
  const early = publication.takeSave(300, true);
  if (typeof early === 'string') throw new Error('The original deadline was lost');
  expect(restored.consume()).toBe(false);
  expect(early.delayMs).toBe(200);
  publication.cancelSaves();
  expect(early.consume()).toBe(false);

  const retry = publication.recordFailure(500).wake;
  expect(retry.retry).toBe(true);
  const edit = publication.resetRetry(600)!;
  expect(retry.consume()).toBe(false);
  expect(edit.retry).toBe(false);
  expect(publication.rejectSubmission(true)).toBe(true);
  expect(edit.consume()).toBe(false);
  expect(publication.requestSave(700)).toBeFalsy();
});

it('keeps an ordinary save alive through delivery exactly once and lets a retry exit', () => {
  const child = spawnSync(process.execPath, ['-e', `
    const { OfficeMainStatePublication } = require(process.argv[1]);
    const writer = new OfficeMainStatePublication('unused.json');
    const wake = writer.requestSave(0);
    writer.requestSave(100);
    wake.listen(() => {
      console.log(wake.consume(), wake.consume(), writer.takeSave(500, true));
      let retry;
      for (let i = 0; i < 12; i++) retry = writer.recordFailure(500).wake;
      retry.listen(() => console.log('unexpected retry'));
    });
    wake.listen(() => console.log('duplicate listener'));
  `, officeModulePath()], { encoding: 'utf8', timeout: 10_000, env: {} });
  expect(child.error).toBeUndefined();
  expect(child.status, child.stderr).toBe(0);
  expect(child.stdout.trim()).toBe('true false write');
}, 15_000);

it('keeps each native write bound to its publisher through handoff and repeated release', async () => {
  const { file } = await pending();
  const { OfficeMainStatePublication, OfficeStateSessions } = nativeOffice();
  const publication = new OfficeMainStatePublication(file);
  const other = new OfficeMainStatePublication(file);
  const defaults = JSON.stringify(createInitialState());
  const saved = new OfficeStateSessions();
  const first = publication.tryWrite()!;
  const second = publication.queueWrite();
  const third = publication.queueWrite();
  expect(publication.pendingWrites()).toBe(3);
  expect(other.pendingWrites()).toBe(0);
  expect(() => other.fresh(first, defaults)).toThrow('Original state writer required');
  expect(() => other.importBackup(first, defaults, saved)).toThrow('Original state writer required');
  first.release();
  expect(publication.tryWrite()).toBeFalsy();
  const next = await second;
  first.release();
  expect(publication.pendingWrites()).toBe(2);
  expect(() => publication.fresh(first, defaults)).toThrow('Original state writer required');
  expect(() => publication.importBackup(first, defaults, saved)).toThrow('Original state writer required');
  expect(publication.fresh(next, defaults)).toBeDefined();
  next.release();
  const last = await third;
  expect(publication.pendingWrites()).toBe(1);
  last.release();
  expect(publication.pendingWrites()).toBe(0);
});

it('keeps a queued watcher ahead of synchronous changes after the first mutation throws', async () => {
  const { store, acknowledge, file } = await pending();
  const refusal = new Error('synthetic refusal');
  const first = store.commitCronWatch(() => { throw refusal; });
  const second = store.commitCronWatch(acknowledge);
  expect(store.pendingStateWrites).toBe(2);
  expect(store.recoverFromBackup()).toBe(false);
  expect(() => store.reset()).toThrow('in progress');
  const error = await first.catch((cause: unknown) => cause);
  expect(error).toBeInstanceOf(AcknowledgedStateWriteError);
  if (!(error instanceof AcknowledgedStateWriteError)) throw new Error('Expected the private watcher failure');
  expect(error.message).toBe('Watcher state commit unconfirmed; delivery held');
  expect(inspect(error)).not.toContain(refusal.message);
  const evidence = error.getPrivateEvidenceForReconciliation() as { error: unknown; cleanupErrors: unknown[] };
  expect(evidence.error).toBe(refusal);
  expect(evidence.cleanupErrors).toEqual([]);
  await second;
  expect(store.statePublicationHeld).toBe(false);
  expect(store.pendingStateWrites).toBe(0);
  expect(new StateStore(file).getCronJob('watch')?.postLastText).toBe('acknowledged cursor');
});

it('refuses reentrant reset while a synchronous save owns the original snapshot', async () => {
  const { store, file } = await pending();
  store.setConfig({ maxConcurrentSessions: 7 });
  const original = store.getState();
  let resetError: unknown;
  vi.mocked(stateFile.publishStateFile).mockImplementationOnce((...args) => {
    try { store.reset(); } catch (error) { resetError = error; }
    writer.publishStateFile(...args);
  });
  store.saveNow();
  expect(resetError).toBeInstanceOf(Error);
  expect((resetError as Error).message).toContain('in progress');
  expect(store.getState()).toBe(original);
  expect(store.getConfig().maxConcurrentSessions).toBe(7);
  expect(new StateStore(file).getConfig().maxConcurrentSessions).toBe(7);
  expect(store.getCronJob('watch')?.watchState?.generation).toBe('original');
  expect(store.statePublicationHeld).toBe(false);
});

it('refuses reset before changing memory while an actual asynchronous writer owns a snapshot', async () => {
  const x = await pending();
  x.store.setConfig({ maxConcurrentSessions: 7 });
  let entered!: () => void, release!: () => void;
  const writing = new Promise<void>(resolve => { entered = resolve; });
  const gate = new Promise<void>(resolve => { release = resolve; });
  vi.mocked(stateFile.saveStateFile).mockImplementationOnce(async (...args) => {
    entered(); await gate; await writer.saveStateFile(...args);
  });
  const pendingWrite = x.store.saveNowAsync();
  await writing;
  const before = x.store.getState();
  try {
    expect(() => x.store.reset()).toThrow('in progress');
    expect(x.store.getState()).toBe(before);
  } finally { release(); await pendingWrite; }
  expect(x.store.statePublicationHeld).toBe(false);
  expect(new StateStore(x.file).getConfig().maxConcurrentSessions).toBe(7);
});

it.each(['sync', 'async'] as const)('fences an uncertain ordinary %s rename before a queued acknowledged intent', async mode => {
  const x = await pending();
  x.store.setConfig({ maxConcurrentSessions: 7 });
  let pendingWrite: Promise<void>;
  if (mode === 'sync') {
    vi.mocked(stateFile.publishStateFile).mockImplementationOnce((...args) => {
      writer.publishStateFile(...args); throw new StateFileWriteError(true, new Error('synthetic ordinary sync reply loss'));
    });
    expect(() => x.store.saveNow()).toThrow(StatePublicationUnconfirmedError);
    pendingWrite = Promise.resolve();
  } else {
    vi.mocked(stateFile.saveStateFile).mockImplementationOnce(async (...args) => {
      await writer.saveStateFile(...args); throw new StateFileWriteError(true, new Error('synthetic ordinary async reply loss'));
    });
    pendingWrite = x.store.saveNowAsync();
  }
  const mutate = vi.fn(x.acknowledge);
  const intent = x.store.commitCronWatch(mutate);
  if (mode === 'async') await expect(pendingWrite).rejects.toBeInstanceOf(StatePublicationUnconfirmedError);
  await expect(intent).rejects.toBeInstanceOf(StatePublicationUnconfirmedError);
  expect(mutate).not.toHaveBeenCalled();
  expect(x.store.statePublicationHeld).toBe(true);
});

it.each(['sync', 'async'] as const)('retains ordinary %s primary and cleanup failures together', async mode => {
  const x = await pending();
  x.store.setConfig({ maxConcurrentSessions: 7 });
  const primary = new Error('synthetic rename uncertainty');
  const cleanup = new Error('synthetic unlink failure');
  let failure: unknown;
  if (mode === 'sync') {
    vi.mocked(stateFile.publishStateFile).mockImplementationOnce(() => { throw new StateFileWriteError(true, primary, [cleanup]); });
    try { x.store.saveNow(); } catch (error) { failure = error; }
  } else {
    vi.mocked(stateFile.saveStateFile).mockRejectedValueOnce(new StateFileWriteError(true, primary, [cleanup]));
    failure = await x.store.saveNowAsync().catch((error: unknown) => error);
  }
  expect(failure).toBeInstanceOf(StatePublicationUnconfirmedError);
  expect((failure as StatePublicationUnconfirmedError).getPrivateEvidenceForReconciliation())
    .toEqual({ error: primary, cleanupErrors: [cleanup] });
});

it.each(['state', 'parent.json/state', 'state.json'])(
  'a full flush cannot overwrite a fenced main file or its saved inner state at %s', async name => {
    const directory = fs.mkdtempSync(join(tmpdir(), 'publication-inner-'));
    const file = join(directory, name);
    const innerFile = file.endsWith('.json') ? file.slice(0, -5) + '-inner.json' : file + '-inner.json';
    const savedInner = '{"synthetic-inner":{"sessionId":"synthetic-inner","enabled":true}}';
    fs.mkdirSync(dirname(innerFile), { recursive: true });
    fs.writeFileSync(innerFile, savedInner);
    const x = await pending(file);
    vi.mocked(stateFile.publishStateFile).mockImplementationOnce((...args) => {
      writer.publishStateFile(...args); throw new StateFileWriteError(true, new Error('synthetic main publication reply loss'));
    });
    await expect(x.store.commitCronWatch(x.acknowledge)).rejects.toBeInstanceOf(StatePublicationUnconfirmedError);
    const published = fs.readFileSync(file, 'utf8');
    x.store.flushAll();
    expect(fs.readFileSync(file, 'utf8')).toBe(published);
    expect(fs.readFileSync(innerFile, 'utf8')).toBe(savedInner);
    const restored = new StateStore(file);
    expect(restored.getCronJob('watch')?.postLastText).toBe('acknowledged cursor');
    expect(fs.readFileSync(innerFile, 'utf8')).toBe(savedInner);
  }
);

it('writes an extensionless custom state file and creates no inner state beside it', () => {
  const file = join(fs.mkdtempSync(join(tmpdir(), 'publication-distinct-')), 'state');
  const store = new StateStore(file);
  owned.push(store);
  store.setConfig({ maxConcurrentSessions: 7 });
  store.flushAll();
  expect(JSON.parse(fs.readFileSync(file, 'utf8')).config?.maxConcurrentSessions).toBe(7);
  expect(fs.existsSync(file + '-inner.json')).toBe(false);
});

it('notifies a fixed hold once after installing its fence and isolates subscriber failures', async () => {
  const x = await pending();
  expect(x.store.getStatePublicationStatus()).toEqual({ version: 1, kind: 'no-hold-observed' });
  const removed = vi.fn();
  const remove = x.store.onStatePublicationHold(removed);
  remove();
  remove();
  const observations: Array<{ held: boolean; frozen: boolean }> = [];
  const observed = vi.fn((status) => {
    observations.push({ held: x.store.statePublicationHeld, frozen: Object.isFrozen(status) });
  });
  const logs = vi.spyOn(console, 'error').mockImplementation(() => {});
  const secret = 'PRIVATE_SUBSCRIBER_AND_STATE_EVIDENCE';
  x.store.onStatePublicationHold(() => {
    throw new Error(secret);
  });
  x.store.onStatePublicationHold(async () => {
    throw new Error(secret);
  });
  const unsubscribe = x.store.onStatePublicationHold(observed);
  vi.mocked(stateFile.publishStateFile).mockImplementationOnce((...args) => {
    writer.publishStateFile(...args);
    throw new StateFileWriteError(true, new Error(secret));
  });
  const failure = await x.store.commitCronWatch(x.acknowledge).catch((error: unknown) => error);
  expect(failure).toBeInstanceOf(StatePublicationUnconfirmedError);
  expect(observed).toHaveBeenCalledExactlyOnceWith({ version: 1, kind: 'unconfirmed' });
  expect(observations).toEqual([{ held: true, frozen: true }]);
  expect(removed).not.toHaveBeenCalled();
  expect(x.store.getStatePublicationStatus()).toEqual({ version: 1, kind: 'unconfirmed' });
  await expect(x.store.saveNowAsync()).rejects.toBe(failure);
  expect(observed).toHaveBeenCalledOnce();
  expect(JSON.stringify(logs.mock.calls)).not.toContain(secret);
  expect(inspect(failure)).not.toContain(secret);
  unsubscribe();
  unsubscribe();
  logs.mockRestore();
});


it('retains the original publication error and still notifies when its first diagnostic logger throws', async () => {
  const x = await pending();
  const publicationFailure = new Error('PRIVATE_ORIGINAL_PUBLICATION');
  const logger = vi.spyOn(console, 'error').mockImplementation(() => {
    throw new Error('PRIVATE_LOGGER_FAILURE');
  });
  const observed = vi.fn();
  x.store.onStatePublicationHold(() => {
    throw new Error('PRIVATE_OBSERVER_FAILURE');
  });
  x.store.onStatePublicationHold(observed);
  try {
    vi.mocked(stateFile.publishStateFile).mockImplementationOnce((...args) => {
      writer.publishStateFile(...args);
      throw new StateFileWriteError(true, publicationFailure);
    });
    const failure: unknown = await x.store.commitCronWatch(x.acknowledge).catch((error: unknown) => error);
    expect(failure).toBeInstanceOf(StatePublicationUnconfirmedError);
    if (!(failure instanceof StatePublicationUnconfirmedError))
      throw new Error('Original publication error was replaced');
    expect(failure.getPrivateEvidenceForReconciliation()).toMatchObject({ error: publicationFailure });
    expect(x.store.statePublicationHeld).toBe(true);
    expect(observed).toHaveBeenCalledExactlyOnceWith({ version: 1, kind: 'unconfirmed' });
    await expect(x.store.saveNowAsync()).rejects.toBe(failure);
    expect(JSON.stringify(logger.mock.calls)).not.toContain('PRIVATE_');
    expect(inspect(failure)).not.toContain('PRIVATE_');
  } finally {
    logger.mockRestore();
  }
});

/** These proofs are earned by the real source reader, storage/installer observers
 * and Engine through controlled Docker replies. No private constructor is mocked. */
async function retirementBoundary() {
  const f = await dockerPlanRetirementFixture();
  retirementFixtures.push(f);
  const file = join(fs.mkdtempSync(join(tmpdir(), 'retirement-publication-')), 'state.json'),
    store = new StateStore(file);
  owned.push(store);
  const source = {
    id: f.old.id, pid: null, status: 'idle' as const, currentTaskId: null,
    createdAt: 1, lastActivityAt: 2, workingDir: '/synthetic', mode: 'claude' as const,
    docker: f.docker(true), claudeSessionChain: ['historical-thread'], lastSubmitAt: 123,
    pinned: true, name: 'Original conversation',
  };
  const target = { ...source, id: f.target.id, docker: f.docker(),
    claudeSessionChain: ['target-thread'], name: 'Current target' };
  store.setSession(source.id, source); store.setSession(target.id, target);
  await store.saveNowAsync();
  vi.mocked(stateFile.publishStateFile).mockClear();
  vi.mocked(f.command.create).mockClear();
  vi.mocked(f.command.run).mockClear();
  return { ...f, file, store, source, targetState: target };
}
it('binds source retirement to the original native proof, matching Docker tuple and exact Session', async () => {
  const f = await retirementBoundary();
  const scope = dockerPlanSourceRetirementSubject(f.proof);
  expect(requireDockerPlanSourceRetirement(f.proof, f.old)).toBe(scope);
  expect(() => requireDockerPlanSourceRetirement(f.proof, f.target)).toThrow(/original source Session changed/);
  expect(() => requireDockerPlanSourceRetirement(scope, f.old)).toThrow(/proof required/);
  expect(() => dockerPlanSourceRetirementSubject(scope)).toThrow(/proof required/);
  const source = f.docker(true);
  expect(dockerPlanSourceRetirementMatches(source, scope)).toBe(true);
  for (const changed of [
    undefined,
    f.docker(),
    { ...source, continuation: undefined },
    { ...source, image: 'other' },
    { ...source, continuation: { ...source.continuation!, sessionGeneration: scope.source.sessionGeneration + 1 } },
    { ...source, continuation: { ...source.continuation!, clientManifestDigest: '0'.repeat(64) } },
  ]) expect(dockerPlanSourceRetirementMatches(changed, scope)).toBe(false);
  expect(stateFile.publishStateFile).not.toHaveBeenCalled();
});

it('requires the completed move and original published destination before capturing source retirement', async () => {
  const f = await retirementBoundary();
  const capture = (record: typeof f.record, target = f.target) =>
    captureDockerPlanSourceRetirement(record, f.state, f.sourceProof, f.view, f.old, target, () => {});
  expect(() => capture({ ...f.record, newSession: f.old.id })).toThrow(/published original plan completion/);
  expect(() => capture({ ...f.record, oldSession: f.target.id })).toThrow(/published original plan completion/);
  expect(() => capture(f.record, f.old)).toThrow(/retirement tuple changed/);
  expect(stateFile.publishStateFile).not.toHaveBeenCalled();
});

it('acknowledges a genuinely stopped source and exited local transport without changing target or saved history', async () => {
  const f = await retirementBoundary();
  const child = spawnSync(process.execPath, ['-e', ''], { env: {}, stdio: 'ignore' });
  expect(child.status).toBe(0);
  expect(fs.existsSync('/proc/' + child.pid)).toBe(false);
  (f.old as unknown as { _pid: number | null })._pid = child.pid;
  expect(f.old.canRetireDockerPlanSourceView(f.proof)).toBe(true);
  f.old.retireDockerPlanSourceView(f.proof);
  await f.store.commitDockerPlanSourceRetirement(f.proof, f.old, false, () => {});
  expect(f.store.getSession(f.old.id)?.nativePlanRetiredBy).toBeUndefined();
  await f.store.commitDockerPlanSourceRetirement(f.proof, f.old, true, () => {});
  expect(f.store.statePublicationHeld).toBe(false);
  const restored = new StateStore(f.file); owned.push(restored);
  expect(restored.getSession(f.old.id)).toEqual({ ...f.source,
    status: 'stopped', pid: null, providerDispatchHeld: true, terminalInputHeld: true,
    nativePlanRetiredBy: f.record.id });
  expect(restored.getSession(f.target.id)).toEqual(f.targetState);
  expect(f.old.pid).toBeNull();
  expect(f.old.providerDispatchHeld).toBe(true);
  expect(f.old.terminalInputHeld).toBe(true);
  expect(f.command.create).not.toHaveBeenCalled();
  expect(f.command.run).not.toHaveBeenCalled();
});
it('refuses saved Docker tuple replacement before the first retirement write', async () => {
  const f = await retirementBoundary();
  const changed = { ...f.source, docker: { ...f.source.docker, containerName: 'c'.repeat(64) } };
  f.store.setSession(f.old.id, changed); await f.store.saveNowAsync();
  vi.mocked(stateFile.publishStateFile).mockClear();
  const before = fs.readFileSync(f.file, 'utf8');
  await expect(f.store.commitDockerPlanSourceRetirement(f.proof, f.old, true, () => {}))
    .rejects.toThrow('saved source view changed');
  expect(stateFile.publishStateFile).not.toHaveBeenCalled();
  expect(fs.readFileSync(f.file, 'utf8')).toBe(before);
  expect(f.store.getSession(f.old.id)?.nativePlanRetiredBy).toBeUndefined();
  expect(f.store.getSession(f.target.id)).toEqual(f.targetState);
});
it.each(['lifecycle', 'mux-write'] as const)('refuses source retirement during a genuine local %s boundary', async (kind) => {
  const f = await retirementBoundary();
  const local = f.old as unknown as {
    _withPaneLifecycle<T>(operation: () => Promise<T>): Promise<T>;
  };
  let release: () => void = () => {};
  let pending: Promise<void> | undefined;
  if (kind === 'lifecycle') pending = local._withPaneLifecycle(() => new Promise<void>(resolve => { release = resolve; }));
  else {
    const terminal = sessionTerminal(f.old);
    const write = terminal.beginMuxWrite();
    release = () => terminal.finishMuxWrite(write);
  }
  try {
    expect(f.old.canRetireDockerPlanSourceView(f.proof)).toBe(false);
    expect(() => f.old.retireDockerPlanSourceView(f.proof)).toThrow('has not exited');
    expect(f.old.providerDispatchHeld).toBe(false);
    expect(stateFile.publishStateFile).not.toHaveBeenCalled();
    expect(f.store.getSession(f.old.id)).toEqual(f.source);
    expect(f.store.getSession(f.target.id)).toEqual(f.targetState);
  } finally { release(); await pending; }
  expect(f.old.canRetireDockerPlanSourceView(f.proof)).toBe(true);
});
it.each(['rename-reply', 'directory-close'] as const)(
  'retains completed target and an unknown final retirement %s acknowledgement without claiming a marker', async (fault) => {
    const f = await retirementBoundary();
    f.old.retireDockerPlanSourceView(f.proof);
    await f.store.commitDockerPlanSourceRetirement(f.proof, f.old, false, () => {});
    vi.mocked(stateFile.publishStateFile).mockImplementationOnce((...args) => {
      writer.publishStateFile(...args);
      throw new StateFileWriteError(true, new Error('synthetic retirement ' + fault));
    });
    await expect(f.store.commitDockerPlanSourceRetirement(f.proof, f.old, true, () => {}))
      .rejects.toBeInstanceOf(StatePublicationUnconfirmedError);
    expect(f.store.statePublicationHeld).toBe(true);
    expect(f.store.getSession(f.old.id)?.nativePlanRetiredBy).toBeUndefined();
    expect(f.store.getSession(f.target.id)).toEqual(f.targetState);
    const published = JSON.parse(fs.readFileSync(f.file, 'utf8'));
    expect(published.sessions[f.target.id]).toEqual(f.targetState);
    expect(published.sessions[f.old.id].nativePlanRetiredBy).toBe(f.record.id);
    await expect(f.store.commitDockerPlanSourceRetirement(f.proof, f.old, true, () => {}))
      .rejects.toBeInstanceOf(StatePublicationUnconfirmedError);
    expect(f.record.phase).toBe('completed');
  }
);
it('refuses a changed current target view before touching the saved original', async () => {
  const f = await retirementBoundary();
  f.target.docker!.containerName = 'c'.repeat(64);
  await expect(f.store.commitDockerPlanSourceRetirement(f.proof, f.old, true, () => {})).rejects.toThrow();
  expect(stateFile.publishStateFile).not.toHaveBeenCalled();
  expect(f.store.getSession(f.old.id)).toEqual(f.source);
  expect(f.store.getSession(f.target.id)).toEqual(f.targetState);
});
