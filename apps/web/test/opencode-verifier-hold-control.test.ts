import { registeredMuxFixture } from './helpers/registered-mux-fixture.js';
import { useFakeSubmitTimers, useRealSubmitTimers } from './helpers/submit-verifier-clock.js';
import { expect, it, vi } from 'vitest';
import { Session } from '../src/session.js';
import { typeIntoOpencode } from '../src/opencode-input.js';

it.each(['before-verifier', 'inside-opencode'] as const)('retains the agent move gate through an OpenCode delayed verifier Enter: %s', async (holdAt) => {
  useFakeSubmitTimers();
  const keys: string[] = [];
  let composer = '', verifying = false;
  let verifierWrites = 0;
  let release: (() => void) | undefined;
  const screen = () => `┃ ${composer}\n────────────────────`;
  const registry = registeredMuxFixture({mode: 'opencode',  muxName: 'reverie-owned-review', sessionId: 'test-session-1', pid: 42 });
  const mux = { ...registry, capturePaneText: screen,
    sendInput: async (_id: string, data: string) => {
      if (verifying) verifierWrites++;
      const outcome = await typeIntoOpencode({ capture: screen,
        sleep: async () => { if (verifying && holdAt === 'inside-opencode' && !release) release = session.pauseCapacityRetry(); },
        write: async (command) => {
          if (command.kind === 'literal') { composer += command.text; keys.push('text'); }
          if (command.kind === 'enter') keys.push(verifying ? 'lateVerifierEnter' : 'initialEnter');
        } }, { text: data.replace(/[\r\n]/g, ''), enter: data.includes('\r'),
          paste: false, buffer: 'owned', confirm: { glyph: '┃' } });
      return outcome !== 'not-written';
    } };
  const session = new Session({ id: 'test-session-1', workingDir: '/owned/fixture', mode: 'opencode', useMux: true,
    mux: mux as never, muxSession: registry.subject });
  try {
    await session.writeViaMux('synthetic note\r', { agentInput: true, opencodeGuard: true });
    expect(keys).toEqual(['text', 'initialEnter', 'initialEnter']);
    verifying = true;
    if (holdAt === 'before-verifier') release = session.pauseCapacityRetry();
    await vi.advanceTimersByTimeAsync(2100);
    expect(session.composerHeldByMove).toBe(true);
    expect(verifierWrites).toBe(holdAt === 'inside-opencode' ? 1 : 0);
    expect(keys).toEqual(['text', 'initialEnter', 'initialEnter']);
  } finally {
    release?.(); Object.assign(session, { ptyProcess: null, _muxSession: null }); await session.stop(false);
    useRealSubmitTimers();
  }
});
