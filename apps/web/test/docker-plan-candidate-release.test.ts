import { describe, expect, it } from 'vitest';
import {
  releaseAbandonedPlanCandidate,
  type DockerPlanCandidateReleaseDeps,
} from '../src/docker-plan-candidate-release.js';
import type { DockerEmployeeContinuationRecord } from '../src/docker-employee-continuation-data.js';

const employee = '22222222-2222-4222-8222-222222222222',
  deployment = 'synthetic-office',
  box = '7'.repeat(64),
  candidate = '5'.repeat(64),
  recorded = 'a'.repeat(64);
const labels = {
  'reverie.boxed.employee': employee,
  'reverie.boxed.instance': deployment,
  'reverie.boxed.box': box,
};
/** The record of the laptop a held move created, as its journal keeps it. Only what the release reads. */
const work = (containerId: string | undefined = candidate) =>
  ({
    employeeId: employee,
    ...(containerId ? { destination: { containerId } } : {}),
  }) as unknown as DockerEmployeeContinuationRecord;
const move = (containerId?: string) => ({ employeeId: employee, dockerReplacement: { work: work(containerId) } });

interface World {
  listed: string;
  container: { Id: string; State: Record<string, unknown>; Config: { Labels: Record<string, string> | null } };
  /** What a read inside the candidate finds, or the failure of that read. */
  seen: unknown;
  /** Whether the laptop itself answers that its image has no tmux; undefined where the engine cannot ask. */
  withoutTools?: boolean | Error;
  recorded: string | undefined;
  stopFails: boolean;
  calls: string[];
}
function world(overrides: Partial<World> = {}) {
  const w: World = {
    listed: candidate,
    container: {
      Id: candidate,
      State: { Running: true, Paused: false, Restarting: false },
      Config: { Labels: labels },
    },
    seen: { state: 'running', provider: { kind: 'absent' } },
    recorded,
    stopFails: false,
    calls: [],
    ...overrides,
  };
  const deps: DockerPlanCandidateReleaseDeps = {
    command: {
      run: async (args) => {
        w.calls.push(args.slice(0, 2).join(' '));
        if (args[1] === 'ls') return w.listed === '' ? '' : w.listed + '\n';
        if (args[1] === 'inspect') return JSON.stringify([w.container]);
        if (args[1] === 'stop') {
          expect(args).toEqual(['container', 'stop', '--time', '20', candidate]);
          if (!w.stopFails) w.container.State.Running = false;
          return '';
        }
        throw Error('unexpected command ' + args.join(' '));
      },
    },
    engine: {
      observeDestination: async () => {
        w.calls.push('read');
        if (w.seen instanceof Error) throw w.seen;
        return w.seen as never;
      },
      ...(w.withoutTools === undefined
        ? {}
        : {
            laptopWithoutTools: async () => {
              w.calls.push('tools');
              if (w.withoutTools instanceof Error) throw w.withoutTools;
              return w.withoutTools!;
            },
          }),
    },
    deployment,
    boxId: box,
    recorded: () => w.recorded,
  };
  return { w, deps };
}
const stops = (w: World) => w.calls.filter((call) => call === 'container stop').length;

describe('the candidate laptop of a plan move that is being abandoned', () => {
  it('is stopped when it runs and a read inside it finds no agent', async () => {
    for (const provider of [{ kind: 'absent' }, { kind: 'exited', exit: {} }]) {
      const { w, deps } = world({ seen: { state: 'running', provider } });
      expect(await releaseAbandonedPlanCandidate(deps, move(), () => {})).toBe('stopped');
      expect(w.calls).toEqual(['container ls', 'container inspect', 'read', 'container stop', 'container inspect']);
      expect(w.container.State.Running).toBe(false);
    }
  });

  it('is stopped when the laptop itself answers that its image has no tmux: no agent can run in it', async () => {
    // The candidate of 2026-12-10. Every read of it was refused, so nothing showed it empty and it stayed in the pool.
    const { w, deps } = world({ seen: Error('Existing Docker provider view unavailable'), withoutTools: true });
    expect(await releaseAbandonedPlanCandidate(deps, move(), () => {})).toBe('stopped');
    expect(w.calls).toEqual([
      'container ls',
      'container inspect',
      'read',
      'tools',
      'container stop',
      'container inspect',
    ]);
  });

  it('is left exactly as it is when an agent runs in it or nothing shows it empty', async () => {
    for (const overrides of [
      { seen: { state: 'running', provider: { kind: 'running', operationId: 'o', sessionId: 's' } } },
      { seen: { state: 'running', provider: { kind: 'unknown' } } },
      { seen: { state: 'stopped', provider: { kind: 'absent' } } },
      { seen: null },
      { seen: Error('exec failed') },
      { seen: Error('exec failed'), withoutTools: false },
      { seen: Error('exec failed'), withoutTools: Error('exec failed') },
    ] as Partial<World>[]) {
      const { w, deps } = world(overrides);
      expect(await releaseAbandonedPlanCandidate(deps, move(), () => {})).toBe('occupied');
      expect(stops(w)).toBe(0);
      expect(w.container.State.Running).toBe(true);
    }
  });

  it('never stops the employee’s recorded laptop or a container that is not provably this move’s candidate', async () => {
    for (const overrides of [
      { recorded: candidate },
      { listed: candidate.slice(0, 12) },
      { container: { Id: 'f'.repeat(64), State: { Running: true }, Config: { Labels: labels } } },
      { container: { Id: candidate, State: { Running: true }, Config: { Labels: null } } },
      ...['reverie.boxed.employee', 'reverie.boxed.instance', 'reverie.boxed.box'].map((key) => ({
        container: { Id: candidate, State: { Running: true }, Config: { Labels: { ...labels, [key]: 'another' } } },
      })),
      { container: { Id: candidate, State: { Running: true, Paused: true }, Config: { Labels: labels } } },
      { container: { Id: candidate, State: { Running: true, Restarting: true }, Config: { Labels: labels } } },
    ] as Partial<World>[]) {
      const { w, deps } = world(overrides);
      expect(await releaseAbandonedPlanCandidate(deps, move(), () => {})).toBe('occupied');
      expect(stops(w)).toBe(0);
      // Nothing is read inside a container that is not shown to be the candidate.
      expect(w.calls).not.toContain('read');
    }
    // A journal that names another employee's laptop record is not this move's.
    const { w, deps } = world();
    const foreign = { employeeId: employee, dockerReplacement: { work: { ...work(), employeeId: 'someone-else' } } };
    expect(await releaseAbandonedPlanCandidate(deps, foreign as never, () => {})).toBe('occupied');
    expect(w.calls).toEqual([]);
  });

  it('has nothing to stop for a move that created no laptop, one that is gone and one that does not run', async () => {
    const none = world();
    expect(await releaseAbandonedPlanCandidate(none.deps, { employeeId: employee }, () => {})).toBe('none');
    expect(await releaseAbandonedPlanCandidate(none.deps, move(''), () => {})).toBe('none');
    expect(none.w.calls).toEqual([]);
    const gone = world({ listed: '' });
    expect(await releaseAbandonedPlanCandidate(gone.deps, move(), () => {})).toBe('absent');
    expect(gone.w.calls).toEqual(['container ls']);
    const stopped = world({
      container: { Id: candidate, State: { Running: false, Status: 'exited' }, Config: { Labels: labels } },
    });
    expect(await releaseAbandonedPlanCandidate(stopped.deps, move(), () => {})).toBe('already-stopped');
    expect(stops(stopped.w)).toBe(0);
  });

  it('asks the caller’s guard again immediately before the stop', async () => {
    const { w, deps } = world();
    await expect(
      releaseAbandonedPlanCandidate(deps, move(), () => {
        if (w.calls.includes('read')) throw Error('the supervisor may no longer abandon this move');
      })
    ).rejects.toThrow('may no longer abandon');
    expect(stops(w)).toBe(0);
  });

  it('refuses to stop a candidate published as the recorded laptop during the provider read', async () => {
    const { w, deps } = world();
    await expect(
      releaseAbandonedPlanCandidate(deps, move(), () => {
        if (w.calls.includes('read')) w.recorded = candidate;
      })
    ).rejects.toThrow('now the employee’s recorded laptop');
    expect(stops(w)).toBe(0);
  });

  it('throws, so that the move is not closed, when the Engine fails or the laptop still runs after the stop', async () => {
    const still = world({ stopFails: true });
    await expect(releaseAbandonedPlanCandidate(still.deps, move(), () => {})).rejects.toThrow('still running');
    const down = world();
    down.deps.command.run = async () => {
      throw Error('Cannot connect to the Docker daemon');
    };
    await expect(releaseAbandonedPlanCandidate(down.deps, move(), () => {})).rejects.toThrow();
  });
});
