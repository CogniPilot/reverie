/**
 * @fileoverview Resume a Codex session whose last turn died because the model was at capacity.
 *
 * When the provider is overloaded Codex does not retry: codex-cli 0.163.0 (measured 2026-10-29 against a mock Responses
 * server returning `server_is_overloaded`, as an HTTP 503 and as a `response.failed` event) ends the turn at once with
 *
 *   ■ Selected model is at capacity. Please try a different model.
 *
 * and then sits at an empty composer. Nothing else will ever wake it, so an employee in the middle of a goal just stops.
 *
 * The rule: when the pane is idle and the LAST transcript line above an empty composer is such an error, type `continue`
 * after a backoff (1, 2, 5, 10, then every 15 minutes, about two hours in all) and give up after that. Every attempt
 * re-reads the screen first, so a person who typed, a session that resumed on its own or any newer output cancels it. Only a
 * line Codex itself drew (column zero, its `■` error mark) counts: an agent quoting the message in an answer is indented
 * under a `•` bullet and is never matched.
 *
 * Pure apart from the injected capture, send, clock and log (test/capacity-stall.test.ts).
 *
 * @module capacity-stall
 */
import { nativeOffice } from './owner-auth/native-module.js';

/** The capacity error that ended the last turn, or null when the screen does not show exactly that. */
export function capacityStallLine(screen: string | null | undefined, glyph: string): string | null {
  return nativeOffice().officeCapacityStallLine(screen ?? undefined, glyph) ?? null;
}

export type CapacityRetryEvent =
  | { kind: 'scheduled'; attempt: number; delayMs: number; line: string }
  | { kind: 'retried'; attempt: number }
  | { kind: 'gave-up'; attempts: number; line: string };

export interface CapacityRetryDeps {
  /** The pane with its SGR codes (composer reads need them), or null when unreadable. */
  capture(): string | null | undefined;
  glyph(): string;
  isWorking(): boolean;
  isStopped(): boolean;
  /** Type the prompt and press Enter, only into an empty composer. */
  send(prompt: string): Promise<boolean>;
  onEvent?(event: CapacityRetryEvent): void;
  log?(message: string): void;
  /** Test seam for the Rust retry schedule. */
  delaysMs?: readonly number[];
}

/** One per session. `check()` on every turn end; `noteOutput()` on streamed output; `destroy()` on teardown. */
export class CapacityRetry {
  readonly #retry: InstanceType<ReturnType<typeof nativeOffice>['OfficeCapacityRetry']>;
  private retryTimer: NodeJS.Timeout | null = null;
  private checkTimer: NodeJS.Timeout | null = null;

  constructor(private readonly deps: CapacityRetryDeps) {
    this.#retry = new (nativeOffice().OfficeCapacityRetry)(deps.delaysMs ? [...deps.delaysMs] : undefined);
  }

  /** Whether something else (a plan move) owns the composer right now; a retry already typing must not press Enter. */
  get paused(): boolean {
    return this.#retry.paused();
  }

  /** Hold retries while something else owns the composer; the returned release is idempotent. */
  pause(): () => void {
    const hold = this.#retry.pause();
    return () => {
      if (this.#retry.release(hold)) this.check();
    };
  }

  /** Streamed output: an error that ends a turn too fast to ever show it working gets looked at too. */
  noteOutput(cleanData: string): void {
    const delay = this.#retry.noteOutput(cleanData);
    if (delay == null) return;
    this.checkTimer = setTimeout(() => { this.checkTimer = null; this.check(true); }, delay);
    this.checkTimer.unref?.();
  }

  /** Read the screen: arm the next retry when the last turn died at capacity, forget the streak when it did not. */
  check(timer = false): void {
    const outcome = this.#retry.check(this.observe(false), timer);
    if (!outcome) return;
    const { attempt, line, delayMs } = outcome;
    if (delayMs == null) {
      this.deps.log?.(`model still at capacity after ${attempt} retries; leaving the session for a person`);
      this.deps.onEvent?.({ kind: 'gave-up', attempts: attempt, line });
      return;
    }
    this.retryTimer = setTimeout(() => void this.fire(), delayMs);
    this.retryTimer.unref?.();
    this.deps.log?.(`last turn ended at model capacity ("${line.slice(0, 80)}"); retry ${attempt}/${this.#retry.limit()} in ${Math.round(delayMs / 1000)}s`);
    this.deps.onEvent?.({ kind: 'scheduled', attempt, delayMs, line });
  }

  private async fire(): Promise<void> {
    this.retryTimer = null;
    const next = this.#retry.fire(this.observe(true));
    if (!next) return;
    const { attempt, prompt } = next;
    const sent = await this.deps.send(prompt).catch(() => false);
    this.deps.log?.(`capacity retry ${attempt}/${this.#retry.limit()}: ${sent ? 'sent' : 'not sent'} "${prompt}"`);
    if (sent) this.deps.onEvent?.({ kind: 'retried', attempt });
  }

  private observe(firing: boolean) {
    const stopped = this.deps.isStopped();
    const working = this.deps.isWorking();
    if (!this.#retry.canObserve(stopped, working, firing)) return { stopped, working, glyph: '' };
    return { stopped, working, screen: this.deps.capture() ?? undefined, glyph: this.deps.glyph() };
  }

  destroy(): void {
    if (this.retryTimer) clearTimeout(this.retryTimer);
    if (this.checkTimer) clearTimeout(this.checkTimer);
    this.retryTimer = null;
    this.checkTimer = null;
    this.#retry.destroy();
  }
}
