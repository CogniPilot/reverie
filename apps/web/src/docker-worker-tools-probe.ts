/**
 * Connect the paired Office's scoped Docker commands to the Rust laptop tools probe.
 * Older worker images still need their installed Node-based presence program.
 */
import { DockerEmployeeContinuationError } from './docker-employee-continuation.js';
import type { DockerEngineCommand } from './docker-engine-command.js';
import { DOCKER_PROVIDER_VIEW_PROGRAM } from './docker-employee-provider-view-native.js';
import { nativeOffice } from './owner-auth/native-module.js';

/**
 * Runs inside the probe container, as the image's own node. `argv`: the presence program, then the tmux path. It
 * prints one line of JSON and exits 0 whatever it found; the office decides.
 */
export const DOCKER_WORKER_TOOLS_PROBE_PROGRAM = String.raw`
const { spawnSync } = require('node:child_process');
const [presenceProgram, tmuxProgram, session, operation] = process.argv.slice(1);
const options = { encoding: 'utf8', timeout: 10000, killSignal: 'SIGKILL', maxBuffer: 65536 };
const presence = spawnSync(process.execPath,
  ['--input-type=commonjs', '-e', presenceProgram, '--', 'presence', session, operation, 'none'], options);
const tmux = spawnSync(tmuxProgram, ['-V'], { ...options, env: {
  HOME: '/tmp', PATH: '/bin', LANG: 'C.UTF-8', LC_ALL: 'C.UTF-8',
  TERMINFO: '/opt/reverie-worker-tools/share/terminfo',
  TERMINFO_DIRS: '/opt/reverie-worker-tools/share/terminfo',
  LOCALE_ARCHIVE: '/opt/reverie-worker-tools/share/locale/locale-archive',
} });
const text = (value) => typeof value === 'string' ? value.slice(0, 256) : '';
process.stdout.write(JSON.stringify({
  version: 1, purpose: 'reverie-worker-tools-probe-v1',
  presence: { status: presence.status, output: text(presence.stdout), failed: !!(presence.error || presence.signal) },
  tmux: { status: tmux.status, output: text(tmux.stdout), failed: !!(tmux.error || tmux.signal),
    missing: !!tmux.error && tmux.error.code === 'ENOENT' },
}) + '\n');
`;
const legacy = JSON.stringify({ probe: DOCKER_WORKER_TOOLS_PROBE_PROGRAM, presence: DOCKER_PROVIDER_VIEW_PROGRAM });

export type DockerWorkerToolsProbeResult =
  /** The presence read answered and tmux gave its version: an agent can be started and read. */
  | { readonly kind: 'usable'; readonly tmux: string }
  /** The laptop image certainly cannot host an agent. `why` is a sentence for the owner. */
  | { readonly kind: 'no-tools'; readonly why: string }
  /** The probe did not run to an answer. It says nothing about the image. */
  | { readonly kind: 'unknown'; readonly why: string };

/** The probe's report uses the same native classifier as the Office workflow. */
export function readWorkerToolsProbe(output: string): DockerWorkerToolsProbeResult {
  return JSON.parse(nativeOffice().officeWorkerToolsProbeReport(output)) as DockerWorkerToolsProbeResult;
}

export function workerToolsProbeConfiguration(imageId: string, native = false): Readonly<Record<string, unknown>> {
  return JSON.parse(new (nativeOffice().OfficeWorkerToolsProbe)(imageId, native ? undefined : legacy).configuration());
}

export function workerToolsProbeName(imageId: string): string {
  return new (nativeOffice().OfficeWorkerToolsProbe)(imageId).name();
}

type Effect =
  | { kind: 'docker'; arguments: string[]; cleanup: boolean }
  | { kind: 'create'; name: string; configuration: Readonly<Record<string, unknown>> }
  | { kind: 'delay'; ms: number }
  | { kind: 'clock' };

export async function probeWorkerTools(
  command: Pick<DockerEngineCommand, 'run' | 'create'>,
  imageId: string,
  requireCurrent: () => void,
  sleep: (ms: number) => Promise<void> = (ms) => new Promise((resolve) => setTimeout(resolve, ms)),
  now: () => number = () => Math.floor(performance.now()),
  native = false
): Promise<DockerWorkerToolsProbeResult> {
  const probe = new (nativeOffice().OfficeWorkerToolsProbe)(imageId, native ? undefined : legacy);
  let revoked: DockerEmployeeContinuationError | undefined;
  try {
    const result = await probe.run(async (wire) => {
      const effect = JSON.parse(wire) as Effect;
      try {
        // Rust only requests cleanup for the exact ID returned by this probe's create.
        if (effect.kind !== 'docker' || !effect.cleanup) requireCurrent();
        switch (effect.kind) {
          case 'clock':
            return JSON.stringify({ kind: 'time', ms: now() });
          case 'delay':
            await sleep(effect.ms);
            return '{"kind":"done"}';
          case 'create':
            return JSON.stringify({
              kind: 'text',
              text: await command.create(effect.name, effect.configuration, requireCurrent),
            });
          case 'docker': {
            const text = await command.run(effect.arguments);
            if (!effect.cleanup) requireCurrent();
            return JSON.stringify({ kind: 'text', text });
          }
        }
      } catch (error) {
        if (error instanceof DockerEmployeeContinuationError && error.code === 'DOCKER_CONTINUATION_RUNTIME_CHANGED') {
          revoked = error;
          return '{"kind":"revoked"}';
        }
        return '{"kind":"unavailable"}';
      }
    });
    return JSON.parse(result) as DockerWorkerToolsProbeResult;
  } catch (error) {
    throw revoked ?? error;
  }
}
