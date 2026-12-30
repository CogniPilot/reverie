/** Paired console transport for the waits owned by the Rust front. */
import type {
  NativeAdmission,
  NativeSessionWaits,
  NativeWaitLimit,
  NativeWaitRequest,
  OutputWaitResult,
  SignalWaitResult,
  WaitHistory,
  WaitSignal,
} from '../web/session-wait-registry.js';
import { TerminalLaneFault } from './terminal-lane-fault.js';
import { terminalReads } from './terminal-reads.js';
import type { TerminalLane } from './terminals.js';

const PART_UNITS = 12 * 1024;
const SHUTDOWN_REPLY_MS = 1000;
const unavailable = () => new TerminalLaneFault(503, 'Office terminal waits are unavailable');
const units = (text: string) => Buffer.from(text, 'utf16le').toString('base64');
const optionalUnits = (text?: string) => text === undefined ? undefined : units(text);

type WireResult = Omit<SignalWaitResult, 'signal'> & {
  evidence: { signal: { signal: WaitSignal | null } } | { output: { snippet: string | null } };
};
type WireReply =
  | 'done'
  | { count: { settled: number } }
  | { counts: { signal: number; output: number; owner: number; total: number; stopped: boolean } }
  | { limit: { scope: NativeWaitLimit['scope']; max: number } }
  | { pending: { token: number } }
  | { ready: { result: WireResult } };

export interface AttachedInputWait {
  registration: number;
  attachment: number;
  recording: number;
  wait: { session: string; owner: string | null; timeoutMs: number; aborted: boolean };
  until: readonly WaitSignal[];
  current: WaitSignal | null;
  fresh: boolean;
}

export type WaitReservation =
  | { reserveInputWait: { id: number; scope: AttachedInputWait } }
  | { reserveReadWait: { id: number; grant: {
      registration: number;
      attachment: number | null;
      recording: number;
      wait: AttachedInputWait['wait'];
      intent: { kind: 'signal'; until: readonly WaitSignal[]; current: WaitSignal | null; fresh: boolean }
        | { kind: 'output'; needle: string; nocase: boolean; historyUnits: number };
      status: string;
      limitPaused: boolean;
      paneDead: boolean;
      hookEpoch: number;
    } } };

function answer(reply: unknown): WireReply {
  const outcome = (reply as { wait?: { outcome?: WireReply } } | null)?.wait?.outcome;
  if (outcome === 'done' || (outcome && typeof outcome === 'object')) return outcome;
  throw unavailable();
}

function limit({ scope, max }: { scope: NativeWaitLimit['scope']; max: number }): NativeWaitLimit {
  const suffix = scope === 'owner' ? ' for this user' : scope === 'session' ? ' on this session' : '';
  return { scope, message: `Too many concurrent waits${suffix} (scope: ${scope}, max ${max})` };
}

function projection(result: WireResult, kind: 'signal' | 'output'): SignalWaitResult | OutputWaitResult {
  const { evidence, ...timing } = result;
  if (kind === 'signal' && 'signal' in evidence) return { ...timing, signal: evidence.signal.signal };
  if (kind === 'output' && 'output' in evidence) {
    const part = evidence.output.snippet;
    return { ...timing, matched: part !== null, snippet: part === null ? null : Buffer.from(part, 'base64').toString('utf16le') };
  }
  throw unavailable();
}

export class FrontSessionWaits implements NativeSessionWaits {
  private readonly reads = terminalReads();
  /** Delivery interest only. The front owns permission to register and all wait counts. */
  private readonly outputInterest = new Map<string, number>();
  private readonly pending = new Set<Promise<unknown>>();

  constructor(private readonly lane: TerminalLane, limits: { total: number; owner: number; session: number }) {
    if (this.read({ configure: { limits } }) !== 'done') throw unavailable();
  }

  get stopped(): boolean { return this.counts().stopped; }
  signalCount(session: string): number { return this.counts(session).signal; }
  outputCount(session: string): number { return this.counts(session).output; }
  sessionCount(session: string): number {
    const counts = this.counts(session);
    return counts.signal + counts.output;
  }
  totalCount(): number { return this.counts().total; }
  ownerCount(owner: string): number { return this.counts(undefined, owner).owner; }
  watchingOutput(session: string): boolean { return this.outputInterest.has(session); }

  capacity(session: string, owner?: string): NativeWaitLimit | undefined {
    const reply = this.read({ capacity: { session: units(session), owner: optionalUnits(owner) } });
    if (reply === 'done') return undefined;
    if ('limit' in reply) return limit(reply.limit);
    throw unavailable();
  }

  waitSignal(wait: NativeWaitRequest, until: readonly WaitSignal[], current: WaitSignal | undefined,
    fresh: boolean): NativeAdmission<SignalWaitResult> {
    return this.admit(wait, 'signal', { signal: { wait: this.wire(wait), until, current, fresh } });
  }

  reserve(reservation: WaitReservation): NativeWaitLimit | undefined {
    const reply = answer(this.reads.request(reservation));
    if (reply === 'done') return undefined;
    if ('limit' in reply) return limit(reply.limit);
    throw unavailable();
  }

  waitOutput(wait: NativeWaitRequest, needle: string, nocase: boolean, initial: string | undefined,
    history?: WaitHistory): NativeAdmission<OutputWaitResult> {
    // Paired history stays in the owner's recording.
    if (initial !== undefined) throw unavailable();
    return this.admit(wait, 'output', { output: { wait: this.wire(wait), needle: units(needle), nocase, history } });
  }

  notifySignal(session: string, signal: WaitSignal): number {
    return this.deliver({ notifySignal: { session: units(session), signal } });
  }

  notifyOutput(session: string, text: string): number {
    const key = units(session);
    let settled = 0;
    for (let offset = 0; offset < text.length; offset += PART_UNITS) {
      const chunk = units(text.slice(offset, offset + PART_UNITS));
      settled += this.deliver({ notifyOutput: { session: key, offset, total: text.length, chunk } });
    }
    return settled;
  }

  abort(token: number): void { this.deliver({ abort: { token } }); }
  endPaneWaits(tokens: readonly number[], exited: boolean): number { return this.deliver({ endPane: { tokens, exited } }); }
  cancelSession(session: string): number { return this.deliver({ cancelSession: { session: units(session), exit: false } }); }
  endSession(session: string): number { return this.deliver({ cancelSession: { session: units(session), exit: true } }); }
  stop(): number { return this.deliver('stop'); }

  /** Leave the command descriptor open while the front reports the ended waits. */
  async drain(): Promise<void> {
    if (this.pending.size === 0) return;
    let timer: ReturnType<typeof setTimeout> | undefined;
    try {
      await Promise.race([
        Promise.allSettled(this.pending),
        new Promise<void>((resolve) => { timer = setTimeout(resolve, SHUTDOWN_REPLY_MS); }),
      ]);
    } finally {
      clearTimeout(timer);
    }
  }

  private wire(wait: NativeWaitRequest) {
    return { ...wait, session: units(wait.session), owner: optionalUnits(wait.owner) };
  }

  private read(request: unknown): WireReply {
    return answer(this.reads.request({ wait: { request } }));
  }

  private counts(session?: string, owner?: string) {
    const reply = this.read({ counts: { session: optionalUnits(session), owner: optionalUnits(owner) } });
    if (reply !== 'done' && 'counts' in reply) return reply.counts;
    throw unavailable();
  }

  private deliver(request: unknown): number {
    try {
      const reply = this.read(request);
      return reply !== 'done' && 'count' in reply ? reply.count.settled : 0;
    } catch (error) {
      if (!(error instanceof TerminalLaneFault)) throw error;
      // A failed observation must never interrupt an active terminal.
      return 0;
    }
  }

  private admit<T extends SignalWaitResult | OutputWaitResult>(
    wait: NativeWaitRequest, kind: 'signal' | 'output', request: unknown,
  ): NativeAdmission<T> {
    const reply = this.read(request);
    if (reply === 'done') throw unavailable();
    if ('limit' in reply) return limit(reply.limit);
    if ('ready' in reply) return projection(reply.ready.result, kind) as T;
    if (!('pending' in reply)) throw unavailable();
    const id = reply.pending.token;
    const release = kind === 'output' ? this.addOutputInterest(wait.session) : () => {};
    const result: Promise<T> = this.lane.waitCompletion(id, wait.timeoutMs).then((frame) => {
      const completed = answer(frame);
      if (completed === 'done' || !('ready' in completed)) throw unavailable();
      return projection(completed.ready.result, kind) as T;
    }).catch((error: unknown) => {
      this.abort(id);
      throw error;
    }).finally(() => {
      release();
      this.pending.delete(result);
    });
    this.pending.add(result);
    return { id, result };
  }

  private addOutputInterest(session: string): () => void {
    this.outputInterest.set(session, (this.outputInterest.get(session) ?? 0) + 1);
    return () => {
      const remaining = (this.outputInterest.get(session) ?? 1) - 1;
      if (remaining === 0) this.outputInterest.delete(session);
      else this.outputInterest.set(session, remaining);
    };
  }
}
