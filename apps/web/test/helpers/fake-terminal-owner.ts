/**
 * A fake terminal owner (`src/rust-front/terminal-owner.ts`) for a manager built without a front: the test setup
 * installs it for every `new TmuxManager()`, and a test builds its own with `fakeTerminalOwner()` to answer the
 * effects or the reconciliation itself. The registry is the Rust registry in this process, the publication the Rust
 * publication coordinator writing `mux-sessions.json` under the test's data directory, and the tmux effects the fake
 * in `fake-tmux-effects.ts`. Nothing here reaches tmux.
 */
import type { MuxSession } from '../../src/mux-interface.js';
import { dataPath } from '../../src/config/instance.js';
import { nativeOffice } from '../../src/owner-auth/native-module.js';
import type { MuxPublication } from '../../src/rust-front/mux-publication.js';
import type { MuxRegistry } from '../../src/rust-front/mux-registry.js';
import type { OwnerEvents, TerminalOwner } from '../../src/rust-front/terminal-owner.js';
import type { OwnerPaneExit } from '../../src/rust-front/terminal-state.js';
import type { MuxReconciliation } from '../../src/rust-front/terminals.js';
import { TmuxEffects, type EffectTransport } from '../../src/rust-front/tmux-effects.js';
import { fakeTmuxEffects } from './fake-tmux-effects.js';
import { MuxSessionMetadataStore } from './mux-session-metadata-store.js';

/** The session id of each claim a memory registry gave out. */
const claimed = new WeakMap<object, string>();

/** A registry kept in this process and saved nowhere. */
function memoryRegistry(
  effects: TmuxEffects,
  clearExit: (name: string) => void,
  ended: (row: MuxSession, rows: MuxSession[]) => void,
): MuxRegistry {
  const registry = new (nativeOffice().OfficeMuxRegistry)();
  const generations = new WeakMap<MuxSession, number>();
  const stopped = new WeakMap<object, MuxSession>();
  const prepared = new WeakMap<object, string>();
  const observed = new WeakMap<object, MuxSession>();
  const paneKeys = new WeakMap<MuxSession, string>();
  let lastGeneration = 0;
  type Claim = Parameters<typeof registry.ownsMutation>[0];
  return {
    get size() {
      return registry.size;
    },
    get hasMutations() {
      return registry.hasMutations;
    },
    has: (id) => registry.has(id),
    get: (id) => registry.get(id),
    set: (id, row) => registry.set(id, row),
    keys: () => registry.keys(),
    values: () => registry.values(),
    dockerPaneKey: row => registry.get(row.sessionId) === row ? paneKeys.get(row) : undefined,
    observe: (id, name, pid) => registry.observe(id, name, pid),
    current: (registration, name, pid) => registry.current(registration, name, pid),
    // Without an owner each row object stands for one registration.
    registration: (id, row) => {
      if (registry.get(id) !== row) return undefined;
      let generation = generations.get(row);
      if (generation === undefined) generations.set(row, (generation = ++lastGeneration));
      return { sessionId: id, generation };
    },
    beginMutation: (id) => {
      const claim = registry.beginMutation(id);
      if (claim) claimed.set(claim, id);
      return claim;
    },
    mutating: (id) => registry.mutating(id),
    ownsMutation: (claim) => registry.ownsMutation(claim as Claim),
    prepareCreation: async (claim, name, historyLimit, environment) => {
      if (!registry.ownsMutation(claim as Claim) || prepared.has(claim)) return false;
      if (!effects.create(name, historyLimit, environment)) return false;
      prepared.set(claim, name);
      return true;
    },
    setLaunchEnvironment: (claim, name, key, value) => registry.ownsMutation(claim as Claim)
      && (prepared.get(claim) ?? registry.get(claimed.get(claim) ?? '')?.muxName) === name
      && effects.setEnvironment(name, key, value),
    launchCreated: async (claim, draft, launch, current) => {
      if (!current() || prepared.get(claim) !== draft.muxName) return false;
      prepared.delete(claim);
      if (await effects.launch(draft.muxName, launch) !== 'applied') return false;
      await new Promise(resolve => setTimeout(resolve, 100));
      if (!current()) return false;
      let pid = await effects.panePid(draft.muxName);
      for (let attempt = 0; !pid && attempt < 5; attempt++) {
        await new Promise(resolve => setTimeout(resolve, 200));
        if (!current()) return false;
        pid = await effects.panePid(draft.muxName);
      }
      if (!pid || !current()) return false;
      const { dockerPaneKey, ...fields } = draft;
      const row = { ...fields, pid, createdAt: Date.now() };
      if (dockerPaneKey) paneKeys.set(row, dockerPaneKey);
      observed.set(claim, row);
      return true;
    },
    publishCreated: (claim) => {
      const row = observed.get(claim);
      if (!row || !registry.publishCreated(claim as Claim, row)) return undefined;
      observed.delete(claim);
      clearExit(row.muxName);
      return row;
    },
    respawn: async (claim, launch, current) => {
      const row = registry.get(claimed.get(claim) ?? '');
      if (!row || row.owner !== launch.owner || !current()) return null;
      const pane = { ...launch, onlyIfDead: launch.mode !== 'force' };
      if (await effects.launch(row.muxName, pane) !== 'applied' || !current()) return null;
      const pid = await effects.panePid(row.muxName);
      if (!pid || !current() || !registry.publishRespawned(claim as Claim)) return null;
      clearExit(row.muxName);
      row.pid = pid;
      generations.set(row, ++lastGeneration);
      return pid;
    },
    endClaimed: async (claim, scope, current) => {
      const row = registry.get(claimed.get(claim) ?? '');
      if (!row || !current()) return 'unverified';
      const status = row.remote
        ? (await effects.kill(row.muxName) ? 'ended' : 'unconfirmed')
        : await effects.end(row.muxName, scope === 'pane' ? row.pid : null);
      if (current() && status === 'ended') stopped.set(claim, row);
      return status;
    },
    publishEnd: (claim) => {
      const row = stopped.get(claim);
      if (!row || !registry.ownsMutation(claim as Claim) || registry.get(row.sessionId) !== row) return false;
      stopped.delete(claim);
      registry.delete(row.sessionId);
      clearExit(row.muxName);
      ended(row, registry.values());
      return true;
    },
    releaseMutation: (claim) => registry.releaseMutation(claim as Claim),
    save: () => undefined,
  };
}

export interface FakeTerminalOwner extends TerminalOwner {
  /** The pane exits the owner reports, by tmux name: a test sets them. */
  readonly exits: Map<string, OwnerPaneExit>;
  /** What the manager was told to listen with, to announce an owner event as the owner would. */
  readonly events: OwnerEvents[];
}

export interface FakeOwnerOptions {
  effects?: EffectTransport;
  publication?: MuxPublication;
  registry?: MuxRegistry;
  resolveCliBinDir?: TerminalOwner['resolveCliBinDir'];
  /**
   * The answer to a reconciliation. By default every registered session is alive and nothing is discovered, and, as
   * the owner does, a reconciliation is refused while a create or respawn holds a claim.
   */
  reconcile?: (registry: MuxRegistry) => Promise<MuxReconciliation>;
}

export function fakeTerminalOwner(options: FakeOwnerOptions = {}): FakeTerminalOwner {
  const exits = new Map<string, OwnerPaneExit>();
  const effects = options.effects ?? fakeTmuxEffects().transport;
  const events: OwnerEvents[] = [];
  const publication = options.publication ?? new MuxSessionMetadataStore(dataPath('mux-sessions.json'));
  const registry = options.registry ?? memoryRegistry(new TmuxEffects(effects), (name) => exits.delete(name), (row, rows) => {
    publication.request(rows);
    for (const listener of events) listener.ended(row.sessionId, row);
  });
  return {
    effects,
    registry,
    publication,
    resolveCliBinDir: options.resolveCliBinDir ?? ((mode) => mode === 'shell' ? null : '/test-bin'),
    exits,
    events,
    reconcile: () => {
      if (options.reconcile) return options.reconcile(registry);
      if (registry.hasMutations) return Promise.reject(new Error('Terminal reconciliation is busy'));
      return Promise.resolve({ alive: registry.keys(), dead: [], discovered: [] });
    },
    paneExit: (muxName) => exits.get(muxName),
    clearPaneExit: (muxName) => {
      exits.delete(muxName);
    },
    paneExitsRefresh: async () => undefined,
    paneExitsWatch: async () => undefined,
    mouseModeWatch: async () => undefined,
    listen: (listener) => {
      events.push(listener);
    },
  };
}
