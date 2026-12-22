/** The console's handle on the Docker viewer proof the Rust terminal owner holds for one registered row
 * (`reverie_application::office_terminals::viewer`). The owner reads every piece of evidence itself, from `/proc`, the
 * socket and tmux, and decides; this handle names the registration and checks the caller's own admission before it
 * asks and again after the owner answered. It grants no create, launch, signal, input, native-provider or idle
 * authority. Only the manager's acknowledged dispatch may retain one. */
import type { TerminalMultiplexer, MuxSession } from './mux-interface.js';
import { dockerProviderProbeArguments } from './docker-employee-provider-view-native.js';
import type {
  TmuxEffects,
  ViewerClient,
  ViewerQuestion,
  ViewerRegistration,
} from './rust-front/tmux-effects.js';

export type DockerViewerCommand = Readonly<{ argv: readonly string[]; shellCommand: string }>;
const origin = Symbol('original acknowledged Docker viewer process');
function refuse(): never {
  throw Error('Original Docker viewer pane is unconfirmed');
}
/** A throwing observation is a refusal; its detail never crosses. */
function observed(read: () => boolean): boolean {
  try {
    return read() === true;
  } catch {
    return false;
  }
}
/** The attach probe of a laptop image built before the native one. Rust accepts
 * it only for a vector that does not run the native probe. */
function legacyProbe(row: MuxSession): string[] | null {
  const principal = row.docker?.continuation;
  if (!principal) return null;
  try {
    return dockerProviderProbeArguments(
      'attach', row.sessionId, principal.operationId, 'none',
      principal.planReplacement?.runtimeNamespace, false
    ).slice(0, -1);
  } catch {
    return null;
  }
}

export class DockerViewerPane {
  readonly #effects: TmuxEffects;
  readonly #mux: TerminalMultiplexer;
  readonly #row: MuxSession;
  readonly #registration: ViewerRegistration;
  private constructor(
    issuer: symbol,
    effects: TmuxEffects,
    mux: TerminalMultiplexer,
    row: MuxSession,
    registration: ViewerRegistration
  ) {
    if (issuer !== origin) refuse();
    this.#effects = effects;
    this.#mux = mux;
    this.#row = row;
    this.#registration = Object.freeze({ ...registration });
    Object.freeze(this);
  }
  /** Have the owner take the proof of the pane just launched for `registration` with `command`. */
  static async capture(
    effects: TmuxEffects,
    mux: TerminalMultiplexer,
    row: MuxSession,
    registration: ViewerRegistration,
    command: DockerViewerCommand
  ): Promise<DockerViewerPane | undefined> {
    if (mux.getSession(row.sessionId) !== row || registration.sessionId !== row.sessionId) return undefined;
    const launched = { argv: [...command.argv], shell: command.shellCommand, legacy: legacyProbe(row) };
    if (!(await effects.captureViewer(registration, launched))) return undefined;
    return new DockerViewerPane(origin, effects, mux, row, registration);
  }
  /** Ask the owner while this exact row is registered and the caller still admits it, before and after. */
  #ask(mux: TerminalMultiplexer, row: MuxSession, current: () => boolean, question: ViewerQuestion): void {
    const scope = () =>
      mux === this.#mux && row === this.#row && observed(() => mux.getSession(row.sessionId) === row) && observed(current);
    if (!scope() || !this.#effects.viewer(question) || !scope()) refuse();
  }
  #question(kind: 'issued' | 'server' | 'attachable'): ViewerQuestion {
    const registration = this.#registration;
    if (kind === 'issued') return { issued: { registration } };
    return kind === 'server' ? { server: { registration } } : { attachable: { registration } };
  }
  /** Deny-only original issuance and server currency. Never proves a live pane. */
  requireIssued(mux: TerminalMultiplexer, row: MuxSession, current: () => boolean): void {
    if (typeof this !== 'object' || this === null || !(#registration in this)) refuse();
    this.#ask(mux, row, current, this.#question('issued'));
  }
  /** The original server alone, whatever became of the pane: a dead pane may be launched again under it, and that
   * launch takes a proof of its own. */
  requireServer(mux: TerminalMultiplexer, row: MuxSession, current: () => boolean): void {
    if (typeof this !== 'object' || this === null || !(#registration in this)) refuse();
    this.#ask(mux, row, current, this.#question('server'));
  }
  /** Only the actual exact Docker executable/vector may qualify attachment. */
  require(mux: TerminalMultiplexer, row: MuxSession, current: () => boolean): void {
    if (typeof this !== 'object' || this === null || !(#registration in this)) refuse();
    this.#ask(mux, row, current, this.#question('attachable'));
  }
  /** The console's own client of this pane shows the proven pane alone, attached to the proven server through the
   * proven socket. The owner reads the client census itself. */
  requireClient(client: ViewerClient, current: () => boolean): void {
    if (typeof this !== 'object' || this === null || !(#registration in this)) refuse();
    const { pid, tty } = client;
    if (!Number.isSafeInteger(pid) || pid <= 1 || typeof tty !== 'string') refuse();
    this.#ask(this.#mux, this.#row, current, { client: { registration: this.#registration, pid, tty } });
  }
}
Object.freeze(DockerViewerPane.prototype);
