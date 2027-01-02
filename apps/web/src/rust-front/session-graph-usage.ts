/** Live accounting stays with the original Rust session across runtime changes. */
import type { NativeSessionUsage, NativeUsageUpdate } from '../owner-auth/native-module.js';
import { units } from './document-transfer.js';
import { numberFromWire, scalar } from './wire-number.js';

type Row = Record<string, unknown>;
const optional = (value?: number) => value === undefined ? null : scalar(value);
function counts(row: Row) {
  return { inputTokens: numberFromWire(row.inputTokens), outputTokens: numberFromWire(row.outputTokens) };
}

export class FrontSessionUsage implements NativeSessionUsage {
  constructor(private readonly call: (request: Row) => Row) {}
  private request(kind: string, fields: Row = {}, expected = 'done'): Row {
    const reply = this.call({ kind, ...fields });
    if (reply.kind !== expected) throw new Error('Invalid session usage response');
    return reply;
  }
  private read(): Row { return this.request('read', {}, 'read'); }
  get totals() {
    const row = this.read();
    return { ...counts(row), totalCost: numberFromWire(row.totalCost) };
  }
  get totalTokens(): number { return numberFromWire(this.read().totalTokens); }
  pendingDailyDelta() {
    const { pending } = this.read();
    if (pending === null) return null;
    if (typeof pending !== 'object' || Array.isArray(pending)) throw new Error('Invalid daily usage delta');
    return counts(pending as Row);
  }
  clearTokens(): void { this.request('clearTokens'); }
  observeTranscript(input?: number, output?: number): void {
    this.request('observeTranscript', { input: optional(input), output: optional(output) });
  }
  observeResultCost(cost: number): void { this.request('observeResultCost', { cost: scalar(cost) }); }
  finishPrompt(cost?: number): number {
    return numberFromWire(this.request('finishPrompt', { cost: optional(cost) }, 'finished').cost);
  }
  observeStatus(text: string): NativeUsageUpdate {
    const { updated, warning } = this.request('observeStatus', { text: units(text) }, 'status');
    if (typeof updated !== 'boolean' || (warning !== null && typeof warning !== 'string'))
      throw new Error('Invalid session usage status');
    return { updated, warning };
  }
}
