/** Async account commands on the private socket inherited from the Rust parent. */
import { Socket } from 'node:net';

const FD = 5;
const MAX_REQUEST = 24 * 1024;
const MAX_REPLY = 2 * 1024 * 1024;
const REPLY_TIMEOUT = 12_000;

export function ownerMutationsInFront(): boolean {
  return process.env.REVERIE_FRONT_CHILD === '1' && process.env.REVERIE_FRONT_OWNER_MUTATIONS === '1';
}

export class OwnerMutationFault extends Error {
  constructor(readonly status: 400 | 429 | 503, message: string, readonly retryAfter?: number) {
    super(message);
  }
}

interface Pending {
  resolve: (reply: unknown) => void;
  reject: (error: Error) => void;
  timeout: ReturnType<typeof setTimeout>;
  size?: number;
}

export class OwnerMutationChannel {
  private readonly socket = new Socket({ fd: FD, readable: true, writable: true });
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
    if (this.pending) throw new OwnerMutationFault(429, 'Wait before trying again', 1);
    const body = Buffer.from(JSON.stringify({ version: 1, ...request }));
    if (body.length > MAX_REQUEST) throw new OwnerMutationFault(400, 'Invalid Office account request');
    const frame = Buffer.allocUnsafe(4 + body.length);
    frame.writeUInt32BE(body.length);
    body.copy(frame, 4);
    body.fill(0);
    return new Promise((resolve, reject) => {
      this.pending = { resolve, reject, timeout: setTimeout(() => this.close(), REPLY_TIMEOUT) };
      this.socket.write(frame, (error) => {
        frame.fill(0);
        if (error) this.close();
      });
    });
  }

  close(): void {
    this.socket.destroy();
    this.finish()?.reject(this.unavailable());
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
      if (pending.size < 1 || pending.size > MAX_REPLY) {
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
}
