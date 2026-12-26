/** The Rust process receipt supplies the only input to the paired read-race adapter. */
import type { NativeDockerRunResult } from '../src/owner-auth/native-module.js';
import { afterEach, describe, expect, it, vi } from 'vitest';
const { physical } = vi.hoisted(() => ({
  physical: { outcome: { status: 'io', lostResourceProcess: false } as NativeDockerRunResult, timeouts: [] as number[] },
}));
vi.mock('../src/owner-auth/native-module.js', async (original) => {
  const actual = await original<typeof import('../src/owner-auth/native-module.js')>();
  class OfficeDockerRun {
    private readonly outcome = physical.outcome;

    constructor(_args: readonly string[], _input: string | undefined, timeout: number) {
      physical.timeouts.push(timeout);
    }

    async result() {
      return this.outcome;
    }
  }
  return {
    ...actual,
    nativeOffice: () => ({ ...actual.nativeOffice(), OfficeDockerRun }),
  };
});
import { PackagedDockerEngineCommand, dockerResourceProbeReadRace } from '../src/docker-engine-command.js';
import {
  DockerEmployeeContinuationError,
  dockerCommandSaidLine,
  dockerContinuationFailureCauses,
} from '../src/docker-employee-continuation.js';
import { fixture, policy, helper, deployment } from './helpers/docker-resource-physical.js';
import { DockerContainedResources, DOCKER_PROBE_RACE_PAUSES_MS } from '../src/docker-contained-resource-controller.js';
const marker = 'BOXED_RESOURCE_IO: No such process (os error 3); effectIssued=false\n';
const missingThread = 'BOXED_RESOURCE_IO: No such file or directory (os error 2); effectIssued=false\n';
const exitedThread = 'BOXED_RESOURCE_PID_EXITED; effectIssued=false\n';
const anchor = 'a'.repeat(64),
  box = 'b'.repeat(64);
const argv = [
  'exec',
  anchor,
  '/bin/reverie-docker-resources',
  'probe-pool',
  '--box-id',
  box,
  '--anchor-id',
  anchor,
  '--anchor-pid',
  '100',
];
function child(stderr = marker, stdout = '', exit = 1) {
  physical.outcome = { status: 'exited', stdout, stderr, exitCode: exit, lostResourceProcess: false };
}
async function receivedRace(args: readonly string[] = argv, timeoutMs = 30000, stderr = marker) {
  physical.outcome = { status: 'exited', stderr, exitCode: 1, lostResourceProcess: true };
  return new PackagedDockerEngineCommand().run(args, undefined, timeoutMs).catch((error: unknown) => error);
}
afterEach(() => {
  physical.timeouts.length = 0;
  vi.restoreAllMocks();
});
describe('what a failed Engine command said', () => {
  const locations = expect.arrayContaining([expect.objectContaining({ module: 'docker-engine-command' })]);
  // The read of a laptop: its argv carries the whole fixed program, which the failure's own message repeats.
  const read = ['exec', anchor, '/opt/reverie-worker-client/bin/node', '-e', 'PRIVATE-PROGRAM;'.repeat(400), 'presence'];
  // What node printed inside a laptop whose image had no worker tools, as the office received it.
  const laptop = [
    'node:fs:1722',
    '  const stats = binding.lstat(',
    '                        ^',
    '',
    "Error: ENOENT: no such file or directory, lstat '/opt/reverie-worker-tools/bin'",
    '    at Object.lstatSync (node:fs:1722:25)',
    '    at [eval]:5:19 {',
    "  code: 'ENOENT',",
    "  path: '/opt/reverie-worker-tools/bin'",
    '}',
    '',
    'Node.js v22.20.0',
    '',
  ].join('\n');
  const failed = async (stderr: string, input?: string) => {
    child(stderr);
    return new PackagedDockerEngineCommand().run(read, input).catch((error: unknown) => error);
  };
  it('is reported with the failure as its one telling line, and the command line never is', async () => {
    const causes = dockerContinuationFailureCauses(await failed(laptop));
    expect(causes).toEqual([
      {
        errorType: 'Error',
        said: "Error: ENOENT: no such file or directory, lstat '/opt/reverie-worker-tools/bin'",
        locations,
      },
    ]);
    expect(JSON.stringify(causes)).not.toContain('PRIVATE-PROGRAM');
    expect(dockerContinuationFailureCauses(await failed('Error response from daemon: No such container: abc\n'))).toEqual([
      { errorType: 'Error', said: 'Error response from daemon: No such container: abc', locations },
    ]);
  });
  it('is one bounded printable line whatever a laptop prints', async () => {
    const said = dockerContinuationFailureCauses(
      await failed('first\nError: ' + 'x'.repeat(5000) + '\u0007\r\n    at somewhere\u001b[0m\n')
    )[0]!.said!;
    expect(said).toHaveLength(240);
    expect(said).toMatch(/^Error: x+\.\.\.$/);
    expect(dockerCommandSaidLine('one\ntwo\u0000\u001b[0m \n\n')).toBe('two [0m');
    expect(dockerCommandSaidLine(' \n\n')).toBeUndefined();
  });
  it('is not kept for a command that was handed private input, nor when the command said nothing', async () => {
    const withInput = dockerContinuationFailureCauses(await failed('Error: PRIVATE-TOKEN refused\n', 'PRIVATE-TOKEN'));
    expect(withInput).toEqual([{ errorType: 'Error', locations }]);
    expect(dockerContinuationFailureCauses(await failed(''))).toEqual([{ errorType: 'Error', locations }]);
  });
});
describe('binding the Rust resource probe receipt', () => {
  it('retains the exact argv and refuses lookalike errors', async () => {
    const receipt = await receivedRace(argv, 30000, missingThread);
    expect(dockerResourceProbeReadRace(receipt, argv)).toBe(true);
    expect(dockerResourceProbeReadRace(receipt, [...argv, '--member', 'changed'])).toBe(false);
    expect(dockerResourceProbeReadRace(receipt, [...argv.slice(0, 3), 'configure-high', ...argv.slice(4)])).toBe(false);
    const lookalike = Object.create(Object.getPrototypeOf(receipt), { matches: { value: () => true } });
    expect(dockerResourceProbeReadRace(lookalike, argv)).toBe(false);
    expect(dockerResourceProbeReadRace({ code: 'ESRCH', effectIssued: false }, argv)).toBe(false);
    expect(JSON.stringify(receipt)).not.toContain('BOXED_RESOURCE_IO');
  });
  it('does not infer a receipt from coincidental stderr or an incomplete command', async () => {
    for (const status of ['exited', 'deadline', 'io'] as const) {
      physical.outcome = { status, stderr: missingThread, exitCode: 1, lostResourceProcess: false };
      const failure = await new PackagedDockerEngineCommand().run(argv).catch((error: unknown) => error);
      expect(dockerResourceProbeReadRace(failure, argv)).toBe(false);
    }
  });
});
async function prepared() {
  const f = fixture();
  await f.controller.preparePool(f.row(), f.current);
  await f.setPool();
  f.makeWorker();
  await f.controller.configure(f.row(), f.current);
  const controller = new DockerContainedResources(f.command, f.journal, {
    boxId: box,
    deployment,
    helperImageId: helper,
    selectedWorkerContainerIds: () => ['d'.repeat(64)],
    retainedPoolConfigurationTasks: () => [],
  });
  return { ...f, controller };
}
describe('bounded whole resource probe retries', () => {
  it('recollects full scope after native ENOENT and grants no absence, new task or effect', async () => {
    const f = await prepared(),
      before = { creates: [...f.creates], starts: [...f.starts], tasks: [...f.tasks] };
    let faults = 0;
    f.beforeRun(async (args) => {
      if (args[0] === 'exec' && args.includes('probe-worker') && faults < 2) {
        faults++;
        throw await receivedRace(args, 30000, missingThread);
      }
    });
    expect(await f.controller.read(f.row())).toEqual(policy);
    expect(faults).toBe(2);
    expect({ creates: [...f.creates], starts: [...f.starts], tasks: [...f.tasks] }).toEqual(before);
  });
  it.each(['probe-pool', 'probe-worker'] as const)(
    'recollects fresh unchanged %s scope after two Rust ESRCH receipts, without new effects',
    async (role) => {
      const f = await prepared(),
        before = { creates: [...f.creates], starts: [...f.starts], tasks: [...f.tasks] };
      let faults = 0;
      const run = f.command.run.bind(f.command);
      f.command.run = async (args, input, timeoutMs) => {
        if (args[0] === 'exec' && args.includes(role) && faults < 2) {
          faults++;
          const receipt = await receivedRace(args, timeoutMs);
          throw receipt;
        }
        return run(args, input, timeoutMs);
      };
      expect(await f.controller.read(f.row())).toEqual(policy);
      expect(faults).toBe(2);
      expect({ creates: [...f.creates], starts: [...f.starts], tasks: [...f.tasks] }).toEqual(before);
      expect(physical.timeouts.every((value) => value > 0 && value <= 30000)).toBe(true);
      expect(physical.timeouts[1]).toBeLessThan(physical.timeouts[0]!);
    }
  );
  it.each([marker, missingThread])(
    'stops after eight probe failure receipts and publishes no policy proof: %s',
    async (line) => {
      const f = await prepared();
      let faults = 0;
      f.beforeRun(async (args) => {
        if (args[0] === 'exec' && args.includes('probe-pool')) {
          faults++;
          throw await receivedRace(args, 30000, line);
        }
      });
      const refused = await f.controller.read(f.row()).catch((error: unknown) => error);
      // A refusal with its own code, as a read that ran out of time is: whoever asked can say what happened. The
      // receipt of the race has no code, and reached the limits check of the supervisor as a bare `Error`.
      expect(refused).toBeInstanceOf(DockerEmployeeContinuationError);
      expect(refused).toMatchObject({
        code: 'DOCKER_RESOURCE_PROBE_PROCESS_EXITED',
        message: 'DOCKER_RESOURCE_PROBE_PROCESS_EXITED',
        status: 409,
      });
      expect(faults).toBe(8);
      expect(() => f.controller.existingPolicy(f.row(), policy)).toThrow();
    }
  );
  it.each([marker, missingThread])('refuses changed anchor identity before a second native probe: %s', async (line) => {
    const f = await prepared();
    let faults = 0;
    f.beforeRun(async (args) => {
      if (args[0] === 'exec' && args.includes('probe-pool')) {
        faults++;
        const receipt = await receivedRace(args, 30000, line);
        const raw = f.containers.get(args[1]!)!;
        (raw.State as Record<string, unknown>).Pid = 999;
        throw receipt;
      }
    });
    await expect(f.controller.read(f.row())).rejects.toThrow();
    expect(faults).toBe(1);
  });
  it.each([marker, missingThread])(
    'refuses a changed member binding before retrying an otherwise identical probe: %s',
    async (line) => {
      const f = await prepared();
      let faults = 0;
      f.beforeRun(async (args) => {
        if (args[0] === 'exec' && args.includes('probe-pool')) {
          faults++;
          const receipt = await receivedRace(args, 30000, line);
          const raw = f.containers.get('d'.repeat(64))!;
          (raw.Config as { User: string }).User = '999:999';
          throw receipt;
        }
      });
      await expect(f.controller.read(f.row())).rejects.toThrow('OBSERVATION_CHANGED');
      expect(faults).toBe(1);
    }
  );
  it.each([marker, missingThread])(
    'does not retry a lookalike error or exceed the original whole-probe deadline: %s',
    async (line) => {
      for (const exhausted of [false, true]) {
        const f = await prepared();
        let faults = 0;
        let now = performance.now();
        // Establish one clock before read() creates its whole-probe deadline.
        // Coverage may otherwise move that start beyond an earlier real timestamp.
        vi.spyOn(performance, 'now').mockImplementation(() => now);
        f.beforeRun(async (args) => {
          if (args[0] === 'exec' && args.includes('probe-pool')) {
            faults++;
            if (!exhausted) throw Error(line);
            const receipt = await receivedRace(args, 30000, line);
            now += 30001;
            throw receipt;
          }
        });
        await expect(f.controller.read(f.row())).rejects.toThrow(
          exhausted ? 'DOCKER_RESOURCE_PROBE_DEADLINE' : line.trimEnd()
        );
        expect(faults).toBe(1);
        vi.restoreAllMocks();
      }
    }
  );
  it('bounds an actual deferred inventory callback and dispatches no probe after late resolution', async () => {
    const f = await prepared();
    let entered!: () => void, release!: (ids: readonly string[]) => void;
    const seen = new Promise<void>((resolve) => {
      entered = resolve;
    });
    const inventory = new Promise<readonly string[]>((resolve) => {
      release = resolve;
    });
    const controller = new DockerContainedResources(f.command, f.journal, {
      boxId: box,
      deployment,
      helperImageId: helper,
      selectedWorkerContainerIds: () => {
        entered();
        return inventory;
      },
      retainedPoolConfigurationTasks: () => [],
    });
    let count = 0;
    f.beforeRun((args) => {
      if (args.includes('probe-pool') || args.includes('probe-worker')) count++;
    });
    vi.useFakeTimers();
    let outcome = 'pending';
    const pending = controller.read(f.row()).then(
      () => {
        outcome = 'resolved';
      },
      (error: Error) => {
        outcome = error.message;
      }
    );
    try {
      await seen;
      await vi.advanceTimersByTimeAsync(30001);
      expect(outcome).toBe('DOCKER_RESOURCE_PROBE_DEADLINE');
      expect(count).toBe(0);
      release(['d'.repeat(64)]);
      await vi.advanceTimersByTimeAsync(1);
      expect(count).toBe(0);
      expect(() => controller.existingPolicy(f.row(), policy)).toThrow();
    } finally {
      release(['d'.repeat(64)]);
      await vi.advanceTimersByTimeAsync(1);
      await pending;
      vi.useRealTimers();
    }
  });
});

describe('expired inventory admission has no detached rejection', () => {
  it('does not invoke a rejecting inventory callback when earlier native I/O consumed the budget', async () => {
    const f = await prepared();
    const inventory = vi.fn(() => Promise.reject(Error('late inventory must remain uninvoked')));
    const controller = new DockerContainedResources(f.command, f.journal, {
      boxId: box,
      deployment,
      helperImageId: helper,
      selectedWorkerContainerIds: inventory,
      retainedPoolConfigurationTasks: () => [],
    });
    const task = f.tasks.get('anchor')!;
    if (!('containerId' in task)) throw Error('Prepared anchor missing');
    const now = performance.now();
    let inspections = 0,
      probes = 0;
    const unhandled: unknown[] = [];
    const listener = (reason: unknown) => {
      unhandled.push(reason);
    };
    process.on('unhandledRejection', listener);
    f.beforeRun((args) => {
      if (args[0] === 'container' && args[1] === 'inspect' && args[2] === task.containerId && ++inspections === 3)
        vi.spyOn(performance, 'now').mockReturnValue(now + 60000);
      if (args.includes('probe-pool') || args.includes('probe-worker')) probes++;
    });
    try {
      await expect(controller.read(f.row())).rejects.toThrow('PROBE_DEADLINE');
      expect(inspections).toBe(3);
      expect(inventory).not.toHaveBeenCalled();
      await new Promise<void>((resolve) => setImmediate(resolve));
      expect(unhandled).toEqual([]);
      expect(probes).toBe(0);
    } finally {
      process.off('unhandledRejection', listener);
    }
  });
});
describe('a probe that lost a process is read again at another moment', () => {
  it('spreads its repeats over the pauses, so a burst of exits does not fail every read', async () => {
    const f = await prepared();
    const at: number[] = [];
    const timer = vi.spyOn(globalThis, 'setTimeout');
    f.beforeRun(async (args) => {
      if (args[0] === 'exec' && args.includes('probe-pool') && at.length < 4) {
        at.push(Date.now());
        throw await receivedRace(args, 30000, exitedThread);
      }
    });
    expect(await f.controller.read(f.row())).toEqual(policy);
    expect(at).toHaveLength(4);
    const pauses = timer.mock.calls.map(([, ms]) => ms).filter((ms) => DOCKER_PROBE_RACE_PAUSES_MS.includes(ms ?? -1));
    expect(pauses).toEqual(DOCKER_PROBE_RACE_PAUSES_MS.slice(0, 4));
    for (let index = 1; index < at.length; index++)
      expect(at[index]! - at[index - 1]!).toBeGreaterThanOrEqual(DOCKER_PROBE_RACE_PAUSES_MS[index - 1]! - 5);
    expect(DOCKER_PROBE_RACE_PAUSES_MS.reduce((sum, pause) => sum + pause, 0)).toBeLessThan(5000);
  });
});
