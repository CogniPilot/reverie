/** Fixed packaged Node fallback of reverie-worker-client-entry. Also read by the
 * source-only hosted receipt checker, which cannot load product dependencies. */
const bin = '/opt/reverie-worker-client/bin';
export const planOfficeClientNode = `${bin}/node` as const;
export function planOfficeForceChildArgs(args: readonly string[]) {
  return [planOfficeClientNode, '--no-global-search-paths', bin + '/reverie.mjs', ...args];
}
