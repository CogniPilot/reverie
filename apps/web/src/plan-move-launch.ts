import type { PlanAccount } from './plan-accounts.js';
import type { SessionState } from './types.js';
import { PlanMoveError, type PlanMoveInput } from './plan-move.js';
import { observedSessionEnvironmentPolicy, sessionModeIds, type CreateSessionSchema } from './web/schemas.js';
import type { RuntimeRefreshPolicy } from './account-replacement-policy.js';
import { nativeOffice } from './owner-auth/native-module.js';
import {
  accountReplacementProfile,
  accountReplacementForProvider,
  accountReplacementRefusal,
} from './utils/account-replacement-profile.js';
import { nativeThreadProfile } from './utils/native-thread-profile.js';

export type { RuntimeRefreshPolicy } from './account-replacement-policy.js';

export type BoxedPlanTarget = {
  sessionId: string;
  owner: string | undefined;
  at: number;
  expectedTemplateDigest?: string;
};
export type BoxedPlanContext =
  | { kind: 'template'; sourceState: 'running' | 'stopped' }
  | { kind: 'resolved'; nativeId: string | null };

export function planMoveHarness(account: Pick<PlanAccount, 'provider'>): 'codex' | 'claude' {
  const profile = accountReplacementForProvider(account.provider);
  if (!profile) throw new PlanMoveError('Choose a plan with a supported harness');
  return profile.harness;
}

export function runtimeRefreshDigest(
  saved: SessionState,
  account: PlanAccount,
  policy: RuntimeRefreshPolicy = {}
): string {
  return renderPlanMoveRecipe<string>('refresh-digest', saved, account, policy);
}

export function planMoveLaunch(
  saved: SessionState,
  account: PlanAccount,
  input: PlanMoveInput,
  policy: RuntimeRefreshPolicy = {}
) {
  const launch = renderPlanMoveRecipe<ReturnType<typeof CreateSessionSchema.parse>>(
    'launch', saved, account, policy, input
  );
  return { ...launch, workingDir: launch.workingDir, name: launch.name };
}

export function renderPlanMoveRecipe<T>(
  operation: 'refresh-digest' | 'launch' | 'boxed',
  saved: SessionState,
  account: PlanAccount,
  policy: RuntimeRefreshPolicy,
  input?: Readonly<PlanMoveInput>,
  boxed?: BoxedPlanTarget & { context: BoxedPlanContext }
): T {
  const wire = JSON.stringify({ operation, input, boxed, ...planMoveRecipeInputs(saved, account, policy) });
  try {
    return JSON.parse(nativeOffice().officePlanMoveRecipe(wire)) as T;
  } catch (error) {
    throw new PlanMoveError(error instanceof Error ? error.message : 'Invalid plan move recipe data');
  }
}

/** Observe the installed stock registry and exact source/account recipe data. */
export function planMoveRecipeInputs(saved: SessionState, account: PlanAccount, policy: RuntimeRefreshPolicy) {
  const sourceProfile = accountReplacementProfile(saved.mode);
  const targetProfile = accountReplacementForProvider(account.provider);
  const { id, mode, name, workingDir, codexConfig, subscriptionProfile, model, effort, advisorModel,
    resumeSessionId, claudeSessionChain } = saved;
  const { id: accountId, provider, profileId, configDir, realDir, isDefault } = account;
  return {
    policy,
    source: {
      id, mode, name, workingDir, codexConfig, subscriptionProfile, model, effort, advisorModel,
      resumeSessionId, claudeSessionChain,
      remote: Boolean(saved.remote), docker: Boolean(saved.docker), customModel: Boolean(saved.customModel),
    },
    account: {
      id: accountId, provider, profileId, configDir, realDir, isDefault,
      profile: account.profile && { id: account.profile.id, label: account.profile.label },
    },
    registry: {
      sourceProfile: sourceProfile?.name,
      targetProfile: targetProfile?.name,
      sourceRefusal: accountReplacementRefusal(mode),
      sourceThread: nativeThreadProfile(mode)?.name,
      targetThread: nativeThreadProfile(targetProfile?.harness)?.name,
      enabledModes: sessionModeIds(),
      ...observedSessionEnvironmentPolicy(),
    },
  };
}
