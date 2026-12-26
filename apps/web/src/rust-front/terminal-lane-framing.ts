/**
 * Reading frames off a terminal lane, and finding the place again after losing it
 * (`reverie_contracts::terminal_lane_v1::Deframer`).
 *
 * A lane's descriptor is inherited once and cannot be reopened, so a lane survives everything short of a closed
 * descriptor. A frame that cannot be decoded costs only itself: its length still says where the next one begins. A
 * length no frame may have, or a frame left unfinished past its deadline, means the reader has lost its place. It
 * then writes `ASK` between two of its own frames and discards what it reads up to `MARK`. A side that reads `ASK`
 * writes `MARK`. Both begin with four 0xFF bytes, which no frame contains. A side that is still lost asks again.
 */
export const MAX_FRAME = 64 * 1024;
/** "I have lost my place in what you send. Write MARK and continue after it." */
export const ASK = Buffer.from([0xff, 0xff, 0xff, 0xff, 1]);
/** "Frames continue after this." */
export const MARK = Buffer.from([0xff, 0xff, 0xff, 0xff, 2]);
/** How long a frame may stay unfinished, and how long a side that is still lost waits before it asks again. */
export const FRAME_DEADLINE = 2_000;

const SIGNAL = Buffer.from([0xff, 0xff, 0xff, 0xff]);

/**
 * What a reader found: one whole document; `lost`, and it must write ASK; `asked`, and it must write MARK because the
 * peer may have missed what was sent; or `found`, and frames follow.
 */
export type Taken = { document: Buffer } | 'lost' | 'asked' | 'found';

/** One document with its length prefix, or undefined when it does not fit a frame. */
export function framed(document: unknown): Buffer | undefined {
  const body = Buffer.from(JSON.stringify(document));
  if (body.length < 1 || body.length > MAX_FRAME) return undefined;
  const frame = Buffer.allocUnsafe(4 + body.length);
  frame.writeUInt32BE(body.length);
  body.copy(frame, 4);
  return frame;
}

/** The JSON value of a document, or undefined when it is not one. */
export function parsed(document: Buffer): unknown {
  try {
    return JSON.parse(new TextDecoder('utf-8', { fatal: true }).decode(document)) as unknown;
  } catch {
    return undefined;
  }
}

/** The bytes received on one direction of a lane and the reader's place in them. */
export class Deframer {
  private pending: Buffer = Buffer.alloc(0);
  private adrift = false;
  /** When the unfinished frame at the head of `pending` began to arrive. */
  private began?: number;

  get lost(): boolean {
    return this.adrift;
  }

  /** When the reader must look again though nothing arrived: an unfinished frame becomes a lost place then. */
  get deadline(): number | undefined {
    return this.began === undefined ? undefined : this.began + FRAME_DEADLINE;
  }

  push(chunk: Buffer): void {
    this.pending = this.pending.length === 0 ? chunk : Buffer.concat([this.pending, chunk]);
  }

  /** The next thing at the head of what was received, or undefined when more must arrive. Call until undefined. */
  take(now: number): Taken | undefined {
    if (this.adrift) return this.search();
    const taken = this.head();
    this.began = taken === undefined && this.pending.length > 0 ? (this.began ?? now) : undefined;
    if (this.began !== undefined && now >= this.began + FRAME_DEADLINE) {
      this.began = undefined;
      this.adrift = true;
      return 'lost';
    }
    return taken;
  }

  private head(): Taken | undefined {
    for (;;) {
      if (this.pending.length < 4) return undefined;
      if (this.pending.subarray(0, 4).equals(SIGNAL)) {
        if (this.pending.length < 5) return undefined;
        const kind = this.pending[4];
        if (kind !== ASK[4] && kind !== MARK[4]) return this.lose();
        this.pending = this.pending.subarray(5);
        if (kind === ASK[4]) return 'asked';
        // A mark nobody here waits for: an answer to an ask already settled.
        continue;
      }
      const size = this.pending.readUInt32BE();
      if (size < 1 || size > MAX_FRAME) return this.lose();
      if (this.pending.length < 4 + size) return undefined;
      const document = this.pending.subarray(4, 4 + size);
      this.pending = this.pending.subarray(4 + size);
      return { document };
    }
  }

  private lose(): Taken {
    this.adrift = true;
    return 'lost';
  }

  /** Discard up to the peer's mark. The peer's own ask is answered on the way. */
  private search(): Taken | undefined {
    for (;;) {
      const at = this.pending.indexOf(SIGNAL);
      if (at < 0) {
        // The tail may be the start of a signal.
        this.pending = Buffer.from(this.pending.subarray(Math.max(0, this.pending.length - 3)));
        return undefined;
      }
      this.pending = this.pending.subarray(at);
      if (this.pending.length < 5) return undefined;
      const kind = this.pending[4];
      if (kind === MARK[4]) {
        this.pending = this.pending.subarray(5);
        this.adrift = false;
        return 'found';
      }
      if (kind === ASK[4]) {
        this.pending = this.pending.subarray(5);
        return 'asked';
      }
      // Not a signal: one byte further on may begin one.
      this.pending = this.pending.subarray(1);
    }
  }
}
