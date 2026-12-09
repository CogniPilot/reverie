import { describe, expect, it, vi } from 'vitest';
import { dockerResourceHelperConfiguration } from '../src/docker-resource-helper-inspection.js';
import { observeBoxedGoalMounts } from '../src/goal-boxed-custody.js';
import type { BoxedGoalActorEpoch } from '../src/goal-boxed-auth.js';
import { OFFICE_MODEL_DEFINITION_LABEL, officeModelDefinition, type OfficeModelSettings } from '../src/office-model-container.js';

const officeId = '1'.repeat(64);
const laptopId = '2'.repeat(64);
const anchorId = '3'.repeat(64);
const observerId = '6'.repeat(64);
const helperImageId = 'sha256:' + 'a'.repeat(64);
const observerImageId = 'sha256:' + 'b'.repeat(64);
const ordinaryImageId = 'sha256:' + 'c'.repeat(64);
const boxId = '4'.repeat(64);
const deployment = 'test-office';
const anchorName = 'reverie-boxed-anchor-' + boxId.slice(0, 32);
const observerName = 'reverie-boxed-goal-observer-' + officeId;
const started = '2026-12-08T07:04:27.894975155Z';
const purpose = 'reverie-boxed-goal-mounts-v4';
const engine = { device: '45', inode: '18446744073709551615' };

function running(id: string, name: string, pid: number) {
  return {
    id,
    name: '/' + name,
    pid,
    started,
    image: ordinaryImageId,
    pidMode: '',
    status: 'running',
    running: true,
    paused: false,
    restarting: false,
    dead: false,
    privileged: false,
    added: null as string[] | null,
    dropped: ['ALL'],
    readOnly: true,
    runtime: 'runc',
    devices: null as unknown[] | null,
    deviceRules: null as string[] | null,
    devicesRequested: null as unknown[] | null,
    volumesFrom: null,
    ipcMode: 'private',
    usernsMode: '',
    cgroupnsMode: 'private',
    networkMode: 'bridge',
    security: ['no-new-privileges:true'],
    mounts: [] as Array<{Type: string; Source: string; Destination: string; RW: boolean; Propagation: string}>,
    user: '1000:100',
    entrypoint: null as string[] | null,
    modelDefinition: null as string | null,
    modelRuntime: null as {command: string[]; environment: string[]; tmpfs: Record<string, string>} | null,
  };
}

const office = {
  ...running(officeId, deployment, 101),
  mounts: [{ Type: 'bind', Source: '/var/run/docker.sock', Destination: '/run/reverie-engine/docker.sock', RW: false, Propagation: 'rprivate' }],
};
const laptop = running(laptopId, 'laptop', 102);
const anchor = { ...running(anchorId, anchorName, 103), image: helperImageId, pidMode: 'host', added: [] };
const observer = { ...running(observerId, observerName, 104), image: observerImageId, pidMode: 'host' };
const desired = dockerResourceHelperConfiguration(boxId, 'anchor', anchorName, ['anchor'], undefined, helperImageId);
const anchorInspect = {
  Id: anchorId,
  Name: '/' + anchorName,
  Image: helperImageId,
  Config: desired,
  HostConfig: desired.HostConfig,
  Mounts: [
    { Type: 'bind', Source: '/proc', Destination: '/proc', RW: false },
    { Type: 'bind', Source: '/sys/fs/cgroup', Destination: '/sys/fs/cgroup', RW: false },
  ],
  State: { Running: true, Pid: 103, StartedAt: started },
};
const observerInspect = {
  Id: observerId,
  Name: '/' + observerName,
  Image: observerImageId,
  Config: {
    User: '1000:100',
    Entrypoint: ['/bin/reverie-docker-resources'],
    Cmd: ['hold-goal-observer'],
    WorkingDir: '/',
    Env: null,
    Labels: { 'org.reverie.purpose': 'boxed-resource-helper-v1', 'org.reverie.resource.goal-mounts': 'v5' },
  },
  HostConfig: {
    ...(desired.HostConfig as Record<string, unknown>),
    Binds: ['/proc:/proc:ro'],
    AutoRemove: true,
    CgroupParent: '',
    IpcMode: 'private',
    UTSMode: '',
    UsernsMode: '',
    GroupAdd: null,
    LogConfig: { Type: 'none', Config: {} },
  },
  Mounts: [{ Type: 'bind', Source: '/proc', Destination: '/proc', RW: false }],
  State: { Running: true, Pid: 104, StartedAt: started },
};
const runningBox = [office, laptop, anchor, observer];

function fixture({
  before = runningBox,
  after = before,
  native = { version: 4, purpose, engine },
  peerBefore = engine,
  peerAfter = peerBefore,
  inspectedAnchor = anchorInspect,
  inspectedObserver = observerInspect,
  label = 'v5',
  cold = false,
  startedId = observerId,
  model = undefined as OfficeModelSettings | undefined,
} = {}) {
  let listCalls = 0;
  const requests: string[] = [];
  const enginePeer = vi.fn().mockReturnValueOnce(JSON.stringify(peerBefore)).mockReturnValue(JSON.stringify(peerAfter));
  const projected = () => {
    if (!cold) return listCalls === 1 ? before : after;
    if (listCalls === 1) return before.filter((row) => row.id !== observerId);
    return listCalls === 2 ? before : after;
  };
  const run = vi.fn((args: readonly string[], input?: string): string => {
    switch (args.slice(0, 2).join(' ')) {
      case 'container ls':
        listCalls++;
        return (
          projected()
            .map(({ id }) => id)
            .reverse()
            .join('\n') + '\n'
        );
      case 'container inspect':
        if (args[2] === '--format') {
          expect(args[3]).toContain(
            `"modelDefinition":{{if and (eq .Name "/${deployment}-model") .Config.Labels}}` +
              `{{json (index .Config.Labels ${JSON.stringify(OFFICE_MODEL_DEFINITION_LABEL)})}}{{else}}null{{end}}`
          );
          expect(args.slice(4)).toEqual(
            projected()
              .map(({ id }) => id)
              .sort()
          );
          return (
            projected()
              .map((row) => JSON.stringify(row))
              .reverse()
              .join('\n') + '\n'
          );
        }
        expect(args.slice(2)).toHaveLength(1);
        if (args[2] === anchorId) return JSON.stringify([inspectedAnchor]);
        expect(args[2]).toBe(observerId);
        return JSON.stringify([inspectedObserver]);
      case 'image inspect':
        if (args.at(-1) === ordinaryImageId) return '["PATH=/bin"]\n';
        expect(args.at(-1)).toBe(observerImageId);
        return observerImageId + ' ' + label + '\n';
      case 'container run':
        expect(args.slice(-3)).toEqual(['/bin/reverie-docker-resources', observerImageId, 'hold-goal-observer']);
        expect(args).toEqual(
          expect.arrayContaining([
            '--detach',
            '--rm',
            '--name',
            observerName,
            '--pull=never',
            '--read-only',
            '--network=none',
            '--pid=host',
            '--cgroupns=host',
            '--cap-drop=ALL',
            '--volume=/proc:/proc:ro',
            '--user',
            '1000:100',
          ])
        );
        expect(input).toBeUndefined();
        return startedId + '\n';
      case 'container exec':
        expect(args.slice(2)).toEqual([
          '--interactive',
          observerId,
          '/bin/reverie-docker-resources',
          'observe-goal-mounts',
        ]);
        requests.push(input!);
        return JSON.stringify(native) + '\n';
      default:
        throw Error('Unexpected Docker operation');
    }
  });
  return {
    run,
    enginePeer,
    requests,
    check: (actor?: { id: string; expected?: BoxedGoalActorEpoch }) =>
      observeBoxedGoalMounts({
        officeId,
        actor,
        user: '1000:100',
        configuration: { boxId, deployment, helperImageId, observerImageId, workerImages: [ordinaryImageId], model },
        enginePeer,
        engineCommand(stamp, args, input) {
          expect(stamp).toEqual(peerBefore);
          return run(args, input);
        },
      }),
  };
}

describe('boxed Goal storage proof', () => {
  it('requires the authenticated actor in the first Engine census and pins its process epoch', () => {
    const expected = { id: laptopId, pid: laptop.pid, started };
    expect(fixture().check({ id: laptopId })).toEqual(expected);
    for (const before of [[office, anchor, observer], [office, { ...laptop, pid: 170 }, anchor, observer]]) {
      const attempt = fixture({ before });
      expect(() => attempt.check({ id: laptopId, expected })).toThrow();
      expect(attempt.requests).toHaveLength(0);
    }
  });

  it('brackets the fixed native probe with exact inventories, permitting only the pinned control-plane anchor', () => {
    const f = fixture();
    f.check();
    expect(f.requests.map((value) => JSON.parse(value))).toEqual([
      {
        version: 4,
        purpose,
        office: { containerId: officeId, pid: 101 },
        workers: [{ containerId: laptopId, pid: 102 }],
      },
    ]);
    expect(f.run.mock.calls.filter(([args]) => args[1] === 'ls')).toHaveLength(2);
    expect(f.enginePeer).toHaveBeenCalledTimes(2);
    expect(f.enginePeer.mock.invocationCallOrder[0]).toBeLessThan(f.run.mock.invocationCallOrder[0]!);
    expect(f.enginePeer.mock.invocationCallOrder[1]).toBeGreaterThan(f.run.mock.invocationCallOrder.at(-1)!);
    expect(f.run.mock.calls.some(([args]) => args[1] === 'run')).toBe(false);
  });

  it('starts a bounded observer only when absent and verifies that it was the only inventory change', () => {
    const f = fixture({ cold: true });
    f.check();
    expect(f.run.mock.calls.filter(([args]) => args[1] === 'run')).toHaveLength(1);
    expect(f.run.mock.calls.filter(([args]) => args[1] === 'ls')).toHaveLength(3);
    expect(f.requests).toHaveLength(1);
  });

  it('accepts the exact separately configured model container without selecting a laptop GPU', () => {
    const model: OfficeModelSettings = {
      gpu: 'nvidia.com/gpu=GPU-12345678-1234-1234-1234-123456789abc',
      shared: '/cache/model',
      key: '/auth/api-key',
      control: '/cache/model/control.sock',
      model: { REVERIE_LOCAL_MODEL: '/models/weights.gguf' },
    };
    const provisionedOffice = {
      ...office,
      entrypoint: ['/bin/tini', '-g', '-s', '--', '/nix/store/' + 'a'.repeat(32) + '-reverie-container-runtime-0.1.0/bin/reverie-container-runtime', '/usr/local/bin/reverie-start'],
      mounts: [...office.mounts, ...['/cache', '/auth', '/models'].map((path) => ({
        Type: 'bind', Source: `/fixture${path}`, Destination: path, RW: path === '/cache', Propagation: 'rprivate',
      }))],
    };
    const definition = officeModelDefinition({ ...provisionedOffice, name: deployment }, model);
    if (!('configuration' in definition)) throw Error(definition.refused);
    const host = definition.configuration.HostConfig as { DeviceRequests: unknown[]; Mounts: Array<{Source: string; Target: string; ReadOnly: boolean}>; Tmpfs: Record<string, string> };
    const server = {
      ...running('7'.repeat(64), deployment + '-model', 107),
      networkMode: 'none', devicesRequested: host.DeviceRequests, modelDefinition: definition.digest,
      entrypoint: definition.configuration.Entrypoint as string[],
      modelRuntime: { command: [], environment: ['PATH=/bin', ...(definition.configuration.Env as string[])], tmpfs: host.Tmpfs },
      mounts: host.Mounts.map(({ Source, Target, ReadOnly }) => ({
        Type: 'bind', Source, Destination: Target, RW: !ReadOnly, Propagation: 'rprivate',
      })),
    };
    const box = [provisionedOffice, laptop, anchor, observer];
    expect(fixture({ before: [...box, server], model }).check({ id: laptopId })?.id).toBe(laptopId);
    expect(() => fixture({ before: [...box, { ...server, modelDefinition: null }], model }).check()).toThrow();
    expect(() => fixture({ before: [...box, {
      ...server, modelRuntime: { ...server.modelRuntime, environment: ['UNEXPECTED=1', ...server.modelRuntime.environment] },
    }], model }).check()).toThrow();
  });

  it('refuses an observer that differs from the Engine-issued ID', () => {
    const f = fixture({ cold: true, startedId: '7'.repeat(64) });
    expect(() => f.check()).toThrow();
    expect(f.requests).toHaveLength(0);
  });

  it.each([
    [
      'a restarted laptop under the same ID',
      [office, { ...laptop, started: '2026-12-09T07:04:27.0Z' }, anchor, observer],
    ],
    ['a new container', [...runningBox, running('5'.repeat(64), 'new', 105)]],
    ['a missing container', [office, anchor, observer]],
    ['an expired observer', [office, laptop, anchor]],
  ])('refuses %s after the helper has returned success', (_description, after) => {
    const f = fixture({ after });
    expect(() => f.check()).toThrow();
    expect(f.requests).toHaveLength(1);
  });

  it.each([
    { before: [office, { ...laptop, pidMode: 'host' }, anchor, observer] },
    { before: [office, { ...laptop, added: ['SYS_ADMIN'] }, anchor, observer] },
    { before: [office, { ...laptop, pid: office.pid }, anchor, observer] },
    {
      inspectedAnchor: {
        ...anchorInspect,
        Mounts: [
          ...anchorInspect.Mounts,
          {
            Type: 'bind',
            Source: '/synthetic',
            Destination: '/extra',
            RW: false,
          },
        ],
      },
    },
    { cold: true, label: 'v4' },
    { before: [{ ...office, mounts: [{ ...office.mounts[0]!, RW: true }] }, laptop, anchor, observer] },
    { before: [{ ...office, mounts: [{ ...office.mounts[0]!, Source: '/elsewhere/docker.sock' }] }, laptop, anchor, observer] },
    { before: [office, { ...laptop, devices: [{ PathOnHost: '/dev/sda' }] }, anchor, observer] },
    { before: [office, { ...laptop, deviceRules: ['b *:* rwm'] }, anchor, observer] },
    { before: [office, { ...laptop, security: [...laptop.security, 'seccomp=unconfined'] }, anchor, observer] },
    { before: [office, { ...laptop, networkMode: 'host' }, anchor, observer] },
    { before: [office, { ...laptop, mounts: [{ Type: 'bind', Source: '/var/run/docker.sock', Destination: '/x', RW: false, Propagation: 'rprivate' }] }, anchor, observer] },
    { before: [office, { ...laptop, mounts: [{ Type: 'bind', Source: '/other', Destination: '/x', RW: false, Propagation: 'rshared' }] }, anchor, observer] },
    { inspectedObserver: { ...observerInspect, HostConfig: { ...observerInspect.HostConfig, IpcMode: 'host' } } },
    {
      inspectedObserver: {
        ...observerInspect,
        HostConfig: { ...observerInspect.HostConfig, Tmpfs: { '/extra': 'rw' } },
      },
    },
  ])('refuses unsupported Engine or helper state before issuing the probe %#', (options) => {
    const f = fixture(options);
    expect(() => f.check()).toThrow();
    expect(f.requests).toHaveLength(0);
  });

  it('refuses an incompatible observer receipt', () => {
    expect(() => fixture({ native: { version: 1, purpose, engine } }).check()).toThrow();
  });

  it('refuses an unauthenticated Engine before Docker calls and refuses an endpoint change during the scan', () => {
    const unavailable = fixture();
    unavailable.enginePeer.mockReset().mockImplementation(() => { throw Error('unavailable'); });
    expect(() => unavailable.check()).toThrow();
    expect(unavailable.run).not.toHaveBeenCalled();

    const differentSocket = { ...engine, inode: '18446744073709551614' };
    expect(() => fixture({ peerAfter: differentSocket }).check()).toThrow();
    expect(() => fixture({ native: { version: 4, purpose, engine: differentSocket } }).check()).toThrow();
  });
});
