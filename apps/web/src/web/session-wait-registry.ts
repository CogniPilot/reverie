/** Paired Office transport adapter for the Rust session wait registry. */
import { nativeOffice, type NativeInputObject, type NativeMuxRegistration } from '../owner-auth/native-module.js';
import { FrontSessionWaits, type WaitReservation } from '../rust-front/terminal-waits.js';
import { terminalReadsInFront, terminalsInFront, type TerminalLane } from '../rust-front/terminals.js';
import {
  MAX_WAITERS_PER_SESSION,
  MAX_WAITERS_PER_OWNER,
  MAX_WAITERS_TOTAL,
} from '../config/agent-wait.js';
import type { SessionMode, SessionStatus } from '../types.js';
import { getCli } from '../config/cli-registry/registry.js';

// ─── Signals ─────────────────────────────────────────────────────────────────

/** A lifecycle signal a caller can block on. */
export type WaitSignal = 'idle' | 'working' | 'stop' | 'blocked' | 'exit';

/** Every valid signal, in documentation order. */
export const WAIT_SIGNALS: readonly WaitSignal[] = ['idle', 'working', 'stop', 'blocked', 'exit'];

/**
 * Applied when a caller omits `until`. `stop` first because it is the definitive
 * end-of-turn signal, `idle` as the fallback for sessions that emit no hooks, and
 * `exit` so a worker that CRASHES resolves the wait promptly instead of burning
 * the caller's whole timeout on something that can no longer happen.
 */
export const DEFAULT_WAIT_SIGNALS: readonly WaitSignal[] = ['stop', 'idle', 'exit'];

/** Result of parsing a caller-supplied `until` value. */
export interface ParsedWaitSignals {
  /** Valid signals, deduped, in the order given. */
  signals: WaitSignal[];
  /** Tokens that are not signals. Non-empty means the caller should get a 400. */
  invalid: string[];
}

/**
 * Parse an `until` query value: a comma-separated string, an array of strings, or
 * absent. Invalid tokens are REPORTED rather than dropped: silently falling back
 * to the default would leave an agent believing it is waiting for `stop` when a
 * typo means it is waiting for something else entirely.
 *
 * @param raw - `"stop,idle"`, `["stop","idle"]`, or undefined
 * @returns valid signals plus any unrecognized tokens
 */
export function parseWaitSignals(raw: unknown): ParsedWaitSignals {
  return nativeOffice().officeParseWaitSignals(waitParts(raw));
}

function waitParts(raw: unknown): string[] {
  if (typeof raw === 'string') return [raw];
  return Array.isArray(raw) ? raw.filter((part): part is string => typeof part === 'string') : [];
}

/**
 * The signal a session is *already* emitting, given its status, so a wait can
 * resolve immediately instead of hanging until something changes.
 *
 * ⚠️ **What this CANNOT tell you: whether the session is alive.** It sees only the
 * four-value `SessionStatus` enum, and that enum does not distinguish a finished
 * worker from a dead one. Both PTY `onExit` handlers in `session.ts` (Claude
 * interactive and shell) park the session at `'idle'`, and a PTY exit does not remove
 * the session from the map, so a crashed worker reports `'idle'` indefinitely and this
 * function will answer `'idle'` for it forever. `'stopped'` is set only on a spawn
 * failure and by `stop(killMux:true)` (which deletes the session moments later), so in
 * practice the `'stopped' → 'exit'` arm almost never fires for a session that merely
 * died.
 *
 * Read the return value as "what state is it in", never as "is it still running". A
 * caller that must tell a completed turn from a corpse has to consult liveness itself
 * (`session.pid`, which is null after a PTY exit) and cannot get it from here. The
 * live `exit` signal is still delivered by `notifySignal(id, 'exit')` at the moment
 * the PTY dies; this function is only about the state a LATER caller finds.
 *
 * `stopped` and `error` both map to `exit` because both mean "not running", so a
 * caller that does catch one of them does not block. `blocked` is deliberately
 * underivable here, it exists only as a hook event until it becomes a real
 * `SessionStatus` (see the deferred Part 3 in the plan).
 */
export function signalForStatus(status: SessionStatus): WaitSignal | null {
  switch (status) {
    case 'idle':
      return 'idle';
    case 'busy':
      return 'working';
    case 'stopped':
    case 'error':
      return 'exit';
    default:
      return null;
  }
}

/** Per-session facts that can turn a mode's hook capability OFF for one session. */
export interface HookCapabilityOptions {
  /** Private current-start configuration evidence; omitted only for a pure capability query. */
  workspaceHookConfiguration?: 'prepared' | 'opted-out' | 'unknown';
  /**
   * `deepSeekConfig.statusReporting`, verbatim (so `undefined` means "not sent",
   * i.e. ON). `false` is the per-session opt-out that stops `_configureCliEnv()`
   * exporting the `HERDR_*` triple, which is the ONLY thing that makes a dsh
   * session emit hook events at all.
   */
  deepSeekStatusReporting?: boolean;
  /**
   * True when the pane's harness runs somewhere the status bridge cannot reach:
   * a docker case (`docker exec` does not carry the local tmux env into the
   * container, and the loopback-bound API is unreachable from it) or a
   * remote-SSH case (the `HERDR_*` triple is set on the LOCAL ssh process, not
   * the remote shell). Such a session never posts a hook event however the
   * statusReporting flag is set, so `until=stop` on it would burn its whole
   * timeout on every turn.
   */
  deepSeekBridgeUnreachable?: boolean;
}

/**
 * Whether this session ever POSTs Reverie hook events, and therefore whether
 * `stop` / `blocked` can ever fire for it.
 *
 * `claude` always (Claude Code fires the hooks itself), `deepseek` when its
 * status bridge is armed, nothing else. The tempting predicate is
 * `!isExternalCliMode(mode)`, and it is WRONG: that helper covers only
 * opencode/codex/gemini/antigravity, so `shell` falls through it — and a shell session
 * is a plain bash PTY with no Claude Code and no hooks installed. `until=stop` on one
 * was accepted and then blocked for the caller's whole timeout, which is precisely the
 * infinite-wait-dressed-as-a-timeout this guard exists to prevent.
 *
 * ⚠️ `deepseek` is a per-SESSION answer, not a per-mode one, which is why the
 * options argument exists: `deepSeekConfig.statusReporting: false` disarms the
 * bridge for one session, and answering from the mode alone re-creates the exact
 * infinite-wait this guard is for. Every call site therefore passes the session's
 * own flag; the default stays permissive so a forgotten one degrades to the old
 * behavior rather than 400ing a session that works.
 *
 * ⚠️ It is also the LIMIT of what can be known at request time. Whether the
 * installed profile actually implements the supervisor contract is only
 * observable once it reports, and `resolveDefaultDeepSeekProfile()` deliberately
 * treats an unrecognized profile as launchable, so a dsh session running a
 * non-conforming TUI still answers true here and still times out on an explicit
 * `until=stop`. The default signal set keeps `idle`/`exit` for exactly that case.
 *
 * ⚠️ NOT a stand-in for "is this a claude session". It reads like one and it was
 * used as one (Read My Mind, intent capture) until `deepseek` joined and silently
 * widened both. Those sites compare `mode === 'claude'` directly now; ask this
 * function only about hook SIGNALS.
 */
export function hooksAvailableForMode(mode: SessionMode, options: HookCapabilityOptions = {}): boolean {
  // A TRI-state capability, not a boolean, because the three answers are genuinely
  // different questions — see CliCapabilities.hooks.
  switch (getCli(mode)?.capabilities.hooks) {
    case 'always':
      // Mode capability alone is a pure catalog question. A live Session must
      // additionally own current-start configuration evidence.
      return options.workspaceHookConfiguration === undefined || options.workspaceHookConfiguration === 'prepared';
    case 'supervised':
      // The CLI REPORTS its own state to a supervisor and Reverie is that supervisor
      // (deepseek, via deepseek-status-shim.ts) — definitive signals rather than inferred
      // ones, which is what earns it a yes. But the user can disarm the bridge, and a
      // docker/remote session cannot reach it at all; in either case nothing on the box
      // will ever post one, so the answer has to come from the SESSION, not the mode.
      return options.deepSeekStatusReporting !== false && options.deepSeekBridgeUnreachable !== true;
    default:
      // 'none', and an unregistered mode. Every other CLI's idle is output-stabilization
      // guesswork, and must keep failing the ask rather than promising a signal that never
      // arrives.
      return false;
  }
}

/**
 * Lift the per-session hook facts off a live session.
 *
 * Structurally typed on purpose: this module is pure and deliberately imports no
 * `Session` (importing it would drag node-pty and the session layer into every
 * consumer). One helper rather than an inline object literal at each of the four
 * call sites, so a future per-session fact is added in one place instead of
 * being forgotten at three of them.
 */
export function sessionHookOptions(session: {
  deepSeekStatusReporting?: boolean;
  docker?: unknown;
  remote?: unknown;
  workspaceHookConfiguration?: 'prepared' | 'opted-out' | 'unknown';
}): HookCapabilityOptions {
  return {
    workspaceHookConfiguration: session.workspaceHookConfiguration ?? 'unknown',
    deepSeekStatusReporting: session.deepSeekStatusReporting,
    deepSeekBridgeUnreachable: Boolean(session.docker || session.remote),
  };
}

/** Outcome of resolving a caller-supplied wait target against a session's mode. */
export interface ResolvedWaitSignals {
  /** Signals to actually wait on. Empty when `error` is set. */
  until: WaitSignal[];
  /** Caller-facing 400 message, or null when the request is usable. */
  error: string | null;
}

/**
 * Turn a raw `until` / `wait` value into the set to wait on, applying both rules
 * every wait endpoint shares:
 *
 * 1. An unknown token is an ERROR, never a silent fallback to the default.
 * 2. Hook-only signals are rejected when asked for EXPLICITLY on a mode that emits
 *    no hooks, but merely dropped from the DEFAULT set: omitting the parameter must
 *    never 400.
 *
 * Shared by `GET .../wait` and the `wait` field on `POST .../input` so the two can
 * not drift; the second-guessing that produces is worse than the duplication.
 *
 * @param raw - the caller's value (comma string, array, `true` for "the default")
 * @param options - `mode` plus the per-session facts `hooksAvailableForMode()` needs
 *                  (a dsh session with its status bridge disarmed emits no hooks even
 *                  though the mode can). The mode also names itself in the error
 *                  message so the caller can see why.
 */
export function resolveWaitSignals(
  raw: unknown,
  options: { mode: SessionMode } & HookCapabilityOptions
): ResolvedWaitSignals {
  const { until, invalid, unsupported } = nativeOffice().officeResolveWaitSignals(
    waitParts(raw), hooksAvailableForMode(options.mode, options),
  );
  if (invalid.length > 0) {
    return {
      until: [],
      error: `Unknown wait signal(s): ${invalid.join(', ')}. Valid: ${WAIT_SIGNALS.join(', ')}`,
    };
  }

  if (unsupported.length > 0) {
    return {
      until: [],
      // A dsh session is the one case where the mode is capable and THIS session
      // is not, so saying "never fire for deepseek sessions" would send the
      // caller looking for a bug that is really a setting they chose.
      error:
        getCli(options.mode)?.capabilities.hooks === 'always' && options.workspaceHookConfiguration !== undefined
          ? `Signal(s) ${unsupported.join(', ')} unavailable: this start's hook configuration is ${options.workspaceHookConfiguration}. ` +
            'Inspect workspace hooks before a new authorized start, or use idle or exit.'
          : options.mode === 'deepseek'
          ? options.deepSeekBridgeUnreachable
            ? `Signal(s) ${unsupported.join(', ')} never fire for this deepseek session: it runs in a container or on ` +
              `a remote host, where the local status bridge cannot reach the harness. Use idle or exit.`
            : `Signal(s) ${unsupported.join(', ')} never fire for this deepseek session: its status bridge is off ` +
              `(deepSeekConfig.statusReporting: false), so nothing posts hook events. Use idle or exit.`
          : `Signal(s) ${unsupported.join(', ')} never fire for ${options.mode} sessions (no Claude Code hooks). Use idle or exit.`,
    };
  }
  return { until, error: null };
}

// ─── Results ─────────────────────────────────────────────────────────────────

/** Fields every wait result carries, whichever kind it is. */
interface WaitResultBase {
  /** True when the wait hit its timeout. */
  timedOut: boolean;
  /** True when the answer came from state already present at call time. */
  immediate: boolean;
  /** True when the session went away (deleted / torn down) before the wait resolved. */
  ended: boolean;
  /**
   * True when the caller's `abortSignal` fired: the client hung up, so nobody is
   * reading this result. `ended` is set alongside it, since the wait did end without
   * an answer. False on every other path.
   */
  aborted: boolean;
  /** Wall-clock ms spent waiting (0 for an immediate resolve). */
  waitedMs: number;
  /**
   * The timeout actually applied, after clamping. Echoed because a caller that asked
   * for 30 minutes and silently got 600s otherwise reads the timeout as a stalled
   * worker and kills a session that was working fine.
   */
  timeoutMs: number;
}

/** Outcome of a signal wait. A timeout is a normal outcome, never an error. */
export interface SignalWaitResult extends WaitResultBase {
  /** The signal that fired, or null if the wait ended without one. */
  signal: WaitSignal | null;
}

/** Outcome of an output wait. */
export interface OutputWaitResult extends WaitResultBase {
  matched: boolean;
  /** Bounded window of output around the match, or null if nothing matched. */
  snippet: string | null;
}

/**
 * Thrown when a waiter would exceed a configured cap.
 *
 * `scope` is what the route needs to answer honestly: `'session'` is the caller's own
 * session being oversubscribed (409 SESSION_BUSY), while `'owner'` and `'total'` are
 * caps the caller may have no part in and cannot fix by switching sessions, so those
 * map to 429 RATE_LIMITED. Reporting a process-wide cap as SESSION_BUSY tells the
 * caller the wrong session is at fault.
 */
export class WaitCapacityError extends Error {
  override readonly name = 'WaitCapacityError';
  constructor(
    message: string,
    /** Which cap was hit, so the route can say something useful. */
    readonly scope: 'session' | 'owner' | 'total'
  ) {
    super(message);
  }
}

// ─── Options ─────────────────────────────────────────────────────────────────

/** Options shared by both wait kinds. */
export interface WaitPaneScope {
  session: NativeInputObject;
  mux: NativeInputObject;
  pane?: NativeInputObject;
  registration?: NativeMuxRegistration;
  name: string;
  pid?: number;
}

type WaitPaneObservation = 'pending' | 'exited' | 'retired';

export interface WaitPaneProbe {
  scope: WaitPaneScope;
  observe(): WaitPaneObservation;
}

export interface NativeWaitPaneWatches {
  readonly count: number;
  watch(
    id: number,
    scope: WaitPaneScope,
    observe: () => WaitPaneObservation,
    finish: (end: { ids: number[]; exited: boolean }) => void
  ): { close(): void };
  clear(): void;
}

interface WaitOptionsBase {
  /** Timeout in ms. Callers pass the CLAMPED value; it is echoed back in the result. */
  timeoutMs: number;
  /**
   * Owner to charge this waiter to (multi-user mode). Omit in single-user mode: the
   * per-owner cap applies only when this is set, so leaving it undefined behaves
   * exactly as if the cap did not exist.
   */
  owner?: string;
  /**
   * Fires when the caller goes away (routes wire this to `req.raw.on('close')`).
   * The waiter is removed and its timer cleared at once, resolving `ended: true,
   * aborted: true`. Freeing the slot is the entire point: the response can no longer
   * be sent, so holding one for the rest of the timeout only denies the pool to
   * someone else. An already-aborted signal registers no waiter at all.
   */
  abortSignal?: AbortSignal;
  pane?: WaitPaneProbe;
}

export interface SignalWaitOptions extends WaitOptionsBase {
  /** Signals to wait for; the first to fire wins. An empty set can only time out. */
  until: readonly WaitSignal[];
  /**
   * When true, ignore `currentSignal` and require an actual transition. This is
   * the `fresh=1` behavior: "tell me about the NEXT one", not "is it already so".
   */
  requireTransition?: boolean;
  /** The session's current signal (from `signalForStatus`), if known. */
  currentSignal?: WaitSignal | null;
}

export interface OutputWaitOptions extends WaitOptionsBase {
  /** Literal substring to look for. No regex: see the note on `waitForOutput`. */
  match: string;
  /** Case-insensitive compare. */
  nocase?: boolean;
  /**
   * Existing buffered output to scan before waiting (the `from=buffer` mode).
   * Callers should pass a BOUNDED slice: a session's text buffer can be tens of
   * megabytes and this is scanned synchronously. `assertCapacity()` runs BEFORE this
   * is touched, so a request that cannot get a slot never pays for the scan.
   */
  initialText?: string;
  history?: WaitHistory;
}

export interface WaitHistory { recording: number; units: number }

export interface SessionWaitRegistryOptions {
  maxWaitersPerSession?: number;
  maxWaitersPerOwner?: number;
  maxWaitersTotal?: number;
}

export interface NativeWaitRequest {
  session: string;
  owner?: string;
  timeoutMs: number;
  aborted: boolean;
}

type WaitResult = SignalWaitResult | OutputWaitResult;

export interface NativeWaitLimit {
  scope: 'session' | 'owner' | 'total';
  message: string;
}

interface NativePendingWait<T> {
  id: number;
  result: Promise<T>;
}

export type NativeAdmission<T> = NativePendingWait<T> | T | NativeWaitLimit;

export interface NativeSessionWaits {
  readonly stopped: boolean;
  capacity(session: string, owner?: string): NativeWaitLimit | null | undefined;
  signalCount(session: string): number;
  outputCount(session: string): number;
  watchingOutput?(session: string): boolean;
  sessionCount(session: string): number;
  totalCount(): number;
  ownerCount(owner: string): number;
  waitSignal(request: NativeWaitRequest, until: readonly WaitSignal[], current: WaitSignal | undefined,
    fresh: boolean): NativeAdmission<SignalWaitResult>;
  waitOutput(request: NativeWaitRequest, needle: string, nocase: boolean,
    initial: string | undefined, history?: WaitHistory): NativeAdmission<OutputWaitResult>;
  notifySignal(session: string, signal: WaitSignal): number;
  notifyOutput(session: string, chunk: string): number;
  abort(id: number): void;
  endPaneWaits(ids: readonly number[], exited: boolean): number;
  cancelSession(session: string): number;
  endSession(session: string): number;
  stop(): number;
}

/** Connects the console's request cancellation to the native wait. */
export class SessionWaitRegistry {
  private binding?: NativeSessionWaits;
  private lane?: TerminalLane;
  private paneWatches?: NativeWaitPaneWatches;

  constructor(private readonly limits: SessionWaitRegistryOptions = {}) {}

  connectFront(lane: TerminalLane): void {
    const paired = terminalsInFront() && terminalReadsInFront() ? lane : undefined;
    if (this.lane === paired) return;
    this.paneWatches?.clear();
    this.lane = paired;
    this.binding = undefined;
  }

  get frontOwnsWaits(): boolean { return this.lane !== undefined; }

  get paneWatcherCount(): number { return this.paneWatches?.count ?? 0; }

  clearPaneWatches(): void {
    this.paneWatches?.clear();
  }

  private get native(): NativeSessionWaits {
    if (this.binding) return this.binding;
    const total = this.limits.maxWaitersTotal ?? MAX_WAITERS_TOTAL;
    const owner = this.limits.maxWaitersPerOwner ?? MAX_WAITERS_PER_OWNER;
    const session = this.limits.maxWaitersPerSession ?? MAX_WAITERS_PER_SESSION;
    return this.binding = this.lane
      ? new FrontSessionWaits(this.lane, { total, owner, session })
      : new (nativeOffice().OfficeSessionWaits)(total, owner, session);
  }

  signalWaiterCount(sessionId: string): number {
    return this.binding?.signalCount(sessionId) ?? 0;
  }

  outputWaiterCount(sessionId: string): number {
    return this.binding?.outputCount(sessionId) ?? 0;
  }

  waiterCount(sessionId: string): number {
    return this.binding?.sessionCount(sessionId) ?? 0;
  }

  totalWaiterCount(): number {
    return this.binding?.totalCount() ?? 0;
  }

  ownerWaiterCount(owner: string): number {
    return this.binding?.ownerCount(owner) ?? 0;
  }

  get isStopped(): boolean {
    return this.binding?.stopped ?? false;
  }

  assertCapacity(sessionId: string, owner?: string): void {
    const refusal = this.native.capacity(sessionId, owner);
    if (refusal) throw new WaitCapacityError(refusal.message, refusal.scope);
  }

  waitForSignal(sessionId: string, options: SignalWaitOptions): Promise<SignalWaitResult> {
    const admission = this.native.waitSignal(
      request(sessionId, options), options.until, options.currentSignal ?? undefined,
      options.requireTransition === true,
    );
    return this.bind(admission, options);
  }

  reserveFrontWait(reservation: WaitReservation): void {
    const owner = this.native;
    if (!(owner instanceof FrontSessionWaits)) throw new Error('The paired terminal wait owner is unavailable');
    const refusal = owner.reserve(reservation);
    if (refusal) throw new WaitCapacityError(refusal.message, refusal.scope);
  }

  waitForOutput(sessionId: string, options: OutputWaitOptions): Promise<OutputWaitResult> {
    const original = request(sessionId, options);
    const admission = this.lane
      ? this.native.waitOutput(original, options.match, options.nocase === true, undefined, options.history)
      : this.native.waitOutput(original, options.match, options.nocase === true, options.initialText);
    return this.bind(admission, options);
  }

  notifySignal(sessionId: string, signal: WaitSignal): number {
    return this.binding?.notifySignal(sessionId, signal) ?? 0;
  }

  notifyOutput(sessionId: string, chunk: string): number {
    // Avoid crossing the native boundary with terminal text when nobody is watching it.
    if (!(this.binding?.watchingOutput?.(sessionId) ?? this.outputWaiterCount(sessionId))) return 0;
    return this.native.notifyOutput(sessionId, chunk);
  }

  cancelAll(sessionId: string): number {
    return this.binding?.cancelSession(sessionId) ?? 0;
  }

  endSession(sessionId: string): number {
    return this.binding?.endSession(sessionId) ?? 0;
  }

  stop(): number {
    this.paneWatches?.clear();
    return this.native.stop();
  }

  cancelEverything(): number {
    return this.stop();
  }

  async shutdown(): Promise<void> {
    if (this.lane && !this.binding) return;
    this.cancelEverything();
    if (this.binding instanceof FrontSessionWaits) await this.binding.drain();
  }

  private bind<T extends WaitResult>(admission: NativeAdmission<T>, options: WaitOptionsBase): Promise<T> {
    if ('scope' in admission) throw new WaitCapacityError(admission.message, admission.scope);
    if (!('id' in admission)) return Promise.resolve(admission);
    const binding = this.native;
    const signal = options.abortSignal;
    const pane = options.pane;
    const watch = pane && (this.paneWatches ??= new (nativeOffice().OfficeWaitPaneWatches)()).watch(
      admission.id, pane.scope, () => pane.observe(),
      (end) => { binding.endPaneWaits(end.ids, end.exited); }
    );
    if (!signal && !watch) return admission.result;
    const onAbort = () => binding.abort(admission.id);
    signal?.addEventListener('abort', onAbort, { once: true });
    if (signal?.aborted) onAbort();
    return admission.result.finally(() => {
      signal?.removeEventListener('abort', onAbort);
      watch?.close();
    });
  }
}

function request(session: string, options: WaitOptionsBase): NativeWaitRequest {
  return {
    session,
    owner: options.owner,
    timeoutMs: options.timeoutMs,
    aborted: options.abortSignal?.aborted === true,
  };
}

export const sessionWaits = new SessionWaitRegistry();
