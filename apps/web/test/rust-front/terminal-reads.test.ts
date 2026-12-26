/**
 * The console's client of the synchronous terminal lane, against a scripted wire: the framing it writes, the answers
 * it accepts, how it finds its place again, and the one thing that ends the lane.
 */
import { afterEach, beforeEach, describe, expect, it } from 'vitest';
import { ASK, MARK } from '../../src/rust-front/terminal-lane-framing.js';
import { terminalReads, TerminalLaneFault, useTerminalReadWire, type TerminalReadWire } from '../../src/rust-front/terminals.js';

/** A wire that records each request document and answers it with the next scripted bytes. */
class Scripted implements TerminalReadWire {
  readonly requests: unknown[] = [];
  /** The signals the console wrote between its frames. */
  readonly signals: Array<'ask' | 'mark'> = [];
  /** Whether the owner answers an ask with its mark. */
  marks = true;
  /** How many more bytes the owner takes before a write meets the lane's deadline. */
  room = Infinity;
  closed = false;
  private written = Buffer.alloc(0);
  private readable = Buffer.alloc(0);
  private readonly answers: Array<(request: { id: number }) => Buffer | 'late' | 'close'> = [];
  /** What `read` does once the readable bytes are gone: end of lane, or the lane's deadline. */
  private drained: 'late' | 'close' = 'late';

  answer(...next: Array<(request: { id: number }) => Buffer | 'late' | 'close'>): this {
    this.answers.push(...next);
    return this;
  }

  /** Bytes the owner sends without a new request, such as the rest of a late answer. */
  deliver(bytes: Buffer): void {
    this.readable = Buffer.concat([this.readable, bytes]);
  }

  write(buffer: Buffer, offset: number, length: number): number {
    if (this.room <= 0) throw Object.assign(new Error('deadline'), { code: 'EAGAIN' });
    length = Math.min(length, this.room);
    this.room -= length;
    this.written = Buffer.concat([this.written, buffer.subarray(offset, offset + length)]);
    for (;;) {
      if (this.written.length >= 5 && this.written.readUInt32BE() === 0xffffffff) {
        const asked = this.written[4] === ASK[4];
        this.written = this.written.subarray(5);
        this.signals.push(asked ? 'ask' : 'mark');
        if (asked && this.marks) this.deliver(MARK);
        continue;
      }
      if (this.written.length < 4 || this.written.length < 4 + this.written.readUInt32BE()) break;
      const size = this.written.readUInt32BE();
      const request = JSON.parse(this.written.subarray(4, 4 + size).toString('utf8')) as { id: number };
      this.written = this.written.subarray(4 + size);
      this.requests.push(request);
      const answered = this.answers.shift()?.(request) ?? 'late';
      if (typeof answered === 'string') this.drained = answered;
      else this.deliver(answered);
    }
    return length;
  }

  read(buffer: Buffer, offset: number, length: number): number {
    if (this.readable.length === 0) {
      if (this.drained === 'close') return 0;
      throw Object.assign(new Error('deadline'), { code: 'EAGAIN' });
    }
    // One byte at a time: the client must assemble an answer from any split.
    this.readable.copy(buffer, offset, 0, 1);
    this.readable = this.readable.subarray(1);
    return Math.min(1, length);
  }

  close(): void {
    this.closed = true;
  }
}

function frame(document: unknown): Buffer {
  const body = Buffer.from(typeof document === 'string' ? document : JSON.stringify(document));
  const head = Buffer.alloc(4);
  head.writeUInt32BE(body.length);
  return Buffer.concat([head, body]);
}

const status = (generation: number, sampling: number | null) => (request: { id: number }) =>
  frame({ version: 1, id: request.id, generation, reply: { status: { sampling } } });

describe('the synchronous terminal lane client', () => {
  let wire: Scripted;
  let restore: () => void;
  const flags = ['REVERIE_FRONT_CHILD', 'REVERIE_FRONT_TERMINAL_READS'] as const;
  const before = Object.fromEntries(flags.map((flag) => [flag, process.env[flag]]));

  beforeEach(() => {
    for (const flag of flags) process.env[flag] = '1';
    wire = new Scripted();
    restore = useTerminalReadWire(wire);
  });

  afterEach(() => {
    restore();
    for (const flag of flags) {
      if (before[flag] === undefined) delete process.env[flag];
      else process.env[flag] = before[flag];
    }
  });

  const unavailable = () => {
    try {
      terminalReads().status();
    } catch (error) {
      return error;
    }
    return undefined;
  };

  it('writes one framed request and returns the answer the owner gave for it', () => {
    wire.answer(status(1, null), status(4, 2000));
    expect(terminalReads().status()).toEqual({ generation: 1 });
    expect(terminalReads().status()).toEqual({ generation: 4, samplingMs: 2000 });
    expect(wire.requests).toEqual([
      { version: 1, id: 1, op: 'status' },
      { version: 1, id: 2, op: 'status' },
    ]);
    expect(wire.closed).toBe(false);
  });

  it('gives a refusal as a fault with its status and keeps the lane', () => {
    wire.answer(
      (request) => frame({ version: 1, id: request.id, generation: 2, refused: { status: 400, error: 'Invalid terminal request' } }),
      status(2, null)
    );
    const refused = unavailable();
    expect(refused).toBeInstanceOf(TerminalLaneFault);
    expect(refused).toMatchObject({ statusCode: 400, message: 'Invalid terminal request' });
    expect(terminalReads().status()).toEqual({ generation: 2 });
  });

  it('answers 503 for a read the owner was late for, and skips that answer when it arrives', () => {
    wire.answer(() => 'late', status(3, null));
    // The owner had the request: whether it was carried out is not known.
    expect(unavailable()).toMatchObject({ statusCode: 503, message: 'Terminal request outcome is unknown', outcomeUnknown: true });
    // The late answer to request 1 arrives before the answer to request 2.
    wire.deliver(frame({ version: 1, id: 1, generation: 2, reply: { status: { sampling: null } } }));
    expect(terminalReads().status()).toEqual({ generation: 3 });
    expect(wire.requests).toHaveLength(2);
    expect(wire.closed).toBe(false);
  });

  it.each([
    ['an answer for a later request', (request: { id: number }) => frame({ version: 1, id: request.id + 1, generation: 1, reply: { status: { sampling: null } } })],
    ['another version', (request: { id: number }) => frame({ version: 2, id: request.id, generation: 1, reply: { status: { sampling: null } } })],
    ['an unknown field', (request: { id: number }) => frame({ version: 1, id: request.id, generation: 1, reply: { status: { sampling: null } }, extra: 1 })],
    ['a reply that is not a status', (request: { id: number }) => frame({ version: 1, id: request.id, generation: 1, reply: 'statsStopped' })],
    ['a generation of zero', (request: { id: number }) => frame({ version: 1, id: request.id, generation: 0, reply: { status: { sampling: null } } })],
    ['a document that is not JSON', () => frame('{')],
  ])('fails that read alone on %s and answers the next', (_name, answer) => {
    wire.answer(answer, status(5, null));
    expect(unavailable()).toMatchObject({ statusCode: 503 });
    expect(terminalReads().status()).toEqual({ generation: 5 });
    expect(wire.signals).toEqual([]);
    expect(wire.closed).toBe(false);
  });

  it.each([
    ['a frame over the limit', Buffer.from([0, 1, 0, 1])],
    ['an empty frame', Buffer.alloc(4)],
    ['a signal it does not know', Buffer.from([0xff, 0xff, 0xff, 0xff, 9])],
  ])('asks where the frames continue after %s, and asks its read again', (_name, bytes) => {
    // What follows the bad length cannot be framed; the owner's mark ends it.
    wire.answer(() => Buffer.concat([bytes, Buffer.from('not a frame')]), status(5, null));
    expect(terminalReads().status()).toEqual({ generation: 5 });
    expect(wire.signals).toEqual(['ask']);
    expect(wire.requests).toEqual(Array(2).fill({ version: 1, id: 1, op: 'status' }));
    expect(wire.closed).toBe(false);
  });

  it('asks again at the next read when the owner sent no mark in time', () => {
    wire.marks = false;
    wire.answer(() => Buffer.alloc(4), status(5, null));
    expect(unavailable()).toMatchObject({ statusCode: 503, outcomeUnknown: true });
    // This read never left: the owner cannot have carried it out.
    expect(unavailable()).toMatchObject({ statusCode: 503, outcomeUnknown: false });
    // Nothing was asked of an owner whose frames this console could not have read.
    expect(wire.requests).toHaveLength(1);
    wire.marks = true;
    expect(terminalReads().status()).toEqual({ generation: 5 });
    expect(wire.signals).toEqual(['ask', 'ask', 'ask']);
  });

  it('marks where its own frames continue when the owner asks, and asks its read again', () => {
    wire.answer(() => ASK, status(5, null));
    expect(terminalReads().status()).toEqual({ generation: 5 });
    expect(wire.signals).toEqual(['mark']);
    expect(wire.requests).toHaveLength(2);
  });

  it('fails a read alone when the owner keeps asking', () => {
    wire.answer(...Array<() => Buffer>(5).fill(() => ASK), status(5, null));
    expect(unavailable()).toMatchObject({ statusCode: 503 });
    expect(wire.requests).toHaveLength(4);
    expect(wire.closed).toBe(false);
  });

  it('keeps the rest of a request the owner had no room for and writes it before the next', () => {
    wire.room = 9;
    wire.answer(status(1, null), status(5, null));
    expect(unavailable()).toMatchObject({ statusCode: 503, outcomeUnknown: true });
    expect(wire.requests).toHaveLength(0);
    wire.room = Infinity;
    // The owner now reads request 1 whole, then request 2, and answers both in order.
    expect(terminalReads().status()).toEqual({ generation: 5 });
    expect(wire.requests).toEqual([
      { version: 1, id: 1, op: 'status' },
      { version: 1, id: 2, op: 'status' },
    ]);
  });

  it('says the outcome is unknown when the owner does not know it either', () => {
    wire.answer(
      (request) =>
        frame({ version: 1, id: request.id, generation: 2, refused: { status: 503, error: 'Terminal request outcome is unknown' } }),
      status(2, null)
    );
    expect(unavailable()).toMatchObject({ statusCode: 503, outcomeUnknown: true });
    expect(terminalReads().status()).toEqual({ generation: 2 });
  });

  it('ends only when the descriptor does', () => {
    wire.answer(() => 'close', status(1, null));
    expect(unavailable()).toMatchObject({ statusCode: 503 });
    expect(wire.closed).toBe(true);
    expect(unavailable()).toMatchObject({ statusCode: 503 });
    expect(wire.requests).toHaveLength(1);
  });

  it('is unavailable without the front and never touches the descriptor', () => {
    delete process.env.REVERIE_FRONT_TERMINAL_READS;
    expect(unavailable()).toMatchObject({ statusCode: 503 });
    expect(wire.requests).toHaveLength(0);
  });
});
