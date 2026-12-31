import { describe, expect, it, vi } from 'vitest';
import { LiveSessionMap } from '../src/rust-front/live-session-map.js';
import { Session } from '../src/session.js';
import { stopTestSessions } from './helpers/session-terminal.js';
import { nativeOffice } from '../src/owner-auth/native-module.js';
import { sessionTerminalFixture } from './helpers/session-terminal-fixture.js';
import type { CapturedMuxEnd, TerminalMultiplexer } from '../src/mux-interface.js';
import { registeredMuxFixture } from './helpers/registered-mux-fixture.js';

function fixture() {
  const registry = registeredMuxFixture({
    sessionId: 'original-session', muxName: 'reverie-original', pid: 120, mode: 'shell', owner: 'first',
  });
  const end = vi.fn<CapturedMuxEnd['end']>(async admitted => admitted() && registry.sessions.delete(registry.subject.sessionId));
  const mux = {
    getSession: registry.getSession,
    killSessionIfCurrent: async (id: string, record: unknown, current: () => boolean) =>
      registry.getSession(id) === record && end(current),
    captureSessionEnd: () => ({ current: () => registry.getSession(registry.subject.sessionId) === registry.subject, end }),
  };
  const session = new Session({
    id: registry.subject.sessionId, owner: 'first', workingDir: '/tmp', mode: 'shell', useMux: true,
    mux: mux as unknown as TerminalMultiplexer, muxSession: registry.subject,
  });
  session.addChildAgentId('child');
  return { session, end, registry, mux };
}

describe('session stop authority', () => {
  it.each(['stop', 'delete'] as const)('refuses to %s an unrelated pane found by session ID alone', async action => {
    const { registry, mux, end } = fixture();
    const session = new Session({
      id: registry.subject.sessionId, owner: 'first', workingDir: '/tmp', mode: 'shell', useMux: true,
      mux: mux as unknown as TerminalMultiplexer,
    });
    session.addChildAgentId('child');
    const hooks = session.workspaceHookEpoch;
    const live = new LiveSessionMap().set(session.id, session);
    if (action === 'stop') await expect(session.stop()).rejects.toThrow(/original mux record changed/);
    else expect(() => live.selectDeletion(session, 'delete')).toThrow(/original mux record changed/);
    expect(session.workspaceHookEpoch).toBe(hooks);
    expect(live.cleanupPending(session.id)).toBe(false);
    expect(registry.getSession(session.id)).toBe(registry.subject);
    expect(end).not.toHaveBeenCalled();
    expect(session.childAgentIds).toEqual(['child']);
    await session.stop(false);
  });

  it('refuses to stop a bound pane whose owner no longer matches', async () => {
    const { session, registry, end } = fixture();
    registry.subject.owner = 'another';
    await expect(session.stop()).rejects.toThrow(/original mux record changed/);
    expect(end).not.toHaveBeenCalled();
    expect(session.childAgentIds).toEqual(['child']);
    await session.stop(false);
  });

  it('settles every fixture stop before reporting a cleanup failure', async () => {
    const failure = new Error('fixture stop failed');
    let release!: () => void;
    const gate = new Promise<void>(resolve => { release = resolve; });
    const stopped: string[] = [];
    const sessions = [
      { stop: async () => { stopped.push('first'); throw failure; } },
      { stop: async () => { await gate; stopped.push('last'); } },
    ];
    const cleanup = stopTestSessions(sessions);
    expect(sessions).toHaveLength(0);
    expect(stopped).toEqual(['first']);
    release();
    await expect(cleanup).rejects.toMatchObject({ errors: [failure] });
    expect(stopped).toEqual(['first', 'last']);
  });

  it('rejects provider replacement during the caller’s last cleanup check', () => {
    const { session, end } = fixture();
    let invalidate = false;
    const capture = session.captureCleanupStop(() => {
      if (invalidate) {
        invalidate = false;
        session['_invalidateWorkspaceHooks']();
      }
      return true;
    });
    invalidate = true;
    expect(capture.require).toThrow(/original provider/);
    expect(end).not.toHaveBeenCalled();
  });

  it('rejects provider replacement during the stop notification and releases the claim', async () => {
    const { session, end } = fixture();
    const capture = session.captureCleanupStop(() => true);
    session.once('workspaceHookGenerationChanged', () => session['_invalidateWorkspaceHooks']());
    await expect(capture.stop()).rejects.toThrow(/original session changed/);
    expect(end).not.toHaveBeenCalled();
    expect(session.childAgentIds).toEqual(['child']);
    await session.stop();
    expect(end).toHaveBeenCalledOnce();
  });

  it('rejects provider replacement between selection and deletion or delayed stop', async () => {
    const { session, end } = fixture();
    const live = new LiveSessionMap().set(session.id, session);
    const select = live.selectDeletion(session, 'delete');
    const stop = session.captureStop(true, () => true);
    session['_invalidateWorkspaceHooks']();
    expect(select(true)).toBeUndefined();
    expect(live.cleanupPending(session.id)).toBe(false);
    await expect(stop()).rejects.toThrow(/original session changed/);
    expect(end).not.toHaveBeenCalled();
  });

  it('never substitutes an ID-only kill for the unavailable original mux authority', async () => {
    const { session, end, mux } = fixture();
    const killSession = vi.fn(async () => true);
    Object.assign(mux, { captureSessionEnd: undefined, killSession });
    await expect(session.stop()).rejects.toThrow(/original mux stop authority is unavailable/);
    expect(killSession).not.toHaveBeenCalled();
    expect(end).not.toHaveBeenCalled();
    expect(session.childAgentIds).toEqual(['child']);
  });

  it('captures the provider before the first mux lookup', () => {
    const { session, end, mux, registry } = fixture();
    mux.getSession = (id: string) => {
      session['_invalidateWorkspaceHooks']();
      return registry.getSession(id);
    };
    expect(() => session.captureCleanupStop(() => true)).toThrow(/original session changed/);
    expect(end).not.toHaveBeenCalled();
  });

  it('rejects an identical provider label on a later worker and refuses a foreign hook authority', () => {
    const { terminal, hooks } = sessionTerminalFixture();
    const foreign = sessionTerminalFixture();
    hooks.attachVerifiedWorker('same');
    const ordinary = new (nativeOffice().OfficeSessionStop)(terminal, true, false);
    const before = hooks.epoch;
    expect(() => ordinary.beginWithProvider(terminal, foreign.hooks, 'absent')).toThrow(/original session changed/);
    expect(hooks.epoch).toBe(before);
    expect(ordinary.current(terminal)).toBe(true);
    hooks.attachVerifiedWorker('same');
    expect(ordinary.current(terminal)).toBe(false);
    expect(() => ordinary.beginWithProvider(terminal, hooks, 'absent')).toThrow(/original session changed/);
  });

  it('consumes the initial observation once and refuses changed or unowned mux evidence', () => {
    const { terminal, hooks } = sessionTerminalFixture();
    const other = sessionTerminalFixture();
    const pane = {
      sessionId: 'fixture', sameRecord: true, guarded: true, remote: false, docker: false, discovered: false,
    };
    const observed = { admitted: true, client: 'absent' as const, multiplexed: true, hasSlot: true, pane };
    const select = () => nativeOffice().officeSelectCandidateStop(terminal);
    const pending = select();
    expect(() => pending.admit(other.terminal, observed)).toThrow(/original session changed/);
    expect(() => pending.admit(terminal, observed)).toThrow(/already consumed/);
    for (const change of [
      {sessionId: 'other'}, {owner: 'other'}, {sameRecord: false}, {guarded: false},
      {remote: true}, {docker: true}, {discovered: true},
    ]) {
      const original = select();
      expect(() => original.admit(terminal, { ...observed, pane: {...pane, ...change} })).toThrow(/stop authority/);
      expect(() => original.admit(terminal, observed)).toThrow(/already consumed/);
    }
    expect(() => select().admit(terminal, { ...observed, hasSlot: false })).toThrow(/stop authority/);
    expect(() => select().admit(terminal, { ...observed, pane: undefined })).toThrow(/stop authority/);
    expect(() => select().admit(terminal, { ...observed, multiplexed: false })).toThrow(/stop authority/);
    const accepted = select().admit(terminal, observed);
    expect(() => accepted.beginWithProvider(terminal, hooks, 'console')).toThrow(/original session changed/);
    accepted.beginWithProvider(terminal, hooks, 'absent');
    expect(accepted.takeClient(terminal)).toBe('none');
    expect(accepted.settleClient(terminal)).toBe('end-candidate');
    hooks.fence();
    expect(() => accepted.settleRegistration(terminal, 'acknowledged', false)).toThrow(/original session changed/);
    expect(accepted.finish(terminal)).toBe(true);
  });

  it('refuses the claimed deletion if its original mux record was replaced in the meantime', async () => {
    const { session, end, registry } = fixture();
    const live = new LiveSessionMap().set(session.id, session);
    const select = live.selectDeletion(session, 'bulk-delete');
    registry.sessions.set(session.id, { ...registry.subject });
    expect(select(true)).toBeUndefined();
    expect(live.cleanupPending(session.id)).toBe(false);
    registry.sessions.set(session.id, registry.subject);
    expect(select(true)).toBeUndefined();
    expect(end).not.toHaveBeenCalled();
    const fresh = live.selectDeletion(session, 'delete')(true)!;
    expect(fresh.reason).toBe('user_delete');
    expect(fresh.killMux).toBe(true);
    await fresh.transport.stop(fresh.claim.current);
    expect(end).toHaveBeenCalledOnce();
    expect(fresh.claim.release()).toBe(true);
  });

  it('rejects a released deletion even when the caller still admits the stop', async () => {
    const { session, end } = fixture();
    const live = new LiveSessionMap().set(session.id, session);
    const selected = live.selectDeletion(session, 'delete')(true)!;
    expect(selected.claim.release()).toBe(true);
    expect(() => selected.transport.require()).toThrow(/original session changed/);
    await expect(selected.transport.stop(() => true)).rejects.toThrow(/original session changed/);
    expect(end).not.toHaveBeenCalled();
  });

  it('preserves the selected pane on detach without reading it again as a kill target', async () => {
    const { session, end } = fixture();
    const live = new LiveSessionMap().set(session.id, session);
    const selected = live.selectDeletion(session, 'detach')(true)!;
    expect(selected.killMux).toBe(false);
    selected.transport.require();
    await selected.transport.stop(selected.claim.current);
    expect(end).not.toHaveBeenCalled();
    expect(selected.claim.release()).toBe(true);
  });

  it.each(['owner', 'mode'])('rejects a delayed stop after a round trip through another %s', async change => {
    const { session, end } = fixture();
    const stop = session.captureStop(true, () => true);
    if (change === 'owner') {
      session.owner = 'second';
      session.owner = 'first';
    } else {
      session.setMode('opencode');
      session.setMode('shell');
    }
    await expect(stop()).rejects.toThrow(/original session changed/);
    expect(end).not.toHaveBeenCalled();
    expect(session.childAgentIds).toEqual(['child']);
    await session.stop(true);
    expect(end).toHaveBeenCalledOnce();
    expect(session.childAgentIds).toEqual([]);
  });

  it('rechecks ownership at the actual mux effect and releases a revoked stop for a fresh capture', async () => {
    const { session, end } = fixture();
    let stillAdmitted: boolean | undefined;
    end.mockImplementationOnce(async admitted => {
      session.owner = 'second';
      session.owner = 'first';
      stillAdmitted = admitted();
      return false;
    });
    await expect(session.stop()).rejects.toThrow(/original session changed/);
    expect(stillAdmitted).toBe(false);
    expect(session.childAgentIds).toEqual(['child']);
    await session.stop();
    expect(session.childAgentIds).toEqual([]);
  });

  it('retains lineage until the original mux stop is confirmed and refuses to replay a consumed stop', async () => {
    const { session, end } = fixture();
    end.mockResolvedValueOnce(false);
    const stop = session.captureStop(true, () => true);
    await expect(stop()).rejects.toThrow(/original mux stop was not confirmed/);
    expect(session.childAgentIds).toEqual(['child']);
    await expect(stop()).rejects.toThrow(/original session changed/);
    expect(end).toHaveBeenCalledOnce();
    await session.stop();
    expect(session.childAgentIds).toEqual([]);
  });

  it.each(['original', 'replacement'])('refuses an acknowledged stop with the %s mux row still present', async row => {
    const { session, end, registry } = fixture();
    const retained = row === 'original' ? registry.subject : { ...registry.subject };
    end.mockImplementationOnce(async admitted => {
      expect(admitted()).toBe(true);
      registry.sessions.set(session.id, retained);
      return true;
    });
    const stop = session.captureStop(true, () => true);
    await expect(stop()).rejects.toThrow(/original mux stop was not confirmed/);
    expect(registry.getSession(session.id)).toBe(retained);
    expect(session.childAgentIds).toEqual(['child']);
    await expect(stop()).rejects.toThrow(/original session changed/);
    expect(end).toHaveBeenCalledOnce();
  });

  it('does not promote a refused stop to success when the record goes missing during the call', async () => {
    const { session, end, registry } = fixture();
    end.mockImplementationOnce(async admitted => {
      expect(admitted()).toBe(true);
      registry.sessions.delete(session.id);
      return false;
    });
    await expect(session.stop()).rejects.toThrow(/original mux stop was not confirmed/);
    expect(session.childAgentIds).toEqual(['child']);
    // A fresh capture of an empty registry does not dispatch the previous command again.
    await session.stop();
    expect(end).toHaveBeenCalledOnce();
    expect(session.childAgentIds).toEqual([]);
  });

  it('rechecks the caller when the final mux lookup revokes a confirmed stop', async () => {
    const { session, registry, mux, end } = fixture();
    let current = true;
    mux.getSession = id => {
      const registered = registry.getSession(id);
      if (!registered) current = false;
      return registered;
    };
    await expect(session.captureStop(true, () => current)()).rejects.toThrow(/original session changed/);
    expect(current).toBe(false);
    expect(session.childAgentIds).toEqual(['child']);
    expect(end).toHaveBeenCalledOnce();
  });

  it('requires a fresh capture after a concurrent mux stop went unconfirmed', async () => {
    const { session, end } = fixture();
    let delayed!: () => Promise<void>;
    end.mockImplementationOnce(async () => {
      delayed = session.captureStop(true, () => true);
      return false;
    });
    await expect(session.stop()).rejects.toThrow(/original mux stop was not confirmed/);
    await expect(delayed()).rejects.toThrow(/original session changed/);
    expect(end).toHaveBeenCalledOnce();
    expect(session.childAgentIds).toEqual(['child']);
    await session.stop();
    expect(end).toHaveBeenCalledTimes(2);
    expect(session.childAgentIds).toEqual([]);
  });

  it('invalidates a captured stop when an intervening client left before subscription', async () => {
    const { session, end } = fixture();
    const stop = session.captureStop(true, () => true);
    Object.assign(session, { ptyProcess: { pid: 150 } });
    Object.assign(session, { ptyProcess: null });
    await expect(stop()).rejects.toThrow(/original session changed/);
    expect(end).not.toHaveBeenCalled();
    expect(session.childAgentIds).toEqual(['child']);
    await session.stop();
    expect(end).toHaveBeenCalledOnce();
  });

  it.each(['detach', 'acknowledgement'] as const)('preserves a replacement mux slot during %s', async when => {
    const { session, registry, end } = fixture();
    const replacement = { ...registry.subject, pid: 124 };
    const stop = session.captureStop(when !== 'detach', () => true);
    if (when === 'detach') Object.assign(session, { _muxSession: replacement });
    else end.mockImplementationOnce(async admitted => {
      expect(admitted()).toBe(true);
      registry.sessions.delete(session.id);
      Object.assign(session, { _muxSession: replacement });
      return true;
    });
    await expect(stop()).rejects.toThrow(/original session changed/);
    expect(Reflect.get(session, '_muxSession')).toBe(replacement);
    expect(session.childAgentIds).toEqual(['child']);
    expect(end).toHaveBeenCalledTimes(when === 'detach' ? 0 : 1);
    await session.stop(false);
  });

  it('invalidates a previously captured stop even when the intervening stop had no client', async () => {
    const session = new Session({ mode: 'shell', workingDir: '/tmp' });
    const stop = session.captureStop(true, () => true);
    await session.stop(false);
    await expect(stop()).rejects.toThrow(/original session changed/);
  });
});
