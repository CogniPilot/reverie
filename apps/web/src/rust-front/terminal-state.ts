/**
 * The terminal owner's published state: what the console reads of the Rust owner's memory without asking
 * (`reverie_contracts::terminal_lane_v1::State`, descriptor 8).
 *
 * The owner writes its state into a file both processes hold, before it answers or announces the change. A read here
 * is a positioned read of that file: no request, no wake-up of the owner and no wait for it, so it costs about as
 * much as reading a field and stays that cheap however busy the host is. The file starts with a header naming the
 * current document: its sequence, its length and which of two slots holds it. The reader takes the header, the
 * document and the header again, and reads once more if the header changed meanwhile.
 *
 * The decoded document is kept with its sequence, and every read still takes the header from the owner: a read
 * returns the kept document only while the owner's own sequence says it is the current one. This is not a copy the
 * console could act on after the owner moved on.
 */
import { readSync } from 'node:fs';
import { TerminalLaneFault } from './terminal-lane-fault.js';

const FD = 8;
const VERSION = 1;
const HEADER = 24;
const MAX_DOCUMENT = 16 * 1024 * 1024;
const SLOTS = [4096, 4096 + MAX_DOCUMENT] as const;
const MARK = Buffer.from('7265766572696531', 'hex');
/** A header replaced under a read is read again. The owner publishes far more slowly than this many reads take. */
const ATTEMPTS = 64;
const MAX_SAFE = Number.MAX_SAFE_INTEGER;

/** Positioned reads of the published file: `length` bytes at `position` into the start of `buffer`. */
export interface TerminalStateFile {
  read(buffer: Buffer, length: number, position: number): number;
}

/** The front's own child: the read-only descriptor it inherited. */
const inherited: TerminalStateFile = {
  read: (buffer, length, position) => readSync(FD, buffer, 0, length, position),
};
let file = inherited;
let kept: { sequence: Buffer; state: OwnerState } | undefined;

/**
 * Read the published state through `next` instead of the inherited descriptor. A server that runs outside the
 * front's own child process has no fd 8: a test that keeps the server in its own process opens the file of the
 * front's child (test/helpers/front.ts). The returned function puts the inherited descriptor back.
 */
export function useTerminalStateFile(next: TerminalStateFile): () => void {
  file = next;
  kept = undefined;
  return () => {
    if (file !== next) return;
    file = inherited;
    kept = undefined;
  };
}

export function terminalStateInFront(): boolean {
  return process.env.REVERIE_FRONT_CHILD === '1' && process.env.REVERIE_FRONT_TERMINAL_STATE === '1';
}

/** One registered session as the owner publishes it. */
export interface OwnerMuxSession {
  sessionId: string;
  /** Advances whenever the pane behind the session is replaced. */
  generation: number;
  /** The generation at which this row was registered. A respawn keeps it. */
  born: number;
  /** The original inner launch, separate from the row used for console events. */
  readonly dockerPaneKey?: string;
  /** The visible properties in the order the console wrote them. */
  row: Record<string, unknown>;
}

/** The claim one create or respawn holds on a session id. */
export interface OwnerMuxMutation {
  sessionId: string;
  serial: number;
}

/** The exit tmux reported for a pane and how many reads in a row agreed on it. */
export interface OwnerPaneExit {
  muxName: string;
  status: number | null;
  signal: number | null;
  at: number;
  reads: number;
}

/** The mux registry as the owner holds it. */
export interface OwnerMux {
  sessions: OwnerMuxSession[];
  /** The claims that are still good. */
  mutations: OwnerMuxMutation[];
  exits: OwnerPaneExit[];
  /** The registrations the owner ended on its own account, most recent last. */
  ended: OwnerRegistration[];
  metadata: { resourceId: string; status: Record<string, unknown> };
}

/** One registration of one session. */
export interface OwnerRegistration {
  sessionId: string;
  generation: number;
}

/** What the owner holds for this console. */
export interface OwnerState {
  /** The owner's generation when it published. */
  generation: number;
  /** The interval of the statistics sampler this console started, when one is running. */
  samplingMs?: number;
  /** The mux registry, when the owner holds one. */
  mux?: OwnerMux;
}

const counter = (value: unknown, minimum: number): value is number =>
  typeof value === 'number' && Number.isInteger(value) && value >= minimum && value <= MAX_SAFE;

/** `value` as a plain object with exactly `keys`. */
function shaped(value: unknown, keys: readonly string[]): Record<string, unknown> | undefined {
  if (value === null || typeof value !== 'object' || Array.isArray(value)) return undefined;
  const found = Object.keys(value);
  return found.length === keys.length && keys.every((key) => Object.hasOwn(value, key))
    ? (value as Record<string, unknown>)
    : undefined;
}

/** Every item of `value` decoded, or undefined when it is no array or one item is not sound. */
function each<T>(value: unknown, decode: (item: unknown) => T | undefined): T[] | undefined {
  if (!Array.isArray(value)) return undefined;
  const items: T[] = [];
  for (const item of value) {
    const decoded = decode(item);
    if (decoded === undefined) return undefined;
    items.push(decoded);
  }
  return items;
}

const optional = (value: unknown): value is number | null => value === null || typeof value === 'number';

function session(value: unknown): OwnerMuxSession | undefined {
  const item = shaped(value, ['sessionId', 'generation', 'born', 'row']);
  const row = item && shaped(item.row, Object.keys(item.row ?? {}));
  if (!item || !row || typeof item.sessionId !== 'string' || row.sessionId !== item.sessionId) return undefined;
  if (!counter(item.generation, 1) || !counter(item.born, 1) || item.born > item.generation) return undefined;
  const key = row.dockerPaneKey;
  delete row.dockerPaneKey;
  return {
    sessionId: item.sessionId, generation: item.generation, born: item.born, row,
    ...(typeof key === 'string' ? { dockerPaneKey: key } : {}),
  };
}

function mutation(value: unknown): OwnerMuxMutation | undefined {
  const item = shaped(value, ['sessionId', 'serial']);
  if (!item || typeof item.sessionId !== 'string' || !counter(item.serial, 1)) return undefined;
  return { sessionId: item.sessionId, serial: item.serial };
}

function exit(value: unknown): OwnerPaneExit | undefined {
  const item = shaped(value, ['muxName', 'status', 'signal', 'at', 'reads']);
  if (!item || typeof item.muxName !== 'string' || !optional(item.status) || !optional(item.signal)) return undefined;
  if (typeof item.at !== 'number' || !counter(item.reads, 1)) return undefined;
  return { muxName: item.muxName, status: item.status, signal: item.signal, at: item.at, reads: item.reads };
}

function registration(value: unknown): OwnerRegistration | undefined {
  const item = shaped(value, ['sessionId', 'generation']);
  if (!item || typeof item.sessionId !== 'string' || !counter(item.generation, 1)) return undefined;
  return { sessionId: item.sessionId, generation: item.generation };
}

function mux(value: unknown): OwnerMux | undefined {
  const item = shaped(value, ['sessions', 'mutations', 'exits', 'ended', 'metadata']);
  const metadata = shaped(item?.metadata, ['resourceId', 'status']);
  const status = metadata && shaped(metadata.status, Object.keys(metadata.status ?? {}));
  const sessions = each(item?.sessions, session);
  const mutations = each(item?.mutations, mutation);
  const exits = each(item?.exits, exit);
  const ended = each(item?.ended, registration);
  if (!sessions || !mutations || !exits || !ended || !metadata || !status || typeof metadata.resourceId !== 'string')
    return undefined;
  return { sessions, mutations, exits, ended, metadata: { resourceId: metadata.resourceId, status } };
}

function decode(document: Buffer): OwnerState | undefined {
  let parsed: unknown;
  try {
    parsed = JSON.parse(new TextDecoder('utf-8', { fatal: true }).decode(document));
  } catch {
    return undefined;
  }
  if (parsed === null || typeof parsed !== 'object' || Array.isArray(parsed)) return undefined;
  const { version, generation, sampling, mux: registry, ...unknown } = parsed as Record<string, unknown>;
  if (version !== VERSION || !counter(generation, 1) || Object.keys(unknown).length > 0) return undefined;
  if (!(sampling === null || counter(sampling, 1))) return undefined;
  const state: OwnerState = sampling === null ? { generation } : { generation, samplingMs: sampling };
  if (registry === undefined) return state;
  const decoded = mux(registry);
  return decoded ? { ...state, mux: decoded } : undefined;
}

const header = Buffer.alloc(HEADER);
const again = Buffer.alloc(HEADER);

/**
 * The owner's state as it is published now. Throws a 503 `TerminalLaneFault` when there is no front, when the owner
 * has published nothing it could describe, or when the file is not one this console can read.
 */
export function terminalState(): OwnerState {
  if (!terminalStateInFront()) throw unavailable();
  try {
    for (let attempt = 0; attempt < ATTEMPTS; attempt++) {
      if (file.read(header, HEADER, 0) !== HEADER) break;
      if (!header.subarray(16).equals(MARK)) break;
      if (kept && header.subarray(0, 8).equals(kept.sequence)) return kept.state;
      const length = header.readUInt32BE(8);
      const slot = header.readUInt32BE(12);
      if (length < 1 || length > MAX_DOCUMENT || slot > 1) {
        // Nothing published, or a header caught between two publications. Only a second look can tell.
        if (file.read(again, HEADER, 0) === HEADER && again.equals(header)) break;
        continue;
      }
      const document = Buffer.allocUnsafe(length);
      if (file.read(document, length, SLOTS[slot]) !== length) continue;
      if (file.read(again, HEADER, 0) !== HEADER || !again.equals(header)) continue;
      const state = decode(document);
      if (!state) break;
      kept = { sequence: Buffer.from(header.subarray(0, 8)), state };
      return state;
    }
  } catch {
    // The descriptor is not the published state.
  }
  kept = undefined;
  throw unavailable();
}

function unavailable(): TerminalLaneFault {
  return new TerminalLaneFault(503, 'Office terminals are unavailable');
}
