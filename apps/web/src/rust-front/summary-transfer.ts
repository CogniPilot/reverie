/** Chunk complete run-summary requests and answers over the existing private lane. */
import { terminalReads } from './terminal-reads.js';

const PART_UNITS = 4096;

export const units = (text: string): number[] => Array.from({ length: text.length }, (_, i) => text.charCodeAt(i));

export function scalar(value: number): number[] {
  const bytes = Buffer.allocUnsafe(8);
  bytes.writeDoubleLE(value);
  return Array.from(bytes);
}

function object(value: unknown): Record<string, unknown> {
  if (value === null || typeof value !== 'object' || Array.isArray(value)) throw new Error('Invalid run-summary reply');
  return value as Record<string, unknown>;
}

function integer(value: unknown, minimum = 0): number {
  if (typeof value !== 'number' || !Number.isSafeInteger(value) || value < minimum)
    throw new Error('Invalid run-summary counter');
  return value;
}

function transfer(kind: string, request: Record<string, unknown> = {}): Record<string, unknown> {
  const reply = object(terminalReads().request({ runSummaries: { request: { kind, ...request } } }));
  return object(object(reply.runSummaries).outcome);
}

function release(handle: number, accepted: boolean): void {
  try {
    transfer('release', { handle, accepted });
  } catch {
    /* The front retains uncertain state until its original lane owner ends. */
  }
}

export function summaryCall(request: unknown): unknown {
  const text = JSON.stringify(request);
  const created = transfer('begin', { units: text.length });
  if (created.kind !== 'upload') throw new Error('Invalid run-summary upload');
  const handle = integer(created.handle, 1);
  let accepted = false;
  try {
    for (let offset = 0; offset < text.length; offset += PART_UNITS) {
      const part = units(text.slice(offset, offset + PART_UNITS));
      const appended = transfer('append', { handle, offset, units: part });
      if (appended.kind !== 'appended' || appended.units !== offset + part.length)
        throw new Error('Invalid run-summary acknowledgement');
    }
    const committed = transfer('commit', { handle });
    if (committed.kind !== 'download' || committed.handle !== handle) throw new Error('Invalid run-summary download');
    const length = integer(committed.units);
    const parts: string[] = [];
    for (let offset = 0; offset < length; offset += PART_UNITS) {
      const reply = transfer('part', { handle, offset });
      if (
        reply.kind !== 'part' ||
        !Array.isArray(reply.units) ||
        reply.units.length !== Math.min(PART_UNITS, length - offset) ||
        reply.units.some((unit) => typeof unit !== 'number' || !Number.isInteger(unit) || unit < 0 || unit > 65535)
      ) {
        throw new Error('Invalid run-summary part');
      }
      parts.push(String.fromCharCode(...reply.units));
    }
    const reply: unknown = JSON.parse(parts.join(''));
    if (reply !== null && typeof reply === 'object' && 'failure' in reply) {
      throw new Error(String(reply.failure));
    }
    accepted = true;
    return reply;
  } finally {
    release(handle, accepted);
  }
}

export function summaryField(request: unknown, key: string): unknown {
  const reply = object(summaryCall(request));
  if (Object.keys(reply).length !== 1 || !Object.hasOwn(reply, key)) throw new Error('Invalid run-summary result');
  return reply[key];
}

export function summaryComplete(request: unknown): void {
  if (summaryCall(request) !== 'complete') throw new Error('Invalid run-summary completion');
}

export function summaryHandle(value: unknown): number {
  return integer(value, 1);
}
