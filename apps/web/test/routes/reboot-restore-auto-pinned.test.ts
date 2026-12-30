/**
 * Boot-time auto-restore of pinned sessions (autoRestorePinnedSessions): same ids, the
 * OpenCode native thread carried through its own config, unpinned entries left on offer,
 * duplicates refused, and no interleaving with a click already restoring.
 * `Session` is mocked to record its construction, as in the rebuild-failure test.
 */
import { describe, it, expect, afterEach, vi } from 'vitest';
import {mkdirSync,writeFileSync,rmSync} from 'node:fs';
import {dirname} from 'node:path';
import {registryFilePath,reloadCliRegistry} from '../../src/config/cli-registry/registry.js';

const built: Array<Record<string, unknown>> = [];

vi.mock('../../src/session.js', () => ({
  Session: class {
    id: string;
    mode: string;
    name?: string;
    workingDir: string;
    owner?: string;
    claudeSessionId: string | null = null;
    constructor(config: Record<string, unknown> & { id: string; workingDir: string }) {
      built.push(config);
      this.id = config.id;
      this.mode = (config.mode as string) ?? 'claude';
      this.name = config.name as string | undefined;
      this.workingDir = config.workingDir;
      this.owner = config.owner as string | undefined;
    }
    async startInteractive() {}
    toState() {
      return { id: this.id, mode: this.mode, name: this.name, workingDir: this.workingDir, owner: this.owner };
    }
  },
}));

const { autoRestorePinnedSessions, autoRestorePinnedIfEnabled } = await import('../../src/web/routes/reboot-restore-routes.js');
const { rebootRestoreRegistry } = await import('../../src/web/reboot-restore-registry.js');
const { planRebootRestore } = await import('../../src/reboot-restore.js');
const { createMockRebootRestoreContext } = await import('../mocks/index.js');
type SessionState = import('../../src/types.js').SessionState;

const WORKSPACE = process.cwd();

function record(overrides: Partial<SessionState> & { id: string }): SessionState {
  return {
    pid: 4242,
    status: 'busy',
    workingDir: WORKSPACE,
    currentTaskId: null,
    createdAt: 1_760_000_000_000,
    lastActivityAt: 1_760_000_000_000,
    mode: 'claude',
    ...overrides,
  } as SessionState;
}

/** Plan the way the boot pass does, then put the plan on offer. */
function offer(records: SessionState[]): void {
  const persisted = Object.fromEntries(records.map((r) => [r.id, r]));
  rebootRestoreRegistry.set(planRebootRestore(Object.keys(persisted), persisted, () => true).restore);
}

afterEach(() => {
  rmSync(registryFilePath(),{force:true});reloadCliRegistry();
  rebootRestoreRegistry.reset();
  built.length = 0;
});

describe('autoRestorePinnedSessions', () => {
  it.each([
    ['chain tail', { claudeSessionChain: ['earlier', 'active'], resumeSessionId: 'earlier' }, 'active'],
    ['resume target', { resumeSessionId: 'active' }, 'active'],
    ['original id', {}, 'live-pane'],
  ] satisfies [string, Partial<SessionState>, string][])('protects a saved Claude %s while the live provider is still reporting its thread', async (_, fields, target) => {
    const ctx = createMockRebootRestoreContext({ sessionId: 'live-pane' });
    ctx._session.claudeSessionId = null;
    ctx.store.getSession.mockImplementation((id: string) => id === 'live-pane'
      ? record({ id, ...fields }) : undefined);
    offer([record({ id: 'saved', pinned: true, resumeSessionId: target })]);
    const result = await autoRestorePinnedSessions(ctx as never, () => true);
    expect(result).toEqual({ restored: [], skipped: [{ sessionId: 'saved', reason: 'already-live' }] });
    expect(built).toEqual([]);
    expect(ctx.addSession).not.toHaveBeenCalled();
    expect(ctx.sessions.get('live-pane')).toBe(ctx._session);
    expect(rebootRestoreRegistry.list(() => true)).toEqual([]);
  });

  it('does not treat earlier conversations or inactive provider configuration as the active thread', async () => {
    const ctx = createMockRebootRestoreContext();
    ctx.store.getSession.mockImplementation((id: string) => id === ctx._session.id
      ? record({ id, claudeSessionChain: ['earlier', 'current'], codexConfig: { resumeSessionId: 'earlier' } }) : undefined);
    offer([record({ id: 'saved', pinned: true, resumeSessionId: 'earlier' })]);
    expect(await autoRestorePinnedSessions(ctx as never, () => true)).toEqual({ restored: ['saved'], skipped: [] });
  });

  it('leaves the original offer intact when an employee takes a pinned session during startup', async () => {
    const ctx = createMockRebootRestoreContext();
    let personal = true;
    ctx.getWorkspaceHooksEnabled.mockImplementationOnce(async () => {
      personal = false;
      return true;
    });
    offer([record({id: 'adopted', pinned: true})]);
    const result = await autoRestorePinnedSessions(ctx as never, () => personal);
    expect(result.restored).toEqual([]);
    expect(built).toEqual([]);
    expect(ctx.addSession).not.toHaveBeenCalled();
    expect(rebootRestoreRegistry.list(() => true).map(e => e.sessionId)).toEqual(['adopted']);
  });
  it('revalidates changed restore policy before constructing a provider or losing its retained offer', async () => {
    const ctx = createMockRebootRestoreContext();
    offer([record({id:'policy-changed',mode:'codex',pinned:true,codexConfig:{resumeSessionId:'native-thread'}})]);
    const path=registryFilePath();mkdirSync(dirname(path),{recursive:true});
    writeFileSync(path,JSON.stringify({schemaVersion:1,clis:{codex:{capabilities:{rebootRestore:'native-required'}}}}),{mode:0o600});
    reloadCliRegistry();
    const result=await autoRestorePinnedSessions(ctx as never, () => true);
    expect(result.restored).toEqual([]);expect(result.skipped).toEqual([{sessionId:'policy-changed',reason:'rebuild-failed'}]);
    expect(built).toEqual([]);expect(ctx.addSession).not.toHaveBeenCalled();
    expect(rebootRestoreRegistry.list(()=>true).map(entry=>entry.sessionId)).toEqual(['policy-changed']);
  });
  it.each(['replace', 'reset'] as const)('keeps an old boot pass out of a new offer after %s', async change => {
    const ctx = createMockRebootRestoreContext();
    const second = record({ id: 'later', pinned: true, owner: 'bob' });
    offer([record({ id: 'first', pinned: true, owner: 'alice' }), second]);
    let settings = 0;
    ctx.getWorkspaceHooksEnabled = (async () => {
      if (++settings === 1) {
        if (change === 'reset') rebootRestoreRegistry.reset();
        // Even an identical re-offer needs a new decision to start it.
        offer([second]);
      }
      return false;
    }) as never;
    const result = await autoRestorePinnedSessions(ctx as never, () => true);
    expect(result.restored).toEqual([]);
    expect(ctx.addSession).not.toHaveBeenCalled();
    expect(built).toEqual([]);
    expect(settings).toBe(1);
    expect(rebootRestoreRegistry.list(() => true).map(entry => entry.sessionId)).toEqual(['later']);
    expect((await autoRestorePinnedSessions(ctx as never, () => true)).restored).toEqual(['later']);
  });

  it('rebuilds pinned sessions under their saved ids and leaves unpinned ones on offer', async () => {
    const ctx = createMockRebootRestoreContext();
    offer([
      record({ id: 'agent-a', pinned: true, claudeSessionChain: ['conv-a'] }),
      record({
        id: 'agent-b',
        pinned: true,
        mode: 'opencode',
        openCodeConfig: { model: 'local/model', continueSession: 'ses_native' },
      }),
      record({ id: 'worker-c' }),
    ]);
    const result = await autoRestorePinnedSessions(ctx as never, () => true);
    expect(result.restored.sort()).toEqual(['agent-a', 'agent-b']);
    expect(built.map((c) => c.id).sort()).toEqual(['agent-a', 'agent-b']);
    const claude = built.find((c) => c.id === 'agent-a')!;
    expect(claude.resumeSessionId).toBe('conv-a');
    const opencode = built.find((c) => c.id === 'agent-b')!;
    expect(opencode.resumeSessionId).toBeUndefined();
    expect(opencode.openCodeConfig).toEqual({ model: 'local/model', continueSession: 'ses_native' });
    expect(rebootRestoreRegistry.list(() => true).map((e) => e.sessionId)).toEqual(['worker-c']);
  });

  it.each(['live', 'saved'])('rejects a pinned restore if a native thread opens during listener setup (%s)', async (source) => {
    const ctx = createMockRebootRestoreContext();
    const thread = { continueSession: 'ses_reopened' };
    offer([record({ id: 'saved', pinned: true, mode: 'opencode', openCodeConfig: thread })]);
    ctx.setupSessionListeners.mockImplementationOnce(async () => {
      if (source === 'live') {
        Object.assign(ctx._session, { mode: 'opencode', nativeResumeThread: thread.continueSession });
      } else {
        ctx.store.getSession.mockImplementation((id: string) =>
          id === ctx._session.id ? record({ id, mode: 'opencode', openCodeConfig: thread }) : undefined
        );
      }
    });
    const result = await autoRestorePinnedSessions(ctx as never, () => true);
    expect(result).toEqual({ restored: [], skipped: [{ sessionId: 'saved', reason: 'already-live' }] });
    expect(ctx.sessions.get(ctx._session.id)).toBe(ctx._session);
    expect(ctx.sessions.has('saved')).toBe(false);
    expect(ctx.discardPartiallyBuiltSession).toHaveBeenCalledWith('saved');
    expect(ctx.persistSessionState).not.toHaveBeenCalled();
    expect(ctx.persistSessionStateNow).not.toHaveBeenCalled();
    expect(rebootRestoreRegistry.list(() => true)).toEqual([]);
  });

  it('never duplicates: a live id or a live OpenCode thread is skipped, not rebuilt', async () => {
    const ctx = createMockRebootRestoreContext();
    ctx.sessions.set('agent-a', { id: 'agent-a', claudeSessionId: null } as never);
    ctx.sessions.set('other', { id: 'other', claudeSessionId: null } as never);
    ctx.store.getSession.mockImplementation((id: string) =>
      id === 'other' ? record({ id: 'other', mode: 'opencode', openCodeConfig: { continueSession: 'ses_native' } }) : undefined
    );
    offer([
      record({ id: 'agent-a', pinned: true }),
      record({ id: 'agent-b', pinned: true, mode: 'opencode', openCodeConfig: { continueSession: 'ses_native' } }),
    ]);
    const result = await autoRestorePinnedSessions(ctx as never, () => true);
    expect(result.restored).toEqual([]);
    expect(result.skipped.map((s) => [s.sessionId, s.reason]).sort()).toEqual([
      ['agent-a', 'already-live'],
      ['agent-b', 'already-live'],
    ]);
    expect(built).toEqual([]);
  });

  it('does not interleave with a restore click already running for that owner', async () => {
    const ctx = createMockRebootRestoreContext();
    offer([record({ id: 'agent-a', pinned: true })]);
    const flight = rebootRestoreRegistry.begin(); // the click holds the flight
    expect(flight).toBeDefined();
    const result = await autoRestorePinnedSessions(ctx as never, () => true);
    flight!.finish();
    expect(result.restored).toEqual([]);
    expect(built).toEqual([]);
    expect(rebootRestoreRegistry.list(() => true).map((e) => e.sessionId)).toEqual(['agent-a']); // still on offer
  });

  it('is off unless the owner set rebootRestoreAutoPinned to exactly true', async () => {
    for (const settings of [{}, { rebootRestoreAutoPinned: false }, { rebootRestoreAutoPinned: 'true' }]) {
      offer([record({ id: 'agent-a', pinned: true })]);
      expect(await autoRestorePinnedIfEnabled(settings, createMockRebootRestoreContext() as never, () => true)).toBeNull();
      expect(built).toEqual([]);
      expect(rebootRestoreRegistry.list(() => true).map((e) => e.sessionId)).toEqual(['agent-a']);
      rebootRestoreRegistry.reset();
    }
    offer([record({ id: 'agent-a', pinned: true })]);
    const on = await autoRestorePinnedIfEnabled({ rebootRestoreAutoPinned: true }, createMockRebootRestoreContext() as never, () => true);
    expect(on?.restored).toEqual(['agent-a']);
  });

  it("keeps restoring other owners when one owner's pass throws, returning its entries to the offer", async () => {
    const ctx = createMockRebootRestoreContext();
    let calls = 0;
    ctx.getWorkspaceHooksEnabled = (async () => {
      calls += 1;
      if (calls === 1) throw new Error('settings unreadable');
      return false;
    }) as never;
    offer([record({ id: 'first', pinned: true, owner: 'alice' }), record({ id: 'second', pinned: true, owner: 'bob' })]);
    const result = await autoRestorePinnedSessions(ctx as never, () => true);
    expect(result.restored).toHaveLength(1);
    expect(result.skipped).toHaveLength(1);
    expect(result.skipped[0].reason).toBe('rebuild-failed');
    expect(rebootRestoreRegistry.list(() => true).map((e) => e.sessionId)).toEqual([result.skipped[0].sessionId]);
  });
});

describe('a session switched off OpenCode (POST /api/sessions/:id/mode)', () => {
  it('keeps its OpenCode config through a restore, so switching back resumes the same thread', async () => {
    const ctx = createMockRebootRestoreContext();
    offer([record({ id: 'switched', pinned: true, mode: 'claude', openCodeConfig: { continueSession: 'ses_kept' } })]);
    const result = await autoRestorePinnedSessions(ctx as never, () => true);
    expect(result.restored).toEqual(['switched']);
    const built0 = built.find((c) => c.id === 'switched')!;
    expect(built0.mode).toBe('claude');
    expect(built0.openCodeConfig).toEqual({ continueSession: 'ses_kept' });
  });
});
