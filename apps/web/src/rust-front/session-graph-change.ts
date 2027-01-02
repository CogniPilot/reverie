/** A single private handle retains the original assignment and all rollback state in Rust. */
import type { NativeRuntimeChange } from '../owner-auth/native-module.js';
import { units } from './document-transfer.js';

type Recipe = Parameters<NativeRuntimeChange['replaceRecipe']>[3];
type Account = Parameters<NativeRuntimeChange['refreshAccount']>[2];
type Send = (request: Record<string, unknown>) => Record<string, unknown>;
const optional = (text?: string) => text === undefined ? null : units(text);

function account(request: Account) {
  return {
    mode: units(request.mode), source: units(request.source), subscription: request.subscription,
    environment: request.environment.map(({ key, value }) => [units(key), units(value)]),
  };
}

const retained = new FinalizationRegistry<Send>((send) => {
  try { send({ kind: 'release' }); }
  catch { /* Session retirement also drops its changes. Never infer rollback from a lost reply. */ }
});

export class FrontRuntimeChange {
  constructor(private readonly send: Send) {
    retained.register(this, send, this);
  }
  private done(request: Record<string, unknown>): void {
    if (this.send(request).kind !== 'done') throw new Error('Invalid runtime change acknowledgement');
  }
  replaceRecipe(request: Recipe): void {
    const legacy = request.legacy;
    this.done({ kind: 'replaceRecipe', recipe: {
      ...account(request), acceptsPrompts: request.acceptsPrompts,
      previousLegacyField: optional(request.previousLegacyField),
      legacy: legacy && { field: units(legacy.field), threadKey: legacy.threadKey },
      customModel: request.customModel, model: optional(request.model),
      effort: optional(request.effort), effortField: optional(request.effortField),
    } });
  }
  refreshAccount(request: Account): void {
    this.done({ kind: 'refreshAccount', account: account(request) });
  }
  rollback(): boolean {
    const reply = this.send({ kind: 'rollback' });
    if (reply.kind !== 'changed' || typeof reply.value !== 'boolean') throw new Error('Invalid runtime rollback result');
    return reply.value;
  }
  release(): void {
    this.done({ kind: 'release' });
    retained.unregister(this);
  }
}
