import { TerminalLaneFault } from './terminal-lane-fault.js';
import { terminalReads } from './terminal-reads.js';
import type { OwnerRegistration } from './terminal-state.js';
import type { TerminalLane } from './terminals.js';
import type { Effected, MuxKeys } from './tmux-effects.js';
import type { NewlineSequence } from '../config/cli-registry/types.js';

const partBytes = 16 * 1024;
const readsPerTurn = 8;

export type AttachmentPolicy = 'alternate-screen' | 'alternate-screen-and-mouse' | 'full';
export type AttachmentOptions = { policy: AttachmentPolicy; recording?: number };
export type RawInputReceiptTag = { clientId: string; seq: number; fingerprint: string };
export type RawInputOutcome = boolean | 'held' | 'unconfirmed';
export type HookSignal = 'stop' | 'blocked';
export type MuxInputEnd = 'written' | 'refused' | 'typedUnsent' | 'unconfirmed';
export type MuxInputClaim = MuxInputTicket | 'held' | 'refused';
export interface MuxInputTicket {
  key(keys: MuxKeys): Promise<Effected>;
  newline(chord: NewlineSequence): Promise<Effected>;
  copyDecision(screen: string, selection: string): Promise<Effected>;
  finish(outcome: MuxInputEnd): Promise<MuxInputEnd>;
  retry(): Promise<MuxInputClaim>;
}

function receiptTag(tag?: RawInputReceiptTag) {
  return tag && { ...tag, clientId: Buffer.from(tag.clientId, 'utf16le').toString('base64') };
}

export interface AttachmentDisplay {
  text: string | null;
  mouseTrackingChanges: boolean[];
}

function unavailable(): TerminalLaneFault {
  return new TerminalLaneFault(503, 'The attached terminal is unavailable');
}

function read(handle: number, request: unknown): unknown {
  const reply = terminalReads().request({ attachment: { handle, request } }) as
    { attachment?: { outcome?: unknown } };
  if (reply.attachment?.outcome === undefined) throw unavailable();
  return reply.attachment.outcome;
}

/** A temporary activity tap. The front retains the actual process and PTY. */
export class FrontAttachment {
  readonly #data = new Set<(text: string, display: AttachmentDisplay) => void>();
  readonly #exit = new Set<(result: { exitCode: number }) => void>();
  #ended = false;
  #ending?: Promise<void>;
  #mouseTracking = false;

  constructor(
    readonly pid: number,
    readonly handle: number,
    readonly tty: string,
    readonly recordsDisplay: boolean,
    private readonly owner: TerminalLane,
    private readonly wake: () => void,
    private readonly forget: () => void,
  ) {}

  onData(listener: (text: string, display: AttachmentDisplay) => void): { dispose(): void } {
    this.#data.add(listener);
    this.wake();
    return { dispose: () => { this.#data.delete(listener); } };
  }

  setDisplayPolicy(policy: AttachmentPolicy): void {
    if (read(this.handle, { displayPolicy: { policy } }) !== 'accepted') throw unavailable();
  }

  get mouseTracking(): boolean {
    return this.#mouseTracking;
  }

  resetDisplay(): boolean {
    if (read(this.handle, 'resetDisplay') !== 'accepted') throw unavailable();
    const wasTracking = this.#mouseTracking;
    this.#mouseTracking = false;
    return wasTracking;
  }

  onExit(listener: (result: { exitCode: number }) => void): { dispose(): void } {
    this.#exit.add(listener);
    return { dispose: () => { this.#exit.delete(listener); } };
  }

  write(input: string): void {
    this.stageWrite(input, false);
  }

  async writeConfirmed(input: string, tag?: RawInputReceiptTag): Promise<RawInputOutcome> {
    if (input.length === 0) return true;
    if (!this.owner.attachmentInputAvailable()) return false;
    try {
      const ticket = this.stageWrite(input, true, tag);
      if (ticket === undefined) throw unavailable();
      const outcome = await this.owner.attachmentInput(this.handle, ticket).catch(() => 'unconfirmed');
      if (outcome === 'written') return true;
      if (outcome === 'refused') return false;
      if (outcome === 'held') return 'held';
    } catch (error) {
      if (error instanceof TerminalLaneFault && !error.outcomeUnknown && [400, 409, 429].includes(error.statusCode))
        return false;
    }
    return 'unconfirmed';
  }

  async inputFence(tag?: RawInputReceiptTag, recover = false): Promise<boolean> {
    return this.owner.attachmentInputFence(this.handle, receiptTag(tag), recover);
  }

  beginMuxInput(identity: RawInputReceiptTag | string, expectEnter: boolean): Promise<MuxInputClaim> {
    const request = { handle: this.handle, expectEnter };
    return this.claimMuxInput(typeof identity === 'string'
      ? { beginInternal: { ...request, fingerprint: identity } }
      : { begin: { ...request, tag: receiptTag(identity) } });
  }

  private async claimMuxInput(request: unknown): Promise<MuxInputClaim> {
    let reply: unknown;
    try {
      reply = await this.owner.muxInput(request);
    } catch (error) {
      if (error instanceof TerminalLaneFault && !error.outcomeUnknown && error.statusCode === 409) return 'refused';
      return 'held';
    }
    if (reply === 'refused') return 'refused';
    const ticket = (reply as { opened?: { ticket?: unknown } } | null)?.opened?.ticket;
    if (typeof ticket !== 'string' || !/^[a-f0-9]{32}$/.test(ticket)) return 'held';
    const original = { handle: this.handle, ticket };
    const effect = async (request: unknown): Promise<Effected> => {
      const answer = await this.owner.muxInput(request).catch(() => undefined) as
        { key?: { effect?: Effected } } | undefined;
      const outcome = answer?.key?.effect;
      return outcome === 'applied' || outcome === 'refused' ? outcome : 'unconfirmed';
    };
    return Object.freeze({
      key: (keys: MuxKeys) => effect({ key: { ...original, keys } }),
      newline: (chord: NewlineSequence) => effect({ newline: { ...original, chord } }),
      copyDecision: (screen: string, selection: string) => effect({ copyDecision: { ...original, screen, selection } }),
      finish: async (outcome: MuxInputEnd): Promise<MuxInputEnd> => {
        const answer = await this.owner.muxInput({ finish: { ...original, outcome } }).catch(() => undefined) as
          { finished?: { outcome?: MuxInputEnd } } | undefined;
        return answer?.finished?.outcome === outcome ? outcome : 'unconfirmed';
      },
      retry: () => this.claimMuxInput({ retry: original }),
    });
  }

  fenceInput(): void {
    if (read(this.handle, 'fenceInput') !== 'accepted') throw unavailable();
  }

  notifyHook(signal: HookSignal): void {
    try {
      read(this.handle, { notifyHook: { signal } });
    } catch (error) {
      // The original attachment may have ended. Its report has no other destination.
      if (!(error instanceof TerminalLaneFault)) throw error;
    }
  }

  private stageWrite(input: string, tracked: boolean, tag?: RawInputReceiptTag): number | undefined {
    const bytes = Buffer.from(input, 'utf8');
    for (let offset = 0; offset < bytes.length; offset += partBytes) {
      const part = bytes.subarray(offset, offset + partBytes).toString('base64');
      const result = read(this.handle, { write: {
        offset, total: bytes.length, bytes: part, tracked, tag: offset === 0 ? receiptTag(tag) : undefined,
      } });
      if (tracked && offset + partBytes >= bytes.length) {
        const ticket = (result as { inputQueued?: { ticket?: number } } | null)?.inputQueued?.ticket;
        if (typeof ticket === 'number' && Number.isSafeInteger(ticket) && ticket > 0) return ticket;
        throw unavailable();
      }
      if (result !== 'accepted') throw unavailable();
    }
    return undefined;
  }

  get geometry(): { cols: number; rows: number } | null {
    try { return confirmedSize(read(this.handle, 'geometry')); }
    catch { return null; }
  }

  resize(cols: number, rows: number, viewport?: 'desktop' | 'mobile' | 'tablet', force = false): { cols: number; rows: number } {
    const kind = viewport === 'desktop' ? 'desktop' : viewport ? 'small' : 'unspecified';
    return confirmedSize(read(this.handle, { resize: { cols, rows, viewport: kind, force } }));
  }

  desktopConnection(id: string, connected: boolean): void {
    if (read(this.handle, { desktopConnection: { id: Number(id), connected } }) !== 'accepted') throw unavailable();
  }

  desktopActivity(): void {
    confirmedSize(read(this.handle, 'desktopActivity'));
  }

  clearDesktop(): void {
    if (read(this.handle, 'clearDesktop') !== 'accepted') throw unavailable();
  }

  end(): Promise<void> {
    if (this.#ended) return Promise.resolve();
    return this.#ending ??= this.owner.endAttachment(this.handle)
      .then(() => this.finish(0))
      .finally(() => { this.#ending = undefined; });
  }

  get exitConfirmed(): boolean {
    return this.#ended;
  }

  confirmClient(): void {
    if (this.#ended || read(this.handle, 'confirmClient') !== 'accepted') throw unavailable();
  }

  /** Drain a few parts and yield to other terminals before reading another batch. */
  drain(): boolean {
    if (this.#ended || !this.#data.size) return false;
    for (let count = 0; count < readsPerTurn; count++) {
      let result: unknown;
      try {
        result = read(this.handle, 'next');
      } catch {
        // Only an exit report or a confirmed end can settle the original child.
        return false;
      }
      if (result === 'waiting') return false;
      const reply = result as {
        output?: { raw: string; display: string | null; mouseTrackingChanges: boolean[] };
        exited?: { code: number };
      };
      if (reply.exited) {
        this.finish(reply.exited.code);
        return false;
      }
      const output = reply.output;
      if (!output || typeof output.raw !== 'string' ||
        (output.display !== null && typeof output.display !== 'string') ||
        !Array.isArray(output.mouseTrackingChanges)) return false;
      if (!output.raw && !output.display && !output.mouseTrackingChanges.length) continue;
      this.#mouseTracking = output.mouseTrackingChanges.at(-1) ?? this.#mouseTracking;
      for (const listener of this.#data) {
        listener(output.raw, { text: output.display, mouseTrackingChanges: output.mouseTrackingChanges });
      }
    }
    return true;
  }

  private finish(exitCode: number): void {
    if (this.#ended) return;
    this.#ended = true;
    this.forget();
    for (const listener of this.#exit) listener({ exitCode });
    this.#data.clear();
    this.#exit.clear();
  }
}

function confirmedSize(value: unknown): { cols: number; rows: number } {
  const reply = value as { sized?: { cols: number; rows: number } };
  if (!reply.sized || !Number.isInteger(reply.sized.cols) || !Number.isInteger(reply.sized.rows))
    throw unavailable();
  return reply.sized;
}

export class AttachmentTap {
  private readonly clients = new Map<number, FrontAttachment>();
  private immediate?: ReturnType<typeof setImmediate>;
  private fallback?: ReturnType<typeof setInterval>;

  constructor(private readonly lane: TerminalLane) {
    lane.onAttachmentReady(() => this.wake());
  }

  async open(registration: OwnerRegistration, cols: number, rows: number, truecolor: boolean, display?: AttachmentOptions): Promise<FrontAttachment> {
    const reply = await this.lane.attach(registration, cols, rows, truecolor, display) as
      { opened?: { handle: number; pid: number; tty: string; cols: number; rows: number } };
    const open = reply?.opened;
    if (!open || !Number.isSafeInteger(open.handle) || open.handle < 1 ||
      !Number.isSafeInteger(open.pid) || open.pid < 2 || !/^\/dev\/pts\/\d+$/.test(open.tty) ||
      !Number.isInteger(open.cols) || !Number.isInteger(open.rows))
      throw unavailable();
    try {
      if (read(open.handle, 'claim') !== 'accepted') throw unavailable();
    } catch (error) {
      await this.lane.endAttachment(open.handle);
      throw error;
    }
    const attachment = new FrontAttachment(open.pid, open.handle, open.tty, display?.recording !== undefined, this.lane,
      () => this.wake(), () => this.forget(open.handle));
    this.clients.set(open.handle, attachment);
    // A full event queue may coalesce or drop pulses. A pending-output
    // query also finds bytes produced before the open reply arrived.
    this.fallback ??= setInterval(() => this.wake(), 100);
    this.fallback.unref();
    return attachment;
  }

  private forget(handle: number): void {
    this.clients.delete(handle);
    if (this.clients.size) return;
    clearInterval(this.fallback);
    this.fallback = undefined;
  }

  private wake(): void {
    if (this.immediate || !this.clients.size) return;
    this.immediate = setImmediate(() => {
      this.immediate = undefined;
      let handles: unknown;
      try {
        handles = (terminalReads().request('attachmentsReady') as
          { attachmentsReady?: { handles?: unknown } }).attachmentsReady?.handles;
      } catch {
        return;
      }
      if (!Array.isArray(handles)) return;
      let more = false;
      for (const handle of handles) more = this.clients.get(handle)?.drain() || more;
      if (more) this.wake();
    });
    this.immediate.unref();
  }
}
