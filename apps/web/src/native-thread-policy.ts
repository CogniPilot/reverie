/** Node transport for the native provider thread codecs. */
import type { CodexConfig, SessionState } from './types.js';
import { THREAD_STATE_BINDINGS, type ThreadStateProfileName } from './config/cli-registry/profiles.js';
import { nativeOffice } from './owner-auth/native-module.js';

export type NativeThreadState = Partial<
  Pick<SessionState, 'id' | 'claudeSessionChain' | 'resumeSessionId' | 'codexConfig' | 'openCodeConfig'>
>;
export interface ThreadRestoreLaunchConfig {
  resumeSessionId?: string;
  codexConfig?: CodexConfig;
}
export interface NativeThreadProfile {
  readonly name: ThreadStateProfileName;
  readonly kind: (typeof THREAD_STATE_BINDINGS)[ThreadStateProfileName]['kind'];
  read(state: NativeThreadState): string | undefined;
  project(state: NativeThreadState, target: string): ThreadRestoreLaunchConfig;
}

function threadWire({ id, claudeSessionChain, resumeSessionId, codexConfig, openCodeConfig }: NativeThreadState): string {
  return JSON.stringify({ id, claudeSessionChain, resumeSessionId, codexConfig, openCodeConfig });
}

function threadProfile(name: ThreadStateProfileName): Readonly<NativeThreadProfile> {
  return Object.freeze({
    name,
    kind: THREAD_STATE_BINDINGS[name].kind,
    read(state: NativeThreadState): string | undefined {
      const wire = nativeOffice().officeNativeThreadRead(name, threadWire(state));
      return wire == null ? undefined : JSON.parse(wire) as string;
    },
    project(state: NativeThreadState, target: string): ThreadRestoreLaunchConfig {
      const config = JSON.parse(
        nativeOffice().officeNativeThreadLaunch(name, threadWire(state), JSON.stringify(target))
      ) as ThreadRestoreLaunchConfig;
      // Restore the existing own properties whose undefined values JSON omits.
      const codexConfig = name === 'nested-resume-v1'
        ? { ...state.codexConfig, ...config.codexConfig, resumeSessionId: config.codexConfig?.resumeSessionId }
        : state.codexConfig;
      return { resumeSessionId: config.resumeSessionId, codexConfig };
    },
  });
}

export const NATIVE_THREAD_PROFILES = Object.freeze({
  'conversation-chain-v1': threadProfile('conversation-chain-v1'),
  'nested-resume-v1': threadProfile('nested-resume-v1'),
  'forkable-continue-v1': threadProfile('forkable-continue-v1'),
});

export function conversationChainTarget(
  state: Pick<SessionState, 'id' | 'claudeSessionChain' | 'resumeSessionId'>
): string;
export function conversationChainTarget(state: NativeThreadState): string | undefined;
export function conversationChainTarget(state: NativeThreadState): string | undefined {
  return NATIVE_THREAD_PROFILES['conversation-chain-v1'].read(state);
}

export function nativeRebootSelection(
  state: NativeThreadState,
  protocol: { profile?: ThreadStateProfileName; reboot?: string }
): { profile: ThreadStateProfileName; target: string } | undefined {
  const wire = nativeOffice().officeNativeRebootSelection(threadWire(state), JSON.stringify(protocol));
  return wire == null ? undefined : JSON.parse(wire) as { profile: ThreadStateProfileName; target: string };
}
