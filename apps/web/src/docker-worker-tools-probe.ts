/**
 * @fileoverview Whether an agent could be started and read in a laptop made from one laptop image, asked before any
 * laptop is made from it.
 *
 * The office starts and reads an agent through tmux, which the worker-tools capsule puts under
 * `/opt/reverie-worker-tools`. A laptop image built without the capsule makes laptops that start and then cannot be
 * read by anyone, for every employee. The image label says whether a capsule was built in
 * (`DOCKER_WORKER_TOOLS_LABEL`); this probe shows that it works in that image. It runs one throwaway container of
 * the image, with no network, no mounts, a read-only root and no capabilities, and in it:
 *
 * 1. the office's own presence read (`DOCKER_PROVIDER_VIEW_PROGRAM`, the read that failed in every laptop of the
 *    image of 2026-12-10), which in a container without an agent must answer `ABSENT`;
 * 2. `tmux -V` from the capsule, with the environment the presence read gives tmux.
 *
 * The container is removed afterwards. Only two answers say the image cannot host an agent: the presence read's own
 * `NO-TOOLS`, and a tmux that cannot be executed. Anything else that goes wrong is reported as `unknown`: a probe
 * that could not run says nothing about the image, and no caller takes it for a refusal.
 */
import { z } from 'zod';
import { DockerEmployeeContinuationError } from './docker-employee-continuation.js';
import type { DockerEngineCommand } from './docker-engine-command.js';
import {
  DOCKER_PROVIDER_VIEW_NO_TOOLS,
  DOCKER_PROVIDER_VIEW_PROGRAM,
  DOCKER_PROVIDER_VIEW_TMUX,
} from './docker-employee-provider-view-native.js';

/** The image label that carries the digest of the worker-tools capsule manifest a laptop image was built with. */
export const DOCKER_WORKER_TOOLS_LABEL = 'org.reverie.worker-tools.manifest';
export const DOCKER_WORKER_TOOLS_PROBE_PURPOSE = 'boxed-worker-tools-probe-v1';
/** The two fixed identifiers the presence read is given. No session or operation has them. */
const PROBE_SESSION = '00000000-0000-4000-8000-000000000001',
  PROBE_OPERATION = '00000000-0000-4000-8000-000000000002';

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
const Report = z
  .object({
    version: z.literal(1),
    purpose: z.literal('reverie-worker-tools-probe-v1'),
    presence: z.object({ status: z.number().int().nullable(), output: z.string().max(256), failed: z.boolean() }),
    tmux: z.object({
      status: z.number().int().nullable(),
      output: z.string().max(256),
      failed: z.boolean(),
      missing: z.boolean(),
    }),
  })
  .strict();

export type DockerWorkerToolsProbeResult =
  /** The presence read answered and tmux gave its version: an agent can be started and read. */
  | { readonly kind: 'usable'; readonly tmux: string }
  /** The laptop image certainly cannot host an agent. `why` is a sentence for the owner. */
  | { readonly kind: 'no-tools'; readonly why: string }
  /** The probe did not run to an answer. It says nothing about the image. */
  | { readonly kind: 'unknown'; readonly why: string };

/** What the probe's one line means. Exported for its tests: the wording is what the owner reads. */
export function readWorkerToolsProbe(output: string): DockerWorkerToolsProbeResult {
  let report: z.infer<typeof Report>;
  try {
    const line = output
      .split('\n')
      .reverse()
      .find((value) => value.trim().startsWith('{'));
    report = Report.parse(JSON.parse(line ?? ''));
  } catch {
    return { kind: 'unknown', why: 'the check printed no report' };
  }
  if (report.presence.output === DOCKER_PROVIDER_VIEW_NO_TOOLS)
    return {
      kind: 'no-tools',
      why: 'it has no tmux under /opt/reverie-worker-tools (the worker tools were not built in)',
    };
  if (report.tmux.missing)
    return { kind: 'no-tools', why: 'its tmux under /opt/reverie-worker-tools cannot be executed' };
  const version = /^(tmux \S{1,64})\n?$/.exec(report.tmux.output);
  if (
    report.presence.status === 0 &&
    !report.presence.failed &&
    report.presence.output === 'ABSENT\n' &&
    version &&
    report.tmux.status === 0
  )
    return { kind: 'usable', tmux: version[1]! };
  return {
    kind: 'unknown',
    why:
      report.presence.output !== 'ABSENT\n' || report.presence.status !== 0
        ? 'the read the office makes in a laptop did not answer in a container of it'
        : 'its tmux did not give its version',
  };
}

/** The throwaway container: the image, its own node and nothing of any employee. */
export function workerToolsProbeConfiguration(imageId: string): Readonly<Record<string, unknown>> {
  if (!/^sha256:[a-f0-9]{64}$/.test(imageId)) throw Error('Fixed laptop image required');
  return {
    Image: imageId,
    Entrypoint: ['/opt/reverie-worker-client/bin/node'],
    Cmd: [
      '--input-type=commonjs',
      '-e',
      DOCKER_WORKER_TOOLS_PROBE_PROGRAM,
      '--',
      DOCKER_PROVIDER_VIEW_PROGRAM,
      DOCKER_PROVIDER_VIEW_TMUX,
      PROBE_SESSION,
      PROBE_OPERATION,
    ],
    Env: ['HOME=/tmp', 'TMPDIR=/tmp', 'TMUX_TMPDIR=/tmp'],
    WorkingDir: '/',
    Labels: { 'org.reverie.purpose': DOCKER_WORKER_TOOLS_PROBE_PURPOSE },
    NetworkDisabled: true,
    HostConfig: {
      ReadonlyRootfs: true,
      CapDrop: ['ALL'],
      SecurityOpt: ['no-new-privileges'],
      NetworkMode: 'none',
      Memory: 256 * 1024 * 1024,
      MemorySwap: 256 * 1024 * 1024,
      PidsLimit: 64,
      NanoCpus: 1_000_000_000,
      RestartPolicy: { Name: 'no' },
      Tmpfs: { '/tmp': 'rw,nosuid,nodev,size=16777216,mode=1777' },
    },
  };
}
export function workerToolsProbeName(imageId: string): string {
  if (!/^sha256:[a-f0-9]{64}$/.test(imageId)) throw Error('Fixed laptop image required');
  return 'reverie-boxed-tools-probe-' + imageId.slice(7, 39);
}

/**
 * Runs the probe and removes its container. A container of the same name left by an office that stopped mid-probe is
 * removed first, only when it carries the probe's own label and image and is not running. Every failure of the
 * Engine is `unknown`; nothing is thrown except `requireCurrent`'s own refusal.
 */
export async function probeWorkerTools(
  command: Pick<DockerEngineCommand, 'run' | 'create'>,
  imageId: string,
  requireCurrent: () => void,
  sleep: (ms: number) => Promise<void> = (ms) => new Promise((resolve) => setTimeout(resolve, ms)),
  now: () => number = Date.now
): Promise<DockerWorkerToolsProbeResult> {
  const name = workerToolsProbeName(imageId);
  const unknown = (why: string): DockerWorkerToolsProbeResult => ({ kind: 'unknown', why });
  const state = async (id: string) => {
    const rows = JSON.parse(await command.run(['container', 'inspect', id])) as unknown;
    const row = Array.isArray(rows) && rows.length === 1 ? (rows[0] as Record<string, unknown> | null) : null;
    const value = row?.State as Record<string, unknown> | undefined;
    const labels = (row?.Config as { Labels?: Record<string, string> } | undefined)?.Labels;
    if (
      row?.Id !== id ||
      row.Name !== '/' + name ||
      row.Image !== imageId ||
      !value ||
      labels?.['org.reverie.purpose'] !== DOCKER_WORKER_TOOLS_PROBE_PURPOSE
    )
      throw Error('Not the probe container');
    return value;
  };
  let id: string | undefined;
  try {
    requireCurrent();
    const listed = (
      await command.run([
        'container',
        'ls',
        '--all',
        '--no-trunc',
        '--filter',
        'name=^/' + name + '$',
        '--format',
        '{{.ID}}',
      ])
    )
      .split('\n')
      .filter((line) => line !== '');
    if (listed.length > 1 || listed.some((value) => !/^[a-f0-9]{64}$/.test(value)))
      return unknown('an earlier check of it left a container the office cannot account for');
    if (listed[0]) {
      const left = await state(listed[0]);
      if (left.Running === true) return unknown('an earlier check of it is still running');
      requireCurrent();
      await command.run(['container', 'rm', listed[0]]);
    }
    requireCurrent();
    id = await command.create(name, workerToolsProbeConfiguration(imageId), requireCurrent);
    requireCurrent();
    await command.run(['container', 'start', id]);
    const end = now() + 30_000;
    let value = await state(id);
    while (value.Running === true || value.Status === 'running' || value.Status === 'created') {
      if (now() >= end) return unknown('the check did not finish in time');
      await sleep(500);
      value = await state(id);
    }
    if (value.Status !== 'exited') return unknown('the check did not finish');
    return readWorkerToolsProbe(await command.run(['container', 'logs', id]));
  } catch (error) {
    if (error instanceof DockerEmployeeContinuationError && error.code === 'DOCKER_CONTINUATION_RUNTIME_CHANGED')
      throw error;
    return unknown('the container engine could not run the check');
  } finally {
    // A container left behind holds no data, no network and no mounts; removing it is not part of the answer. Never
    // by force: one that is still running at its deadline is stopped first.
    if (id) {
      const own = id;
      await command.run(['container', 'rm', own]).catch(async () => {
        await command.run(['container', 'stop', '--time', '2', own]).catch(() => {});
        await command.run(['container', 'rm', own]).catch(() => {});
      });
    }
  }
}
