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
import type { NativeMuxStartupPane, NativeTerminalCommand } from '../owner-auth/native-module.js';
import type { NewlineSequence } from '../config/cli-registry/types.js';
import { terminalReads } from './terminal-reads.js';
import type { OwnerMuxMutation, OwnerRegistration } from './terminal-state.js';
import type { TerminalLane } from './terminals.js';
import type { MuxInputTicket } from './terminal-attachments.js';
import type { PaneLiveness } from '../signal-target.js';
import type { ProviderPaneObservation } from '../mux-interface.js';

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

export interface PaneLaunch {
  program: string;
  onlyIfDead: boolean;
  boxed: boolean;
  environment: NodeJS.ProcessEnv;
}

/** A viewer reconnect has no option to force a live pane to restart. */
export type PaneRestart = Omit<PaneLaunch, 'onlyIfDead'> & {
  owner: string | undefined;
  mode: 'workerViewer' | 'deadOnly' | 'force';
};

type LaunchWire = Omit<PaneLaunch, 'program' | 'environment'> & {
  program: Text;
  environment: Record<string, string>;
};

export type Effect =
  | 'available'
  | 'serverPid'
  | 'server'
  | { observeLocalHooks: { registration: OwnerRegistration; generation: string } }
  | { publishLocalHooks: { registration: OwnerRegistration; ticket: number } }
  | { clearLocalHooks: { registration: OwnerRegistration } }
  | { viewer: ViewerQuestion | { capture: { registration: ViewerRegistration; command: Text } } }
  | 'liveness'
  | { registeredLiveness: { name: string; registration: OwnerRegistration } }
  | { waitPaneDead: { name: string; registration: OwnerRegistration } }
  | { providerObservation: { name: string; registration: OwnerRegistration; captureScreen: boolean } }
  | 'trueColor'
  | { exists: { name: string } }
  | { panePid: { name: string } }
  | { paneDead: { name: string } }
  | { startupPane: { name: string } }
  | { create: { name: string; historyLimit: number; environment: Record<string, string> } }
  | { createClaimed: { mutation: OwnerMuxMutation; historyLimit: number; environment: Record<string, string> } }
  | { setHistory: { names: string[]; limit: number } }
  | { setEnvironment: { name: string; key: string; value: Text | null; mutation?: OwnerMuxMutation } }
  | { hideStatus: { name: string } }
  | { kill: { name: string } }
  | { end: { name: string; only: number | null } }
  | { endClaimed: { mutation: OwnerMuxMutation; scope: EndScope } }
  | { tree: { pid: number } }
  | { survivors: { processes: TreeProcess[] } }
  | { launch: LaunchWire & { name: string } }
  | { launchCreated: Omit<LaunchWire, 'onlyIfDead'> & { mutation: OwnerMuxMutation; row: Text } }
  | { respawn: Omit<LaunchWire, 'onlyIfDead'> & {
      mutation: OwnerMuxMutation; registration: OwnerRegistration; owner?: string; mode: PaneRestart['mode'];
    } }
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
export type EndScope = 'session' | 'pane';

/** One process with the start time that tells it from a later one with its pid (`terminal_lane_v1::Process`). */
export interface TreeProcess {
  pid: number;
  startTime: number;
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
  | { startupPane: NativeMuxStartupPane }
  | { registeredLiveness: PaneLiveness }
  | { providerObservation: Omit<ProviderPaneObservation, 'screen'> & { screen: Part | null } }
  | { respawned: { registration: OwnerRegistration; pid: number } | null }
  | { effected: Effected }
  | { text: Part | null }
  | { signedOut: boolean | null }
  | { frame: { geometry: PaneGeometry | null; text: Part } }
  | { held: number }
  | { localHookObservation: number | null }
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

  waitPaneDead(name: string, registration: OwnerRegistration): boolean {
    return TmuxEffects.done(this.askSync(() => ({ waitPaneDead: { name, registration } })));
  }

  async startupPane(name: string): Promise<NativeMuxStartupPane> {
    const outcome = await this.ask(() => ({ startupPane: { name } }));
    const observation = outcome && 'startupPane' in outcome ? outcome.startupPane : undefined;
    return observation === 'live' || observation === 'dead' || observation === 'missing' ? observation : 'unknown';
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

  async observeLocalHooks(registration: OwnerRegistration, generation: string): Promise<number | null> {
    const outcome = await this.ask(() => ({ observeLocalHooks: { registration, generation } }));
    const ticket = outcome && 'localHookObservation' in outcome ? outcome.localHookObservation : null;
    return counter(ticket) ? ticket : null;
  }

  publishLocalHooks(registration: OwnerRegistration, ticket: number): boolean {
    return TmuxEffects.done(this.askSync(() => ({ publishLocalHooks: { registration, ticket } })));
  }

  clearLocalHooks(registration: OwnerRegistration): void {
    this.askSync(() => ({ clearLocalHooks: { registration } }));
  }

  /** Every pane of the socket as `pane_dead pane_pid session_name`, or null when tmux did not answer. */
  async liveness(): Promise<string | null> {
    return this.textOf(await this.ask(() => 'liveness'));
  }

  async registeredLiveness(name: string, registration: OwnerRegistration): Promise<PaneLiveness> {
    const outcome = await this.ask(() => ({ registeredLiveness: { name, registration } }));
    return TmuxEffects.paneLiveness(outcome && 'registeredLiveness' in outcome ? outcome.registeredLiveness : undefined);
  }

  async observeProviderPane(
    name: string, registration: OwnerRegistration, captureScreen: boolean
  ): Promise<ProviderPaneObservation | undefined> {
    const outcome = await this.ask(() => ({ providerObservation: { name, registration, captureScreen } }));
    if (!outcome || !('providerObservation' in outcome)) return undefined;
    const { before, after, screen } = outcome.providerObservation;
    return {
      before: TmuxEffects.paneLiveness(before),
      after: TmuxEffects.paneLiveness(after),
      screen: this.textOf({ text: screen }),
    };
  }

  private static paneLiveness(pane: PaneLiveness | undefined): PaneLiveness {
    switch (pane?.state) {
      case 'live':
        if (Number.isSafeInteger(pane.pid) && pane.pid > 0) return { state: 'live', pid: pane.pid };
        break;
      case 'dead':
      case 'missing':
      case 'ambiguous':
        return { state: pane.state };
    }
    return { state: 'unreadable' };
  }

  /** Create the detached session. The tmux client gets exactly `environment`. */
  create(name: string, historyLimit: number, environment: NodeJS.ProcessEnv): boolean {
    return TmuxEffects.done(
      this.askSync(() => ({ create: { name, historyLimit, environment: defined(environment) } }))
    );
  }

  async createClaimed(mutation: OwnerMuxMutation, historyLimit: number, environment: NodeJS.ProcessEnv): Promise<boolean> {
    return TmuxEffects.done(await this.ask(() => ({ createClaimed: { mutation, historyLimit, environment: defined(environment) } })));
  }

  async setHistory(names: string[], limit: number): Promise<void> {
    await this.ask(() => ({ setHistory: { names, limit } }));
  }

  /** Set a variable of the session's environment, or remove it when `value` is undefined. */
  setEnvironment(name: string, key: string, value: string | undefined, mutation?: OwnerMuxMutation): boolean {
    return TmuxEffects.done(
      this.askSync(() => ({ setEnvironment: { name, key, value: value === undefined ? null : this.text(value), ...(mutation && {mutation}) } }))
    );
  }

  async hideStatus(name: string): Promise<boolean> {
    return TmuxEffects.done(await this.ask(() => ({ hideStatus: { name } })));
  }

  async trueColor(): Promise<boolean> {
    return TmuxEffects.done(await this.ask(() => 'trueColor'));
  }

  /**
   * End the session: its pane process, the descendants verified under it, and the session itself. With `only`, only
   * while the live pane is that process, and never the session by name. A lost answer is unconfirmed.
   */
  async end(name: string, only: number | null): Promise<Ended> {
    return TmuxEffects.ended(await this.ask(() => ({ end: { name, only } })));
  }

  async endClaimed(mutation: OwnerMuxMutation, scope: EndScope): Promise<Ended> {
    return TmuxEffects.ended(await this.ask(() => ({ endClaimed: { mutation, scope } })));
  }

  private static ended(outcome: Outcome | undefined): Ended {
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
  launch(name: string, launch: PaneLaunch): Promise<Effected> {
    return this.ask(() => ({ launch: { name, ...this.launchWire(launch) } })).then(TmuxEffects.effected);
  }

  async launchCreated(mutation: OwnerMuxMutation, launch: PaneLaunch, row: string): Promise<boolean> {
    return TmuxEffects.done(await this.ask(() => ({
      launchCreated: {
        mutation, program: this.text(launch.program), boxed: launch.boxed,
        environment: defined(launch.environment), row: this.text(row),
      },
    })));
  }

  async respawn(mutation: OwnerMuxMutation, registration: OwnerRegistration, launch: PaneRestart) {
    const outcome = await this.ask(() => ({
      respawn: {
        mutation, registration, owner: launch.owner, mode: launch.mode,
        program: this.text(launch.program), boxed: launch.boxed, environment: defined(launch.environment),
      },
    }));
    const reply = outcome && 'respawned' in outcome ? outcome.respawned : null;
    if (!reply || !counter(reply.pid) || reply.pid <= 1 || reply.registration?.sessionId !== mutation.sessionId ||
      !counter(reply.registration.generation)) return null;
    return reply;
  }

  private launchWire(launch: PaneLaunch): LaunchWire {
    return {
      program: this.text(launch.program),
      onlyIfDead: launch.onlyIfDead,
      boxed: launch.boxed,
      environment: defined(launch.environment),
    };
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
