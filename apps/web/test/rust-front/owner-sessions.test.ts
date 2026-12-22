import { beforeEach, describe, expect, it, vi } from 'vitest';

const io = vi.hoisted(() => ({
  closeSync: vi.fn(),
  readSync: vi.fn(),
  writeSync: vi.fn(),
}));

vi.mock('node:fs', async (load) => ({ ...(await load<typeof import('node:fs')>()), ...io }));

function reply(incoming: Array<Buffer | Error>, payload: unknown) {
  const body = Buffer.from(JSON.stringify(payload));
  const prefix = Buffer.alloc(4);
  prefix.writeUInt32BE(body.length);
  incoming.push(prefix, body);
}

const timedOut = () => Object.assign(new Error('socket read timeout'), { code: 'EAGAIN' });

describe('installed owner-session reply framing', () => {
  const received: Array<Buffer | Error> = [];
  const request = { op: 'observe' };

  beforeEach(() => {
    vi.resetModules();
    vi.resetAllMocks();
    received.length = 0;
    io.writeSync.mockImplementation((_fd, _buffer, _offset, length: number) => length);
    io.readSync.mockImplementation((_fd, buffer: Buffer, offset: number, limit: number) => {
      const part = received.shift();
      if (part instanceof Error) throw part;
      if (!part) throw new Error('unexpected read');
      expect(part.length).toBeLessThanOrEqual(limit);
      return part.copy(buffer, offset);
    });
  });

  it.each(['prefix', 'body'] as const)('discards a late response after a timeout in the %s', async (part) => {
    const { dispatchOwnerSession } = await import('../../src/rust-front/owner-sessions.js');
    reply(received, { outcome: 'old' });
    const index = part === 'prefix' ? 0 : 1;
    const bytes = received[index] as Buffer;
    received.splice(index, 1, bytes.subarray(0, 2), timedOut(), bytes.subarray(2));

    expect(() => dispatchOwnerSession('owner', request)).toThrow('Owner session channel unavailable');
    expect(io.closeSync).not.toHaveBeenCalled();
    expect(io.writeSync).toHaveBeenCalledTimes(2);

    reply(received, { outcome: 'fresh' });
    expect(dispatchOwnerSession('owner', request)).toEqual({ outcome: 'fresh' });
    expect(io.writeSync).toHaveBeenCalledTimes(4);
    expect(received).toHaveLength(0);
  });

  it('resumes interrupted reads and writes without repeating any bytes', async () => {
    const { dispatchOwnerSession } = await import('../../src/rust-front/owner-sessions.js');
    const interrupted = () => Object.assign(new Error('interrupted system call'), { code: 'EINTR' });
    reply(received, { outcome: 'current' });
    const [prefix, body] = received as Buffer[];
    received.splice(0, 2, interrupted(), prefix, body.subarray(0, 2), interrupted(), body.subarray(2));
    io.writeSync
      .mockReturnValueOnce(2)
      .mockImplementationOnce(() => { throw interrupted(); });

    expect(dispatchOwnerSession('owner', request)).toEqual({ outcome: 'current' });
    expect(io.writeSync.mock.calls.map(([, , offset, length]) => [offset, length]).slice(0, 3))
      .toEqual([[0, 4], [2, 2], [2, 2]]);
    expect(io.writeSync).toHaveBeenCalledTimes(4);
    expect(io.closeSync).not.toHaveBeenCalled();
    expect(received).toHaveLength(0);
  });

  it('rejects a complete out-of-contract reply and leaves the next exchange usable', async () => {
    const { dispatchOwnerSession } = await import('../../src/rust-front/owner-sessions.js');
    reply(received, 'x'.repeat(20_000));
    reply(received, { outcome: 'fresh' });

    expect(() => dispatchOwnerSession('owner', request)).toThrow('Invalid owner session reply size');
    expect(dispatchOwnerSession('owner', request)).toEqual({ outcome: 'fresh' });
    expect(io.closeSync).not.toHaveBeenCalled();
  });

  it('closes on an invalid transport length before writing any further requests', async () => {
    const { dispatchOwnerSession } = await import('../../src/rust-front/owner-sessions.js');
    received.push(Buffer.from([0, 2, 0, 0]));

    expect(() => dispatchOwnerSession('owner', request)).toThrow('Owner session channel unavailable');
    expect(() => dispatchOwnerSession('owner', request)).toThrow('Owner session channel unavailable');
    expect(io.closeSync).toHaveBeenCalledOnce();
    expect(io.writeSync).toHaveBeenCalledTimes(2);
  });
});
