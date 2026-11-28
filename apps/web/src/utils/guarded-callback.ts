/**
 * @fileoverview Timer and interval callbacks that cannot end the process.
 *
 * An error thrown by a timer callback, or a promise it returns that rejects, is otherwise uncaught: it reaches the
 * process handlers in `index.ts`, and one feature's fault counts against the whole office. A guarded callback catches
 * both, logs them with the name of the loop they came from, and returns normally, so an interval keeps firing and
 * the next firing tries again.
 *
 * @module utils/guarded-callback
 */

/** One logged failure of a guarded callback. */
export type GuardedFailureLog = (source: string, error: unknown) => void;

function describeError(error: unknown): string {
  if (error instanceof Error) return error.stack ?? `${error.name}: ${error.message}`;
  try {
    return String(error);
  } catch {
    return 'an error that cannot be shown';
  }
}

const defaultLog: GuardedFailureLog = (source, error) => {
  try {
    console.error(`[timer] ${source} failed; it runs again at its next turn:`, describeError(error));
  } catch {
    // Logging must not turn a caught failure back into an uncaught one.
  }
};

/**
 * `callback`, run so that what it throws or rejects with is logged under `source` and goes no further.
 * The callback's own result is not returned: a timer has nobody to return it to.
 */
export function guardedCallback(
  source: string,
  callback: () => unknown,
  log: GuardedFailureLog = defaultLog
): () => void {
  return () => {
    let result: unknown;
    try {
      result = callback();
    } catch (error) {
      log(source, error);
      return;
    }
    if (result !== null && typeof result === 'object' && typeof (result as PromiseLike<unknown>).then === 'function') {
      Promise.resolve(result as PromiseLike<unknown>).catch((error: unknown) => log(source, error));
    }
  };
}
