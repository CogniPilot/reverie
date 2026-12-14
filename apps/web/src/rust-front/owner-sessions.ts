/** Synchronous application adapter for the installed front's private descriptor. */
import { closeSync, readSync, writeSync } from 'node:fs';

const FD = 4;
const MAX_FRAME = 16 * 1024 + 128;
let failed = false;

function writeAll(buffer: Buffer): void {
  let offset = 0;
  while (offset < buffer.length) {
    const n = writeSync(FD, buffer, offset, buffer.length - offset);
    if (n === 0) throw new Error('Owner session channel closed');
    offset += n;
  }
}

function readExact(length: number): Buffer {
  const buffer = Buffer.alloc(length);
  let offset = 0;
  while (offset < length) {
    const n = readSync(FD, buffer, offset, length - offset, null);
    if (n === 0) throw new Error('Owner session channel closed');
    offset += n;
  }
  return buffer;
}

export function ownerSessionsInFront(): boolean {
  return process.env.REVERIE_FRONT_CHILD === '1' && process.env.REVERIE_FRONT_OWNER_SESSIONS === '1';
}

export function dispatchOwnerSession(scope: string, request: object): unknown {
  if (failed) throw new Error('Owner session channel unavailable');
  const body = Buffer.from(JSON.stringify({ version: 1, scope, request }));
  if (!body.length || body.length > MAX_FRAME) throw new Error('Invalid owner session request size');
  const prefix = Buffer.alloc(4);
  prefix.writeUInt32BE(body.length);
  try {
    writeAll(prefix);
    writeAll(body);
    const size = readExact(4).readUInt32BE();
    if (!size || size > MAX_FRAME) throw new Error('Invalid owner session reply size');
    return JSON.parse(readExact(size).toString('utf8')) as unknown;
  } catch {
    // Once a frame is incomplete, the stream cannot be used for another request.
    failed = true;
    try { closeSync(FD); } catch { /* The descriptor already disappeared. */ }
    throw new Error('Owner session channel unavailable');
  }
}
