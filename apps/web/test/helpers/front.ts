/**
 * The native front for tests. Every test and fixture that serves real connections goes through here.
 *
 * Reverie never listens on its own: `reverie-front` owns the sockets, answers the routes Rust has taken over and
 * hands the rest to the server. A test that spawns a real `reverie web` gives it `frontBinary()` as
 * REVERIE_NATIVE_FRONT_BIN. A test that keeps the server in its own process, so it can reach into it, calls
 * `startBehindFront(server)` where it used to call `server.start()`: that starts a real front on the test's data
 * directory and joins its five private sockets to this process, so the server here is served as the front's own
 * child is.
 *
 * The front's own child is `front-relay-child.mjs`, which only passes bytes. Its stream channel (fd 3), account
 * lane (fd 5) and asynchronous terminal lane (fd 6) arrive here as ordinary sockets. The session lane (fd 4) and the
 * synchronous terminal lane (fd 7) are called synchronously by the server, so a worker thread
 * (`front-session-lane.mjs`) owns the socket of each and this thread waits on shared memory, with the same two-second
 * reply deadline the front puts on the real descriptors. The terminal owner's published state (fd 8) is a file: this
 * process opens the relay child's descriptor and reads it in place, as the server reads its own.
 *
 * One server per process is behind a front at a time, as in production: the lanes are process-wide, and the front
 * holds the data directory's input lock.
 */
import { execFileSync, spawn, type ChildProcess } from 'node:child_process';
import { closeSync, mkdtempSync, openSync, readSync, rmSync } from 'node:fs';
import { request } from 'node:http';
import { createServer, type Server, type Socket } from 'node:net';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { Worker } from 'node:worker_threads';
import type { FrontChannel } from '../../src/rust-front/front.js';
import type { SessionWire } from '../../src/rust-front/owner-sessions.js';

/** The front's deadline on a session reply (FrontChild::spawn sets it on the real descriptor). */
const SESSION_REPLY_MS = 2000;
/** The largest session reply is 64 KiB; replies larger than this are handed over in parts. */
const SESSION_BUFFER_BYTES = 128 * 1024;
/** How long the front may take to start its child and connect the lanes, on a loaded machine. */
const ATTACH_MS = 60_000;
/** How long a front may take to exit after its server stopped, before it is killed. */
const EXIT_MS = 15_000;
/** Survives `vi.resetModules()` and a fixture that clears the environment (it keeps NIX_ names). */
const BINARY_ENV = 'NIX_REVERIE_TEST_FRONT';

const relayChild = fileURLToPath(new URL('./front-relay-child.mjs', import.meta.url));
const sessionLane = new URL('./front-session-lane.mjs', import.meta.url);

/**
 * The `reverie-front` binary: the one the Nix check provides (NIX_REVERIE_TEST_FRONT), else the source checkout's own
 * Cargo build, built now with `cargo build -p reverie-front` if there is none yet.
 */
export async function frontBinary(): Promise<string> {
  const provided = process.env[BINARY_ENV];
  if (provided) return provided;
  const { frontBinary: located, frontWorkspace } = await import('../../src/rust-front/launch.js');
  let binary: string;
  try {
    binary = located(process.env);
  } catch (missing) {
    const workspace = frontWorkspace();
    if (!workspace) throw missing;
    try {
      execFileSync('cargo', ['build', '--locked', '-p', 'reverie-front'], { cwd: workspace, stdio: 'inherit' });
    } catch (failed) {
      throw new AggregateError([missing, failed], 'No reverie-front is built, and building it with cargo failed');
    }
    binary = located(process.env);
  }
  process.env[BINARY_ENV] = binary;
  return binary;
}

interface Attachment {
  channel: FrontChannel;
  /** Resolves once the front process has exited. */
  exited: Promise<void>;
  /** Kill the front, for one that has not gone by itself after its server stopped. */
  kill(): void;
  /** True from the moment the stream channel has closed. */
  detached: boolean;
  /** True once the server has finished its side of the channel: it stopped, and the front is on its way out. */
  stopping(): boolean;
  /** Set when the server never came up, so nothing will stop it: the next start may discard it. */
  failed: boolean;
  discard(): void;
}

let current: Attachment | undefined;
const fronts = new Set<ChildProcess>();
process.on('exit', () => {
  for (const front of fronts) front.kill('SIGKILL');
});

function listen(path: string): Promise<{ server: Server; connection: Promise<Socket> }> {
  return new Promise((resolve, reject) => {
    let accepted!: (socket: Socket) => void;
    const connection = new Promise<Socket>((done) => (accepted = done));
    const server = createServer({ allowHalfOpen: true }, (socket) => {
      server.close();
      accepted(socket);
    });
    server.once('error', reject);
    server.listen(path, () => resolve({ server, connection }));
  });
}

/** The session lane as the server's synchronous wire, backed by the worker thread that owns its socket. */
export async function sessionWire(path: string): Promise<{ connection: Promise<SessionWire>; close(): Promise<void> }> {
  const shared = new SharedArrayBuffer(Int32Array.BYTES_PER_ELEMENT + SESSION_BUFFER_BYTES);
  const state = new Int32Array(shared, 0, 1);
  const bytes = new Uint8Array(shared, Int32Array.BYTES_PER_ELEMENT);
  const worker = new Worker(sessionLane, { workerData: { shared, path } });
  worker.unref();
  const waitFor = (event: 'listening' | 'connected') => new Promise<void>((resolve, reject) => {
    worker.once('error', reject);
    worker.once('message', (message) => {
      if (message === event) resolve();
      else reject(new Error(`Expected session worker event: ${event}`));
    });
  });
  await waitFor('listening');
  let rest: Buffer = Buffer.alloc(0);
  const wire: SessionWire = {
    write(buffer, offset, length) {
      worker.postMessage(Uint8Array.from(buffer.subarray(offset, offset + length)));
      return length;
    },
    read(buffer, offset, length) {
      if (rest.length === 0) {
        Atomics.wait(state, 0, 0, SESSION_REPLY_MS);
        const ready = Atomics.load(state, 0);
        if (ready < 0) return 0;
        if (ready === 0) throw Object.assign(new Error('The front did not reply on the session lane'), { code: 'EAGAIN' });
        rest = Buffer.from(bytes.subarray(0, ready));
        Atomics.store(state, 0, 0);
        worker.postMessage('taken');
      }
      const size = Math.min(length, rest.length);
      rest.copy(buffer, offset, 0, size);
      rest = rest.subarray(size);
      return size;
    },
    close() {
      worker.postMessage('close');
    },
  };
  // Listening is enough to spawn the relay. Its other sockets can connect
  // before this worker accepts its peer, so keep the wire private until then.
  const connection = waitFor('connected').then(() => wire);
  return { connection, close: async () => void (await worker.terminate()) };
}

function exitOf(front: ChildProcess): Promise<void> {
  return new Promise((resolve) => {
    front.once('exit', () => {
      fronts.delete(front);
      resolve();
    });
  });
}

/** Wait for the last server's front to go, or refuse while that server is still being served. */
async function settlePrevious(): Promise<void> {
  const previous = current;
  if (!previous) return;
  if (!previous.detached && !previous.stopping()) {
    if (!previous.failed) {
      throw new Error(
        'Another server in this process is still behind its front. Stop it first: one process serves one office, ' +
          'and the front holds the data directory until its server has stopped'
      );
    }
    previous.discard();
  }
  const overdue = setTimeout(() => previous.kill(), EXIT_MS);
  await previous.exited.finally(() => clearTimeout(overdue));
}

/**
 * Start a real front on this process's data directory and join it to this process. The environment and the two
 * owner lanes and the terminal lane are set as the front sets them for its own child, and put back when the stream
 * channel closes.
 */
async function attachFront(): Promise<Attachment> {
  await settlePrevious();
  const binary = await frontBinary();
  // Imported here, not at the top: a test may have reset the module registry, and the server it then built must be
  // given a channel and lanes from the same module instances it uses itself.
  const [{ FrontChannel: Channel }, sessions, mutations, terminals, launch] = await Promise.all([
    import('../../src/rust-front/front.js'),
    import('../../src/rust-front/owner-sessions.js'),
    import('../../src/rust-front/owner-mutations.js'),
    import('../../src/rust-front/terminals.js'),
    import('../../src/rust-front/launch.js'),
  ]);
  const dataDir = launch.frontDataDir(process.env);
  const directory = mkdtempSync(join(tmpdir(), 'rvf-'));
  const accountLane = process.platform === 'linux';
  const [stream, account, terminal, lane, reads] = await Promise.all([
    listen(join(directory, 'stream')),
    accountLane ? listen(join(directory, 'mutations')) : undefined,
    accountLane ? listen(join(directory, 'terminals')) : undefined,
    sessionWire(join(directory, 'sessions')),
    accountLane ? sessionWire(join(directory, 'terminal-reads')) : undefined,
  ]);
  const environment = { ...process.env };
  // Node reads these as its own parent channel; the relay child's fd 3 is the front's.
  delete environment.NODE_CHANNEL_FD;
  delete environment.NODE_CHANNEL_SERIALIZATION_MODE;
  const front = spawn(
    binary,
    ['--node', process.execPath, '--entrypoint', relayChild, ...launch.frontArguments(dataDir), '--', directory],
    { stdio: ['ignore', 'pipe', 'pipe'], env: environment }
  );
  fronts.add(front);
  // Through the console, so the test runner shows what the front said beside the test that was running.
  front.stdout.on('data', (chunk: Buffer) => console.log(`reverie-front: ${chunk.toString().trimEnd()}`));
  front.stderr.on('data', (chunk: Buffer) => console.error(`reverie-front: ${chunk.toString().trimEnd()}`));
  front.once('exit', (code, signal) => {
    if (code !== 0) console.error(`reverie-front exited ${code ?? signal}`);
  });
  const exited = exitOf(front);
  const closeLanes = async () => {
    stream.server.close();
    account?.server.close();
    terminal?.server.close();
    await lane.close();
    await reads?.close();
    rmSync(directory, { recursive: true, force: true });
  };
  let streamSocket: Socket, accountSocket: Socket | undefined, terminalSocket: Socket | undefined;
  let ownerWire: SessionWire, terminalWire: SessionWire | undefined;
  try {
    let timer: NodeJS.Timeout | undefined;
    [streamSocket, accountSocket, terminalSocket, ownerWire, terminalWire] = await Promise.race([
      Promise.all([stream.connection, account?.connection, terminal?.connection, lane.connection, reads?.connection]),
      new Promise<never>((_, reject) => {
        front.once('error', reject);
        front.once('exit', (code, signal) =>
          reject(new Error(`reverie-front (${binary}) exited ${code ?? signal} before it served ${dataDir}`))
        );
        timer = setTimeout(() => reject(new Error(`reverie-front did not start its child within ${ATTACH_MS} ms`)), ATTACH_MS);
      }),
    ]).finally(() => clearTimeout(timer));
  } catch (error) {
    front.kill('SIGKILL');
    await exited;
    await closeLanes();
    throw error;
  }
  const flags: Record<string, string> = {
    REVERIE_FRONT_CHILD: '1',
    REVERIE_FRONT_OWNER_SESSIONS: '1',
    ...(accountLane
      ? {
          REVERIE_FRONT_OWNER_IDENTITY: '1',
          REVERIE_FRONT_OWNER_MUTATIONS: '1',
          REVERIE_FRONT_TERMINALS: '1',
          REVERIE_FRONT_TERMINAL_READS: '1',
          REVERIE_FRONT_TERMINAL_STATE: '1',
        }
      : {}),
  };
  const before = Object.fromEntries(Object.keys(flags).map((key) => [key, process.env[key]]));
  Object.assign(process.env, flags);
  const restoreSessions = sessions.useOwnerSessionWire(ownerWire);
  const restoreMutations = accountSocket ? mutations.useOwnerMutationSocket(() => accountSocket!) : () => undefined;
  const restoreTerminals = terminalSocket ? terminals.useTerminalLaneSocket(() => terminalSocket!) : () => undefined;
  const restoreReads = terminalWire ? terminals.useTerminalReadWire(terminalWire) : () => undefined;
  // The relay child named the owner's published state before it connected its sockets.
  const stateFile = accountLane ? openSync(join(directory, 'terminal-state'), 'r') : undefined;
  const restoreState =
    stateFile === undefined
      ? () => undefined
      : terminals.useTerminalStateFile({ read: (buffer, length, position) => readSync(stateFile, buffer, 0, length, position) });
  const attachment: Attachment = {
    channel: new Channel(streamSocket),
    exited,
    kill: () => void front.kill('SIGKILL'),
    detached: false,
    stopping: () => streamSocket.writableEnded,
    failed: false,
    discard: () => streamSocket.destroy(),
  };
  attachment.channel.on('fault', (fault) => {
    if (!attachment.detached) console.error(`reverie-front channel fault in a test: ${fault.code}`);
  });
  streamSocket.once('close', () => {
    attachment.detached = true;
    for (const [key, value] of Object.entries(before)) {
      if (process.env[key] !== flags[key]) continue;
      if (value === undefined) delete process.env[key];
      else process.env[key] = value;
    }
    restoreSessions();
    restoreMutations();
    restoreTerminals();
    restoreReads();
    restoreState();
    if (stateFile !== undefined) closeSync(stateFile);
    accountSocket?.destroy();
    terminalSocket?.destroy();
    void closeLanes();
  });
  current = attachment;
  return attachment;
}

/**
 * `server.start()` for a server in this process: behind a real front, on this process's data directory. The server's
 * own `stop()` ends the front.
 */
export async function startBehindFront(server: { start(front: FrontChannel): Promise<void> }): Promise<void> {
  await createBehindFront(() => server);
}

/** Construct a server after the native front has installed its lanes. */
export async function createBehindFront<T extends { start(front: FrontChannel): Promise<void> }>(
  create: () => T | Promise<T>
): Promise<T> {
  const attachment = await attachFront();
  try {
    const server = await create();
    await server.start(attachment.channel);
    return server;
  } catch (error) {
    attachment.failed = true;
    throw error;
  }
}

/** What a test reads of an answer, in the shape `app.inject` gives it. */
export interface FrontAnswer {
  statusCode: number;
  headers: Record<string, string | string[] | undefined>;
  body: string;
  cookies: { name: string; value: string }[];
  json(): any;
}

/**
 * Ask the front that serves `server`, over its real socket. This is how a test reaches a route Rust answers
 * (sign-in, sign-out, the account): the console has no handler for it, so `app.inject` finds nothing there.
 * The arguments are `inject`'s, and the Host header is the test's own, as a browser at that name would send.
 */
export function throughFront(
  server: { boundPort: number },
  ask: { method: string; url: string; headers?: Record<string, string>; payload?: unknown }
): Promise<FrontAnswer> {
  const payload = ask.payload === undefined ? undefined : JSON.stringify(ask.payload);
  return new Promise((resolve, reject) => {
    const call = request(
      {
        host: '127.0.0.1',
        port: server.boundPort,
        method: ask.method,
        path: ask.url,
        agent: false,
        headers: {
          ...(payload === undefined ? {} : { 'content-type': 'application/json', 'content-length': Buffer.byteLength(payload) }),
          ...ask.headers,
        },
      },
      (response) => {
        const chunks: Buffer[] = [];
        response.on('data', (chunk: Buffer) => chunks.push(chunk));
        response.on('error', reject);
        response.on('end', () => {
          const body = Buffer.concat(chunks).toString();
          resolve({
            statusCode: response.statusCode ?? 0,
            headers: response.headers,
            body,
            cookies: (response.headers['set-cookie'] ?? []).map((line) => {
              const pair = line.split(';')[0];
              const at = pair.indexOf('=');
              return { name: pair.slice(0, at), value: pair.slice(at + 1) };
            }),
            json: () => JSON.parse(body),
          });
        });
      }
    );
    call.on('error', reject);
    call.end(payload);
  });
}
