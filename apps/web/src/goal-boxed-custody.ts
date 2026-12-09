import { execFileSync } from 'node:child_process';
import { readFileSync } from 'node:fs';
import { isDeepStrictEqual } from 'node:util';
import { z } from 'zod';
import {
  dockerResourceHelperConfiguration,
  requireDockerResourceHelperConfiguration,
} from './docker-resource-helper-inspection.js';
import { GoalAccessError } from './goal-access.js';
import type { BoxedGoalServerProvisioning } from './goal-server-assembly.js';
import { ownContainerId } from './office-self-restart.js';

const canonicalFile = '/instances/default/console/company.json';
const endpoint = 'unix:///run/reverie-engine/docker.sock';
const purpose = 'reverie-boxed-goal-mounts-v2';
const helperPurpose = 'org.reverie.resource.goal-mounts';
const executable = '/bin/reverie-docker-resources';
const id = z.string().regex(/^[a-f0-9]{64}$/);
const image = z.string().regex(/^sha256:[a-f0-9]{64}$/);
const receipt = z.object({ version: z.literal(2), purpose: z.literal(purpose) }).strict();
const maximum = 129; // the office and up to 128 observed non-office containers
const deadlineMs = 3500;

const listed = z
  .object({
    id,
    name: z.string(),
    image,
    pid: z.number().int().min(1).max(2147483647),
    started: z.string().datetime(),
    status: z.literal('running'),
    running: z.literal(true),
    paused: z.literal(false),
    restarting: z.literal(false),
    dead: z.literal(false),
    pidMode: z.enum(['', 'private', 'host']),
    privileged: z.literal(false),
    added: z.array(z.string()).max(0).nullable(),
  })
  .strict();
type Listed = z.infer<typeof listed>;

// Read only the Engine fields the proof consumes. Other containers can hold
// environment credentials; these projections keep them out of the census.
const projection =
  '{' +
  [
    ['id', '.Id'],
    ['name', '.Name'],
    ['image', '.Image'],
    ['pid', '.State.Pid'],
    ['started', '.State.StartedAt'],
    ['status', '.State.Status'],
    ['running', '.State.Running'],
    ['paused', '.State.Paused'],
    ['restarting', '.State.Restarting'],
    ['dead', '.State.Dead'],
    ['pidMode', '.HostConfig.PidMode'],
    ['privileged', '.HostConfig.Privileged'],
    ['added', '.HostConfig.CapAdd'],
  ]
    .map(([key, field]) => `${JSON.stringify(key)}:{{json ${field}}}`)
    .join(',') +
  '}';

function refuse(): never {
  throw new GoalAccessError('Boxed Goal storage custody is unavailable');
}

function packagedCommand(args: readonly string[], timeout: number, input?: string): string {
  return execFileSync('/bin/docker', ['--host', endpoint, ...args], {
    timeout,
    input,
    killSignal: 'SIGKILL',
    encoding: 'utf8',
    maxBuffer: 256 * 1024,
    stdio: ['pipe', 'pipe', 'pipe'],
    env: {},
  });
}

export interface BoxedGoalCustodyConfiguration {
  readonly deployment: string;
  readonly boxId: string;
  readonly helperImageId: string;
  readonly observerImageId: string;
}

interface ObservationContext {
  readonly officeId: string;
  readonly user: string;
  readonly configuration: BoxedGoalCustodyConfiguration;
  run(args: readonly string[], input?: string): string;
}

function census(run: ObservationContext['run']): Listed[] {
  const ids = run(['container', 'ls', '--no-trunc', '--quiet']).trimEnd().split('\n').sort();
  if (ids.length > maximum || new Set(ids).size !== ids.length || ids.some((value) => !id.safeParse(value).success))
    refuse();
  const inspected = run(['container', 'inspect', '--format', projection, ...ids])
    .trimEnd()
    .split('\n')
    .map((row) => listed.parse(JSON.parse(row)))
    .sort((a, b) => a.id.localeCompare(b.id));
  if (
    !isDeepStrictEqual(
      inspected.map((row) => row.id),
      ids
    ) ||
    new Set(inspected.map((row) => row.pid)).size !== ids.length
  )
    refuse();
  return inspected;
}

function qualifyAnchor(row: Listed, context: ObservationContext): void {
  const { boxId, helperImageId } = context.configuration;
  const name = 'reverie-boxed-anchor-' + boxId.slice(0, 32);
  if (row.name !== '/' + name || row.image !== helperImageId) refuse();
  const inspected = z
    .array(z.record(z.string(), z.unknown()))
    .length(1)
    .parse(JSON.parse(context.run(['container', 'inspect', row.id])))[0]!;
  const state = z.object({ Running: z.literal(true), Pid: z.literal(row.pid), StartedAt: z.literal(row.started) });
  if (inspected.Id !== row.id || inspected.Name !== row.name || !state.safeParse(inspected.State).success) refuse();
  requireDockerResourceHelperConfiguration(
    inspected,
    dockerResourceHelperConfiguration(boxId, 'anchor', name, ['anchor'], undefined, helperImageId)
  );
}

function observerArguments(context: ObservationContext): string[] {
  const { observerImageId } = context.configuration;
  const result = context
    .run(['image', 'inspect', '--format', `{{.Id}} {{index .Config.Labels "${helperPurpose}"}}`, observerImageId])
    .trimEnd();
  if (result !== `${observerImageId} v2`) refuse();
  return [
    'container',
    'run',
    '--rm',
    '--interactive',
    '--pull=never',
    '--network=none',
    '--read-only',
    '--pid=host',
    '--cgroupns=host',
    '--cap-drop=ALL',
    '--security-opt=no-new-privileges:true',
    '--security-opt=label=disable',
    '--memory=64m',
    '--memory-swap=64m',
    '--pids-limit=32',
    '--log-driver=none',
    '--mount=type=bind,src=/proc,dst=/proc,readonly',
    '--user',
    context.user,
    '--entrypoint',
    executable,
    observerImageId,
    'observe-goal-mounts',
  ];
}

export function observeBoxedGoalMounts(context: ObservationContext): void {
  const before = census(context.run);
  const office = before.find((row) => row.id === context.officeId);
  if (!office || office.name !== '/' + context.configuration.deployment || office.pidMode === 'host') refuse();
  const workers = before.filter((row) => row !== office && row.pidMode !== 'host');
  for (const row of before.filter((row) => row.pidMode === 'host')) qualifyAnchor(row, context);
  const process = ({ id: containerId, pid }: Listed) => ({ containerId, pid });
  const input = JSON.stringify({ version: 2, purpose, office: process(office), workers: workers.map(process) });
  receipt.parse(JSON.parse(context.run(observerArguments(context), input)));
  if (!isDeepStrictEqual(census(context.run), before)) refuse();
}

/** Provisioned only by the packaged boxed runtime. The final canonical guard
 * runs synchronously, so no other application work can enter between this
 * observation and the guarded publish. Every check brackets the native proof
 * with fresh Engine censuses and refuses partial, stale or unsupported state. */
export function boxedGoalCustody(
  configuration: BoxedGoalCustodyConfiguration,
  file: string,
  current: () => boolean
): BoxedGoalServerProvisioning {
  return {
    kind: 'boxed-goal-provisioning',
    custody: {
      assertPrivateCustody(selected) {
        try {
          if (selected !== file || selected !== canonicalFile || !current()) refuse();
          const officeId = ownContainerId(readFileSync('/proc/self/mountinfo', 'utf8'));
          const uid = process.getuid?.(),
            gid = process.getgid?.();
          if (!officeId || uid === undefined || uid === 0 || gid === undefined || gid === 0) refuse();
          const end = performance.now() + deadlineMs;
          observeBoxedGoalMounts({
            configuration,
            officeId,
            user: `${uid}:${gid}`,
            run(args, input) {
              const remaining = Math.floor(end - performance.now());
              if (remaining < 1) refuse();
              return packagedCommand(args, remaining, input);
            },
          });
          if (performance.now() > end || !current()) refuse();
        } catch {
          refuse();
        }
      },
    },
  };
}
