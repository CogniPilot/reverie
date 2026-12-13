import { nativeRequest } from './native-request.js';
import {
  PLAN_FALLBACK_POLICY,
  type FallbackPlan,
  type FallbackTargetChoice,
  type FallbackTargetInput,
  type PlanFallbackPolicy,
} from './plan-fallback-policy.js';
import { handlerPath } from './rust-routes/config.js';
import type { PlanForecast, PlanForecastPolicy, PlanSpread, RateShare } from './plan-forecast.js';

type Refusal = { code: string; why: string };
type Selection = { currentAccountId: string; currentProvider: string; lastResort: boolean };
type ForecastPolicy = Pick<PlanForecastPolicy, 'lostMs' | 'minFiveHourOpenMs'>;
type Clock = Pick<FallbackPlan, 'weeklyResetAt' | 'weeklyPerHour' | 'fiveHourResetAt'>;
type Person = { id: string; coordinator: boolean; idleSince?: number };
export type ProjectionInput = { on: number; moved: number };
type Transfer =
  | { kind: 'departure'; provider: string; share: RateShare; arrived: number }
  | { kind: 'return'; from?: { clock: Clock; weekly: number | null; fiveHour: number | null; occupants: number } };
type Rebalance =
  | { kind: 'project'; policy: ForecastPolicy; plans: (null | (ProjectionInput & { clock: Clock }))[] }
  | { kind: 'fit'; policy: ForecastPolicy; plans: (null | { clock: Clock; incoming: Transfer })[]; employees?: Person[] };
type Projection = { forecast: PlanForecast; spread: Omit<PlanSpread, 'forecast'> | null };

type Observations = {
  plans: readonly FallbackPlan[];
  now: number;
  policy?: PlanFallbackPolicy;
  failed?: ReadonlyMap<string, number>;
  refuse?: (plan: FallbackPlan) => string | undefined;
  fit?: { policy: ForecastPolicy; incoming: (plan: FallbackPlan) => Transfer | undefined; employees?: Person[] };
};
interface Reply {
  refusals: (Refusal | null)[];
  destination: { index: number; tier: 'same-provider' | 'other-provider'; lastResort: boolean } | null;
  projections?: (Projection | null)[];
  order?: number[];
}

export function planClock({ weeklyResetAt, weeklyPerHour, fiveHourResetAt }: Clock): Clock {
  return { weeklyResetAt, weeklyPerHour, fiveHourResetAt };
}

function forecastPolicy({ lostMs, minFiveHourOpenMs }: ForecastPolicy): ForecastPolicy {
  return { lostMs, minFiveHourOpenMs };
}

function transferRequest(fit: NonNullable<Observations['fit']>, plans: readonly FallbackPlan[]): Rebalance {
  return {
    kind: 'fit', policy: forecastPolicy(fit.policy),
    employees: fit.employees,
    plans: plans.map((plan) => {
      const incoming = fit.incoming(plan);
      return incoming ? { clock: planClock(plan), incoming } : null;
    }),
  };
}

async function assess(input: Observations, selection?: Selection, projection?: Rebalance): Promise<Reply> {
  const { roomFiveHour, roomWeekly, extraUsageMs, failedTargetMs } = input.policy ?? PLAN_FALLBACK_POLICY;
  const plans = input.plans.map((plan) => {
    const { id, provider, signedIn, unusable, fiveHour, weekly, payPerUse, harness, occupants, extraUsageAt } = plan;
    return {
      id, provider, signedIn, unusable, fiveHour, weekly, payPerUse, harness, occupants, extraUsageAt,
      failedAt: input.failed?.get(id),
      veto: id === selection?.currentAccountId ? undefined : input.refuse?.(plan),
    };
  });
  const request = JSON.stringify({
    now: input.now, plans, policy: { roomFiveHour, roomWeekly, extraUsageMs, failedTargetMs }, selection,
    rebalance: projection ?? (input.fit && transferRequest(input.fit, input.plans)),
  });
  const output = await nativeRequest(handlerPath(process.env), ['--plan-fallback'], request, 4 * 1024 * 1024);
  const reply = JSON.parse(output) as Reply;
  if (reply.refusals.length !== plans.length || (reply.destination && !plans[reply.destination.index]))
    throw Error('The native fallback assessment did not match the plan catalogue');
  const staff = input.fit?.employees;
  if (staff && (!reply.order || reply.order.length !== staff.length || new Set(reply.order).size !== staff.length ||
      reply.order.some((index) => !staff[index]))) {
    throw Error('The native rebalance order did not match the employees on this plan');
  }
  return reply;
}

export async function projectedFallbackPlans(input: Observations & {
  forecastPolicy: ForecastPolicy;
  project: (plan: FallbackPlan, index: number) => ProjectionInput | undefined;
}): Promise<{ refusals: (Refusal | null)[]; projections: (Projection | null)[] }> {
  const projection: Rebalance = {
    kind: 'project', policy: forecastPolicy(input.forecastPolicy),
    plans: input.plans.map((plan, index) => {
      const project = input.project(plan, index);
      return project ? { clock: planClock(plan), ...project } : null;
    }),
  };
  const { refusals, projections } = await assess(input, undefined, projection);
  if (!projections || projections.length !== projection.plans.length ||
      projection.plans.some((request, index) => Boolean(request) !== Boolean(projections[index]))) {
    throw Error('The native rebalance projections did not match the plan catalogue');
  }
  return { refusals, projections };
}

export async function targetRefusals(input: Observations): Promise<(Refusal | null)[]> {
  return (await assess(input)).refusals;
}

export async function chooseFallbackTarget(
  input: FallbackTargetInput & Pick<Observations, 'fit'>,
): Promise<FallbackTargetChoice & { order?: number[] }> {
  const { refusals, destination, order } = await assess(input, {
    currentAccountId: input.currentAccountId, currentProvider: input.currentProvider, lastResort: !!input.lastResort,
  });
  const passed = refusals.flatMap((reason, index) => {
    if (!reason) return [];
    const { id, label } = input.plans[index];
    return [{ id, label, ...reason }];
  });
  if (!destination) return { passed };
  return {
    target: input.plans[destination.index],
    tier: destination.tier,
    ...(destination.lastResort ? { lastResort: true } : {}),
    ...(order ? { order } : {}),
    passed,
  };
}
