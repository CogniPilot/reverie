/** Actual front ownership of the original non-Send graph and its retained selections. */
import { afterAll, beforeAll, expect, it } from 'vitest';
import { FrontSessionGraph } from '../../src/rust-front/session-graph.js';
import type { NativeSessionCreation } from '../../src/owner-auth/native-module.js';
import type { TerminalLane } from '../../src/rust-front/terminals.js';
import { WebServer } from '../../src/web/server.js';
import { createBehindFront } from '../helpers/front.js';

let server: WebServer | undefined;
beforeAll(async () => { server = await createBehindFront(() => new WebServer(0, false, true)); }, 60_000);
afterAll(async () => { await server?.stop(); });
function setup(id: string): NativeSessionCreation {
  return {
    identity: { id, remote: false, workerAttachOnly: false, historyLimit: Infinity, createdAt: -0, owner: 'original-owner' },
    runtime: { mode: 'claude', acceptsPrompts: true, resumeId: 'original-thread' },
    placement: { useMux: false, docker: false, remote: false, remoteViewer: false, resourceLaunch: false, discovered: false, dockerContinuation: false, restoredHold: false },
    tab: { name: '😀'.repeat(3000) + '\ud800', source: 'manual' }, conversation: { chain: [], pending: false },
  };
}

it('preserves original usage during a plan rollback and isolates a same-ID replacement', () => {
  const graph = new FrontSessionGraph(setup('usage')), usage = graph.usage;
  const change = graph.beginRuntimeChange();
  change.replaceRecipe({ mode: 'codex', acceptsPrompts: true, source: 'subscription:', environment: [] });
  usage.observeTranscript(3, 2);
  usage.observeResultCost(1.25);
  expect(usage.finishPrompt(0.5)).toBe(0.5);
  expect(change.rollback()).toBe(true);
  change.release();
  expect(usage.totals).toEqual({ inputTokens: 3, outputTokens: 2, totalCost: 1.75 });
  expect(usage.pendingDailyDelta()).toEqual({ inputTokens: 3, outputTokens: 2 });
  expect(usage.pendingDailyDelta()).toEqual({ inputTokens: 3, outputTokens: 2 });
  graph.release();
  const replacement = new FrontSessionGraph(setup('usage'));
  expect(() => usage.observeTranscript(4, 5)).toThrow();
  expect(replacement.usage.totalTokens).toBe(0);
  expect(replacement.usage.pendingDailyDelta()).toBeNull();
  replacement.release();
});

it('reports rejected readings without losing accepted costs or tokens', () => {
  const graph = new FrontSessionGraph(setup('readings')), usage = graph.usage;
  usage.observeTranscript(NaN, Infinity);
  expect(usage.totalTokens).toBe(0);
  expect(usage.observeStatus('1k tokens').updated).toBe(true);
  expect(usage.observeStatus('1M tokens')).toEqual({ updated: false, warning: 'suspicious million-token count: 1000000' });
  usage.observeResultCost(2);
  expect(usage.finishPrompt(Infinity)).toBe(0);
  expect(usage.totals).toEqual({ inputTokens: 600, outputTokens: 400, totalCost: 2 });
  usage.clearTokens();
  expect(usage.totals).toEqual({ inputTokens: 0, outputTokens: 0, totalCost: 2 });
  graph.release();
});

it('accepts a provider conversation only on the original session and clears its stale cache', () => {
  const graph = new FrontSessionGraph(setup('conversation')), view = graph.conversation;
  view.beginSelection();
  view.useLaunchAlias('ignored');
  expect(view.pending).toBe(true);
  view.restorePromptCache('{"warm":true}');
  expect(() => view.observeProviderHook('chat_wake', 5, 1, 'other')).toThrow('Invalid conversation hook event');
  expect(view.promptCacheJson()).toBe('{"warm":true}');
  expect(view.observeProviderHook('prompt_submitted', 10, 2, 'observed\ud800')).toEqual({
    idChanged: true, recordChanged: true, recordSummary: true,
  });
  expect(view.id).toBe('observed\ud800');
  expect(view.firstHand).toBe(true);
  expect(view.promptCacheJson()).toBeNull();
  expect(view.launchCandidates('observed\ud800')).toEqual(['observed\ud800', 'conversation']);
  graph.release();
  const replacement = new FrontSessionGraph(setup('conversation'));
  expect(() => view.observeRecovery('late')).toThrow();
  expect(replacement.conversation.id).toBe('original-thread');
  replacement.release();
});

it('restores the original cached report and legacy thread values on runtime rollback', () => {
  const config = setup('restore');
  config.conversation.threads = [{ key: 'old\udfff', legacyJson: '123' }];
  const graph = new FrontSessionGraph(config), view = graph.conversation;
  view.completeInteractiveLaunch({
    aliases: {}, mux: { restored: true, respawned: true, actualResume: 'actual' }, resumeSource: 'legacy-chain',
  });
  expect(view.id).toBe('actual');
  view.restorePromptCache('{"warm":true,"compactedAt":123}');
  const change = graph.beginRuntimeChange();
  change.replaceRecipe({ mode: 'codex', acceptsPrompts: true, source: 'subscription:', environment: [] });
  view.beginSelection();
  expect(view.promptCacheJson()).toBeNull();
  expect(change.rollback()).toBe(true);
  expect(view.id).toBe('actual');
  expect(view.promptCacheJson()).toBe('{"warm":true,"compactedAt":123}');
  expect(view.runtimeThreads()).toEqual(config.conversation.threads);
  change.release();
  graph.release();
});

it('retains a single original conversation and account across runtime replacement and rollback', () => {
  const original = new FrontSessionGraph(setup('runtime'));
  const before = original.snapshot();
  const change = original.beginRuntimeChange();
  change.replaceRecipe({
    mode: 'codex', acceptsPrompts: true, source: 'subscription:next',
    subscription: JSON.stringify({ id: 'next', provider: 'openai' }),
    legacy: { field: 'codexConfig', threadKey: 'resume-session-id' },
    environment: [{ key: 'CODEX_HOME', value: 'new\udfff' }],
  });
  expect(original.snapshot().mode).toBe('codex');
  expect(original.environment.get('CODEX_HOME')).toBe('new\udfff');
  expect(change.rollback()).toBe(true);
  expect(change.rollback()).toBe(false);
  expect(original.snapshot()).toEqual(before);
  expect(original.environment.get('CODEX_HOME')).toBeNull();
  change.release();
  original.release();
});

it('rolls back only the account environment when recovery reports a later conversation', () => {
  const original = new FrontSessionGraph(setup('refresh-recovery'));
  const change = original.beginRuntimeChange();
  change.refreshAccount({ mode: 'claude', source: 'subscription:', environment: [{ key: 'CODEX_HOME', value: 'fresh' }] });
  const pending = original.captureSelection();
  original.conversation.observeRecovery('later', 'original-thread');
  original.conversation.restorePromptCache('{"warm":true,"compactedAt":123}');
  expect(change.rollback()).toBe(true);
  expect(original.environment.get('CODEX_HOME')).toBeNull();
  expect(original.conversation.id).toBe('later');
  expect(original.conversation.promptCacheJson()).toBe('{"warm":true,"compactedAt":123}');
  expect(pending.current()).toBe(false);
  pending.release();
  change.release();
  original.release();
});

it('refuses a stale change after reassignment and keeps later refreshes intact', () => {
  const original = new FrontSessionGraph(setup('account-change'));
  const account = { mode: 'claude' as const, source: 'subscription:', environment: [{ key: 'CODEX_HOME', value: 'new' }] };
  const stale = original.beginRuntimeChange();
  original.assignOwner('other');
  original.assignOwner('original-owner');
  expect(() => stale.refreshAccount(account)).toThrow('The original runtime selection changed');
  const first = original.beginRuntimeChange();
  first.refreshAccount(account);
  const second = original.beginRuntimeChange();
  second.refreshAccount({ ...account, environment: [{ key: 'CODEX_HOME', value: 'latest' }] });
  expect(first.rollback()).toBe(false);
  expect(original.environment.get('CODEX_HOME')).toBe('latest');
  expect(second.rollback()).toBe(true);
  expect(original.environment.get('CODEX_HOME')).toBe('new');
  original.release();
  const replacement = new FrontSessionGraph(setup('account-change'));
  expect(() => first.rollback()).toThrow();
  expect(replacement.environment.get('CODEX_HOME')).toBeNull();
  replacement.release();
});

it('keeps the same original graph across synchronous and asynchronous lane reads', async () => {
  const config = setup('first'), original = new FrontSessionGraph(config), other = new FrontSessionGraph(setup('second'));
  const fence = original.captureSelection();
  expect(fence.current()).toBe(true);
  original.selectRuntime('shell', false);
  original.assignOwner('next-owner');
  expect(fence.current()).toBe(false);
  const lane = (server as unknown as { terminals: TerminalLane }).terminals;
  const current = await original.snapshotAsync((request) => lane.sessionGraphDocument(request));
  expect(current).toMatchObject({ id: 'first', mode: 'shell', owner: 'next-owner', name: config.tab.name, conversation: 'original-thread' });
  expect(Object.is(current.createdAt, -0)).toBe(true);
  expect(current.historyLimit).toBe(Infinity);
  expect(other.snapshot()).toMatchObject({ id: 'second', mode: 'claude', owner: 'original-owner' });
  fence.release(); original.release(); other.release();
});

it('retiring one view cannot make its selection name a replacement graph', () => {
  const original = new FrontSessionGraph(setup('same-public-id'));
  const old = original.captureSelection();
  original.release();
  const replacement = new FrontSessionGraph(setup('same-public-id'));
  const current = replacement.captureSelection();
  old.release();
  expect(current.current()).toBe(true);
  expect(replacement.snapshot().id).toBe('same-public-id');
  current.release(); replacement.release();
});

it('constructs the graph with the merged launch environment and rejects malformed saved content', () => {
  const config = setup('launch'), key = 'CUSTOM_CONTENT';
  const options = { configContent: '{"keep":true,"overlap":"old"}', model: 'preferred' };
  config.launch = {
    contentKey: key, configContentEnv: false,
    providers: [{ field: 'openCodeConfig', json: JSON.stringify(options) }],
    overrides: [{ key, value: '{"overlap":"selected"}' }, { key: 'text', value: '\ud800' }],
  };
  const original = new FrontSessionGraph(config);
  expect(JSON.parse(original.environment.get(key)!)).toEqual({ keep: true, overlap: 'selected', model: 'preferred' });
  expect(original.environment.get('text')).toBe('\ud800');
  config.launch.overrides = [{ key, value: 'null' }];
  expect(() => new FrontSessionGraph(config)).toThrow();
  expect(original.environment.get('text')).toBe('\ud800');
  original.release();
});

it('tracks environment changes across account selections and refuses outdated launch recipes', () => {
  const original = new FrontSessionGraph(setup('account'));
  const env = original.environment;
  expect(env.entries()).toBeNull();
  env.selectAccount([]);
  expect(env.entries()).toEqual([]);
  const home = { key: 'XDG_DATA_HOME', value: 'folder\udfff' };
  env.selectAccount([home]);
  expect(env.persisted(false)).toBeNull();
  expect(env.persisted(true)).toEqual([home]);
  expect(env.mergeLaunch([home, { key: 'transient', value: 'yes' }], true)).toEqual(['transient']);
  expect(env.get(home.key)).toBe(home.value);
  const launch = env.captureLaunch('same');
  expect(env.launchCurrent(launch, 'same')).toBe(true);
  expect(env.launchCurrent(launch, 'changed')).toBe(false);
  expect(env.launchCurrent(launch, 'same')).toBe(false);
  original.release();
});

it('keeps removal acknowledgements tied to the original claim even after a same-name replacement', () => {
  const original = new FrontSessionGraph(setup('same')), env = original.environment;
  const key = '\ud800';
  env.update([key], []);
  const sent = env.captureRemovals();
  sent.keys?.pop();
  expect(sent.keys).toEqual([key]);
  env.update([], [{ key, value: '' }]);
  expect(env.get(key)).toBe('');
  env.update([key], []);
  env.acknowledgeRemovals(sent);
  expect(env.pendingRemovals()).toEqual([key]);
  const fresh = env.captureRemovals(), launch = env.captureLaunch('recipe');
  env.acknowledgeRemovals(fresh);
  expect(env.pendingRemovals()).toBeNull();
  original.release();
  const replacement = new FrontSessionGraph(setup('same'));
  replacement.environment.update([key], []);
  replacement.environment.acknowledgeRemovals(fresh);
  expect(replacement.environment.pendingRemovals()).toEqual([key]);
  expect(replacement.environment.launchCurrent(launch, 'recipe')).toBe(false);
  expect(() => env.entries()).toThrow();
  replacement.release();
});

it('keeps retained tab views on their original graph across replacement and preserves naming eligibility', () => {
  const config = setup('tab-original');
  config.tab = { name: 'w12-case' };
  const original = new FrontSessionGraph(config), tab = original.tab;
  const selection = original.captureSelection();
  expect(tab.renameIfChanged('w12-case')).toBe(false);
  expect(tab.nameSource).toBe('placeholder');
  expect(tab.autoNameTitle('work', 80)).toBe(true);
  expect(tab.nameSource).toBe('auto');
  tab.rename('manual\ud800');
  expect(original.snapshot().name).toBe('manual\ud800');
  expect(tab.autoNameTitle('must not rename', 80)).toBe(false);
  expect(tab.setColor('blue')).toBe(true);
  expect(tab.setColor('BLUE')).toBe(false);
  expect(tab.color).toBe('blue');
  tab.setPin(true, -0);
  expect(Object.is(tab.pinnedAt, -0)).toBe(true);
  tab.imageWatcher = true; tab.flickerFilter = true;
  expect(tab.imageWatcher && tab.flickerFilter).toBe(true);
  expect(selection.current()).toBe(true);
  original.release();
  const replacement = new FrontSessionGraph(config);
  expect(() => tab.rename('stale')).toThrow();
  expect(replacement.tab.name).toBe('w12-case');
  expect(replacement.tab.color).toBe('default');
  replacement.release();
});
