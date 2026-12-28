/** Fixed packaged Node fallback of reverie-worker-client-entry. Also read by the
 * source-only hosted receipt checker, which cannot load product dependencies. */
const bin = '/opt/reverie-worker-client/bin';
export const planOfficeClientNode = `${bin}/node` as const;
export function planOfficeForceChildArgs(args: readonly string[]) {
  return [planOfficeClientNode, '--no-global-search-paths', bin + '/reverie.mjs', ...args];
}

/** Closed combinations understood by the SDK exercise and its dependency-free receipt reader. */
export function planOfficeViewerProgress(status: {
  state?: unknown;
  reason?: unknown;
  attempts?: unknown;
  retryAfterMs?: unknown;
}) {
  if (status.state === 'connecting' && status.reason === 'in-progress') return 'connecting';
  if (status.attempts !== 0 || status.retryAfterMs !== 0) return undefined;
  if (status.state === 'connected' && status.reason === 'connected') return 'connected';
  if (status.state === 'blocked' && status.reason === 'not-attempted') return 'not-attempted';
  return undefined;
}
