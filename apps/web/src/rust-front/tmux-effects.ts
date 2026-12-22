/**
 * The tmux effects of the console's terminal manager, carried out by Rust (`reverie_contracts::terminal_lane_v1::Effect`).
 *
 * The Rust terminal owner behind the front carries each one out on the Office socket: asynchronous effects on the
 * command lane (descriptor 6), the ones the manager waits for on the read lane (descriptor 7). An effect names what to
 * do and carries values, never a tmux command line. Tests answer them with a fake owner (`test/helpers`).
 *
 * A failure of the lane is the answer tmux gives when it does not answer: a question is unanswered, a change is not
 * confirmed. A text longer than one frame crosses in parts (`hold` and `take`).
 */
import type { NativeTerminalCommand } from '../owner-auth/native-module.js';
import type { NewlineSequence } from '../config/cli-registry/types.js';
import { terminalReads } from './terminal-reads.js';
import type { OwnerRegistration } from './terminal-state.js';
import type { TerminalLane } from './terminals.js';
import type { MuxInputTicket } from './terminal-attachments.js';

/** A text the owner holds between parts, or one sent whole. */
type Text = string | { held: number };

export type MuxKeys =
  | { literal: { text: Text } }
  | 'enter'
  | 'escape'
  | { stage: { text: Text; buffer: string } }
  | { paste: { buffer: string } }
  | { discard: { buffer: string } };

export interface PaneHistory {
  lines: number;
  maxBytes: number;
  scrollback?: string;
  screen?: string;
}

/** One registration of one session (`reverie_contracts::terminal_lane_v1::Registration`). */
export interface ViewerRegistration {
  sessionId: string;
  generation: number;
}

/** The console's own tmux client of a Docker viewer pane: its process and terminal. */
export interface ViewerClient {
  pid: number;
  tty: string;
}

/** A question to the Docker viewer proof the owner holds for one registration (`terminal_lane_v1::Viewer`). */
export type ViewerQuestion =
  | { issued: { registration: ViewerRegistration } }
  | { server: { registration: ViewerRegistration } }
  | { attachable: { registration: ViewerRegistration } }
  | { client: { registration: ViewerRegistration } & ViewerClient }
  | { detach: { registration: ViewerRegistration } & ViewerClient }
  | { gone: { registration: ViewerRegistration } & ViewerClient };

/** What the console launched in a Docker viewer pane. */
export interface ViewerLaunch {
  argv: readonly string[];
  shell: string;
  legacy: readonly string[] | null;
}

export type Effect =
  | 'available'
  | 'serverPid'
  | 'server'
  | { providerHooks: { name: string; pid: number; generation: string } }
  | { viewer: ViewerQuestion | { capture: { registration: ViewerRegistration; command: Text } } }
  | 'liveness'
  | 'trueColor'
  | { exists: { name: string } }
  | { panePid: { name: string } }
  | { paneDead: { name: string } }
  | { panes: { name: string } }
  | { create: { name: string; historyLimit: number; environment: Record<string, string> } }
  | { setHistory: { names: string[]; limit: number } }
  | { setEnvironment: { name: string; key: string; value: Text | null } }
  | { hideStatus: { name: string } }
  | { mouse: { name: string; on: boolean } }
  | { kill: { name: string } }
  | { end: { name: string; only: number | null } }
  | { tree: { pid: number } }
  | { survivors: { processes: TreeProcess[] } }
  | {
      launch: { name: string; program: Text; onlyIfDead: boolean; boxed: boolean; environment: Record<string, string> };
    }
  | { input: { name: string; pid: number; keys: MuxKeys } }
  | { teammateInput: { name: string; pane: string; text: Text } }
  | { capture: { name: string; pane: string | null; escapes: boolean } }
  | { signIn: { name: string; registration: OwnerRegistration } }
  | { activityScreen: { name: string; registration: OwnerRegistration; escapes: boolean } }
  | { newline: { name: string; registration: OwnerRegistration; chord: NewlineSequence } }
  | {
      replay: {
        name: string;
        pane: string | null;
        history: { lines: number; maxBytes: number; scrollback: Text | null; screen: Text | null } | null;
        registration?: OwnerRegistration;
      };
    }
  | { hold: { part: string; to: number | null } }
  | { take: { held: number } };

export type Effected = 'applied' | 'refused' | 'unconfirmed';

/**
 * What ending a session came to (`terminal_lane_v1::Ended`): refused (not an Office session, or the owner runs in
 * it), unverified (an end bound to one pane found another and signalled nothing), unconfirmed (a process outlived
 * the wait, or a bound end did not see its pane gone) or ended.
 */
export type Ended = 'refused' | 'unverified' | 'unconfirmed' | 'ended';

/** One process with the start time that tells it from a later one with its pid (`terminal_lane_v1::Process`). */
export interface TreeProcess {
  pid: number;
  startTime: number;
}

/** The provider hooks a live local pane was launched with: the pane binding its hook events name, and their generation. */
export interface ProviderHooks {
  pane: string;
  generation: string;
}

export interface PaneGeometry {
  cols: number;
  rows: number;
  cursorX: number;
  cursorY: number;
  historyLines: number | null;
  alternateOn: boolean | null;
}

interface Part {
  part: string;
  rest: number | null;
}

type Outcome =
  | { done: boolean }
  | { pid: number | null }
  | { effected: Effected }
  | { text: Part | null }
  | { signedOut: boolean | null }
  | { frame: { geometry: PaneGeometry | null; text: Part } }
  | { held: number }
  | { hooks: ProviderHooks | null }
  | { ended: Ended }
  | { processes: TreeProcess[] };

/** How an effect reaches Rust: the owner's lanes, or the native module in this process. */
export interface EffectTransport {
  run(effect: Effect): Promise<unknown>;
  runSync(effect: Effect): unknown;
  /** The most UTF-8 bytes of text one effect carries whole. */
  readonly maxPart: number;
}

/** `reverie_contracts::terminal_lane_v1::MAX_PART`. */
const MAX_PART = 8 * 1024;

/** The owner behind the front. */
export function ownerTransport(lane: TerminalLane): EffectTransport {
  return {
    run: (effect) => lane.tmux(effect),
    runSync: (effect) => {
      const reply = terminalReads().request({ tmux: { effect } }) as { tmux?: { outcome?: unknown } } | null;
      return reply?.tmux?.outcome;
    },
    maxPart: MAX_PART,
  };
}

/** `text` cut into parts of at most `max` UTF-8 bytes, never inside a character. */
function parts(text: string, max: number): string[] {
  const found: string[] = [];
  let part = '';
  let bytes = 0;
  for (const character of text) {
    const size = Buffer.byteLength(character);
    if (bytes + size > max) {
      found.push(part);
      part = '';
      bytes = 0;
    }
    part += character;
    bytes += size;
  }
  found.push(part);
  return found;
}

const counter = (value: unknown): value is number =>
  typeof value === 'number' && Number.isSafeInteger(value) && value >= 1;

/** The tmux effects of one Office socket. */
export class TmuxEffects {
  constructor(private readonly transport: EffectTransport) {}

  /** `text` as an effect carries it: whole when it fits one part, otherwise held with the owner. */
  private text(text: string): Text {
    if (Buffer.byteLength(text) <= this.transport.maxPart) return text;
    let held: number | null = null;
    for (const part of parts(text, this.transport.maxPart)) {
      const outcome = this.transport.runSync({ hold: { part, to: held } }) as Outcome | undefined;
      if (!outcome || !('held' in outcome) || !counter(outcome.held)) throw new Error('A long text was not held');
      held = outcome.held;
    }
    return { held: held! };
  }

  /** The whole of a text the owner answered with in parts. */
  private whole(part: Part): string {
    let text = part.part;
    for (let rest = part.rest; rest !== null; ) {
      const outcome = this.transport.runSync({ take: { held: rest } }) as Outcome | undefined;
      const next = outcome && 'text' in outcome ? outcome.text : null;
      if (!next || typeof next.part !== 'string') throw new Error('A long answer was cut short');
      text += next.part;
      rest = next.rest;
    }
    return text;
  }

  private async ask(effect: () => Effect): Promise<Outcome | undefined> {
    try {
      return (await this.transport.run(effect())) as Outcome | undefined;
    } catch {
      return undefined;
    }
  }

  private askSync(effect: () => Effect): Outcome | undefined {
    try {
      return this.transport.runSync(effect()) as Outcome | undefined;
    } catch {
      return undefined;
    }
  }

  private static done(outcome: Outcome | undefined): boolean {
    return !!outcome && 'done' in outcome && outcome.done === true;
  }

  private static pid(outcome: Outcome | undefined): number | null {
    return outcome && 'pid' in outcome && counter(outcome.pid) ? outcome.pid : null;
  }

  private static effected(outcome: Outcome | undefined): Effected {
    const effected = outcome && 'effected' in outcome ? outcome.effected : undefined;
    return effected === 'applied' || effected === 'refused' ? effected : 'unconfirmed';
  }

  private textOf(outcome: Outcome | undefined): string | null {
    if (!outcome || !('text' in outcome) || !outcome.text) return null;
    try {
      return this.whole(outcome.text);
    } catch {
      return null;
    }
  }

  available(): boolean {
    return TmuxEffects.done(this.askSync(() => 'available'));
  }

  exists(name: string): boolean {
    return TmuxEffects.done(this.askSync(() => ({ exists: { name } })));
  }

  paneDead(name: string): boolean {
    return TmuxEffects.done(this.askSync(() => ({ paneDead: { name } })));
  }

  async panePid(name: string): Promise<number | null> {
    return TmuxEffects.pid(await this.ask(() => ({ panePid: { name } })));
  }

  async serverPid(): Promise<number | null> {
    return TmuxEffects.pid(await this.ask(() => 'serverPid'));
  }

  /** The tmux server's process id and socket path as `PID|PATH`, while this thread waits. */
  server(): string | null {
    return this.textOf(this.askSync(() => 'server'));
  }

  /**
   * Ask the owner's Docker viewer proof while this thread waits. `false` is a refusal, also when the owner did not
   * answer.
   */
  viewer(question: ViewerQuestion): boolean {
    return TmuxEffects.done(this.askSync(() => ({ viewer: question })));
  }

  /** `viewer` for a change the owner makes with tmux: a client detached, or read as gone. */
  async viewerAsync(question: ViewerQuestion): Promise<boolean> {
    return TmuxEffects.done(await this.ask(() => ({ viewer: question })));
  }

  /** Have the owner take the proof of the pane the console launched for `registration`. */
  async captureViewer(registration: ViewerRegistration, launched: ViewerLaunch): Promise<boolean> {
    return TmuxEffects.done(
      await this.ask(() => ({ viewer: { capture: { registration, command: this.text(JSON.stringify(launched)) } } }))
    );
  }

  /** The provider hooks of the live pane `pid` of session `name`, when it was launched with `generation`. */
  async providerHooks(name: string, pid: number, generation: string): Promise<ProviderHooks | null> {
    const outcome = await this.ask(() => ({ providerHooks: { name, pid, generation } }));
    const hooks = outcome && 'hooks' in outcome ? outcome.hooks : null;
    return hooks && typeof hooks.pane === 'string' && typeof hooks.generation === 'string' ? hooks : null;
  }

  /** Every pane of the socket as `pane_dead pane_pid session_name`, or null when tmux did not answer. */
  async liveness(): Promise<string | null> {
    return this.textOf(await this.ask(() => 'liveness'));
  }

  /** Every pane of one session as `id:index:pid:width:height`, or null. */
  async panes(name: string): Promise<string | null> {
    return this.textOf(await this.ask(() => ({ panes: { name } })));
  }

  /** Create the detached session. The tmux client gets exactly `environment`. */
  create(name: string, historyLimit: number, environment: NodeJS.ProcessEnv): boolean {
    return TmuxEffects.done(
      this.askSync(() => ({ create: { name, historyLimit, environment: defined(environment) } }))
    );
  }

  async setHistory(names: string[], limit: number): Promise<void> {
    await this.ask(() => ({ setHistory: { names, limit } }));
  }

  /** Set a variable of the session's environment, or remove it when `value` is undefined. */
  setEnvironment(name: string, key: string, value: string | undefined): boolean {
    return TmuxEffects.done(
      this.askSync(() => ({ setEnvironment: { name, key, value: value === undefined ? null : this.text(value) } }))
    );
  }

  async hideStatus(name: string): Promise<boolean> {
    return TmuxEffects.done(await this.ask(() => ({ hideStatus: { name } })));
  }

  async trueColor(): Promise<boolean> {
    return TmuxEffects.done(await this.ask(() => 'trueColor'));
  }

  async mouse(name: string, on: boolean): Promise<boolean> {
    return TmuxEffects.done(await this.ask(() => ({ mouse: { name, on } })));
  }

  /**
   * End the session: its pane process, the descendants verified under it, and the session itself. With `only`, only
   * while the live pane is that process, and never the session by name. A lost answer is unconfirmed.
   */
  async end(name: string, only: number | null): Promise<Ended> {
    const outcome = await this.ask(() => ({ end: { name, only } }));
    const ended = outcome && 'ended' in outcome ? outcome.ended : undefined;
    return ended === 'refused' || ended === 'unverified' || ended === 'ended' ? ended : 'unconfirmed';
  }

  /** Process `pid` and its descendants as the owner reads them now; empty when it is gone or the owner did not answer. */
  async tree(pid: number): Promise<TreeProcess[]> {
    return TmuxEffects.processes(await this.ask(() => ({ tree: { pid } })));
  }

  /** Which of `processes` still run as the same process. Empty when the owner did not answer. */
  async survivors(processes: readonly TreeProcess[]): Promise<TreeProcess[]> {
    return TmuxEffects.processes(await this.ask(() => ({ survivors: { processes: [...processes] } })));
  }

  private static processes(outcome: Outcome | undefined): TreeProcess[] {
    const processes = outcome && 'processes' in outcome ? outcome.processes : [];
    return processes.filter((p) => Number.isSafeInteger(p.pid) && Number.isSafeInteger(p.startTime));
  }

  async kill(name: string): Promise<boolean> {
    return TmuxEffects.done(await this.ask(() => ({ kill: { name } })));
  }

  /**
   * Run `program` with bash in the session's pane. The request leaves before this returns, as the native child was
   * started before the caller yielded its admission.
   */
  launch(
    name: string,
    launch: { program: string; onlyIfDead: boolean; boxed: boolean; environment: NodeJS.ProcessEnv }
  ): Promise<Effected> {
    const effect = (): Effect => ({
      launch: {
        name,
        program: this.text(launch.program),
        onlyIfDead: launch.onlyIfDead,
        boxed: launch.boxed,
        environment: defined(launch.environment),
      },
    });
    return this.ask(effect).then(TmuxEffects.effected);
  }

  /** Keys for the session's active pane, only while its process is `pid`. Sent before this returns. */
  input(name: string, pid: number, command: NativeTerminalCommand, receipt?: MuxInputTicket): Promise<Effected> {
    if (receipt) return receipt.key(this.keys(command));
    return this.ask(() => ({ input: { name, pid, keys: this.keys(command) } })).then(TmuxEffects.effected);
  }

  private keys(command: NativeTerminalCommand): MuxKeys {
    switch (command.kind) {
      case 'literal':
        return { literal: { text: this.text(command.text) } };
      case 'enter':
      case 'escape':
        return command.kind;
      case 'stage':
        return { stage: { text: this.text(command.text), buffer: command.buffer } };
      case 'paste':
        return { paste: { buffer: command.buffer } };
      case 'discard':
        return { discard: { buffer: command.buffer } };
    }
  }

  teammateInput(name: string, pane: string, text: string): boolean {
    return TmuxEffects.done(this.askSync(() => ({ teammateInput: { name, pane, text: this.text(text) } })));
  }

  /** The visible screen's text, with its styles when `escapes`, while this thread waits. */
  capture(name: string, pane: string | undefined, escapes: boolean): string | null {
    return this.textOf(this.askSync(() => ({ capture: { name, pane: pane ?? null, escapes } })));
  }

  async captureAsync(name: string, pane: string | undefined, escapes: boolean): Promise<string | null> {
    return this.textOf(await this.ask(() => ({ capture: { name, pane: pane ?? null, escapes } })));
  }

  async signedOut(name: string, registration: OwnerRegistration): Promise<boolean | null> {
    const reply = await this.ask(() => ({ signIn: { name, registration } }));
    return reply && 'signedOut' in reply && typeof reply.signedOut === 'boolean' ? reply.signedOut : null;
  }

  async activityScreen(name: string, registration: OwnerRegistration, escapes: boolean): Promise<string | null | undefined> {
    const reply = await this.ask(() => ({ activityScreen: { name, registration, escapes } }));
    return reply && 'text' in reply ? this.textOf(reply) : undefined;
  }

  async newline(name: string, registration: OwnerRegistration, chord: NewlineSequence): Promise<Effected> {
    return TmuxEffects.effected(await this.ask(() => ({ newline: { name, registration, chord } })));
  }

  /** A pane's screen, or its scrollback with `history`, as a terminal replays it. */
  async replay(
    name: string,
    pane: string | undefined,
    history: PaneHistory | undefined,
    registration?: OwnerRegistration
  ): Promise<{ geometry: PaneGeometry | null; text: string } | null> {
    const outcome = await this.ask(() => ({
      replay: {
        name,
        pane: pane ?? null,
        registration,
        history: history
          ? {
              lines: history.lines,
              maxBytes: history.maxBytes,
              scrollback: history.scrollback === undefined ? null : this.text(history.scrollback),
              screen: history.screen === undefined ? null : this.text(history.screen),
            }
          : null,
      },
    }));
    if (!outcome || !('frame' in outcome)) return null;
    try {
      return { geometry: outcome.frame.geometry, text: this.whole(outcome.frame.text) };
    } catch {
      return null;
    }
  }
}

/** The variables of an environment that have a value. */
function defined(environment: NodeJS.ProcessEnv): Record<string, string> {
  const result: Record<string, string> = {};
  for (const [key, value] of Object.entries(environment)) if (value !== undefined) result[key] = value;
  return result;
}
