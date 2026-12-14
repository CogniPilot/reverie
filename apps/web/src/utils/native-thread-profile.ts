/** Independent native thread representation and explicit reboot offer policy. */
import { resolvedStockProtocol } from './resolved-stock-protocol.js';
import {
  NATIVE_THREAD_PROFILES,
  nativeRebootSelection,
  type NativeThreadProfile,
  type NativeThreadState,
  type ThreadRestoreLaunchConfig,
} from '../native-thread-policy.js';

type StockProtocol = ReturnType<typeof resolvedStockProtocol>;

function profileOf(pair: StockProtocol): Readonly<NativeThreadProfile> | undefined {
  const name = pair?.shipped.launch.threadStateProfile;
  if (!pair || !name || pair.entry.launch.threadStateProfile !== name) return undefined;
  return NATIVE_THREAD_PROFILES[name];
}
function policyOf(pair: StockProtocol) {
  const policy = pair?.shipped.capabilities.rebootRestore;
  return pair && policy && pair.entry.capabilities.rebootRestore === policy ? policy : undefined;
}
export function nativeThreadProfile(mode: string | undefined): Readonly<NativeThreadProfile> | undefined {
  return mode ? profileOf(resolvedStockProtocol(mode)) : undefined;
}
export function observedStockThreadProtocol(mode: string) {
  const pair = resolvedStockProtocol(mode);
  const permission = mode === 'claude' ? pair?.shipped.launch.params.claudeMode : undefined;
  return {
    profile: profileOf(pair)?.name,
    reboot: policyOf(pair),
    claudeMode: permission?.type === 'enum' ? permission.default : undefined,
  };
}
export function rebootResumeTarget(state: NativeThreadState & { mode?: string }): string | undefined {
  return nativeRebootSelection(state, observedStockThreadProtocol(state.mode ?? 'claude'))?.target;
}
export function rebootRestoreLaunchConfig(
  state: NativeThreadState & { mode?: string },
  target: string
): ThreadRestoreLaunchConfig {
  const selection = nativeRebootSelection(state, observedStockThreadProtocol(state.mode ?? 'claude'));
  if (!selection)
    throw new Error('The saved runtime no longer has a supported reboot restore protocol');
  return NATIVE_THREAD_PROFILES[selection.profile].project(state, target);
}
