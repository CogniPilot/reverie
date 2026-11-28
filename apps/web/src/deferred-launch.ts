/**
 * One-time permissions, held in this office process only, for a quick start that makes and saves a session without
 * launching its agent.
 *
 * The laptop runtime launches an employee's agent in the employee's own laptop, through the laptop's set-up. A hire
 * in that runtime therefore makes the employee's session the ordinary way (case folder, recipe, saved state) and must
 * not start the agent inside the office. The hire's own composition issues one token per request and the quick start
 * consumes it; a token that this process did not issue, or that was used once, is refused. No HTTP caller can name
 * one: tokens exist only in this object and are never written anywhere.
 */
import { randomUUID } from 'node:crypto';

export class DeferredLaunches {
  readonly #issued = new Set<string>();

  /** A token for exactly one quick start. `release` it when that request has returned. */
  issue(): string {
    const token = randomUUID();
    this.#issued.add(token);
    return token;
  }

  /** True once for a token this object issued and nobody has consumed. */
  consume(token: string): boolean {
    return this.#issued.delete(token);
  }

  release(token: string): void {
    this.#issued.delete(token);
  }
}
