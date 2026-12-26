/**
 * @fileoverview Atomic StateStore publication tests for tab layouts and their legacy session-order projection.
 */

import { mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { StateStore } from '../src/state-store.js';
import type { OwnerTabLayoutPublication } from '../src/tab-layout-persistence.js';
import type { TabLayout } from '../src/tab-layout.js';

const tempDirs: string[] = [];

afterEach(() => {
  vi.restoreAllMocks();
  for (const dir of tempDirs.splice(0)) rmSync(dir, { recursive: true, force: true });
});

function createStore(seed: { sessionOrder?: string[]; tabLayouts?: Record<string, TabLayout> } = {}): StateStore {
  const dir = mkdtempSync(join(tmpdir(), 'reverie-state-tab-layout-'));
  tempDirs.push(dir);
  const file = join(dir, 'state.json');
  writeFileSync(file, JSON.stringify(seed));
  return new StateStore(file);
}

const ownerLayout = (ids: readonly string[], version = 1): TabLayout => ({
  version,
  groups: [],
  ungrouped: ids.map((id) => ({ kind: 'session', id })),
  updatedAt: `2026-08-23T12:00:0${version}.000Z`,
});

const ownerPlan = (
  owner: string,
  previous: TabLayout | null,
  next: TabLayout,
  visible: readonly string[]
): OwnerTabLayoutPublication => ({
  owner,
  previous,
  next,
  metadata: visible.map((id, order) => ({ kind: 'session', id, order, ownerValid: true, visible: true })),
});

describe('StateStore.commitTabLayoutProjection', () => {
  it('returns a defensive snapshot of all stored owner layouts for trusted owner discovery', () => {
    const alice = ownerLayout(['a1'], 1);
    const store = createStore({ tabLayouts: { alice, constructor: ownerLayout(['c1'], 2) } });

    const layouts = store.getTabLayouts();

    expect(Object.keys(layouts)).toEqual(['alice', 'constructor']);
    layouts.alice.ungrouped[0].id = 'caller-mutated';
    expect(store.getTabLayout('alice')).toEqual(alice);
  });

  it('validates all layouts and publishes them with a latest-state projection using one save schedule', () => {
    const originalAlice = ownerLayout(['a1'], 1);
    const store = createStore({ sessionOrder: ['a1'], tabLayouts: { alice: originalAlice } });
    const save = vi.spyOn(store, 'save').mockImplementation(() => undefined);
    const alice = ownerLayout(['a2', 'a1'], 2);
    const constructorOwner = ownerLayout(['constructor'], 1);
    const preferred = ['a2', 'a1', 'constructor', 'a2'];

    const result = store.commitTabLayoutProjection({ alice, constructor: constructorOwner }, {
      owners: [
        ownerPlan('alice', originalAlice, alice, ['a1', 'a2']),
        ownerPlan('constructor', null, constructorOwner, ['constructor']),
      ],
      preferred,
    });

    expect(store.getTabLayout('alice')).toEqual(alice);
    expect(store.getTabLayout('constructor')).toEqual(constructorOwner);
    expect(store.getSessionOrder()).toEqual(['a2', 'a1', 'constructor']);
    expect(result).toEqual({
      layouts: { alice, constructor: constructorOwner },
      sessionOrder: ['a2', 'a1', 'constructor'],
      changedOwnerOrders: { alice: ['a2', 'a1'], constructor: ['constructor'] },
      globalChanged: true,
    });
    expect(save).toHaveBeenCalledTimes(1);

    alice.ungrouped[0].id = 'caller-mutated';
    constructorOwner.ungrouped[0].id = 'caller-mutated';
    preferred[0] = 'caller-mutated';
    result.layouts.alice.ungrouped[0].id = 'return-mutated';
    result.layouts.constructor.ungrouped[0].id = 'return-mutated';
    result.sessionOrder[0] = 'return-mutated';
    result.changedOwnerOrders.alice[0] = 'notice-mutated';

    expect(store.getTabLayout('alice')?.ungrouped[0].id).toBe('a2');
    expect(store.getTabLayout('constructor')?.ungrouped[0].id).toBe('constructor');
    expect(store.getSessionOrder()).toEqual(['a2', 'a1', 'constructor']);
  });

  it('changes neither representation and does not project or save when any layout is invalid', () => {
    const original = ownerLayout(['a1'], 1);
    const store = createStore({ sessionOrder: ['a1'], tabLayouts: { alice: original } });
    const save = vi.spyOn(store, 'save').mockImplementation(() => undefined);
    const invalid = { ...ownerLayout(['b1'], 2), version: -1 };

    expect(() => store.commitTabLayoutProjection({ bob: ownerLayout(['b1'], 2), alice: invalid }, { owners: [] })).toThrow(
      /version/
    );

    expect(save).not.toHaveBeenCalled();
    expect(store.getTabLayout('alice')).toEqual(original);
    expect(store.getTabLayout('bob')).toBeNull();
    expect(store.getSessionOrder()).toEqual(['a1']);
  });

  it('changes neither representation and does not save when any projection is invalid', () => {
    const original = ownerLayout(['a1'], 1);
    const store = createStore({ sessionOrder: ['a1'], tabLayouts: { alice: original } });
    const save = vi.spyOn(store, 'save').mockImplementation(() => undefined);

    const next = ownerLayout(['a2'], 2);
    const invalid = { ...next, version: -1 };
    expect(() => store.commitTabLayoutProjection({ alice: next }, {
      owners: [ownerPlan('alice', original, next, ['a2']), ownerPlan('bob', null, invalid, [])],
    })).toThrow(/version/);

    expect(save).not.toHaveBeenCalled();
    expect(store.getTabLayout('alice')).toEqual(original);
    expect(store.getSessionOrder()).toEqual(['a1']);
  });

  it('derives sequential owner projections from the latest committed order', () => {
    const previousAlice = ownerLayout(['a1', 'a2']);
    const previousBob = ownerLayout(['b1', 'b2']);
    const store = createStore({
      sessionOrder: ['a1', 'b1', 'a2', 'b2'],
      tabLayouts: { alice: previousAlice, bob: previousBob },
    });
    const save = vi.spyOn(store, 'save').mockImplementation(() => undefined);

    const alice = ownerLayout(['a2', 'a1'], 2);
    const bob = ownerLayout(['b2', 'b1'], 2);
    store.commitTabLayoutProjection({ alice }, {
      owners: [ownerPlan('alice', previousAlice, alice, ['a1', 'a2'])],
    });
    store.commitTabLayoutProjection({ bob }, {
      owners: [ownerPlan('bob', previousBob, bob, ['b1', 'b2'])],
    });

    expect(store.getSessionOrder()).toEqual(['a2', 'b2', 'a1', 'b1']);
    expect(store.getTabLayout('alice')).toEqual(ownerLayout(['a2', 'a1'], 2));
    expect(store.getTabLayout('bob')).toEqual(ownerLayout(['b2', 'b1'], 2));
    expect(save).toHaveBeenCalledTimes(2);
  });

  it('removing an owner tab preserves newer unrelated order and layout entries', () => {
    const previous = ownerLayout(['a1']);
    const alice = ownerLayout([], 2);
    const bob = ownerLayout(['b1']);
    const store = createStore({ sessionOrder: ['a1'], tabLayouts: { alice: previous } });
    const save = vi.spyOn(store, 'save').mockImplementation(() => undefined);
    const deletion = { ...ownerPlan('alice', previous, alice, ['a1']), excludedSessionIds: ['a1'] };
    store.commitTabLayoutProjection({ bob }, { owners: [ownerPlan('bob', null, bob, ['b1'])] });
    const result = store.commitTabLayoutProjection({ alice }, { owners: [deletion] });
    expect(store.getTabLayout('alice')).toEqual(alice);
    expect(store.getTabLayout('bob')).toEqual(bob);
    expect(store.getSessionOrder()).toEqual(['b1']);
    expect(result.changedOwnerOrders).toEqual({ alice: [] });
    expect(save).toHaveBeenCalledTimes(2);
  });
});
