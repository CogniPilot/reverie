/**
 * @fileoverview When the supervisor rebuilds a laptop whose reverie client cannot follow the office's own.
 *
 * A laptop built before laptops followed the office (worker-client-follow.ts) keeps a client that lacks whatever the
 * office has gained since, and no office update changes that: only a rebuild onto the office's laptop image does.
 * That rebuild is upkeep, not repair, so it is the gentlest one the office makes. It is made only for an employee
 * who has been healthy for ten minutes, whose office terminal shows the agent idle and silent for two minutes
 * between its turns, and whose laptop is seen to run nothing else: no work left running after the turn and nothing
 * of the employee's beside the agent. Work that is running is never given a grace after which it is discarded, as
 * a repair gives it; the refresh waits until there is none. Everything else is the requested rebuild's own rules
 * (`requestedRebuildWait`), and the driver keeps the limits every rebuild of a laptop an agent runs in has.
 *
 * Pure: the driver (`EmployeeSupervisor`) reads, this decides.
 *
 * @module worker-client-refresh
 */
import {
  requestedRebuildWait,
  sightEmployee,
  SUPERVISOR_POLICY,
  type SupervisorHistory,
  type SupervisorObservation,
  type SupervisorPolicy,
  type SupervisorPrecondition,
} from './employee-supervisor-policy.js';

export const WORKER_CLIENT_REFRESH = {
  /** How long the employee has been healthy, without a break, before their laptop is rebuilt for its client. */
  healthyForMs: 10 * 60_000,
  /** How often one employee's laptop is looked at for it; one employee is looked at in a pass. */
  lookEveryMs: 10 * 60_000,
} as const;

/** What the rebuild proves, and the step proves once more immediately before it stops the laptop. */
export const WORKER_CLIENT_REFRESH_PROOFS: readonly SupervisorPrecondition[] = ['agent-between-turns', 'client-behind'];

/** The sentence the step is recorded with. */
export const WORKER_CLIENT_REFRESH_SENTENCE =
  "{name}'s laptop runs a reverie client from before laptops followed the office's own; the office rebuilds it " +
  'between turns onto its laptop image, keeping the home directory and the conversation.';

/**
 * Why the laptop is not rebuilt for its client now, or undefined when it may be. `healthySince`: since when the
 * employee has been healthy without a break. The supervisor keeps no history of an employee who has had no problem
 * since it started; for such an employee it is the supervisor's own start.
 */
export function clientRefreshWait(
  observed: SupervisorObservation,
  history: SupervisorHistory,
  now: number,
  policy: SupervisorPolicy = SUPERVISOR_POLICY,
  healthySince: number | undefined = history.healthySince
): string | undefined {
  const seen = sightEmployee(observed);
  if (seen.condition !== 'healthy') return 'the employee has a problem, which the repair steps see to first';
  if (healthySince === undefined || now - healthySince < WORKER_CLIENT_REFRESH.healthyForMs)
    return 'the employee has not been healthy for ten minutes yet';
  const wait = requestedRebuildWait(observed, history, now, policy);
  if (wait !== undefined) return wait;
  // A repair's rebuild ends work left running once its grace is over; this one waits until there is none.
  if (seen.background !== false)
    return 'the laptop may run work besides the agent; the office rebuilds it for its client once it runs none';
  return undefined;
}
