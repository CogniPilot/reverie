import { TmuxManager } from '../src/tmux-manager.js';
import { fakeTerminalInput } from './helpers/fake-tmux-effects.js';
import { fakeTerminalOwner } from './helpers/fake-terminal-owner.js';
import Fastify from 'fastify';
import fastifyCookie from '@fastify/cookie';
import { expect, it, vi } from 'vitest';
// Long text goes to Codex as a bracketed paste (pastesInsteadOfKeys): load-buffer stages it, paste-buffer types it. A plan
// move that takes the composer while the buffer is staged must get nothing pasted; one that takes it after the paste gets the
// text left unsent (Enter withheld) and never replayed. The real HTTP route drives the native input fixture.
vi.mock('node:child_process', async () => {
  const actual = await vi.importActual<typeof import('node:child_process')>('node:child_process');
  return { ...actual,
    execSync: vi.fn(() => ''), spawn: vi.fn(() => ({ on: vi.fn(), unref: vi.fn(), pid: 42 })),
  };
});
const LONG = 'a'.repeat(1100);
import { Session } from '../src/session.js';
import { registerSessionRoutes } from '../src/web/routes/session-routes.js';
import { installRouteErrorHandler } from '../src/web/route-error-handler.js';
import { createMockRouteContext } from './mocks/index.js';
import { trustedFixtureOwner } from './helpers/trusted-owner-fixture.js';

it.each([
  ['load-buffer', [], true],
  ['paste-buffer', ['paste'], false],
  ['paste-buffer-rpc-failure', ['paste'], false],
  ['paste-buffer-subject-replaced', ['paste'], false],
] as const)('a move hold taken at %s: Codex gets only %j typed, seq handed back: %s', async (at, typed, handedBack) => {
  const commands: string[] = [];
  let composer = '';
  const input = fakeTerminalInput();
  const mux = new TmuxManager(fakeTerminalOwner({ effects: input.transport }));
  const binding = { muxName: 'reverie-00000052', sessionId: 'test-session-1', pid: 42, mode: 'codex' };
  (mux as unknown as { sessions: Map<string, unknown> }).sessions.set('test-session-1', binding);
  vi.spyOn(mux, 'capturePaneText').mockImplementation(() => `› ${composer}\n\n  gpt-6.1-sol high · /owned/fixture`);
  const session = new Session({ id: 'test-session-1', workingDir: '/owned/fixture', mode: 'codex', useMux: true, mux, muxSession: binding as never });
  let release: (() => void) | undefined;
  const app = Fastify({ logger: false }); await app.register(fastifyCookie);
  const ctx = createMockRouteContext(); ctx.sessions.set(session.id, session as never);
  registerSessionRoutes(app, ctx as never, { verifiedOwner: trustedFixtureOwner });
  installRouteErrorHandler(app); await app.ready();
  const send = input.mockImplementation((_socket, _target, _pid, command) => {
    commands.push(command.kind);
    if (command.kind === 'paste') composer = LONG;
    if (command.kind === 'enter') composer = '';
    const holdAt = at === 'load-buffer' ? 'stage' : 'paste';
    if (command.kind === holdAt) {
      release ??= session.pauseCapacityRetry();
      if (at === 'paste-buffer-subject-replaced') {
        (mux as unknown as { sessions: Map<string, unknown> }).sessions.set(session.id, { ...binding });
      }
    }
    return { outcome: async () => command.kind === 'paste' && at === 'paste-buffer-rpc-failure' ? 'unconfirmed' : 'applied' };
  });
  try {
    const result = await app.inject({ method: 'POST', url: '/api/sessions/test-session-1/input',
      headers: { 'x-reverie-parent-session': 'another-agent' }, payload: { input: `${LONG}\r`, clientId: 'codex-paste', seq: 1 } });
    expect(session.composerHeldByMove).toBe(true);
    expect(commands.filter(kind => ['paste', 'literal', 'enter'].includes(kind))).toEqual(typed);
    expect(session.shouldApplyInput('codex-paste', 1)).toBe(handedBack);
    const uncertain = at === 'paste-buffer-rpc-failure' || at === 'paste-buffer-subject-replaced';
    if (uncertain) {
      expect(result.json()).toMatchObject({success: false, errorCode: 'OPERATION_FAILED', recoveryRequired: true});
      expect(session.terminalInputHeld).toBe(true);
    } else {
      expect(result.json()).toMatchObject({success: false, errorCode: 'SESSION_BUSY'});
      expect(result.json().recoveryRequired).toBeUndefined();
      expect(session.terminalInputHeld).toBe(false);
      if (!handedBack) expect(result.json().data).toEqual({delivered: false, typedUnsent: true});
    }
    if (!handedBack) {
      const issued = [...commands];
      const duplicate = await app.inject({method: 'POST', url: '/api/sessions/test-session-1/input', headers: {'x-reverie-parent-session': 'another-agent'}, payload: {input: `${LONG}\r`, clientId: 'codex-paste', seq: 1}});
      expect(commands).toEqual(issued);
      expect(duplicate.json()).toMatchObject(uncertain ? {recoveryRequired: true} : {data: {delivered: false, typedUnsent: true}});
    }
  } finally {
    send.mockRestore();
    release?.();
    Object.assign(session, { ptyProcess: null, _muxSession: null }); await session.stop(false);
    mux.destroy(); await app.close();
  }
});
