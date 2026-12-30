/**
 * @fileoverview The decision half of reboot restore, and proof that the existing
 * recovery construction path can CREATE a resumed pane.
 *
 * The Rust boot snapshot decides whether a reboot occurred and which dead
 * sessions may be offered back. The plan
 * registry in `src/web/reboot-restore-registry.ts` holds that offer between the
 * boot that builds it and the click that spends it. The third is the claim the
 * whole feature rests on: a `Session` built the way `restoreMuxSessions()`
 * already builds one, but given no `muxSession` and a `resumeSessionId`, creates
 * a fresh pane that resumes the old conversation. If that holds, the restore
 * needs no new session-creation service.
 *
 * `reconcileSessions()` reports every session ALIVE under vitest, so the
 * server's own boot pass cannot be reached from here. The decision logic is
 * therefore driven directly, and the construction claim is driven through a real
 * `Session` against the in-memory tmux layer vitest substitutes.
 */
import { mkdirSync, mkdtempSync, rmSync, symlinkSync, writeFileSync } from 'node:fs';
import { homedir, tmpdir } from 'node:os';
import { join } from 'node:path';
import { afterEach, describe, expect, it } from 'vitest';

import { nativeOffice } from '../src/owner-auth/native-module.js';
import { Session } from '../src/session.js';
import { stopTestSessions } from './helpers/session-terminal.js';
import { StateStore } from '../src/state-store.js';
import { livePanes } from './mocks/reboot-panes.js';
import { TmuxManager } from '../src/tmux-manager.js';
import type { SessionState } from '../src/types.js';
import {
  planRebootRestore,
  rejectAlreadyLive,
  resolveResumeConversationId,
  type RebootRestoreEntry,
} from '../src/reboot-restore.js';
import { RebootRestoreRegistry } from '../src/web/reboot-restore-registry.js';

const HOUR = 60 * 60 * 1000;
const NOW = 1_760_000_000_000;

function persistedSession(overrides: Partial<SessionState> & { id: string }): SessionState {
  return {
    // A live agent's record carries its process id; `/exit` persists null instead.
    pid: 99999,
    status: 'idle',
    workingDir: '/tmp/spike',
    currentTaskId: null,
    createdAt: NOW - 4 * HOUR,
    lastActivityAt: NOW - 2 * HOUR,
    mode: 'claude',
    ...overrides,
  } as SessionState;
}

describe('reboot detection', () => {
  it('binds a prepared offer to one native plan and consumes it exactly once', async () => {
    const root = mkdtempSync(join(tmpdir(), 'boot-install-'));
    const store = new StateStore(join(root, 'state.json'));
    const observed = { livePaneCount: 0, deadSessionCount: 1, uptimeSeconds: 600 };
    try {
      store.setSession('same', persistedSession({ id: 'same', workingDir: root, lastActivityAt: 1 }));
      const snapshot = store.captureBootOffer(['same']);
      const plan = new (nativeOffice().OfficeRebootPlan)();
      const scan = plan.beginBoot();
      const protocol = () => JSON.stringify({ reboot: 'persistent-record' });
      const prepared = scan.prepare(snapshot, observed, protocol)!;
      const foreign = new (nativeOffice().OfficeRebootPlan)();
      expect(foreign.installBoot(prepared, Date.now())).toBeNull();
      expect(() => plan.installBoot(prepared, Date.now())).toThrow(/already been settled/);
      expect(foreign.view(true, Date.now(), false).rows).toEqual([]);
      const stale = scan.prepare(snapshot, observed, () => {
        plan.reset();
        return protocol();
      })!;
      expect(plan.installBoot(stale, Date.now())).toBeNull();
      const current = plan.beginBoot().prepare(snapshot, observed, protocol)!;
      store.removeSession('same');
      expect(plan.installBoot(current, Date.now())).toEqual({ offered: 1, skipped: [] });
      expect(() => plan.installBoot(current, Date.now())).toThrow(/already been settled/);
      expect(plan.view(true, Date.now(), false).rows.map(row => row.id)).toEqual(['same']);
    } finally {
      await store.saveNowAsync();
      rmSync(root, { recursive: true, force: true });
    }
  });

  it('checks legacy timestamps numerically across the original snapshot before offering rows', async () => {
    const root = mkdtempSync(join(tmpdir(), 'boot-clock-'));
    const store = new StateStore(join(root, 'state.json'));
    const observed = { livePaneCount: 0, deadSessionCount: 1, uptimeSeconds: 600 };
    try {
      for (const [id, time] of [['old', '999999999999'], ['recent', '4000000000000']] as const) {
        store.setSession(id, {
          ...persistedSession({ id, workingDir: root }), lastActivityAt: time,
        } as unknown as SessionState);
      }
      const registry = new RebootRestoreRegistry();
      const install = registry.beginBoot();
      const snapshot = store.captureBootOffer(['old']);
      store.removeSession('recent');
      expect(install(snapshot, observed)).toBeUndefined();
      const fresh = store.captureBootOffer(['old']);
      expect(install(fresh, { ...observed, livePaneCount: 1 })).toBeUndefined();
      expect(install(fresh, { ...observed, deadSessionCount: 0 })).toBeUndefined();
      expect(install(fresh, observed)).toEqual({ offered: 1, skipped: [] });
      expect(registry.list(() => true)[0]?.state.lastActivityAt).toBe('999999999999');
    } finally {
      await store.saveNowAsync();
      rmSync(root, { recursive: true, force: true });
    }
  });
});

describe('which dead sessions may be rebuilt', () => {
  it('rebuilds a session that was simply running when the power went out', () => {
    const persisted = { live: persistedSession({ id: 'live', status: 'busy' }) };
    const plan = planRebootRestore(['live'], persisted, () => true);
    expect(plan.restore.map((s) => s.sessionId)).toEqual(['live']);
  });

  it('never revives a session the user killed while pinned (COD-142 demotes it to stopped)', () => {
    const persisted = { killed: persistedSession({ id: 'killed', status: 'stopped', pinned: true }) };
    const plan = planRebootRestore(['killed'], persisted, () => true);
    expect(plan.restore).toEqual([]);
    expect(plan.skipped).toEqual([{ sessionId: 'killed', reason: 'intentionally-ended' }]);
  });

  it('never revives a session whose record an unpinned kill already deleted', () => {
    const plan = planRebootRestore(['gone'], {}, () => true);
    expect(plan.restore).toEqual([]);
    expect(plan.skipped).toEqual([{ sessionId: 'gone', reason: 'no-persisted-record' }]);
  });

  it('never revives a session whose agent the user ended with a clean exit (#446)', () => {
    // The clean-exit sweep would have closed it, had the power not gone first.
    const persisted = { exited: persistedSession({ id: 'exited', paneExit: { status: 0, at: NOW - HOUR } }) };
    const plan = planRebootRestore(['exited'], persisted, () => true);
    expect(plan.restore).toEqual([]);
    expect(plan.skipped).toEqual([{ sessionId: 'exited', reason: 'agent-exited' }]);
  });

  it('still offers a crashed agent, and one whose exit status tmux never reported', () => {
    // Same explicit-0 rule as the sweep: an absent status is unknown, not clean,
    // and a crash keeps its row on the board, so it stays eligible here too.
    const persisted = {
      crashed: persistedSession({ id: 'crashed', paneExit: { status: 137, at: NOW - HOUR } }),
      killed: persistedSession({ id: 'killed', paneExit: { at: NOW - HOUR } }),
    };
    const plan = planRebootRestore(['crashed', 'killed'], persisted, () => true);
    expect(plan.restore.map((s) => s.sessionId)).toEqual(['crashed', 'killed']);
  });

  it('never revives a pane whose PTY-exit breaker had tripped', () => {
    const persisted = { crashy: persistedSession({ id: 'crashy', respawnBlocked: true }) };
    expect(planRebootRestore(['crashy'], persisted, () => true).skipped[0].reason).toBe('respawn-blocked');
  });

  it('leaves remote sessions to the COD-108 reconnect watcher', () => {
    const persisted = {
      r: persistedSession({
        id: 'r',
        remote: { hostId: 'h', host: 'example.test', username: 'u', sessionName: 'n', owned: true },
      } as Partial<SessionState> & { id: string }),
    };
    expect(planRebootRestore(['r'], persisted, () => true).skipped[0].reason).toBe('remote-or-docker');
  });

  it('leaves docker sessions alone, since the container may not be up', () => {
    const persisted = {
      d: persistedSession({ id: 'd', docker: { containerId: 'abc', caseId: 'c' } } as Partial<SessionState> & {
        id: string;
      }),
    };
    expect(planRebootRestore(['d'], persisted, () => true).skipped[0].reason).toBe('remote-or-docker');
  });

  it('skips a CLI whose history the claude transcript reader does not understand', () => {
    const persisted = { c: persistedSession({ id: 'c', mode: 'gemini' }) };
    expect(planRebootRestore(['c'], persisted, () => true).skipped[0].reason).toBe('unsupported-mode');
  });
});

describe('a session with no attach process in its record', () => {
  it('is refused, because there was nothing running to bring back', () => {
    // A session that never started, or whose pane died outright. NOT a session
    // the user ended with `/exit`: that keeps its pid, because the pid is the
    // tmux attach process and `remain-on-exit` keeps the pane alive.
    const persisted = { exited: persistedSession({ id: 'exited', status: 'idle', pid: null }) };
    const plan = planRebootRestore(['exited'], persisted, () => true);
    expect(plan.restore).toEqual([]);
    expect(plan.skipped).toEqual([{ sessionId: 'exited', reason: 'not-running' }]);
  });

  it('still restores the session beside it that was attached when the power went', () => {
    const persisted = {
      exited: persistedSession({ id: 'exited', pid: null }),
      running: persistedSession({ id: 'running', pid: 4242 }),
    };
    const plan = planRebootRestore(['exited', 'running'], persisted, () => true);
    expect(plan.restore.map((entry) => entry.sessionId)).toEqual(['running']);
    expect(plan.skipped.map((s) => s.reason)).toEqual(['not-running']);
  });

  it('refuses a record with no pid field at all', () => {
    const persisted = { odd: persistedSession({ id: 'odd', pid: undefined as unknown as null }) };
    expect(planRebootRestore(['odd'], persisted, () => true).skipped[0].reason).toBe('not-running');
  });
});

describe('a workspace that is no longer on disk', () => {
  it('is kept out of the offer, so a click cannot scaffold a deleted repo', () => {
    const persisted = { gone: persistedSession({ id: 'gone', workingDir: '/tmp/deleted-repo' }) };
    const plan = planRebootRestore(['gone'], persisted, () => false);
    expect(plan.restore).toEqual([]);
    expect(plan.skipped).toEqual([{ sessionId: 'gone', reason: 'workspace-missing' }]);
  });

  it('is judged per session, not for the batch', () => {
    const persisted = {
      kept: persistedSession({ id: 'kept', workingDir: '/tmp/still-here' }),
      gone: persistedSession({ id: 'gone', workingDir: '/tmp/deleted-repo' }),
    };
    const plan = planRebootRestore(['kept', 'gone'], persisted, (dir) => dir === '/tmp/still-here');
    expect(plan.restore.map((entry) => entry.sessionId)).toEqual(['kept']);
    expect(plan.skipped.map((s) => s.reason)).toEqual(['workspace-missing']);
  });

  it('offers saved sessions at boot only for usable directories', async () => {
    const root = mkdtempSync(join(tmpdir(), 'boot-offer-'));
    const store = new StateStore(join(root, 'state.json'));
    try {
      mkdirSync(join(root, 'project'));
      symlinkSync('project', join(root, 'linked'));
      writeFileSync(join(root, 'replaced'), 'file');
      const ids = ['project', 'replaced', 'missing', 'linked'];
      for (const id of ids) store.setSession(id, persistedSession({ id, workingDir: join(root, id), lastActivityAt: 1 }));
      const registry = new RebootRestoreRegistry();
      const plan = registry.beginBoot()(store.captureBootOffer(ids), {
        livePaneCount: 0, deadSessionCount: ids.length, uptimeSeconds: 600,
      });
      if (!plan) throw new Error('Expected a boot offer');
      expect(plan.offered).toBe(2);
      expect(registry.list(() => true).map(entry => entry.sessionId)).toEqual(['project', 'linked']);
      expect(plan.skipped).toEqual([
        { sessionId: 'replaced', reason: 'workspace-missing' },
        { sessionId: 'missing', reason: 'workspace-missing' },
      ]);
    } finally {
      await store.saveNowAsync();
      rmSync(root, { recursive: true, force: true });
    }
  });

  it('keeps the original saved offer while looking up its workspace', () => {
    const id = 'saved-\ud800';
    const state = {
      ...persistedSession({ id, name: 'Original', owner: 'owner', resumeSessionId: 'original-thread' }),
      legacyRecipe: { title: 'retained-\udfff' },
    };
    const plan = planRebootRestore([id, 'missing'], { [id]: state }, () => {
      state.name = 'Changed';
      state.owner = 'another owner';
      state.resumeSessionId = 'different-thread';
      return true;
    });
    expect(plan.restore).toMatchObject([{
      sessionId: id,
      name: 'Original',
      owner: 'owner',
      resumeConversationId: 'original-thread',
      state: { name: 'Original', owner: 'owner', legacyRecipe: { title: 'retained-\udfff' } },
    }]);
    expect(plan.skipped).toEqual([{ sessionId: 'missing', reason: 'no-persisted-record' }]);
  });
});

describe('a conversation that came back on its own before the click', () => {
  const entry: RebootRestoreEntry = {
    sessionId: 'abc',
    workingDir: '/tmp/spike',
    mode: 'claude',
    resumeConversationId: 'conv-1',
    state: persistedSession({ id: 'abc' }),
  };

  it('is skipped when the user resumed it by hand from the Resume list', () => {
    // Same conversation, different session id: the Resume list creates a NEW id.
    const result = rejectAlreadyLive([entry], livePanes({ id: 'other', reported: 'conv-1' }));
    expect(result.restore).toEqual([]);
    expect(result.skipped).toEqual([{ sessionId: 'abc', reason: 'already-live' }]);
  });

  it('is skipped when a session with that id is already on the board', () => {
    const result = rejectAlreadyLive([entry], livePanes({ id: 'abc' }));
    expect(result.skipped).toEqual([{ sessionId: 'abc', reason: 'already-live' }]);
  });

  it('is rebuilt when neither its id nor its conversation is live', () => {
    const result = rejectAlreadyLive([entry], livePanes({ id: 'other', selected: 'conv-other' }));
    expect(result.restore.map((e) => e.sessionId)).toEqual(['abc']);
    expect(result.skipped).toEqual([]);
  });
});

describe('the plan the banner spends', () => {
  const all = () => true;
  const entryFor = (sessionId: string, owner?: string): RebootRestoreEntry => ({
    sessionId,
    owner,
    workingDir: '/tmp/spike',
    mode: 'claude',
    resumeConversationId: `conv-${sessionId}`,
    state: persistedSession({ id: sessionId, owner }),
  });

  it('hands an entry to the first caller and nothing to the second', () => {
    const registry = new RebootRestoreRegistry();
    registry.set([entryFor('a'), entryFor('b')]);
    const flight = registry.begin()!;
    expect(flight.take(all).map((e) => e.sessionId)).toEqual(['a', 'b']);
    expect(registry.begin()).toBeUndefined();
    expect(flight.take(all)).toEqual([]);
  });

  it('checks the offer again after the visibility callback before releasing any saved entry', () => {
    const registry = new RebootRestoreRegistry();
    registry.set([entryFor('same', 'alice')]);
    expect(() => registry.list(() => {
      registry.set([entryFor('same', 'bob')]);
      return true;
    })).toThrow('The reboot restore offer changed during selection');
    expect(registry.list(all).map(entry => entry.owner)).toEqual(['bob']);
  });

  it('releases only identities for visibility checks and selected records afterwards', () => {
    const plan = new (nativeOffice().OfficeRebootPlan)();
    const first = JSON.stringify(entryFor('one', 'first'));
    plan.set([first, JSON.stringify(entryFor('two', 'second'))], NOW);
    const { revision, rows } = plan.view(false, NOW, false);
    expect(rows).toEqual([{ id: 'one', owner: 'first' }, { id: 'two', owner: 'second' }]);
    expect(plan.selected(revision, ['one', 'one'])).toEqual([first]);
    plan.dismiss(revision, ['one']);
    expect(() => plan.selected(revision, ['two'])).toThrow('The reboot restore offer changed during selection');
  });

  it('keeps a manual claim within both the requester and the approved personal subset', () => {
    const plan = new (nativeOffice().OfficeRebootPlan)();
    plan.set([entryFor('a', 'one'), entryFor('b', 'one'), entryFor('c', 'two')].map(e => JSON.stringify(e)), NOW);
    const caller = { multiUser: true, admin: false, username: 'one', flightOwner: 'one' };
    const review = plan.review(caller, 'restore', NOW, '{}')!;
    expect(review.ids).toEqual(['a', 'b']);
    const result = plan.settle(review, ['a', 'c'], NOW);
    if (result.kind !== 'restore') throw new Error('missing manual claim');
    try {
      expect(result.entries.map(wire => JSON.parse(wire).sessionId)).toEqual(['a']);
      const view = plan.view(false, NOW, false, result.flight);
      expect(view.rows).toEqual([]);
      expect(plan.take(result.flight, view.revision, ['b', 'c'], false)).toEqual([]);
      expect(plan.review(caller, 'restore', NOW, '{}')!.ids).toEqual([]);
    } finally {
      plan.finish(result.flight, NOW);
    }
  });

  it('binds a reviewed request to one plan and settles it once', () => {
    const first = new (nativeOffice().OfficeRebootPlan)();
    const other = new (nativeOffice().OfficeRebootPlan)();
    const entry = JSON.stringify(entryFor('one', 'first'));
    for (const plan of [first, other]) plan.set([entry], NOW);
    const caller = { multiUser: true, admin: false, username: 'first', flightOwner: 'first' };
    const review = first.review(caller, 'dismiss', NOW)!;
    expect(review.ids).toEqual(['one']);
    expect(other.settle(review, ['one'], NOW)).toEqual({ kind: 'changed' });
    expect(() => first.settle(review, ['one'], NOW)).toThrow('already been settled');
    for (const plan of [first, other]) expect(plan.view(false, NOW, false).rows).toHaveLength(1);
  });

  it('never transfers a manual reservation to an identical replacement offer', () => {
    const registry = new RebootRestoreRegistry();
    const entry = entryFor('same');
    registry.set([entry]);
    const old = registry.begin()!;
    registry.set([entry]);
    expect(old.take(all)).toEqual([]);
    old.finish();
    expect(registry.begin()!.take(all).map(row => row.sessionId)).toEqual(['same']);
  });

  it('releases an interrupted automatic reservation without widening it to another owner or a hidden id', () => {
    const registry = new RebootRestoreRegistry();
    const pinned = (id: string, owner: string) => {
      const entry = entryFor(id, owner);
      return { ...entry, state: { ...entry.state, pinned: true } };
    };
    registry.set([pinned('one', 'alice'), pinned('two', 'bob'), pinned('three', 'alice'), entryFor('manual', 'alice')]);
    const seen: string[] = [];
    for (const { owner, flight } of registry.automatic((_, id) => id !== 'three')) {
      expect(owner).toBe('alice');
      seen.push(...flight.take(all).map(row => row.sessionId));
      break;
    }
    expect(seen).toEqual(['one']);
    expect(registry.begin('alice')!.take(all, ['one']).map(row => row.sessionId)).toEqual(['one']);
  });

  it('spends only the ids a caller asked for', () => {
    const registry = new RebootRestoreRegistry();
    registry.set([entryFor('a'), entryFor('b')]);
    expect(registry.begin()!.take(all, ['b']).map((e) => e.sessionId)).toEqual(['b']);
    expect(registry.list(all).map((e) => e.sessionId)).toEqual(['a']);
  });

  it("shows a user their own sessions and leaves another owner's alone", () => {
    const registry = new RebootRestoreRegistry();
    registry.set([entryFor('mine', 'alice'), entryFor('theirs', 'bob')]);
    const asAlice = (owner: string | undefined) => owner === 'alice';
    expect(registry.list(asAlice).map((e) => e.sessionId)).toEqual(['mine']);
    expect(registry.begin('alice')!.take(asAlice).map((e) => e.sessionId)).toEqual(['mine']);
    // Bob's entry is still on offer for Bob.
    expect(registry.list(() => true).map((e) => e.sessionId)).toEqual(['theirs']);
  });

  it('puts back an entry that no pane was created for', () => {
    const registry = new RebootRestoreRegistry();
    registry.set([entryFor('a')]);
    const flight = registry.begin()!;
    expect(flight.take(all)).toHaveLength(1);
    flight.finish();
    expect(registry.list(all).map((e) => e.sessionId)).toEqual(['a']);
  });

  it('retains the original owner and legacy fields across unconsumed restore attempts', () => {
    const registry = new RebootRestoreRegistry();
    const entry = entryFor('a', 'owner');
    const saved = Object.assign(entry.state, { legacyTabLabel: '\uD800', pinned: true });
    const original = JSON.stringify(entry);
    registry.set([entry]);
    entry.owner = 'replacement';
    saved.pinned = false;
    saved.legacyTabLabel = 'changed';

    expect(registry.list((owner) => owner === 'replacement')).toEqual([]);
    const flight = registry.begin('owner')!;
    const [taken] = flight.take((owner) => owner === 'owner', undefined, true);
    expect(JSON.stringify(taken)).toBe(original);
    taken!.state.pinned = false;
    flight.finish();
    expect(registry.list(all, true).map((candidate) => JSON.stringify(candidate))).toEqual([original]);
  });

  it('runs one restore at a time', () => {
    const registry = new RebootRestoreRegistry();
    const flight = registry.begin();
    expect(flight).toBeDefined();
    expect(registry.begin()).toBeUndefined();
    flight!.finish();
    expect(registry.begin()).toBeDefined();
  });

  it("does not let an old owner's completion release a replacement flight", () => {
    const registry = new RebootRestoreRegistry();
    registry.set([entryFor('a')]);
    const old = registry.begin()!;
    expect(old.take(all)).toHaveLength(1);
    registry.reset();
    registry.set([entryFor('a')]);
    const live = registry.begin()!;
    expect(live.take(all)).toHaveLength(1);
    old.consume('a');
    old.finish();
    expect(live.current('a')).toBe(true);
    expect(registry.begin()).toBeUndefined();
    live.finish();
    expect(registry.list(all).map((entry) => entry.sessionId)).toEqual(['a']);
  });

  it('drops what a dismiss cleared', () => {
    const registry = new RebootRestoreRegistry();
    registry.set([entryFor('a'), entryFor('b')]);
    expect(registry.clear(all)).toBe(2);
    expect(registry.list(all)).toEqual([]);
  });

  it('forgets a plan nobody took for a day', () => {
    const registry = new RebootRestoreRegistry();
    registry.set([entryFor('a')]);
    const dayLater = Date.now() + 25 * HOUR;
    const realNow = Date.now;
    Date.now = () => dayLater;
    try {
      expect(registry.list(all)).toEqual([]);
    } finally {
      Date.now = realNow;
    }
  });
});

describe('which conversation a rebuilt pane resumes', () => {
  it('prefers the chain tail, the conversation the CLI reported last', () => {
    const state = persistedSession({
      id: 'sess-1',
      resumeSessionId: 'launch-id',
      claudeSessionChain: ['launch-id', 'after-clear'],
    });
    expect(resolveResumeConversationId(state)).toBe('after-clear');
  });

  it('falls back to the id the session originally resumed', () => {
    const state = persistedSession({ id: 'sess-1', resumeSessionId: 'resumed-id' });
    expect(resolveResumeConversationId(state)).toBe('resumed-id');
  });

  it('falls back to the session id, which is what Claude was launched with', () => {
    expect(resolveResumeConversationId(persistedSession({ id: 'sess-1' }))).toBe('sess-1');
  });
});

describe('the recovery construction path can create a resumed pane', () => {
  const workingDir = join(homedir(), 'reverie-cases', 'reboot-restore-spike');
  const sessions: Session[] = [];

  afterEach(async () => {
    await stopTestSessions(sessions);
    rmSync(workingDir, { recursive: true, force: true });
  });

  /** Built exactly as the reboot pass builds one: no `muxSession`, plus a resume id. */
  function rebuildFromPersistedState(state: SessionState, mux: TmuxManager): Session {
    mkdirSync(workingDir, { recursive: true });
    const session = new Session({
      id: state.id,
      workingDir,
      mode: state.mode,
      name: state.name,
      createdAt: state.createdAt,
      mux,
      useMux: true,
      resumeSessionId: resolveResumeConversationId(state),
      owner: state.owner,
      lastActivityAt: state.lastActivityAt,
      claudeSessionChain: state.claudeSessionChain,
    });
    sessions.push(session);
    return session;
  }

  it('creates a NEW mux session rather than needing one to attach to', async () => {
    const mux = new TmuxManager();
    const state = persistedSession({ id: '00000029-0031-4000-8000-000000000041', name: 'w1-spike' });
    const session = rebuildFromPersistedState(state, mux);

    expect(mux.getSessions()).toHaveLength(0);
    await session.startInteractive();

    const created = mux.getSessions();
    expect(created).toHaveLength(1);
    expect(created[0].sessionId).toBe('00000029-0031-4000-8000-000000000041');
    expect(created[0].workingDir).toBe(workingDir);
  });

  it('preserves archived intent but waits for a new pane to identify its conversation', async () => {
    const mux = new TmuxManager();
    const state = persistedSession({
      id: '0000002a-0032-4000-8000-000000000042',
      resumeSessionId: 'launch-id',
      claudeSessionChain: ['launch-id', 'after-clear'],
    });
    const session = rebuildFromPersistedState(state, mux);

    // Before a new launch, the old chain still records the prior conversation.
    expect(session.claudeSessionId).toBe('after-clear');
    expect(session.toState().resumeSessionId).toBe('after-clear');
    await session.startInteractive();

    // This test creates a NEW pane, not an attachment to a surviving provider.
    // Runtime metadata may select a different candidate: do not guess before its hook.
    expect(session.claudeSessionId).toBeNull();
    expect(session.claudeSessionIdPending).toBe(true);
    expect(session.toState().claudeSessionChain).toEqual(['launch-id', 'after-clear']);
    session.adoptClaudeSessionId('after-clear', { firstHand: true });
    expect(session.claudeSessionId).toBe('after-clear');
    expect(session.claudeSessionIdPending).toBe(false);
  });

  it('comes back idle, with no prompt sent, whatever retired loop fields its record carries', async () => {
    const mux = new TmuxManager();
    const state = persistedSession({
      id: '0000002b-0033-4000-8000-000000000043',
      ralphEnabled: true,
      respawnEnabled: true,
    });
    const session = rebuildFromPersistedState(state, mux);

    await session.startInteractive();

    // No prompt was queued: nothing is waiting on a task. The status itself is not
    // assertable here, because the test PTY echoes and the activity detector reads
    // that echo as work; in production the pane settles once the CLI finishes booting.
    expect(session.currentTaskId).toBeNull();
    // Nothing reads the retired fields, so the session reports none of them.
    expect(Object.hasOwn(session.toState(), 'ralphEnabled')).toBe(false);
    expect(Object.hasOwn(session.toState(), 'respawnEnabled')).toBe(false);
  });

  it('keeps the owner it was persisted with, there being no request to read one from', async () => {
    const mux = new TmuxManager();
    const state = persistedSession({ id: '0000002c-0034-4000-8000-000000000044', owner: 'alice' });
    const session = rebuildFromPersistedState(state, mux);

    await session.startInteractive();

    expect(session.owner).toBe('alice');
    expect(mux.getSessions()[0].owner).toBe('alice');
  });
});
