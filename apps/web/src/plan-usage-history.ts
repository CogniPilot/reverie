import { resolve } from 'node:path';
import { nativeRequest } from './native-request.js';
import type { PlanBurn } from './board-types.js';
import type { PlanPace, UsageSample } from './plan-pace.js';
import { handlerPath } from './rust-routes/config.js';

export type UsageHistory = Record<string, UsageSample[]>;

type Reading = { account: string; weekly: number; resetAt?: number };
export type UsageObservation = Reading & ({ source: 'provider' } | { source: 'statusline'; asOf: number });

type Window = { usedPercent: number; resetAt: number | null };
export interface PlanForecastRequest {
  account: string;
  signedIn: boolean;
  fiveHour?: Window;
  sevenDay?: Window;
  bankedExpiry?: number | null;
  allowSavedReading: boolean;
  includePoints: boolean;
}

interface ForecastReceipt {
  pace: PlanPace;
  savedReadingAt: number | null;
  points?: PlanBurn['points'];
}

interface Reply {
  history: UsageHistory | null;
  pending: UsageHistory;
  saved: boolean;
  errorCode: string | null;
  staleBefore: number;
  forecasts: Record<string, ForecastReceipt>;
}

/** Retains the native receipt and queues requests while the console is running. */
export class PlanUsageHistory {
  private chain: Promise<unknown> = Promise.resolve();
  private history: UsageHistory = {};
  private pending: UsageHistory = {};
  private readonly root: string;
  savedAt: number | null = null;
  error: string | null = null;

  constructor(root: string) {
    this.root = resolve(root);
  }

  refresh(at: number, observations: UsageObservation[], forecasts: PlanForecastRequest[] = []) {
    const reply = this.chain.then(() => this.exchange(at, observations, forecasts));
    this.chain = reply.catch(() => {});
    return reply;
  }

  async settled(): Promise<void> {
    await this.chain;
  }

  private async exchange(at: number, observations: UsageObservation[], forecasts: PlanForecastRequest[]) {
    let staleBefore: number | null = null;
    let projections: Reply['forecasts'] = {};
    try {
      const input = JSON.stringify({ root: this.root, at, observations, pending: this.pending, forecasts });
      const output = await nativeRequest(
        handlerPath(process.env), ['--plan-usage-history'], input, 32 * 1024 * 1024 + 1024
      );
      const reply = JSON.parse(output) as Reply;
      if (reply.history) this.history = reply.history;
      this.pending = reply.pending;
      if (reply.saved) this.savedAt = Date.now();
      staleBefore = reply.staleBefore;
      projections = reply.forecasts;
      this.noteError(reply.errorCode);
    } catch {
      this.noteError('NATIVE_UNAVAILABLE');
    }
    return { history: this.history, staleBefore, error: this.error, savedAt: this.savedAt, projections };
  }

  private noteError(code: string | null): void {
    const message = code === null ? null
      : code === 'NATIVE_UNAVAILABLE' ? 'Usage history service is unavailable. Showing the last available history.'
      : `Usage history could not be saved (${code}); new samples live only until the server restarts.`;
    if (message && message !== this.error) console.warn(`[plans] ${message}`);
    this.error = message;
  }
}
