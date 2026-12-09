import { execFileSync } from 'node:child_process';
import { readFileSync } from 'node:fs';
import { isDeepStrictEqual } from 'node:util';
import { z } from 'zod';
import {
  dockerResourceHelperConfiguration,
  requireDockerResourceHelperConfiguration,
} from './docker-resource-helper-inspection.js';
import { gpuHostConfig, type DockerWorkerGpu } from './docker-worker-gpu.js';
import { GoalAccessError } from './goal-access.js';
import type { BoxedGoalActorEpoch } from './goal-boxed-auth.js';
import type { BoxedGoalServerProvisioning } from './goal-server-assembly.js';
import { ownContainerId } from './office-self-restart.js';
import { OFFICE_MODEL_DEFINITION_LABEL, officeModelDefinition, type OfficeModelSettings } from './office-model-container.js';

const canonicalFile = '/instances/default/console/company.json';
const engineSocket = '/run/reverie-engine/docker.sock';
const purpose = 'reverie-boxed-goal-mounts-v4';
const version = 4;
const helperPurpose = 'org.reverie.resource.goal-mounts';
const helperVersion = 'v5';
const executable = '/bin/reverie-docker-resources';
const holdCommand = 'hold-goal-observer';
const observerMemory = 64 * 1024 * 1024;
const officeLauncher = '/usr/local/bin/reverie-start';
const id = z.string().regex(/^[a-f0-9]{64}$/);
const image = z.string().regex(/^sha256:[a-f0-9]{64}$/);
const socketNumber = z.string().regex(/^(0|[1-9][0-9]{0,19})$/);
const engineStamp = z.object({ device: socketNumber, inode: socketNumber }).strict();
type EngineStamp = z.infer<typeof engineStamp>;
const receipt = z.object({ version: z.literal(version), purpose: z.literal(purpose), engine: engineStamp }).strict();
const maximum = 131; // the office, 128 workers, and the two fixed control-plane helpers
const deadlineMs = 3500;
const noEntries = z.array(z.unknown()).length(0).nullable();
const mount = z.object({
  Type: z.enum(['bind', 'tmpfs']),
  Source: z.string().optional(),
  Destination: z.string(),
  RW: z.boolean(),
  Propagation: z.string().optional(),
});
const modelRuntime = z.object({
  command: z.array(z.string()).nullable(),
  environment: z.array(z.string()).nullable(),
  tmpfs: z.record(z.string(), z.string()).nullable(),
}).strict();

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
    dropped: z.tuple([z.literal('ALL')]),
    readOnly: z.literal(true),
    runtime: z.enum(['runc', 'io.containerd.runc.v2']),
    devices: noEntries,
    deviceRules: noEntries,
    devicesRequested: z.array(z.unknown()).max(1).nullable(),
    volumesFrom: noEntries,
    ipcMode: z.enum(['', 'private', 'shareable']),
    usernsMode: z.literal(''),
    cgroupnsMode: z.enum(['', 'private', 'host']),
    networkMode: z.string(),
    security: z.array(z.string().max(128 * 1024)).min(1).max(3),
    mounts: z.array(mount).max(128),
    user: z.string(),
    entrypoint: z.array(z.string()).nullable(),
    modelDefinition: z.string().nullable(),
    modelRuntime: modelRuntime.nullable(),
  })
  .strict();
type Listed = z.infer<typeof listed>;

// Read only the Engine fields the proof consumes. Other containers can hold
// environment credentials; these projections keep them out of the census.
function projection(modelName: string): string {
  const selectedModel = `eq .Name ${JSON.stringify(modelName)}`;
  const fields = [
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
    ['dropped', '.HostConfig.CapDrop'],
    ['readOnly', '.HostConfig.ReadonlyRootfs'],
    ['runtime', '.HostConfig.Runtime'],
    ['devices', '.HostConfig.Devices'],
    ['deviceRules', '.HostConfig.DeviceCgroupRules'],
    ['devicesRequested', '.HostConfig.DeviceRequests'],
    ['volumesFrom', '.HostConfig.VolumesFrom'],
    ['ipcMode', '.HostConfig.IpcMode'],
    ['usernsMode', '.HostConfig.UsernsMode'],
    ['cgroupnsMode', '.HostConfig.CgroupnsMode'],
    ['networkMode', '.HostConfig.NetworkMode'],
    ['security', '.HostConfig.SecurityOpt'],
    ['mounts', '.Mounts'],
    ['user', '.Config.User'],
    ['entrypoint', '.Config.Entrypoint'],
  ]
    .map(([key, field]) => `${JSON.stringify(key)}:{{json ${field}}}`)
    .join(',');
  const definition = `{{if and (${selectedModel}) .Config.Labels}}` +
    `{{json (index .Config.Labels ${JSON.stringify(OFFICE_MODEL_DEFINITION_LABEL)})}}{{else}}null{{end}}`;
  const runtime = `{{if ${selectedModel}}}` +
    '{"command":{{json .Config.Cmd}},"environment":{{json .Config.Env}},"tmpfs":{{json .HostConfig.Tmpfs}}}' +
    '{{else}}null{{end}}';
  return `{${fields},"modelDefinition":${definition},"modelRuntime":${runtime}}`;
}

function refuse(): never {
  throw new GoalAccessError('Boxed Goal storage custody is unavailable');
}

function packagedCommand(program: string, args: readonly string[], timeout: number, input?: string): string {
  return execFileSync(program, args, {
    timeout,
    input,
    killSignal: 'SIGKILL',
    encoding: 'utf8',
    maxBuffer: 24 * 1024 * 1024,
    stdio: ['pipe', 'pipe', 'pipe'],
    env: {},
  });
}

export interface BoxedGoalCustodyConfiguration {
  readonly deployment: string;
  readonly boxId: string;
  readonly helperImageId: string;
  readonly observerImageId: string;
  readonly workerImages: readonly string[];
  readonly gpu?: DockerWorkerGpu;
  readonly model?: OfficeModelSettings;
  readonly seccomp?: string;
}

interface ObservationContext {
  readonly officeId: string;
  readonly user: string;
  readonly configuration: BoxedGoalCustodyConfiguration;
  readonly actor?: { readonly id: string; readonly expected?: BoxedGoalActorEpoch };
  run(args: readonly string[], input?: string): string;
}

type ObservationHost = Omit<ObservationContext, 'run'> & {
  enginePeer(): string;
  engineCommand(stamp: EngineStamp, args: readonly string[], input?: string): string;
};

function requireOfficeEngine(office: Listed): void {
  const selected = office.mounts.filter((row) => row.Destination === engineSocket);
  const [bound] = selected;
  if (!bound || selected.length !== 1 || bound.Type !== 'bind' || bound.RW || bound.Propagation !== 'rprivate' ||
      (bound.Source !== '/run/docker.sock' && bound.Source !== '/var/run/docker.sock')) refuse();
}

function census({ run, configuration }: ObservationContext): Listed[] {
  const ids = run(['container', 'ls', '--no-trunc', '--quiet']).trimEnd().split('\n').sort();
  if (ids.length > maximum || new Set(ids).size !== ids.length || ids.some((value) => !id.safeParse(value).success))
    refuse();
  const inspected = run(['container', 'inspect', '--format', projection('/' + configuration.deployment + '-model'), ...ids])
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

function inspectCurrent(row: Listed, context: ObservationContext): Record<string, unknown> {
  const inspected = z
    .array(z.record(z.string(), z.unknown()))
    .length(1)
    .parse(JSON.parse(context.run(['container', 'inspect', row.id])))[0]!;
  const state = z.object({ Running: z.literal(true), Pid: z.literal(row.pid), StartedAt: z.literal(row.started) });
  if (inspected.Id !== row.id || inspected.Name !== row.name || !state.safeParse(inspected.State).success) refuse();
  return inspected;
}

function qualifyAnchor(row: Listed, context: ObservationContext): void {
  const { boxId, helperImageId } = context.configuration;
  const name = 'reverie-boxed-anchor-' + boxId.slice(0, 32);
  if (row.name !== '/' + name || row.image !== helperImageId) refuse();
  requireDockerResourceHelperConfiguration(
    inspectCurrent(row, context),
    dockerResourceHelperConfiguration(boxId, 'anchor', name, ['anchor'], undefined, helperImageId)
  );
}

function observerName(context: ObservationContext): string {
  return 'reverie-boxed-goal-observer-' + context.officeId;
}

function startObserver(context: ObservationContext): string {
  const { observerImageId } = context.configuration;
  const result = context
    .run(['image', 'inspect', '--format', `{{.Id}} {{index .Config.Labels "${helperPurpose}"}}`, observerImageId])
    .trimEnd();
  if (result !== `${observerImageId} ${helperVersion}`) refuse();
  return id.parse(
    context
      .run([
        'container',
        'run',
        '--detach',
        '--rm',
        '--name',
        observerName(context),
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
        '--volume=/proc:/proc:ro',
        '--user',
        context.user,
        '--entrypoint',
        executable,
        observerImageId,
        holdCommand,
      ])
      .trimEnd()
  );
}

function qualifyObserver(row: Listed, context: ObservationContext): void {
  const observerImageId = context.configuration.observerImageId;
  if (row.image !== observerImageId || row.pidMode !== 'host') refuse();
  const inspected = inspectCurrent(row, context);
  requireDockerResourceHelperConfiguration(inspected, {
    Image: observerImageId,
    User: context.user,
    Entrypoint: [executable],
    Cmd: [holdCommand],
    WorkingDir: '/',
    Labels: {
      'org.reverie.purpose': 'boxed-resource-helper-v1',
      [helperPurpose]: helperVersion,
    },
    HostConfig: {
      Privileged: false,
      ReadonlyRootfs: true,
      CapDrop: ['ALL'],
      SecurityOpt: ['no-new-privileges:true', 'label=disable'],
      NetworkMode: 'none',
      PidMode: 'host',
      CgroupnsMode: 'host',
      Binds: ['/proc:/proc:ro'],
      AutoRemove: true,
      Memory: observerMemory,
      MemorySwap: observerMemory,
      PidsLimit: 32,
      RestartPolicy: { Name: 'no', MaximumRetryCount: 0 },
      CgroupParent: '',
    },
  });
  const host = z.object({
    IpcMode: z.literal('private'),
    UTSMode: z.literal(''),
    UsernsMode: z.literal(''),
    GroupAdd: z.null(),
    Tmpfs: z.null().optional(),
    LogConfig: z.object({ Type: z.literal('none'), Config: z.object({}).strict() }).strict(),
  });
  host.parse(inspected.HostConfig);
}

function prepareObserver(context: ObservationContext, initial: Listed[]) {
  const name = '/' + observerName(context);
  const existing = initial.find((row) => row.name === name);
  if (existing) return { observer: existing, before: initial };
  for (const row of initial.filter((row) => row.pidMode === 'host')) qualifyAnchor(row, context);
  const started = startObserver(context);
  const before = census(context);
  const observer = before.find((row) => row.id === started && row.name === name);
  if (
    !observer ||
    !isDeepStrictEqual(
      before.filter((row) => row !== observer),
      initial
    )
  )
    refuse();
  return { observer, before };
}

const noNewPrivileges = ['no-new-privileges', 'no-new-privileges:true'];
const protectedHostRoots = ['/dev', '/proc', '/sys', '/run', '/var/run'];

function privateBind(row: z.infer<typeof mount>): boolean {
  if (row.Type === 'tmpfs') return !row.Source && !row.Propagation;
  const source = row.Source;
  return row.Propagation === 'rprivate' && !!source && source.startsWith('/') && !source.endsWith('/') &&
    source.slice(1).split('/').every((part) => part !== '' && part !== '.' && part !== '..') &&
    !protectedHostRoots.some((root) => source === root || source.startsWith(root + '/') || root.startsWith(source + '/'));
}

function environment(values: readonly string[]): Map<string, string> {
  const result = new Map<string, string>();
  for (const value of values) {
    const separator = value.indexOf('=');
    const key = value.slice(0, separator);
    if (separator <= 0 || result.has(key)) refuse();
    result.set(key, value.slice(separator + 1));
  }
  return result;
}

function requireModelProfile(row: Listed, office: Listed, { run, configuration: { model: settings } }: ObservationContext): void {
  if (!settings || !office.entrypoint || row.networkMode !== 'none') refuse();
  const definition = officeModelDefinition({
    name: office.name.slice(1), image: office.image, user: office.user, entrypoint: office.entrypoint,
    mounts: office.mounts.map((bound) => ({ ...bound, Source: bound.Source ?? '' })),
  }, settings);
  if (!('configuration' in definition) || row.modelDefinition !== definition.digest) refuse();
  const declared = z.object({
    User: z.literal(row.user),
    Entrypoint: z.array(z.string()),
    Cmd: z.array(z.string()),
    Env: z.array(z.string()),
    HostConfig: z.object({
      DeviceRequests: z.array(z.unknown()),
      Mounts: z.array(z.object({ Source: z.string(), Target: z.string(), ReadOnly: z.boolean() })),
      Tmpfs: z.record(z.string(), z.string()),
    }),
  }).parse(definition.configuration);
  const mounts = row.mounts.filter((bound) => bound.Type === 'bind');
  if (!isDeepStrictEqual(row.entrypoint, declared.Entrypoint) ||
      !isDeepStrictEqual(row.devicesRequested, declared.HostConfig.DeviceRequests) ||
      mounts.length !== declared.HostConfig.Mounts.length || !declared.HostConfig.Mounts.every((expected) =>
        mounts.some((actual) => actual.Source === expected.Source && actual.Destination === expected.Target &&
          actual.RW === !expected.ReadOnly))) refuse();
  const observed = row.modelRuntime;
  if (!observed || !isDeepStrictEqual(observed.command ?? [], declared.Cmd) ||
      !isDeepStrictEqual(observed.tmpfs, declared.HostConfig.Tmpfs)) refuse();
  const inherited = z.array(z.string()).nullable().parse(JSON.parse(
    run(['image', 'inspect', '--format', '{{json .Config.Env}}', office.image])
  ));
  const expected = new Map([...environment(inherited ?? []), ...environment(declared.Env)]);
  if (!isDeepStrictEqual(environment(observed.environment ?? []), expected)) refuse();
}

function requireOrdinaryProfile(row: Listed, office: Listed, context: ObservationContext): void {
  const { configuration } = context;
  const laptop = configuration.workerImages.includes(row.image);
  const model = row.name === office.name + '-model' && row.image === office.image;
  const storage = row.image === configuration.helperImageId && row.networkMode === 'none';
  if (!(laptop || model || storage) || row.cgroupnsMode === 'host' || row.networkMode === 'host' ||
      !/^[A-Za-z0-9_.-]+$/.test(row.networkMode) || !row.mounts.every(privateBind)) refuse();
  if (!row.security.some((option) => noNewPrivileges.includes(option)) || !row.security.every((option) =>
    noNewPrivileges.includes(option) || (laptop && option === configuration.seccomp))) refuse();
  if (model) {
    requireModelProfile(row, office, context);
    return;
  }
  if (row.devicesRequested?.length) {
    if (!laptop || !configuration.gpu) refuse();
    const gpu = gpuHostConfig(configuration.gpu);
    if (!isDeepStrictEqual(row.devicesRequested, gpu.DeviceRequests) || !gpu.Mounts.every((driver) =>
      row.mounts.some((bound) => bound.Type === 'bind' && bound.Source === driver.Source &&
        bound.Destination === driver.Target && !bound.RW))) refuse();
  }
}

export function observeBoxedGoalMounts({ enginePeer, engineCommand, ...scope }: ObservationHost): BoxedGoalActorEpoch | undefined {
  const engine = engineStamp.parse(JSON.parse(enginePeer()));
  const context: ObservationContext = { ...scope, run: (args, input) => engineCommand(engine, args, input) };
  const initial = census(context);
  const office = initial.find((row) => row.id === context.officeId);
  if (!office || office.name !== '/' + context.configuration.deployment || office.pidMode === 'host') refuse();
  requireOfficeEngine(office);
  let actorEpoch: BoxedGoalActorEpoch | undefined;
  if (context.actor) {
    const actor = initial.find((row) => row.id === context.actor?.id);
    if (!actor || actor.id === office.id || actor.pidMode === 'host') refuse();
    actorEpoch = { id: actor.id, pid: actor.pid, started: actor.started };
    if (context.actor.expected && !isDeepStrictEqual(actorEpoch, context.actor.expected)) refuse();
  }
  const { observer, before } = prepareObserver(context, initial);
  qualifyObserver(observer, context);
  const workers = before.filter((row) => row.id !== office.id && row.pidMode !== 'host');
  for (const row of before.filter((row) => row.pidMode === 'host' && row !== observer)) qualifyAnchor(row, context);
  for (const row of workers) requireOrdinaryProfile(row, office, context);
  const process = ({ id: containerId, pid }: Listed) => ({ containerId, pid });
  const input = JSON.stringify({ version, purpose, office: process(office), workers: workers.map(process) });
  const mounted = receipt.parse(
    JSON.parse(
      context.run(['container', 'exec', '--interactive', observer.id, executable, 'observe-goal-mounts'], input)
    )
  );
  if (!isDeepStrictEqual(mounted.engine, engine) || !isDeepStrictEqual(census(context), before) ||
      !isDeepStrictEqual(engineStamp.parse(JSON.parse(enginePeer())), engine)) refuse();
  return actorEpoch;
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
  const observe = (selected: string, actor?: ObservationContext['actor'], deadline?: number) => {
    try {
      if (selected !== file || selected !== canonicalFile || !current()) refuse();
      const officeId = ownContainerId(readFileSync('/proc/self/mountinfo', 'utf8'));
      const uid = process.getuid?.(), gid = process.getgid?.();
      if (!officeId || uid === undefined || uid === 0 || gid === undefined || gid === 0) refuse();
      const end = Math.min(performance.now() + deadlineMs, deadline ?? Infinity);
      const remaining = () => {
        const timeout = Math.floor(end - performance.now());
        if (timeout < 1) refuse();
        return timeout;
      };
      const epoch = observeBoxedGoalMounts({
        configuration,
        officeId,
        actor,
        user: `${uid}:${gid}`,
        enginePeer: () => packagedCommand(officeLauncher, ['--observe-engine-peer'], remaining()),
        engineCommand({ device, inode }, args, input) {
          return packagedCommand(officeLauncher, ['--use-goal-engine', device, inode, ...args], remaining(), input);
        },
      });
      if (performance.now() > end || !current()) refuse();
      return epoch;
    } catch {
      return refuse();
    }
  };
  return {
    kind: 'boxed-goal-provisioning',
    custody: {
      assertPrivateCustody(selected) {
        observe(selected);
      },
      observeActor(selected, id, deadline, expected) {
        return observe(selected, { id, expected }, deadline) ?? refuse();
      },
    },
  };
}
