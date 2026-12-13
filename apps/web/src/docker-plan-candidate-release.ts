/**
 * @fileoverview The candidate laptop of a plan move that is being abandoned is stopped, when nothing runs in it.
 *
 * A plan move stops the employee's laptop, then creates and starts a new one (the candidate) inside the shared
 * resource pool, and only then launches an agent in it. While the move is held, its journal accounts for the
 * candidate as a member of the pool. Abandoning the move closes that journal. A candidate that is still running is
 * then a container in the pool that no record names: the pool's own check refuses every read and every limits step,
 * for every employee, with `BOXED_RESOURCE_FOREIGN_CHILD`, until somebody rebuilds that one employee's laptop.
 *
 * So the candidate is stopped before the move is closed, while the move still accounts for it. A stopped container
 * has no place in the pool. It is not removed: the employee's rebuild removes it with everything else the move left,
 * as before.
 *
 * It is stopped only when all of this holds, read now:
 *
 * - the move's own journal names it as the laptop it created, and it is not the employee's recorded laptop;
 * - the Engine lists exactly that container, labelled as a laptop of this employee, this deployment and this box;
 * - it runs, and a read inside it finds no agent: none was launched, the one that was has exited, or the laptop
 *   answers that its image has no tmux, so that none can run in it.
 *
 * A candidate in which an agent runs, or which cannot be read, is left exactly as it is (`occupied`): stopping it
 * would end a conversation, and the rules for that are the rebuild's. Never by force.
 */
import type { DockerEngineCommand } from './docker-engine-command.js';
import type { DockerContainerObservation } from './docker-employee-continuation.js';
import type { DockerEmployeeContinuationRecord } from './docker-employee-continuation-data.js';

export type DockerPlanCandidateRelease =
  /** The move never created a candidate laptop. */
  | 'none'
  /** The Engine lists no such container any more. */
  | 'absent'
  /** It exists and does not run: it has no place in the pool. */
  | 'already-stopped'
  /** It ran with nothing in it and was stopped. */
  | 'stopped'
  /** It was left as it is: an agent runs in it, it cannot be read, or it is not provably this move's candidate. */
  | 'occupied';

export interface DockerPlanCandidateReleaseDeps {
  readonly command: Pick<DockerEngineCommand, 'run'>;
  readonly engine: {
    observeDestination(row: DockerEmployeeContinuationRecord): Promise<DockerContainerObservation | null>;
    /** Whether the running laptop itself answers that its image has no tmux, where the engine can ask that. */
    laptopWithoutTools?(row: DockerEmployeeContinuationRecord): Promise<boolean>;
  };
  readonly deployment: string;
  readonly boxId: string;
  /** The container of the employee's recorded laptop, which is never stopped here. */
  recorded(employeeId: string): string | undefined;
}
/** What of a held move this reads: its employee and the record of the laptop it created, if it created one. */
export interface DockerPlanCandidateMove {
  readonly employeeId: string;
  readonly dockerReplacement?: { readonly work?: DockerEmployeeContinuationRecord };
}

const cid = /^[a-f0-9]{64}$/;
async function inspected(
  command: Pick<DockerEngineCommand, 'run'>,
  id: string
): Promise<{ labels: Readonly<Record<string, string>>; running: boolean; settled: boolean } | undefined> {
  const rows = JSON.parse(await command.run(['container', 'inspect', id])) as unknown;
  const row = Array.isArray(rows) && rows.length === 1 ? (rows[0] as Record<string, unknown> | null) : null;
  const state = row?.State as Record<string, unknown> | undefined;
  if (row?.Id !== id || !state) return undefined;
  return {
    labels: (row.Config as { Labels?: Record<string, string> | null } | undefined)?.Labels ?? {},
    running: state.Running === true,
    settled: state.Paused !== true && state.Restarting !== true,
  };
}
/** Whether a read inside the running candidate shows that no agent runs in it. Anything unreadable is not empty. */
async function empty(deps: DockerPlanCandidateReleaseDeps, work: DockerEmployeeContinuationRecord): Promise<boolean> {
  try {
    const seen = await deps.engine.observeDestination(work);
    return seen?.state === 'running' && (seen.provider.kind === 'absent' || seen.provider.kind === 'exited');
  } catch {
    try {
      return (await deps.engine.laptopWithoutTools?.(work)) === true;
    } catch {
      return false;
    }
  }
}

/**
 * Stops the candidate laptop of the held move `move`, under the rules of the file comment. `current` is the
 * caller's guard and is asked again immediately before the stop. Throws when the Engine fails: the caller then
 * knows nothing and does not close the move.
 */
export async function releaseAbandonedPlanCandidate(
  deps: DockerPlanCandidateReleaseDeps,
  move: DockerPlanCandidateMove,
  current: () => void
): Promise<DockerPlanCandidateRelease> {
  current();
  const work = move.dockerReplacement?.work,
    id = work?.destination?.containerId;
  if (!work || !id) return 'none';
  if (!cid.test(id) || work.employeeId !== move.employeeId || deps.recorded(move.employeeId) === id) return 'occupied';
  // A failed inspect is never absence: only a listing without the container is.
  const listed = (
    await deps.command.run(['container', 'ls', '--all', '--no-trunc', '--filter', 'id=' + id, '--format', '{{.ID}}'])
  ).trim();
  current();
  if (listed === '') return 'absent';
  if (listed !== id) return 'occupied';
  const before = await inspected(deps.command, id);
  current();
  if (
    !before ||
    !before.settled ||
    before.labels['reverie.boxed.employee'] !== move.employeeId ||
    before.labels['reverie.boxed.instance'] !== deps.deployment ||
    before.labels['reverie.boxed.box'] !== deps.boxId
  )
    return 'occupied';
  if (!before.running) return 'already-stopped';
  if (!(await empty(deps, work))) return 'occupied';
  current();
  await deps.command.run(['container', 'stop', '--time', '20', id]);
  const after = await inspected(deps.command, id);
  if (!after || after.running) throw Error('The candidate laptop is still running after it was stopped');
  return 'stopped';
}
