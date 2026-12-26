import { expect, it } from 'vitest';
import { muxNameForSession } from '../src/mux-interface.js';
import { parseRemoteSessionList } from '../src/remote-hosts.js';
import { TmuxManager } from '../src/tmux-manager.js';
import type { MuxSession } from '../src/types.js';
import { fakeTerminalOwner } from './helpers/fake-terminal-owner.js';
import { fakeTmuxEffects } from './helpers/fake-tmux-effects.js';

it.each([true, false])('preserves an archived SSH terminal without running effects (owned=%s)', async (owned) => {
  const effects = fakeTmuxEffects();
  const mux = new TmuxManager(fakeTerminalOwner({ effects: effects.transport }));
  const sessionId = '70000000-0000-4000-8000-000000000004';
  const remote = {
    hostId: 'archived', label: 'Archived', host: 'fixture.invalid', username: 'fixture', remotePath: '/work', owned,
  };
  const options = { sessionId, workingDir: '/synthetic', mode: 'shell' as const };
  try {
    const initialEffects = effects.seen.length;
    await expect(mux.createSession({ ...options, remote, workerAttachOnly: !owned }))
      .rejects.toThrow('Remote SSH sessions are retired');
    const archived: MuxSession = {
      ...options, muxName: muxNameForSession(sessionId), pid: 4242, attached: false, createdAt: 1, remote,
    };
    mux.registerSession(archived);
    await expect(mux.createSession(options)).rejects.toThrow('Remote SSH sessions are retired');
    await expect(mux.respawnPane({ ...options, remote })).resolves.toBeNull();
    await expect(mux.respawnPane(options)).resolves.toBeNull();
    expect(mux.getSession(sessionId)).toBe(archived);
    expect(effects.seen).toHaveLength(initialEffects);
  } finally {
    mux.destroy();
  }
});

it('parses the client count in historical shared session listings', () => {
  const rows = parseRemoteSessionList([
    'reverie-solo\\t1\\t100\\t1',
    'reverie-shared\\t2\\t200\\t3',
    'reverie-idle\\t0\\t300\\t1',
  ].join('\n'));
  expect(rows).toMatchObject([
    { name: 'reverie-solo', attachedClients: 1, attached: true },
    { name: 'reverie-shared', attachedClients: 2, attached: true },
    { name: 'reverie-idle', attachedClients: 0, attached: false },
  ]);
});
