import { describe, expect, it, vi } from 'vitest';
import { LiveSessionMap } from '../src/rust-front/live-session-map.js';
import { Session } from '../src/session.js';
import type { CapturedMuxEnd, TerminalMultiplexer } from '../src/mux-interface.js';
import { registeredMuxFixture } from './helpers/registered-mux-fixture.js';

function fixture() {
  const registry = registeredMuxFixture({
    sessionId: 'original-session', muxName: 'reverie-original', pid: 120, mode: 'shell', owner: 'first',
  });
  const end = vi.fn<CapturedMuxEnd['end']>(async admitted => admitted() && registry.sessions.delete(registry.subject.sessionId));
  const mux = {
    getSession: registry.getSession,
    captureSessionEnd: () => ({ current: () => registry.getSession(registry.subject.sessionId) === registry.subject, end }),
  };
  const session = new Session({
    id: registry.subject.sessionId, owner: 'first', workingDir: '/tmp', mode: 'shell', useMux: true,
    mux: mux as unknown as TerminalMultiplexer, muxSession: registry.subject,
  });
  session.addChildAgentId('child');
  return { session, end, registry };
}

describe('session stop authority', () => {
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

  it('invalidates a previously captured stop even when the intervening stop had no client', async () => {
    const session = new Session({ mode: 'shell', workingDir: '/tmp' });
    const stop = session.captureStop(true, () => true);
    await session.stop(false);
    await expect(stop()).rejects.toThrow(/original session changed/);
  });
});
