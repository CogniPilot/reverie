/**
 * @fileoverview Reads GPU telemetry published by the GPU container runtime.
 *
 * The runtime writes a bounded JSON snapshot with the timestamp and GPU readings, or with no GPU and the reason
 * there is none (`unavailable`). Missing, stale, future-dated and malformed snapshots are no reading. A reading
 * that is not available says why (`reason`) wherever the office runs GPU telemetry at all, so that the console can
 * show the GPU as unavailable instead of leaving it out. The runtime's own state of its telemetry part
 * (`REVERIE_RUNTIME_STATUS_FILE`, see runtime-parts.ts) says why there is no reading while that part is failing.
 *
 * Where GPU telemetry runs in the model container (office-model-container.ts), the reading and the state of that
 * part are files the model container writes in the directory it shares with the office
 * (`REVERIE_MODEL_RUNTIME_STATUS_FILE`), and while the model container is not running the reason is that.
 */
import { describePartFailure, plainReason, readRuntimeParts } from './runtime-parts.js';
import { readBoundedFile } from './bounded-file.js';

/** The GPU runtime publishes every 15 seconds. Hide readings older than one minute. */
export const GPU_STALE_MS = 60_000;
/** A timestamp this far ahead of the clock cannot be trusted. */
const FUTURE_SLACK_MS = 60_000;
const MAX_FILE_BYTES = 64 * 1024;
const MAX_GPUS = 64;

/** What the route answers: numbers only, and why there are none. The publisher's GPU name and timestamp are used here but never passed on. */
export interface HostGpu {
  available: boolean;
  utilization: number | null;
  memoryUsedMb: number | null;
  memoryTotalMb: number | null;
  count: number;
  /** Why there is no reading. Present only while `available` is false and the office runs GPU telemetry. */
  reason?: string;
}

const NONE: HostGpu = { available: false, utilization: null, memoryUsedMb: null, memoryTotalMb: null, count: 0 };

function none(reason: string): HostGpu {
  return { ...NONE, reason };
}

/**
 * The container runtime sets the path when it starts the publisher. `holderDown` is why the model container that holds
 * the GPU is not running, while it is not.
 */
export async function readConfiguredGpu(
  env: Record<string, string | undefined> = process.env,
  now = Date.now(),
  holderDown?: string
): Promise<HostGpu> {
  const path = env.REVERIE_GPU_STATUS_FILE?.trim();
  if (!path) return NONE;
  if (holderDown) return none(plainReason(holderDown));
  const reading = await readHostGpu(path, now);
  if (reading.available) return reading;
  const variable = env.REVERIE_MODEL_RUNTIME_STATUS_FILE?.trim() ? 'REVERIE_MODEL_RUNTIME_STATUS_FILE' : undefined;
  const telemetry = (await readRuntimeParts(env, now, variable))?.telemetry;
  const failure = telemetry ? describePartFailure('GPU telemetry', telemetry) : undefined;
  return failure ? none(failure) : reading;
}

const finite = (v: unknown): number | null => (typeof v === 'number' && Number.isFinite(v) ? v : null);

/** Why a parsed document holds no usable reading, or the readings it holds. */
function readings(doc: Record<string, unknown>): Record<string, unknown>[] | string {
  const list = Array.isArray(doc.gpus) ? doc.gpus.slice(0, MAX_GPUS) : [doc];
  const gpus = list.filter(
    (g): g is Record<string, unknown> =>
      !!g && typeof g === 'object' && finite((g as Record<string, unknown>).utilization) !== null
  );
  if (gpus.length) return gpus;
  return typeof doc.unavailable === 'string' && doc.unavailable.trim()
    ? 'no GPU reading: ' + plainReason(doc.unavailable)
    : 'the GPU telemetry lists no GPU';
}

export async function readHostGpu(file: string, now = Date.now()): Promise<HostGpu> {
  const read = await readBoundedFile(file, MAX_FILE_BYTES);
  if (read === 'missing') return none('no GPU reading has been published yet');
  if (read === 'unreadable') return none('the GPU reading could not be read');
  let parsed: unknown;
  try {
    parsed = JSON.parse(read.text);
  } catch {
    return none('the GPU reading could not be read');
  }
  if (!parsed || typeof parsed !== 'object' || Array.isArray(parsed)) return none('the GPU reading could not be read');
  const doc = parsed as Record<string, unknown>;
  // The publisher's own time wins (seconds are accepted too); the file's modification time is the fallback.
  let at = finite(doc.updatedAt);
  if (at !== null && at < 1e11) at *= 1000;
  const updatedAt = at ?? read.mtimeMs;
  if (now - updatedAt > GPU_STALE_MS) return none('the last GPU reading is more than a minute old');
  if (updatedAt - now > FUTURE_SLACK_MS) return none('the GPU reading is dated in the future');
  const gpus = readings(doc);
  if (typeof gpus === 'string') return none(gpus);
  const sum = (key: string): number | null => {
    const values = gpus.map((g) => finite(g[key]));
    return values.every((v) => v !== null && v >= 0) ? (values as number[]).reduce((a, b) => a + b, 0) : null;
  };
  return {
    available: true,
    // The busiest GPU is the one that limits you.
    utilization: Math.max(0, Math.min(100, Math.max(...gpus.map((g) => finite(g.utilization) as number)))),
    memoryUsedMb: sum('memoryUsedMb'),
    memoryTotalMb: sum('memoryTotalMb'),
    count: gpus.length,
  };
}
