import type { Session } from './session.js';
import type { NativeSelectionDriver, SelectionKind } from './session-owner-restart.js';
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
  claimSelection<K extends SelectionKind>(id: string, kind: K): NativeSelectionDriver<K> | null | undefined;
  current(id: string): number | null | undefined;
  claim(id: string): number | null | undefined;
  release(id: string, generation: number): boolean;
  claimStart(id: string, evidence: StartEvidence): { generation?: number; status: StartStatus };
  claimPrompt(id: string, evidence: StartEvidence): { generation?: number; status: StartStatus };
  authorizePrompt(id: string, generation: number, evidence: StartEvidence): boolean;
  observeStart(id: string, generation: number, evidence: StartEvidence): StartStatus;
  startOutcome(id: string, generation: number): { status: StartStatus; dispatched: boolean } | null | undefined;
  reserveStartDriver(id: string, generation: number): NativeEffectDriver<AttachedStartEffect> | null | undefined;
  authorizeStartTurn(id: string, generation: number, turn: NativeEffectTurn<AttachedStartEffect>, evidence: StartEvidence): boolean;
  claimRecipe<A extends RuntimeAction>(id: string, action: A): {
    readonly generation: RecipeGeneration<A>; readonly launched: boolean; readonly committed: boolean;
  } | null | undefined;
  reserveRecipeDriver<A extends RuntimeAction>(id: string, generation: RecipeGeneration<A>): NativeEffectDriver<RuntimeChangeEffect<A>> | null | undefined;
  rollbackRecipe<A extends RuntimeAction>(id: string, generation: RecipeGeneration<A>, evidence: RollbackEvidence): NativeEffectDriver<RollbackEffect> | null | undefined;
  retainRecipeDispatch<A extends RuntimeAction>(id: string, generation: RecipeGeneration<A>): NativeEffectDriver<RetainedEffect> | null | undefined;
  authorizeRecipeTurn<A extends RuntimeAction>(id: string, generation: RecipeGeneration<A>, turn: NativeEffectTurn<RuntimeChangeEffect<A> | RollbackEffect>, current: boolean, recovery?: RecoveryEvidence): boolean;
}

interface RecoveryEvidence {
  originalPane: boolean;
  runningTasks: boolean;
  stopPending: boolean;
}
interface RollbackEvidence {
  published: boolean;
  originallyStopped: boolean;
  current: boolean;
  preserveRecipe: boolean;
}
type RollbackEffect = 'restore-recipe' | 'restore-pin' | 'set-mux-mode'
  | 'stop-launch' | 'discard-launch' | 'restart-original' | 'persist';
type RuntimeAction = 'start-detached' | 'restart-attached' | 'recover-dead';
declare const recipeAction: unique symbol;
type RecipeGeneration<A extends RuntimeAction> = number & { readonly [recipeAction]: A };
type RetainedEffect = 'persist' | 'project' | 'notify';
type RuntimeChangeEffect<A extends RuntimeAction> =
  | 'claim-intent' | A | 'save-runtime' | RetainedEffect
  | (A extends 'recover-dead' ? never : 'configure' | 'set-mux-mode' | 'pin')
  | (A extends 'start-detached' ? 'register' | 'prepare-listeners' : never);
type AttachedStartEffect = 'prepare-listeners' | 'launch' | 'record' | 'persist' | 'announce' | 'publish';

export type StartStatus = 'ready' | 'changed' | 'stopped' | 'forbidden' | 'busy';

interface StartEvidence {
  registered: boolean;
  stopped: boolean;
  authorized: boolean;
  busy: boolean;
}

export interface PromptLaunch {
  current(): boolean;
  authorize(): boolean;
  release(): void;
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
  claimSelection<K extends SelectionKind>(id: string, kind: K) {
    const owner = registry();
    const driver = owner.claimSelection(id, kind);
    if (!driver) return undefined;
    const { generation } = driver;
    return {
      driver,
      current: () => owner.current(id) === generation,
      release: () => owner.release(id, generation),
    };
  },
  claimPrompt(id: string, observe: () => StartEvidence): PromptLaunch {
    const owner = registry();
    const { generation, status } = owner.claimPrompt(id, observe());
    if (generation == null) {
      if (status === 'busy') throw new Error('Session is busy');
      if (status === 'stopped') throw new Error('Session is stopped');
      throw new Error('The original session registration changed');
    }
    return {
      current: () => owner.observeStart(id, generation, observe()) === 'ready',
      authorize: () => owner.authorizePrompt(id, generation, observe()),
      release: () => { owner.release(id, generation); },
    };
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
  claimRecipe<A extends RuntimeAction>(id: string, action: A,
    ...[observe]: A extends 'recover-dead' ? [() => RecoveryEvidence] : []) {
    const owner = registry();
    const claim = owner.claimRecipe(id, action);
    if (!claim) return undefined;
    const { generation } = claim;
    return {
      current: () => owner.current(id) === generation,
      committed: () => claim.committed,
      run: (current: () => boolean, effects: SessionEffects<RuntimeChangeEffect<A>>) =>
        runSessionEffects(owner.reserveRecipeDriver(id, generation), turn => {
          const evidence = !claim.launched ? observe?.() : undefined;
          return owner.authorizeRecipeTurn(id, generation, turn, current(), evidence);
        }, effects),
      rollback: (evidence: A extends 'recover-dead' ? never : RollbackEvidence,
        admitted: (effect: RollbackEffect | 'complete') => boolean, effects: SessionEffects<RollbackEffect>) =>
        runSessionEffects(owner.rollbackRecipe(id, generation, evidence),
          turn => owner.authorizeRecipeTurn(id, generation, turn, admitted(turn.effect)), effects),
      // Preserve the attempted launch even if the request lost permission.
      // Publishing the hold still needs the full, current authorization.
      retain: (selected: () => boolean, current: () => boolean, effects: SessionEffects<RetainedEffect>) =>
        runSessionEffects(owner.retainRecipeDispatch(id, generation),
          turn => owner.authorizeRecipeTurn(id, generation, turn, turn.effect === 'persist' ? selected() : current()),
          effects),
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
