/**
 * @fileoverview What waits on the owner (open board decisions and open polls the owner has not voted on), and the owner-alert
 * push that tells them. Pushes are batched: at most one per BATCH_MS however many items arrive, and the batch names how many
 * are new. Items present when the server starts are marked as already known, so a restart never buzzes for old cards.
 */
import type { Waiting } from './board-attention.js';
export { waitingForOwner, type Waiting, type WaitingItem } from './board-attention.js';

export const BATCH_MS = 10 * 60_000;

export interface DecisionAlertDeps {
  waiting: () => Waiting;
  /** Sends the push; resolves to how many devices accepted it. */
  alert: (text: string) => Promise<number>;
  now?: () => number;
}

export class DecisionAlerts {
  private known: Set<string> | null = null;
  private lastPush = 0;

  constructor(private readonly deps: DecisionAlertDeps) {}

  /** Call on a change and on a timer. Returns true when a push was sent. */
  async check(): Promise<boolean> {
    const now = (this.deps.now ?? Date.now)();
    const waiting = this.deps.waiting();
    if (this.known === null) {
      this.known = new Set(waiting.items.map((i) => i.key));
      return false;
    }
    const fresh = waiting.items.filter((i) => !this.known!.has(i.key));
    // Answered or cleared items drop out, so a re-opened one would alert again.
    for (const key of [...this.known]) if (!waiting.items.some((i) => i.key === key)) this.known.delete(key);
    if (!fresh.length || now - this.lastPush < BATCH_MS) return false;
    this.lastPush = now;
    for (const i of fresh) this.known.add(i.key);
    const first = fresh[0]!.text.replace(/\s+/g, ' ').slice(0, 120);
    const text =
      fresh.length === 1
        ? `Decision waiting for you: ${first}`
        : `${fresh.length} decisions waiting for you (${waiting.count} in all), newest: ${first}`;
    await this.deps.alert(text).catch(() => 0);
    return true;
  }
}
