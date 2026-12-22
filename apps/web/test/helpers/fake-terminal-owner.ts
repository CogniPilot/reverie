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
import type { EffectTransport } from '../../src/rust-front/tmux-effects.js';
import { fakeTmuxEffects } from './fake-tmux-effects.js';
import { MuxSessionMetadataStore } from './mux-session-metadata-store.js';

/** The session id of each claim a memory registry gave out. */
const claimed = new WeakMap<object, string>();

/** A registry kept in this process and saved nowhere. */
export function memoryRegistry(): MuxRegistry {
  const registry = new (nativeOffice().OfficeMuxRegistry)();
  const generations = new WeakMap<MuxSession, number>();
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
    delete: (id) => registry.delete(id),
    keys: () => registry.keys(),
    values: () => registry.values(),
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
    publishCreated: (claim, row) => registry.publishCreated(claim as Claim, row),
    publishRespawned: (claim, pid) => {
      const row = registry.get(claimed.get(claim) ?? '');
      if (!registry.publishRespawned(claim as Claim)) return false;
      if (row) row.pid = pid;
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
  endExternalPane?: TerminalOwner['endExternalPane'];
  resolveCliBinDir?: TerminalOwner['resolveCliBinDir'];
  /**
   * The answer to a reconciliation. By default every registered session is alive and nothing is discovered, and, as
   * the owner does, a reconciliation is refused while a create or respawn holds a claim.
   */
  reconcile?: (registry: MuxRegistry) => Promise<MuxReconciliation>;
}

export function fakeTerminalOwner(options: FakeOwnerOptions = {}): FakeTerminalOwner {
  const registry = options.registry ?? memoryRegistry();
  const exits = new Map<string, OwnerPaneExit>();
  const events: OwnerEvents[] = [];
  return {
    effects: options.effects ?? fakeTmuxEffects().transport,
    registry,
    publication: options.publication ?? new MuxSessionMetadataStore(dataPath('mux-sessions.json')),
    endExternalPane: options.endExternalPane ?? (() => undefined),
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
    listen: (listener) => {
      events.push(listener);
    },
  };
}
