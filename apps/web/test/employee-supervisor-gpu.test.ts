/**
 * The supervisor's rules for a laptop the container engine could not give the deployment's GPU: it is made again
 * without the GPU at once, it then counts as running, and it is given the GPU back between its agent's turns once
 * the GPU may be tried again.
 */
import { describe, expect, it } from 'vitest';
import {
  EMPTY_SUPERVISOR_HISTORY,
  SUPERVISOR_POLICY,
  assessEmployee,
  classifyEmployee,
  type SupervisorFlags,
  type SupervisorHistory,
  type SupervisorObservation,
} from '../src/employee-supervisor-policy.js';

const MINUTE = 60_000;
const NOW = 1_800_000_000_000;
const ON: SupervisorFlags = { enabled: true, autoRepair: true, relaunchAvailable: false };

type Laptop = Partial<SupervisorObservation['laptop']>;
type Session = Partial<SupervisorObservation['session']>;

/** A boxed employee whose laptop is ready and whose agent runs. */
function observed(laptop: Laptop = {}, session: Session = {}): SupervisorObservation {
  return {
    employeeId: 'e1',
    name: 'Stan',
    desiredRunning: true,
    onVacation: false,
    bindingMigration: false,
    boxed: true,
    session: {
      available: true,
      runtimeHealth: 'healthy',
      viewerHealth: 'connected',
      providerHealth: 'healthy',
      ...session,
    },
    laptop: {
      record: { phase: 'ready', version: 2, operationId: 'op-1' },
      bound: true,
      policyApproved: true,
      restoration: { state: 'attached' },
      templateOnRecord: true,
      ...laptop,
    },
  };
}

/** Ready, made without the GPU. */
function withoutGpu(
  gpu: { returnDue: boolean; reason?: string; retryAt?: number },
  laptop: Laptop = {},
  session: Session = {}
) {
  return observed(
    {
      continuation: { state: 'ready', phase: 'ready', allowedActions: ['observe'], gpu: { withheld: true, ...gpu } },
      ...laptop,
    },
    session
  );
}

/** A problem the office has seen for ten minutes, with no attempt yet. */
function seen(fingerprint: string, patch: Partial<SupervisorHistory> = {}): SupervisorHistory {
  return {
    ...EMPTY_SUPERVISOR_HISTORY,
    fingerprint,
    since: NOW - 10 * MINUTE,
    watchSince: NOW - 10 * MINUTE,
    ...patch,
  };
}

const IDLE: Session = { turn: 'idle', idleSince: NOW - 5 * MINUTE };

describe('a laptop running without the GPU', () => {
  it('is running while the GPU is not due, and the office says without what and until when', () => {
    const reading = withoutGpu({
      returnDue: false,
      reason: 'the NVIDIA container hook failed',
      retryAt: NOW + 15 * MINUTE,
    });
    const classified = classifyEmployee(reading);
    expect(classified.condition).toBe('healthy');
    expect(classified.sentence).toMatch(
      /^Stan is running, without the GPU: the NVIDIA container hook failed\. The office tries the GPU again at \d{4}-\d\d-\d\d \d\d:\d\d UTC\.$/
    );
    const assessed = assessEmployee(reading, EMPTY_SUPERVISOR_HISTORY, ON, NOW);
    expect(assessed.next.action).toBeNull();
    expect(assessed.needsHuman).toBeUndefined();
  });

  it('is rebuilt with the GPU once it is due, first after reading what runs there', () => {
    const reading = withoutGpu({ returnDue: true });
    expect(classifyEmployee(reading)).toMatchObject({ condition: 'held-needs-rebuild', code: 'gpu-returned' });
    const assessed = assessEmployee(reading, seen('gpu-returned'), ON, NOW);
    expect(assessed.next).toMatchObject({ action: 'rebuild-laptop', preconditions: ['no-agent-running'] });
    expect(assessed.needsHuman).toBeUndefined();
  });

  it('is rebuilt between the agent’s turns, by the step that proves the turn again and takes the one try', () => {
    const reading = withoutGpu({ returnDue: true }, { provider: 'running' }, IDLE);
    expect(assessEmployee(reading, seen('gpu-returned'), ON, NOW).next).toMatchObject({
      action: 'rebuild-laptop',
      preconditions: ['agent-between-turns', 'gpu-returned'],
    });
    // A laptop the read shows to be empty discards nothing.
    const empty = withoutGpu({ returnDue: true }, { provider: 'exited' });
    expect(assessEmployee(empty, seen('gpu-returned'), ON, NOW).next).toMatchObject({
      action: 'rebuild-laptop',
      preconditions: ['gpu-returned'],
    });
  });

  it.each<[string, Session, Laptop]>([
    ['a turn is in progress', { turn: 'working' }, {}],
    ['the pane printed a moment ago', { turn: 'idle', idleSince: NOW - 30_000 }, {}],
    ['the office cannot read the pane, however long', { turn: 'unknown' }, {}],
    ['the agent left work running, however long', { ...IDLE, background: true }, {}],
    ['a read inside the laptop found other work', IDLE, { otherWork: true }],
  ])('waits while %s: nothing is wrong with the laptop', (_title, session, laptop) => {
    const reading = withoutGpu({ returnDue: true }, { provider: 'running', ...laptop }, session);
    const history = seen('gpu-returned', {
      since: NOW - 30 * 24 * 60 * MINUTE,
      watchSince: NOW - 30 * 24 * 60 * MINUTE,
    });
    const assessed = assessEmployee(reading, history, ON, NOW);
    expect(assessed.next.action).toBeNull();
    expect(assessed.next.waitingFor).toBeTruthy();
  });

  it('counts the rebuild against the limit per day, so a GPU refused again cannot loop', () => {
    const reading = withoutGpu({ returnDue: true }, { provider: 'running' }, IDLE);
    const history = seen('gpu-returned', { rebuilds: [NOW - 2 * 60 * MINUTE, NOW - 60 * MINUTE] });
    const assessed = assessEmployee(reading, history, ON, NOW);
    expect(assessed.next.action).toBeNull();
    expect(assessed.next.waitingFor).toMatch(/daily limit on rebuilds/);
  });
});

describe('a laptop the container engine refused the GPU', () => {
  const refused = () =>
    observed(
      {
        record: { phase: 'start-issued', version: 2, operationId: 'op-1' },
        restoration: { state: 'held', code: 'DOCKER_CONTINUATION_GPU_UNAVAILABLE' },
        continuation: {
          state: 'held',
          phase: 'start-issued',
          code: 'DOCKER_CONTINUATION_GPU_UNAVAILABLE',
          allowedActions: ['observe'],
        },
        provider: 'no-laptop',
      },
      { available: false, viewerHealth: 'disconnected', providerHealth: 'unknown' }
    );

  it('is made again at once without the GPU, and that rebuild is neither held back nor counted by the limit per day', () => {
    const reading = refused();
    const classified = classifyEmployee(reading);
    expect(classified.condition).toBe('held-needs-rebuild');
    expect(classified.sentence).toMatch(/could not give Stan's laptop the GPU.*makes it again without the GPU/);
    const history = seen(classified.fingerprint, {
      rebuilds: [NOW - 3 * 60 * MINUTE, NOW - 2 * 60 * MINUTE, NOW - 60 * MINUTE],
    });
    const assessed = assessEmployee(reading, history, ON, NOW);
    expect(assessed.next).toMatchObject({ action: 'rebuild-laptop', uncounted: true });
    expect(assessed.needsHuman).toBeUndefined();
  });

  it('is never rebuilt at once while a laptop of the employee still runs', () => {
    const reading = { ...refused(), laptop: { ...refused().laptop, provider: 'running' as const } };
    const history = seen('x', { rebuilds: [NOW - 2 * 60 * MINUTE, NOW - 60 * MINUTE] });
    expect(assessEmployee(reading, history, ON, NOW).next.action).toBeNull();
  });

  it('keeps the policy defaults this rule relies on', () => {
    expect(SUPERVISOR_POLICY.rebuildsPerDay).toBe(2);
    expect(SUPERVISOR_POLICY.heldInputIdleMs).toBe(2 * MINUTE);
  });
});
