import { afterEach, expect, it, vi } from 'vitest';
import { mkdirSync, rmSync, writeFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { getDataDir } from '../src/config/instance.js';
import { getCli, registryFilePath, reloadCliRegistry } from '../src/config/cli-registry/registry.js';
import { StateStore } from '../src/state-store.js';
import { WebServer } from '../src/web/server.js';
import { rebootRestoreRegistry } from '../src/web/reboot-restore-registry.js';
import { rebootResumeTarget } from '../src/utils/native-thread-profile.js';
import type { SessionState } from '../src/types.js';

function fixtureStore(file: string, rows: Record<string, SessionState>): StateStore {
  const store = new StateStore(join(getDataDir(), file));
  vi.spyOn(store, 'save').mockImplementation(() => {});
  for (const [id, row] of Object.entries(rows)) store.setSession(id, row);
  return store;
}

afterEach(() => {
  rebootRestoreRegistry.reset();
  vi.unstubAllEnvs();
  rmSync(registryFilePath(), { force: true });
  reloadCliRegistry();
});

const planAtBoot = (WebServer.prototype as unknown as {
  planRebootRestoreOffer(dead: string[], live: number): Promise<number>;
}).planRebootRestoreOffer;

function bootRow(id: string): SessionState {
  return { id, mode: 'claude', workingDir: process.cwd(), pid: 42, status: 'idle', lastActivityAt: 1 } as SessionState;
}

it('keeps a newer offer when the original startup scan returns late', async () => {
  const old = bootRow('previous');
  const current = bootRow('current');
  const store = fixtureStore('boot-overlap.json', { previous: old });
  const allowed = vi.fn(() => true).mockImplementationOnce(() => {
    rebootRestoreRegistry.set([{
      sessionId: current.id, workingDir: current.workingDir, mode: 'claude',
      resumeConversationId: current.id, state: current,
    }]);
    return true;
  });
  const count = await planAtBoot.call({
    store, companyService: { allowsPersonalSessionRestore: allowed },
  }, [old.id], 0);
  expect(rebootRestoreRegistry.list(() => true).map(entry => entry.sessionId)).toEqual(['current']);
  expect(count).toBe(0);
});

it('counts each saved session once even when the mux reports a duplicate', async () => {
  const store = fixtureStore('boot-duplicate.json', { once: bootRow('once') });
  expect(await planAtBoot.call({
    store, companyService: { allowsPersonalSessionRestore: () => true },
  }, ['once', 'once'], 0)).toBe(1);
  expect(rebootRestoreRegistry.list(() => true).map(entry => entry.sessionId)).toEqual(['once']);
});

it('rejects a malformed saved owner without losing other recovery entries', async () => {
  const invalid = { ...bootRow('invalid'), owner: 42 } as unknown as SessionState;
  const store = fixtureStore('boot-owner.json', { invalid, valid: bootRow('valid') });
  expect(await planAtBoot.call({
    store, companyService: { allowsPersonalSessionRestore: () => true },
  }, ['invalid', 'valid'], 0)).toBe(1);
  expect(rebootRestoreRegistry.list(() => true).map(entry => entry.sessionId)).toEqual(['valid']);
});

it('keeps the employee session out of the boot offer even if it is rebound later', async () => {
  const state = (id: string) => ({
    id, mode: 'claude', workingDir: process.cwd(), pid: 42, status: 'idle', createdAt: 1, lastActivityAt: 1,
  } as SessionState);
  const rows = { employee: state('employee'), personal: state('personal') };
  const store = fixtureStore('boot-personal-state.json', rows);
  const readFullTable = vi.spyOn(store, 'getSessions');
  const companySessions = new Set(['employee']);
  expect(await planAtBoot.call({
    store,
    companyService: { allowsPersonalSessionRestore: (id: string) => !companySessions.has(id) },
  }, Object.keys(rows), 0)).toBe(1);
  expect(readFullTable).not.toHaveBeenCalled();
  companySessions.clear();
  expect(rebootRestoreRegistry.list(() => true).map(entry => entry.sessionId)).toEqual(['personal']);
});

it('keeps the older activity comparison for imported string timestamps', async () => {
  const row = {
    id: 'legacy', mode: 'claude', workingDir: process.cwd(), pid: 42, status: 'idle', lastActivityAt: '1',
  } as unknown as SessionState;
  const store = fixtureStore('boot-legacy-activity.json', { legacy: row });
  expect(await planAtBoot.call({
    store,
    companyService: { allowsPersonalSessionRestore: () => true },
  }, ['legacy'], 0)).toBe(1);
  expect(rebootRestoreRegistry.list(() => true)[0]?.state).toEqual(row);
});

it('reads only the selected account and declared rollout codec, without granting restore eligibility', async () => {
  const root = join(getDataDir(), 'owned-history-accounts');
  const selected = join(root, 'selected'),
    defaultAccount = join(root, 'default');
  vi.stubEnv('CODEX_HOME', defaultAccount);
  const rollout = (account: string, id: string, thread: string) => {
    const path = join(account, 'sessions', `${thread}.jsonl`);
    mkdirSync(dirname(path), { recursive: true });
    writeFileSync(
      path,
      JSON.stringify({
        type: 'session_meta',
        payload: {
          id: thread,
          cwd: root,
          originator: `reverie_${id}`,
          base_instructions: { text: 'fixture'.repeat(300) },
        },
      }) + '\n'
    );
  };
  const profilePath = join(getDataDir(), 'subscription-profiles.json');
  mkdirSync(dirname(profilePath), { recursive: true });
  writeFileSync(
    profilePath,
    JSON.stringify([
      { id: 'selected', label: 'Selected', provider: 'openai', configDir: selected, openCodeDataDir: root },
      {
        id: 'foreign',
        label: 'Other provider',
        provider: 'anthropic',
        configDir: defaultAccount,
        openCodeDataDir: root,
      },
    ]),
    { mode: 0o600 }
  );
  const custom = structuredClone(getCli('codex')!);
  custom.id = 'custom-reader' as typeof custom.id;
  const nonReader = { ...custom, id: 'custom-nonreader', capabilities: { ...custom.capabilities, transcript: 'none' } };
  const incompatible = structuredClone(custom);
  incompatible.id = 'custom-incompatible' as typeof incompatible.id;
  delete incompatible.launch.threadStateProfile;
  delete incompatible.capabilities.rebootRestore;
  incompatible.launch.legacyConfigAliases = { ...incompatible.launch.legacyConfigAliases, resumeId: 'unrelated' };
  mkdirSync(dirname(registryFilePath()), { recursive: true });
  writeFileSync(
    registryFilePath(),
    JSON.stringify({
      schemaVersion: 1,
      clis: { 'custom-reader': custom, 'custom-nonreader': nonReader, 'custom-incompatible': incompatible },
    }),
    { mode: 0o600 }
  );
  reloadCliRegistry();
  for (const mode of ['custom-reader', 'custom-nonreader', 'custom-incompatible']) expect(getCli(mode)).toBeDefined();
  const saved = (id: string, mode: string, profile?: string): SessionState =>
    ({
      id,
      mode,
      workingDir: root,
      pid: 42,
      status: 'idle',
      currentTaskId: null,
      createdAt: Date.now(),
      codexConfig: { resumeSessionId: 'preserved' },
      ...(profile
        ? {
            subscriptionProfile: {
              id: profile,
              label: profile,
              provider: profile === 'foreign' ? 'anthropic' : 'openai',
            },
          }
        : {}),
    }) as SessionState;
  const rows = {
    selected: saved('selected', 'codex', 'selected'),
    employee: saved('employee', 'codex', 'selected'),
    claimed: saved('claimed', 'codex', 'selected'),
    edited: saved('edited', 'codex', 'selected'),
    replaced: saved('replaced', 'codex', 'selected'),
    default: saved('default', 'codex'),
    missing: saved('missing', 'codex', 'missing'),
    foreign: saved('foreign', 'codex', 'foreign'),
    custom: saved('custom', 'custom-reader', 'selected'),
    nonreader: saved('nonreader', 'custom-nonreader', 'selected'),
    incompatible: saved('incompatible', 'custom-incompatible', 'selected'),
  };
  for (const id of Object.keys(rows)) {
    rollout(defaultAccount, id, `default-${id}`);
    rollout(selected, id, `selected-${id}`);
  }
  const store = fixtureStore('boot-codex-repair-state.json', rows);
  const save = vi.mocked(store.save);
  save.mockClear();
  const method = (
    WebServer.prototype as unknown as {
      planRebootRestoreOffer(this: unknown, dead: string[], live: number): Promise<number>;
    }
  ).planRebootRestoreOffer;
  // A surviving pane ensures the real method returns before any reboot offer/native recovery.
  const employees = new Set(['employee']);
  const pending = method.call({
    store,
    companyService: { allowsPersonalSessionRestore: (id: string) => !employees.has(id) },
  }, Object.keys(rows), 1);
  employees.delete('employee');
  employees.add('claimed');
  store.setSession('edited', {
    ...rows.edited, codexConfig: { ...rows.edited.codexConfig, resumeSessionId: 'newer-thread' },
  });
  store.setSession('replaced', rows.replaced);
  save.mockClear();
  expect(await pending).toBe(0);
  const repaired = store.getSessions();
  expect(repaired.edited.codexConfig?.resumeSessionId).toBe('newer-thread');
  expect(repaired.selected.codexConfig?.resumeSessionId).toBe('selected-selected');
  expect(repaired.default.codexConfig?.resumeSessionId).toBe('default-default');
  expect(repaired.custom.codexConfig?.resumeSessionId).toBe('selected-custom');
  for (const id of ['employee', 'claimed', 'replaced', 'missing', 'foreign', 'nonreader', 'incompatible'])
    expect(repaired[id].codexConfig?.resumeSessionId).toBe('preserved');
  expect(save).toHaveBeenCalledTimes(3);
  expect(rebootResumeTarget(repaired.custom)).toBeUndefined();
});
