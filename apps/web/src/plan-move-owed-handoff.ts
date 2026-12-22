/**
 * @fileoverview The handoff a closed plan move still owes its employee.
 *
 * A plan move switches the employee to the new session, launches the agent there and then types the handoff: the
 * text that tells the agent on the new plan to carry on from where the old one was. A move that is closed between
 * the switch and the handoff leaves the employee on a session that was never told anything. On another provider
 * that session starts with an empty conversation, so the handoff is all it would have had.
 *
 * So the handoff of such a move stays owed. The office types exactly that text, once, into that same session when
 * it is next idle at an empty composer: the conditions under which the move itself types it, and the same guarded
 * writer. Exactly once is kept the way the move keeps it: `issued` is on record before the first byte is typed
 * (`PlanMoveHandoffStore`), and a handoff that was issued and not confirmed is never typed again. That case, and
 * a move that had begun to type its handoff itself, is reported as unconfirmed for as long as the session lasts.
 *
 * Nothing is owed for a move that was closed before this office kept the record, for a session the employee has
 * left since, or once the handoff is on record as delivered. Nothing here closes, continues or reads a move.
 */
import { recoveryComposerReady, submitRecoveryPrompt, type RecoveryPromptSession } from './company-recovery-prompt.js';
import { getCli } from './config/cli-registry/registry.js';
import type { PlanMoves } from './plan-move.js';
import type { PlanMoveHandoffStore } from './plan-move-handoff-store.js';
import { planMoveComposerReadable, planMoveComposerReady } from './plan-move-composer.js';

/** The part of an office terminal that the handoff is typed through. */
export interface OwedHandoffSession extends RecoveryPromptSession {
  readonly muxName?: string | null;
  captureInputAdmission(caller?: () => boolean): () => boolean;
  composerProvablyIdle(): boolean;
}

export interface OwedHandoffEmployee {
  readonly id: string;
  readonly owner: string | undefined;
  readonly sessionId: string;
}

export interface OwedHandoffDeps {
  readonly moves: Pick<PlanMoves, 'owedHandoffs'>;
  readonly store: Pick<PlanMoveHandoffStore, 'initialize' | 'owed' | 'deliver'>;
  session(sessionId: string): OwedHandoffSession | undefined;
  /** The pane as it is shown, for the one CLI whose empty composer is read from the screen. */
  capturePane?(muxName: string): string | null | undefined;
  submit?: typeof submitRecoveryPrompt;
  now?(): number;
}

export interface OwedHandoffResult {
  readonly outcome: 'done' | 'busy' | 'refused' | 'failed';
  readonly detail: string;
}

/** `owed`: it can still be typed. `unconfirmed`: it was typed, or may have been, and is never typed again. */
export interface OwedHandoffState {
  readonly moveId: string;
  readonly state: 'owed' | 'unconfirmed';
}

export class PlanMoveOwedHandoffs {
  constructor(private readonly deps: OwedHandoffDeps) {
    // The record begins when the office does, so that a move closed from now on is covered.
    deps.store.initialize();
  }

  /** What is owed to this employee, if anything. */
  async owed(employee: OwedHandoffEmployee): Promise<OwedHandoffState | undefined> {
    const candidates = await this.deps.moves.owedHandoffs(employee.owner);
    return this.deps.store.owed(candidates, employee.id, employee.sessionId);
  }

  /** The agent is at its composer, the composer is empty and nothing is being worked on. */
  #ready(session: OwedHandoffSession): boolean {
    const mark = getCli(session.mode)?.capabilities.composerReadyMark;
    if (!mark || session.pid === null || !session.composerProvablyIdle()) return false;
    if (recoveryComposerReady(session, mark)) return true;
    if (!planMoveComposerReadable(session.mode) || session.isWorking || session.paneDialog || !session.muxName)
      return false;
    return planMoveComposerReady(session.mode, this.deps.capturePane?.(session.muxName));
  }

  /**
   * Type the owed handoff now, if the session is ready for it. `current` is the caller's guard; it is asked again
   * by the writer before every key.
   *
   * - `done`: typed and confirmed; nothing is owed any more.
   * - `busy`: the session is not at an idle, empty composer; nothing was typed or recorded.
   * - `refused`: nothing is owed, or it may not be typed (again); nothing was typed.
   * - `failed`: `issued` is on record and the terminal did not confirm. The handoff is never typed again.
   */
  async deliver(employee: OwedHandoffEmployee, moveId: string, current: () => boolean): Promise<OwedHandoffResult> {
    const candidates = await this.deps.moves.owedHandoffs(employee.owner);
    let terminal: { session: OwedHandoffSession; admitted: () => boolean } | undefined;
    const at = this.deps.now ?? Date.now;
    return this.deps.store.deliver(candidates, { moveId, employeeId: employee.id, sessionId: employee.sessionId }, async (step) => {
      if (step.kind === 'prepare') {
        const session = this.deps.session(employee.sessionId);
        if (!session) return { kind: 'missing' };
        const admitted = session.captureInputAdmission(() => current() && this.deps.session(employee.sessionId) === session);
        if (!admitted() || !this.#ready(session)) return { kind: 'busy' };
        terminal = { session, admitted };
        return { kind: 'ready', at: at() };
      }
      if (!terminal) return { kind: 'unconfirmed' };
      await (this.deps.submit ?? submitRecoveryPrompt)(terminal.session, step.text, terminal.admitted, undefined, { fromUser: true });
      return { kind: 'submitted', at: at() };
    });
  }
}
