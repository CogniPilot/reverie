/** Synchronous application adapter for the installed front's private descriptor. */
import { closeSync, readSync, writeSync } from 'node:fs';
import { z } from 'zod';
import { deviceList } from '../owner-auth/native-device.js';
import { officeRouteActionReceipt, type BrowserRouteObservation } from '../owner-auth/route-policy.js';

const FD = 4;
const MAX_FRAME = 16 * 1024 + 128;
const MAX_ACCOUNT_READ_REPLY = 64 * 1024;

/**
 * The bytes of the front's session lane. A read blocks until at least one byte arrives; it returns 0 once the lane
 * has closed and throws an error whose code is EAGAIN when the front has not replied within the lane's deadline.
 */
export interface SessionWire {
  read(buffer: Buffer, offset: number, length: number): number;
  write(buffer: Buffer, offset: number, length: number): number;
  close(): void;
}

/** The front's own child: the descriptor it inherited, whose socket carries the deadline. */
const inherited: SessionWire = {
  read: (buffer, offset, length) => readSync(FD, buffer, offset, length, null),
  write: (buffer, offset, length) => writeSync(FD, buffer, offset, length),
  close: () => closeSync(FD),
};
let wire = inherited;
let failed = false;
let pending: PendingReply | undefined;
let reportedReadTimeout = false;

interface PendingReply {
  buffer: Buffer;
  offset: number;
  phase: 'length' | 'body';
}

// The socket deadline makes these syscalls interruptible when a child exits.
// EINTR reports no byte progress, so resume at the same offset.
function retryInterrupted(operation: () => number): number {
  for (;;) {
    try {
      return operation();
    } catch (error) {
      if (!(error instanceof Error && 'code' in error && error.code === 'EINTR')) throw error;
    }
  }
}

function writeAll(buffer: Buffer): void {
  let offset = 0;
  while (offset < buffer.length) {
    const n = retryInterrupted(() => wire.write(buffer, offset, buffer.length - offset));
    if (n === 0) throw new Error('Owner session channel closed');
    offset += n;
  }
}

function readPart(reply: PendingReply): void {
  while (reply.offset < reply.buffer.length) {
    const n = retryInterrupted(() => wire.read(reply.buffer, reply.offset, reply.buffer.length - reply.offset));
    if (n === 0) throw new Error('Owner session channel closed');
    reply.offset += n;
  }
}

function readReply(reply: PendingReply): Buffer {
  try {
    if (reply.phase === 'length') {
      readPart(reply);
      const size = reply.buffer.readUInt32BE();
      if (!size || size > MAX_ACCOUNT_READ_REPLY) throw new Error('Invalid owner session frame size');
      reply.buffer = Buffer.alloc(size);
      reply.offset = 0;
      reply.phase = 'body';
    }
    readPart(reply);
  } catch (error) {
    // The socket's receive timeout reports EAGAIN. Resume at the byte already
    // reached and discard that response before another request is sent.
    if (error instanceof Error && 'code' in error && error.code === 'EAGAIN') {
      if (!reportedReadTimeout) {
        reportedReadTimeout = true;
        console.warn('reverie: private owner session reply timed out (%s)', reply.phase);
      }
      throw new Error('Owner session channel unavailable');
    }
    throw failChannel('read');
  }
  pending = undefined;
  return reply.buffer;
}

function failChannel(phase: 'read' | 'write'): Error {
  failed = true;
  pending = undefined;
  try { wire.close(); } catch { /* The descriptor already disappeared. */ }
  console.error('reverie: private owner session channel failed (%s)', phase);
  return new Error('Owner session channel unavailable');
}

/**
 * Reach the front's session lane through `next` instead of the inherited descriptor, with a fresh lane state. A
 * server that runs outside the front's own child process has no fd 4: a test that keeps the server in its own
 * process relays the lane (test/helpers/front.ts). The returned function puts the inherited descriptor back.
 */
export function useOwnerSessionWire(next: SessionWire): () => void {
  const fresh = (selected: SessionWire) => {
    wire = selected;
    failed = false;
    pending = undefined;
    reportedReadTimeout = false;
  };
  fresh(next);
  return () => {
    if (wire === next) fresh(inherited);
  };
}

export function ownerSessionsInFront(): boolean {
  return process.env.REVERIE_FRONT_CHILD === '1' && process.env.REVERIE_FRONT_OWNER_SESSIONS === '1';
}

export function dispatchOwnerSession(scope: string, request: object): unknown {
  return dispatch({ scope, request });
}

export function ownerIdentityInFront(): boolean {
  return ownerSessionsInFront() && process.env.REVERIE_FRONT_OWNER_IDENTITY === '1';
}

const accessChangeReceipt = z.strictObject({ outcome: z.literal('applied') });
export function changeOfficeBrowserAccess(scope: string, active: boolean): void {
  accessChangeReceipt.parse(dispatch({ accessChange: { scope, active } }));
}

const person = z.object({
  id: z.string(), username: z.string(), name: z.string(),
  role: z.enum(['owner', 'limited']), primary: z.boolean(), avatar: z.string().optional(),
});

const accountStatus = z.strictObject({
  configured: z.boolean(), setupAvailable: z.boolean(), signedIn: z.boolean(),
  policy: z.enum(['off', 'log', 'enforce']), username: z.string().optional(), mustChange: z.boolean().optional(),
  twoFactor: z.boolean().optional(), recoveryCodesLeft: z.number().int().nonnegative().optional(),
  devices: deviceList.shape.devices.optional(), identity: person.optional(),
});

export type AccountStatus = z.infer<typeof accountStatus>;
export type AccountDevices = z.infer<typeof deviceList>;
const readError = z.strictObject({ status: z.union([z.literal(401), z.literal(403), z.literal(503)]), error: z.string() });
const statusRead = z.union([z.strictObject({ status: z.literal(200), data: accountStatus }), readError]);

/** The account flags a signed-out caller sees, which say whether first setup is open. */
export function dispatchPublicAccountStatus(blockedScopes: string[]) {
  return statusRead.parse(dispatch(
    { accountRead: { mixedIdentity: false, crossSite: false, blockedScopes, view: 'status' } }, MAX_ACCOUNT_READ_REPLY,
  ));
}

export type OfficeBrowserView = 'session' | { identity: { name?: string; avatar?: string } } | { admission: BrowserRouteObservation };

const BrowserReceipt = z.discriminatedUnion('outcome', [
  z.object({ outcome: z.literal('absent') }),
  z.object({ outcome: z.literal('unavailable') }),
  z.object({
    outcome: z.literal('current'), id: z.string(), role: z.enum(['owner', 'limited']), restricted: z.boolean(),
    person: person.optional(), limited: officeRouteActionReceipt.optional(),
  }),
]);

export function dispatchOfficeBrowser(token: string, blockedScopes: string[], touch: boolean, view: OfficeBrowserView) {
  return BrowserReceipt.parse(dispatch({ browser: { token, blockedScopes, touch, view } }));
}

const BrowserStreamReceipt = z.discriminatedUnion('outcome', [
  z.object({ outcome: z.literal('tracked'), lease: z.string() }),
  z.object({ outcome: z.literal('released') }),
  z.object({ outcome: z.literal('refused') }),
  z.object({ outcome: z.literal('unavailable') }),
]);
export function trackOfficeBrowserStream(token: string, connection: bigint, blockedScopes: string[], response: boolean) {
  return BrowserStreamReceipt.parse(dispatch({ track: { token, connection: connection.toString(), blockedScopes, response } }));
}

export function releaseOfficeBrowserResponse(connection: bigint, lease: string): void {
  const receipt = BrowserStreamReceipt.parse(dispatch({ release: { connection: connection.toString(), lease } }));
  if (receipt.outcome !== 'released') throw new Error('Office browser response lease unavailable');
}

function dispatch(message: object, replyLimit = MAX_FRAME): unknown {
  if (failed) throw new Error('Owner session channel unavailable');
  const body = Buffer.from(JSON.stringify({ version: 1, ...message }));
  if (!body.length || body.length > MAX_FRAME) throw new Error('Invalid owner session request size');
  const prefix = Buffer.alloc(4);
  prefix.writeUInt32BE(body.length);
  if (pending) readReply(pending);
  try {
    writeAll(prefix);
    writeAll(body);
  } catch {
    throw failChannel('write');
  }
  pending = { buffer: Buffer.alloc(4), offset: 0, phase: 'length' };
  const reply = readReply(pending);
  if (reply.length > replyLimit) throw new Error('Invalid owner session reply size');
  try {
    return JSON.parse(reply.toString('utf8')) as unknown;
  } catch {
    throw new Error('Invalid owner session reply encoding');
  }
}
