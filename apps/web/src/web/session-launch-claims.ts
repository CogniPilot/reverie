import type { SessionPort } from './ports/session-port.js';
import { runSessionEffects, type NativeEffectDriver, type NativeEffectTurn, type SessionEffects } from '../rust-front/session-effects.js';

declare const launchClaim: unique symbol;
interface NativeLaunchClaim { readonly [launchClaim]: true }

type Retention = 'held' | 'ownership-lost' | 'not-applicable';
type HolderStatus = 'ready' | 'changed' | 'stop' | 'owner-only' | 'blocked';
type ClaimRefusal = 'employee-busy' | 'thread-busy' | 'unavailable';
type QuickStartEffect = 'claim-intent' | 'defer-launch' | 'start-shell' | 'start-interactive' | 'publish';
type SessionCreationEffect = 'claim-intent' | 'register-session' | 'prepare-listeners' | 'publish';

export interface NativeLaunchFlights {
  claim(employee: string | undefined, thread: string | undefined, now: number):
    { claim?: NativeLaunchClaim | null; refusal?: ClaimRefusal | null };
  current(claim: NativeLaunchClaim, now: number): boolean;
  planHolder(
    claim: NativeLaunchClaim,
    holders: { session: string; thread?: string }[],
    replaces: string | undefined,
    agentCaller: boolean,
    now: number,
  ): { status: HolderStatus; index?: number | null };
  beginStop(claim: NativeLaunchClaim, now: number): boolean;
  finishStop(claim: NativeLaunchClaim): boolean;
  reserveSessionCreation(claim: NativeLaunchClaim, now: number):
    NativeEffectDriver<SessionCreationEffect> | null | undefined;
  reserveQuickStart(claim: NativeLaunchClaim, deferred: boolean, shell: boolean, now: number):
    NativeEffectDriver<QuickStartEffect> | null | undefined;
  authorizeLaunchTurn(
    claim: NativeLaunchClaim,
    turn: NativeEffectTurn<QuickStartEffect | SessionCreationEffect>,
    current: boolean,
    now: number,
  ): boolean;
  retainUnconfirmed(claim: NativeLaunchClaim): Retention;
  release(claim: NativeLaunchClaim): boolean;
}

export interface ThreadClaim {
  current(): boolean;
  release(): void;
  retainUnconfirmed(): Retention;
  runSessionCreation(current: () => boolean, effects: SessionEffects<SessionCreationEffect>): Promise<boolean>;
  runQuickStart(deferred: boolean, shell: boolean, current: () => boolean, effects: SessionEffects<QuickStartEffect>): Promise<boolean>;
  stopped: string[];
  /** A settled or refused claim cannot report a subsequent replacement failure. */
  released: boolean;
}

export interface ThreadRefusal {
  refusal: string;
  unconfirmedStop?: string;
}

type Context = Pick<SessionPort, 'sessions' | 'captureSessionDeletion'> & {
  store: { getSession(id: string): { openCodeConfig?: { continueSession?: unknown } } | null | undefined };
};

const CHANGED = 'The original launch protocol or admission changed; no further stop or launch was admitted';

const claimRefusals: Record<ClaimRefusal, string> = {
  'employee-busy': 'This employee is already being replaced; wait for that launch to finish',
  'thread-busy': 'Another launch is starting on this conversation thread; wait for it to finish',
  unavailable: 'The session launch reservation is unavailable',
};

/** Use the native claim for both launch routes. The console supplies current
 * session observations and executes the selected registration's stop. */
export async function claimEmployeeThread(
  flights: NativeLaunchFlights,
  ctx: Context,
  identity: { employeeId?: string; replacesSessionId?: string } | undefined,
  thread: string | undefined,
  agentCaller: boolean,
  admitted: () => boolean,
): Promise<ThreadClaim | ThreadRefusal> {
  if (!admitted()) return { refusal: CHANGED };
  const { claim, refusal } = flights.claim(identity?.employeeId, thread, Date.now());
  if (!claim) return { refusal: claimRefusals[refusal ?? 'unavailable'] };
  const reservation: ThreadClaim = {
    current: () => admitted() && flights.current(claim, Date.now()),
    runSessionCreation: (current, effects) =>
      runSessionEffects(flights.reserveSessionCreation(claim, Date.now()),
        turn => flights.authorizeLaunchTurn(claim, turn, admitted() && current(), Date.now()), effects),
    runQuickStart: (deferred, shell, current, effects) =>
      runSessionEffects(flights.reserveQuickStart(claim, deferred, shell, Date.now()),
        turn => flights.authorizeLaunchTurn(claim, turn, current(), Date.now()), effects),
    retainUnconfirmed: () => flights.retainUnconfirmed(claim),
    release: () => { if (flights.release(claim)) reservation.released = true; },
    stopped: [],
    released: false,
  };
  const refuse = (reason: string) => {
    reservation.release();
    return { refusal: reason };
  };
  if (!thread) return reservation;
  const observe = () => {
    const sessions = [...ctx.sessions.values()];
    const holders = sessions.map((session) => {
      const selectedThread = ctx.store.getSession(session.id)?.openCodeConfig?.continueSession;
      return { session: session.id, thread: typeof selectedThread === 'string' ? selectedThread : undefined };
    });
    const decision = flights.planHolder(claim, holders, identity?.replacesSessionId, agentCaller, Date.now());
    return { ...decision, session: decision.index == null ? undefined : sessions[decision.index] };
  };
  let selected = observe();
  if (selected.status === 'stop') {
    if (!selected.session || !reservation.current()) return refuse(CHANGED);
    const oldId = selected.session.id;
    let stop: ReturnType<SessionPort['captureSessionDeletion']>;
    try {
      stop = ctx.captureSessionDeletion(selected.session, 'replace-employee');
    } catch {
      // The mux can refuse the original registration before any stop is admitted.
      return refuse(CHANGED);
    }
    if (!flights.beginStop(claim, Date.now())) return refuse(CHANGED);
    try {
      const stopped = await stop(reservation.current);
      if (!flights.finishStop(claim)) throw new Error('The native stop claim changed');
      if (!stopped) return refuse(CHANGED);
    } catch {
      reservation.retainUnconfirmed();
      return {
        refusal: 'The original employee stop could not be confirmed. Preserve the replacement attempt and check its state.',
        unconfirmedStop: oldId,
      };
    }
    reservation.stopped.push(oldId);
    if (!reservation.current()) return refuse(CHANGED);
    selected = observe();
  }
  if (selected.status === 'ready') return reservation;
  if (!selected.session) return refuse(CHANGED);
  const busy = `Stop ${selected.session.name} (${selected.session.id}) first: it is still running this conversation thread`;
  return refuse(selected.status === 'owner-only'
    ? `${busy}. Only the owner can replace a running session; ask the owner`
    : busy);
}
