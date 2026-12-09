import { describe, expect, it, vi } from 'vitest';
import { dockerResourceHelperConfiguration } from '../src/docker-resource-helper-inspection.js';
import { observeBoxedGoalMounts } from '../src/goal-boxed-custody.js';

const officeId = '1'.repeat(64);
const laptopId = '2'.repeat(64);
const anchorId = '3'.repeat(64);
const helperImageId = 'sha256:' + 'a'.repeat(64);
const observerImageId = 'sha256:' + 'b'.repeat(64);
const ordinaryImageId = 'sha256:' + 'c'.repeat(64);
const boxId = '4'.repeat(64);
const deployment = 'test-office';
const anchorName = 'reverie-boxed-anchor-' + boxId.slice(0, 32);
const started = '2026-12-08T07:04:27.894975155Z';
const purpose = 'reverie-boxed-goal-mounts-v2';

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
  };
}

const office = running(officeId, deployment, 101);
const laptop = running(laptopId, 'laptop', 102);
const anchor = { ...running(anchorId, anchorName, 103), image: helperImageId, pidMode: 'host', added: [] };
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

function fixture({
  before = [office, laptop, anchor],
  after = before,
  native = { version: 2, purpose },
  inspectedAnchor = anchorInspect,
  label = 'v2',
} = {}) {
  let listCalls = 0;
  const requests: string[] = [];
  const projected = () => (listCalls === 1 ? before : after);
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
        expect(args.slice(2)).toEqual([anchorId]);
        return JSON.stringify([inspectedAnchor]);
      case 'image inspect':
        expect(args.at(-1)).toBe(observerImageId);
        return observerImageId + ' ' + label + '\n';
      case 'container run':
        expect(args.slice(-3)).toEqual(['/bin/reverie-docker-resources', observerImageId, 'observe-goal-mounts']);
        expect(args).toEqual(
          expect.arrayContaining([
            '--pull=never',
            '--read-only',
            '--network=none',
            '--pid=host',
            '--cgroupns=host',
            '--cap-drop=ALL',
            '--mount=type=bind,src=/proc,dst=/proc,readonly',
            '--user',
            '1000:100',
          ])
        );
        requests.push(input!);
        return JSON.stringify(native) + '\n';
      default:
        throw Error('Unexpected Docker operation');
    }
  });
  return {
    run,
    requests,
    check: () =>
      observeBoxedGoalMounts({
        officeId,
        user: '1000:100',
        configuration: { boxId, deployment, helperImageId, observerImageId },
        run,
      }),
  };
}

describe('boxed Goal storage proof', () => {
  it('brackets the fixed native probe with exact inventories, permitting only the pinned control-plane anchor', () => {
    const f = fixture();
    f.check();
    expect(f.requests.map((value) => JSON.parse(value))).toEqual([
      {
        version: 2,
        purpose,
        office: { containerId: officeId, pid: 101 },
        workers: [{ containerId: laptopId, pid: 102 }],
      },
    ]);
    expect(f.run.mock.calls.filter(([args]) => args[1] === 'ls')).toHaveLength(2);
  });

  it.each([
    ['a restarted laptop under the same ID', [office, { ...laptop, started: '2026-12-09T07:04:27.0Z' }, anchor]],
    ['a new container', [office, laptop, anchor, running('5'.repeat(64), 'new', 105)]],
    ['a missing container', [office, anchor]],
  ])('refuses %s after the helper has returned success', (_description, after) => {
    const f = fixture({ after });
    expect(() => f.check()).toThrow();
    expect(f.requests).toHaveLength(1);
  });

  it.each([
    { before: [office, { ...laptop, pidMode: 'host' }, anchor] },
    { before: [office, { ...laptop, added: ['SYS_ADMIN'] }, anchor] },
    { before: [office, { ...laptop, pid: office.pid }, anchor] },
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
    { label: 'v1' },
  ])('refuses unsupported Engine or helper state before issuing the probe %#', (options) => {
    const f = fixture(options);
    expect(() => f.check()).toThrow();
    expect(f.requests).toHaveLength(0);
  });

  it('refuses an incompatible observer receipt', () => {
    expect(() => fixture({ native: { version: 1, purpose } }).check()).toThrow();
  });
});
