/** Pure account-replacement codecs. These describe a protocol; they grant no runtime authority. */
import type { ClaudeMode, NiceConfig, SessionState } from './types.js';
import type { RuntimeRecipe } from './expert-runtime-recipe.js';
import type { AccountReplacementProfileName } from './config/cli-registry/profiles.js';

export interface RuntimeRefreshPolicy {
  claudeMode?: ClaudeMode;
  allowedTools?: string;
  niceConfig?: NiceConfig;
  envOverrides?: Record<string, string>;
}
export interface AccountReplacementProfile {
  readonly name: AccountReplacementProfileName;
  readonly harness: 'claude' | 'codex';
  readonly provider: 'anthropic' | 'openai';
  model(saved: SessionState): string | undefined;
  freshState<T extends SessionState>(saved: T): T;
  freshRecipe<T extends RuntimeRecipe>(recipe: T): T;
  composerReadyFallback(text: string, strictComposer: (screen: string) => boolean): boolean;
}
function freshState<T extends SessionState>(saved: T): T {
  const next = structuredClone(saved);
  delete next.resumeSessionId;
  delete next.runtimeThreads;
  delete next.claudeSessionChain;
  delete next.claudeSessionIdPending;
  return next;
}
function freshRecipe<T extends RuntimeRecipe>(recipe: T): T {
  return { ...structuredClone(recipe), runtimeThreads: {} };
}
export const ACCOUNT_REPLACEMENT_PROFILES: Readonly<
  Record<AccountReplacementProfileName, Readonly<AccountReplacementProfile>>
> = Object.freeze({
  'anthropic-account-v1': Object.freeze({
    name: 'anthropic-account-v1',
    harness: 'claude',
    provider: 'anthropic',
    model: (saved: SessionState) => saved.model,
    freshState,
    freshRecipe,
    composerReadyFallback: (text: string, strictComposer: (screen: string) => boolean) => strictComposer(text),
  }),
  'openai-account-v1': Object.freeze({
    name: 'openai-account-v1',
    harness: 'codex',
    provider: 'openai',
    model: (saved: SessionState) => saved.codexConfig?.model,
    freshState: <T extends SessionState>(saved: T): T => {
      const next = freshState(saved);
      if (next.codexConfig) delete next.codexConfig.resumeSessionId;
      return next;
    },
    freshRecipe: <T extends RuntimeRecipe>(recipe: T): T => {
      const next = freshRecipe(recipe);
      if (next.configs.codexConfig) delete next.configs.codexConfig.resumeSessionId;
      return next;
    },
    composerReadyFallback: () => false,
  }),
});
