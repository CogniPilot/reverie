/** Optional, read-only observations of the existing Docker viewer path. A
 * checkpoint says only that the check was reached. It cannot authorize an
 * attach, acknowledge input or release a pending attempt. */
import { createHash } from 'node:crypto';
import { debuglog } from 'node:util';

const debug = debuglog('reverie-viewer');
export const viewerChecks = [
  'begin', 'missing-subject', 'binding', 'move', 'provider', 'session', 'pane-issuance',
  'descriptor', 'proof', 'liveness', 'outer', 'client-attach', 'census', 'publication',
] as const;

export function viewerDiagnosticKey(sessionId: string): string {
  return createHash('sha256').update(sessionId).digest('hex');
}

export function traceViewerCheck(sessionId: string, check: (typeof viewerChecks)[number]): void {
  if (!debug.enabled) return;
  try {
    debug('%s %s', viewerDiagnosticKey(sessionId), check);
  } catch {
    // Diagnostic output must never interrupt the original operation.
  }
}
