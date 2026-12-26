import { registeredMuxFixture } from './helpers/registered-mux-fixture.js';
import { sessionTerminal, setPaneWorking } from './helpers/session-terminal.js';
import Fastify from 'fastify';
import fastifyCookie from '@fastify/cookie';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { Session } from '../src/session.js';
import { typeAndSubmit } from '../src/submit-settle.js';
import { registerSessionRoutes } from '../src/web/routes/session-routes.js';
import { installRouteErrorHandler } from '../src/web/route-error-handler.js';
import { createMockRouteContext } from './mocks/index.js';
import { trustedFixtureOwner } from './helpers/trusted-owner-fixture.js';
import { useFakeSubmitTimers, useRealSubmitTimers } from './helpers/submit-verifier-clock.js';

// Idle-only agent wake requires a current idle and empty composer at the write.
const CODEX_EMPTY = '›\n  gpt-6.1-sol high · /owned/fixture\n? for shortcuts';
const CLAUDE_EMPTY = '● Done.\n────────────────────────────────\n❯ \n────────────────────────────────\n  ⏵⏵ bypass permissions on (shift+tab to cycle)';
const CLAUDE_DRAFT = CLAUDE_EMPTY.replace('❯ ', '❯ a half-typed note to myself');

type Mux = { getSession: ReturnType<typeof registeredMuxFixture>['getSession']; capturePaneText: () => string; sendInput: ReturnType<typeof vi.fn> };
const cleanups: Array<() => Promise<void>> = [];
afterEach(async () => {
  while (cleanups.length) await cleanups.pop()!();
});

async function harness(mode: 'claude' | 'codex' | 'opencode', screen: string, sendInput = vi.fn(async () => true)) {
  const app = Fastify({ logger: false });
  await app.register(fastifyCookie);
  const ctx = createMockRouteContext();
  const registry = registeredMuxFixture({ mode, muxName: 'reverie-owned-review', sessionId: 'test-session-1', pid: 42 });
  const mux: Mux = { ...registry, capturePaneText: () => screen, sendInput };
  const session = new Session({ id: 'test-session-1', workingDir: '/tmp', mode: mode as never, useMux: true, mux: mux as never,
    muxSession: registry.subject });
  ctx.sessions.set(session.id, session as never);
  registerSessionRoutes(app, ctx as never, { verifiedOwner: trustedFixtureOwner });
  installRouteErrorHandler(app);
  await app.ready();
  cleanups.push(async () => {
    Object.assign(session, { ptyProcess: null, _muxSession: null });
    await session.stop(false);
    await app.close();
  });
  const wake = (seq = 1) => app.inject({ method: 'POST', url: '/api/sessions/test-session-1/input', payload: { input: 'wake\r', ifIdle: true, clientId: 'review', seq } });
  return { app, session, mux, wake };
}

describe('idle-only wake at the write boundary', () => {
  it('leaves a Claude Code draft alone (the empty-composer proof is not Codex-only)', async () => {
    const h = await harness('claude', CLAUDE_DRAFT);
    const response = await h.wake();
    expect(h.mux.sendInput).not.toHaveBeenCalled();
    expect(response.json()).toMatchObject({success: false, errorCode: 'SESSION_BUSY', data: {delivered: false}});
    expect(response.json().recoveryRequired).toBeUndefined();
  });

  it('wakes an idle Claude Code session through a gate that is re-checked at the keys', async () => {
    const h = await harness('claude', CLAUDE_EMPTY);
    h.mux.sendInput.mockImplementationOnce(async (_id, _input, options: {
      requireEmptyComposer?: boolean; stillIdle?: () => boolean;
    }) => {
      expect(options.requireEmptyComposer).toBe(true);
      expect(sessionTerminal(h.session).muxWriting).toBe(true);
      expect(options.stillIdle!()).toBe(true);
      setPaneWorking(h.session, true);
      expect(options.stillIdle!()).toBe(false);
      return true;
    });
    const response = await h.wake();
    expect(response.json()).toEqual({ delivered: true });
    expect(h.mux.sendInput).toHaveBeenCalledOnce();
    expect(sessionTerminal(h.session).muxWriting).toBe(false);
  });

  it('refuses a harness whose composer it cannot read rather than guess', async () => {
    const h = await harness('opencode', '┃ \n┃ some draft');
    const response = await h.wake();
    expect(h.mux.sendInput).not.toHaveBeenCalled();
    expect(response.json()).toMatchObject({success: false, errorCode: 'SESSION_BUSY', data: {delivered: false}});
    expect(response.json().recoveryRequired).toBeUndefined();
  });

  it('types one wake when two arrive together', async () => {
    let release!: (ok: boolean) => void;
    const sendInput = vi.fn(() => new Promise<boolean>((resolve) => { release = resolve; }));
    const h = await harness('codex', CODEX_EMPTY, sendInput);
    const first = h.wake(1);
    await vi.waitFor(() => expect(sendInput).toHaveBeenCalledOnce());
    const second = await h.wake(2);
    expect(second.json()).toMatchObject({success: false, errorCode: 'SESSION_BUSY', data: {delivered: false}});
    expect(second.json().recoveryRequired).toBeUndefined();
    release(true);
    expect((await first).json()).toEqual({ delivered: true });
    expect(sendInput).toHaveBeenCalledOnce();
  });
});

describe('typeAndSubmit idle gate', () => {
  const CLAUDE = { glyph: '❯', workingLine: 'esc to interrupt' };
  function io(screen: () => string) {
    const keys: string[] = [];
    return {
      keys,
      io: {
        capture: screen,
        sleep: async () => {},
        sendEnter: async () => { keys.push('Enter'); },
        typeText: async (text: string) => { keys.push(text); },
      },
    };
  }

  it('types nothing when the session is no longer idle at the keys', async () => {
    const m = io(() => CLAUDE_EMPTY);
    expect(await typeAndSubmit(m.io, 'wake', CLAUDE, 'pane', true, () => false)).toBe('not-written');
    expect(m.keys).toEqual([]);
  });

  it('withholds Enter when a turn starts while the text settles', async () => {
    let idle = true;
    const m = io(() => CLAUDE_EMPTY);
    m.io.typeText = async (text: string) => { m.keys.push(text); idle = false; };
    expect(await typeAndSubmit(m.io, 'wake', CLAUDE, 'pane', true, () => idle)).toBe('not-written');
    expect(m.keys).toEqual(['wake']);
  });

  it('requires a provably empty Claude Code composer when gated', async () => {
    const m = io(() => CLAUDE_DRAFT);
    expect(await typeAndSubmit(m.io, 'wake', CLAUDE, 'pane', true, () => true)).toBe('not-written');
    expect(m.keys).toEqual([]);
  });

  it('does not press the retry Enter once the session stopped being idle', async () => {
    let idle = true;
    let typed = false;
    const m = io(() => (typed ? CLAUDE_EMPTY.replace('❯ ', '❯ wake') : CLAUDE_EMPTY));
    m.io.typeText = async (text: string) => { m.keys.push(text); typed = true; };
    m.io.sendEnter = async () => { m.keys.push('Enter'); idle = false; };
    expect(await typeAndSubmit(m.io, 'wake', CLAUDE, 'pane', true, () => idle)).toBe('unverified');
    expect(m.keys).toEqual(['wake', 'Enter']);
  });
});

describe('a pane right after an Enter', () => {
  afterEach(useRealSubmitTimers);

  it('is not idle for another write until the turn has had time to show and the submit check has decided', async () => {
    useFakeSubmitTimers();
    const h = await harness('claude', CLAUDE_EMPTY);
    // A chat wake is pressed: the pane does not look busy yet and the composer reads empty.
    expect(await h.session.writeViaMux('wake\r', { requireIdle: true, requireEmptyComposer: true })).toBe(true);
    expect(h.mux.sendInput).toHaveBeenCalledOnce();
    // A /model, a goal or another delivery a moment later must not pass.
    expect(h.session.composerProvablyIdle()).toBe(false);
    expect(await h.session.writeViaMux('/model opus\r', { requireIdle: true, requireEmptyComposer: true })).toBe(false);
    await vi.advanceTimersByTimeAsync(3_000);
    expect(await h.session.writeViaMux('/model opus\r', { requireIdle: true, requireEmptyComposer: true })).toBe(false);
    expect(h.mux.sendInput).toHaveBeenCalledOnce();
    // The turn never showed: once the check has decided and the window has passed, the pane is idle again.
    await vi.advanceTimersByTimeAsync(3_000);
    expect(h.session.composerProvablyIdle()).toBe(true);
    expect(await h.session.writeViaMux('/model opus\r', { requireIdle: true, requireEmptyComposer: true })).toBe(true);
  });
});

describe('the moment after an Enter, when the wall clock steps', () => {
  afterEach(useRealSubmitTimers);

  it('is measured on the monotonic clock: a clock set back does not hold every write for as long', async () => {
    useFakeSubmitTimers();
    const h = await harness('claude', CLAUDE_EMPTY);
    expect(await h.session.writeViaMux('wake\r', { requireIdle: true, requireEmptyComposer: true })).toBe(true);
    await vi.advanceTimersByTimeAsync(6_000);
    // The wall clock is set back an hour (an NTP step): the Enter was not "an hour in the future".
    vi.setSystemTime(Date.now() - 60 * 60_000);
    expect(h.session.composerProvablyIdle()).toBe(true);
    expect(await h.session.writeViaMux('/model opus\r', { requireIdle: true, requireEmptyComposer: true })).toBe(true);
  });
});
