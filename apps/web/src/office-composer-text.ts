/** The paired console supplies the clock and rendered composer reads to the Rust ledger. */
import { nativeOffice } from './owner-auth/native-module.js';

export class OfficeComposerText {
  private readonly ledger = new (nativeOffice().OfficeComposerLedger)();

  constructor(private readonly now: () => number = Date.now) {}

  typed(text: string, seen = false): void {
    this.ledger.typed(text, seen, this.now());
  }

  observe(body: string | undefined, turnRunning = false): void {
    this.ledger.observe(body === undefined ? undefined : body.length === 0, turnRunning, this.now());
  }

  holding(): boolean {
    return this.ledger.holding(this.now());
  }

  count(): number {
    return this.ledger.count(this.now());
  }

  latest(): string | undefined {
    return this.ledger.latest() ?? undefined;
  }

  clear(): void {
    this.ledger.clear();
  }

  match(body: string | undefined): string | undefined {
    return body === undefined ? undefined : (this.ledger.matchBody(body) ?? undefined);
  }
}
