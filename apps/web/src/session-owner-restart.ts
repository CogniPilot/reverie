import { ownerStopPending } from './owner-stop-journal.js';
import { restartEligibility } from './session-restart-policy.js';
import { ProviderDispatchUnconfirmedError, type Session } from './session.js';
import type { RuntimeRestartIntent } from './company-service.js';
import type { EventPort, SessionPort } from './web/ports/index.js';
import { SseEvent } from './web/sse-events.js';

export type SelectionKind = 'mode' | 'model';
type Publication = 'persist' | 'project' | 'notify';
type Restart = 'claim-intent' | 'launch' | 'rollback' | 'preserve-unconfirmed';
type Edit<K extends SelectionKind> = K extends 'mode'
  ? 'inspect-pane' | 'audit-request' | 'select-mode' | 'set-mux' | 'accept-mode' | 'hold-mode'
    | 'restore-mode' | 'restore-mux' | 'survivors' | 'audit-success' | 'audit-failure'
  : 'configure-model' | 'retire-config' | 'warm-model';
type Effect<K extends SelectionKind> = Edit<K> | Restart | Publication;
type Reply = 'completed' | 'refused' | 'failed' | 'dispatch-unconfirmed' | 'stale' | 'busy';
type Result = 'started' | 'configured' | 'restored' | 'held' | 'stale' | 'busy' | 'failed';
type Answer = boolean | 'stale' | 'busy';
type Handler = () => Answer | Promise<Answer>;

export interface NativeSelectionDriver<K extends SelectionKind> {
  readonly generation: number;
  run(apply: (step: Effect<K>) => Promise<Reply>): Promise<{ status: Result; failed?: Effect<K> | null }>;
}

export function selectionBusy(session: Session): boolean {
  return session.isBusy() || restartEligibility(session).blocked;
}

export function selectionHeld(session: Session): boolean {
  return !!(session.providerDispatchHeld || session.terminalInputHeld || ownerStopPending(session.id));
}

/** Host resources stay with the request. The native claim orders the edit, the
 * original intent, dispatch, any compensation and the publication callbacks. */
export async function runSelection<K extends SelectionKind>(
  driver: NativeSelectionDriver<K>,
  ctx: SessionPort & EventPort,
  session: Session,
  edit: Record<Edit<K>, Handler>,
  binding: {
    selected: () => boolean;
    beforeLaunch: () => boolean;
    publishable?: () => boolean;
    prepareIntent: () => RuntimeRestartIntent | undefined;
    launched?: () => void;
  },
): Promise<Result> {
  const { selected, beforeLaunch, prepareIntent, publishable = selected } = binding;
  let intent: RuntimeRestartIntent | undefined;
  const current = () => (!intent || intent.current()) && selected();
  const admitted = () => !selectionBusy(session) && !selectionHeld(session) && current();
  let view: unknown;
  const handlers: Record<Effect<K>, Handler> = {
    ...edit,
    'claim-intent': async () => {
      if (!beforeLaunch() || selectionBusy(session) || selectionHeld(session)) return false;
      intent = prepareIntent();
      await intent?.claim();
      return true;
    },
    launch: async () => {
      if (!beforeLaunch() || !admitted()) return false;
      // restartCli fences the original pane until dispatch, then follows its own new PID.
      const restarted = await session.restartCli(current, admitted);
      if (restarted) binding.launched?.();
      return restarted;
    },
    rollback: async () => {
      await intent?.rollback();
      return true;
    },
    'preserve-unconfirmed': () => {
      if (!selected()) return 'stale';
      ctx.persistSessionStateNow(session);
      return true;
    },
    persist: () => {
      if (!publishable()) return 'stale';
      ctx.persistSessionState(session);
      return true;
    },
    project: () => {
      if (!publishable()) return 'stale';
      view = ctx.getSessionStateWithRespawn(session);
      return true;
    },
    notify: () => {
      if (!publishable()) return 'stale';
      ctx.broadcast(SseEvent.SessionUpdated, view);
      return true;
    },
  };
  const errors = new Map<Effect<K>, unknown>();
  try {
    const result = await driver.run(async effect => {
      try {
        const answer = await handlers[effect]();
        if (answer === 'busy' || answer === 'stale') return answer;
        return answer === false ? 'refused' : 'completed';
      } catch (error) {
        errors.set(effect, error);
        return error instanceof ProviderDispatchUnconfirmedError ? 'dispatch-unconfirmed' : 'failed';
      }
    });
    if (result.status !== 'failed') return result.status;
    if (result.failed && errors.has(result.failed)) throw errors.get(result.failed);
    throw new Error('The original runtime selection could not be confirmed');
  } finally {
    intent?.finish();
  }
}
