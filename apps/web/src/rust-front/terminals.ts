/**
 * The terminal lane: the console's client of the Rust owner of terminal state, on the private socket inherited from
 * the front (`reverie_contracts::terminal_lane_v1`).
 *
 * Requests carry an id and are answered by id, in any order. The owner also pushes events. Every frame from the owner
 * carries its generation, and an event older than the newest answer read here is dropped. Frames are at most 64 KiB.
 *
 * The lane cannot be reopened: its descriptor is inherited once. So nothing short of a finished descriptor ends it.
 * A request the owner does not answer in time fails alone with a 503 `TerminalLaneFault`. A frame this client cannot
 * read is dropped. A lost place in the stream is found again (terminal-lane-framing.ts), the requests in flight then
 * fail with 503, and a sampler toggle whose answer was lost is sent again unless the owner's published state already
 * shows it. Only when the front itself has gone does every call fail, and then the routes that need the owner answer
 * 503 while the rest of the console keeps serving. The console keeps no copy of what the owner holds.
 */
import { Socket } from 'node:net';
import type { ProcessStats } from '../types.js';
import { OUTCOME_UNKNOWN, TerminalLaneFault } from './terminal-lane-fault.js';
import { ASK, Deframer, FRAME_DEADLINE, MARK, framed, parsed } from './terminal-lane-framing.js';
import { terminalState } from './terminal-state.js';
import type { OwnerRegistration } from './terminal-state.js';
import type { AttachmentOptions } from './terminal-attachments.js';

const FD = 6;
const VERSION = 1;
/** The owner answers within ten seconds or refuses; past this the request has failed. */
const REPLY_TIMEOUT = 12_000;
/** The owner works on this many requests at once and refuses the next as busy. */
const MAX_IN_FLIGHT = 32;
/** Matches the hard cap on the owner's separate long-poll reply pool. */
const MAX_WAIT_REPLIES = 512;
/** The most panes one request names. */
const MAX_PANES = 256;
const MAX_SAFE = Number.MAX_SAFE_INTEGER;
const MUX_NAME = /^reverie-[a-f0-9-]+$/;
const MAX_MUX_NAME_BYTES = 64;
const MAX_PID = 2 ** 31 - 1;

/** The front's own child: the socket it inherited. */
const inherited = (): Socket => new Socket({ fd: FD, readable: true, writable: true });
let open = inherited;

/**
 * Open the terminal lane through `next` instead of the inherited descriptor. A server that runs outside the front's
 * own child process has no fd 6: a test that keeps the server in its own process relays the lane
 * (test/helpers/front.ts). The returned function puts the inherited descriptor back.
 */
export function useTerminalLaneSocket(next: () => Socket): () => void {
  open = next;
  return () => {
    if (open === next) open = inherited;
  };
}

export function terminalsInFront(): boolean {
  return process.env.REVERIE_FRONT_CHILD === '1' && process.env.REVERIE_FRONT_TERMINALS === '1';
}

export { TerminalLaneFault };
export {
  terminalReads,
  terminalReadsInFront,
  useTerminalReadWire,
  type TerminalReads,
  type TerminalReadWire,
} from './terminal-reads.js';
export {
  terminalState,
  terminalStateInFront,
  useTerminalStateFile,
  type OwnerState,
  type TerminalStateFile,
} from './terminal-state.js';

/** The pane a registration names. The owner reports usage for it only while tmux shows this name with this pid. */
export interface RegisteredPane {
  muxName: string;
  pid?: number;
}

/** One pane's usage as the owner sampled it. */
export interface PaneStatsRow extends ProcessStats {
  muxName: string;
  pid: number;
}

/** What a registry reconciliation found, by session id. */
export interface MuxReconciliation {
  alive: string[];
  dead: string[];
  discovered: string[];
}

/** How the repair of a publication incident ended. */
export type MuxRepair =
  | { kind: 'reconciled'; receipt: Record<string, unknown> }
  | { kind: 'changed' | 'busy' | 'unconfirmed' };

const ids = (value: unknown): value is string[] =>
  Array.isArray(value) && value.every((id) => typeof id === 'string');

interface Pending {
  resolve: (reply: unknown) => void;
  reject: (error: Error) => void;
  timeout: ReturnType<typeof setTimeout>;
}

type Listener<T> = (value: T) => void;

function record(value: unknown, keys: readonly string[]): Record<string, unknown> | undefined {
  if (value === null || typeof value !== 'object' || Array.isArray(value)) return undefined;
  const found = Object.keys(value);
  return found.length === keys.length && keys.every((key) => Object.hasOwn(value, key))
    ? (value as Record<string, unknown>)
    : undefined;
}

const counter = (value: unknown, minimum: number, maximum = MAX_SAFE): value is number =>
  typeof value === 'number' && Number.isInteger(value) && value >= minimum && value <= maximum;
const measure = (value: unknown): value is number => typeof value === 'number' && Number.isFinite(value) && value >= 0;
const paneName = (value: unknown): value is string =>
  typeof value === 'string' && MUX_NAME.test(value) && Buffer.byteLength(value) <= MAX_MUX_NAME_BYTES;

const ROW_KEYS = ['muxName', 'pid', 'memoryMB', 'cpuPercent', 'childCount', 'updatedAt'] as const;

/** The rows of a `stats` answer or event, or undefined when the document is not one. */
function statsRows(value: unknown): PaneStatsRow[] | undefined {
  const rows = record(record(value, ['stats'])?.stats, ['rows'])?.rows;
  if (!Array.isArray(rows) || rows.length > MAX_PANES) return undefined;
  const parsed: PaneStatsRow[] = [];
  for (const entry of rows) {
    const row = record(entry, ROW_KEYS);
    if (!row) return undefined;
    const { muxName, pid, memoryMB, cpuPercent, childCount, updatedAt } = row;
    if (
      !paneName(muxName) ||
      !counter(pid, 2, MAX_PID) ||
      !measure(memoryMB) ||
      !measure(cpuPercent) ||
      !counter(childCount, 0, 2 ** 32 - 1) ||
      !counter(updatedAt, 0)
    )
      return undefined;
    parsed.push({ muxName, pid, memoryMB, cpuPercent, childCount, updatedAt });
  }
  return parsed;
}

/** One console's end of the lane. The socket opens at the first request. */
export type ProbeResult = { kind: 'unknown' } | { kind: 'observed'; working: boolean | null } | { kind: 'rejected' };

export class TerminalLane {
  private socket?: Socket;
  /** The descriptor is finished. Nothing recovers a lane after this. */
  private lost = false;
  private readonly reader = new Deframer();
  private readonly pending = new Map<number, Pending>();
  private readonly waitReplies = new Map<number, Pending>();
  private nextId = 1;
  /** The generation of the newest answer read. An event below it describes what that answer already replaced. */
  private generation = 0;
  /**
   * A sampler toggle this console sent whose answer has not arrived: its interval, null for a stop, undefined when
   * none. Only such a toggle is sent again when the lane recovers: once answered, the owner's sampler is the owner's,
   * and the Office may have toggled it since.
   */
  private toggled?: number | null;
  /** The pane exit watch this console last asked for: its interval, null to stop it, undefined when never asked. */
  private watching?: number | null;
  private mouseWatching?: number | null;
  /** Wakes the reader for an unfinished frame's deadline, and to ask again while its place is lost. */
  private wake?: ReturnType<typeof setTimeout>;
  /** When a reader that is still lost asks again. */
  private asksAgain?: number;
  private readonly statsListeners = new Set<Listener<PaneStatsRow[]>>();
  private readonly lossListeners = new Set<Listener<void>>();
  private readonly metadataListeners = new Set<Listener<Record<string, unknown>>>();
  private readonly exitListeners = new Set<Listener<void>>();
  private readonly endListeners = new Set<Listener<void>>();
  private readonly attachmentListeners = new Set<Listener<void>>();

  /** Sample every live pane at this interval and deliver each sample to the `onStats` listeners. */
  async statsStart(intervalMs: number): Promise<void> {
    const reply = record(await this.toggle({ statsStart: { intervalMs } }, intervalMs), ['statsStarted']);
    if (!record(reply?.statsStarted, ['intervalMs'])) throw this.unavailable();
  }

  /** Stop the sampler. No sample is delivered after this resolves. */
  async statsStop(): Promise<void> {
    if ((await this.toggle('statsStop', null)) !== 'statsStopped') throw this.unavailable();
  }

  /** Send a sampler toggle, kept as unanswered from when it is written until its answer arrives. */
  private async toggle(op: unknown, sampling: number | null): Promise<unknown> {
    const before = this.nextId;
    const answer = this.request(op);
    // A request is numbered when it is written: one refused before that never reached the owner.
    if (this.nextId !== before) this.toggled = sampling;
    const reply = await answer;
    if (this.toggled === sampling) this.toggled = undefined;
    return reply;
  }

  /** One sample now: a row for each of these panes that tmux shows alive under that name and pid. */
  async statsRead(panes: readonly RegisteredPane[]): Promise<PaneStatsRow[]> {
    const asked = panes.flatMap(({ muxName, pid }) =>
      paneName(muxName) && counter(pid, 2, MAX_PID) ? [{ muxName, pid }] : []
    );
    const rows: PaneStatsRow[] = [];
    for (let from = 0; from < asked.length; from += MAX_PANES) {
      const part = statsRows(await this.request({ statsRead: { panes: asked.slice(from, from + MAX_PANES) } }));
      if (!part) throw this.unavailable();
      rows.push(...part);
    }
    return rows;
  }

  /**
   * Compare the registry with the panes tmux has now. The owner notes each tracked session's pane, drops the sessions
   * whose tmux session is gone and registers each unknown Office session; it types, starts and respawns nothing.
   */
  async muxReconcile(): Promise<MuxReconciliation> {
    const result = record(record(await this.request('muxReconcile'), ['muxReconciled'])?.muxReconciled, ['result'])?.result;
    const found = record(result, ['alive', 'dead', 'discovered']);
    if (!found || !ids(found.alive) || !ids(found.dead) || !ids(found.discovered)) throw this.unavailable();
    return { alive: found.alive, dead: found.dead, discovered: found.discovered };
  }

  /** Wait for the saved registry file to hold the registry as it is now, and say how that ended. */
  async muxFlush(): Promise<'saved' | 'deferred' | 'unconfirmed'> {
    const outcome = record(record(await this.request('muxFlush'), ['muxFlushed'])?.muxFlushed, ['outcome'])?.outcome;
    if (outcome !== 'saved' && outcome !== 'deferred' && outcome !== 'unconfirmed') throw this.unavailable();
    return outcome;
  }

  /** Repair one publication incident of the saved registry file with the registry as it is now. */
  async muxRepair(writerId: string, expectedIncidentId: string): Promise<MuxRepair> {
    const reply = await this.request({ muxRepair: { writerId, expectedIncidentId } });
    const outcome = record(record(reply, ['muxRepaired'])?.muxRepaired, ['outcome'])?.outcome;
    if (outcome === 'changed' || outcome === 'busy' || outcome === 'unconfirmed') return { kind: outcome };
    const receipt = record(record(outcome, ['reconciled'])?.reconciled, ['receipt'])?.receipt;
    if (receipt === null || typeof receipt !== 'object' || Array.isArray(receipt)) throw this.unavailable();
    return { kind: 'reconciled', receipt: receipt as Record<string, unknown> };
  }

  /** Read pane exits at this interval and call the `onPaneExits` listeners after each read. `null` stops it. */
  async paneExitsWatch(intervalMs: number | null): Promise<void> {
    // Kept before it is answered: a watch whose answer was lost is asked for again when the lane recovers.
    this.watching = intervalMs;
    const reply = record(await this.request({ paneExitsWatch: { intervalMs } }), ['paneExitsWatching']);
    if (!record(reply?.paneExitsWatching, ['intervalMs'])) throw this.unavailable();
  }

  async mouseModeWatch(intervalMs: number | null): Promise<void> {
    this.mouseWatching = intervalMs;
    const reply = record(await this.request({ mouseModeWatch: { intervalMs } }), ['mouseModeWatching']);
    if (record(reply?.mouseModeWatching, ['intervalMs'])?.intervalMs !== intervalMs) throw this.unavailable();
  }

  /** Carry out one tmux effect on the owner and return what it came to, as the owner wrote it. */
  async tmux(effect: unknown): Promise<unknown> {
    const reply = record(await this.request({ tmux: { effect } }), ['tmux']);
    const answer = record(reply?.tmux, ['outcome']);
    if (!answer) throw this.unavailable();
    return answer.outcome;
  }

  async attach(registration: OwnerRegistration, cols: number, rows: number, truecolor: boolean, display?: AttachmentOptions): Promise<unknown> {
    const reply = record(await this.request({ attach: { registration, cols, rows, truecolor, display } }), ['attachment']);
    return record(reply?.attachment, ['outcome'])?.outcome;
  }

  async endAttachment(handle: number): Promise<void> {
    const reply = record(await this.request({ endAttachment: { handle } }), ['attachment']);
    if (record(reply?.attachment, ['outcome'])?.outcome !== 'accepted') throw this.unavailable();
  }

  async attachmentInput(handle: number, ticket: number): Promise<unknown> {
    const reply = record(await this.request({ attachmentInput: { handle, ticket } }), ['attachment']);
    const outcome = record(reply?.attachment, ['outcome'])?.outcome;
    return record(record(outcome, ['inputSettled'])?.inputSettled, ['outcome'])?.outcome;
  }

  attachmentInputAvailable(): boolean {
    return this.pending.size < MAX_IN_FLIGHT && !this.reader.lost && this.connect() !== undefined;
  }

  async attachmentInputFence(handle: number, tag: unknown, recover: boolean): Promise<boolean> {
    const reply = record(await this.request({ attachmentInputFence: { handle, tag, recover } }), ['attachmentInputFence']);
    const held = record(reply?.attachmentInputFence, ['held'])?.held;
    if (typeof held !== 'boolean') throw this.unavailable();
    return held;
  }

  async muxInput(request: unknown): Promise<unknown> {
    const reply = record(await this.request({ muxInput: { request } }), ['muxInput']);
    const response = record(reply?.muxInput, ['outcome']);
    if (!response) throw this.unavailable();
    return response.outcome;
  }

  onAttachmentReady(listener: Listener<void>): () => void {
    this.attachmentListeners.add(listener);
    return () => void this.attachmentListeners.delete(listener);
  }

  /** One pane exit read now. The published state holds what it found when this resolves. */
  async paneExitsRefresh(): Promise<void> {
    if ((await this.request('paneExitsRefresh')) !== 'paneExitsRead') throw this.unavailable();
  }

  /** Each change of the saved registry file's publication status. */
  onMuxMetadata(listener: Listener<Record<string, unknown>>): () => void {
    this.metadataListeners.add(listener);
    return () => void this.metadataListeners.delete(listener);
  }

  /** Called when the owner ended a session on its own account; its published state names the registration. */
  onMuxEnded(listener: Listener<void>): () => void {
    this.endListeners.add(listener);
    return () => void this.endListeners.delete(listener);
  }

  /** Called after each pane exit read of the owner's watcher. */
  onPaneExits(listener: Listener<void>): () => void {
    this.exitListeners.add(listener);
    return () => void this.exitListeners.delete(listener);
  }

  /**
   * Open the lane now, behind a front, so the owner's events reach the listeners before this console asks anything.
   * The front's own routes start and stop the sampler, so the console may never send a request of its own.
   */
  open(): void {
    if (terminalsInFront()) this.connect();
  }

  /** Each sample of the running sampler. The returned function removes the listener. */
  onStats(listener: Listener<PaneStatsRow[]>): () => void {
    this.statsListeners.add(listener);
    return () => void this.statsListeners.delete(listener);
  }

  /** Called once if the lane's descriptor is finished after it was opened: the front has gone. */
  onLost(listener: Listener<void>): () => void {
    this.lossListeners.add(listener);
    return () => void this.lossListeners.delete(listener);
  }

  /** End the lane on purpose, when the server stops. The loss listeners are not called. */
  close(): void {
    this.lossListeners.clear();
    this.lose();
  }

  /** The descriptor is finished: every request fails from here on. */
  private lose(): void {
    const opened = this.socket !== undefined && !this.lost;
    this.lost = true;
    this.socket?.destroy();
    clearTimeout(this.wake);
    this.abandon();
    if (opened) for (const listener of this.lossListeners) listener();
  }

  /** Fail what is in flight. The owner may never have read it, or its answer may have been discarded. */
  private abandon(): void {
    for (const requests of [this.pending, this.waitReplies]) {
      for (const pending of requests.values()) {
        clearTimeout(pending.timeout);
        pending.reject(this.unavailable(true));
      }
      requests.clear();
    }
  }

  waitCompletion(token: number, timeoutMs: number): Promise<unknown> {
    return this.request({ waitCompletion: { token } }, timeoutMs);
  }

  awaitSessionDialog(handle: number, deadline: number, delayMs: number): Promise<boolean> {
    return this.awaitOriginalDeadline({ awaitSessionDialog: { handle, deadline } }, delayMs, 'sessionDialogElapsed');
  }

  awaitSessionPaneDeadline(handle: number, deadline: number, delayMs: number): Promise<boolean> {
    return this.awaitOriginalDeadline({ awaitSessionPaneDeadline: { handle, deadline } }, delayMs, 'sessionPaneElapsed');
  }

  sessionPaneDocument(request: Record<string, unknown>): Promise<unknown> {
    return this.request({ sessionPane: { request } });
  }

  sessionGraphDocument(request: Record<string, unknown>): Promise<unknown> {
    return this.request({ sessionGraph: { request } });
  }

  private async retryOriginalRead(error: unknown): Promise<void> {
    if (this.lost || !(error instanceof TerminalLaneFault) || ![429, 503].includes(error.statusCode)) throw error;
    await new Promise<void>((resolve) => setTimeout(resolve, FRAME_DEADLINE));
  }

  private async awaitOriginalDeadline(op: unknown, delayMs: number, kind: 'sessionDialogElapsed' | 'sessionPaneElapsed'): Promise<boolean> {
    for (;;) {
      try {
        const reply = record(await this.request(op, delayMs), [kind]);
        const elapsed = record(reply?.[kind], ['elapsed'])?.elapsed;
        if (typeof elapsed !== 'boolean') throw this.unavailable();
        return elapsed;
      } catch (error) {
        // Read the same native deadline after congestion or framing recovery; never rearm it.
        await this.retryOriginalRead(error);
      }
    }
  }

  async awaitSessionProbe(handle: number, probe: number): Promise<ProbeResult> {
    for (;;) {
      try {
        const reply = record(await this.request({ awaitSessionProbe: { handle, probe } }, 0), ['sessionProbe']);
        const outcome = record(reply?.sessionProbe, ['outcome'])?.outcome;
        if (record(outcome, ['kind'])?.kind === 'pending') continue;
        const complete = record(outcome, ['kind', 'result']);
        if (complete?.kind !== 'complete') throw this.unavailable();
        const result = complete.result;
        const marker = record(result, ['kind'])?.kind;
        if (marker === 'unknown' || marker === 'rejected') return { kind: marker };
        const observed = record(result, ['kind', 'working']);
        if (observed?.kind !== 'observed' || !(observed.working === null || typeof observed.working === 'boolean')) throw this.unavailable();
        return { kind: 'observed', working: observed.working };
      } catch (error) { await this.retryOriginalRead(error); }
    }
  }

  async awaitClaudeStartup(recording: number, attempt: number): Promise<boolean> {
    const reply = record(await this.request({ awaitClaudeStartup: { recording, attempt } }, 0), ['claudeStartup']);
    const status = record(reply?.claudeStartup, ['ready']);
    if (typeof status?.ready !== 'boolean') throw this.unavailable();
    return status.ready;
  }

  private request(op: unknown, waitMs?: number): Promise<unknown> {
    const socket = this.connect();
    // While the reader looks for its place, an answer would be discarded with the rest.
    if (!socket || this.reader.lost) return Promise.reject(this.unavailable());
    const requests = waitMs === undefined ? this.pending : this.waitReplies;
    if (requests.size >= (waitMs === undefined ? MAX_IN_FLIGHT : MAX_WAIT_REPLIES))
      return Promise.reject(new TerminalLaneFault(429, 'Wait before trying again'));
    const id = this.nextId++;
    const frame = framed({ version: VERSION, id, op });
    if (!frame) return Promise.reject(new TerminalLaneFault(400, 'Invalid terminal request'));
    return new Promise((resolve, reject) => {
      // A request the owner did not answer in time fails alone. Its late answer is ignored.
      const timeout = setTimeout(() => {
        requests.delete(id);
        reject(this.unavailable(true));
      }, (waitMs ?? 0) + REPLY_TIMEOUT);
      requests.set(id, { resolve, reject, timeout });
      this.write(frame);
    });
  }

  /** Frames and signals are written whole and in order. Only a finished descriptor fails a write. */
  private write(bytes: Buffer): void {
    this.socket?.write(bytes, (error) => {
      if (error) this.lose();
    });
  }

  private connect(): Socket | undefined {
    if (this.lost) return undefined;
    if (this.socket) return this.socket;
    if (!terminalsInFront()) {
      this.lost = true;
      return undefined;
    }
    try {
      const socket = open();
      socket.unref();
      socket.on('data', (chunk: Buffer) => this.read(chunk));
      socket.on('error', () => this.lose());
      socket.on('end', () => this.lose());
      socket.on('close', () => this.lose());
      this.socket = socket;
    } catch {
      this.lost = true;
    }
    return this.socket;
  }

  private read(chunk?: Buffer): void {
    if (chunk) this.reader.push(chunk);
    const now = performance.now();
    for (let taken = this.reader.take(now); taken && !this.lost; taken = this.reader.take(now)) {
      if (taken === 'lost') {
        this.abandon();
        this.ask(now);
      } else if (taken === 'asked') {
        // The owner lost its place in what this console sent, and may have missed any of it.
        this.write(MARK);
        this.abandon();
        this.restore();
      } else if (taken === 'found') {
        this.restore();
      } else {
        this.accept(parsed(taken.document));
      }
    }
    clearTimeout(this.wake);
    if (this.lost) return;
    // A reader that is still lost asks again: its ask may have been discarded by a peer that was lost too.
    const at = this.reader.lost ? this.asksAgain : this.reader.deadline;
    if (at === undefined) return;
    this.wake = setTimeout(
      () => {
        if (this.reader.lost) this.ask(performance.now());
        this.read();
      },
      Math.max(0, at - now)
    );
    this.wake.unref();
  }

  private ask(now: number): void {
    this.write(ASK);
    this.asksAgain = now + FRAME_DEADLINE;
  }

  /** Put back what the owner held for this console before either side lost its place. */
  private restore(): void {
    if (this.reader.lost) return;
    if (this.watching !== undefined) this.paneExitsWatch(this.watching).catch(() => undefined);
    if (this.mouseWatching !== undefined) this.mouseModeWatch(this.mouseWatching).catch(() => undefined);
    const toggled = this.toggled;
    if (toggled === undefined) return;
    // The owner may have carried the toggle out before the lane lost its place: what it runs now says.
    if (ownerSampling() === toggled) {
      this.toggled = undefined;
      return;
    }
    const restored = toggled === null ? this.statsStop() : this.statsStart(toggled);
    // A restore that fails is repeated by the next recovery, or by whoever asks for statistics next.
    restored.catch(() => undefined);
  }

  /** One frame from the owner. Anything but an answer, a refusal or an event in the version 1 shape is dropped. */
  private accept(frame: unknown): void {
    const event = record(frame, ['version', 'generation', 'event']);
    const answer =
      record(frame, ['version', 'id', 'generation', 'reply']) ??
      record(frame, ['version', 'id', 'generation', 'refused']);
    const generation = (event ?? answer)?.generation;
    if ((event ?? answer)?.version !== VERSION || !counter(generation, 1)) return this.unreadable(frame);
    if (event) {
      if (generation < this.generation) return;
      const rows = statsRows(event.event);
      if (rows) for (const listener of this.statsListeners) listener(rows);
      else if (event.event === 'paneExits') for (const listener of this.exitListeners) listener();
      else if (event.event === 'muxEnded') for (const listener of this.endListeners) listener();
      else if (event.event === 'attachmentReady') for (const listener of this.attachmentListeners) listener();
      else {
        const status = record(record(event.event, ['muxMetadata'])?.muxMetadata, ['status'])?.status;
        if (status !== null && typeof status === 'object' && !Array.isArray(status))
          for (const listener of this.metadataListeners) listener(status as Record<string, unknown>);
      }
      return;
    }
    if (!answer || !counter(answer.id, 1)) return;
    this.generation = Math.max(this.generation, generation);
    // An answer nobody waits for came after its request's deadline.
    const pending = this.takePending(answer.id);
    if (!pending) return;
    clearTimeout(pending.timeout);
    if (!Object.hasOwn(answer, 'refused')) return pending.resolve(answer.reply);
    const refused = record(answer.refused, ['status', 'error']);
    pending.reject(
      refused && counter(refused.status, 400, 599) && typeof refused.error === 'string'
        ? new TerminalLaneFault(refused.status, refused.error, refused.error === OUTCOME_UNKNOWN)
        : this.unavailable(true)
    );
  }

  /** A frame this client cannot read answers nothing. If it names a waiting request, that request fails now. */
  private unreadable(frame: unknown): void {
    const id = frame !== null && typeof frame === 'object' ? (frame as { id?: unknown }).id : undefined;
    const pending = typeof id === 'number' ? this.takePending(id) : undefined;
    if (!pending) return;
    clearTimeout(pending.timeout);
    pending.reject(this.unavailable(true));
  }

  private takePending(id: number): Pending | undefined {
    const requests = this.pending.has(id) ? this.pending : this.waitReplies;
    const pending = requests.get(id);
    requests.delete(id);
    return pending;
  }

  private unavailable(outcomeUnknown = false): TerminalLaneFault {
    return new TerminalLaneFault(503, 'Office terminals are unavailable', outcomeUnknown);
  }
}

/** Each record with the usage of the row that names its pane, and no `stats` field without one. */
export function withPaneStats<T extends RegisteredPane>(
  sessions: readonly T[],
  rows: readonly PaneStatsRow[]
): Array<T & { stats?: ProcessStats }> {
  const usage = new Map(rows.map(({ muxName, pid, ...stats }) => [`${muxName} ${pid}`, stats]));
  return sessions.map((session) => ({ ...session, stats: usage.get(`${session.muxName} ${session.pid}`) }));
}

/**
 * The sessions registered when the sample returns, each with the usage the owner confirmed for its pane. A lane that
 * is lost or busy leaves them without statistics: the list itself never depends on the lane.
 */
export async function sessionsWithStats<T extends RegisteredPane>(
  lane: Pick<TerminalLane, 'statsRead'>,
  registered: () => readonly T[]
): Promise<Array<T & { stats?: ProcessStats }>> {
  const rows = await lane.statsRead(registered()).catch((error: unknown) => {
    if (error instanceof TerminalLaneFault) return [];
    throw error;
  });
  return withPaneStats(registered(), rows);
}

/** The sampler the owner's published state shows: its interval, null when stopped, undefined when unreadable. */
function ownerSampling(): number | null | undefined {
  try {
    return terminalState().samplingMs ?? null;
  } catch {
    return undefined;
  }
}
