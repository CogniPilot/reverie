/**
 * @fileoverview What the office container's runtime says of its optional parts.
 *
 * The container runtime (`crates/reverie-container-runtime/src/parts.rs`) supervises the model relay, GPU
 * telemetry and private access, starts each again with backoff while it fails, and publishes their state in a
 * private file whose path it passes as `REVERIE_RUNTIME_STATUS_FILE`. The container start supervises the local voice
 * services (`kokoro`, `speech`) the same way and publishes them in the same form as `REVERIE_VOICE_STATUS_FILE`
 * (`crates/reverie-container-runtime/src/bin/reverie-container-start/voice.rs`). None of them can end the office.
 * This reads both files; it is DATA for the console and decides nothing.
 */
import { z } from 'zod';
import { readBoundedFile } from './bounded-file.js';

const MAX_FILE_BYTES = 16 * 1024;
/** The longest reason passed on. */
const MAX_REASON = 300;
/** A failing part is written again at every attempt, at least every five minutes; a file older than this is not one the runtime keeps. */
const STALE_MS = 24 * 60 * 60_000;

const time = z.number().int().nonnegative();
export const RuntimePartSchema = z.discriminatedUnion('state', [
  z.object({ state: z.literal('starting') }),
  z.object({ state: z.literal('running'), since: time }),
  z.object({
    state: z.literal('failing'),
    reason: z.string().max(2000),
    failures: z.number().int().nonnegative(),
    nextTryAt: time,
    since: time,
  }),
  z.object({ state: z.literal('stopped') }),
]);
export type RuntimePart = z.infer<typeof RuntimePartSchema>;

const RuntimeStatusSchema = z.object({
  updatedAt: time,
  parts: z.record(z.string().max(40), RuntimePartSchema),
});

/**
 * The published parts, or undefined where the office has no such board or none can be read. By default the office's
 * own runtime board and the voice board are read together; `variable` names one other board to read alone: the model
 * container's (`REVERIE_MODEL_RUNTIME_STATUS_FILE`).
 */
export async function readRuntimeParts(
  env: Record<string, string | undefined> = process.env,
  now = Date.now(),
  variable = 'REVERIE_RUNTIME_STATUS_FILE'
): Promise<Readonly<Record<string, RuntimePart>> | undefined> {
  const files =
    variable === 'REVERIE_RUNTIME_STATUS_FILE'
      ? [env.REVERIE_RUNTIME_STATUS_FILE, env.REVERIE_VOICE_STATUS_FILE]
      : [env[variable]];
  const boards = await Promise.all(files.map((path) => readBoard(path, now)));
  const read = boards.filter((parts) => parts !== undefined);
  return read.length > 0 ? Object.assign({}, ...read) : undefined;
}

async function readBoard(
  file: string | undefined,
  now: number
): Promise<Readonly<Record<string, RuntimePart>> | undefined> {
  const path = file?.trim();
  if (!path?.startsWith('/')) return undefined;
  const read = await readBoundedFile(path, MAX_FILE_BYTES);
  if (typeof read === 'string') return undefined;
  try {
    const status = RuntimeStatusSchema.parse(JSON.parse(read.text));
    return now - status.updatedAt > STALE_MS ? undefined : status.parts;
  } catch {
    return undefined;
  }
}

/** A reason as it is passed on: one line of printable text, bounded. */
export function plainReason(text: string): string {
  // eslint-disable-next-line no-control-regex
  const line = text.replace(/[\u0000-\u001f\u007f]+/g, ' ').trim();
  return line.length > MAX_REASON ? line.slice(0, MAX_REASON - 1) + '…' : line;
}

function when(at: number): string {
  return new Date(at).toISOString().slice(11, 19) + ' UTC';
}

/** One sentence for a part that is failing, or undefined while it is not. */
export function describePartFailure(label: string, part: RuntimePart): string | undefined {
  if (part.state !== 'failing') return undefined;
  return plainReason(
    `${label} is not running (${part.reason}); the office starts it again at ${when(part.nextTryAt)}` +
      (part.failures > 1 ? `, after ${part.failures} failures in a row` : '')
  );
}
