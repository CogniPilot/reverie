import { legacyThreadBinding } from '../legacy-thread-binding.js';
import type { MuxSession } from '../mux-interface.js';
import {
  nativeOffice, type NativeEnvEntry, type NativeSessionEnvironment, type NativeSessionRuntime, type NativeSessionTab,
  type NativeSessionTerminal, type NativeSessionSource, type RestoredSessionAutomation,
} from '../owner-auth/native-module.js';
import type { PersistedSessionRestore, SessionRestoreOptions } from '../web/ports/session-port.js';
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

export function environmentEntries(environment?: Readonly<Record<string, string>>): NativeEnvEntry[] {
  return Object.entries(environment ?? {}).map(([key, value]) => ({ key, value }));
}

export type RestoreModelEnvironment = (
  model: CustomModelBookkeeping, assertCurrent: () => void,
) => Promise<Record<string, string> | undefined>;

export function sessionRestoreEffects(
  saved: SessionState, options: SessionRestoreOptions, session: {
    tab: NativeSessionTab; source: NativeSessionSource; runtime: NativeSessionRuntime;
    terminal: NativeSessionTerminal; environment: NativeSessionEnvironment;
  },
  rebuild: RestoreModelEnvironment,
  publish: (effects: RestoredSessionAutomation) => void,
): PersistedSessionRestore {
  const { tab, source, runtime, terminal, environment } = session;
  const { target = 'launch', assertCurrent: assertAdmitted } = options;
  const wire = JSON.stringify(saved);
  assertAdmitted?.();
  const plan = new (nativeOffice().OfficeSettingsRestore)(wire, target, tab, source, runtime, terminal, environment);
  const assertCurrent = () => {
    assertAdmitted?.();
    if (!plan.current(terminal, environment)) throw new Error('The original session changed during restore');
  };
  return {
    async beforeSpawn() {
      assertCurrent();
      const model = plan.prepare(terminal, environment);
      if (model == null) return;
      const overrides = await rebuild(JSON.parse(model) as CustomModelBookkeeping, assertCurrent);
      assertCurrent();
      if (!plan.confirmModel(terminal, environment, environmentEntries(overrides))) {
        throw new Error('Session restore preparation was not pending or the local model environment changed');
      }
    },
    afterSpawn() {
      assertCurrent();
      const effects = plan.complete(Date.now(), terminal);
      if (!effects) throw new Error('Session restore completion is not available');
      publish(effects);
    },
  };
}
