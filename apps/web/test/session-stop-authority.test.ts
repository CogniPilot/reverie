import { describe, expect, it, vi } from 'vitest';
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
  return { session, end };
}

describe('session stop authority', () => {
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
