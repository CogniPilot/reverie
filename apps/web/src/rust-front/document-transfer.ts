/** Chunk complete requests and answers over the existing private lane. */
import { terminalReads } from './terminal-reads.js';
import { TerminalLaneFault } from './terminal-lane-fault.js';

const PART_UNITS = 4096;

export const units = (text: string): number[] => Array.from({ length: text.length }, (_, i) => text.charCodeAt(i));

export function textFromUnits(value: unknown): string {
  if (!Array.isArray(value) || value.some((unit) => typeof unit !== 'number' || !Number.isInteger(unit) || unit < 0 || unit > 0xffff))
    throw new Error('Invalid terminal UTF-16 text');
  const checked = value as number[];
  const parts: string[] = [];
  for (let offset = 0; offset < checked.length; offset += PART_UNITS)
    parts.push(String.fromCharCode(...checked.slice(offset, offset + PART_UNITS)));
  return parts.join('');
}

function object(value: unknown): Record<string, unknown> {
  if (value === null || typeof value !== 'object' || Array.isArray(value)) throw new Error('Invalid terminal document reply');
  return value as Record<string, unknown>;
}

function integer(value: unknown, minimum = 0): number {
  if (typeof value !== 'number' || !Number.isSafeInteger(value) || value < minimum)
    throw new Error('Invalid terminal document counter');
  return value;
}

function outcome(channel: DocumentChannel, value: unknown): Record<string, unknown> {
  const reply = object(value);
  return object(object(reply[channel]).outcome);
}

export type DocumentChannel = 'runSummaries' | 'sessionDialogs' | 'sessionPane' | 'sessionGraph';
export type AsyncDocumentWire = (request: Record<string, unknown>) => Promise<unknown>;
type Step = Record<string, unknown>;

function* document<T>(request: unknown, validate?: (reply: unknown) => T): Generator<Step, T, Record<string, unknown>> {
  const text = JSON.stringify(request);
  const created = yield { kind: 'begin', units: text.length };
  if (created.kind !== 'upload') throw new Error('Invalid terminal document upload');
  const handle = integer(created.handle, 1);
  let accepted = false;
  try {
    for (let offset = 0; offset < text.length; offset += PART_UNITS) {
      const part = units(text.slice(offset, offset + PART_UNITS));
      const appended = yield { kind: 'append', handle, offset, units: part };
      if (appended.kind !== 'appended' || appended.units !== offset + part.length)
        throw new Error('Invalid terminal document acknowledgement');
    }
    let committed: Record<string, unknown>;
    try { committed = yield { kind: 'commit', handle }; }
    catch (error) {
      if (!(error instanceof TerminalLaneFault) || !error.outcomeUnknown) throw error;
      // Read the result of the original commit; never execute that commit again.
      try { committed = yield { kind: 'inspect', handle }; }
      catch { throw error; }
    }
    if (committed.kind !== 'download' || committed.handle !== handle) throw new Error('Invalid terminal document download');
    const length = integer(committed.units);
    const parts: string[] = [];
    for (let offset = 0; offset < length; offset += PART_UNITS) {
      const reply = yield { kind: 'part', handle, offset };
      if (
        reply.kind !== 'part' ||
        !Array.isArray(reply.units) ||
        reply.units.length !== Math.min(PART_UNITS, length - offset) ||
        reply.units.some((unit) => typeof unit !== 'number' || !Number.isInteger(unit) || unit < 0 || unit > 65535)
      ) {
        throw new Error('Invalid terminal document part');
      }
      parts.push(String.fromCharCode(...reply.units));
    }
    const reply: unknown = JSON.parse(parts.join(''));
    if (reply !== null && typeof reply === 'object' && 'failure' in reply) {
      throw new Error(String(reply.failure));
    }
    const result = validate ? validate(reply) : reply as T;
    accepted = true;
    return result;
  } finally {
    try { yield { kind: 'release', handle, accepted }; }
    catch { /* The front retains uncertain state until its original lane owner ends. */ }
  }
}

export function documentCall<T = unknown>(channel: DocumentChannel, request: unknown, validate?: (reply: unknown) => T): T {
  const flow = document(request, validate);
  let step = flow.next();
  while (!step.done) {
    let reply: Record<string, unknown>;
    try { reply = outcome(channel, terminalReads().request({ [channel]: { request: step.value } })); }
    catch (error) { step = flow.throw(error); continue; }
    step = flow.next(reply);
  }
  return step.value;
}

export async function documentCallAsync<T = unknown>(channel: DocumentChannel, request: unknown, send: AsyncDocumentWire, validate?: (reply: unknown) => T): Promise<T> {
  const flow = document(request, validate);
  let step = flow.next();
  while (!step.done) {
    let reply: Record<string, unknown>;
    try { reply = outcome(channel, await send(step.value)); }
    catch (error) { step = flow.throw(error); continue; }
    step = flow.next(reply);
  }
  return step.value;
}

export function documentField(channel: DocumentChannel, request: unknown, key: string): unknown {
  return documentCall(channel, request, (value) => {
    const reply = object(value);
    if (Object.keys(reply).length !== 1 || !Object.hasOwn(reply, key)) throw new Error('Invalid terminal document result');
    return reply[key];
  });
}
export function documentHandle(value: unknown): number { return integer(value, 1); }
