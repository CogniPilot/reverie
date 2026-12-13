/** Plan burn API types, move estimates and cost telemetry. */
import { promises as fs } from 'node:fs';

export interface CostSample {
  at: number;
  /** Cumulative USD the session has reported since its process started; a drop means it restarted. */
  cost: number;
}

/** Kept long enough for a day of accuracy checks against the weekly readings. */
export const COST_HISTORY_MS = 26 * 3600 * 1000;
/** At most one sample per session per minute. */
export const COST_SAMPLE_MS = 60 * 1000;
const HOUR_MS = 3600 * 1000;

const round = (n: number, places: number): number => Math.round(n * 10 ** places) / 10 ** places;

/** Append one reading: one per minute (the newest in a minute replaces the last), older than the retention dropped. */
export function addCostSample(samples: CostSample[], sample: CostSample): CostSample[] {
  const kept = samples.filter((s) => s.at > sample.at - COST_HISTORY_MS && s.at <= sample.at);
  const last = kept[kept.length - 1];
  if (last && sample.at - last.at < COST_SAMPLE_MS) kept[kept.length - 1] = sample;
  else kept.push(sample);
  return kept;
}

export type PlanTier = '1x' | '5x' | '20x';

export interface PlanConversion {
  /** Weekly points per work unit (USD), the posterior median. */
  pctPerUsd: number;
  /** About a one-sigma band: the posterior median divided and multiplied by its spread. */
  low: number;
  high: number;
  /** 'prior' until the plan's own readings give an observation, then 'learned'. */
  basis: 'prior' | 'learned';
  tier: PlanTier | null;
}

export interface ConversionFit {
  /** Mean absolute error of the hourly predicted rise (factor × the sessions' cost) against the observed rise, points/h. */
  maePerHour: number;
  /** Mean of predicted minus observed, points/h: negative when the plan rises faster than its reporting sessions explain. */
  biasPerHour: number;
  /** Hours compared. */
  n: number;
}

export interface BurnCheck {
  /** Mean absolute error, weekly points, of the 1-hour prediction from the realtime rate (factor × the sessions' cost rate). */
  realtime: number;
  /** The same for the existing 6-hour weekly slope. */
  steady: number;
  /** Prediction times scored; both rates are scored at the same times. */
  n: number;
}

export interface AgentBurn {
  sessionId: string;
  name: string;
  /** USD per hour over the last 30 minutes; null when the readings are too close together to tell. */
  usdPerHour: number | null;
  /** Weekly points per hour of this plan; null without a rate. */
  pctPerHour: number | null;
  /** Fraction of the plan's reported cost rate, 0-1; null when the plan has no reported cost right now. */
  share: number | null;
}

export interface PlanAgentBurn {
  /** Weekly points per work unit (USD) on this plan, with its uncertainty band. */
  conversion: PlanConversion;
  /** Hourly fit of factor × session cost against the plan's observed rise. */
  fit: ConversionFit | null;
  /** Out-of-sample 1-hour prediction error of the realtime rate and of the 6-hour slope. */
  burnCheck: BurnCheck | null;
  /** The plan's weekly points per hour from its sessions' last 30 minutes, with the conversion's band. */
  realtimePerHour: number;
  realtimeLow: number;
  realtimeHigh: number;
  /** Summed USD per hour of the sessions on this plan that have a rate. */
  usdPerHour: number;
  agents: AgentBurn[];
}

export interface PlanSide {
  used: number | null;
  /** Weekly points per hour now, and with the move. */
  rateNow: number | null;
  rateAfter: number | null;
  /** Projected weekly percent at the plan's budget stop, now and with the move (capped at 100). */
  endNow: number | null;
  endAfter: number | null;
  /** When the projection with the move reaches 100 %, if before the stop (epoch ms). */
  runsOutAfter: number | null;
}

/** One side of a move: a plan whose rate changes by `deltaPerHour` weekly points per hour until its budget stop. */
export function projectSide(input: {
  used: number | null;
  rate: number | null;
  deltaPerHour: number | null;
  budgetStop: number | null;
  now: number;
}): PlanSide {
  const hours = input.budgetStop === null ? null : Math.max(0, (input.budgetStop - input.now) / HOUR_MS);
  const after = input.rate === null || input.deltaPerHour === null ? null : Math.max(0, input.rate + input.deltaPerHour);
  const end = (rate: number | null) =>
    input.used === null || rate === null || hours === null ? null : round(Math.min(100, input.used + rate * hours), 1);
  const runsOutAfter =
    input.used !== null && after !== null && after > 0 && hours !== null && input.used + after * hours > 100
      ? input.now + Math.max(0, ((100 - input.used) / after) * HOUR_MS)
      : null;
  return { used: input.used, rateNow: input.rate, rateAfter: after, endNow: end(input.rate), endAfter: end(after), runsOutAfter };
}

export interface MovePlan {
  used: number | null;
  /** The plan's weekly points per hour before the move (its realtime or steady rate). */
  rate: number | null;
  conversion: PlanConversion;
  budgetStop: number | null;
}

/**
 * Moving a session that does `usdPerHour` work units an hour from plan `from` to plan `to`, assuming it keeps that pace:
 * the plan left loses that work at its own conversion and the plan joined gains it at the joined plan's conversion, so a
 * move between tiers or providers is converted by both plans' factors. `endAfterLow`/`endAfterHigh` carry each
 * conversion's band.
 */
export function moveImpact(input: { usdPerHour: number; from: MovePlan; to: MovePlan; now: number }): {
  left: PlanSide & { endAfterLow: number | null; endAfterHigh: number | null };
  joined: PlanSide & { endAfterLow: number | null; endAfterHigh: number | null };
} {
  const side = (plan: MovePlan, sign: 1 | -1) => {
    const at = (factor: number) =>
      projectSide({ used: plan.used, rate: plan.rate, deltaPerHour: sign * input.usdPerHour * factor, budgetStop: plan.budgetStop, now: input.now });
    const mid = at(plan.conversion.pctPerUsd);
    // Leaving, the higher factor removes more; joining, it adds more: the band's ends swap with the sign.
    const lo = at(sign > 0 ? plan.conversion.low : plan.conversion.high).endAfter;
    const hi = at(sign > 0 ? plan.conversion.high : plan.conversion.low).endAfter;
    return { ...mid, endAfterLow: lo, endAfterHigh: hi };
  };
  return { left: side(input.from, -1), joined: side(input.to, 1) };
}

/** Per-session cost samples from the status line, persisted beside the plan usage history. */
export class PlanCostTracker {
  private samples: Record<string, CostSample[]> | null = null;
  private saving: Promise<void> = Promise.resolve();
  private lastSave = 0;

  constructor(private readonly file: string, private readonly now: () => number = Date.now) {}

  private async load(): Promise<Record<string, CostSample[]>> {
    if (this.samples) return this.samples;
    try {
      const raw = JSON.parse(await fs.readFile(this.file, 'utf8')) as unknown;
      this.samples = raw && typeof raw === 'object' && !Array.isArray(raw) ? (raw as Record<string, CostSample[]>) : {};
    } catch {
      this.samples = {};
    }
    return this.samples;
  }

  /** Record one status-line cost report; ignores anything that is not a finite, non-negative number. */
  async record(sessionId: string, cost: unknown): Promise<void> {
    if (typeof cost !== 'number' || !Number.isFinite(cost) || cost < 0 || !sessionId) return;
    const samples = await this.load();
    const at = this.now();
    samples[sessionId] = addCostSample(samples[sessionId] ?? [], { at, cost });
    for (const id of Object.keys(samples)) {
      const last = samples[id].at(-1);
      if (!last || last.at <= at - COST_HISTORY_MS) delete samples[id];
    }
    if (at - this.lastSave >= COST_SAMPLE_MS) {
      this.lastSave = at;
      const snapshot = JSON.stringify(samples);
      this.saving = this.saving
        .then(async () => {
          const tmp = `${this.file}.${process.pid}.tmp`;
          await fs.writeFile(tmp, snapshot, { mode: 0o600 });
          await fs.rename(tmp, this.file);
        })
        .catch(() => {});
    }
  }

  /** A copy of every session's samples. */
  async snapshot(): Promise<Record<string, CostSample[]>> {
    return structuredClone(await this.load());
  }

  /** A copy of one session's samples (empty when it has never reported). */
  async costs(sessionId: string): Promise<CostSample[]> {
    return structuredClone((await this.load())[sessionId] ?? []);
  }

  /** Test hook: wait for the pending write. */
  flushed(): Promise<void> {
    return this.saving;
  }
}
