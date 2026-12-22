import { resolve } from 'node:path';
import { nativeOffice } from './owner-auth/native-module.js';
import type { PlanBurn } from './board-types.js';
import type { PlanMoveImpact } from './plan-agent-burn.js';
import type { PlanRow } from './plan-accounts.js';
import type { UsageSample } from './plan-pace.js';
import type { SubscriptionProvider } from './subscription-profiles.js';

const SERVER_STARTED_AT = Date.now() - Math.round(process.uptime() * 1000);

export type UsageHistory = Record<string, UsageSample[]>;

type Reading = { account: string; weekly: number; resetAt?: number };
export type UsageObservation = Reading & ({ source: 'provider' } | { source: 'statusline'; asOf: number });

export type PlanMoveQuery = { sessionId: string; toId: string };

interface Reply {
  history: UsageHistory;
  savedAt: number | null;
  error: string | null;
  warning?: string;
  staleBefore: number | null;
}

interface RowsReply {
  accounts: PlanRow[];
  points: Record<string, PlanBurn['points']>;
  impact: PlanMoveImpact | null;
  suggestions: Partial<Record<SubscriptionProvider, string>>;
}

/** The console transport for the shared native history service. */
export class PlanUsageHistory {
  private native?: InstanceType<ReturnType<typeof nativeOffice>['OfficePlanHistory']>;
  private readonly root: string;

  constructor(root: string) {
    this.root = resolve(root);
  }

  async refresh(at: number, observations: UsageObservation[]) {
    const wire = await this.service().refresh(JSON.stringify({ at, observations }));
    const { warning, ...view } = JSON.parse(wire) as Reply;
    if (warning) console.warn(`[plans] ${warning}`);
    return view;
  }

  async rows(request: unknown): Promise<RowsReply> {
    return JSON.parse(await this.service().rows(JSON.stringify(request))) as RowsReply;
  }

  private service() {
    return (this.native ??= new (nativeOffice().OfficePlanHistory)(this.root, SERVER_STARTED_AT));
  }

  settled(): Promise<void> {
    return this.native?.settled() ?? Promise.resolve();
  }
}
