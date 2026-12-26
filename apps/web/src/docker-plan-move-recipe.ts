import type { PlanAccount } from './plan-accounts.js';
import type { PlanMoveInput } from './plan-move.js';
import { getCli } from './config/cli-registry/registry.js';
import {
  renderPlanMoveRecipe, type BoxedPlanContext, type BoxedPlanTarget, type RuntimeRefreshPolicy,
} from './plan-move-launch.js';
import type { RuntimeRecipe } from './expert-runtime-recipe.js';
import type { SessionState } from './types.js';

/** Adapt native recipe data to the paired session store's own-property shape. */
export function dockerPlanMoveTargetRecipe(
  source: SessionState,
  account: PlanAccount,
  input: Readonly<PlanMoveInput>,
  target: BoxedPlanTarget,
  policy: RuntimeRefreshPolicy,
  context: BoxedPlanContext
) {
  const result = renderPlanMoveRecipe<{
    saved: SessionState & { __envOverrides?: Record<string, string> };
    recipe: RuntimeRecipe;
    templateDigest: string;
  }>('boxed', source, account, policy, input, { ...target, context });

  const { saved, recipe } = result;
  // The paired store compares its original JS object, including undefined own
  // properties that the native JSON transport omits.
  Object.assign(saved, {
    owner: saved.owner,
    name: saved.name,
    model: saved.model,
    effort: saved.effort,
    advisorModel: saved.advisorModel,
    subscriptionProfile: saved.subscriptionProfile,
    codexConfig: saved.codexConfig,
    __envOverrides: saved.__envOverrides,
    ...(saved.mode !== undefined && getCli(saved.mode)?.capabilities.permissionLaunchFields === 'claude-mode' ? { claudeMode: saved.claudeMode, allowedTools: saved.allowedTools } : {}),
  });
  Object.assign(recipe, {
    model: recipe.model, effort: recipe.effort, subscriptionProfile: recipe.subscriptionProfile,
    customModel: recipe.customModel, runtimeThreads: recipe.runtimeThreads,
  });
  return Object.freeze(result);
}
