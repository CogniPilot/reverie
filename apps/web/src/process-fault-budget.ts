/**
 * @fileoverview When an uncaught error is a reason for the web server to end its own process.
 *
 * The long-lived web server logs an uncaught exception or unhandled rejection and keeps running: one feature's fault
 * must not end the office (SPEC_0012, "Degrade, never die"). Timer and interval callbacks are guarded where they are
 * set (utils/guarded-callback.ts), so what still arrives here comes from an event handler or a callback nothing
 * guarded.
 *
 * The process ends only when one source of error repeats at a rate that shows the process itself is broken:
 * `repeats` errors from the same source within `windowMs`. With the limits below that is one error a second, from one
 * place, for a whole minute. No timer of the office fires that often and they are guarded anyway, so such a rate comes
 * only from a fault that every event hits (a handler on a stream that errors on each read, a native resource that is
 * gone): a state a fresh process clears and this one does not. Errors from different sources never add up, so a few
 * unrelated faults, however close together, never end the office. Before 2026-11, five errors of any kind within a
 * minute ended it.
 *
 * A source is where the error was raised: its name and the first frame of its stack, which stays the same when only
 * the message differs (an id, a path). An error without a stack is known by its name and message.
 *
 * @module process-fault-budget
 */

import { writeFileSync } from 'node:fs';

export interface ProcessFaultLimits {
  /** Errors from one source that end the process when they all fall within `windowMs`. */
  readonly repeats: number;
  readonly windowMs: number;
}

export const PROCESS_FAULT_LIMITS: ProcessFaultLimits = { repeats: 60, windowMs: 60_000 };

/** Sources remembered at once; the oldest is dropped past this, so a stream of distinct errors stays bounded. */
const MAX_SOURCES = 256;

function stackFrame(stack: string): string | undefined {
  return stack
    .split('\n')
    .map((line) => line.trim())
    .find((line) => line.startsWith('at '));
}

/** Where an error was raised, as one short line. */
export function faultSource(error: unknown): string {
  if (error instanceof Error) {
    const frame = error.stack ? stackFrame(error.stack) : undefined;
    return frame ? `${error.name} ${frame}` : `${error.name}: ${error.message.slice(0, 200)}`;
  }
  let text: string;
  try {
    text = String(error);
  } catch {
    text = 'unprintable';
  }
  return `${typeof error}: ${text.slice(0, 200)}`;
}

/** The verdict on one more uncaught error. `exit` carries what is recorded before the process ends. */
export type ProcessFaultVerdict =
  | { readonly exit: false; readonly source: string; readonly count: number }
  | { readonly exit: true; readonly source: string; readonly count: number; readonly reason: string };

export class ProcessFaultBudget {
  readonly #seen = new Map<string, number[]>();

  constructor(private readonly limits: ProcessFaultLimits = PROCESS_FAULT_LIMITS) {}

  /** Count one uncaught error at `now` and say whether the process should end because of it. */
  note(error: unknown, now: number): ProcessFaultVerdict {
    const source = faultSource(error);
    const since = now - this.limits.windowMs;
    const times = (this.#seen.get(source) ?? []).filter((at) => at > since);
    times.push(now);
    // Refreshing the entry keeps the map in least-recently-seen order for the bound below.
    this.#seen.delete(source);
    this.#seen.set(source, times);
    while (this.#seen.size > MAX_SOURCES) this.#seen.delete(this.#seen.keys().next().value!);
    const count = times.length;
    if (count < this.limits.repeats) return { exit: false, source, count };
    const seconds = Math.round(this.limits.windowMs / 1000);
    return {
      exit: true,
      source,
      count,
      reason: `the same uncaught error was raised ${count} times within ${seconds} s at ${source}`,
    };
  }
}

/**
 * Write why the process is about to end, so the reason outlives it: the log may rotate or be lost with the container.
 * Synchronous, because the exit follows at once. A record that cannot be written is only logged.
 */
export function recordFaultExit(
  file: string,
  verdict: ProcessFaultVerdict & { exit: true },
  error: unknown,
  now: number
): void {
  const detail = error instanceof Error ? (error.stack ?? error.message) : faultSource(error);
  const record = {
    at: new Date(now).toISOString(),
    reason: verdict.reason,
    source: verdict.source,
    count: verdict.count,
    error: detail.slice(0, 4000),
  };
  try {
    writeFileSync(file, JSON.stringify(record, null, 2) + '\n', { mode: 0o600 });
  } catch (cause) {
    console.error(`[FATAL] could not record the reason for the exit in ${file}:`, cause);
  }
}
