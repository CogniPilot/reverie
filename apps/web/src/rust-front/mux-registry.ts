/**
 * The console's view of the mux registry the Rust terminal owner holds
 * (`reverie_application::office_terminals::mux`).
 *
 * The owner is the registry and the only writer of `mux-sessions.json`. This module asks it for every change on the
 * synchronous lane and reads what it holds from the published state, checking the owner's sequence on every access.
 *
 * The rest of the console compares session rows by identity, keys `WeakMap`s on them and changes them in place. So
 * this view hands out one object per registered row and keeps it for as long as the owner keeps that row: a respawn
 * and a property change update the object in place, and only a new registration of the id gives a new object. A
 * change made in place reaches the owner at the next `save()`, as one row in the console's own property order, which
 * is the order the saved file has always had.
 */
import type { MuxSession } from '../mux-interface.js';
import { nativeOffice, type NativeMuxRegistration } from '../owner-auth/native-module.js';
import { TerminalLaneFault } from './terminal-lane-fault.js';
import { terminalReads } from './terminal-reads.js';
import { terminalState, type OwnerMux, type OwnerPaneExit, type OwnerState } from './terminal-state.js';
import type { Ended, EndScope, PaneLaunch, TmuxEffects, ViewerRegistration } from './tmux-effects.js';

/** The exclusive claim one create or respawn holds on a session id. */
export type MuxClaim = object;

/** Slots for the owner's timestamps and pane PID preserve the saved record's property order. */
export type MuxCreation = Omit<MuxSession, 'pid' | 'createdAt'> & {pid: null; createdAt: null};

/** What the mux manager needs of a registry, whoever holds it. */
export interface MuxRegistry {
  readonly size: number;
  readonly hasMutations: boolean;
  has(id: string): boolean;
  get(id: string): MuxSession | undefined;
  set(id: string, row: MuxSession): void;
  delete(id: string): boolean;
  keys(): string[];
  values(): MuxSession[];
  observe(id: string, name: string | undefined, pid: number | undefined): NativeMuxRegistration | null;
  current(registration: NativeMuxRegistration, name: string | undefined, pid: number | undefined): boolean;
  /** The owner's registration of `row` while it is the row registered under `id`. */
  registration(id: string, row: MuxSession): ViewerRegistration | undefined;
  beginMutation(id: string): MuxClaim | null;
  mutating(id: string): boolean;
  ownsMutation(claim: MuxClaim): boolean;
  prepareCreation(claim: MuxClaim, name: string, historyLimit: number, environment: NodeJS.ProcessEnv): Promise<boolean>;
  setLaunchEnvironment(claim: MuxClaim, name: string, key: string, value: string | undefined): boolean;
  launchCreated(claim: MuxClaim, row: MuxCreation, launch: PaneLaunch, current: () => boolean): Promise<boolean>;
  publishCreated(claim: MuxClaim): MuxSession | undefined;
  /** Restart the claimed pane and read the original row with its confirmed replacement PID. */
  respawn(claim: MuxClaim, launch: PaneLaunch, current: () => boolean): Promise<number | null>;
  endClaimed(claim: MuxClaim, scope: EndScope, current: () => boolean): Promise<Ended>;
  publishEnd(claim: MuxClaim): boolean;
  releaseMutation(claim: MuxClaim): void;
  /** Hand every row that was changed in place to the registry's owner. */
  save(): void;
}

interface Claim {
  readonly sessionId: string;
  readonly serial: number;
}

interface Entry {
  /** The object the console holds for this row. */
  row: MuxSession;
  born: number;
  generation: number;
  /** The row as the owner holds it, and its text. A difference from `row` is a change not yet saved. */
  base: Record<string, unknown>;
  text: string;
}

function shaped(value: unknown, keys: readonly string[]): Record<string, unknown> | undefined {
  if (value === null || typeof value !== 'object' || Array.isArray(value)) return undefined;
  const found = Object.keys(value);
  return found.length === keys.length && keys.every((key) => Object.hasOwn(value, key))
    ? (value as Record<string, unknown>)
    : undefined;
}

const counter = (value: unknown): value is number =>
  typeof value === 'number' && Number.isInteger(value) && value >= 1 && value <= Number.MAX_SAFE_INTEGER;

const refused = (error: unknown, status: number): boolean =>
  error instanceof TerminalLaneFault && error.statusCode === status;

/** The owner may have carried the request out: only its published state can say. */
const unknownOutcome = (error: unknown): boolean => error instanceof TerminalLaneFault && error.outcomeUnknown;

function unavailable(): TerminalLaneFault {
  return new TerminalLaneFault(503, 'Office terminals are unavailable');
}

/** The generation in a `muxRegistered` answer for `sessionId`. */
function registered(reply: unknown, sessionId: string): number {
  const registration = shaped(shaped(shaped(reply, ['muxRegistered'])?.muxRegistered, ['registration'])?.registration, [
    'sessionId',
    'generation',
  ]);
  if (!registration || registration.sessionId !== sessionId || !counter(registration.generation)) throw unavailable();
  return registration.generation;
}

/** The registry of the Rust owner, behind the terminal lanes. */
export class LaneRegistry implements MuxRegistry {
  private entries = new Map<string, Entry>();
  /** The published state the entries were last brought up to. */
  private seen?: OwnerState;
  /** The claims this console holds, by session id. */
  private readonly claims = new Map<string, Claim>();
  /**
   * Input admission compares registrations inside the native module. This mirror gives each registration of the
   * owner one native identity: it is renewed whenever the owner's generation for the id moves.
   */
  private readonly mirror = new (nativeOffice().OfficeMuxRegistry)();
  private vanishedListener?: (sessionId: string) => void;
  private endedListener?: (sessionId: string, row: MuxSession) => void;
  /** Rows this console is removing: their disappearance is its own doing, not news. */
  private readonly removing = new Set<string>();

  constructor(private readonly effects: TmuxEffects) {}

  /** Call `listener` with each row the owner ended on its own account, as this console last held it. */
  onEnded(listener: (sessionId: string, row: MuxSession) => void): void {
    this.endedListener = listener;
  }

  /**
   * Call `listener` with each row the owner removed that this console did not remove itself, except the ones it
   * ended (`onEnded`).
   */
  onVanished(listener: (sessionId: string) => void): void {
    this.vanishedListener = listener;
  }

  /**
   * The owner's state. The owner publishes it when it starts, which a console that is starting beside it can be
   * ahead of. So the first look that finds nothing asks the owner on the read lane, which answers once the owner is
   * there and has published.
   */
  private published(): OwnerState {
    try {
      return terminalState();
    } catch (error) {
      if (this.seen) throw error;
      terminalReads().status();
      return terminalState();
    }
  }

  /** The registry as the owner published it now, with every row object brought up to it. */
  private sync(): OwnerMux {
    const state = this.published();
    if (!state.mux) throw unavailable();
    if (state === this.seen) return state.mux;
    const next = new Map<string, Entry>();
    for (const published of state.mux.sessions) {
      const id = published.sessionId;
      const text = JSON.stringify(published.row);
      let entry = this.entries.get(id);
      if (entry && entry.born === published.born) {
        if (text !== entry.text) merge(entry, published.row, text);
        if (entry.generation !== published.generation) this.mirror.set(id, entry.row);
        entry.generation = published.generation;
      } else {
        // The published document is the reader's own: the console's row is a copy with the same property order.
        const row = JSON.parse(text) as MuxSession;
        entry = { row, born: published.born, generation: published.generation, base: published.row, text };
        this.mirror.set(id, row);
      }
      next.set(id, entry);
    }
    const gone = [...this.entries].filter(([id]) => !next.has(id) && !this.removing.has(id));
    for (const id of this.entries.keys()) if (!next.has(id)) this.mirror.delete(id);
    this.entries = next;
    this.seen = state;
    // Rows the owner dropped without this console asking: a session it ended, or a reconciliation whose answer may
    // never have arrived. Announced after the read that found them, never from inside it.
    const endedHere = (id: string, entry: Entry) =>
      state.mux!.ended.some((ended) => ended.sessionId === id && ended.generation === entry.generation);
    const vanished = this.vanishedListener;
    const ended = this.endedListener;
    if (gone.length > 0)
      queueMicrotask(() => {
        for (const [id, entry] of gone) {
          if (endedHere(id, entry)) ended?.(id, entry.row);
          else vanished?.(id);
        }
      });
    return state.mux;
  }

  get size(): number {
    this.sync();
    return this.entries.size;
  }

  get hasMutations(): boolean {
    return this.claims.size > 0;
  }

  has(id: string): boolean {
    this.sync();
    return this.entries.has(id);
  }

  get(id: string): MuxSession | undefined {
    this.sync();
    return this.entries.get(id)?.row;
  }

  keys(): string[] {
    this.sync();
    return [...this.entries.keys()];
  }

  values(): MuxSession[] {
    this.sync();
    return [...this.entries.values()].map((entry) => entry.row);
  }

  /** Register `row` under `id`, replacing any row of that id. `row` itself becomes the console's object for it. */
  set(id: string, row: MuxSession): void {
    if (row.sessionId !== id) throw new TerminalLaneFault(400, 'Invalid terminal request');
    const generation = registered(terminalReads().request({ muxRegister: { row } }), id);
    this.adopt(id, row, generation);
  }

  private adopt(id: string, row: MuxSession, generation: number): void {
    const text = JSON.stringify(row);
    this.entries.set(id, { row, born: generation, generation, base: JSON.parse(text), text });
    this.mirror.set(id, row);
  }

  delete(id: string): boolean {
    this.removing.add(id);
    try {
      return this.remove(id);
    } finally {
      this.removing.delete(id);
    }
  }

  private remove(id: string): boolean {
    for (let attempt = 0; attempt < 2; attempt++) {
      this.sync();
      const entry = this.entries.get(id);
      if (!entry) return false;
      try {
        terminalReads().request({ muxRemove: { registration: { sessionId: id, generation: entry.generation } } });
        this.entries.delete(id);
        this.mirror.delete(id);
        return true;
      } catch (error) {
        if (unknownOutcome(error)) {
          // The removal may have happened. The published registry says whether the row is still there.
          this.seen = undefined;
          if (!this.has(id)) return true;
          throw error;
        }
        if (!refused(error, 409)) throw error;
        // The registration moved under this view. Read it again and remove what is there now.
        this.seen = undefined;
      }
    }
    return false;
  }

  observe(id: string, name: string | undefined, pid: number | undefined): NativeMuxRegistration | null {
    this.sync();
    return this.entries.has(id) ? this.mirror.observe(id, name, pid) : null;
  }

  current(registration: NativeMuxRegistration, name: string | undefined, pid: number | undefined): boolean {
    this.sync();
    return this.mirror.current(registration, name, pid);
  }

  registration(id: string, row: MuxSession): ViewerRegistration | undefined {
    this.sync();
    const entry = this.entries.get(id);
    return entry?.row === row ? { sessionId: id, generation: entry.generation } : undefined;
  }

  beginMutation(id: string): MuxClaim | null {
    if (this.claims.has(id)) return null;
    for (let attempt = 0; attempt < 2; attempt++) {
      try {
        const reply = terminalReads().request({ muxBegin: { sessionId: id } });
        const mutation = shaped(shaped(shaped(reply, ['muxBegun'])?.muxBegun, ['mutation'])?.mutation, [
          'sessionId',
          'serial',
        ]);
        if (!mutation || mutation.sessionId !== id || !counter(mutation.serial)) throw unavailable();
        const claim: Claim = Object.freeze({ sessionId: id, serial: mutation.serial });
        this.claims.set(id, claim);
        return claim;
      } catch (error) {
        if (!refused(error, 409)) throw error;
        // This console is the only claimant and holds no claim on the id: the owner's claim belongs to a request
        // whose answer never arrived. Give it back and claim again.
        terminalReads().request({ muxAbandon: { sessionId: id } });
      }
    }
    return null;
  }

  mutating(id: string): boolean {
    return this.claims.has(id);
  }

  private held(claim: MuxClaim): Claim | undefined {
    const held = this.claims.get((claim as Claim).sessionId);
    return held === claim ? held : undefined;
  }

  ownsMutation(claim: MuxClaim): boolean {
    const held = this.held(claim);
    if (!held) return false;
    return this.sync().mutations.some(({ sessionId, serial }) => sessionId === held.sessionId && serial === held.serial);
  }

  async prepareCreation(claim: MuxClaim, _name: string, historyLimit: number, environment: NodeJS.ProcessEnv): Promise<boolean> {
    const held = this.held(claim);
    return !!held && this.ownsMutation(claim) && this.effects.createClaimed(held, historyLimit, environment);
  }

  setLaunchEnvironment(claim: MuxClaim, name: string, key: string, value: string | undefined): boolean {
    const held = this.held(claim);
    return !!held && this.effects.setEnvironment(name, key, value, held);
  }

  async launchCreated(claim: MuxClaim, row: MuxCreation, launch: PaneLaunch, current: () => boolean): Promise<boolean> {
    const held = this.held(claim);
    return !!held && row.sessionId === held.sessionId && this.ownsMutation(claim) && current() &&
      this.effects.launchCreated(held, launch, JSON.stringify(row));
  }

  publishCreated(claim: MuxClaim): MuxSession | undefined {
    const held = this.held(claim);
    if (!held || !this.ownsMutation(claim)) return undefined;
    try {
      const reply = terminalReads().request({ muxCreatePublish: { mutation: held } });
      const generation = registered(reply, held.sessionId);
      if (!this.ownsMutation(claim)) return undefined;
      const entry = this.entries.get(held.sessionId);
      return entry?.born === generation && entry.generation === generation ? entry.row : undefined;
    } catch (error) {
      if (unknownOutcome(error) || refused(error, 409) || refused(error, 400)) return undefined;
      throw error;
    }
  }

  async respawn(claim: MuxClaim, launch: PaneLaunch, current: () => boolean): Promise<number | null> {
    const held = this.held(claim);
    if (!held || !this.ownsMutation(claim) || !current()) return null;
    const original = this.entries.get(held.sessionId)?.row;
    if (!original) return null;
    const reply = await this.effects.respawn(held, launch);
    if (!reply || !this.ownsMutation(claim)) return null;
    const entry = this.entries.get(held.sessionId);
    return entry?.row === original && entry.generation === reply.registration.generation &&
      entry.row.pid === reply.pid ? reply.pid : null;
  }

  async endClaimed(claim: MuxClaim, scope: EndScope, current: () => boolean): Promise<Ended> {
    const held = this.held(claim);
    if (!held || !this.ownsMutation(claim) || !current()) return 'unverified';
    return this.effects.endClaimed(held, scope);
  }

  publishEnd(claim: MuxClaim): boolean {
    const held = this.held(claim);
    if (!held || !this.ownsMutation(claim)) return false;
    const original = this.entries.get(held.sessionId);
    if (!original) return false;
    const generation = original.generation;
    let acknowledged = false;
    try {
      acknowledged = terminalReads().request({ muxEndPublish: { mutation: held } }) === 'muxDone';
    } catch (error) {
      if (refused(error, 409) || refused(error, 400)) return false;
      if (!unknownOutcome(error)) throw error;
    }
    // A lost reply can only be confirmed by the exact ended registration.
    const published = this.sync();
    return acknowledged || published.ended.some((ended) =>
      ended.sessionId === held.sessionId && ended.generation === generation
    );
  }

  releaseMutation(claim: MuxClaim): void {
    const held = this.held(claim);
    if (!held) return;
    this.claims.delete(held.sessionId);
    try {
      terminalReads().request({ muxRelease: { mutation: held } });
    } catch {
      // A claim the owner still holds is given back by the next claim on this id.
    }
  }

  /**
   * Hand every row that was changed in place to the owner. A row the owner cannot take now stays changed here and is
   * handed over by the next save.
   */
  save(): void {
    try {
      // First take what the owner changed, so a row handed over carries the owner's own changes back unchanged.
      this.sync();
    } catch (error) {
      console.error('[MuxRegistry] The registry was not saved:', error);
      return;
    }
    for (const [id, entry] of this.entries) {
      let text: string;
      try {
        text = JSON.stringify(entry.row);
      } catch {
        console.error(`[MuxRegistry] Session ${id} cannot be saved: its row is not JSON`);
        continue;
      }
      if (text !== entry.text) this.put(id, entry, text);
    }
  }

  private put(id: string, entry: Entry, text: string): void {
    try {
      terminalReads().request({
        muxPut: { registration: { sessionId: id, generation: entry.generation }, row: entry.row },
      });
      entry.base = JSON.parse(text) as Record<string, unknown>;
      entry.text = text;
    } catch (error) {
      // 409: the registration moved under this view; the next read brings the row up to the owner's.
      if (refused(error, 409)) this.seen = undefined;
      else console.error(`[MuxRegistry] Session ${id} was not saved:`, error);
    }
  }

  /** The exit the owner's reads recorded for the pane named `muxName`. */
  exit(muxName: string): OwnerPaneExit | undefined {
    return this.sync().exits.find((exit) => exit.muxName === muxName);
  }

  /** Forget the exit recorded for a pane that is being replaced. */
  clearExit(muxName: string): void {
    terminalReads().request({ paneExitClear: { muxName } });
  }

  /** The publication of the saved file: its grant selector and the writer's status. */
  metadata(): OwnerMux['metadata'] {
    return this.sync().metadata;
  }
}

/**
 * Bring a row object up to the owner's row. Only the properties the owner changed since the last look are touched,
 * so a change made here in place and not yet saved is kept. A property the owner no longer has becomes undefined
 * and keeps its place, as it would in the console's own object.
 */
function merge(entry: Entry, theirs: Record<string, unknown>, text: string): void {
  const row = entry.row as unknown as Record<string, unknown>;
  for (const key of new Set([...Object.keys(entry.base), ...Object.keys(theirs)])) {
    const value = theirs[key];
    if (JSON.stringify(value) === JSON.stringify(entry.base[key])) continue;
    if (value !== undefined) row[key] = structuredClone(value);
    else if (row[key] !== undefined) row[key] = undefined;
  }
  entry.base = theirs;
  entry.text = text;
}
