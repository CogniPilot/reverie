/** The graph supplies session identity, terminal and placement for every observation. */
import type { ConversationChange, NativeRuntimeThread, NativeSessionConversation } from '../owner-auth/native-module.js';
import type { GraphSnapshot } from './session-graph.js';
import { textFromUnits, units } from './document-transfer.js';
import { scalar } from './wire-number.js';

type Row = Record<string, unknown>;
type Launch = Parameters<NativeSessionConversation['completeInteractiveLaunch']>[0];
type BoundLaunch = Pick<Launch, 'mux' | 'resumeSource'> & { aliases: Omit<Launch['aliases'], 'sessionId'> };
type SharedView = Omit<NativeSessionConversation, 'completeInteractiveLaunch' | 'launchCandidates' | 'observeProviderHook'>;
const optional = (value?: string) => value === undefined ? null : units(value);

function flag(value: unknown): boolean {
  if (typeof value !== 'boolean') throw new Error('Invalid conversation flag');
  return value;
}
function changed(reply: Row): ConversationChange {
  return { idChanged: flag(reply.idChanged), tailChanged: flag(reply.tailChanged), recordChanged: flag(reply.recordChanged) };
}
function thread(value: unknown): NativeRuntimeThread {
  if (!value || typeof value !== 'object' || !('kind' in value) || !('key' in value)) throw new Error('Invalid runtime thread');
  const key = textFromUnits(value.key);
  if (value.kind === 'id' && 'thread' in value) return { key, thread: textFromUnits(value.thread) };
  if (value.kind === 'legacyJson' && 'json' in value) return { key, legacyJson: textFromUnits(value.json) };
  throw new Error('Invalid runtime thread');
}

export class FrontSessionConversation implements SharedView {
  constructor(private readonly snapshot: () => GraphSnapshot, private readonly send: (request: Row) => Row) {}
  get id() { return this.snapshot().conversation; }
  get pending() { return this.snapshot().conversationPending; }
  get firstHand() { return this.snapshot().conversationFirstHand; }
  get chain() { return this.snapshot().conversationChain; }
  private request(kind: string, fields: Row = {}, expected = 'done'): Row {
    const reply = this.send({ kind, ...fields });
    if (reply.kind !== expected) throw new Error('Invalid conversation observation');
    return reply;
  }
  beginSelection() { this.request('beginSelection'); }
  cancelSelection() { this.request('cancelSelection'); }
  useLaunchAlias(id: string) { this.request('useLaunchAlias', { id: units(id) }); }
  completeInteractiveLaunch({ aliases, mux, resumeSource }: BoundLaunch) {
    this.request('completeInteractiveLaunch', { launch: {
      explicitResume: optional(aliases.explicitResume), ompResume: optional(aliases.ompResume),
      codexResume: optional(aliases.codexResume), configuredResume: optional(aliases.configuredResume),
      mux: mux && { restored: mux.restored, respawned: mux.respawned, actualResume: optional(mux.actualResume) },
      resumeSource,
    } });
  }
  launchCandidates(explicitResume?: string): string[] {
    const { value } = this.request('launchCandidates', { explicitResume: optional(explicitResume) }, 'candidates');
    if (!Array.isArray(value)) throw new Error('Invalid launch candidates');
    return value.map(textFromUnits);
  }
  observe(id: string, firstHand: boolean) {
    return changed(this.request('observe', { id: units(id), firstHand }, 'change'));
  }
  observeRecovery(id: string, previous?: string) {
    return changed(this.request('observeRecovery', { id: units(id), previous: optional(previous) }, 'change'));
  }
  observeProviderHook(event: string, now: number, monotonic: number, id?: string) {
    const reply = this.request('providerHook', { event, now: scalar(now), monotonic: scalar(monotonic), id: optional(id) }, 'hook');
    return { idChanged: flag(reply.idChanged), recordChanged: flag(reply.recordChanged), recordSummary: flag(reply.recordSummary) };
  }
  runtimeThreads(): NativeRuntimeThread[] {
    const { value } = this.request('runtimeThreads', {}, 'threads');
    if (!Array.isArray(value)) throw new Error('Invalid runtime threads');
    return value.map(thread);
  }
  restorePromptCache(json: string) { this.request('restorePromptCache', { json }); }
  reportPromptCache(json: string, now: number) {
    return flag(this.request('reportPromptCache', { json, now: scalar(now) }, 'reported').value);
  }
  promptCacheJson() {
    const { value } = this.request('promptCache', {}, 'promptCache');
    if (value !== null && typeof value !== 'string') throw new Error('Invalid prompt cache');
    return value;
  }
}
