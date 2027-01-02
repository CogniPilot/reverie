/** Private wire adapter. The graph owns the environment and both kinds of capture. */
import type { NativeEnvEntry, NativeSessionEnvironment } from '../owner-auth/native-module.js';
import { documentHandle, textFromUnits, units } from './document-transfer.js';

type Launch = ReturnType<NativeSessionEnvironment['captureLaunch']>;
type Removals = ReturnType<NativeSessionEnvironment['captureRemovals']>;
type Row = Record<string, unknown>;
type Send = <T>(request: Row, validate: (reply: Row) => T) => T;

const retained = new FinalizationRegistry<{ send: Send; token: number }>(({ send, token }) => {
  try { send({ kind: 'release', token }, done); }
  catch { /* The original graph also retires all remaining captures on release. */ }
});

function expectKind(reply: Row, kind: string): void {
  if (reply.kind !== kind) throw new Error('Invalid session environment observation');
}
function done(reply: Row): void { expectKind(reply, 'done'); }
function keys(value: unknown): string[] {
  if (!Array.isArray(value)) throw new Error('Invalid session environment keys');
  return value.map(textFromUnits);
}
function entries(reply: Row): NativeEnvEntry[] | null {
  expectKind(reply, 'entries');
  if (reply.value === null) return null;
  if (!Array.isArray(reply.value)) throw new Error('Invalid session environment entries');
  return reply.value.map((entry: unknown) => {
    if (!entry || typeof entry !== 'object' || !('key' in entry) || !('value' in entry)) throw new Error('Invalid session environment entry');
    return { key: textFromUnits(entry.key), value: textFromUnits(entry.value) };
  });
}
function encode(values: NativeEnvEntry[]) {
  return values.map(({ key, value }) => ({ key: units(key), value: units(value) }));
}

export class FrontSessionEnvironment implements NativeSessionEnvironment {
  readonly #launches = new WeakMap<Launch, number>();
  readonly #removals = new WeakMap<Removals, number>();
  constructor(private readonly send: Send) {}

  private read<T>(query: Row, validate: (reply: Row) => T): T {
    return this.send({ kind: 'read', query }, validate);
  }
  entries() { return this.read({ kind: 'entries' }, entries); }
  get(key: string) {
    return this.read({ kind: 'get', key: units(key) }, (reply) => {
      expectKind(reply, 'value');
      return reply.value === null ? null : textFromUnits(reply.value);
    });
  }
  update(remove: string[], assign: NativeEnvEntry[]) {
    this.send({ kind: 'update', remove: remove.map(units), assign: encode(assign) }, done);
  }
  selectAccount(assign: NativeEnvEntry[]) {
    this.send({ kind: 'selectAccount', assign: encode(assign) }, done);
  }
  persisted(subscription: boolean) { return this.read({ kind: 'persisted', subscription }, entries); }
  mergeLaunch(assign: NativeEnvEntry[], subscription: boolean) {
    return this.send({ kind: 'mergeLaunch', assign: encode(assign), subscription }, (reply) => {
      expectKind(reply, 'keys');
      return keys(reply.value);
    });
  }
  captureLaunch(recipe: string): Launch {
    const token = this.send({ kind: 'captureLaunch', recipe: units(recipe) }, (reply) => {
      expectKind(reply, 'launch');
      return documentHandle(reply.token);
    });
    const check = Object.freeze({}) as Launch;
    this.#launches.set(check, token);
    retained.register(check, { send: this.send, token });
    return check;
  }
  launchCurrent(check: Launch, recipe: string): boolean {
    const token = this.#launches.get(check);
    if (token === undefined) return false;
    return this.read({ kind: 'launchCurrent', token, recipe: units(recipe) }, (reply) => {
      expectKind(reply, 'current');
      if (typeof reply.value !== 'boolean') throw new Error('Invalid session launch observation');
      return reply.value;
    });
  }
  pendingRemovals() {
    return this.read({ kind: 'pendingRemovals' }, (reply) => {
      expectKind(reply, 'keys');
      return reply.value === null ? null : keys(reply.value);
    });
  }
  captureRemovals(): Removals {
    const { token, captured } = this.send({ kind: 'captureRemovals' }, (reply) => {
      expectKind(reply, 'removals');
      return { token: documentHandle(reply.token), captured: reply.keys === null ? null : keys(reply.keys) };
    });
    const sent = Object.freeze({ get keys() { return captured?.slice() ?? null; } }) as Removals;
    this.#removals.set(sent, token);
    retained.register(sent, { send: this.send, token });
    return sent;
  }
  acknowledgeRemovals(sent: Removals) {
    const token = this.#removals.get(sent);
    if (token !== undefined) this.send({ kind: 'acknowledgeRemovals', token }, done);
  }
}
