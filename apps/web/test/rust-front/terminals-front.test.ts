/**
 * Process statistics end to end: the real WebServer behind a real front, with two sessions on a private tmux server.
 * The front's terminal owner samples, and the front answers the session list, reconciliation, the statistics toggles
 * and the end of a session from it for the signed-in owner. The console only joins the samples with its
 * registrations and relays them as `mux:statsUpdated`, and announces a session the owner ended. Losing the console's terminal lane leaves those routes answered by the front.
 */
import { afterAll, beforeAll, describe, expect, it, vi } from 'vitest';
import { execFileSync } from 'node:child_process';
import { mkdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { WebServer } from '../../src/web/server.js';
import { Session } from '../../src/session.js';
import { sessionWaits } from '../../src/web/session-wait-registry.js';
import type { FrontTerminalRecording } from '../../src/rust-front/terminal-recording.js';
import type { TerminalMultiplexer } from '../../src/mux-interface.js';
import { expectMouseModeForLayout } from '../helpers/front-tmux-effects.js';
import { TerminalLane, terminalReads, terminalState } from '../../src/rust-front/terminals.js';
import { ownerTransport, TmuxEffects } from '../../src/rust-front/tmux-effects.js';
import { startBehindFront, throughFront } from '../helpers/front.js';
import { dataPath } from '../../src/config/instance.js';
import { MAX_WAITERS_PER_SESSION } from '../../src/config/agent-wait.js';
import { getHookSecret, HOOK_SECRET_HEADER } from '../../src/config/hook-secret.js';
import { OwnerAuthService } from '../../src/owner-auth/service.js';
import { OwnerAuthStore } from '../../src/owner-auth/store.js';
import type { StateStore } from '../../src/state-store.js';

const SOCKET = `lane-stats-${process.pid}`;
const INTERVAL_MS = 2000;
const PASSWORD = 'violet-saturn-kettle-82-Z';

function hasTmux(): boolean {
  try {
    execFileSync('tmux', ['-V'], { stdio: 'ignore' });
    return true;
  } catch {
    return false;
  }
}

const tmux = (...args: string[]) =>
  execFileSync('tmux', ['-L', SOCKET, '-f', '/dev/null', ...args], { encoding: 'utf8' });

/** What the read lane's status reports of the published state: the sampler, without the registry. */
const brief = ({ generation, samplingMs }: ReturnType<typeof terminalState>) =>
  samplingMs === undefined ? { generation } : { generation, samplingMs };

interface Listed {
  sessionId: string;
  muxName: string;
  pid: number;
  stats?: { memoryMB: number; cpuPercent: number; childCount: number; updatedAt: number };
}

/** The payloads of one kind of event of one event stream, as they arrive. */
function statsEvents<T = Listed[]>(
  baseUrl: string,
  headers: Record<string, string>,
  name = 'mux:statsUpdated'
): { seen: T[]; next(): Promise<T>; close(): void } {
  const controller = new AbortController();
  const seen: T[] = [];
  const waiting: Array<(sessions: T) => void> = [];
  void (async () => {
    const response = await fetch(`${baseUrl}/api/events`, { signal: controller.signal, headers });
    const decoder = new TextDecoder();
    let text = '';
    for await (const chunk of response.body as unknown as AsyncIterable<Uint8Array>) {
      text += decoder.decode(chunk, { stream: true });
      for (let end = text.indexOf('\n\n'); end >= 0; end = text.indexOf('\n\n')) {
        const block = text.slice(0, end);
        text = text.slice(end + 2);
        if (!block.includes(`event: ${name}\n`)) continue;
        const sessions = JSON.parse(
          block
            .split('\n')
            .find((line) => line.startsWith('data: '))!
            .slice(6)
        ) as T;
        seen.push(sessions);
        waiting.shift()?.(sessions);
      }
    }
  })().catch(() => undefined);
  return { seen, next: () => new Promise((resolve) => waiting.push(resolve)), close: () => controller.abort() };
}

describe.skipIf(process.platform !== 'linux' || !hasTmux())('process statistics from the front', () => {
  let server: WebServer;
  let baseUrl: string;
  /** The signed-in owner's browser, as the front admits it. */
  let owner: Record<string, string>;
  const panes = { 'reverie-a1': 0, 'reverie-b2': 0 };

  beforeAll(async () => {
    process.env.REVERIE_TMUX_SOCKET = SOCKET;
    for (const name of Object.keys(panes) as Array<keyof typeof panes>) {
      panes[name] = Number(tmux('new-session', '-d', '-P', '-F', '#{pane_pid}', '-s', name, 'sleep 600').trim());
    }
    const service = new OwnerAuthService({
      store: new OwnerAuthStore(dataPath('owner-auth.json')),
      auditFile: dataPath('owner-auth-audit.jsonl'),
      setupEnabled: true,
    });
    await service.setup('fixture-owner', PASSWORD, PASSWORD, '127.0.0.1');
    // Built behind the front, as `reverie web` builds it: its manager keeps the registry with the Rust owner.
    await startBehindFront({
      start: async (front) => {
        server = new WebServer(0, false, true);
        await server.start(front);
      },
    });
    baseUrl = `http://localhost:${server.boundPort}`;
    const origin = { host: `localhost:${server.boundPort}`, origin: baseUrl };
    const login = await throughFront(server, {
      method: 'POST',
      url: '/api/owner/login',
      headers: origin,
      payload: { username: 'fixture-owner', password: PASSWORD },
    });
    expect(login.statusCode).toBe(200);
    const session = login.cookies.find((cookie) => cookie.name === 'reverie_owner')!;
    owner = { origin: baseUrl, cookie: `${session.name}=${session.value}` };
    const mux = (server as unknown as { mux: TerminalMultiplexer }).mux;
    for (const [muxName, pid] of Object.entries(panes)) {
      mux.registerSession({
        sessionId: muxName.slice(8),
        muxName,
        pid,
        createdAt: Date.now(),
        workingDir: '/tmp',
        mode: 'shell',
        attached: false,
      });
    }
  }, 120_000);

  afterAll(async () => {
    await server?.stop();
    try {
      tmux('kill-server');
    } catch {
      // The server is already gone.
    }
    delete process.env.REVERIE_TMUX_SOCKET;
  }, 60_000);

  const list = async (): Promise<Listed[]> => {
    const response = await fetch(`${baseUrl}/api/mux-sessions`, { headers: owner });
    expect(response.status).toBe(200);
    return ((await response.json()) as { data: { sessions: Listed[] } }).data.sessions;
  };
  const post = (path: string, headers = owner) => fetch(`${baseUrl}${path}`, { method: 'POST', headers });

  it('trims a fresh Claude recording through the owner and fences a canceled watch', async () => {
    const { mux } = server as unknown as { mux: TerminalMultiplexer };
    const session = new Session({ workingDir: '/tmp', mode: 'claude', mux, useMux: false });
    const startup = session as unknown as {
      _terminalBuffer: FrontTerminalRecording;
      _watchClaudeStartup(): void;
      _endClaudeStartup(): void;
    };
    const cleared = vi.fn();
    session.on('clearTerminal', cleared);
    try {
      startup._watchClaudeStartup();
      startup._endClaudeStartup();
      startup._terminalBuffer.append(' \x1b[H❯ canceled');
      expect(startup._terminalBuffer.value).toBe(' \x1b[H❯ canceled');
      startup._terminalBuffer.clear();
      startup._watchClaudeStartup();
      startup._terminalBuffer.append(' \x1b[H');
      expect(cleared).not.toHaveBeenCalled();
      startup._terminalBuffer.append('❯ ready');
      await vi.waitFor(() => expect(cleared).toHaveBeenCalledTimes(1));
      expect(startup._terminalBuffer.value).toBe('❯ ready');
    } finally {
      startup._endClaudeStartup();
      await session.stop(false);
    }
  });

  it.each(['re-registration', 'ownership round trip'])(
    'rejects the old wait after %s even with the original session and recording',
    async (change) => {
      const session = new Session({ workingDir: '/tmp', mode: 'shell', useMux: false });
      const { sessions } = server as unknown as { sessions: Map<string, Session> };
      const url = `${baseUrl}/api/sessions/${session.id}/wait?until=working&fresh=1&timeout=10000`;
      const waiting = () => fetch(url, { headers: owner });
      sessions.set(session.id, session);
      try {
        const stale = waiting();
        await vi.waitFor(() => expect(sessionWaits.signalWaiterCount(session.id)).toBe(1));
        if (change === 're-registration') {
          sessions.delete(session.id);
          sessions.set(session.id, session);
        } else {
          const original = session.owner;
          session.owner = 'temporary-owner';
          session.owner = original;
        }
        expect(sessionWaits.notifySignal(session.id, 'working')).toBe(1);
        const refused = await stale;
        expect(refused.status).toBe(409);
        expect(await refused.json()).toMatchObject({ success: false, errorCode: 'CONFLICT' });

        const fresh = waiting();
        await vi.waitFor(() => expect(sessionWaits.signalWaiterCount(session.id)).toBe(1));
        expect(sessionWaits.notifySignal(session.id, 'working')).toBe(1);
        const confirmed = await fresh;
        expect(confirmed.status).toBe(200);
        expect((await confirmed.json()).data.wait.signal).toBe('working');
      } finally {
        sessionWaits.endSession(session.id);
        sessions.delete(session.id);
      }
    },
  );

  it('admits the first direct signal wait in Rust and rejects a replacement session on renewal', async () => {
    const session = new Session({ workingDir: '/tmp', mode: 'shell', useMux: false });
    const { sessions } = server as unknown as { sessions: Map<string, Session> };
    const url = `${baseUrl}/api/sessions/${session.id}/wait`;
    sessions.set(session.id, session);
    try {
      const exited = await fetch(`${url}?until=exit`, { headers: owner });
      expect(exited.status).toBe(200);
      expect((await exited.json()).data.wait).toMatchObject({ signal: 'exit', immediate: true });
      expect(exited.headers.has('x-reverie-terminal-wait')).toBe(false);

      const waiting = () => fetch(`${url}?until=working&fresh=1&timeout=10000`, { headers: owner });
      const reserve = sessionWaits.reserveFrontWait.bind(sessionWaits);
      const signalDuringGrant = vi.spyOn(sessionWaits, 'reserveFrontWait').mockImplementationOnce((request) => {
        reserve(request);
        expect(sessionWaits.notifySignal(session.id, 'working')).toBe(1);
      });
      try {
        const observed = await waiting();
        expect(observed.status).toBe(200);
        expect((await observed.json()).data.wait).toMatchObject({ signal: 'working', immediate: false });
        expect(signalDuringGrant).toHaveBeenCalledOnce();
      } finally {
        signalDuringGrant.mockRestore();
      }

      const stale = waiting();
      await vi.waitFor(() => expect(sessionWaits.signalWaiterCount(session.id)).toBe(1));
      sessions.set(session.id, new Session({ id: session.id, workingDir: '/tmp', mode: 'shell', useMux: false }));
      expect(sessionWaits.notifySignal(session.id, 'working')).toBe(1);
      const refused = await stale;
      expect(refused.status).toBe(409);
      expect(await refused.json()).toMatchObject({ success: false, errorCode: 'CONFLICT' });
      expect(sessionWaits.signalWaiterCount(session.id)).toBe(0);
    } finally {
      sessionWaits.endSession(session.id);
      sessions.delete(session.id);
    }
  });

  it('matches HTTP waits against history and live output on the front', async () => {
    expect(sessionWaits.frontOwnsWaits).toBe(true);
    const session = new Session({ workingDir: '/tmp', mode: 'shell', useMux: false });
    const { sessions } = server as unknown as { sessions: Map<string, Session> };
    const buffer = (session as unknown as { _terminalBuffer: FrontTerminalRecording })._terminalBuffer;
    buffer.append('historic \u001b[32mmarker\u001b[0m');
    sessions.set(session.id, session);
    const route = `/api/sessions/${session.id}/wait-output`;
    try {
      const buffered = await throughFront(server, {
        method: 'GET', url: `${route}?from=buffer&match=historic%20marker`, headers: owner,
      });
      expect(buffered.statusCode).toBe(200);
      expect(buffered.json().data.wait).toMatchObject({ matched: true, immediate: true, snippet: 'historic marker' });

      const reserve = sessionWaits.reserveFrontWait.bind(sessionWaits);
      const outputDuringGrant = vi.spyOn(sessionWaits, 'reserveFrontWait').mockImplementationOnce((request) => {
        reserve(request);
        expect(sessionWaits.notifyOutput(session.id, 'new marker')).toBe(0);
        const half = 'x'.repeat(12 * 1024 - 3);
        buffer.appendOutput(`${half}new marker`);
      });
      try {
        const observed = await throughFront(server, {
          method: 'GET', url: `${route}?from=now&match=new%20marker&timeout=10000`, headers: owner,
        });
        expect(observed.statusCode).toBe(200);
        expect(observed.json().data.wait).toMatchObject({ matched: true, immediate: false });
        expect(outputDuringGrant).toHaveBeenCalledOnce();
      } finally {
        outputDuringGrant.mockRestore();
      }
      expect(sessionWaits.outputWaiterCount(session.id)).toBe(0);

      const waiting = () => fetch(`${baseUrl}${route}?from=now&match=current%20marker&timeout=10000`, { headers: owner });
      const stale = waiting();
      await vi.waitFor(() => expect(sessionWaits.outputWaiterCount(session.id)).toBe(1));
      const successor = new Session({ id: session.id, workingDir: '/tmp', mode: 'shell', useMux: false });
      sessions.set(session.id, successor);
      const current = waiting();
      await vi.waitFor(() => expect(sessionWaits.outputWaiterCount(session.id)).toBe(2));
      buffer.appendOutput('current marker');
      expect((await stale).status).toBe(409);
      expect(sessionWaits.outputWaiterCount(session.id)).toBe(1);
      (successor as unknown as { _terminalBuffer: FrontTerminalRecording })._terminalBuffer.appendOutput('current marker');
      const completed = await current;
      expect(completed.status).toBe(200);
      expect((await completed.json()).data.wait).toMatchObject({ matched: true, immediate: false });
    } finally {
      sessionWaits.endSession(session.id);
      sessions.delete(session.id);
    }
  });

  it('serves attached output and signal waits with native cancellation and hook fencing', async () => {
    const id = 'a77ac004';
    const muxName = `reverie-${id}`;
    const pid = Number(tmux('new-session', '-d', '-P', '-F', '#{pane_pid}', '-s', muxName,
      'stty -echo; printf "attached fixture ready\\n"; exec cat'));
    const { sessions, mux } = server as unknown as { sessions: Map<string, Session>; mux: TerminalMultiplexer };
    const session = new Session({ id, workingDir: '/tmp', mode: 'deepseek' });
    const row = { sessionId: id, muxName, pid, createdAt: Date.now(), workingDir: '/tmp', mode: 'deepseek' as const, attached: true };
    mux.registerSession(row);
    let attachment: Awaited<ReturnType<NonNullable<TerminalMultiplexer['attachClient']>>> | undefined;
    try {
      const recording = session.terminalWaitRecording();
      if (recording === undefined) throw new Error('Expected a front-owned recording');
      attachment = await mux.attachClient?.(mux.getSession(id)!, 80, 24, false, { policy: 'full', recording });
      if (!attachment) throw new Error('Expected a front-owned terminal');
      await vi.waitFor(() => attachment!.confirmClient());
      await vi.waitFor(() => expect(tmux('capture-pane', '-p', '-t', muxName)).toContain('attached fixture ready'));
      Object.assign(session, { ptyProcess: attachment, _pid: attachment.pid, _mux: mux, _muxSession: mux.getSession(id) });
      sessions.set(id, session);
      const url = `${baseUrl}/api/sessions/${id}/wait-output`;
      const waiting = (match: string, signal?: AbortSignal) =>
        fetch(`${url}?timeout=10000&match=${encodeURIComponent(match)}`, { headers: owner, signal });
      await expect(attachment.writeConfirmed('attached buffered marker\n')).resolves.toBe(true);
      const buffer = (session as unknown as { _terminalBuffer: FrontTerminalRecording })._terminalBuffer;
      await expect.poll(() => buffer.snapshot()).toContain('attached buffered marker');
      const history = await fetch(`${url}?match=attached%20buffered%20marker&from=buffer`, {
        headers: { ...owner, 'x-reverie-terminal-wait': 'renew' },
      });
      expect((await history.json()).data.wait).toMatchObject({ matched: true, immediate: true });
      expect(history.headers.has('x-reverie-terminal-wait')).toBe(false);

      const match = waiting('native HTTP match');
      await vi.waitFor(() => expect(sessionWaits.outputWaiterCount(id)).toBe(1));
      await expect(attachment.writeConfirmed('native HTTP match\n')).resolves.toBe(true);
      const observed = await match;
      expect(observed.status).toBe(200);
      expect((await observed.json()).data.wait).toMatchObject({ matched: true, immediate: false });

      const cancellation = new AbortController();
      const dropped = waiting('never printed', cancellation.signal).catch(error => error as Error);
      await vi.waitFor(() => expect(sessionWaits.outputWaiterCount(id)).toBe(1));
      cancellation.abort();
      expect(await dropped).toMatchObject({ name: 'AbortError' });
      await vi.waitFor(() => expect(sessionWaits.outputWaiterCount(id)).toBe(0));

      const signalUrl = `${baseUrl}/api/sessions/${id}/wait`;
      const idle = await fetch(`${signalUrl}?until=idle`, { headers: owner });
      expect((await idle.json()).data.wait).toMatchObject({ signal: 'idle', immediate: true });
      const hook = fetch(`${signalUrl}?until=stop&timeout=10000`, { headers: owner });
      const lifecycle = fetch(`${signalUrl}?until=working&fresh=1&timeout=10000`, { headers: owner });
      await vi.waitFor(() => expect(sessionWaits.signalWaiterCount(id)).toBe(2));
      (session as unknown as { _invalidateWorkspaceHooks(): void })._invalidateWorkspaceHooks();
      const fenced = await hook;
      expect(fenced.status).toBe(200);
      expect((await fenced.json()).data.wait).toMatchObject({
        until: ['stop'], signal: null, ended: true, aborted: false, timedOut: false,
      });
      expect(sessionWaits.signalWaiterCount(id)).toBe(1);
      expect(sessionWaits.notifySignal(id, 'working')).toBe(1);
      expect((await (await lifecycle).json()).data.wait).toMatchObject({
        until: ['working'], signal: 'working', immediate: false, ended: false,
      });

      const nextStop = fetch(`${signalUrl}?until=stop&timeout=10000`, { headers: owner });
      await vi.waitFor(() => expect(sessionWaits.signalWaiterCount(id)).toBe(1));
      // A session-level report cannot settle a wait registered to an attachment.
      expect(sessionWaits.notifySignal(id, 'stop')).toBe(0);
      const compatible = sessionWaits.waitForSignal(id, { until: ['stop'], timeoutMs: 10000 });
      const callback = await fetch(`${baseUrl}/api/hook-event`, {
        method: 'POST',
        headers: {
          'content-type': 'application/json', [HOOK_SECRET_HEADER]: getHookSecret(),
          'x-reverie-provider-callback': 'closed',
        },
        body: JSON.stringify({ event: 'stop', sessionId: id }),
      });
      expect(callback.status).toBe(200);
      expect(callback.headers.has('x-reverie-provider-callback')).toBe(false);
      expect(await callback.json()).toEqual({ success: true, data: {} });
      const wake = await fetch(`${baseUrl}/api/hook-event`, {
        method: 'POST',
        headers: { 'content-type': 'application/json', [HOOK_SECRET_HEADER]: getHookSecret() },
        body: JSON.stringify({ event: 'chat_wake', sessionId: id }),
      });
      expect(wake.status).toBe(200);
      expect(wake.headers.has('x-reverie-provider-callback')).toBe(false);
      expect(await wake.json()).toEqual({ success: true, data: 'closed' });
      expect((await (await nextStop).json()).data.wait).toMatchObject({
        until: ['stop'], signal: 'stop', immediate: false, ended: false,
      });
      await expect(compatible).resolves.toMatchObject({ signal: 'stop', immediate: false });

      const inputUrl = `${baseUrl}/api/sessions/${id}/input`;
      const input = { input: 'native send-and-wait marker\n', useMux: false, clientId: 'attached-fixture', seq: 1 };
      const sendAndWait = (body: object, signal?: AbortSignal) => fetch(inputUrl, {
        method: 'POST', signal,
        headers: { ...owner, 'content-type': 'application/json', 'x-reverie-input-protocol': '2' },
        body: JSON.stringify(body),
      });
      const sent = sendAndWait({ ...input, wait: 'stop', waitTimeout: 10000 });
      await expect.poll(() => buffer.snapshot()).toContain('native send-and-wait marker');
      expect(sessionWaits.signalWaiterCount(id)).toBe(1);
      expect(sessionWaits.notifySignal(id, 'stop')).toBe(0);
      expect((await fetch(`${baseUrl}/api/hook-event`, {
        method: 'POST',
        headers: { 'content-type': 'application/json', [HOOK_SECRET_HEADER]: getHookSecret() },
        body: JSON.stringify({ event: 'stop', sessionId: id }),
      })).status).toBe(200);
      const sentReply = await sent;
      expect(sentReply.status).toBe(200);
      expect(sentReply.headers.has('x-reverie-input-wait')).toBe(false);
      expect((await sentReply.json()).data).toMatchObject({
        delivered: true, duplicate: false, workerDead: false, wait: { signal: 'stop', immediate: false },
      });
      const duplicate = await sendAndWait({ ...input, wait: 'idle', waitTimeout: 10000 });
      expect((await duplicate.json()).data).toMatchObject({
        delivered: false, duplicate: true, workerDead: false, wait: { signal: 'idle', immediate: true },
      });
      expect((await buffer.snapshot()).match(/native send-and-wait marker/g)).toHaveLength(1);

      const another = { ...input, input: 'native abandoned wait\n', seq: 2, wait: 'stop', waitTimeout: 10000 };
      const slots = Array.from({ length: MAX_WAITERS_PER_SESSION },
        () => sessionWaits.waitForSignal(id, { until: ['working'], timeoutMs: 10000 }));
      try {
        expect((await sendAndWait(another)).status).toBe(409);
        expect(await buffer.snapshot()).not.toContain('native abandoned wait');
      } finally {
        sessionWaits.cancelAll(id);
        await Promise.all(slots);
      }

      const stopped = new AbortController();
      const ignored = sendAndWait(another, stopped.signal).catch(error => error as Error);
      await expect.poll(() => buffer.snapshot()).toContain('native abandoned wait');
      expect(sessionWaits.signalWaiterCount(id)).toBe(1);
      stopped.abort();
      expect(await ignored).toMatchObject({ name: 'AbortError' });
      await vi.waitFor(() => expect(sessionWaits.signalWaiterCount(id)).toBe(0));

      const revoked = waiting('after revocation');
      await vi.waitFor(() => expect(sessionWaits.outputWaiterCount(id)).toBe(1));
      sessions.delete(id);
      await expect(attachment.writeConfirmed('after revocation\n')).resolves.toBe(true);
      const denied = await revoked;
      expect(denied.status).toBe(404);
      expect(await denied.text()).not.toContain('after revocation');
    } finally {
      sessionWaits.endSession(id);
      sessions.delete(id);
      await attachment?.end();
      await mux.killSession(id);
    }
  }, 60_000);

  it('holds a composer newline behind the attached input receipt', async () => {
    const id = 'a77ac007';
    const muxName = `reverie-${id}`;
    const command = 'stty -icanon -echo -icrnl; printf "newline fixture ready\\n"; od -A n -t x1 -N 1; sleep 120';
    const pid = Number(tmux('new-session', '-d', '-P', '-F', '#{pane_pid}', '-s', muxName, command));
    const { sessions, mux } = server as unknown as { sessions: Map<string, Session>; mux: TerminalMultiplexer };
    const session = new Session({ id, workingDir: '/tmp', mode: 'shell' });
    const capture = () => tmux('capture-pane', '-p', '-t', muxName);
    const sendNewline = () => throughFront(server, {
      method: 'POST', url: `/api/sessions/${id}/send-key`,
      headers: { ...owner, host: new URL(baseUrl).host }, payload: { key: 'C-Enter' },
    });
    mux.registerSession({
      sessionId: id, muxName, pid, createdAt: Date.now(), workingDir: '/tmp', mode: 'shell', attached: true,
    });
    let attachment: Awaited<ReturnType<NonNullable<TerminalMultiplexer['attachClient']>>> | undefined;
    try {
      attachment = await mux.attachClient?.(mux.getSession(id)!, 80, 24, false, { policy: 'full' });
      if (!attachment) throw new Error('Expected a front-owned terminal');
      await vi.waitFor(() => attachment!.confirmClient());
      await expect.poll(capture).toContain('newline fixture ready');
      Object.assign(session, { ptyProcess: attachment, _pid: attachment.pid, _mux: mux, _muxSession: mux.getSession(id) });
      sessions.set(id, session);

      const pending = await attachment.beginMuxInput('e'.repeat(64), false);
      if (typeof pending === 'string') throw new Error(`Expected an input receipt, got ${pending}`);
      const held = await sendNewline();
      expect(held.json()).toMatchObject({
        success: false, error: 'A previous terminal input is still held. Nothing was typed.',
      });
      expect(capture()).not.toMatch(/^ +0a *$/m);
      expect(await pending.finish('refused')).toBe('refused');

      const admitted = await sendNewline();
      expect(admitted.statusCode).toBe(200);
      expect(admitted.json().success).not.toBe(false);
      await expect.poll(capture).toMatch(/^ +0a *$/m);
    } finally {
      sessions.delete(id);
      await attachment?.end();
      await mux.killSession(id);
    }
  });

  it('rechecks the live Copy selection before sending one receipted key', async () => {
    const id = 'decaf006';
    const muxName = `reverie-${id}`;
    const frame = "stty -echo; printf '%s\\n' 'This session belongs to another account.' " +
      "' ❯ 1. Exit Claude Code' '   2. Change login' '   3. Copy to new account and continue'; exec cat";
    const pid = Number(tmux('new-session', '-d', '-P', '-F', '#{pane_pid}', '-s', muxName, frame));
    const { mux } = server as unknown as { mux: TerminalMultiplexer };
    mux.registerSession({ sessionId: id, muxName, pid, createdAt: Date.now(), workingDir: '/tmp', mode: 'claude', attached: true });
    let attachment: Awaited<ReturnType<NonNullable<TerminalMultiplexer['attachClient']>>> | undefined;
    try {
      attachment = await mux.attachClient?.(mux.getSession(id)!, 80, 24, false, { policy: 'full' });
      if (!attachment) throw new Error('Expected a front-owned terminal');
      await vi.waitFor(() => attachment!.confirmClient());
      await vi.waitFor(() => expect(tmux('capture-pane', '-p', '-t', muxName)).toContain('❯ 1. Exit Claude Code'));
      const unsafe = await attachment.beginMuxInput('b'.repeat(64), true);
      if (typeof unsafe === 'string') throw new Error(`Expected an input receipt, got ${unsafe}`);
      expect(await unsafe.copyDecision('claude-cross-account-resume', 'copyto')).toBe('refused');
      expect(await unsafe.finish('refused')).toBe('refused');

      const arrow = await attachment.beginMuxInput('c'.repeat(64), false);
      if (typeof arrow === 'string') throw new Error(`Expected an input receipt, got ${arrow}`);
      expect(await arrow.copyDecision('claude-cross-account-resume', 'exitclaudecode')).toBe('applied');
      expect(await arrow.copyDecision('claude-cross-account-resume', 'exitclaudecode')).toBe('refused');
      expect(await arrow.finish('written')).toBe('written');
    } finally {
      await attachment?.end();
      await mux.killSession(id);
    }
  });

  it('releases an exact attached-input hold through the paired owner API', async () => {
    const session = new Session({ workingDir: '/tmp', mode: 'shell', useMux: false });
    const runtime = server as unknown as {
      sessions: Map<string, Session>;
      store: StateStore;
      _persistSessionStateNow(session: Session): void;
    };
    const root = dataPath('terminal-input-receipts');
    const path = join(root, `${session.id}.json`);
    const operationId = 'c'.repeat(32);
    const url = `/api/sessions/${session.id}/input-hold`;
    const release = (id: string, headers = owner) => throughFront(server, {
      method: 'POST', url, headers, payload: { operationId: id },
    });
    runtime.sessions.set(session.id, session);
    try {
      runtime._persistSessionStateNow(session);
      await runtime.store.saveNowAsync();
      mkdirSync(root, { recursive: true, mode: 0o700 });
      writeFileSync(path, JSON.stringify({
        version: 1, watermarks: {}, recent: [],
        pending: {
          id: operationId,
          receipt: {
            tag: { client_id: 'paired-fixture', seq: 7, fingerprint: 'a'.repeat(64) },
            subject: `attached-pty-v1:${'e'.repeat(32)}:${'f'.repeat(32)}`,
          },
        },
      }), { mode: 0o600 });
      expect((await throughFront(server, { method: 'GET', url })).statusCode).toBe(401);
      expect((await release(operationId, { ...owner, origin: 'https://elsewhere.invalid' })).statusCode).toBe(403);
      expect((await release('d'.repeat(32))).statusCode).toBe(409);
      const held = await throughFront(server, { method: 'GET', url, headers: owner });
      expect(held.json().data).toEqual({ state: 'held', operationId });
      for (let attempt = 0; attempt < 2; attempt++) {
        const released = await release(operationId);
        expect(released.statusCode).toBe(200);
        expect(released.json().data).toEqual({ state: 'released', operationId });
      }
      expect(JSON.parse(readFileSync(path, 'utf8'))).toMatchObject({
        pending: null, last_retired: operationId, watermarks: { 'paired-fixture': 7 },
      });
    } finally {
      runtime.sessions.delete(session.id);
      runtime.store.removeSession(session.id);
      rmSync(path, { force: true });
    }
  });

  it('lists each registered pane with the usage the front sampled', async () => {
    const sessions = await list();
    expect(sessions.map((session) => session.muxName).sort()).toEqual(['reverie-a1', 'reverie-b2']);
    for (const session of sessions) {
      expect(session.stats, session.muxName).toMatchObject({
        childCount: expect.any(Number),
        cpuPercent: expect.any(Number),
      });
      expect(session.stats!.memoryMB).toBeGreaterThan(0);
      expect(session.stats!.updatedAt).toBeGreaterThan(Date.now() - 60_000);
    }
  });

  it('relays the running sampler as mux:statsUpdated until it is stopped, and drops a killed pane', async () => {
    const events = statsEvents(baseUrl, owner);
    try {
      expect((await post('/api/mux-sessions/stats/start')).status).toBe(200);
      const first = await events.next();
      expect(first.map((session) => session.muxName).sort()).toEqual(['reverie-a1', 'reverie-b2']);
      for (const session of first) expect(session.stats!.memoryMB, session.muxName).toBeGreaterThan(0);

      tmux('kill-session', '-t', 'reverie-b2');
      let after = await events.next();
      for (let sample = 0; sample < 5 && after.find((session) => session.muxName === 'reverie-b2')?.stats; sample++) {
        after = await events.next();
      }
      const byName = Object.fromEntries(after.map((session) => [session.muxName, session]));
      expect(byName['reverie-b2']).toBeDefined();
      expect(byName['reverie-b2'].stats).toBeUndefined();
      expect(byName['reverie-a1'].stats!.memoryMB).toBeGreaterThan(0);

      expect((await post('/api/mux-sessions/stats/stop')).status).toBe(200);
      const stopped = events.seen.length;
      await new Promise((resolve) => setTimeout(resolve, 2 * INTERVAL_MS + 500));
      expect(events.seen.length).toBe(stopped);
    } finally {
      events.close();
    }
  }, 60_000);

  it('reads the owner\'s state in place and on the read lane, as the running sampler changes it', async () => {
    const before = terminalState();
    expect(terminalReads().status()).toEqual(brief(before));
    expect(before.samplingMs).toBeUndefined();
    expect((await post('/api/mux-sessions/stats/start')).status).toBe(200);
    // The route answered after the owner published: the state is already the new one.
    const started = terminalState();
    expect(terminalReads().status()).toEqual(brief(started));
    expect(started.samplingMs).toBe(INTERVAL_MS);
    expect(started.generation).toBeGreaterThan(before.generation);
    expect((await post('/api/mux-sessions/stats/stop')).status).toBe(200);
    const stopped = terminalState();
    expect(terminalReads().status()).toEqual(brief(stopped));
    expect(stopped.samplingMs).toBeUndefined();
    expect(stopped.generation).toBeGreaterThan(started.generation);
    // A burst, as a handler makes when it reads several fields in a row.
    for (let read = 0; read < 500; read++) {
      expect(terminalState().generation).toBe(stopped.generation);
      expect(terminalReads().status().generation).toBe(stopped.generation);
    }
  }, 60_000);

  it('finds each lane again after either side loses its place, and samples as before', async () => {
    const lane = (server as unknown as { terminals: TerminalLane }).terminals;
    const internals = lane as unknown as { socket: { write(bytes: Buffer): void }; read(chunk: Buffer): void };
    const events = statsEvents(baseUrl, owner);
    const sampled = async () => {
      const seen = events.seen.length;
      for (let waited = 0; events.seen.length < seen + 2; waited += 100) {
        expect(waited, 'samples resume').toBeLessThan(15_000);
        await new Promise((resolve) => setTimeout(resolve, 100));
      }
    };
    const answered = async (path: string) => {
      for (let attempt = 0; ; attempt++) {
        const response = await post(path);
        if (response.status === 200) return;
        expect(response.status, path).toBe(503);
        expect(attempt, `${path} recovers`).toBeLessThan(50);
        await new Promise((resolve) => setTimeout(resolve, 100));
      }
    };
    try {
      await answered('/api/mux-sessions/stats/start');
      await sampled();

      // The front loses its place in what the console sends: a length no frame has, then bytes of nothing.
      internals.socket.write(Buffer.from([0, 1, 0, 1, 1, 2, 3]));
      await answered('/api/mux-sessions/stats/start');
      await sampled();

      // The console loses its place in what the front sends. The owner's sampler runs on.
      internals.read(Buffer.alloc(4));
      await sampled();
      await answered('/api/mux-sessions/stats/start');
      expect(terminalState().samplingMs).toBe(INTERVAL_MS);

      // The read lane: the owner loses its place, and the read that meets its ask is asked again.
      const wire = terminalReads() as unknown as { write(bytes: Buffer): void };
      wire.write(Buffer.from([0, 1, 0, 1]));
      for (let read = 0; read < 3; read++) expect(terminalReads().status()).toEqual(brief(terminalState()));

      await answered('/api/mux-sessions/stats/stop');
      expect(terminalState().samplingMs).toBeUndefined();
    } finally {
      events.close();
    }
  }, 120_000);

  it('carries the manager\'s tmux effects out on the owner, a long text in parts', async () => {
    const lane = (server as unknown as { terminals: TerminalLane }).terminals;
    const effects = new TmuxEffects(ownerTransport(lane));
    // Read lane.
    expect(effects.available()).toBe(true);
    expect(effects.exists('reverie-a1')).toBe(true);
    expect(effects.exists('reverie-a')).toBe(false);
    expect(effects.paneDead('reverie-a1')).toBe(false);
    // More than one part, less than the largest command a tmux client sends (16 KiB).
    const value = 'ä'.repeat(4_500) + ';';
    expect(effects.setEnvironment('reverie-a1', 'REVERIE_LONG', value)).toBe(true);
    expect(tmux('show-environment', '-t', '=reverie-a1', 'REVERIE_LONG').trimEnd()).toBe('REVERIE_LONG=' + value);
    expect(effects.setEnvironment('reverie-a1', 'REVERIE_LONG', undefined)).toBe(true);
    // Command lane.
    expect(await effects.panePid('reverie-a1')).toBe(panes['reverie-a1']);
    expect(await effects.serverPid()).toBeGreaterThan(1);
    expect(await effects.liveness()).toContain(`0 ${panes['reverie-a1']} reverie-a1`);
    const mux = (server as unknown as { mux: TerminalMultiplexer }).mux;
    const original = mux.getSession('a1')!;
    const observe = mux.captureRegisteredPaneRead!(original)!;
    expect(await observe()).toEqual({ state: 'live', pid: panes['reverie-a1'] });
    expect(mux.captureRegisteredPaneRead!({ ...original })).toBeUndefined();
    const live = { state: 'live', pid: original.pid };
    expect(await mux.observeProviderPane!(original, true)).toEqual({ before: live, after: live, screen: expect.any(String) });
    expect(await mux.observeProviderPane!(original, false)).toEqual({ before: live, after: live, screen: null });
    expect(await mux.observeProviderPane!({ ...original }, true)).toBeUndefined();
    expect(await effects.captureAsync('reverie-a1', undefined, false)).not.toBeNull();
    await expectMouseModeForLayout(lane, tmux, '=reverie-a1:');
    expect(await effects.input('reverie-a1', panes['reverie-a1'] + 1, { kind: 'enter' })).toBe('refused');
  }, 60_000);

  it('admits the signed-in owner alone, as the console did', async () => {
    const anonymous = await fetch(`${baseUrl}/api/mux-sessions`);
    expect(anonymous.status).toBe(401);
    expect(await anonymous.json()).toMatchObject({ success: false, errorCode: 'UNAUTHORIZED' });
    for (const path of ['/api/mux-sessions/stats/start', '/api/mux-sessions/reconcile']) {
      expect((await post(path, {})).status, path).toBe(401);
      // A write from another site is refused, whoever's cookie it carries.
      const crossSite = await post(path, { ...owner, origin: 'https://elsewhere.example.org' });
      expect(crossSite.status, path).toBe(403);
    }
    expect(terminalState().samplingMs).toBeUndefined();
  }, 60_000);

  it('reconciles on the owner, and finds a session tmux lost', async () => {
    const reconciled = await post('/api/mux-sessions/reconcile');
    expect(reconciled.status).toBe(200);
    // reverie-b2 was killed above: the owner drops it, and the console's registry follows.
    expect(await reconciled.json()).toEqual({ success: true, data: { alive: ['a1'], dead: ['b2'], discovered: [] } });
    expect((await list()).map((session) => session.muxName)).toEqual(['reverie-a1']);
    const mux = (server as unknown as { mux: TerminalMultiplexer }).mux;
    expect(mux.getSessions().map((session) => session.muxName)).toEqual(['reverie-a1']);
  }, 60_000);

  it('ends a session\'s process tree on the owner for the signed-in owner, and the console announces it', async () => {
    const name = 'reverie-c3';
    const pane = Number(
      tmux('new-session', '-d', '-P', '-F', '#{pane_pid}', '-s', name, 'bash', '-c', 'sleep 600 & sleep 600 & wait').trim()
    );
    const mux = (server as unknown as { mux: TerminalMultiplexer }).mux;
    const before = (await list()).map((session) => session.muxName);
    let children: number[] = [];
    await expect.poll(() => {
      children = readFileSync(`/proc/${pane}/task/${pane}/children`, 'utf8')
        .trim().split(/\s+/).map(Number).filter((pid) => pid > 0);
      return children.length;
    }, { interval: 50, timeout: 10_000, message: 'the pane starts both children' }).toBe(2);
    mux.registerSession({ sessionId: 'c3', muxName: name, pid: pane, createdAt: Date.now(), workingDir: '/tmp', mode: 'shell', attached: false });
    const alive = (pid: number) => {
      try {
        process.kill(pid, 0);
        return !/\) [ZX] /.test(readFileSync(`/proc/${pid}/stat`, 'utf8'));
      } catch {
        return false;
      }
    };
    const del = (id: string, headers = owner) => fetch(`${baseUrl}/api/mux-sessions/${id}`, { method: 'DELETE', headers });
    expect((await del('c3', {})).status).toBe(401);
    expect((await del('c3', { ...owner, origin: 'https://elsewhere.example.org' })).status).toBe(403);
    expect(alive(pane)).toBe(true);

    const killed = statsEvents<{ sessionId: string }>(baseUrl, owner, 'mux:killed');
    try {
      await new Promise((resolve) => setTimeout(resolve, 200));
      const ended = await del('c3');
      expect(ended.status).toBe(200);
      expect(await ended.json()).toEqual({ killed: true });
      expect([pane, ...children].filter(alive)).toEqual([]);
      expect(() => tmux('has-session', '-t', `=${name}`)).toThrow();
      expect((await list()).map((session) => session.muxName)).toEqual(before);
      // The console learns of the end from the owner, perhaps before the reply, and announces a kill, not a death.
      if (killed.seen.length === 0) await killed.next();
      expect(killed.seen).toEqual([{ sessionId: 'c3' }]);
      expect(mux.getSessions().map((session) => session.muxName).sort()).toEqual([...before].sort());
    } finally {
      killed.close();
    }
    // A session nobody registered, and an id no session can have, end nothing.
    for (const id of ['c3', 'reconcile', '%00']) expect(await (await del(id)).json(), id).toEqual({ killed: false });
    expect((await list()).map((session) => session.muxName)).toEqual(before);
  }, 60_000);

  it('keeps answering the terminal routes from the front once the console\'s lane is finished', async () => {
    const lane = (server as unknown as { terminals: TerminalLane }).terminals;
    const socket = (lane as unknown as { socket: { destroy(): void } }).socket;
    const lost = new Promise<void>((resolve) => lane.onLost(resolve));
    socket.destroy();
    await lost;

    for (const path of ['/api/mux-sessions/stats/start', '/api/mux-sessions/stats/stop']) {
      const answered = await post(path);
      expect(answered.status, path).toBe(200);
      expect(await answered.json()).toEqual({ success: true, data: {} });
    }
    const sessions = await list();
    expect(sessions.map((session) => session.muxName)).toEqual(['reverie-a1']);
    expect(sessions[0].stats!.memoryMB).toBeGreaterThan(0);
    expect((await fetch(`${baseUrl}/api/status`, { headers: owner })).status).toBe(200);
    expect((await post('/api/mux-sessions/reconcile')).status).toBe(200);
  }, 60_000);
});
