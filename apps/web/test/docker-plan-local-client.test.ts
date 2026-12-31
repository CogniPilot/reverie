import { tmpdir } from 'node:os';
import { join } from 'node:path';
/** Real isolated tmux/native PTYs only. No Docker, worker, provider or personal data. */
import fs from 'node:fs';
import cp from 'node:child_process';
import { randomUUID } from 'node:crypto';
import { isDeepStrictEqual } from 'node:util';
import { setTimeout as delay } from 'node:timers/promises';
import * as pty from 'node-pty';
import { describe, it, expect, afterEach, vi } from 'vitest';
import { DockerPlanLocalClient, FrontDockerPlanLocalClient, type DockerLocalClient } from '../src/docker-plan-local-client.js';
import type { TerminalMultiplexer, MuxSession } from '../src/mux-interface.js';
import { FrontAttachment } from '../src/rust-front/terminal-attachments.js';
import { TerminalLane } from '../src/rust-front/terminals.js';
import { Session } from '../src/session.js';

describe('website client attached through the Rust front', () => {
  function attached() {
    const owner = new TerminalLane();
    vi.spyOn(owner, 'endAttachment').mockResolvedValue(undefined);
    const attachment = new FrontAttachment(42, 1, '/dev/pts/2', true, owner, () => {}, () => {});
    const confirm = vi.spyOn(attachment, 'confirmClient').mockImplementation(() => {});
    const row: MuxSession = {
      sessionId: '1234abcd', muxName: 'reverie-1234abcd', pid: 100,
      createdAt: 1, workingDir: '/tmp', mode: 'shell', attached: true,
    };
    const getSession = vi.fn(() => row);
    const detach = vi.fn(async () => true);
    const gone = vi.fn(async () => true);
    const mux = { getSession, detachViewerClient: detach, viewerClientGone: gone } as unknown as TerminalMultiplexer;
    const client = new FrontDockerPlanLocalClient(attachment, mux, row);
    const current = vi.fn();
    const identity = { pid: 42, tty: '/dev/pts/2' };
    return { attachment, confirm, row, getSession, detach, gone, mux, client, current, identity };
  }

  it('checks the same attachment on both sides of the owner pairing', () => {
    const f = attached();
    const pair = vi.fn();
    f.client.requireAttached(f.attachment, f.mux, f.row, f.current, pair);
    expect(pair).toHaveBeenCalledExactlyOnceWith(f.identity);
    expect(f.confirm).toHaveBeenCalledTimes(2);
    expect(f.confirm.mock.invocationCallOrder[0]).toBeLessThan(pair.mock.invocationCallOrder[0]);
    expect(f.confirm.mock.invocationCallOrder[1]).toBeGreaterThan(pair.mock.invocationCallOrder[0]);
    expect(() => f.client.requireAttached(null, f.mux, f.row, f.current, pair)).toThrow('unconfirmed');
    f.getSession.mockReturnValueOnce({ ...f.row });
    expect(() => f.client.requireAttached(f.attachment, f.mux, f.row, f.current, pair)).toThrow('unconfirmed');
    f.row.workingDir = '/changed';
    expect(() => f.client.requireAttached(f.attachment, f.mux, f.row, f.current, pair)).toThrow('unconfirmed');
    expect(pair).toHaveBeenCalledTimes(1);
  });

  it('waits for the front exit before verifying that the owner no longer lists the detached client', async () => {
    const f = attached();
    const pending = f.client.detach(f.attachment, f.mux, f.row, f.current);
    expect(f.confirm).toHaveBeenCalledOnce();
    expect(f.detach).toHaveBeenCalledExactlyOnceWith(f.row, f.identity);
    expect(f.gone).not.toHaveBeenCalled();
    await f.attachment.end();
    await pending;
    expect(f.gone).toHaveBeenCalledExactlyOnceWith(f.row, f.identity);
    await f.client.detach(null, f.mux, f.row, f.current);
    expect(f.detach).toHaveBeenCalledOnce();
    expect(f.gone).toHaveBeenCalledTimes(2);
  });

  it('reports a refused detach, an unconfirmed front exit and a client the owner still lists', async () => {
    const f = attached();
    await expect(f.client.detach(null, f.mux, f.row, f.current)).rejects.toThrow('unconfirmed');
    f.detach.mockResolvedValueOnce(false);
    await expect(f.client.detach(f.attachment, f.mux, f.row, f.current)).rejects.toThrow('unconfirmed');
    expect(f.gone).not.toHaveBeenCalled();
    vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout', 'performance'] });
    try {
      const pending = f.client.detach(f.attachment, f.mux, f.row, f.current);
      const refusal = expect(pending).rejects.toThrow('unconfirmed');
      await vi.advanceTimersByTimeAsync(2100);
      await refusal;
    } finally {
      vi.useRealTimers();
    }
    expect(f.gone).not.toHaveBeenCalled();
    await f.attachment.end();
    f.gone.mockResolvedValueOnce(false);
    await expect(f.client.detach(null, f.mux, f.row, f.current)).rejects.toThrow('unconfirmed');
  });
});

/** The census the terminal owner reads (`reverie_host::tmux_observation::viewer::CLIENT_FORMAT`). */
const CLIENT_FORMAT =
  '#{client_pid}|#{client_tty}|#{client_name}|#{session_name}|#{pid}|#{socket_path}|#{pane_pid}|#{session_windows}|#{window_panes}';
interface Listed {
  pid: number;
  tty: string;
  name: string;
  session: string;
  server: number;
  socket: string;
  pane: number;
  windows: number;
  panes: number;
}
const processId = (text: string | undefined) =>
  text && /^[1-9][0-9]*$/.test(text) && Number(text) >= 2 && Number(text) <= 2147483647 ? Number(text) : undefined;
const count = (text: string | undefined) => (text && /^[0-9]+$/.test(text) && Number(text) > 0 ? Number(text) : undefined);
/** Every client of one census, all of one server and socket, as `viewer.rs` `census` reads it. */
function census(text: string): Listed[] | undefined {
  const body = text.replace(/\n+$/, '');
  if (!body) return [];
  const clients: Listed[] = [];
  for (const line of body.split('\n')) {
    const [pid, tty, name, session, server, socket, pane, windows, panes, ...extra] = line.split('|');
    const listed = {
      pid: processId(pid),
      tty,
      name,
      session,
      server: processId(server),
      socket,
      pane: processId(pane),
      windows: count(windows),
      panes: count(panes),
    };
    if (extra.length || panes === undefined || !name || !session || Object.values(listed).includes(undefined))
      return undefined;
    clients.push(listed as Listed);
  }
  const [first] = clients;
  return clients.length <= 128 && clients.every((c) => c.server === first!.server && c.socket === first!.socket)
    ? clients
    : undefined;
}
/** The one client of `tty`, when it is the client `pid` and nothing else claims that process or terminal. */
function only(clients: Listed[], { pid, tty }: DockerLocalClient) {
  const matches = clients.filter((c) => c.pid === pid || c.tty === tty || c.name === tty);
  const [client] = matches;
  return matches.length === 1 && client!.pid === pid && client!.tty === tty && client!.name === tty ? client : undefined;
}
/**
 * The terminal owner's part of the website client (`reverie_application::office_terminals::viewer`), run with real
 * tmux on the fixture's private socket the way the owner runs it (`tmux -N -L SOCKET`, `LC_ALL=C`), so the console's
 * flow is exercised end to end against an actual server. The proof's pane and server are those of the fixture.
 */
function fakeOwner(
  socket: string,
  env: NodeJS.ProcessEnv,
  bound: { muxName: string; pane: number; server: number; serverBirth: string | undefined; socketPath: string },
  /** The proof's registration and placement (`viewer.rs` `Reads::scope`). */
  scope: () => boolean
) {
  const tmux = (args: string[]) =>
    cp.execFileSync('tmux', ['-N', '-L', socket, ...args], {
      encoding: 'utf8',
      timeout: 1000,
      maxBuffer: 65536,
      env: { ...env, LC_ALL: 'C' },
    });
  const read = (args: string[]) => {
    try {
      const text = tmux(args);
      return text.endsWith('\n') ? text.slice(0, -1) : undefined;
    } catch {
      return undefined;
    }
  };
  const clients = () => {
    try {
      return census(tmux(['list-clients', '-F', CLIENT_FORMAT]));
    } catch {
      return undefined;
    }
  };
  const server = () => {
    const [pid, path, ...extra] = (read(['display-message', '-p', '#{pid}|#{socket_path}']) ?? '').split('|');
    return processId(pid) && path?.startsWith('/') && !extra.length ? { pid: processId(pid)!, path } : undefined;
  };
  return {
    server: () => read(['display-message', '-p', '#{pid}|#{socket_path}']) ?? null,
    /** `Viewer::Client`: in two censuses, the client shows the proven pane alone on the proven server and socket. */
    client(client: DockerLocalClient) {
      for (let attempt = 0; attempt < 2; attempt++) {
        const listed = clients(),
          found = listed && only(listed, client);
        if (
          !scope() ||
          !found ||
          found.session !== bound.muxName ||
          found.windows !== 1 ||
          found.panes !== 1 ||
          found.pane !== bound.pane ||
          found.socket !== bound.socketPath ||
          found.server !== bound.server ||
          birth(found.server) !== bound.serverBirth
        )
          throw Error('Original Docker viewer pane is unconfirmed');
      }
    },
    /** `Viewer::Detach`: only the console's client of this terminal, listed on the server that answers now. */
    detach(row: MuxSession, client: DockerLocalClient, mux: () => TerminalMultiplexer) {
      if (mux().getSession(row.sessionId) !== row) return false;
      const now = server(),
        listed = clients(),
        found = listed && only(listed, client);
      if (!now || !found || found.session !== row.muxName || found.server !== now.pid || found.socket !== now.path)
        return false;
      if (!/^\/dev\/pts\/(?:0|[1-9][0-9]{0,9})$/.test(client.tty)) return false;
      try {
        tmux(['detach-client', '-t', client.tty]);
        return true;
      } catch {
        return false;
      }
    },
    /** `Viewer::Gone`: tmux was read and lists no client with this process or terminal. */
    gone(row: MuxSession, client: DockerLocalClient, mux: () => TerminalMultiplexer) {
      const listed = mux().getSession(row.sessionId) === row ? clients() : undefined;
      return !!listed && !listed.some((c) => c.pid === client.pid || c.tty === client.tty || c.name === client.tty);
    },
  };
}
const cleanup: Array<() => Promise<void>> = [];
afterEach(async () => {
  vi.restoreAllMocks();
  for (const close of cleanup.splice(0).reverse()) await close();
  vi.unstubAllEnvs();
});
async function until(check: () => boolean) {
  const end = performance.now() + 5000;
  while (!check()) {
    if (performance.now() >= end) throw Error('Owned native fixture did not settle');
    await delay(10);
  }
}
function birth(pid: number): string | undefined {
  let text: string;
  try {
    text = fs.readFileSync('/proc/' + pid + '/stat', 'utf8');
  } catch (error) {
    // The server can disappear before open (ENOENT) or during read (ESRCH).
    const code = (error as NodeJS.ErrnoException).code;
    if (code === 'ENOENT' || code === 'ESRCH') return;
    throw error;
  }
  const end = text.lastIndexOf(')');
  const start = text.slice(end + 2).trim().split(/\s+/)[19];
  if (!text.startsWith(pid + ' (') || end < 0 || !start || !/^\d+$/.test(start))
    throw Error('Unconfirmed process identity; fixture retained');
  return start;
}

interface FixtureServer {
  pid: number;
  birth: string;
}

function serverPresent(server: FixtureServer): boolean {
  const observed = birth(server.pid);
  if (observed === undefined) return false;
  if (observed !== server.birth) throw Error('Fixture server incarnation changed; retained');
  return true;
}

describe.runIf(process.platform === 'linux')('isolated tmux process observation', () => {
  it.each(['ENOENT', 'ESRCH'])('recognizes a process that vanished during the stat read (%s)', code => {
    vi.spyOn(fs, 'readFileSync').mockImplementationOnce(() => {
      throw Object.assign(Error('process exited'), { code });
    });
    expect(birth(process.pid)).toBeUndefined();
  });

  it.each(['EACCES', 'EIO'])('retains the fixture on an uncertain stat read (%s)', code => {
    const error = Object.assign(Error('unconfirmed process'), { code });
    vi.spyOn(fs, 'readFileSync').mockImplementationOnce(() => { throw error; });
    expect(() => birth(process.pid)).toThrow(error);
  });

  it('does not treat a truncated process record as a confirmed exit', () => {
    vi.spyOn(fs, 'readFileSync').mockReturnValueOnce('1234 (tmux) S 1');
    expect(() => birth(1234)).toThrow('process identity');
  });

  it('refuses to clean up a different server that reused the pid', () => {
    expect(() => serverPresent({ pid: process.pid, birth: 'different' })).toThrow('incarnation changed');
  });
});

async function fixture() {
  const root = fs.mkdtempSync(join(tmpdir(), 'rdc-'));
  fs.chmodSync(root, 0o700);
  vi.stubEnv('TMUX_TMPDIR', root);
  const socket = 'd' + randomUUID().replaceAll('-', '').slice(0, 8),
    name = 'reverie-' + randomUUID(),
    env = { ...process.env, TMUX: undefined, TMUX_TMPDIR: root, TERM: 'xterm-256color' };
  const tm = (args: string[]) =>
    cp.execFileSync('tmux', ['-f', '/dev/null', '-L', socket, ...args], { encoding: 'utf8', timeout: 2000, env });
  const clients: pty.IPty[] = [];
  const exited = new Set<pty.IPty>();
  let owned: FixtureServer | undefined;
  const rootIdentity = fs.statSync(root, { bigint: true });
  fs.writeFileSync(
    root + '/owner.json',
    JSON.stringify({
      socket,
      name,
      root,
      uid: process.getuid?.(),
      dev: String(rootIdentity.dev),
      ino: String(rootIdentity.ino),
    }),
    { mode: 0o600 }
  );
  console.info('[owned-client-fixture]', JSON.stringify({ root, socket, name }));
  cleanup.push(async () => {
    const server = owned;
    vi.restoreAllMocks();
    const now = fs.lstatSync(root, { bigint: true });
    if (
      now.dev !== rootIdentity.dev ||
      now.ino !== rootIdentity.ino ||
      now.uid !== rootIdentity.uid ||
      !now.isDirectory()
    )
      throw Error('Fixture root changed; retained');
    if (server === undefined) {
      const dir = root + '/tmux-' + process.getuid?.();
      if (fs.existsSync(dir) && fs.readdirSync(dir).some((name) => fs.lstatSync(dir + '/' + name).isSocket()))
        throw Error('Unknown fixture CREATE outcome; socket retained');
    }
    if (server && serverPresent(server)) tm(['kill-server']);
    await until(() => clients.every((c) => exited.has(c)));
    if (server) await until(() => !serverPresent(server));
    fs.rmSync(root, { recursive: true, force: true });
  });
  tm(['new-session', '-d', '-s', name, process.execPath, '-e', 'setTimeout(()=>process.exit(0),1200)']);
  const server = Number(tm(['display-message', '-p', '#{pid}']).trim()),
    serverBirth = birth(server);
  if (serverBirth === undefined) throw Error('Fixture server exited before capture');
  owned = { pid: server, birth: serverBirth };
  tm(['set-option', '-w', '-t', '=' + name + ':0', 'remain-on-exit', 'on']);
  const docker = {
    hostId: 'boxed-runtime',
    label: 'Synthetic',
    hostWorkspacePath: '/tmp',
    containerWorkdir: '/workspace',
    network: 'none' as const,
    mountCredentials: false,
    hooksEnabled: true,
    resumeOnStart: true,
    owned: false,
    containerName: 'a'.repeat(64),
    image: 'sha256:' + 'b'.repeat(64),
    engine: 'docker' as const,
    continuation: {
      employeeId: randomUUID(),
      operationId: randomUUID(),
      sessionGeneration: 1,
      clientManifestDigest: 'c'.repeat(64),
      apiUrl: 'http://synthetic.invalid:3000',
    },
  };
  const record: MuxSession = {
    sessionId: randomUUID(),
    muxName: name,
    pid: Number(tm(['display-message', '-p', '-t', '=' + name + ':', '#{pane_pid}']).trim()),
    createdAt: Date.now(),
    workingDir: '/tmp',
    mode: 'claude',
    attached: true,
    owner: undefined,
    docker,
  };
  let active: MuxSession | undefined = record;
  const socketPath = tm(['display-message', '-p', '#{socket_path}']).trim(),
    unattachedSocket = fs.lstatSync(socketPath, { bigint: true });
  const placement = (row: MuxSession) =>
    structuredClone({
      sessionId: row.sessionId,
      muxName: row.muxName,
      owner: row.owner,
      pid: row.pid,
      docker: row.docker,
      remote: row.remote,
      mode: row.mode,
      workingDir: row.workingDir,
      createdAt: row.createdAt,
    }),
    placed = placement(record);
  const owner = fakeOwner(
    socket,
    env,
    { muxName: name, pane: record.pid, server, serverBirth, socketPath },
    () => active === record && isDeepStrictEqual(placement(record), placed)
  );
  const mux = {
    muxSocket: socket,
    getAttachCommand: () => 'tmux',
    getAttachArgs: (n: string) => ['-L', socket, 'attach-session', '-t', n],
    getSession: () => active,
    viewerServer: vi.fn(() => owner.server()),
    detachViewerClient: vi.fn(async (row: MuxSession, client: DockerLocalClient) => owner.detach(row, client, () => mux)),
    viewerClientGone: vi.fn(async (row: MuxSession, client: DockerLocalClient) => owner.gone(row, client, () => mux)),
  } as unknown as TerminalMultiplexer;
  /** The pairing `DockerViewerPane.requireClient` asks the owner for. */
  const pair = (client: DockerLocalClient) => owner.client(client);
  function attach() {
    const client = pty.spawn('tmux', mux.getAttachArgs(name), {
      name: 'xterm-256color',
      cols: 80,
      rows: 24,
      cwd: root,
      env,
    });
    clients.push(client);
    client.onData(() => {});
    client.onExit(() => exited.add(client));
    return client;
  }
  const first = attach(),
    capture = DockerPlanLocalClient.capture(first, mux, record),
    second = attach();
  const census = () => tm(['list-clients', '-F', '#{client_pid}']).trim().split('\n').filter(Boolean).map(Number);
  await until(() => census().includes(first.pid) && census().includes(second.pid));
  await until(() => tm(['list-panes', '-t', '=' + name + ':0', '-F', '#{pane_dead}']).trim() === '1');
  const pane = tm(['list-panes', '-t', '=' + name + ':0', '-F', '#{pane_id}:#{pane_pid}:#{pane_dead}']).trim();
  return {
    root,
    socket,
    name,
    first,
    second,
    capture,
    pair,
    mux,
    record,
    census,
    server,
    serverBirth,
    socketPath,
    unattachedSocket,
    pane,
    tm,
    exited,
    replace: () => {
      active = { ...record };
    },
  };
}
describe.runIf(process.platform === 'linux')('actual exact website-owned tmux client detach', () => {
  it('observes exact live client membership and private server correlation without any client effect', async () => {
    const f = await fixture(),
      calls = vi.spyOn(cp, 'execFileSync');
    const scopes: DockerLocalClient[] = [];
    f.capture.requireAttached(
      f.first,
      f.mux,
      f.record,
      () => {},
      (scope) => {
        // The console names only its own client; the owner reads the census and pairs it with its proof.
        expect(Object.isFrozen(scope)).toBe(true);
        expect(scope).toEqual({ pid: f.first.pid, tty: Reflect.get(f.first, 'ptsName') });
        scopes.push(scope);
        f.pair(scope);
      }
    );
    expect(scopes).toHaveLength(1);
    expect(f.exited.size).toBe(0);
    expect(f.census().sort()).toEqual([f.first.pid, f.second.pid].sort());
    expect(calls.mock.calls.every(([, args]) => (args as string[]).includes('list-clients'))).toBe(true);
  });
  it('refuses a missing original client after a genuine server-side detach without detaching its sibling', async () => {
    const f = await fixture();
    f.tm(['detach-client', '-t', String(Reflect.get(f.first, 'ptsName'))]);
    await until(() => f.exited.has(f.first));
    expect(() =>
      f.capture.requireAttached(
        null,
        f.mux,
        f.record,
        () => {},
        () => {}
      )
    ).toThrow('unconfirmed');
    expect(f.census()).toEqual([f.second.pid]);
  });
  it('cannot promote foreign or readable client DATA and preserves a denied join without any effect', async () => {
    const f = await fixture(),
      calls = vi.spyOn(cp, 'execFileSync');
    expect(() =>
      f.capture.requireAttached(
        f.second,
        f.mux,
        f.record,
        () => {},
        () => {}
      )
    ).toThrow('unconfirmed');
    expect(() =>
      DockerPlanLocalClient.prototype.requireAttached.call(
        {} as never,
        f.first,
        f.mux,
        f.record,
        () => {},
        () => {}
      )
    ).toThrow();
    expect(() =>
      f.capture.requireAttached(
        f.first,
        f.mux,
        f.record,
        () => {},
        () => {
          throw Error('Different original server');
        }
      )
    ).toThrow('Different original server');
    expect(f.exited.size).toBe(0);
    expect(f.census().sort()).toEqual([f.first.pid, f.second.pid].sort());
    expect(calls.mock.calls.every(([, args]) => (args as string[]).includes('list-clients'))).toBe(true);
  });
  it.each(['live', 'already-exited'] as const)(
    'joins the last captured %s client across the real socket attachment signal',
    async (state) => {
      const f = await fixture(),
        attached = fs.lstatSync(f.socketPath, { bigint: true }),
        capture = DockerPlanLocalClient.capture(f.first, f.mux, f.record);
      expect(attached.ino).toBe(f.unattachedSocket.ino);
      expect(attached.dev).toBe(f.unattachedSocket.dev);
      expect(f.unattachedSocket.mode & 0o111n).toBe(0n);
      expect(attached.mode).toBe(f.unattachedSocket.mode | ((f.unattachedSocket.mode & 0o444n) >> 2n));
      f.tm(['detach-client', '-t', String(Reflect.get(f.second, 'ptsName'))]);
      await until(() => f.exited.has(f.second));
      if (state === 'already-exited') {
        f.tm(['detach-client', '-t', String(Reflect.get(f.first, 'ptsName'))]);
        await until(() => f.exited.has(f.first));
      }
      const calls = vi.spyOn(cp, 'execFileSync');
      try {
        await capture.detach(state === 'already-exited' ? null : f.first, f.mux, f.record, () => {});
      } finally {
        const final = fs.lstatSync(f.socketPath, { bigint: true });
        console.info(
          '[owned-socket-transition]',
          JSON.stringify({
            dev: String(final.dev),
            ino: String(final.ino),
            uid: String(final.uid),
            unattached: String(f.unattachedSocket.mode & 0o777n),
            attached: String(attached.mode & 0o777n),
            final: String(final.mode & 0o777n),
            sameServerBirth: birth(f.server) === f.serverBirth,
          })
        );
      }
      expect(f.exited.has(f.first)).toBe(true);
      expect(birth(f.first.pid)).toBeUndefined();
      expect(f.census()).toEqual([]);
      const final = fs.lstatSync(f.socketPath, { bigint: true });
      expect(final.ino).toBe(attached.ino);
      expect(final.dev).toBe(attached.dev);
      expect(final.uid).toBe(attached.uid);
      expect(final.mode).toBe(f.unattachedSocket.mode);
      expect(birth(f.server)).toBe(f.serverBirth);
      expect(calls.mock.calls.filter(([, args]) => (args as string[]).includes('detach-client'))).toHaveLength(
        state === 'live' ? 1 : 0
      );
    }
  );
  // The owner reads tmux in the C locale whatever the console's is (reverie-host `tmux_observation::run_command`).
  it.each(['C', 'C.UTF-8'])('detaches exactly the client of a terminal attached under locale %s', async (locale) => {
    vi.stubEnv('LC_ALL', locale);
    const f = await fixture();
    await f.capture.detach(f.first, f.mux, f.record, () => {});
    expect(f.exited.has(f.first)).toBe(true);
    expect(f.census()).toEqual([f.second.pid]);
    expect(f.exited.has(f.second)).toBe(false);
    expect(birth(f.server)).toBe(f.serverBirth);
  });
  it('detaches only the captured attach client after pane exit and joins its real exit plus absence', async () => {
    const f = await fixture(),
      calls = vi.spyOn(cp, 'execFileSync');
    let checks = 0;
    await f.capture.detach(f.first, f.mux, f.record, () => {
      checks++;
    });
    expect(checks).toBeGreaterThan(4);
    expect(f.exited.has(f.first)).toBe(true);
    expect(birth(f.first.pid)).toBeUndefined();
    expect(f.census()).toEqual([f.second.pid]);
    expect(f.tm(['list-panes', '-t', '=' + f.name + ':0', '-F', '#{pane_id}:#{pane_pid}:#{pane_dead}']).trim()).toBe(
      f.pane
    );
    expect(birth(f.server)).toBe(f.serverBirth);
    expect(f.exited.has(f.second)).toBe(false);
    // The console asks the owner once, naming only its own client; the owner's one detach selects that terminal.
    const client = { pid: f.first.pid, tty: Reflect.get(f.first, 'ptsName') };
    expect(vi.mocked(f.mux.detachViewerClient!).mock.calls).toEqual([[f.record, client]]);
    expect(vi.mocked(f.mux.viewerClientGone!).mock.calls).toEqual([[f.record, client]]);
    const mutations = calls.mock.calls.map(([, args]) => args as string[]).filter((a) => a.includes('detach-client'));
    expect(mutations).toEqual([['-N', '-L', f.socket, 'detach-client', '-t', client.tty]]);
    expect(
      calls.mock.calls.some(([, args]) =>
        (args as string[]).some((a) =>
          ['kill-pane', 'kill-session', 'kill-server', 'send-keys', 'respawn-pane', '-P', '-a', '-s', '-E'].includes(a)
        )
      )
    ).toBe(false);
  });
  it.each(['foreign-pty', 'different-mux', 'replacement-record', 'owner', 'docker', 'stale-map'] as const)(
    'refuses changed %s without detaching either client',
    async (kind) => {
      const f = await fixture();
      let child = f.first,
        mux = f.mux,
        record = f.record;
      if (kind === 'foreign-pty') child = f.second;
      if (kind === 'different-mux') mux = { ...f.mux } as TerminalMultiplexer;
      if (kind === 'replacement-record') record = { ...f.record };
      if (kind === 'owner') f.record.owner = 'foreign';
      if (kind === 'docker') f.record.docker = { ...f.record.docker!, containerName: 'd'.repeat(64) };
      if (kind === 'stale-map') f.replace();
      await expect(f.capture.detach(child, mux, record, () => {})).rejects.toThrow('unconfirmed');
      expect(f.census().sort()).toEqual([f.first.pid, f.second.pid].sort());
      expect(f.exited.size).toBe(0);
    }
  );
  it('refuses a reused PID birth reading while the actual original and foreign clients remain untouched', async () => {
    const f = await fixture(),
      original = fs.readFileSync;
    vi.spyOn(fs, 'readFileSync').mockImplementation(((p: fs.PathOrFileDescriptor, ...args: unknown[]) => {
      const value = Reflect.apply(original, fs, [p, ...args]);
      if (p === '/proc/' + f.first.pid + '/stat' && typeof value === 'string') {
        const at = value.lastIndexOf(')'),
          fields = value
            .slice(at + 2)
            .trim()
            .split(/\s+/);
        fields[19] = '1';
        return value.slice(0, at + 2) + fields.join(' ');
      }
      return value;
    }) as typeof fs.readFileSync);
    await expect(f.capture.detach(f.first, f.mux, f.record, () => {})).rejects.toThrow('unconfirmed');
    expect(f.census().sort()).toEqual([f.first.pid, f.second.pid].sort());
  });
  it('rechecks revoked current authority before the sole client effect', async () => {
    const f = await fixture();
    let n = 0;
    await expect(
      f.capture.detach(f.first, f.mux, f.record, () => {
        if (++n >= 3) throw Error('retirement revoked');
      })
    ).rejects.toThrow('retirement revoked');
    expect(f.mux.detachViewerClient).not.toHaveBeenCalled();
    expect(f.census().sort()).toEqual([f.first.pid, f.second.pid].sort());
  });
  it('retains unknown detach outcome without falling back to any signal or session kill', async () => {
    const f = await fixture(),
      original = cp.execFileSync;
    let attempted = 0;
    vi.spyOn(cp, 'execFileSync').mockImplementation(((file: string, args: readonly string[], options: unknown) => {
      if (args.includes('detach-client')) {
        attempted++;
        throw Error('unknown command outcome');
      }
      return Reflect.apply(original, cp, [file, args, options]);
    }) as typeof cp.execFileSync);
    await expect(f.capture.detach(f.first, f.mux, f.record, () => {})).rejects.toThrow('unconfirmed');
    expect(attempted).toBe(1);
    expect(f.census().sort()).toEqual([f.first.pid, f.second.pid].sort());
  });
});
describe('genuine native proof remains distinct from local-client custody', () => {
  it('refuses serialized source retirement DATA before any local detach effect', async () => {
    const s = new Session({ workingDir: '/tmp', mode: 'claude' });
    await expect(s.detachDockerPlanSourceClient({ oldSession: s.id })).rejects.toThrow('proof');
  });
});

describe.runIf(process.platform === 'linux')('client metadata and checked-close uncertainty', () => {
  it.each([
    'dev',
    'ino',
    'rdev',
    'uid',
    'gid',
    'type',
    'read',
    'write',
    'special',
    'partial-execute',
    'extra-execute',
  ] as const)('refuses changed socket %s without detaching either client', async (kind) => {
    const f = await fixture(),
      original = fs.lstatSync;
    vi.spyOn(fs, 'lstatSync').mockImplementation(((file: fs.PathLike, options: unknown) => {
      const actual = Reflect.apply(original, fs, [file, options]);
      if (file !== f.socketPath) return actual;
      const changed = Object.assign(Object.create(Object.getPrototypeOf(actual)), actual);
      if (kind === 'dev' || kind === 'ino' || kind === 'rdev' || kind === 'uid' || kind === 'gid') changed[kind] += 1n;
      else if (kind === 'type') changed.mode = (changed.mode & ~0o170000n) | 0o100000n;
      else {
        const bit = {
          read: 0o040n,
          write: 0o200n,
          special: 0o4000n,
          'partial-execute': 0o010n,
          'extra-execute': 0o001n,
        }[kind];
        changed.mode ^= bit;
      }
      return changed;
    }) as typeof fs.lstatSync);
    const calls = vi.spyOn(cp, 'execFileSync');
    await expect(f.capture.detach(f.first, f.mux, f.record, () => {})).rejects.toThrow('unconfirmed');
    expect(calls.mock.calls.some(([, args]) => (args as string[]).includes('detach-client'))).toBe(false);
    expect(f.census().sort()).toEqual([f.first.pid, f.second.pid].sort());
  });
  it('rejects a partial socket execute signal at capture instead of normalizing arbitrary permissions', async () => {
    const f = await fixture(),
      original = fs.lstatSync;
    vi.spyOn(fs, 'lstatSync').mockImplementation(((file: fs.PathLike, options: unknown) => {
      const actual = Reflect.apply(original, fs, [file, options]);
      if (file !== f.socketPath) return actual;
      return Object.assign(Object.create(Object.getPrototypeOf(actual)), actual, {
        mode: (actual.mode & ~0o111n) | 0o100n | 0o040n,
      });
    }) as typeof fs.lstatSync);
    const calls = vi.spyOn(cp, 'execFileSync');
    expect(() => DockerPlanLocalClient.capture(f.first, f.mux, f.record)).toThrow('unconfirmed');
    expect(calls.mock.calls.some(([, args]) => (args as string[]).includes('detach-client'))).toBe(false);
    expect(f.census().sort()).toEqual([f.first.pid, f.second.pid].sort());
  });
  it('keeps the captured TTY mode strict when the socket attachment signal is normalized', async () => {
    const f = await fixture(),
      original = fs.fstatSync;
    vi.spyOn(fs, 'fstatSync').mockImplementation(((fd: number, options: unknown) => {
      const actual = Reflect.apply(original, fs, [fd, options]);
      if (fs.readlinkSync('/proc/self/fd/' + fd) !== Reflect.get(f.first, 'ptsName')) return actual;
      return Object.assign(Object.create(Object.getPrototypeOf(actual)), actual, { mode: actual.mode ^ 0o100n });
    }) as typeof fs.fstatSync);
    const calls = vi.spyOn(cp, 'execFileSync');
    await expect(f.capture.detach(f.first, f.mux, f.record, () => {})).rejects.toThrow('unconfirmed');
    expect(calls.mock.calls.some(([, args]) => (args as string[]).includes('detach-client'))).toBe(false);
    expect(f.census().sort()).toEqual([f.first.pid, f.second.pid].sort());
  });
  // The owner answers the server as tmux printed it; the console parses that answer itself.
  it.each(['server-extra', 'server-tab'] as const)(
    'refuses malformed %s readback without detaching either client',
    async (kind) => {
      const f = await fixture(),
        original = cp.execFileSync;
      const calls = vi.spyOn(cp, 'execFileSync').mockImplementation(((
        file: string,
        args: readonly string[],
        options: unknown
      ) => {
        const out = Reflect.apply(original, cp, [file, args, options]);
        if (args.includes('display-message'))
          return kind === 'server-tab' ? String(out).replace('|', '\t') : String(out).replace('|', '||');
        return out;
      }) as typeof cp.execFileSync);
      expect(() => DockerPlanLocalClient.capture(f.first, f.mux, f.record)).toThrow('unconfirmed');
      expect(f.mux.viewerServer).toHaveBeenCalled();
      expect(calls.mock.calls.some(([, args]) => (args as string[]).includes('detach-client'))).toBe(false);
      expect(f.census().sort()).toEqual([f.first.pid, f.second.pid].sort());
    }
  );
  it('refuses an owner detach refusal without any detach command', async () => {
    const f = await fixture();
    vi.mocked(f.mux.detachViewerClient!).mockResolvedValueOnce(false);
    const calls = vi.spyOn(cp, 'execFileSync');
    await expect(f.capture.detach(f.first, f.mux, f.record, () => {})).rejects.toThrow('unconfirmed');
    expect(f.mux.viewerClientGone).not.toHaveBeenCalled();
    expect(calls.mock.calls.some(([, args]) => (args as string[]).includes('detach-client'))).toBe(false);
    expect(f.census().sort()).toEqual([f.first.pid, f.second.pid].sort());
  });
  it('refuses a client the owner still lists after it exited', async () => {
    const f = await fixture();
    vi.mocked(f.mux.viewerClientGone!).mockResolvedValueOnce(false);
    await expect(f.capture.detach(f.first, f.mux, f.record, () => {})).rejects.toThrow('unconfirmed');
    expect(f.exited.has(f.first)).toBe(true);
    expect(f.census()).toEqual([f.second.pid]);
  });
  // The census checks are the owner's (`viewer.rs`); here they run against actual tmux through the console's flow.
  it('refuses a client that shows another window or pane than the registered one', async () => {
    const f = await fixture();
    const attached = () => f.capture.requireAttached(f.first, f.mux, f.record, () => {}, f.pair);
    expect(attached).not.toThrow();
    // A second pane in the window: the client may be showing it, and keys may go to it.
    f.tm(['split-window', '-d', '-t', '=' + f.name + ':0', 'sleep', '30']);
    expect(attached).toThrow('unconfirmed');
    f.tm(['kill-pane', '-t', '=' + f.name + ':0.1']);
    expect(attached).not.toThrow();
    // A second window in the session.
    f.tm(['new-window', '-d', '-t', '=' + f.name + ':', 'sleep', '30']);
    expect(attached).toThrow('unconfirmed');
    f.tm(['kill-window', '-t', '=' + f.name + ':1']);
    // A registered pane that is not the one the client shows.
    const pid = f.record.pid;
    f.record.pid = pid + 1;
    expect(attached).toThrow('unconfirmed');
    f.record.pid = pid;
    expect(attached).not.toThrow();
    expect(f.exited.size).toBe(0);
  });
  it('retains a consuming-close error after actual client exit instead of granting later success', async () => {
    const f = await fixture(),
      original = fs.closeSync;
    let injected = false;
    vi.spyOn(fs, 'closeSync').mockImplementation((fd) => {
      let target = false;
      try {
        target = fs.readlinkSync('/proc/self/fd/' + fd) === Reflect.get(f.first, 'ptsName');
      } catch {
        /* another already-closed descriptor is not ours */
      }
      original(fd);
      if (!injected && target) {
        injected = true;
        throw Object.assign(Error('synthetic close failure'), { code: 'EIO' });
      }
    });
    await expect(f.capture.detach(f.first, f.mux, f.record, () => {})).rejects.toThrow('unconfirmed');
    expect(injected).toBe(true);
    expect(f.exited.has(f.first)).toBe(true);
    expect(birth(f.first.pid)).toBeUndefined();
    expect(f.census()).toEqual([f.second.pid]);
    await expect(f.capture.detach(null, f.mux, f.record, () => {})).rejects.toThrow('unconfirmed');
  });
});

describe.runIf(process.platform === 'linux')('no-autostart observations and self namespace', () => {
  it('refuses an absent server after currency without starting a replacement or reading personal config', async () => {
    const f = await fixture(),
      socketPath = f.tm(['display-message', '-p', '#{socket_path}']).trim(),
      original = cp.execFileSync,
      socketIdentity = fs.lstatSync(socketPath, { bigint: true });
    let closed = false;
    const calls = vi.spyOn(cp, 'execFileSync').mockImplementation(((
      file: string,
      args: readonly string[],
      options: unknown
    ) => {
      if (!closed && args.includes('display-message')) {
        closed = true;
        f.tm(['kill-server']);
      }
      return Reflect.apply(original, cp, [file, args, options]);
    }) as typeof cp.execFileSync);
    expect(() => DockerPlanLocalClient.capture(f.first, f.mux, f.record)).toThrow();
    expect(closed).toBe(true);
    // The console asked the owner, whose server read never starts a server (`tmux -N`, reverie-host `tmux_client`).
    expect(f.mux.viewerServer).toHaveReturnedWith(null);
    await until(() => f.exited.has(f.first) && f.exited.has(f.second));
    expect(birth(f.server)).toBeUndefined();
    // A dead tmux server can leave its old socket pathname. Its inode must not
    // be replaced by a newly started server, and a no-autostart probe must fail.
    if (fs.existsSync(socketPath)) {
      const remaining = fs.lstatSync(socketPath, { bigint: true });
      expect([remaining.dev, remaining.ino]).toEqual([socketIdentity.dev, socketIdentity.ino]);
    }
    const absent = cp.spawnSync('tmux', ['-N', '-f', '/dev/null', '-L', f.socket, 'display-message', '-p', '#{pid}'], {
      encoding: 'utf8',
      timeout: 1000,
      env: process.env,
    });
    expect(absent.status).not.toBe(0);
    expect(absent.stdout).toBe('');
    expect(
      calls.mock.calls.some(([, args]) =>
        (args as string[]).some((a) => ['new-session', 'start-server', 'detach-client'].includes(a))
      )
    ).toBe(false);
  });
  it('refuses a foreign proc self namespace before any tmux observation or detach', async () => {
    const f = await fixture(),
      original = fs.readFileSync,
      calls = vi.spyOn(cp, 'execFileSync');
    vi.spyOn(fs, 'readFileSync').mockImplementation(((p: fs.PathOrFileDescriptor, ...args: unknown[]) => {
      const out = Reflect.apply(original, fs, [p, ...args]);
      return p === '/proc/self/stat' && typeof out === 'string' ? out.replace(/^\d+/, String(process.pid + 1)) : out;
    }) as typeof fs.readFileSync);
    expect(() => DockerPlanLocalClient.capture(f.first, f.mux, f.record)).toThrow('unconfirmed');
    expect(calls).not.toHaveBeenCalled();
    expect(f.census().sort()).toEqual([f.first.pid, f.second.pid].sort());
  });
});
