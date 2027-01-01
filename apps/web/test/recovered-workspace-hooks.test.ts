/** Boot hooks may touch only workspaces selected with the recovered panes. */
import { existsSync, mkdirSync, mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { expect, it, vi } from 'vitest';
import { LiveSessionMap } from '../src/rust-front/live-session-map.js';
import { Session } from '../src/session.js';
import { StateStore } from '../src/state-store.js';
import { WebServer } from '../src/web/server.js';

const probes = vi.hoisted(() => ({ touch: vi.fn<(path: string) => void>() }));
vi.mock('../src/utils/index.js', async importOriginal => {
  const module = await importOriginal<typeof import('../src/utils/index.js')>();
  return {
    ...module,
    probePath: (path: string) => {
      probes.touch(path);
      return module.probePath(path);
    },
  };
});

it.each([
  'enabled', 'disabled', 'replacement', 'owner round trip', 'changed mode', 'after probe', 'unrelated',
  'Docker enabled', 'Docker revoked',
] as const)(
  'selects local Claude hook targets before reading the preference (%s)', async change => {
    const home = mkdtempSync(join(tmpdir(), 'recovered-workspaces-'));
    const sessions = new LiveSessionMap();
    const store = new StateStore(join(home, 'state.json'));
    const dir = (name: string) => {
      const path = join(home, name);
      mkdirSync(path);
      return path;
    };
    const target = dir('local');
    const adjacent = dir('adjacent');
    const container = dir('opted-out');
    const shell = dir('shell');
    const pane = (id: string, workingDir: string) => ({
      sessionId: id, workingDir, mode: 'claude', owner: 'current', muxName: 'pane-' + id,
      pid: 45, createdAt: 1, attached: false,
    });
    const docker = change.startsWith('Docker') ? { container: 'selected', hooksEnabled: true } : undefined;
    const rows = [
      { ...pane('first', target), docker },
      { ...pane('container', container), docker: { container: 'fixture', hooksEnabled: false } },
      { ...pane('shell', shell), mode: 'shell' },
    ];
    const added: Session[] = [];
    const start = vi.spyOn(Session.prototype, 'startInteractive').mockResolvedValue(undefined);
    const replaceOwner = () => {
      const original = sessions.get('first')!;
      original.owner = 'changed';
      original.owner = 'current';
    };
    probes.touch.mockImplementation(path => {
      if (change === 'after probe' && path === target) replaceOwner();
    });
    const server = Object.assign(Object.create(WebServer.prototype) as { restoreMuxSessions(): Promise<boolean> }, {
      sessions, store,
      mux: {
        reconcileSessions: async () => ({ alive: rows.map(row => row.sessionId), dead: [], discovered: [] }),
        getSessions: () => rows.slice(),
        getSession: (id: string) => rows.find(row => row.sessionId === id),
      },
      getClaudeModeConfig: async () => ({ claudeMode: 'default' }),
      planRebootRestoreOffer: vi.fn(),
      setupSessionListeners: (session: Session) => { added.push(session); },
      persistSessionState: vi.fn(),
      terminals: { statsStart: async () => {} },
      getWorkspaceHooksEnabled: async () => {
        if (change === 'replacement' || change === 'unrelated') {
          const id = change === 'unrelated' ? 'unrelated' : 'first';
          const replacement = new Session({ id, mode: 'claude', workingDir: adjacent, owner: 'current' });
          added.push(replacement);
          sessions.set(id, replacement);
        }
        if (change === 'owner round trip') replaceOwner();
        if (change === 'Docker revoked') docker!.hooksEnabled = false;
        if (change === 'changed mode') {
          const original = sessions.get('first')!;
          original.setMode('shell');
          original.setMode('claude');
        }
        return change !== 'disabled';
      },
    });
    try {
      const completed = await server.restoreMuxSessions();
      expect(start).toHaveBeenCalledTimes(rows.length);
      expect(added.length).toBeGreaterThanOrEqual(rows.length);
      const installed = (workspace: string) => existsSync(join(workspace, '.claude', 'settings.local.json'));
      expect(installed(adjacent)).toBe(false);
      expect(installed(container)).toBe(false);
      expect(installed(shell)).toBe(false);
      expect(installed(target)).toBe(['enabled', 'Docker enabled', 'unrelated'].includes(change));
      if (change === 'enabled' || change === 'disabled') expect(completed).toBe(true);
    } finally {
      probes.touch.mockReset();
      start.mockRestore();
      for (const session of added) await session.stop(false);
      store.flush();
      rmSync(home, { recursive: true, force: true });
    }
  },
);
