/** Borrow the pane and client handles while Rust drives Office startup. */
import { legacyThreadBinding } from '../legacy-thread-binding.js';
import { captureMuxPaneIdentity, type MuxSession, type TerminalMultiplexer } from '../mux-interface.js';
import type { NativeSessionSource } from '../owner-auth/native-module.js';
import { registrationSource } from '../session-capacity.js';
import type { Session } from '../session.js';
import type { NativeSavedPaneRestore, NativeSavedSessions } from '../state-store.js';
import type { SessionState } from '../types/session.js';
import { runNativeTurns, runSessionEffects, type NativeEffectDriver, type NativeEffectTurn, type SessionEffects } from './session-effects.js';

type PaneEffect = 'restore-saved' | 'publish' | 'listen' | 'attach' | 'record-recovery';
type SharedEffect = 'offer' | 'statistics' | 'watch';
type Action = SharedEffect | 'restore' | 'hooks' | 'complete' | 'skip';
export type PaneSource = Pick<TerminalMultiplexer, 'getSession' | 'getSessions' | 'capturePaneRegistration'>;
interface RecoveryTurn { readonly index?: number | null }
interface HookWorkspace { readonly path: string }
export interface RecoveredWorkspace extends HookWorkspace { current(): boolean }
interface Recovery {
  reserve(): { run(effect: (turn: RecoveryTurn) => Promise<boolean>): Promise<boolean> } | null | undefined;
}
interface Input { id: string; mux: string; nestedResume: boolean }

export interface NativePaneRecoveryPort {
  beginPaneRecovery(saved: NativeSavedSessions, survivors: string[], registered: Input[]): Recovery | null | undefined;
  authorizePaneRecovery(recovery: Recovery, row: RecoveryTurn, original: boolean): Action | null | undefined;
  recoveryHookWorkspaces(recovery: Recovery, row: RecoveryTurn): HookWorkspace[];
  recoveryWorkspaceCurrent(recovery: Recovery, workspace: HookWorkspace): boolean;
  selectedPaneRestore(recovery: Recovery, row: RecoveryTurn, saved: NativeSavedSessions, current: boolean): NativeSavedPaneRestore | null | undefined;
  paneAdoptionUnregistered(recovery: Recovery, row: RecoveryTurn, saved: NativeSavedSessions, current: boolean): boolean;
  paneAdoptionRegistered(recovery: Recovery, row: RecoveryTurn, current: boolean): boolean;
  reservePaneAdoption(recovery: Recovery, row: RecoveryTurn): NativeEffectDriver<PaneEffect> | null | undefined;
  authorizePaneAdoptionTurn(
    recovery: Recovery, row: RecoveryTurn, saved: NativeSavedSessions, turn: NativeEffectTurn<PaneEffect>, current: boolean,
  ): boolean;
  publishPaneAdoption(
    recovery: Recovery, row: RecoveryTurn, saved: NativeSavedSessions, current: boolean, source: NativeSessionSource,
  ): number | null | undefined;
  finishPaneRecovery(recovery: Recovery, registrations: number, original: boolean): boolean;
}

export interface PaneAdoption {
  pane: MuxSession;
  config: ConstructorParameters<typeof Session>[0];
  saved?: SessionState;
  unregistered(): boolean;
  registered(): boolean;
  respawned(current: () => boolean): void;
  publish(session: Session): boolean;
  run(effects: SessionEffects<PaneEffect>): Promise<boolean>;
}

export interface PaneRecoveryEffects extends SessionEffects<SharedEffect> {
  hooks(workspaces: readonly RecoveredWorkspace[]): Promise<void>;
  restore(adoption: PaneAdoption): Promise<void>;
  failed(error: unknown): void;
}

export function paneInput(pane: MuxSession): Input {
  return { id: pane.sessionId, mux: JSON.stringify(pane), nestedResume: legacyThreadBinding(pane.mode)?.kind === 'nested-resume' };
}

export async function runPaneRecovery(
  records: NativePaneRecoveryPort, saved: () => NativeSavedSessions, mux: PaneSource, survivors: string[],
  effects: PaneRecoveryEffects, install: (slot: number, session: Session) => void,
): Promise<boolean> {
  const rows = mux.getSessions().map(pane => ({
    pane, current: captureMuxPaneIdentity(mux, pane.sessionId, pane), input: paneInput(pane),
  }));
  const recovery = records.beginPaneRecovery(saved(), survivors, rows.map(row => row.input));
  if (!recovery) throw new Error('The mux registry changed during reconciliation');
  const allCurrent = (size: number) => size === rows.length && rows.every(row => row.current());
  let count = 0;
  let original = false;
  let restored = false;
  try {
    const completed = await runNativeTurns(recovery.reserve(), async turn => {
      const action = records.authorizePaneRecovery(recovery, turn, turn.index == null && allCurrent(mux.getSessions().length));
      if (!action) return false;
      if (action === 'restore') {
        try {
          const row = turn.index == null ? undefined : rows[turn.index];
          const plan = row && records.selectedPaneRestore(recovery, turn, saved(), row.current());
          if (!row || !plan) throw new Error('The surviving pane or its saved session changed during restore');
          const { pane, input: { id } } = row;
          await effects.restore({
            pane,
            config: JSON.parse(plan.config),
            saved: plan.saved == null ? undefined : JSON.parse(plan.saved),
            unregistered: () => records.paneAdoptionUnregistered(recovery, turn, saved(), row.current()),
            registered: () => records.paneAdoptionRegistered(recovery, turn, row.current()),
            respawned: current => { row.current = current; },
            publish(session) {
              if (session.id !== id) return false;
              const source = registrationSource(id, session);
              const slot = records.publishPaneAdoption(recovery, turn, saved(), row.current(), source);
              if (slot == null) return false;
              install(slot, session);
              return true;
            },
            run: handlers => runSessionEffects(records.reservePaneAdoption(recovery, turn),
              step => records.authorizePaneAdoptionTurn(recovery, turn, saved(), step, row.current()), handlers),
          });
        } catch (error) {
          // The native batch requires a separate completed adoption for every
          // selected row. Preserve that failure while servicing the next row.
          effects.failed(error);
        }
      } else if (action === 'hooks') {
        const workspaces = records.recoveryHookWorkspaces(recovery, turn);
        await effects.hooks(workspaces.map(workspace => ({
          path: workspace.path,
          current: () => allCurrent(mux.getSessions().length) && records.recoveryWorkspaceCurrent(recovery, workspace),
        })));
      } else if (action !== 'complete' && action !== 'skip') {
        await effects[action]();
      }
      return true;
    });
    if (completed) {
      count = mux.getSessions().length;
      original = allCurrent(count);
    }
  } finally {
    restored = records.finishPaneRecovery(recovery, count, original);
  }
  return restored;
}
