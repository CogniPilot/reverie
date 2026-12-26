/**
 * @fileoverview Verify that a programmatically sent prompt actually LEFT the composer,
 * and press Enter again while it has not.
 *
 * Claude Code 2.1.277 (auto-installed 2026-09-18) takes typed text the moment its
 * composer paints but ignores Enter for the first 30 to 50 seconds after it, so the
 * `send-keys -l <text>` + `send-keys Enter` pair `TmuxManager.sendInput()` sends 50 ms
 * apart leaves the prompt sitting on the composer with `0 tokens`, and every caller
 * that then waits for the turn (send-and-wait, the agent skill, the maintainer bot,
 * cron) burns its whole timeout on a turn that never started. Measured through
 * the input route on 2026-09-19: an Enter at 28 s stranded, one at 51 s submitted.
 *
 * The rule: after a write that carried a carriage return, read the pane on a short
 * schedule; only while the complete LAST composer (including wrapped rows and paste
 * chips) represents what was sent, send Enter again. Only an empty composer confirms
 * submission. Different or incomplete content stays unverified and is never submitted
 * for the user. A pane with no composer line at all (a shell, a CLI whose glyph is not
 * declared, a direct-PTY session with no pane to read) does nothing: this runs for
 * EVERY programmatic sender, so a blind Enter here could confirm a dialog nobody asked
 * about. The composer is the last glyph line on purpose: Claude Code echoes a submitted
 * prompt with the same glyph higher up in the transcript, so only the last one says
 * whether the text was taken.
 *
 * Rust owns the observation deadlines and one-use retry decisions. The paired
 * console supplies the pane capture, Enter effect and outcome callback.
 */
import { nativeOffice, type NativeSubmitCheck, type NativeSubmitOutcome } from './owner-auth/native-module.js';

export function submitVerificationDelays(): readonly number[] {
  return nativeOffice().officeSubmitVerificationDelays();
}

export function composerBody(screen: string, glyph: string): string | undefined {
  return nativeOffice().officeComposerBody(screen, glyph) ?? undefined;
}

export function composerGlyphVerified(glyph: string): boolean {
  return nativeOffice().officeComposerGlyphVerified(glyph);
}

export function composerIsEmpty(screen: string | null | undefined, glyph: string): boolean {
  return screen != null && composerBody(screen, glyph) === '';
}

/**
 * The provider's live status shows a turn running: its spinner above the composer or its interrupt hint below it. Text in
 * the composer and older transcript rows are not read, so a composer holding text is not a turn.
 */
export function turnRunning(screen: string | null | undefined, glyph: string): boolean {
  return screen != null && nativeOffice().officeComposerTurnRunning(screen, glyph);
}

export function claudeChipHoldsPrompt(composer: string, prompt: string, allowOpaque = false): boolean | undefined {
  return nativeOffice().officeClaudeChipHoldsPrompt(composer, prompt, allowOpaque) ?? undefined;
}

export function placeholderHoldsPrompt(composer: string, prompt: string, allowOpaque = false): boolean {
  return nativeOffice().officePlaceholderHoldsPrompt(composer, prompt, allowOpaque);
}

export function promptStillInComposer(
  screen: string,
  prompt: string,
  glyph: string,
  allowOpaque = false
): boolean | undefined {
  return nativeOffice().officePromptStillInComposer(screen, prompt, glyph, allowOpaque) ?? undefined;
}

/**
 * How a prompt ended, reported once per `arm`:
 * - `submitted`: a check found the composer empty.
 * - `stranded`: still in the composer after the whole schedule; a person has to look.
 * - `unverified`: there is no composer to read (no glyph, no pane), or a newer write replaced the
 *   check before it decided. Nothing can be said, so callers must not count it as seen.
 */
export type SubmitOutcome = NativeSubmitOutcome;

export interface SubmitVerifierDeps {
  /** The rendered pane, or null when there is none to read. */
  capture: () => string | null | undefined;
  /** Press Enter once. Failures are swallowed; the next check decides again. */
  sendEnter: () => Promise<unknown> | unknown;
  /** The CLI's composer glyph, resolved at check time (the registry can change). */
  glyph: () => string;
  /** Whether the originating session still owns this check. */
  admitted?: () => boolean;
  log?: (message: string) => void;
  /** Test seam for the retry delays. */
  delaysMs?: readonly number[];
}

interface Submission {
  check: NativeSubmitCheck;
  onOutcome?: (outcome: SubmitOutcome) => void;
}

/** Bind a Rust submit check to the paired Office's terminal callbacks. */
export class SubmitVerifier {
  private pending?: Submission;

  constructor(private readonly deps: SubmitVerifierDeps) {}

  arm(text: string, onOutcome?: (outcome: SubmitOutcome) => void, fromEmptyComposer = false): void {
    const previous = this.pending;
    const run: Submission = {
      check: new (nativeOffice().OfficeSubmitCheck)(text, fromEmptyComposer, this.deps.delaysMs),
      onOutcome,
    };
    this.pending = run;
    if (previous) this.stop(previous);
    this.schedule(run);
  }

  private schedule(run: Submission): void {
    if (!this.current(run)) return;
    const deadline = run.check.nextDeadline();
    if (!deadline) return;
    const { id } = deadline;
    deadline.listen(() => void this.observe(run, id));
  }

  private async observe(run: Submission, id: number): Promise<void> {
    if (!this.current(run)) return;
    let screen: string | null | undefined;
    let glyph = '';
    try {
      screen = this.deps.capture();
      glyph = this.deps.glyph();
    } catch {
      // An unreadable pane supplies no evidence.
    }
    if (!this.current(run)) return;
    const decision = run.check.observe(id, screen, glyph);
    if (!decision) return;
    if ('outcome' in decision) {
      this.pending = undefined;
      this.log(decision.log);
      this.notify(run, decision.outcome);
      return;
    }
    this.log(decision.log);
    if (!this.current(run) || !run.check.beginEnter()) return;
    try {
      await this.deps.sendEnter();
    } catch {
      // The next scheduled observation decides whether the prompt was taken.
    }
    run.check.enterFinished();
    this.schedule(run);
  }

  private current(run: Submission): boolean {
    if (this.pending !== run) return false;
    try {
      if (this.deps.admitted?.() !== false) return this.pending === run;
    } catch {
      // An unavailable authority check cannot authorize another Enter.
    }
    if (this.pending === run) {
      this.pending = undefined;
      this.stop(run);
    }
    return false;
  }

  private log(message?: string): void {
    if (!message) return;
    try {
      this.deps.log?.(message);
    } catch {
      // Logging does not own the check.
    }
  }

  private notify(run: Submission, outcome: SubmitOutcome): void {
    try {
      run.onOutcome?.(outcome);
    } catch {
      // Bookkeeping does not own the check.
    }
  }

  private stop(run: Submission): void {
    if (run.check.cancel()) this.notify(run, 'unverified');
  }

  /** A check is still deciding about the prompt it was armed for. */
  get armed(): boolean {
    return this.pending !== undefined;
  }

  cancel(): void {
    const run = this.pending;
    this.pending = undefined;
    if (run) this.stop(run);
  }
}
