import { TmuxManager } from '../src/tmux-manager.js';
import { fakeTerminalInput } from './helpers/fake-tmux-effects.js';
import { fakeTerminalOwner } from './helpers/fake-terminal-owner.js';
import Fastify from 'fastify';
import fastifyCookie from '@fastify/cookie';
import { expect, it, vi } from 'vitest';
vi.mock('node:child_process', async () => {
  const actual = await vi.importActual<typeof import('node:child_process')>('node:child_process');
  return { ...actual,
    execSync: vi.fn(() => ''), spawn: vi.fn(() => ({ on: vi.fn(), unref: vi.fn(), pid: 42 })),
  };
});
import { Session } from '../src/session.js';
import { registerSessionRoutes } from '../src/web/routes/session-routes.js';
import { installRouteErrorHandler } from '../src/web/route-error-handler.js';
import { createMockRouteContext } from './mocks/index.js';
import { trustedFixtureOwner } from './helpers/trusted-owner-fixture.js';

it('independent: actual OpenCode paste transport must not write text after a move takes its composer during buffer staging', async () => {
  const commands: string[] = [];
  let composer = '';
  const oldPaste = process.env.REVERIE_OPENCODE_PASTE; process.env.REVERIE_OPENCODE_PASTE = '1';
  const input = fakeTerminalInput();
  const mux = new TmuxManager(fakeTerminalOwner({ effects: input.transport }));
  const binding = { muxName: 'reverie-00000051', sessionId: 'test-session-1', pid: 42, mode: 'opencode' };
  (mux as unknown as { sessions: Map<string, unknown> }).sessions.set('test-session-1', binding);
  vi.spyOn(mux, 'capturePaneText').mockImplementation(() => `┃ ${composer}\n\n  tab agents  ctrl+p commands`);
  const session = new Session({ id: 'test-session-1', workingDir: '/owned/fixture', mode: 'opencode', useMux: true,
    mux, muxSession: binding as never });
  let release: (() => void) | undefined;
  const app = Fastify({ logger: false }); await app.register(fastifyCookie);
  const ctx = createMockRouteContext(); ctx.sessions.set(session.id, session as never);
  registerSessionRoutes(app, ctx as never, { verifiedOwner: trustedFixtureOwner });
  installRouteErrorHandler(app); await app.ready();
  const send = input.mockImplementation((_socket, _target, _pid, command) => {
    commands.push(command.kind);
    if (command.kind === 'stage') release ??= session.pauseCapacityRetry();
    if (command.kind === 'paste') composer = 'agent note';
    if (command.kind === 'enter') composer = '';
    return { outcome: async () => 'applied' };
  });
  try {
    const result = await app.inject({ method: 'POST', url: '/api/sessions/test-session-1/input',
      headers: { 'x-reverie-parent-session': 'another-agent' },
      payload: { input: 'agent note\r', clientId: 'review-opencode', seq: 1 } });
    expect(session.composerHeldByMove).toBe(true);
    console.log(JSON.stringify({ phase: 'hold-after-buffer-before-paste', status: result.statusCode, held: session.composerHeldByMove,
      syntheticNativeCommands: commands }));
    expect(commands).toContain('stage');
    expect(commands).not.toContain('paste');
    expect(commands).not.toContain('enter');
    expect(session.shouldApplyInput('review-opencode', 1)).toBe(true); // staging alone typed no bytes: the seq is handed back
  } finally {
    send.mockRestore();
    release?.();
    if (oldPaste === undefined) delete process.env.REVERIE_OPENCODE_PASTE; else process.env.REVERIE_OPENCODE_PASTE = oldPaste;
    Object.assign(session, { ptyProcess: null, _muxSession: null }); await session.stop(false);
    mux.destroy(); await app.close();
  }
});
