/** Synchronous application adapter for the installed front's private descriptor. */
import { closeSync, readSync, writeSync } from 'node:fs';
import { z } from 'zod';
import { officeRouteActionReceipt, type BrowserRouteObservation } from '../owner-auth/route-policy.js';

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
  return dispatch({ scope, request });
}

export function ownerIdentityInFront(): boolean {
  return ownerSessionsInFront() && process.env.REVERIE_FRONT_OWNER_IDENTITY === '1';
}

interface OfficeIdentityQuery {
  token: string | undefined;
  mixedIdentity: boolean;
  crossSite: boolean;
  blockedScopes: string[];
  primaryName?: string;
  primaryAvatar?: string;
}

const person = z.object({
  id: z.string(), username: z.string(), name: z.string(),
  role: z.enum(['owner', 'limited']), primary: z.boolean(), avatar: z.string().optional(),
});

const IdentityReceipt = z.union([
  z.object({
    status: z.literal(200),
    data: z.object({ person }),
  }),
  z.object({ status: z.union([z.literal(401), z.literal(403), z.literal(503)]), error: z.string() }),
]);

export function dispatchOfficeIdentity(identity: OfficeIdentityQuery): z.infer<typeof IdentityReceipt> {
  return IdentityReceipt.parse(dispatch({ identity }));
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

const LogoutReceipt = z.discriminatedUnion('outcome', [
  z.object({ outcome: z.literal('crossOrigin') }),
  z.object({ outcome: z.literal('revoked'), scopes: z.array(z.string()).max(25) }),
]);
export function revokeOfficeBrowser(token: string, sameOrigin: boolean) {
  return LogoutReceipt.parse(dispatch({ logout: { token, sameOrigin } }));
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

function dispatch(message: object): unknown {
  if (failed) throw new Error('Owner session channel unavailable');
  const body = Buffer.from(JSON.stringify({ version: 1, ...message }));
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
