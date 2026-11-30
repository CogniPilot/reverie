/**
 * @fileoverview The office's recovery loops, each on its own timer.
 *
 * The crash wake of the owner-selected expert, the employee supervisor and the escalation to another agent used to
 * ride one half-minute pass, one after the other. A wake awaits Docker reads, a process start and the recovery prompt;
 * while it hung, the supervisor and the escalation waited behind it and nothing in the office was repaired. Each loop
 * now has its own timer. Each joins its own pass that is still running instead of starting a second one, so a loop
 * that hangs holds up only itself.
 *
 * The office's own restart check stays in front of the supervisor on the supervisor's timer: a repair step of the
 * supervisor must not start while the office is deciding to end itself, and the check asks last whether such a step
 * is running. Its reads are bounded by the container engine's own time limits.
 *
 * @module office-recovery-loops
 */

/** One loop: a pass that never rejects, or nothing when the part is not in this office. */
export type RecoveryPass = () => Promise<unknown> | undefined;

export interface OfficeRecoveryLoops {
  /** The crash wake of the owner-selected recovery expert. */
  readonly wake: RecoveryPass;
  /** The office's own restart check, then the supervisor's pass over every employee. */
  readonly supervise: readonly RecoveryPass[];
  /** The escalation of problems the supervisor's rules did not resolve. */
  readonly escalate: RecoveryPass;
}

/** Run `passes` one after the other; a pass that is absent is skipped. */
function inOrder(passes: readonly RecoveryPass[]): () => Promise<void> {
  return async () => {
    for (const pass of passes) await pass();
  };
}

/**
 * Run each loop once now and then on its own timer through `every` (the server's cleanup manager, which logs a
 * failed firing and keeps the timer).
 */
export function startOfficeRecoveryLoops(
  loops: OfficeRecoveryLoops,
  every: (description: string, run: () => unknown) => void
): void {
  const timers: ReadonlyArray<[string, () => unknown]> = [
    ['Company crash recovery', loops.wake],
    ['Employee supervisor', inOrder(loops.supervise)],
    ['Supervisor escalation', loops.escalate],
  ];
  for (const [description, run] of timers) {
    void Promise.resolve()
      .then(run)
      .catch((error: unknown) => console.error(`[recovery] ${description} failed:`, error));
    every(description, run);
  }
}
