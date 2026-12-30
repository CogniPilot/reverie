import { trustedFixtureOwner } from '../helpers/trusted-owner-fixture.js';
import { setPaneWorking } from '../helpers/session-terminal.js';
/**
 * @fileoverview A lost input must stay retryable.
 *
 * POST /api/sessions/:id/input answers 200 BEFORE the write is attempted — the mux
 * write is fire-and-forget so the HTTP response never waits on a tmux child. The
 * dedup bookkeeping, however, recorded the (clientId, seq) pair as applied at that
 * same moment. A write that then failed left the client with a 200, no message in
 * the pane, and a seq the server would reject as a duplicate on retry: the input was
 * unrecoverable by the very mechanism meant to make delivery reliable.
 *
 * Observed in the wild: a prompt shown as sent in a chat client, a 200 in the proxy
 * log, and an empty prompt line in the pane.
 */

import fastifyCookie from '@fastify/cookie';
import Fastify, { type FastifyInstance } from 'fastify';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

import { Session } from '../../src/session.js';
import { TerminalPaneRefusedError } from '../../src/terminal-input-outcome.js';
import { agentSend, EXIT, type AgentDeps } from '../../src/cli-agent.js';
import { ApiErrorCode, httpStatusForErrorCode } from '../../src/types.js';
import { installRouteErrorHandler } from '../../src/web/route-error-handler.js';
import { isPlainPromptInput } from '../../src/web/route-helpers.js';
import { registerSessionRoutes, _resetPaneLivenessState } from '../../src/web/routes/session-routes.js';
import { sessionWaits } from '../../src/web/session-wait-registry.js';
import { createMockRouteContext, type MockRouteContext } from '../mocks/index.js';

async function createEnvelopeHarness(options: Parameters<typeof registerSessionRoutes>[2] = {}): Promise<{ app: FastifyInstance; ctx: MockRouteContext }> {
  const app = Fastify({ logger: false });
  await app.register(fastifyCookie);
  const ctx = createMockRouteContext();
  registerSessionRoutes(app, ctx as never, { ...options, verifiedOwner: trustedFixtureOwner });

  app.addHook('preSerialization', (req, reply, payload: unknown, done) => {
    if (!req.url.startsWith('/api')) return done(null, payload);
    if (payload === null || typeof payload !== 'object') return done(null, payload);
    const p = payload as { success?: unknown; errorCode?: unknown };
    if (p.success === false) {
      if (reply.statusCode === 200 && typeof p.errorCode === 'string') {
        reply.code(httpStatusForErrorCode(p.errorCode as ApiErrorCode));
      }
      return done(null, payload);
    }
    if (p.success === true) return done(null, payload);
    return done(null, { success: true, data: payload });
  });

  installRouteErrorHandler(app);
  await app.ready();
  return { app, ctx };
}

describe('input dedup bookkeeping', () => {
  const make = () => new Session({ workingDir: '/tmp', mode: 'claude' });

  it('accepts an increasing seq once and rejects the replay', () => {
    const s = make();
    expect(s.shouldApplyInput('c1', 1)).toBe(true);
    expect(s.shouldApplyInput('c1', 1)).toBe(false);
    expect(s.shouldApplyInput('c1', 2)).toBe(true);
  });

  it('forgetInputSeq re-opens a failed delivery for retry', () => {
    const s = make();
    expect(s.shouldApplyInput('c1', 7)).toBe(true);

    s.forgetInputSeq('c1', 7); // the write failed after the 200 went out

    expect(s.shouldApplyInput('c1', 7)).toBe(true);
  });

  it('does not re-open a seq that a later input has superseded', () => {
    // Rolling back blindly would let an old, already-superseded message replay.
    const s = make();
    s.shouldApplyInput('c1', 7);
    s.shouldApplyInput('c1', 8);

    s.forgetInputSeq('c1', 7);

    expect(s.shouldApplyInput('c1', 8)).toBe(false);
    expect(s.lastInputSeq('c1')).toBe(8);
  });

  it('is scoped per client', () => {
    const s = make();
    s.shouldApplyInput('c1', 5);
    s.forgetInputSeq('c2', 5);
    expect(s.shouldApplyInput('c1', 5)).toBe(false);
  });

  it('tolerates a rollback for a client that was never seen', () => {
    const s = make();
    expect(() => s.forgetInputSeq('ghost', 3)).not.toThrow();
  });
});

describe('Session.write delivery signal', () => {
  it('reports false when there is no PTY instead of swallowing the data', () => {
    // The silent swallow was the third way input could vanish: no PTY, no error,
    // no return value — the caller had no way to know.
    const s = new Session({ workingDir: '/tmp', mode: 'claude' });
    expect(s.write('hello\r')).toBe(false);
  });
});

/**
 * Wiring, not primitives.
 *
 * The first version of this file tested Session directly and nothing else: reverting
 * the route to master — deleting the rollback call, the load-bearing half of the fix —
 * left all six tests green. These drive the actual HTTP route.
 */
describe('POST /api/sessions/:id/input rollback wiring', () => {
  let harness: { app: FastifyInstance; ctx: MockRouteContext };

  beforeEach(async () => {
    harness = await createEnvelopeHarness();
  });
  afterEach(async () => {
    await harness.app.close();
  });

  const post = (body: Record<string, unknown>, id = 'test-session-1') =>
    harness.app.inject({ method: 'POST', url: `/api/sessions/${id}/input`, payload: body });

  it('rolls the seq back when both the mux write and the direct write fail', async () => {
    const session = harness.ctx.sessions.get('test-session-1')!;
    session.failWrites = true; // writeViaMux false AND write() false

    await post({ input: 'lost\r', useMux: true, clientId: 'c1', seq: 1 });
    await new Promise((r) => setTimeout(r, 20)); // the mux write is fire-and-forget

    // The retry the client would make must be accepted, not swallowed as a duplicate.
    expect(session.shouldApplyInput('c1', 1)).toBe(true);
  });

  it('keeps the seq burnt when delivery succeeded', async () => {
    const session = harness.ctx.sessions.get('test-session-1')!;

    await post({ input: 'fine\r', useMux: true, clientId: 'c1', seq: 1 });
    await new Promise((r) => setTimeout(r, 20));

    expect(session.shouldApplyInput('c1', 1)).toBe(false);
  });

  it('rolls the seq back on the non-mux path too', async () => {
    // Known no effect is refused explicitly; the exact request remains retryable.
    const session = harness.ctx.sessions.get('test-session-1')!;
    session.failWrites = true;

    const res = await post({ input: 'x\r', useMux: false, clientId: 'c2', seq: 5 });

    expect(res.statusCode).toBe(409);
    expect(res.json().data).toEqual({delivered: false});
    expect(res.json().recoveryRequired).toBeUndefined();
    expect(session.shouldApplyInput('c2', 5)).toBe(true);
  });
});

/**
 * A plain prompt goes through the mux even when the caller did not say `useMux`.
 *
 * Measured on Claude Code 2.1.283: a direct write of `<text>\r` arrives as one burst,
 * a burst of about a hundred characters is taken as a paste, and its `\r` lands as a
 * newline in the composer, so a script's prompt sat there unsent while the route
 * answered 200. The mux path types the text, presses Enter on its own, and arms the
 * submit verifier.
 */
describe('POST /api/sessions/:id/input plain-prompt routing', () => {
  let harness: { app: FastifyInstance; ctx: MockRouteContext };

  beforeEach(async () => {
    harness = await createEnvelopeHarness();
  });
  afterEach(async () => {
    await harness.app.close();
  });

  const post = (body: Record<string, unknown>) =>
    harness.app.inject({ method: 'POST', url: '/api/sessions/test-session-1/input', payload: body });
  const spies = () => {
    const session = harness.ctx.sessions.get('test-session-1')!;
    return { session, viaMux: vi.spyOn(session, 'writeViaMux'), direct: vi.spyOn(session, 'write') };
  };
  const LONG_PROMPT =
    'Reply with only the word ok and nothing else, this sentence is padding to reach about one hundred chars.\r';

  it('sends a prompt with no useMux through the mux, not as one burst', async () => {
    const { viaMux, direct } = spies();

    const res = await post({ input: LONG_PROMPT });

    expect(res.statusCode).toBe(200);
    expect(viaMux).toHaveBeenCalledWith(LONG_PROMPT, { fromUser: true, admitted: expect.any(Function), onTypedUnsent: expect.any(Function) });
    expect(direct).not.toHaveBeenCalled();
  });

  it('an agent\u2019s send (the request names its calling session) asks for the OpenCode shell-mode guard; a person\u2019s typing does not', async () => {
    const { viaMux } = spies();
    await harness.app.inject({
      method: 'POST',
      url: '/api/sessions/test-session-1/input',
      headers: { 'x-reverie-parent-session': '0000002d-0035-4000-8000-000000000047' },
      payload: { input: LONG_PROMPT },
    });
    // An agent's write also answers to a plan move's hold at the write itself (agentInput, plan-move-input-hold.test.ts).
    expect(viaMux).toHaveBeenLastCalledWith(LONG_PROMPT, expect.objectContaining({ fromUser: true, opencodeGuard: true, agentInput: true }));
    await post({ input: LONG_PROMPT });
    expect(viaMux).toHaveBeenLastCalledWith(LONG_PROMPT, { fromUser: true, admitted: expect.any(Function), onTypedUnsent: expect.any(Function) });
  });

  it('an agent\u2019s text for an OpenCode pane has its ! made fullwidth even on the direct-write fallback; a person\u2019s is untouched', async () => {
    const { session, viaMux, direct } = spies();
    (session as unknown as { mode: string }).mode = 'opencode';
    viaMux.mockResolvedValue(false);
    const text = `${LONG_PROMPT.slice(0, -1)}!\r`;
    await harness.app.inject({
      method: 'POST',
      url: '/api/sessions/test-session-1/input',
      headers: { 'x-reverie-parent-session': '0000002d-0035-4000-8000-000000000047' },
      payload: { input: text },
    });
    expect(direct).toHaveBeenLastCalledWith(text.replace('!', '\uFF01'), expect.objectContaining({ fromUser: true, agentInput: true }));
    await post({ input: text });
    expect(direct).toHaveBeenLastCalledWith(text, { fromUser: true, admitted: expect.any(Function) });
    // a Claude pane keeps its ! for everyone
    (session as unknown as { mode: string }).mode = 'claude';
    await harness.app.inject({
      method: 'POST',
      url: '/api/sessions/test-session-1/input',
      headers: { 'x-reverie-parent-session': '0000002d-0035-4000-8000-000000000047' },
      payload: { input: text },
    });
    expect(direct).toHaveBeenLastCalledWith(text, expect.objectContaining({ fromUser: true, agentInput: true }));
  });

  it('answers only once the mux write is done, so the next frame cannot overtake it', async () => {
    // The browser's POST fallback sends frames one at a time and waits for each 2xx;
    // a fire-and-forget write here would let its next keystroke land before the Enter.
    const { viaMux } = spies();
    let finished = false;
    viaMux.mockImplementation(async () => {
      await new Promise((r) => setTimeout(r, 30));
      finished = true;
      return true;
    });

    await post({ input: 'ok\r', clientId: 'browser-1', seq: 1 });

    expect(finished).toBe(true);
  });

  it('falls back to the direct write when the mux write fails', async () => {
    const { viaMux, direct } = spies();
    viaMux.mockResolvedValue(false);

    await post({ input: 'hello\r' });

    expect(direct).toHaveBeenCalledWith('hello\r', { fromUser: true, admitted: expect.any(Function) });
  });

  it('keeps the raw write for an explicit useMux: false', async () => {
    const { viaMux, direct } = spies();

    await post({ input: LONG_PROMPT, useMux: false });

    expect(direct).toHaveBeenCalledWith(LONG_PROMPT, { fromUser: true, admitted: expect.any(Function) });
    expect(viaMux).not.toHaveBeenCalled();
  });

  it.each([
    ['a bare Enter', '\r'],
    ['text with no Enter', 'hello'],
    ['an arrow key', '\x1b[A'],
    ['a bracketed paste frame', '\x1b[200~line one\nline two\x1b[201~'],
    ['a line feed inside', 'line one\nline two\r'],
    ['two Enters', 'hello\r\r'],
    ['a tab', 'a\tb\r'],
  ])('leaves %s on the direct write', async (_label, input) => {
    const { viaMux, direct } = spies();

    await post({ input });

    expect(direct).toHaveBeenCalledWith(input, { fromUser: true, admitted: expect.any(Function) });
    expect(viaMux).not.toHaveBeenCalled();
  });
});

describe('isPlainPromptInput', () => {
  it('accepts printable text ending in exactly one carriage return', () => {
    expect(isPlainPromptInput('run the tests\r')).toBe(true);
    expect(isPlainPromptInput('ünïcødé and emoji 🚀\r')).toBe(true);
  });

  it('refuses anything carrying another control character', () => {
    for (const input of ['\r', 'x', 'x\n', 'x\r\n', 'x\r\r', '\x1b[Ax\r', 'a\tb\r', 'x\x7f\r', 'x\u009b\r', '\rx']) {
      expect(isPlainPromptInput(input), JSON.stringify(input)).toBe(false);
    }
  });
});

describe('POST /api/sessions/:id/input ifIdle (agent wake)', () => {
  let harness: { app: FastifyInstance; ctx: MockRouteContext };
  beforeEach(async () => {
    harness = await createEnvelopeHarness();
  });
  afterEach(async () => {
    await harness.app.close();
  });
  const post = (body: Record<string, unknown>) =>
    harness.app.inject({ method: 'POST', url: '/api/sessions/test-session-1/input', payload: body });

  it('refuses a working session before typing or spending the seq', async () => {
    const session = harness.ctx.sessions.get('test-session-1')!;
    session.isWorking = true;
    const res = await post({ input: 'wake\r', useMux: true, clientId: 'w1', seq: 1, ifIdle: true });
    expect(res.statusCode).toBe(409);
    expect(res.json().errorCode).toBe(ApiErrorCode.SESSION_BUSY);
    expect(session.writeBuffer).toEqual([]);
    expect(session.shouldApplyInput('w1', 1)).toBe(true);
  });

  it('observes an original idle-only request after it becomes working without reclassifying its pending or confirmed receipt', async () => {
    const session = harness.ctx.sessions.get('test-session-1')!;
    let entered!: () => void, settle!: (sent: boolean) => void;
    const started = new Promise<void>(resolve => {entered = resolve;});
    const mux = vi.spyOn(session, 'writeViaMux').mockImplementation(() => {
      entered(); return new Promise<boolean>(resolve => {settle = resolve;});
    });
    const body = {input: 'original wake\r', useMux: true, clientId: 'original', seq: 1, ifIdle: true};
    const first = post(body).then(response => response); await started;
    try {
      session.isWorking = true;
      const pending = await post(body); expect(pending.json().data).toEqual({pending: true});
      settle(true); expect((await first).json().data.delivered).toBe(true);
      expect((await post(body)).json().data).toEqual({});
      const fresh = await post({...body, clientId: 'fresh'});
      expect(fresh.statusCode).toBe(409); expect(fresh.json().error).toContain('nothing was typed');
      expect(session.lastInputSeq('fresh')).toBe(0); expect(mux).toHaveBeenCalledOnce();
    } finally {settle?.(true);}
  });

  it('writes an idle session through the mux with an empty composer required and no raw fallback', async () => {
    const session = harness.ctx.sessions.get('test-session-1')!;
    const mux = vi.spyOn(session, 'writeViaMux').mockResolvedValue(false);
    const raw = vi.spyOn(session, 'write');
    const res = await post({ input: 'wake\r', useMux: true, clientId: 'w2', seq: 1, ifIdle: true });
    expect(res.statusCode).toBe(409);
    expect(res.json().data).toEqual({ delivered: false }); // a known refusal, never an acceptance
    expect(mux).toHaveBeenCalledWith('wake\r', expect.objectContaining({ requireEmptyComposer: true }));
    expect(raw).not.toHaveBeenCalled();
    expect(session.shouldApplyInput('w2', 1)).toBe(true); // refused write leaves the seq retryable
  });
});

describe('terminal viewer delivery never establishes native worker death', () => {
  let harness: Awaited<ReturnType<typeof createEnvelopeHarness>>;
  beforeEach(async () => { harness = await createEnvelopeHarness(); });
  afterEach(async () => {
    sessionWaits.cancelAll('test-session-1');
    _resetPaneLivenessState();
    await harness.app.close();
  });
  const post = (extra: Record<string, unknown> = {}) => harness.app.inject({
    method: 'POST', url: '/api/sessions/test-session-1/input',
    headers: { 'x-reverie-parent-session': '00000004-0004-4000-8000-000000000004' },
    payload: { input: 'test\r', clientId: 'viewer-client', seq: 1, wait: true, waitTimeout: 1, ...extra },
  });
  const terminal = () => Object.assign(harness.ctx.sessions.get('test-session-1')!, {
    runtimeHealthScope: 'terminal', viewerInputHeld: false,
  });

  it('a real terminal Session reports a late idle-only refusal as busy before typing and lets its seq retry', async () => {
    let first = true;
    const record = {muxName: 'reverie-owned-idle', sessionId: 'test-session-1', pid: 42};
    const mux = {
      getSession: () => record,
      capturePaneText: () => '›\n  gpt-6.1-sol high · /owned/fixture\n? for shortcuts',
      sendInput: vi.fn(async () => true),
    };
    vi.stubEnv('REVERIE_WORKER_SOCKET', '/fixture/worker.sock');
    const session = new Session({ id: 'test-session-1', workingDir: process.env.HOME!, mode: 'codex', useMux: true,
      mux: mux as never, muxSession: record as never });
    vi.unstubAllEnvs();
    Object.assign(session, { _pid: 42 });
    harness.ctx.sessions.set(session.id, session as never);
    Object.assign(harness.ctx.mux, { isPaneDead: () => {
      if (first) {
        first = false;
        setPaneWorking(session, true, 'busy');
      }
      return false;
    } });
    try {
      const refused = await post({ ifIdle: true });
      expect(refused.statusCode).toBe(409);
      expect(refused.json().errorCode).toBe(ApiErrorCode.SESSION_BUSY);
      expect(refused.json().error).toMatch(/busy.*nothing was typed/i);
      expect(mux.sendInput).not.toHaveBeenCalled();
      expect(session.lastInputSeq('viewer-client')).toBe(0);
      setPaneWorking(session, false, 'idle');
      const retry = await post({ ifIdle: true });
      expect(retry.json().data.delivered).toBe(true);
      expect(mux.sendInput).toHaveBeenCalledOnce();
      expect(session.lastInputSeq('viewer-client')).toBe(1);
    } finally {
      Object.assign(session, { ptyProcess: null, _muxSession: null, _mux: null, _pid: null });
      await session.stop(false);
    }
  });

  it.each(['dead-pane', 'held-input', 'missing-client'])('refuses %s before any write and keeps the seq retryable', async (cause) => {
    const session = terminal();
    Object.assign(harness.ctx.mux, { isPaneDead: () => cause === 'dead-pane' });
    if (cause === 'held-input') session.viewerInputHeld = true;
    if (cause === 'missing-client') session.pid = null;
    const mux = vi.spyOn(session, 'writeViaMux'), raw = vi.spyOn(session, 'write');
    const res = await post();
    expect(res.statusCode).toBe(409);
    expect(res.json().errorCode).toBe(ApiErrorCode.SESSION_BUSY);
    expect(res.json().error).toMatch(/viewer unavailable.*nothing was typed/i);
    expect(res.json().error).not.toMatch(/worker.*(?:dead|running)|restart/i);
    expect(mux).not.toHaveBeenCalled();
    expect(raw).not.toHaveBeenCalled();
    expect(session.shouldApplyInput('viewer-client', 1)).toBe(true);
  });

  it('does not type during a stale-dead observation; after repair the same seq types only once', async () => {
    const session = terminal();
    let dead = true;
    Object.assign(harness.ctx.mux, { isPaneDead: () => dead });
    const mux = vi.spyOn(session, 'writeViaMux').mockImplementation(async () => { dead = false; return true; });
    expect((await post()).statusCode).toBe(409);
    expect(mux).not.toHaveBeenCalled();
    dead = false;
    _resetPaneLivenessState();
    expect((await post()).json().data.delivered).toBe(true);
    expect((await post()).json().data.duplicate).toBe(true);
    expect(mux).toHaveBeenCalledTimes(1);
  });

  const attached = (first: 'refused' | 'unconfirmed') => {
    const session = terminal();
    const raw = vi.fn().mockResolvedValueOnce(first === 'refused' ? false : first).mockResolvedValue(true);
    const mux = vi.fn().mockResolvedValueOnce({ outcome: first, paneRefused: false })
      .mockResolvedValue({ outcome: 'written', paneRefused: false });
    Object.assign(session, {
      rawInputHasNativeOutcome: true,
      writeWithOutcome: raw,
      beginPairedMuxInput: vi.fn().mockResolvedValue({ finish: vi.fn() }),
      writeViaMuxWithReceipt: mux,
    });
    return { session, raw, mux };
  };

  it.each([
    ['raw', false], ['raw', true], ['mux', false], ['mux', true],
  ] as const)('makes a definite native %s refusal retryable with wait=%s', async (path, wait) => {
    const { session, raw, mux } = attached('refused');
    const opts = { wait, ...(path === 'raw' ? { useMux: false } : {}) };
    const refused = await post(opts);
    expect(refused.statusCode).toBe(409);
    expect(refused.json()).toMatchObject({ success: false, data: { delivered: false } });
    expect(refused.json()).not.toHaveProperty('recoveryRequired');
    expect(session.terminalInputHeld).toBe(false);
    expect(session.lastInputSeq('viewer-client')).toBe(0);
    expect(harness.ctx.persistSessionStateNow).not.toHaveBeenCalled();
    expect((await post(opts)).json().success).toBe(true);
    expect((await post(opts)).json().success).toBe(true);
    expect(raw).toHaveBeenCalledTimes(path === 'raw' ? 2 : 0);
    expect(mux).toHaveBeenCalledTimes(path === 'mux' ? 2 : 0);
    expect(session.lastInputSeq('viewer-client')).toBe(1);
  });

  it.each(['raw', 'mux'])('keeps an uncertain native %s tag spent and lets the front decide when typing resumes', async path => {
    const { session, raw, mux } = attached('unconfirmed');
    const opts = { wait: false, ...(path === 'raw' ? { useMux: false } : {}) };
    expect((await post(opts)).json()).toMatchObject({ success: false, recoveryRequired: true });
    expect(session.terminalInputHeld).toBe(false);
    expect(session.lastInputSeq('viewer-client')).toBe(1);
    expect((await post(opts)).json().recoveryRequired).toBe(true);
    expect(harness.ctx.persistSessionStateNow).not.toHaveBeenCalled();
    expect((await post({ ...opts, seq: 2 })).json().success).toBe(true);
    expect(raw).toHaveBeenCalledTimes(path === 'raw' ? 2 : 0);
    expect(mux).toHaveBeenCalledTimes(path === 'mux' ? 2 : 0);
  });

  it.each(['raw', 'mux'])('reports an uncertain %s input once and keeps the original persistence failure', async path => {
    const session = terminal();
    const failure = new Error('write acknowledgement lost');
    const raw = vi.spyOn(session, 'write').mockImplementation(() => { throw failure; });
    const mux = vi.spyOn(session, 'writeViaMux').mockRejectedValue(failure);
    harness.ctx.persistSessionStateNow.mockImplementationOnce(() => { throw new Error('state save failed'); });
    const response = await post({ wait: false, ...(path === 'raw' ? { useMux: false } : {}) });
    expect(response.json()).toMatchObject({ success: false, recoveryRequired: true });
    expect(session.terminalInputHeld).toBe(true);
    expect(harness.ctx.persistSessionStateNow).toHaveBeenCalledExactlyOnceWith(session);
    expect(response.json().sessionPersistence).toBe('unconfirmed');
    const events = harness.ctx.broadcast.mock.calls.map(([name]) => name);
    expect(events.filter(event => event === 'session:updated')).toHaveLength(1);
    expect(events.filter(event => event === 'session:error')).toHaveLength(1);
    expect((await post({ wait: false })).json().recoveryRequired).toBe(true);
    expect(raw).toHaveBeenCalledTimes(path === 'raw' ? 1 : 0);
    expect(mux).toHaveBeenCalledTimes(path === 'mux' ? 1 : 0);
  });

  it('keeps a pre-check input off a replacement provider in the same session', async () => {
    const session = terminal();
    session.providerDispatchHeld = true;
    session.reconcileProviderHold.mockImplementationOnce(async () => {
      session.publishModeSelection(session.mode);
      session.providerPresence = 'screen';
      return { outcome: 'confirmed', source: 'screen', evidence: 'composer' };
    });
    const raw = vi.spyOn(session, 'write');
    const response = await post({ useMux: false, wait: false });
    expect(response.statusCode).toBe(409);
    expect(response.json().error).toMatch(/changed.*nothing was typed/i);
    expect(raw).not.toHaveBeenCalled();
    expect(session.lastInputSeq('viewer-client')).toBe(0);
    expect(session.terminalInputHeld).toBe(false);
    expect((await post({ useMux: false, wait: false })).json().success).toBe(true);
    expect(raw).toHaveBeenCalledOnce();
  });

  it('retains an uncertain attempted seq, never raw-falls-back or calls its duplicate applied', async () => {
    const session = terminal();
    Object.assign(harness.ctx.mux, { isPaneDead: () => false });
    const mux = vi.spyOn(session, 'writeViaMux').mockImplementation(async () => {
      session.writeBuffer.push('partial text without confirmed Enter');
      return false;
    });
    const raw = vi.spyOn(session, 'write');
    const first = await post();
    expect(first.json().success).toBe(false);
    expect(first.json().error).toMatch(/unconfirmed/i);
    expect(raw).not.toHaveBeenCalled();
    expect(session.shouldApplyInput('viewer-client', 1)).toBe(false);
    for (const wait of [true, false]) {
      const retry = await post({ wait });
      expect(retry.json().success).toBe(false);
      expect(retry.json().error).toMatch(/unconfirmed/i);
    }
    expect(mux).toHaveBeenCalledTimes(1);
    expect(session.writeBuffer).toEqual(['partial text without confirmed Enter']);
  });

  it('an in-flight duplicate cannot report applied before the original write settles', async () => {
    const session = terminal();
    Object.assign(harness.ctx.mux, { isPaneDead: () => false });
    let finish!: (ok: boolean) => void;
    let entered!: () => void;
    const started = new Promise<void>((resolve) => { entered = resolve; });
    const mux = vi.spyOn(session, 'writeViaMux').mockImplementation(() => {
      entered();
      return new Promise<boolean>((resolve) => { finish = resolve; });
    });
    const pending = post().then((res) => res);
    await started;
    const duplicate = await post();
    expect(duplicate.json().success).toBe(true);
    expect(duplicate.json().data).toEqual({pending: true});
    finish(true);
    expect((await pending).json().data.delivered).toBe(true);
    expect((await post()).json().data.duplicate).toBe(true);
    expect(mux).toHaveBeenCalledTimes(1);
  });

  it('a fire-and-forget mux failure never replays through the raw fallback', async () => {
    const session = terminal();
    const mux = vi.spyOn(session, 'writeViaMux').mockResolvedValue(false);
    const raw = vi.spyOn(session, 'write');
    await post({ wait: false, useMux: true });
    await new Promise<void>((resolve) => setImmediate(resolve));
    expect(raw).not.toHaveBeenCalled();
    expect((await post({ wait: false })).json().error).toMatch(/unconfirmed/i);
    expect(mux).toHaveBeenCalledTimes(1);
    expect(session.shouldApplyInput('viewer-client', 1)).toBe(false);
  });

  it('an awaited non-waiting failure reports uncertainty and keeps its seq spent', async () => {
    const session = terminal();
    vi.spyOn(session, 'writeViaMux').mockRejectedValue(new Error('transport closed after possible text'));
    const raw = vi.spyOn(session, 'write');
    const res = await post({ wait: false });
    expect(res.json().success).toBe(false);
    expect(res.json().error).toMatch(/unconfirmed/i);
    expect(session.shouldApplyInput('viewer-client', 1)).toBe(false);
    expect(raw).not.toHaveBeenCalled();
  });

  it.each(['terminal', 'provider'] as const)('a definite %s pane refusal releases input without a raw write', async (scope) => {
    const session = terminal();
    Object.assign(session, { runtimeHealthScope: scope });
    const mux = vi.spyOn(session, 'writeViaMux')
      .mockRejectedValueOnce(new TerminalPaneRefusedError())
      .mockResolvedValue(true);
    const raw = vi.spyOn(session, 'write');
    const refused = (await post({ wait: false })).json();
    expect(refused.success).toBe(false);
    expect(refused.data).toEqual({ delivered: false });
    expect(session.terminalInputHeld).toBe(false);
    expect(raw).not.toHaveBeenCalled();
    expect((await post({ wait: false })).json().success).toBe(true);
    expect(mux).toHaveBeenCalledTimes(2);
    expect(raw).not.toHaveBeenCalled();
  });

  it('later input uncertainty holds further requests without replaying older confirmed input', async () => {
    const session = terminal();
    const mux = vi.spyOn(session, 'writeViaMux').mockResolvedValueOnce(true).mockResolvedValue(false);
    expect((await post()).json().data.delivered).toBe(true);
    expect((await post({ seq: 2 })).json().error).toMatch(/unconfirmed/i);
    expect((await post()).json().recoveryRequired).toBe(true);
    expect((await post({ seq: 2 })).json().error).toMatch(/unconfirmed/i);
    expect(mux).toHaveBeenCalledTimes(2);
  });

  it('never upgrades a duplicate with missing or evicted receipt knowledge to applied', async () => {
    const session = terminal();
    session.shouldApplyInput('viewer-client', 1); // Another input path owns this seq; this route has no delivery proof.
    expect((await post({ wait: false })).json().error).toMatch(/unconfirmed/i);
    for (let seq = 2; seq <= 258; seq++) await post({ seq, wait: false, useMux: false });
    expect(session.writeBuffer).toHaveLength(257);
    expect((await post({ seq: 2, wait: false })).json().error).toMatch(/unconfirmed/i);
    expect((await post({ seq: 258, useMux: false })).json().data.duplicate).toBe(true);
    expect(session.writeBuffer).toHaveLength(257);
  });

  it.each(['terminal', 'provider'])('preserves a retained %s draft for a person sending a plain prompt', async scope => {
    const session = Object.assign(terminal(), { runtimeHealthScope: scope });
    const mux = vi.spyOn(session, 'writeViaMux').mockImplementation(async (_input, options) => {
      session.writeBuffer.push('unsent draft');
      (options as { onTypedUnsent?: () => void }).onTypedUnsent?.();
      return false;
    });
    const raw = vi.spyOn(session, 'write');
    const person = () => harness.app.inject({
      method: 'POST', url: '/api/sessions/test-session-1/input',
      payload: { input: 'unsent draft\r', clientId: 'person', seq: 1 },
    });
    for (const response of [await person(), await person()]) {
      expect(response.statusCode).toBe(409);
      expect(response.json().data).toEqual({ delivered: false, typedUnsent: true });
    }
    expect(session.writeBuffer).toEqual(['unsent draft']);
    expect(session.terminalInputHeld).toBe(false);
    expect(session.lastInputSeq('person')).toBe(1);
    expect(mux).toHaveBeenCalledOnce();
    expect(raw).not.toHaveBeenCalled();
    expect(harness.ctx.persistSessionStateNow).not.toHaveBeenCalled();
  });

  it('keeps typed-unsent text and its seq without a fallback Enter or duplicate replay', async () => {
    const session = terminal();
    const mux = vi.spyOn(session, 'writeViaMux').mockImplementation(async (_input, options) => {
      session.writeBuffer.push('unsent draft');
      (options as { onTypedUnsent?: () => void }).onTypedUnsent?.();
      return false;
    });
    const raw = vi.spyOn(session, 'write');
    const first = await post();
    expect(first.statusCode).toBe(409);
    expect(first.json().data).toMatchObject({ delivered: false, typedUnsent: true });
    expect(first.json().error).toMatch(/text remains unsent.*Enter was withheld/i);
    expect((await post()).json().error).toMatch(/text remains unsent.*Enter was withheld/i);
    expect(session.writeBuffer).toEqual(['unsent draft']);
    expect(mux).toHaveBeenCalledTimes(1);
    expect(raw).not.toHaveBeenCalled();
    expect(session.shouldApplyInput('viewer-client', 1)).toBe(false);
  });

  it('a direct provider-scope dead pane retains its existing explicit death result', async () => {
    const session = harness.ctx.sessions.get('test-session-1')!;
    Object.assign(session, { runtimeHealthScope: 'provider' });
    Object.assign(harness.ctx.mux, { isPaneDead: () => true });
    const res = await post();
    expect(res.json().success).toBe(true);
    expect(res.json().data).toMatchObject({ workerDead: true, delivered: false });
    expect(session.shouldApplyInput('viewer-client', 1)).toBe(true);
  });

  it('completion interrupted by a viewer exit does not describe the native provider as exited', async () => {
    const session = terminal();
    Object.assign(harness.ctx.mux, { isPaneDead: () => false });
    vi.spyOn(session, 'writeViaMux').mockImplementation(async () => {
      sessionWaits.notifySignal(session.id, 'exit');
      return true;
    });
    const res = await post();
    expect(res.json().success).toBe(false);
    expect(res.json().error).toMatch(/completion.*unconfirmed/i);
    expect(res.json().error).not.toMatch(/restart|worker.*dead/i);
    expect(session.shouldApplyInput('viewer-client', 1)).toBe(false);
  });

  it('the existing CLI consumes actual viewer refusal envelopes without its dead-worker/restart branch', async () => {
    const session = terminal();
    session.viewerInputHeld = true;
    const errors: string[] = [];
    const deps: AgentDeps = {
      ctx: { apiUrl: 'http://unused.invalid', selfId: '00000004-0004-4000-8000-000000000004' },
      io: { out: () => {}, err: (message) => errors.push(message) },
      request: async (_ctx, options) => {
        const response = await harness.app.inject({
          method: options.method, url: options.path.replace('/api/v1/', '/api/'),
          headers: { 'x-reverie-parent-session': '00000004-0004-4000-8000-000000000004' },
          ...(options.body ? { payload: options.body } : {}),
        });
        return { status: response.statusCode, json: response.json(), text: response.body };
      },
    };
    expect(await agentSend(deps, { id: session.id, text: 'fixture', enter: true, wait: true })).toBe(EXIT.error);
    expect(await agentSend(deps, { id: session.id, text: 'fixture', enter: true, wait: true, ifIdle: true })).toBe(EXIT.refused);
    expect(errors.join('\n')).toMatch(/viewer unavailable/i);
    expect(errors.join('\n')).not.toMatch(/no live worker|pane exited|restart/i);
    expect(session.writeBuffer).toEqual([]);
  });

  it.each([false, true])('the actual CLI preserves known Enter-withheld refusal (ifIdle=%s)', async (ifIdle) => {
    const session = terminal();
    let withheld = 0;
    const mux = vi.spyOn(session, 'writeViaMux').mockImplementation(async (_input, options) => {
      const callback = (options as { onTypedUnsent?: () => void }).onTypedUnsent;
      expect(callback).toBeTypeOf('function');
      session.writeBuffer.push('known unsent text');
      callback!();
      withheld++;
      return false;
    });
    const raw = vi.spyOn(session, 'write');
    const errors: string[] = [];
    const deps: AgentDeps = {
      ctx: { apiUrl: 'http://unused.invalid', selfId: '00000004-0004-4000-8000-000000000004' },
      io: { out: () => {}, err: (message) => errors.push(message) },
      request: async (_ctx, options) => {
        const response = await harness.app.inject({
          method: options.method, url: options.path.replace('/api/v1/', '/api/'),
          headers: { 'x-reverie-parent-session': '00000004-0004-4000-8000-000000000004' },
          ...(options.body ? { payload: options.body } : {}),
        });
        return { status: response.statusCode, json: response.json(), text: response.body };
      },
    };
    const options = { id: session.id, text: 'fixture', enter: true, wait: true as const, ifIdle, clientId: 'typed-cli', seq: 7 };
    expect(await agentSend(deps, options)).toBe(ifIdle ? EXIT.refused : EXIT.error);
    expect(errors.join('\n')).toMatch(/text remains unsent.*Enter was withheld/i);
    expect(errors.join('\n')).not.toMatch(/no live worker|pane exited|restart/i);
    expect(await agentSend(deps, options)).toBe(ifIdle ? EXIT.refused : EXIT.error);
    expect(mux).toHaveBeenCalledTimes(1);
    expect(withheld).toBe(1);
    expect(raw).not.toHaveBeenCalled();
    expect(session.writeBuffer).toEqual(['known unsent text']);
    expect(session.shouldApplyInput('typed-cli', 7)).toBe(false);
  });
});

describe('input receipt capacity and original object custody', () => {
  it('refuses new writes at unresolved capacity, without spending their seq or discarding older attempts', async () => {
    const {app, ctx} = await createEnvelopeHarness();
    const session = ctx.sessions.get('test-session-1')!;
    let settle!: (accepted: boolean) => void;
    const pending = new Promise<boolean>(resolve => {settle = resolve;});
    const send = vi.spyOn(session, 'writeViaMux').mockReturnValue(pending);
    const post = (clientId: string) => app.inject({method: 'POST', url: '/api/sessions/test-session-1/input',
      payload: {input: 'synthetic input', useMux: true, clientId, seq: 1}});
    try {
      for (let index = 0; index < 256; index++) expect((await post(`client-${index}`)).statusCode).toBe(200);
      const full = await post('capacity-refused'); expect(full.statusCode).toBe(409);
      expect(full.json().error).toContain('capacity'); expect(send).toHaveBeenCalledTimes(256);
      expect(session.shouldApplyInput('capacity-refused', 1)).toBe(true);
      const original = await post('client-0'); expect(original.json().data).toEqual({pending: true});
      expect(send).toHaveBeenCalledTimes(256);
    } finally {settle(true); await new Promise<void>(resolve => setImmediate(resolve)); await app.close();}
  });
  it('does not grant a same-SID replacement the pending or confirmed predecessor request', async () => {
    const {app, ctx} = await createEnvelopeHarness();
    const original = ctx.sessions.get('test-session-1')!;
    const {createMockSession} = await import('../mocks/mock-session.js');
    const successor = createMockSession(original.id);
    let settle!: (accepted: boolean) => void;
    const pending = new Promise<boolean>(resolve => {settle = resolve;});
    const send = vi.spyOn(original, 'writeViaMux').mockReturnValue(pending), next = vi.spyOn(successor, 'writeViaMux');
    const post = (clientId: string) => app.inject({method: 'POST', url: `/api/sessions/${original.id}/input`,
      payload: {input: 'synthetic input', useMux: true, clientId, seq: 1}});
    try {
      expect((await post('original-client')).statusCode).toBe(200);
      ctx.sessions.set(original.id, successor);
      const foreign = await post('fresh-client'); expect(foreign.statusCode).toBe(422);
      expect(foreign.json().error).toContain('unconfirmed'); expect(next).not.toHaveBeenCalled();
      settle(true); await new Promise<void>(resolve => setImmediate(resolve));
      const duplicate = await post('original-client'); expect(duplicate.statusCode).toBe(422);
      expect(duplicate.json().data).toBeUndefined(); expect(next).not.toHaveBeenCalled(); expect(send).toHaveBeenCalledTimes(1);
    } finally {settle(true); await app.close();}
  });
});
