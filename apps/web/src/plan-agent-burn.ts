/** Plan burn API types and cost telemetry. */
import { nativeOffice } from './owner-auth/native-module.js';

export interface CostSample {
  at: number;
  /** Cumulative USD the session has reported since its process started; a drop means it restarted. */
  cost: number;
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

interface PlanMoveSide {
  id: string;
  label: string;
  rateBasis: 'realtime' | 'steady' | 'none';
  conversion: PlanConversion;
  used: number | null;
  rateNow: number;
  rateAfter: number;
  endNow: number | null;
  endAfter: number | null;
  endAfterLow: number | null;
  endAfterHigh: number | null;
  runsOutAfter: number | null;
}

export interface PlanMoveImpact {
  sessionId: string;
  usdPerHour: number;
  from: PlanMoveSide;
  to: PlanMoveSide;
}

/** Status-line transport for the native cost history. */
export class PlanCostTracker {
  private native?: InstanceType<ReturnType<typeof nativeOffice>['OfficePlanCost']>;

  constructor(private readonly root: string, private readonly now?: () => number) {}

  private service() {
    return (this.native ??= new (nativeOffice().OfficePlanCost)(this.root));
  }

  async record(sessionId: string, cost: unknown): Promise<void> {
    if (typeof cost === 'number') await this.service().record(sessionId, cost, this.now?.());
  }

  async snapshot(): Promise<Record<string, CostSample[]>> {
    return JSON.parse(await this.service().snapshot()) as Record<string, CostSample[]>;
  }

  flushed(): Promise<void> {
    return this.service().flush();
  }
}
