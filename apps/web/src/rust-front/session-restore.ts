import { legacyThreadBinding } from '../legacy-thread-binding.js';
import type { MuxSession } from '../mux-interface.js';
import {
  nativeOffice, type NativeEnvEntry, type NativeRestoreTarget, type NativeSessionEnvironment, type NativeSessionRuntime, type NativeSessionTab,
  type NativeSessionTerminal, type NativeSessionUsage, type RestoredSessionAutomation,
} from '../owner-auth/native-module.js';
import type { Session } from '../session.js';
import type { CustomModelBookkeeping, SessionState } from '../types/session.js';

type RestoreConfig = ConstructorParameters<typeof Session>[0];

export function bootSessionConfig(mux: MuxSession, saved: SessionState | null | undefined): RestoreConfig | undefined {
  const wire = nativeOffice().officeBootSessionConfig(
    JSON.stringify(mux),
    JSON.stringify(saved ?? {}),
    legacyThreadBinding(mux.mode)?.kind === 'nested-resume',
  );
  return wire == null ? undefined : JSON.parse(wire) as RestoreConfig;
}

export function rebootSessionConfig(saved: SessionState): RestoreConfig {
  return JSON.parse(nativeOffice().officeRebootSessionConfig(JSON.stringify(saved))) as RestoreConfig;
}

interface RestorePreparation {
  customModel?: CustomModelBookkeeping;
}

export function environmentEntries(environment?: Readonly<Record<string, string>>): NativeEnvEntry[] {
  return Object.entries(environment ?? {}).map(([key, value]) => ({ key, value }));
}

export function sessionRestoreEffects(
  saved: SessionState, target: NativeRestoreTarget, session: {
    tab: NativeSessionTab; usage: NativeSessionUsage; runtime: NativeSessionRuntime;
    terminal: NativeSessionTerminal; environment: NativeSessionEnvironment;
  },
  publish: (effects: RestoredSessionAutomation) => void,
) {
  const { tab, usage, runtime, terminal, environment } = session;
  const plan = new (nativeOffice().OfficeSessionRestore)(JSON.stringify(saved), target, tab, usage, runtime, terminal, environment);
  return {
    current(): boolean {
      return plan.current(terminal, environment);
    },
    takePreparation(): RestorePreparation {
      const wire = plan.takePreparation(terminal);
      if (wire == null) throw new Error('Session restore preparation was already taken');
      return JSON.parse(wire) as RestorePreparation;
    },
    confirmPreparation(assign?: Readonly<Record<string, string>>): void {
      if (!plan.confirmPreparation(terminal, environment, environmentEntries(assign)))
        throw new Error('Session restore preparation was not pending or the local model environment changed');
    },
    complete(now: number): string | undefined {
      const effects = plan.complete(now, terminal);
      if (!effects) throw new Error('Session restore completion is not available');
      publish(effects);
      return effects.usageWarning ?? undefined;
    },
  };
}
