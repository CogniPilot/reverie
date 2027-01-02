/** Original graph handles for the front migration. Observations are always read from their owner. */
import type { NativeSessionCreation } from '../owner-auth/native-module.js';
import { documentCall, documentCallAsync, documentHandle, textFromUnits, units, type AsyncDocumentWire } from './document-transfer.js';
import { graphCreation } from './session-graph-creation.js';
import { FrontSessionEnvironment } from './session-graph-environment.js';
import { FrontRuntimeChange } from './session-graph-change.js';
import { FrontSessionConversation } from './session-graph-conversation.js';
import { FrontSessionTab } from './session-graph-tab.js';
import { FrontSessionUsage } from './session-graph-usage.js';
import { numberFromWire } from './wire-number.js';

let nextHandle = 0;
function object(value: unknown): Record<string, unknown> {
  if (value === null || typeof value !== 'object' || Array.isArray(value)) throw new Error('Invalid session graph reply');
  return value as Record<string, unknown>;
}
function flag(value: unknown): boolean {
  if (typeof value !== 'boolean') throw new Error('Invalid session graph flag');
  return value;
}
const optionalText = (value: unknown): string | null => value === null ? null : textFromUnits(value);
function call(handle: number, kind: string, fields: Record<string, unknown> = {}): Record<string, unknown> {
  return documentCall('sessionGraph', { kind, handle, ...fields }, object);
}
function release(handle: number, selection?: number): void {
  try { call(handle, selection === undefined ? 'release' : 'releaseSelection', selection === undefined ? {} : { selection }); }
  catch { /* No reconstruction or reassignment after an uncertain release. */ }
}
const retained = new FinalizationRegistry<{ handle: number; selection?: number }>((held) => release(held.handle, held.selection));

export interface GraphSnapshot {
  id: string; owner: string | null; mode: string; acceptsPrompts: boolean; resumeId: string | null; version: string | null;
  priority: { enabled: boolean; niceValue: number }; createdAt: number; historyLimit: number; parentSessionId: string | null;
  name: string; nameSource: string; conversation: string | null; conversationPending: boolean; conversationFirstHand: boolean; conversationChain: string[];
}
function snapshot(value: unknown): GraphSnapshot {
  const row = object(value), priority = object(row.priority);
  if (typeof row.nameSource !== 'string' || !Array.isArray(row.conversationChain)) throw new Error('Invalid session graph snapshot');
  return {
    id: textFromUnits(row.id), owner: optionalText(row.owner), mode: textFromUnits(row.mode), acceptsPrompts: flag(row.acceptsPrompts),
    resumeId: optionalText(row.resumeId), version: optionalText(row.version),
    priority: { enabled: flag(priority.enabled), niceValue: numberFromWire(priority.niceValue) },
    createdAt: numberFromWire(row.createdAt), historyLimit: numberFromWire(row.historyLimit), parentSessionId: optionalText(row.parentSessionId),
    name: textFromUnits(row.name), nameSource: row.nameSource, conversation: optionalText(row.conversation),
    conversationPending: flag(row.conversationPending), conversationFirstHand: flag(row.conversationFirstHand), conversationChain: row.conversationChain.map(textFromUnits),
  };
}
function observed(value: unknown): GraphSnapshot {
  const reply = object(value);
  if (reply.kind !== 'snapshot') throw new Error('Invalid session graph snapshot');
  return snapshot(reply.value);
}

export class FrontSessionGraph {
  private readonly handle: number;
  readonly tab: FrontSessionTab;
  readonly usage: FrontSessionUsage;
  readonly environment: FrontSessionEnvironment;
  readonly conversation: FrontSessionConversation;
  constructor(config: NativeSessionCreation) {
    if (nextHandle === Number.MAX_SAFE_INTEGER) throw new Error('Session graph handles exhausted');
    this.handle = ++nextHandle;
    try {
      documentCall('sessionGraph', { kind: 'create', handle: this.handle, config: graphCreation(config) }, (value) => {
        if (object(value).kind !== 'created') throw new Error('Invalid session graph creation');
      });
    } catch (error) { release(this.handle); throw error; }
    retained.register(this, { handle: this.handle });
    // Retained views keep the original graph alive.
    this.tab = new FrontSessionTab((request) => call(this.handle, 'tab', { request }));
    this.usage = new FrontSessionUsage((request) => {
      const reply = call(this.handle, 'usage', { request });
      if (reply.kind !== 'usage') throw new Error('Invalid session usage reply');
      return object(reply.value);
    });
    this.conversation = new FrontSessionConversation(() => this.snapshot(), (request) => {
      const reply = call(this.handle, 'conversation', { request });
      if (reply.kind !== 'conversation') throw new Error('Invalid session conversation reply');
      return object(reply.value);
    });
    this.environment = new FrontSessionEnvironment((request, validate) =>
      documentCall('sessionGraph', { kind: 'environment', handle: this.handle, request }, (value) => {
        const reply = object(value);
        if (reply.kind !== 'environment') throw new Error('Invalid session environment reply');
        return validate(object(reply.value));
      }));
  }
  private done(kind: string, fields: Record<string, unknown> = {}): void {
    if (call(this.handle, kind, fields).kind !== 'done') throw new Error('Invalid session graph acknowledgement');
  }
  snapshot(): GraphSnapshot {
    return documentCall('sessionGraph', { kind: 'read', handle: this.handle }, observed);
  }
  snapshotAsync(send: AsyncDocumentWire): Promise<GraphSnapshot> {
    return documentCallAsync('sessionGraph', { kind: 'read', handle: this.handle }, send, observed);
  }
  assignOwner(owner?: string): void { this.done('assignOwner', { owner: owner === undefined ? null : units(owner) }); }
  selectRuntime(mode: string, acceptsPrompts: boolean): void { this.done('selectRuntime', { mode: units(mode), acceptsPrompts }); }
  beginRuntimeChange(): FrontRuntimeChange {
    const id = documentCall('sessionGraph', { kind: 'beginChange', handle: this.handle }, (value) => {
      const reply = object(value);
      if (reply.kind !== 'change') throw new Error('Invalid runtime change');
      return documentHandle(reply.id);
    });
    return new FrontRuntimeChange((request) => call(this.handle, 'change', { id, request }));
  }
  captureSelection(): GraphSelection {
    const id = documentCall('sessionGraph', { kind: 'captureSelection', handle: this.handle }, (value) => {
      const reply = object(value);
      if (reply.kind !== 'selection') throw new Error('Invalid runtime selection');
      return documentHandle(reply.id);
    });
    return new GraphSelection(this, id, this.handle);
  }
  selectionCurrent(selection: number): boolean {
    const reply = call(this.handle, 'selectionCurrent', { selection });
    if (reply.kind !== 'current') throw new Error('Invalid runtime selection observation');
    return flag(reply.value);
  }
  release(): void { this.done('release'); }
}

class GraphSelection {
  constructor(private readonly graph: FrontSessionGraph, private readonly id: number, private readonly handle: number) {
    retained.register(this, { handle, selection: id });
  }
  current(): boolean { return this.graph.selectionCurrent(this.id); }
  release(): void { release(this.handle, this.id); }
}
