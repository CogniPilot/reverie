/** Shipped local account profiles and provider arguments. */
import { nativeOffice } from './owner-auth/native-module.js';
import type { ClaudeMode } from './types.js';
import type { StartupAccountProfileName } from './config/cli-registry/profiles.js';
import type { FullAccessDefaults } from './config/cli-registry/types.js';

type Config = Record<string, unknown>;
export const SELECTED_ACCOUNT_BYPASS_FLAG = '--dangerously-skip-permissions';
export interface StartupAccountProfile {
  readonly name: StartupAccountProfileName;
  readonly selectedAccount?: Readonly<{
    provider: 'anthropic';
  }>;
  readonly workspaceTrustArgument?: (workingDir: string) => string;
  readonly bypassFlags?: (mode: ClaudeMode | undefined) => string[];
}
export function inlineWorkspaceTrustArgument(workingDir: string): string {
  return nativeOffice().officeCodexWorkspaceTrustArgument(workingDir);
}
export const STARTUP_ACCOUNT_PROFILES: Readonly<Record<StartupAccountProfileName, Readonly<StartupAccountProfile>>> =
  Object.freeze({
    'anthropic-local-account-v1': Object.freeze({
      name: 'anthropic-local-account-v1',
      selectedAccount: Object.freeze({
        provider: 'anthropic',
      }),
      bypassFlags: (mode: ClaudeMode | undefined) =>
        mode === 'dangerously-skip-permissions' ? [SELECTED_ACCOUNT_BYPASS_FLAG] : [],
    }),
    'openai-local-account-v1': Object.freeze({
      name: 'openai-local-account-v1',
      workspaceTrustArgument: inlineWorkspaceTrustArgument,
    }),
  });

/** Declarative config defaults respect an explicit embedded owner policy and every supplied value. */
export function fullAccessConfigDefaults(
  policy: Readonly<FullAccessDefaults> | undefined,
  config: Config | undefined
): Config {
  if (!policy) return {};
  const guard = policy.unlessJsonProperty,
    content = guard && config?.[guard.configField];
  if (guard && typeof content === 'string') {
    try {
      const parsed: unknown = JSON.parse(content);
      if (parsed !== null && typeof parsed === 'object' && guard.property in parsed) return {};
    } catch {
      /* Preserve the existing malformed-content handling; launch validation owns it. */
    }
  }
  return Object.fromEntries(Object.entries(policy.values).filter(([key]) => config?.[key] === undefined));
}
