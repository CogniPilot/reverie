/**
 * Persistent sessions across a container restart. OpenCode's native thread,
 * the pinned-only auto-restore set, duplicate refusal and pinned records
 * surviving the post-restore prune. Pure functions plus a real StateStore on a temp file.
 */
import { mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { afterEach, describe, expect, it } from 'vitest';
import type { SessionState } from '../src/types.js';
import {
  nativeOpenCodeThread,
  nativeCodexThread,
  planRebootRestore,
  rejectAlreadyLive,
} from '../src/reboot-restore.js';
import { StateStore } from '../src/state-store.js';
import { livePanes } from './mocks/reboot-panes.js';
import { RebootRestoreRegistry } from '../src/web/reboot-restore-registry.js';

const HOUR = 60 * 60 * 1000;
const NOW = 1_760_000_000_000;

function record(overrides: Partial<SessionState> & { id: string }): SessionState {
  return {
    pid: 4242,
    status: 'busy',
    workingDir: '/tmp',
    currentTaskId: null,
    createdAt: NOW - 4 * HOUR,
    lastActivityAt: NOW - 2 * HOUR,
    mode: 'claude',
    ...overrides,
  } as SessionState;
}

describe('OpenCode sessions are restored on their native thread', () => {
  it('plans an OpenCode record that names its thread, resuming that thread', () => {
    const persisted = {
      oc: record({
        id: 'oc',
        mode: 'opencode',
        openCodeConfig: { model: 'local/model', continueSession: 'ses_native123' },
      }),
    };
    const plan = planRebootRestore(['oc'], persisted, () => true);
    expect(plan.skipped).toEqual([]);
    expect(plan.restore[0]).toMatchObject({ sessionId: 'oc', mode: 'opencode', resumeConversationId: 'ses_native123' });
  });

  it('skips a forking OpenCode launch, which would start a new fork on every restore', () => {
    const persisted = {
      fork: record({ id: 'fork', mode: 'opencode', openCodeConfig: { continueSession: 'ses_parent', forkSession: true } }),
    };
    expect(planRebootRestore(['fork'], persisted, () => true).skipped).toEqual([
      { sessionId: 'fork', reason: 'unsupported-mode' },
    ]);
  });

  it('still skips an OpenCode record without a thread, and other unsupported CLIs', () => {
    const persisted = {
      bare: record({ id: 'bare', mode: 'opencode', openCodeConfig: { model: 'local/model' } }),
      cx: record({ id: 'cx', mode: 'gemini' }),
    };
    const plan = planRebootRestore(['bare', 'cx'], persisted, () => true);
    expect(plan.skipped.map((s) => s.reason)).toEqual(['unsupported-mode', 'unsupported-mode']);
    expect(nativeOpenCodeThread({ mode: 'claude', openCodeConfig: { continueSession: 'ses_x' } })).toBeUndefined();
  });
});

describe('only pinned, unintentionally ended sessions come back on their own', () => {
  it('excludes intentional ends even when pinned: a pinned kill (stopped) and a clean /exit', () => {
    const persisted = {
      killed: record({ id: 'killed', pinned: true, status: 'stopped' }),
      exited: record({ id: 'exited', pinned: true, paneExit: { status: 0, at: NOW - HOUR } }),
      crashed: record({ id: 'crashed', pinned: true }),
    };
    const plan = planRebootRestore(['killed', 'exited', 'crashed'], persisted, () => true);
    expect(plan.skipped.map((s) => [s.sessionId, s.reason])).toEqual([
      ['killed', 'intentionally-ended'],
      ['exited', 'agent-exited'],
    ]);
    expect(plan.restore.map((e) => e.sessionId)).toEqual(['crashed']);
  });

  it('leaves a pinned session whose agent had already crashed as a click offer', () => {
    const persisted = {
      crashed: record({ id: 'crashed', pinned: true, paneExit: { status: 1, at: NOW - HOUR } }),
      killedBySignal: record({ id: 'killedBySignal', pinned: true, paneExit: { at: NOW - HOUR } }),
      healthy: record({ id: 'healthy', pinned: true }),
    };
    const plan = planRebootRestore(['crashed', 'killedBySignal', 'healthy'], persisted, () => true);
    expect(plan.restore.map((e) => e.sessionId)).toEqual(['crashed', 'killedBySignal', 'healthy']); // offered
    const registry = new RebootRestoreRegistry();
    registry.set(plan.restore);
    expect(registry.list(() => true, true).map((e) => e.sessionId)).toEqual(['healthy']);
  });

  it('auto-restores pinned entries only; the rest stay an offer', () => {
    const persisted = { p: record({ id: 'p', pinned: true }), u: record({ id: 'u' }) };
    const plan = planRebootRestore(['p', 'u'], persisted, () => true);
    const registry = new RebootRestoreRegistry();
    registry.set(plan.restore);
    expect(registry.list(() => true, true).map((e) => e.sessionId)).toEqual(['p']);
  });

  it('refuses a duplicate: the id, the Claude conversation or the OpenCode thread is already live', () => {
    const persisted = {
      oc: record({ id: 'oc', pinned: true, mode: 'opencode', openCodeConfig: { continueSession: 'ses_live' } }),
      cl: record({ id: 'cl', pinned: true }),
    };
    const { restore } = planRebootRestore(['oc', 'cl'], persisted, () => true);
    const byThread = rejectAlreadyLive(restore, livePanes({ id: 'other', selected: 'ses_live' }));
    expect(byThread.skipped).toEqual([{ sessionId: 'oc', reason: 'already-live' }]);
    const byId = rejectAlreadyLive(restore, livePanes({ id: 'cl' }));
    expect(byId.skipped).toEqual([{ sessionId: 'cl', reason: 'already-live' }]);
  });
});

describe('pruning is deferred for persistent sessions', () => {
  let dir: string | undefined;
  afterEach(() => {
    if (dir) rmSync(dir, { recursive: true, force: true });
    dir = undefined;
  });

  it('keeps a pinned dead record (and so its id-keyed bindings) through the post-restore prune', () => {
    dir = mkdtempSync(join(tmpdir(), 'persistent-ids-'));
    const store = new StateStore(join(dir, 'state.json'));
    store.setSession('pinned', record({ id: 'pinned', pinned: true }));
    store.setSession('loose', record({ id: 'loose' }));
    const excluded = new Set<string>(); // nothing alive after the restart
    store.commitStaleSessionCleanup(store.planStaleSessionCleanup(excluded), excluded);
    expect(store.getSession('pinned')?.pinned).toBe(true);
    expect(store.getSession('loose')).toBeNull(); // the unpinned one is pruned
    // ...and what survives is still planned for the same-id rebuild.
    expect(planRebootRestore(['pinned'], store.getSessions(), () => true).restore[0].sessionId).toBe('pinned');
  });
});

describe('Codex durable recovery', () => {
  it('resumes its saved rollout while preserving launch settings and identity', () => {
    const saved = record({ id: 'expert', mode: 'codex',
      codexConfig: { resumeSessionId: 'rollout-old', model: 'gpt-5', reasoningEffort: 'high' },
      desiredRunning: true, subscriptionProfile: { id: 'plan', provider: 'openai', label: 'Plan' } } as never);
    const plan = planRebootRestore(['expert'], { expert: saved }, () => true);
    expect(plan.restore[0]).toMatchObject({ sessionId: 'expert', mode: 'codex', resumeConversationId: 'rollout-old', state: saved });
    expect(nativeCodexThread(saved)).toBe('rollout-old');
    expect(nativeCodexThread(saved)).toBe('rollout-old');
    expect(rejectAlreadyLive(plan.restore, livePanes({ id: 'other', selected: 'rollout-old' })).skipped[0].reason).toBe('already-live');
  });
  it('allows a never-started Codex pane without inventing a rollout and respects explicit stops', () => {
    const saved = record({ id: 'expert', mode: 'codex' });
    expect(nativeCodexThread(saved)).toBeUndefined();
    expect(planRebootRestore(['expert'], { expert: saved }, () => true).restore[0].resumeConversationId).toBe('');
    expect(planRebootRestore(['expert'], { expert: { ...saved, status: 'stopped' } }, () => true).restore).toEqual([]);
  });
});
