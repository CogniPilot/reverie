import { nativeRequest } from './native-request.js';
import {
  PLAN_FALLBACK_POLICY,
  type FallbackPlan,
  type FallbackTargetChoice,
  type FallbackTargetInput,
  type PlanFallbackPolicy,
} from './plan-fallback-policy.js';
import { handlerPath } from './rust-routes/config.js';

type Refusal = { code: string; why: string };
type Selection = { currentAccountId: string; currentProvider: string; lastResort: boolean };
type Observations = {
  plans: readonly FallbackPlan[];
  now: number;
  policy?: PlanFallbackPolicy;
  failed?: ReadonlyMap<string, number>;
  refuse?: (plan: FallbackPlan) => string | undefined;
};
interface Reply {
  refusals: (Refusal | null)[];
  destination: { index: number; tier: 'same-provider' | 'other-provider'; lastResort: boolean } | null;
}

async function assess(input: Observations, selection?: Selection): Promise<Reply> {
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
  });
  const output = await nativeRequest(handlerPath(process.env), ['--plan-fallback'], request, 4 * 1024 * 1024);
  const reply = JSON.parse(output) as Reply;
  if (reply.refusals.length !== plans.length || (reply.destination && !plans[reply.destination.index]))
    throw Error('The native fallback assessment did not match the plan catalogue');
  return reply;
}

export async function targetRefusals(input: Observations): Promise<(Refusal | null)[]> {
  return (await assess(input)).refusals;
}

export async function chooseFallbackTarget(input: FallbackTargetInput): Promise<FallbackTargetChoice> {
  const { refusals, destination } = await assess(input, {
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
    passed,
  };
}
