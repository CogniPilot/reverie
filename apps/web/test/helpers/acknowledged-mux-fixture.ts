/** Canonical Session/Store acknowledgement for a synthetic physical mux port.
 * This supplies no writer, authority callback, receipt or provider readiness.
 * Command-construction acceptance uses the separate real-manager process fixture.
 */
import type { CreateSessionOptions, RespawnPaneOptions } from '../../src/mux-interface.js';

export async function acknowledgeMuxFixture(options: CreateSessionOptions | RespawnPaneOptions): Promise<void> {
  if (options.remote) throw new Error('Remote SSH sessions are retired');
  if (options.workerAttachOnly) {
    options.onViewerDispatch?.();
    return;
  }
  const issue = await prepareMuxFixture(options);
  options.onProviderDispatch?.();
  issue();
}

/** Stop at the writer acknowledgement so tests can distinguish claim from execution. */
export async function prepareMuxFixture(options: CreateSessionOptions | RespawnPaneOptions): Promise<() => void> {
  const publication = options.providerLaunch;
  const subject = options.providerSubject;
  if (!publication || !subject) throw new Error('Actual original Session publication required by mux fixture');
  const execution = Object.freeze({
    kind: 'mux' as const,
    sessionId: options.sessionId,
    owner: options.owner ?? null,
    mode: options.mode,
    cwd: options.workingDir,
    command: 'synthetic-physical-mux-port',
    environment: Object.freeze({ ...options.envOverrides }),
  });
  await publication.prepare(subject, execution);
  return () => publication.takeMuxDispatch(subject, execution);
}
