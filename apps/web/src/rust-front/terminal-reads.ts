/**
 * The synchronous terminal lane: reads the Rust owner of terminal state answers from its memory, on the private
 * blocking descriptor inherited from the front (`reverie_contracts::terminal_lane_v1`, descriptor 7).
 *
 * A read writes one request and blocks this process until the answer has arrived, so it can stand where the console
 * used to read a field of its own. The owner serves the lane on a thread of its own and never waits on the console
 * to answer, whatever the stream channel is carrying. The framing and envelopes are those of the asynchronous lane
 * (`terminals.ts`): one request at a time, answered once by id.
 *
 * The descriptor cannot be reopened, so only a finished descriptor ends the lane. A read the owner is late for fails
 * alone with 503 and its answer is skipped when it arrives. Once any of its bytes were written the owner may still carry
 * it out, so that failure says the outcome is unknown (`TerminalLaneFault.outcomeUnknown`). A lost place in the stream is found again
 * (terminal-lane-framing.ts) and the read that met it is asked again.
 */
import { closeSync, readSync, writeSync } from 'node:fs';
import { OUTCOME_UNKNOWN, TerminalLaneFault } from './terminal-lane-fault.js';
import { ASK, Deframer, MARK, framed, parsed } from './terminal-lane-framing.js';
import type { OwnerState } from './terminal-state.js';

const FD = 7;
const VERSION = 1;
const MAX_SAFE = Number.MAX_SAFE_INTEGER;

/**
 * The bytes of the lane. A read blocks until at least one byte arrives; it returns 0 once the lane has closed and
 * throws an error whose code is EAGAIN when the owner has not answered within the lane's deadline.
 */
export interface TerminalReadWire {
  read(buffer: Buffer, offset: number, length: number): number;
  write(buffer: Buffer, offset: number, length: number): number;
  close(): void;
}

/** The front's own child: the descriptor it inherited, whose socket carries the deadline. */
const inherited: TerminalReadWire = {
  read: (buffer, offset, length) => readSync(FD, buffer, offset, length, null),
  write: (buffer, offset, length) => writeSync(FD, buffer, offset, length),
  close: () => closeSync(FD),
};
let wire = inherited;
let lane: TerminalReads | undefined;

/**
 * Reach the lane through `next` instead of the inherited descriptor, with a fresh lane state. A server that runs
 * outside the front's own child process has no fd 7: a test that keeps the server in its own process relays the lane
 * (test/helpers/front.ts). The returned function puts the inherited descriptor back.
 */
export function useTerminalReadWire(next: TerminalReadWire): () => void {
  wire = next;
  lane = undefined;
  return () => {
    if (wire !== next) return;
    wire = inherited;
    lane = undefined;
  };
}

export function terminalReadsInFront(): boolean {
  return process.env.REVERIE_FRONT_CHILD === '1' && process.env.REVERIE_FRONT_TERMINAL_READS === '1';
}

/** The process's lane. There is one descriptor, so there is one client of it. */
export function terminalReads(): TerminalReads {
  return (lane ??= new TerminalReads());
}

function record(value: unknown, keys: readonly string[]): Record<string, unknown> | undefined {
  if (value === null || typeof value !== 'object' || Array.isArray(value)) return undefined;
  const found = Object.keys(value);
  return found.length === keys.length && keys.every((key) => Object.hasOwn(value, key))
    ? (value as Record<string, unknown>)
    : undefined;
}

const counter = (value: unknown, minimum: number, maximum = MAX_SAFE): value is number =>
  typeof value === 'number' && Number.isInteger(value) && value >= minimum && value <= maximum;

const code = (error: unknown): unknown => (error instanceof Error && 'code' in error ? error.code : undefined);

// The socket deadline makes these calls interruptible. EINTR reports no byte progress: resume at the same offset.
function uninterrupted(operation: () => number): number {
  for (;;) {
    try {
      return operation();
    } catch (error) {
      if (code(error) !== 'EINTR') throw error;
    }
  }
}

/** How often one read is written again after a lost place before it fails. */
const MAX_REPEATS = 3;

/** Thrown inside the client for a read that failed alone: the lane goes on. */
const FAILED = Symbol('failed');

export class TerminalReads {
  /** The descriptor is finished. Nothing recovers a lane after this. */
  private closed = false;
  private readonly reader = new Deframer();
  /** The rest of a frame or signal the owner had no room for when its deadline passed. It is written first. */
  private unsent?: Buffer;
  private readonly chunk = Buffer.allocUnsafe(4096);
  private nextId = 1;

  /**
   * The owner's generation and the sampler it runs for this console, asked of the owner itself. The console reads the
   * same facts from the published state (`terminalState`) without asking; this is the lane's own first read.
   */
  status(): OwnerState {
    const { generation, reply } = this.ask('status');
    const status = record(record(reply, ['status'])?.status, ['sampling']);
    const sampling = status?.sampling;
    if (!status || !(sampling === null || counter(sampling, 1))) throw unavailable();
    return sampling === null ? { generation } : { generation, samplingMs: sampling };
  }

  /**
   * One request the owner answers from its memory while this thread waits: its reply, or a `TerminalLaneFault` with
   * the owner's refusal. A request written again after a lost place is carried out once by the owner.
   */
  request(op: unknown): unknown {
    return this.ask(op).reply;
  }

  /**
   * One read. It fails with 503 alone when the owner is late, when the place in the stream stays lost, or when the
   * answer cannot be read; the next read finds the lane in order. Only a finished descriptor ends the lane.
   */
  private ask(op: unknown): { generation: number; reply: unknown } {
    if (this.closed || !terminalReadsInFront()) throw unavailable();
    const id = this.nextId++;
    const frame = framed({ version: VERSION, id, op });
    if (!frame) throw new TerminalLaneFault(400, 'Invalid terminal request');
    // From the first byte of the request on, the owner may carry it out: a part left unwritten is finished by the
    // next write, so the frame stays whole.
    let sent = false;
    try {
      if (this.reader.lost) this.find();
      sent = true;
      // One write: the owner wakes once, with the whole request.
      this.write(frame);
      return this.answer(id, frame);
    } catch (error) {
      if (error === FAILED) throw sent ? unknown() : unavailable();
      if (error instanceof TerminalLaneFault) throw error;
      throw this.finish();
    }
  }

  /** Write `bytes` whole, after whatever an earlier deadline left unwritten. */
  private write(bytes: Buffer): void {
    let rest = this.unsent ? Buffer.concat([this.unsent, bytes]) : bytes;
    this.unsent = undefined;
    while (rest.length > 0) {
      let written: number;
      try {
        written = uninterrupted(() => wire.write(rest, 0, rest.length));
      } catch (error) {
        if (code(error) !== 'EAGAIN') throw error;
        // The owner is not reading. What it has of this frame stays a whole frame once the rest follows.
        this.unsent = Buffer.from(rest);
        throw FAILED;
      }
      if (written === 0) throw new Error('closed');
      rest = rest.subarray(written);
    }
  }

  /** More of what the owner sent. A passed deadline fails this read alone. */
  private receive(): void {
    let count: number;
    try {
      count = uninterrupted(() => wire.read(this.chunk, 0, this.chunk.length));
    } catch (error) {
      if (code(error) === 'EAGAIN') throw FAILED;
      throw error;
    }
    if (count === 0) throw new Error('closed');
    this.reader.push(Buffer.from(this.chunk.subarray(0, count)));
  }

  /** Ask the owner where its frames continue and discard up to its mark. */
  private find(): void {
    this.write(ASK);
    for (;;) {
      const taken = this.reader.take(performance.now());
      if (taken === 'found') return;
      if (taken === 'asked') this.write(MARK);
      else if (taken === undefined) this.receive();
    }
  }

  /**
   * The owner's answer to request `id`: its reply, or the refusal as a fault. A read changes nothing, so when either
   * side loses its place while it is in flight, the request is written again once the place is found.
   */
  private answer(id: number, frame: Buffer): { generation: number; reply: unknown } {
    for (let repeats = 0; ; ) {
      const taken = this.reader.take(performance.now());
      if (taken === undefined) {
        this.receive();
      } else if (taken === 'lost' || taken === 'asked') {
        // Lost: the answer may be in what is discarded. Asked: the owner lost its place in what this console
        // sent, the request included.
        if (taken === 'lost') this.find();
        else this.write(MARK);
        if (repeats++ >= MAX_REPEATS) throw FAILED;
        this.write(frame);
      } else if (taken !== 'found') {
        const answer = this.decoded(id, taken.document);
        if (answer) return answer;
      }
    }
  }

  /** The answer in `document` when it is the one to request `id`. An answer to an earlier, late read is skipped. */
  private decoded(id: number, document: Buffer): { generation: number; reply: unknown } | undefined {
    const frame = parsed(document);
    const answer =
      record(frame, ['version', 'id', 'generation', 'reply']) ?? record(frame, ['version', 'id', 'generation', 'refused']);
    if (!answer || answer.version !== VERSION || !counter(answer.id, 1) || !counter(answer.generation, 1)) throw FAILED;
    if (answer.id < id) return undefined;
    if (answer.id > id) throw FAILED;
    if (!Object.hasOwn(answer, 'refused')) return { generation: answer.generation, reply: answer.reply };
    const refused = record(answer.refused, ['status', 'error']);
    if (!refused || !counter(refused.status, 400, 599) || typeof refused.error !== 'string') throw FAILED;
    throw new TerminalLaneFault(refused.status, refused.error, refused.error === OUTCOME_UNKNOWN);
  }

  /** The descriptor is finished: the front has gone. */
  private finish(): TerminalLaneFault {
    if (!this.closed) {
      this.closed = true;
      try {
        wire.close();
      } catch {
        /* The descriptor already disappeared. */
      }
      console.error('reverie: terminal read lane closed');
    }
    return unavailable();
  }
}

function unavailable(): TerminalLaneFault {
  return new TerminalLaneFault(503, 'Office terminals are unavailable');
}

function unknown(): TerminalLaneFault {
  return new TerminalLaneFault(503, OUTCOME_UNKNOWN, true);
}
