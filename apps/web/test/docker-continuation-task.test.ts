/** The canonical helper task journal: records written before the leaf writer
 * could be rerun must read unchanged, and a terminal failure may lead only to
 * the next attempt of a leaf writer whose failure was a lost read. */
import { describe, expect, it } from 'vitest';
import {
  DOCKER_TASK_ATTEMPT_LIMIT,
  DockerContinuationTask,
  DockerSingleAttemptTask,
  dockerTaskAttempt,
  dockerTaskFailureRetryable,
} from '../src/docker-continuation-task.js';
import { DockerEmployeePlanReplacementWorkRecord } from '../src/docker-employee-continuation-data.js';
import { assertDockerPlanMoveTransition } from '../src/docker-plan-move-data.js';
import { dockerPlanJournalFixture } from './helpers/docker-plan-move-fixture.js';

const hex = (digit: string) => digit.repeat(64);
const leaf = {
  role: 'leaf-helper',
  name: 'reverie-boxed-leaf-helper-' + hex('1'),
  imageId: 'sha256:' + hex('a'),
  configurationDigest: hex('2'),
} as const;
const second = { ...leaf, name: 'reverie-boxed-leaf-helper-' + hex('3'), configurationDigest: hex('4'), attempt: 2 };
const task = (value: unknown) => DockerContinuationTask.parse(value);
const failed = (failure: string, extra: Record<string, unknown> = {}) =>
  task({ ...leaf, phase: 'failed', containerId: hex('c'), exitCode: 1, failure, ...extra });

describe('records written before the leaf writer could be rerun', () => {
  // Exactly the JSON an earlier office persisted for each phase.
  const persisted = [
    { ...leaf, phase: 'create-issued' },
    { ...leaf, phase: 'created', containerId: hex('c') },
    { ...leaf, phase: 'start-issued', containerId: hex('c') },
    { ...leaf, phase: 'running', containerId: hex('c'), initPid: 4242, initStartTicks: '77' },
    { ...leaf, phase: 'completed', containerId: hex('c'), resultDigest: hex('d') },
    { ...leaf, role: 'anchor', phase: 'running', containerId: hex('c'), initPid: 100, initStartTicks: '10' },
    { ...leaf, role: 'pool-helper', phase: 'completed', containerId: hex('c'), resultDigest: hex('d') },
    { ...leaf, role: 'storage-holder', phase: 'start-issued', containerId: hex('c') },
    { ...leaf, role: 'identity-helper', phase: 'created', containerId: hex('c') },
  ];
  it.each(persisted)('reads $role $phase unchanged and as a first attempt', (stored) => {
    const read = JSON.parse(JSON.stringify(stored)) as unknown;
    const parsed = task(read);
    expect(parsed).toEqual(stored);
    expect(JSON.stringify(parsed)).toBe(JSON.stringify(stored));
    expect(dockerTaskAttempt(parsed)).toBe(1);
    expect(DockerSingleAttemptTask.parse(read)).toEqual(stored);
  });
  it('reads an operation record whose leaf writer was started and never acknowledged', () => {
    const work = {
      ...dockerPlanJournalFixture().work,
      phase: 'resources-issued',
      tasks: [{ ...leaf, phase: 'start-issued', containerId: hex('c') }],
    };
    const stored = JSON.parse(JSON.stringify(work)) as unknown;
    const parsed = DockerEmployeePlanReplacementWorkRecord.parse(stored);
    expect(parsed).toEqual(stored);
    expect(parsed.tasks?.find((item) => item.role === 'leaf-helper')).toEqual({
      ...leaf,
      phase: 'start-issued',
      containerId: hex('c'),
    });
  });
});

describe('the terminal failed phase', () => {
  it('exists for the leaf and pool writers only, with a closed class and a real exit status', () => {
    // The shared pool's one-shot writer may end as a recorded failure and be followed by another attempt.
    expect(DockerContinuationTask.safeParse({ ...failed('lost-process'), role: 'pool-helper' }).success).toBe(true);
    expect(
      DockerContinuationTask.safeParse({ ...leaf, role: 'pool-helper', phase: 'create-issued', attempt: 2 }).success
    ).toBe(true);
    for (const role of ['anchor', 'storage-holder', 'identity-helper']) {
      expect(DockerContinuationTask.safeParse({ ...failed('lost-process'), role }).success).toBe(false);
      expect(DockerContinuationTask.safeParse({ ...leaf, role, phase: 'create-issued', attempt: 2 }).success).toBe(
        false
      );
    }
    expect(DockerContinuationTask.safeParse({ ...failed('lost-process'), failure: 'ENOENT at /proc/7' }).success).toBe(
      false
    );
    expect(DockerContinuationTask.safeParse({ ...failed('lost-process'), stderr: 'text' }).success).toBe(false);
    for (const exitCode of [0, 256, -1, 1.5])
      expect(DockerContinuationTask.safeParse({ ...failed('lost-process'), exitCode }).success).toBe(false);
    expect(DockerSingleAttemptTask.safeParse(failed('lost-process')).success).toBe(false);
    expect(DockerSingleAttemptTask.safeParse({ ...second, phase: 'create-issued' }).success).toBe(false);
  });
});

describe('the next attempt', () => {
  it.each(['refused', 'close-unconfirmed', 'unknown'] as const)('never follows a %s failure', (failure) => {
    expect(dockerTaskFailureRetryable(failure)).toBe(false);
  });
  it('is acknowledged without its index, in the shape an office that predates the rerun reads', () => {
    const { attempt: _attempt, ...unnumbered } = second;
    const done = task({ ...unnumbered, phase: 'completed', containerId: hex('e'), resultDigest: hex('d') });
    expect(dockerTaskAttempt(done)).toBe(1);
    expect(DockerSingleAttemptTask.parse(JSON.parse(JSON.stringify(done)))).toEqual(done);
    expect(
      DockerContinuationTask.safeParse({ ...second, phase: 'completed', containerId: hex('e'), resultDigest: hex('d') })
        .success
    ).toBe(false);
  });
  it('stops at the attempt limit', () => {
    expect(
      DockerContinuationTask.safeParse({ ...second, phase: 'create-issued', attempt: DOCKER_TASK_ATTEMPT_LIMIT + 1 })
        .success
    ).toBe(false);
    for (const attempt of [0, 1, 1.5])
      expect(DockerContinuationTask.safeParse({ ...second, phase: 'create-issued', attempt }).success).toBe(false);
  });
});

describe('the plan move journal', () => {
  const { closed, work } = dockerPlanJournalFixture();
  const withLeaf = (value: unknown) => ({
    ...closed,
    work: { ...work, phase: 'resources-issued' as const, tasks: [task(value)] },
  });
  it('admits the failure and the next attempt of its leaf writer, and nothing else in their place', () => {
    const started = withLeaf({ ...leaf, phase: 'start-issued', containerId: hex('c') });
    const lost = withLeaf(failed('lost-process'));
    const retried = withLeaf({ ...second, phase: 'create-issued' });
    expect(() => assertDockerPlanMoveTransition(started, lost)).not.toThrow();
    expect(() => assertDockerPlanMoveTransition(lost, retried)).not.toThrow();
    expect(() => assertDockerPlanMoveTransition(started, retried)).toThrow('native task changed');
    expect(() => assertDockerPlanMoveTransition(withLeaf(failed('refused')), retried)).toThrow('native task changed');
    expect(() => assertDockerPlanMoveTransition(lost, started)).toThrow('native task changed');
  });
});
