/** Async account commands on the private socket inherited from the Rust parent. */
import { Socket } from 'node:net';

const FD = 5;
const MAX_REQUEST = 24 * 1024;
const MAX_REPLY = 2 * 1024 * 1024;
const MAX_ROOM_REPLY = 16 * 1024 * 1024;
const REPLY_TIMEOUT = 12_000;
const MAX_WAITING = 32;
const OBSERVATIONS = new Set([
  'listOfficeRoster', 'listOfficeRooms', 'readOfficeRoom', 'readOfficeAttendance', 'officeHeartbeat',
]);

/** The front's own child: the socket it inherited. */
const inherited = (): Socket => new Socket({ fd: FD, readable: true, writable: true });
let open = inherited;

/**
 * Open the front's account lane through `next` instead of the inherited descriptor. A server that runs outside the
 * front's own child process has no fd 5: a test that keeps the server in its own process relays the lane
 * (test/helpers/front.ts). The returned function puts the inherited descriptor back.
 */
export function useOwnerMutationSocket(next: () => Socket): () => void {
  open = next;
  return () => {
    if (open === next) open = inherited;
  };
}

export function ownerMutationsInFront(): boolean {
  return process.env.REVERIE_FRONT_CHILD === '1' && process.env.REVERIE_FRONT_OWNER_MUTATIONS === '1';
}

export class OwnerMutationFault extends Error {
  constructor(readonly status: 400 | 429 | 503, message: string, readonly retryAfter?: number) {
    super(message);
  }
}

interface Exchange {
  resolve: (reply: unknown) => void;
  reject: (error: Error) => void;
  frame: Buffer;
  observation: boolean;
  limit: number;
  expiresAt: number;
}

interface Pending extends Exchange {
  timeout: ReturnType<typeof setTimeout>;
  size?: number;
}

export class OwnerMutationChannel {
  private readonly socket = open();
  private readonly waiting: Exchange[] = [];
  private pending?: Pending;

  constructor() {
    this.socket.unref();
    this.socket.on('readable', () => this.read());
    this.socket.on('error', () => this.close());
    this.socket.on('end', () => this.close());
    this.socket.on('close', () => this.close());
  }

  async send(request: object): Promise<unknown> {
    if (this.socket.destroyed) throw this.unavailable();
    const operation = 'operation' in request && typeof request.operation === 'string' ? request.operation : '';
    const observation = OBSERVATIONS.has(operation);
    if (this.pending && (!this.pending.observation || this.waiting.length >= MAX_WAITING
      || (!observation && this.waiting.some((entry) => !entry.observation)))) {
      throw this.busy();
    }
    const body = Buffer.from(JSON.stringify({ version: 1, ...request }));
    if (body.length > MAX_REQUEST) throw new OwnerMutationFault(400, 'Invalid Office account request');
    const frame = Buffer.allocUnsafe(4 + body.length);
    frame.writeUInt32BE(body.length);
    body.copy(frame, 4);
    body.fill(0);
    return new Promise((resolve, reject) => {
      const limit = operation === 'readOfficeRoom' ? MAX_ROOM_REPLY : MAX_REPLY;
      const exchange = { resolve, reject, frame, observation, limit, expiresAt: performance.now() + REPLY_TIMEOUT };
      // Timer-driven room reads can overlap. A credential command goes after the active read
      // and before waiting observations. A second credential command retains the busy response.
      if (this.pending) {
        if (observation) this.waiting.push(exchange);
        else this.waiting.unshift(exchange);
      } else this.start(exchange);
    });
  }

  close(): void {
    this.socket.destroy();
    this.finish()?.reject(this.unavailable());
    for (const exchange of this.waiting.splice(0)) this.reject(exchange, this.unavailable());
  }

  private start(exchange: Exchange): void {
    this.pending = { ...exchange, timeout: setTimeout(() => this.close(), exchange.expiresAt - performance.now()) };
    this.socket.write(exchange.frame, (error) => {
      exchange.frame.fill(0);
      if (error) this.close();
    });
  }

  private advance(): void {
    for (let next = this.waiting.shift(); next; next = this.waiting.shift()) {
      if (next.expiresAt > performance.now()) {
        this.start(next);
        return;
      }
      this.reject(next, this.busy());
    }
  }

  private reject(exchange: Exchange, error: OwnerMutationFault): void {
    exchange.frame.fill(0);
    exchange.reject(error);
  }

  private read(): void {
    const pending = this.pending;
    if (!pending) {
      if (this.socket.readableLength > 0) this.close();
      return;
    }
    if (pending.size === undefined) {
      const header: Buffer | null = this.socket.read(4);
      if (header === null) return;
      pending.size = header.readUInt32BE();
      if (pending.size < 1 || pending.size > pending.limit) {
        this.close();
        return;
      }
    }
    const body: Buffer | null = this.socket.read(pending.size);
    if (body === null) return;
    try {
      if (this.socket.readableLength > 0) throw this.unavailable();
      const decoded: unknown = JSON.parse(new TextDecoder('utf-8', { fatal: true }).decode(body));
      this.finish()?.resolve(decoded);
      this.advance();
    } catch {
      this.close();
    } finally {
      body.fill(0);
    }
  }

  private finish(): Pending | undefined {
    const pending = this.pending;
    this.pending = undefined;
    if (pending) clearTimeout(pending.timeout);
    return pending;
  }

  private unavailable(): OwnerMutationFault {
    return new OwnerMutationFault(503, 'Office account changes are unavailable');
  }

  private busy(): OwnerMutationFault {
    return new OwnerMutationFault(429, 'Wait before trying again', 1);
  }
}
