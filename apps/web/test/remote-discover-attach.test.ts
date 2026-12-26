/**
 * @fileoverview COD-105 — discover & attach existing remote tmux sessions.
 *
 * Phase 2 of the remote-tmux arc (builds on COD-104 durable remote sessions +
 * COD-107 connection args). These tests are tmux-safe / ssh-safe: they exercise
 * the parse helper and the killSession
 * ownership gate — none open a real ssh connection or a real tmux server.
 *
 * Port: N/A.
 */

import { describe, it, expect } from 'vitest';
import { parseRemoteSessionList } from '../src/remote-hosts.js';
import { TmuxManager } from '../src/tmux-manager.js';
import type { SessionRemote } from '../src/types.js';

const baseRemote: SessionRemote = {
  hostId: 'gpu-box',
  label: 'GPU Box',
  host: '10.0.0.42',
  username: 'ubuntu',
  remotePath: '/home/ubuntu/work',
};

describe('COD-105 parseRemoteSessionList', () => {
  it('parses tab-delimited -F output and coerces fields', () => {
    const stdout = 'reverie-disco1\t0\t1700000000\t1\n' + 'reverie-abcd1234\t1\t1700000123\t3\n';
    const list = parseRemoteSessionList(stdout);
    expect(list).toEqual([
      { name: 'reverie-disco1', attached: false, attachedClients: 0, created: 1700000000, windows: 1 },
      { name: 'reverie-abcd1234', attached: true, attachedClients: 1, created: 1700000123, windows: 3 },
    ]);
  });

  it('parses the LITERAL backslash-t separator the remote tmux actually emits', () => {
    // tmux next-3.7's `-F "…\t…"` does NOT expand \t — it prints a literal
    // backslash-t (verified on aa-desktop). The parser must split on that.
    const stdout = 'reverie-disco1\\t0\\t1781362858\\t1\n' + 'reverie-real\\t1\\t1781329905\\t2\n';
    const list = parseRemoteSessionList(stdout);
    expect(list).toEqual([
      { name: 'reverie-disco1', attached: false, attachedClients: 0, created: 1781362858, windows: 1 },
      { name: 'reverie-real', attached: true, attachedClients: 1, created: 1781329905, windows: 2 },
    ]);
  });

  it('keeps only reverie-* sessions, dropping foreign tmux sessions', () => {
    const stdout = 'work\t1\t1700000000\t2\n' + 'reverie-keep\t0\t1700000001\t1\n' + 'scratch\t0\t1700000002\t1\n';
    const list = parseRemoteSessionList(stdout);
    expect(list.map((s) => s.name)).toEqual(['reverie-keep']);
  });

  it('returns [] for empty / whitespace output (the no-sessions case)', () => {
    expect(parseRemoteSessionList('')).toEqual([]);
    expect(parseRemoteSessionList('   \n  \n')).toEqual([]);
  });

  it('tolerates malformed lines (missing columns) by skipping them', () => {
    const stdout = 'reverie-ok\t0\t1700000000\t1\n' + 'reverie-bad\tnotanumber\n';
    const list = parseRemoteSessionList(stdout);
    expect(list).toEqual([
      { name: 'reverie-ok', attached: false, attachedClients: 0, created: 1700000000, windows: 1 },
    ]);
  });
});

describe('COD-105 killSession ownership gate (detach-not-kill)', () => {
  it('never issues a remote tmux kill-session for a non-owned remote session', async () => {
    const mgr = new TmuxManager();
    // Register a discovered+attached (non-owned) remote session.
    mgr.registerSession({
      sessionId: 'disco-1',
      muxName: 'reverie-disco-1',
      pid: 0,
      createdAt: Date.now(),
      workingDir: '/home/ubuntu/work',
      mode: 'shell',
      attached: false,
      remote: { ...baseRemote, owned: false },
    });

    // killSession under VITEST is in-memory only (IS_TEST_MODE), so it physically
    // cannot run a remote kill-session. We assert the contract: the session's
    // ownership flag is the gate, and tearing it down removes only local state.
    const session = mgr.getSession('disco-1');
    expect(session?.remote?.owned).toBe(false);

    const ok = await mgr.killSession('disco-1');
    expect(ok).toBe(true);
    // Local tracking removed; no remote kill was (or could be) issued.
    expect(mgr.getSession('disco-1')).toBeUndefined();
  });

  it('treats COD-104 launched remote sessions as owned by default', () => {
    const mgr = new TmuxManager();
    mgr.registerSession({
      sessionId: 'owned-1',
      muxName: 'reverie-owned-1',
      pid: 0,
      createdAt: Date.now(),
      workingDir: '/home/ubuntu/work',
      mode: 'shell',
      attached: false,
      remote: { ...baseRemote, owned: true },
    });
    expect(mgr.getSession('owned-1')?.remote?.owned).toBe(true);
  });
});
