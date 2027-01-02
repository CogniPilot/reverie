/**
 * The console's end of the terminal lane against a stand-in owner on a socket pair: framing, answers by id, the event
 * feed and its generation rule, how the lane finds its place again, and what the console is left with when the front
 * has gone.
 */
import { afterEach, describe, expect, it, vi } from 'vitest';
import { mkdtempSync, rmSync } from 'node:fs';
import { connect, createServer, type Socket } from 'node:net';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import {
  sessionsWithStats,
  TerminalLane,
  TerminalLaneFault,
  useTerminalLaneSocket,
  useTerminalStateFile,
  type TerminalStateFile,
  withPaneStats,
} from '../../src/rust-front/terminals.js';
import { ASK, MARK } from '../../src/rust-front/terminal-lane-framing.js';
import { OUTCOME_UNKNOWN } from '../../src/rust-front/terminal-lane-fault.js';
import { documentCallAsync, units } from '../../src/rust-front/document-transfer.js';

const FLAGS = ['REVERIE_FRONT_CHILD', 'REVERIE_FRONT_TERMINALS'] as const;
const before = Object.fromEntries(FLAGS.map((key) => [key, process.env[key]]));
const cleanups: Array<() => void> = [];

afterEach(() => {
  for (const cleanup of cleanups.splice(0)) cleanup();
  for (const key of FLAGS)
    if (before[key] === undefined) delete process.env[key];
    else process.env[key] = before[key];
});

/** The owner's end: what the console sent, and a way to send it frames. */
interface Owner {
  lane: TerminalLane;
  socket: Socket;
  requests: Array<{ version: number; id: number; op: unknown }>;
  /** The signals the console wrote between its frames. */
  signals: Array<'ask' | 'mark'>;
  next(): Promise<{ version: number; id: number; op: unknown }>;
  send(frame: unknown): void;
  raw(bytes: Buffer): void;
}

async function paired(): Promise<Owner> {
  const directory = mkdtempSync(join(tmpdir(), 'rvl-'));
  const path = join(directory, 'lane');
  const server = createServer();
  const accepted = new Promise<Socket>((resolve) => server.once('connection', resolve));
  await new Promise<void>((resolve) => server.listen(path, resolve));
  const client = connect(path);
  const socket = await accepted;
  server.close();
  for (const key of FLAGS) process.env[key] = '1';
  const restore = useTerminalLaneSocket(() => client);
  const lane = new TerminalLane();
  cleanups.push(() => {
    restore();
    lane.close();
    socket.destroy();
    rmSync(directory, { recursive: true, force: true });
  });
  const requests: Owner['requests'] = [];
  const signals: Owner['signals'] = [];
  const waiting: Array<(request: Owner['requests'][number]) => void> = [];
  let received = Buffer.alloc(0);
  socket.on('data', (chunk: Buffer) => {
    received = Buffer.concat([received, chunk]);
    for (;;) {
      if (received.length >= 5 && received.readUInt32BE() === 0xffffffff) {
        signals.push(received[4] === ASK[4] ? 'ask' : 'mark');
        received = received.subarray(5);
        continue;
      }
      if (received.length < 4 || received.length < 4 + received.readUInt32BE()) break;
      const size = received.readUInt32BE();
      const request = JSON.parse(received.subarray(4, 4 + size).toString());
      received = received.subarray(4 + size);
      requests.push(request);
      waiting.shift()?.(request);
    }
  });
  const raw = (bytes: Buffer) => void socket.write(bytes);
  return {
    lane,
    socket,
    requests,
    signals,
    next: () => new Promise((resolve) => waiting.push(resolve)),
    send(frame) {
      const body = Buffer.from(JSON.stringify(frame));
      const head = Buffer.alloc(4);
      head.writeUInt32BE(body.length);
      raw(Buffer.concat([head, body]));
    },
    raw,
  };
}

const row = (muxName: string, pid: number, memoryMB = 1) => ({
  muxName,
  pid,
  memoryMB,
  cpuPercent: 0.5,
  childCount: 1,
  updatedAt: 7,
});
const stats = (...rows: unknown[]) => ({ stats: { rows } });
/** The owner's published state as a file that holds `document` alone (`reverie_contracts::terminal_lane_v1::state`). */
function publishedState(document: unknown): TerminalStateFile {
  const body = Buffer.from(JSON.stringify(document));
  const header = Buffer.alloc(24);
  header.writeBigUInt64BE(1n, 0);
  header.writeUInt32BE(body.length, 8);
  header.writeUInt32BE(0, 12);
  Buffer.from('7265766572696531', 'hex').copy(header, 16);
  return {
    read: (buffer, length, position) => (position === 0 ? header : body).copy(buffer, 0, 0, length),
  };
}
const settled = () => new Promise((resolve) => setTimeout(resolve, 20));

describe('the terminal lane client', () => {
  it('answers 503 without opening anything when the front gave the console no lane', async () => {
    for (const key of FLAGS) delete process.env[key];
    const open = vi.fn();
    cleanups.push(useTerminalLaneSocket(open));
    const lane = new TerminalLane();
    await expect(lane.statsStart(2000)).rejects.toMatchObject({ statusCode: 503 });
    await expect(lane.statsRead([{ muxName: 'reverie-ab', pid: 7 }])).rejects.toBeInstanceOf(TerminalLaneFault);
    expect(open).not.toHaveBeenCalled();
  });

  it('sends versioned requests with their own ids and settles each by id, in any order', async () => {
    const owner = await paired();
    const read = owner.lane.statsRead([
      { muxName: 'reverie-ab', pid: 7 },
      { muxName: 'reverie-cd' },
      { muxName: 'reverie-NOT', pid: 8 },
      { muxName: 'reverie-ef', pid: 1 },
    ]);
    const start = owner.lane.statsStart(2000);
    const stop = owner.lane.statsStop();
    await owner.next();
    await settled();
    expect(owner.requests).toEqual([
      { version: 1, id: 1, op: { statsRead: { panes: [{ muxName: 'reverie-ab', pid: 7 }] } } },
      { version: 1, id: 2, op: { statsStart: { intervalMs: 2000 } } },
      { version: 1, id: 3, op: 'statsStop' },
    ]);
    owner.send({ version: 1, id: 3, generation: 3, reply: 'statsStopped' });
    owner.send({ version: 1, id: 2, generation: 2, refused: { status: 429, error: 'Wait before trying again' } });
    owner.send({ version: 1, id: 1, generation: 1, reply: stats(row('reverie-ab', 7)) });
    await expect(stop).resolves.toBeUndefined();
    await expect(start).rejects.toMatchObject({ statusCode: 429, message: 'Wait before trying again' });
    await expect(read).resolves.toEqual([row('reverie-ab', 7)]);
  });

  it('asks for more panes than one request names in parts', async () => {
    const owner = await paired();
    const panes = Array.from({ length: 300 }, (_, index) => ({
      muxName: `reverie-${index.toString(16)}`,
      pid: 100 + index,
    }));
    const read = owner.lane.statsRead(panes);
    const first = await owner.next();
    expect((first.op as { statsRead: { panes: unknown[] } }).statsRead.panes).toHaveLength(256);
    owner.send({ version: 1, id: first.id, generation: 1, reply: stats(row('reverie-0', 100)) });
    const second = await owner.next();
    expect((second.op as { statsRead: { panes: unknown[] } }).statsRead.panes).toHaveLength(44);
    owner.send({ version: 1, id: second.id, generation: 1, reply: stats(row('reverie-100', 356)) });
    await expect(read).resolves.toEqual([row('reverie-0', 100), row('reverie-100', 356)]);
  });

  it('delivers samples and drops one older than the newest answer it has read', async () => {
    const owner = await paired();
    const samples: unknown[] = [];
    owner.lane.onStats((rows) => samples.push(rows));
    const start = owner.lane.statsStart(2000);
    await owner.next();
    owner.send({ version: 1, id: 1, generation: 2, reply: { statsStarted: { intervalMs: 2000 } } });
    await start;
    owner.send({ version: 1, generation: 2, event: stats(row('reverie-ab', 7, 3)) });
    await settled();
    const stop = owner.lane.statsStop();
    await owner.next();
    owner.send({ version: 1, id: 2, generation: 3, reply: 'statsStopped' });
    owner.send({ version: 1, generation: 2, event: stats(row('reverie-ab', 7, 4)) });
    owner.send({ version: 1, generation: 3, event: stats() });
    await stop;
    await settled();
    expect(samples).toEqual([[row('reverie-ab', 7, 3)], []]);
  });

  it.each([
    ['a field it does not know', { version: 1, id: 1, generation: 1, reply: 'statsStopped', extra: true }],
    ['another version', { version: 2, id: 1, generation: 1, reply: 'statsStopped' }],
    ['a refusal without a status', { version: 1, id: 1, generation: 1, refused: { error: 'x' } }],
    ['a reply of the wrong kind', { version: 1, id: 1, generation: 1, reply: { statsStarted: { intervalMs: 5 } } }],
  ])('fails one request alone on %s and answers the next', async (_what, frame) => {
    const owner = await paired();
    const lost = vi.fn();
    owner.lane.onLost(lost);
    const stop = owner.lane.statsStop();
    await owner.next();
    owner.send(frame);
    await expect(stop).rejects.toMatchObject({ statusCode: 503, message: 'Office terminals are unavailable' });
    const again = owner.lane.statsStop();
    expect((await owner.next()).id).toBe(2);
    owner.send({ version: 1, id: 2, generation: 1, reply: 'statsStopped' });
    await again;
    expect(lost).not.toHaveBeenCalled();
    expect(owner.signals).toEqual([]);
  });

  it.each([
    ['an answer nobody waits for', { version: 1, id: 9, generation: 1, reply: 'statsStopped' }],
    ['an event it does not know', { version: 1, generation: 1, event: { paneExited: {} } }],
    [
      'a row with an unknown field',
      { version: 1, generation: 1, event: stats({ ...row('reverie-ab', 7), owner: 'x' }) },
    ],
    ['a row for no Office session', { version: 1, generation: 1, event: stats(row('other', 7)) }],
    ['a generation of zero', { version: 1, generation: 0, event: stats() }],
    ['a document that is not JSON', '{'],
  ])('drops %s and delivers nothing of it', async (_what, frame) => {
    const owner = await paired();
    const samples: unknown[] = [];
    owner.lane.onStats((rows) => samples.push(rows));
    const stop = owner.lane.statsStop();
    await owner.next();
    if (typeof frame === 'string') owner.raw(Buffer.concat([Buffer.from([0, 0, 0, frame.length]), Buffer.from(frame)]));
    else owner.send(frame);
    owner.send({ version: 1, id: 1, generation: 1, reply: 'statsStopped' });
    await stop;
    expect(samples).toEqual([]);
    expect(owner.signals).toEqual([]);
  });

  it('fails a request the owner is late for alone, and ignores its answer when it comes', async () => {
    const owner = await paired();
    vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] });
    cleanups.push(() => vi.useRealTimers());
    const late = owner.lane.statsStop();
    vi.advanceTimersByTime(12_000);
    await expect(late).rejects.toMatchObject({ statusCode: 503 });
    vi.useRealTimers();
    await owner.next();
    owner.send({ version: 1, id: 1, generation: 4, reply: 'statsStopped' });
    const next = owner.lane.statsStop();
    expect((await owner.next()).id).toBe(2);
    owner.send({ version: 1, id: 2, generation: 4, reply: 'statsStopped' });
    await next;
  });

  it('asks where the frames continue after a length no frame has, and asks again until the mark', async () => {
    const owner = await paired();
    const lost = vi.fn();
    owner.lane.onLost(lost);
    const first = owner.lane.statsRead([{ muxName: 'reverie-ab', pid: 7 }]);
    await owner.next();
    owner.raw(Buffer.from([0, 1, 0, 1]));
    await expect(first).rejects.toMatchObject({ statusCode: 503 });
    await settled();
    expect(owner.signals).toEqual(['ask']);
    // Nothing is asked of an owner whose answer would be discarded.
    await expect(owner.lane.statsStop()).rejects.toMatchObject({ statusCode: 503 });
    expect(owner.requests).toHaveLength(1);
    // What the owner sends before its mark is discarded, a whole frame included.
    owner.send({ version: 1, id: 1, generation: 1, reply: { stats: { rows: [] } } });
    await new Promise((resolve) => setTimeout(resolve, 2_100));
    expect(owner.signals).toEqual(['ask', 'ask']);
    owner.raw(MARK);
    await settled();
    const second = owner.lane.statsStop();
    expect((await owner.next()).id).toBe(2);
    owner.send({ version: 1, id: 2, generation: 1, reply: 'statsStopped' });
    await second;
    expect(lost).not.toHaveBeenCalled();
  }, 15_000);

  it('counts a frame left unfinished past its deadline as a lost place', async () => {
    const owner = await paired();
    const first = owner.lane.statsRead([{ muxName: 'reverie-ab', pid: 7 }]);
    await owner.next();
    owner.raw(Buffer.from([0, 0, 0, 40, 0x7b]));
    await new Promise((resolve) => setTimeout(resolve, 1_500));
    expect(owner.signals).toEqual([]);
    await expect(first).rejects.toMatchObject({ statusCode: 503 });
    await settled();
    expect(owner.signals).toEqual(['ask']);
    owner.raw(MARK);
    await settled();
    const second = owner.lane.statsStop();
    await owner.next();
    owner.send({ version: 1, id: 2, generation: 1, reply: 'statsStopped' });
    await second;
  }, 15_000);

  it('sends a sampler toggle again after either side found its place only when its answer was lost', async () => {
    const owner = await paired();
    const start = owner.lane.statsStart(2000);
    await owner.next();
    owner.send({ version: 1, id: 1, generation: 2, reply: { statsStarted: { intervalMs: 2000 } } });
    await start;
    // The owner lost its place in what the console sent. The answered start is the owner's now, whatever the
    // Office has asked of the sampler since, and is not sent again.
    const read = owner.lane.statsRead([{ muxName: 'reverie-ab', pid: 7 }]);
    await owner.next();
    owner.raw(ASK);
    await expect(read).rejects.toMatchObject({ statusCode: 503 });
    await settled();
    expect(owner.signals).toEqual(['mark']);
    expect(owner.requests).toHaveLength(2);
    // A stop whose answer was lost may never have reached the owner, which publishes no state here: sent again.
    const stop = owner.lane.statsStop();
    expect(await owner.next()).toMatchObject({ id: 3, op: 'statsStop' });
    owner.raw(ASK);
    await expect(stop).rejects.toMatchObject({ statusCode: 503 });
    expect(await owner.next()).toMatchObject({ id: 4, op: 'statsStop' });
    owner.send({ version: 1, id: 4, generation: 3, reply: 'statsStopped' });
    await settled();
    // The console lost its place before a start was answered, and the owner's published state shows the sampler
    // running at that interval: the start reached it and is not sent again.
    const restoreState = useTerminalStateFile(publishedState({ version: 1, generation: 4, sampling: 2000 }));
    process.env.REVERIE_FRONT_TERMINAL_STATE = '1';
    cleanups.push(() => {
      restoreState();
      delete process.env.REVERIE_FRONT_TERMINAL_STATE;
    });
    const again = owner.lane.statsStart(2000);
    const refused = expect(again).rejects.toMatchObject({ statusCode: 503 });
    expect(await owner.next()).toMatchObject({ id: 5, op: { statsStart: { intervalMs: 2000 } } });
    owner.raw(Buffer.alloc(4));
    await settled();
    owner.raw(MARK);
    await refused;
    await settled();
    expect(owner.requests).toHaveLength(5);
  });

  it('asks again for the pane exit watch it asked for, even when that answer was lost', async () => {
    const owner = await paired();
    const watch = owner.lane.paneExitsWatch(2000);
    expect(await owner.next()).toMatchObject({ id: 1, op: { paneExitsWatch: { intervalMs: 2000 } } });
    // The owner lost its place before it answered: the watch request may never have reached it.
    owner.raw(ASK);
    await expect(watch).rejects.toMatchObject({ statusCode: 503 });
    expect(await owner.next()).toMatchObject({ id: 2, op: { paneExitsWatch: { intervalMs: 2000 } } });
    owner.send({ version: 1, id: 2, generation: 2, reply: { paneExitsWatching: { intervalMs: 2000 } } });
  });

  it('restores the mouse mode watch stop after the lane loses the reply', async () => {
    const owner = await paired();
    const start = owner.lane.mouseModeWatch(5000);
    expect(await owner.next()).toMatchObject({ id: 1, op: { mouseModeWatch: { intervalMs: 5000 } } });
    owner.send({ version: 1, id: 1, generation: 1, reply: { mouseModeWatching: { intervalMs: 5000 } } });
    await start;

    const stop = owner.lane.mouseModeWatch(null);
    expect(await owner.next()).toMatchObject({ id: 2, op: { mouseModeWatch: { intervalMs: null } } });
    owner.raw(ASK);
    await expect(stop).rejects.toMatchObject({ statusCode: 503 });
    expect(await owner.next()).toMatchObject({ id: 3, op: { mouseModeWatch: { intervalMs: null } } });
    owner.send({ version: 1, id: 3, generation: 2, reply: { mouseModeWatching: { intervalMs: null } } });
  });

  it('ends only when its descriptor does', async () => {
    const closing = await paired();
    const lost = vi.fn();
    closing.lane.onLost(lost);
    const third = closing.lane.statsStop();
    await closing.next();
    closing.socket.end();
    await expect(third).rejects.toMatchObject({ statusCode: 503 });
    expect(lost).toHaveBeenCalledOnce();
    await expect(closing.lane.statsStop()).rejects.toMatchObject({ statusCode: 503 });
    expect(closing.requests).toHaveLength(1);
  });

  it('refuses a request over the owner limit itself and tells nobody when the server closes the lane', async () => {
    const owner = await paired();
    const lost = vi.fn();
    owner.lane.onLost(lost);
    const waiting = Promise.allSettled(Array.from({ length: 32 }, () => owner.lane.statsStop()));
    await expect(owner.lane.statsStop()).rejects.toMatchObject({ statusCode: 429 });
    owner.lane.close();
    for (const call of await waiting) expect(call).toMatchObject({ status: 'rejected', reason: { statusCode: 503 } });
    expect(lost).not.toHaveBeenCalled();
  });
});

it('inspects the original asynchronous document after the owner reports an uncertain commit', async () => {
  const owner = await paired();
  const reply = units(JSON.stringify({ kind: 'created' }));
  const pending = documentCallAsync('sessionGraph', { kind: 'sample' }, (request) => owner.lane.sessionGraphDocument(request));
  for (const expected of ['begin', 'append', 'commit', 'inspect', 'part', 'release']) {
    const ask = await Promise.race([
      owner.next(),
      pending.then(() => { throw new Error('Document ended before its original receipt was read'); }),
    ]);
    const request = (ask.op as { sessionGraph: { request: { kind: string; offset?: number; units?: number[] } } }).sessionGraph.request;
    expect(request.kind).toBe(expected);
    if (expected === 'commit') {
      owner.send({ version: 1, id: ask.id, generation: 1, refused: { status: 503, error: OUTCOME_UNKNOWN } });
      continue;
    }
    const outcomes: Record<string, unknown> = {
      begin: { kind: 'upload', handle: 7 },
      append: { kind: 'appended', units: (request.offset ?? 0) + (request.units?.length ?? 0) },
      inspect: { kind: 'download', handle: 7, units: reply.length },
      part: { kind: 'part', units: reply },
      release: { kind: 'released' },
    };
    owner.send({ version: 1, id: ask.id, generation: 1, reply: { sessionGraph: { outcome: outcomes[expected] } } });
  }
  expect(await pending).toEqual({ kind: 'created' });
  expect(owner.requests.filter((request) => (request.op as { sessionGraph: { request: { kind: string } } }).sessionGraph.request.kind === 'commit')).toHaveLength(1);
  owner.lane.close();
  await expect(owner.lane.sessionGraphDocument({ kind: 'begin', units: 1 })).rejects.toMatchObject({ outcomeUnknown: false });
});

describe('joining samples with registrations', () => {
  const sessions = [
    { sessionId: 'a', muxName: 'reverie-ab', pid: 7 },
    { sessionId: 'b', muxName: 'reverie-cd', pid: 8 },
    { sessionId: 'c', muxName: 'reverie-ef' },
  ];

  it('gives a session the usage of the row that names its pane and process, and nothing otherwise', () => {
    const joined = withPaneStats(sessions, [row('reverie-ab', 7, 5), row('reverie-cd', 9, 6)]);
    expect(joined).toEqual([
      { ...sessions[0], stats: { memoryMB: 5, cpuPercent: 0.5, childCount: 1, updatedAt: 7 } },
      { ...sessions[1], stats: undefined },
      { ...sessions[2], stats: undefined },
    ]);
  });

  it('lists the sessions registered when the sample returns, without statistics when the lane is lost', async () => {
    let registered = sessions.slice(0, 1);
    const statsRead = vi.fn(async () => {
      registered = sessions.slice(1, 2);
      return [row('reverie-ab', 7), row('reverie-cd', 8, 2)];
    });
    const joined = await sessionsWithStats({ statsRead }, () => registered);
    expect(joined).toEqual([{ ...sessions[1], stats: expect.objectContaining({ memoryMB: 2 }) }]);

    const lost = {
      statsRead: vi.fn(async () => Promise.reject(new TerminalLaneFault(503, 'Office terminals are unavailable'))),
    };
    expect(await sessionsWithStats(lost, () => sessions)).toEqual(
      sessions.map((session) => ({ ...session, stats: undefined }))
    );
    const broken = { statsRead: vi.fn(async () => Promise.reject(new Error('not the lane'))) };
    await expect(sessionsWithStats(broken, () => sessions)).rejects.toThrow('not the lane');
  });
});
