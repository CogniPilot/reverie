import type { Session } from './session.js';
import { nativeOffice } from './owner-auth/native-module.js';
import { runSessionEffects, type NativeEffectDriver, type NativeEffectTurn, type SessionEffects } from './rust-front/session-effects.js';

export interface RestartEvidence {
  busy: boolean;
  working: boolean;
  runningTasks: boolean;
  openDialog: boolean;
  lastSubmitAt: number;
  lastActivityAt: number;
}

export interface NativeRuntimeFlights {
  current(id: string): number | null | undefined;
  claim(id: string): number | null | undefined;
  release(id: string, generation: number): boolean;
  claimStart(id: string, evidence: StartEvidence): { generation?: number; status: StartStatus };
  observeStart(id: string, generation: number, evidence: StartEvidence): StartStatus;
  startOutcome(id: string, generation: number): { status: StartStatus; dispatched: boolean } | null | undefined;
  reserveStartDriver(id: string, generation: number): NativeEffectDriver<AttachedStartEffect> | null | undefined;
  authorizeStartTurn(id: string, generation: number, turn: NativeEffectTurn<AttachedStartEffect>, evidence: StartEvidence): boolean;
  claimRecipe(id: string, detached: boolean): {readonly generation: number; readonly launched: boolean} | null | undefined;
  reserveRecipeDriver(id: string, generation: number): NativeEffectDriver<RuntimeChangeEffect> | null | undefined;
  authorizeRecipeTurn(id: string, generation: number, turn: NativeEffectTurn<RuntimeChangeEffect>, current: boolean): boolean;
}

type RuntimeChangeEffect = 'claim-intent' | 'configure' | 'start-detached' | 'restart-attached' | 'persist' | 'notify';
type AttachedStartEffect = 'prepare-listeners' | 'launch' | 'record' | 'persist' | 'announce' | 'publish';

export type StartStatus = 'ready' | 'changed' | 'stopped' | 'forbidden' | 'busy';

interface StartEvidence {
  registered: boolean;
  stopped: boolean;
  authorized: boolean;
  busy: boolean;
}

let flights: NativeRuntimeFlights | undefined;

function registry(): NativeRuntimeFlights {
  return flights ??= new (nativeOffice().OfficeRuntimeFlights)();
}

export const runtimeSwitches = {
  has(id: string): boolean {
    return registry().current(id) != null;
  },
  claim(id: string): (() => void) | undefined {
    const owner = registry();
    const generation = owner.claim(id);
    if (generation == null) return undefined;
    return () => { owner.release(id, generation); };
  },
  claimStart(id: string, observe: () => StartEvidence) {
    const owner = registry();
    const { generation, status } = owner.claimStart(id, observe());
    if (generation == null) return { refusal: status };
    return {
      current: () => owner.observeStart(id, generation, observe()),
      outcome: () => owner.startOutcome(id, generation),
      run: (effects: SessionEffects<AttachedStartEffect>) =>
        runSessionEffects(owner.reserveStartDriver(id, generation),
          turn => owner.authorizeStartTurn(id, generation, turn, observe()), effects),
      release: () => owner.release(id, generation),
    };
  },
  claimRecipe(id: string, detached: boolean) {
    const owner = registry();
    const claim = owner.claimRecipe(id, detached);
    if (!claim) return undefined;
    const { generation } = claim;
    return {
      current: () => owner.current(id) === generation,
      launched: () => claim.launched,
      run: (current: () => boolean, effects: SessionEffects<RuntimeChangeEffect>) =>
        runSessionEffects(owner.reserveRecipeDriver(id, generation),
          turn => owner.authorizeRecipeTurn(id, generation, turn, current()), effects),
      release: () => owner.release(id, generation),
    };
  },
  delete(id: string): boolean {
    const owner = registry();
    const generation = owner.current(id);
    return generation != null && owner.release(id, generation);
  },
};

/** Work evidence, rather than the display status, protects a runtime transaction. */
export function restartEligibility(
  session: Pick<
    Session,
    'isBusy' | 'isWorking' | 'runningTaskCount' | 'lastSubmitAt' | 'lastActivityAt' | 'paneDialog'
  >,
  now = Date.now()
): { blocked: boolean; recoverable: boolean } {
  return nativeOffice().officeRestartEligibility({
    busy: Boolean(session.isBusy()),
    working: Boolean(session.isWorking),
    runningTasks: session.runningTaskCount > 0,
    openDialog: Boolean(session.paneDialog),
    lastSubmitAt: session.lastSubmitAt ?? Number.NaN,
    lastActivityAt: session.lastActivityAt ?? Number.NaN,
  }, now);
}
