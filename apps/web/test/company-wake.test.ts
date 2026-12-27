import { describe, it, expect, vi } from 'vitest';
import { CompanyWake, companyWakeOrder } from '../src/company-wake.js';
import { CompanyStateSchema, EmployeeSchema, CompanySettingsSchema } from '../src/company-types.js';
import { Session } from '../src/session.js';
import type { PaneLiveness } from '../src/signal-target.js';
import type { SessionState } from '../src/types.js';
import { LiveSessionMap } from '../src/rust-front/live-session-map.js';
import { registeredMuxFixture } from './helpers/registered-mux-fixture.js';

function fixture() {
  const employee = (id: string, reportsTo?: string, position = 'Expert') =>
    EmployeeSchema.parse({
      id,
      sessionId: 'session-' + id,
      name: id,
      icon: '🌱',
      position,
      expertise: ['systems'],
      reportsTo,
      createdAt: id.length,
      desiredRunning: true,
    });
  const first = employee('root', 'owner', 'COO');
  const second = employee('report', first.id, 'CTO');
  const state = CompanyStateSchema.parse({
    version: 1,
    employees: [first, second],
    settings: [],
    cycles: [],
    memories: [],
  });
  const [root, report] = state.employees;
  const saved = new Map(
    state.employees.map((e) => [
      e.sessionId,
      {
        id: e.sessionId,
        name: e.name,
        pid: 42,
        status: 'idle',
        workingDir: '/workspace',
        mode: 'claude',
        claudeSessionId: 'thread-' + e.id,
      } as SessionState,
    ])
  );
  const live = new Set<string>();
  const closing = new Set<string>();
  const kickoff = vi.fn(async () => {});
  const wake = vi.fn(async (entry, allowed) => {
    if (!allowed()) return 'refused' as const;
    live.add(entry.sessionId);
    return 'restored' as const;
  });
  const claim = vi.fn(async (id: string, sessionId: string, now: number) => {
    const e = state.employees.find((e) => e.id === id && e.sessionId === sessionId);
    if (!e || e.desiredRunning === false) return false;
    const recent = e.wakeAttempts.filter((at) => at > now - 900000);
    if (recent.length >= 3) return false;
    e.wakeAttempts = [...recent, now];
    return true;
  });
  const deps = {
    company: () => state,
    saved: (id: string) => saved.get(id),
    live: (id: string) => live.has(id),
    closing: (id: string) => closing.has(id),
    noteRunning: vi.fn(async () => {}),
    observeTerminal: async () => () => 'no-exit' as const,
    begin: () => ({ current: () => true, finish: () => {} }),
    claim,
    wake,
    kickoff,
    now: () => 1000000,
  };
  return { state, saved, live, closing, deps, root, report, employee };
}

describe('company crash recovery selection', () => {
  it('reports the ordered roots and blocked reporting lines without selecting an ambiguous default', async () => {
    const f = fixture();
    const peer = f.employee('also', 'owner');
    const blocked = f.employee('blocked', 'absent');
    f.state.employees.push(peer, blocked);
    expect(companyWakeOrder(f.state)).toEqual({ employees: [peer, f.root], blocked: [blocked] });
    expect(await new CompanyWake(f.deps).tick()).toEqual({ awakened: [], skipped: [] });
    expect(f.deps.claim).not.toHaveBeenCalled();
  });

  it('does not publish an attachment after the binding changes during the terminal read', async () => {
    const f = fixture();
    const finish = vi.fn();
    const recovery = new CompanyWake({
      ...f.deps,
      begin: () => ({ current: () => true, finish }),
      dockerWake: async () => 'attached',
      observeTerminal: async () => {
        f.root.sessionGeneration++;
        return () => 'no-exit';
      },
    });
    expect(await recovery.tick()).toEqual({
      awakened: [],
      skipped: [{ employeeId: f.root.id, reason: 'start-unconfirmed' }],
    });
    expect(f.deps.kickoff).not.toHaveBeenCalled();
    expect(finish).toHaveBeenCalledOnce();
  });

  it('keeps a successful wake when only its recovery prompt fails and does not start twice', async () => {
    const f = fixture();
    f.deps.kickoff.mockRejectedValueOnce(new Error('unconfirmed'));
    const recovery = new CompanyWake(f.deps);
    expect(await recovery.tick()).toEqual({
      awakened: [f.root.id],
      skipped: [{ employeeId: f.root.id, reason: 'kickoff-failed' }],
    });
    await recovery.tick();
    expect(f.deps.wake).toHaveBeenCalledOnce();
    expect(f.deps.kickoff).toHaveBeenCalledOnce();
  });

  it('releases a rejected wake pass so a queued explicit start can recheck the current binding', async () => {
    const f = fixture();
    const recovery = new CompanyWake({
      ...f.deps,
      company: vi.fn(f.deps.company).mockImplementationOnce(() => { throw new Error('state unavailable'); }),
    });
    const failed = recovery.tick();
    const queued = recovery.wakeOne(f.root.id, { explicitStart: true });
    await expect(failed).rejects.toThrow('state unavailable');
    expect((await queued).awakened).toEqual([f.root.id]);
    expect(f.deps.wake).toHaveBeenCalledOnce();
    expect(recovery.passRunning()).toBeUndefined();
  });

  it('leaves the wake budget intact when the saved record belongs to another session', async () => {
    const f = fixture();
    f.saved.set(f.root.sessionId, f.saved.get(f.report.sessionId)!);
    const dockerWake = vi.fn(async () => 'attached' as const);
    const result = await new CompanyWake({ ...f.deps, dockerWake }).wakeOne(f.root.id);
    expect(result.skipped).toEqual([{ employeeId: f.root.id, reason: 'no-owned-session-record' }]);
    expect(f.deps.claim).not.toHaveBeenCalled();
    expect(dockerWake).not.toHaveBeenCalled();
  });
  it.each([false, true])('native healthy provider with a dead viewer is preserved for delegated/automatic wake (%s)', async automatic => {
    const f = fixture();
    const recovery = new CompanyWake({...f.deps, nativeHealth: () => 'healthy' as const});
    const result = await (automatic ? recovery.tick() : recovery.wakeOne(f.root.id));
    expect(result).toEqual({awakened: [], skipped: []});
    expect(f.deps.claim).not.toHaveBeenCalled();
    expect(f.deps.wake).not.toHaveBeenCalled();
    expect(f.deps.noteRunning).toHaveBeenCalledExactlyOnceWith(f.root.sessionId);
  });
  it.each([false, true])('native dead provider with an alive viewer is eligible for delegated/automatic wake (%s)', async automatic => {
    const f = fixture(); f.live.add(f.root.sessionId);
    const recovery = new CompanyWake({...f.deps, nativeHealth: () => 'dead' as const});
    const result = await (automatic ? recovery.tick() : recovery.wakeOne(f.root.id));
    expect(result.awakened).toEqual([f.root.id]);
    expect(f.deps.wake).toHaveBeenCalledOnce();
  });
  it.each([false, true])('unknown native health is visible and refuses every wake before claiming (%s)', async viewerLive => {
    const f = fixture(); if (viewerLive) f.live.add(f.root.sessionId);
    const recovery = new CompanyWake({...f.deps, nativeHealth: () => 'unknown' as const});
    for (const result of [await recovery.tick(), await recovery.wakeOne(f.root.id)])
      expect(result).toEqual({awakened: [], skipped: [{employeeId: f.root.id, reason: 'native-health-unconfirmed'}]});
    expect(f.deps.claim).not.toHaveBeenCalled(); expect(f.deps.wake).not.toHaveBeenCalled();
  });
  it.each(['healthy', 'unknown', 'dead'] as const)(
    'uses one coherent native health sample before the claim and another after it becomes %s', async after => {
      const f = fixture();
      const nativeHealth = vi.fn<() => 'dead' | 'healthy' | 'unknown'>(() => 'dead');
      f.deps.claim.mockImplementationOnce(async () => {
        nativeHealth.mockReturnValue(after);
        return true;
      });
      const report = await new CompanyWake({ ...f.deps, nativeHealth }).wakeOne(f.root.id);
      expect(nativeHealth).toHaveBeenCalledTimes(2);
      expect(f.deps.wake).toHaveBeenCalledTimes(after === 'dead' ? 1 : 0);
      expect(f.deps.noteRunning).toHaveBeenCalledTimes(after === 'healthy' ? 1 : 0);
      expect(report).toEqual({
        awakened: after === 'dead' ? [f.root.id] : [],
        skipped: after === 'unknown' ? [{ employeeId: f.root.id, reason: 'native-health-unconfirmed' }] : [],
      });
    },
  );

  it('will not fall back to a local restore if the native source disappears while claiming', async () => {
    const f = fixture();
    const deps = { ...f.deps, nativeHealth: (() => 'dead') as (() => 'dead') | undefined };
    f.deps.claim.mockImplementationOnce(async () => {
      deps.nativeHealth = undefined;
      return true;
    });
    expect(await new CompanyWake(deps).wakeOne(f.root.id)).toEqual({
      awakened: [], skipped: [{ employeeId: f.root.id, reason: 'changed-or-stopping' }],
    });
    expect(f.deps.wake).not.toHaveBeenCalled();
  });

  it('does not switch to an attachment when the backend changed during a local claim', async () => {
    const f = fixture();
    const attach = vi.fn(async () => 'attached' as const);
    const deps = { ...f.deps, dockerWake: undefined as typeof attach | undefined };
    f.deps.claim.mockImplementationOnce(async () => {
      deps.dockerWake = attach;
      return true;
    });
    expect(await new CompanyWake(deps).wakeOne(f.root.id)).toEqual({
      awakened: [], skipped: [{ employeeId: f.root.id, reason: 'changed-or-stopping' }],
    });
    expect(attach).not.toHaveBeenCalled();
    expect(f.deps.wake).not.toHaveBeenCalled();
  });

  it('native health lost during the claim never reaches the runtime producer', async () => {
    const f = fixture(); let healthy: 'dead' | 'unknown' = 'dead';
    f.deps.claim.mockImplementationOnce(async () => { healthy = 'unknown'; return true; });
    const result = await new CompanyWake({...f.deps, nativeHealth: () => healthy}).wakeOne(f.root.id);
    expect(result).toEqual({awakened: [], skipped: [{employeeId: f.root.id, reason: 'native-health-unconfirmed'}]});
    expect(f.deps.wake).not.toHaveBeenCalled();
  });
  it('explicit entry preserves a genuinely healthy native provider even without a viewer or saved row', async () => {
    const f=fixture();f.saved.delete(f.root.sessionId);
    const recovery=new CompanyWake({...f.deps,nativeHealth:()=> 'healthy' as const});
    expect(await recovery.wakeOne(f.root.id,{explicitStart:true})).toEqual({awakened:[],skipped:[]});
    expect(f.deps.wake).not.toHaveBeenCalled();expect(f.deps.claim).not.toHaveBeenCalled();
    expect(f.deps.noteRunning).toHaveBeenCalledExactlyOnceWith(f.root.sessionId);
  });

  it('explicit entry does not mistake an alive viewer for a dead native provider', async () => {
    const f=fixture();f.live.add(f.root.sessionId);
    const recovery=new CompanyWake({...f.deps,nativeHealth:()=> 'dead' as const});
    expect((await recovery.wakeOne(f.root.id,{explicitStart:true})).awakened).toEqual([f.root.id]);
    expect(f.deps.wake).toHaveBeenCalledOnce();
  });

  it('unknown native health with an alive viewer refuses instead of guessing or restarting', async () => {
    const f=fixture();f.live.add(f.root.sessionId);
    const recovery=new CompanyWake({...f.deps,nativeHealth:()=> 'unknown' as const});
    expect(await recovery.wakeOne(f.root.id,{explicitStart:true})).toEqual({awakened:[],skipped:[{
      employeeId:f.root.id,reason:'native-health-unconfirmed'}]});
    expect(f.deps.wake).not.toHaveBeenCalled();expect(f.deps.claim).not.toHaveBeenCalled();
  });

  it.each(['hands', 'codex', 'claude'])('an explicit office entry starts a stopped %s report without changing its saved recipe', async (mode) => {
    const f = fixture();
    const saved = f.saved.get(f.report.sessionId)!;
    Object.assign(saved, { mode, status: 'stopped', pid: null, paneExit: { status: 0 }, respawnBlocked: true });
    const original = structuredClone(saved);
    const recovery = new CompanyWake(f.deps);
    expect((await recovery.wakeOne(f.report.id)).awakened).toEqual([]);
    expect((await recovery.wakeOne(f.report.id, { explicitStart: true })).awakened).toEqual([f.report.id]);
    expect(f.deps.claim).toHaveBeenCalledWith(f.report.id, f.report.sessionId, expect.any(Number), false, expect.any(Function));
    expect(f.deps.wake).toHaveBeenCalledWith(expect.objectContaining({
      sessionId: f.report.sessionId, mode,
      state: expect.objectContaining({ status: 'idle', respawnBlocked: false }),
    }), expect.any(Function));
    expect(saved).toEqual(original);
    expect(f.deps.kickoff).not.toHaveBeenCalled();
  });

  it('an office entry still respects a stop received while the start is being claimed', async () => {
    const f = fixture();
    f.saved.get(f.report.sessionId)!.status = 'stopped';
    f.deps.claim.mockImplementation(async () => { f.report.desiredRunning = false; return true; });
    const result = await new CompanyWake(f.deps).wakeOne(f.report.id, { explicitStart: true });
    expect(result.awakened).toEqual([]);
    expect(f.deps.wake).not.toHaveBeenCalled();
    expect(result.skipped).toContainEqual({ employeeId: f.report.id, reason: 'changed-or-stopping' });
  });

  it.each([false, true])('queues an owner office entry behind recovery and rechecks stopped intent (%s)', async (stop) => {
    const f = fixture();
    let release!: () => void;
    const held = new Promise<void>(resolve => { release = resolve; });
    f.deps.wake.mockImplementationOnce(async () => { await held; return 'restored'; });
    const recovery = new CompanyWake(f.deps);
    const first = recovery.wakeOne(f.root.id);
    const queued = recovery.wakeOne(f.report.id, { explicitStart: true });
    if (stop) f.report.desiredRunning = false;
    release();
    await first;
    expect((await queued).awakened).toEqual(stop ? [] : [f.report.id]);
    expect(f.deps.wake).toHaveBeenCalledTimes(stop ? 1 : 2);
  });

  it('never wakes vacationed employees even with stale running intent or a manual request', async () => {
    const f = fixture(); f.root.onVacation = true;
    const recovery = new CompanyWake(f.deps);
    expect((await recovery.tick()).awakened).toEqual([]);
    expect((await recovery.wakeOne(f.root.id)).awakened).toEqual([]);
    expect(f.deps.wake).not.toHaveBeenCalled();
  });

  it('automatically wakes the sole COO root, never its CTO report, and prompts once', async () => {
    const f = fixture();
    const recovery = new CompanyWake(f.deps);
    expect((await recovery.tick()).awakened).toEqual(['root']);
    expect(f.deps.wake).toHaveBeenCalledTimes(1);
    expect(f.deps.kickoff).toHaveBeenCalledWith(f.root, expect.any(Function));
    await recovery.tick();
    expect(f.deps.wake).toHaveBeenCalledTimes(1);
    expect(f.deps.kickoff).toHaveBeenCalledTimes(1);
  });
  it('a crashed pid-null session restarts from persisted intent, but a live stopped-intent expert stays stopped', async () => {
    const f = fixture();
    f.saved.get(f.root.sessionId)!.pid = null;
    expect((await new CompanyWake(f.deps).tick()).awakened).toEqual(['root']);
    f.root.desiredRunning = false;
    await new CompanyWake(f.deps).tick();
    expect(f.deps.noteRunning).not.toHaveBeenCalled();
    expect(f.root.desiredRunning).toBe(false);
  });
  it('does not wake a process that became live while its persistent claim was awaited', async () => {
    const f = fixture();
    f.deps.claim.mockImplementation(async () => {
      f.live.add(f.root.sessionId);
      return true;
    });
    expect((await new CompanyWake(f.deps).tick()).awakened).toEqual([]);
    expect(f.deps.wake).not.toHaveBeenCalled();
  });
  it('multiple roots require owner selection; any active expert may be selected', async () => {
    const f = fixture();
    f.state.employees.push(f.employee('second', 'owner', 'COO'));
    const recovery = new CompanyWake(f.deps);
    expect((await recovery.tick()).awakened).toEqual([]);
    f.state.settings = [CompanySettingsSchema.parse({ crashWakeEmployeeId: 'report' })];
    expect((await recovery.tick()).awakened).toEqual(['report']);
  });
  it('missing or cyclic parents never create accidental default roots', async () => {
    const f = fixture();
    f.root.reportsTo = 'missing';
    expect(companyWakeOrder(f.state).employees).toEqual([]);
    expect((await new CompanyWake(f.deps).tick()).awakened).toEqual([]);
    f.root.reportsTo = 'report';
    expect(companyWakeOrder(f.state).employees).toEqual([]);
  });
  it('retired or missing explicit selection fails closed without falling back', async () => {
    const f = fixture();
    f.state.settings = [CompanySettingsSchema.parse({ crashWakeEmployeeId: 'retired' })];
    expect((await new CompanyWake(f.deps).tick()).awakened).toEqual([]);
  });
  it('does not fan out one owner selection to another record with the same employee id', async () => {
    const f = fixture();
    f.state.employees.push({
      ...f.root, owner: 'other-owner', sessionId: 'other-session',
    });
    f.state.settings = [CompanySettingsSchema.parse({ crashWakeEmployeeId: f.root.id })];
    expect((await new CompanyWake(f.deps).tick()).awakened).toEqual([]);
    expect(f.deps.claim).not.toHaveBeenCalled();
    expect(f.deps.wake).not.toHaveBeenCalled();
  });
  it('disabled recovery and intentionally stopped experts stay stopped after restart', async () => {
    const f = fixture();
    f.root.desiredRunning = false;
    expect((await new CompanyWake(f.deps).tick()).awakened).toEqual([]);
    expect((await new CompanyWake(f.deps).tick()).awakened).toEqual([]);
    f.root.desiredRunning = true;
    f.state.settings = [CompanySettingsSchema.parse({ autoWakeEnabled: false })];
    expect((await new CompanyWake(f.deps).tick()).awakened).toEqual([]);
  });
  it.each([{ status: 'stopped' }, { paneExit: { status: 0 } }, { respawnBlocked: true }])(
    'preserves saved intentional exit and pause guards %j',
    async (override) => {
      const f = fixture();
      Object.assign(f.saved.get(f.root.sessionId)!, override);
      expect((await new CompanyWake(f.deps).tick()).awakened).toEqual([]);
    }
  );
  it('persists a bounded retry budget across coordinator restarts, never wakes reports on failure', async () => {
    const f = fixture();
    f.deps.wake.mockResolvedValue('refused');
    for (let i = 0; i < 6; i++) await new CompanyWake(f.deps).tick();
    expect(f.deps.wake).toHaveBeenCalledTimes(3);
    expect(f.deps.kickoff).not.toHaveBeenCalled();
    expect(f.report.wakeAttempts).toEqual([]);
  });
  it('serializes overlapping passes, preserves stable agent IDs and uses current session/model binding', async () => {
    const f = fixture();
    f.state.settings = [CompanySettingsSchema.parse({ crashWakeEmployeeId: f.root.id })];
    const previous = f.saved.get(f.root.sessionId)!;
    f.root.sessionId = 'new-runtime';
    f.saved.set('new-runtime', {
      ...previous,
      id: 'new-runtime',
      mode: 'opencode',
      openCodeConfig: { continueSession: 'ses_new' },
    } as SessionState);
    const recovery = new CompanyWake(f.deps);
    const a = recovery.tick();
    const b = recovery.tick();
    expect(a).toBe(b);
    expect((await a).awakened).toEqual(['root']);
    expect(f.deps.wake.mock.calls[0][0].sessionId).toBe('new-runtime');
    expect(f.deps.wake.mock.calls[0][0].mode).toBe('opencode');
  });
  it('rechecks selection and stop intent after awaiting the persistent claim', async () => {
    const f = fixture();
    f.deps.claim.mockImplementation(async () => {
      f.state.settings = [CompanySettingsSchema.parse({ crashWakeEmployeeId: 'report' })];
      return true;
    });
    expect((await new CompanyWake(f.deps).tick()).awakened).toEqual([]);
    expect(f.deps.wake).not.toHaveBeenCalled();
    f.state.settings = [];
    f.deps.claim.mockImplementation(async () => {
      f.root.desiredRunning = false;
      return true;
    });
    expect((await new CompanyWake(f.deps).tick()).awakened).toEqual([]);
  });
  it('a newer generation of the same session invalidates the original recovery before dispatch', async () => {
    const f = fixture();
    f.deps.claim.mockImplementation(async () => { f.root.sessionGeneration++; return true; });
    const result = await new CompanyWake(f.deps).wakeOne(f.root.id);
    expect(result).toEqual({awakened: [], skipped: [{employeeId: f.root.id, reason: 'changed-or-stopping'}]});
    expect(f.deps.wake).not.toHaveBeenCalled();
  });
  it.each(['terminalInputHeld', 'providerDispatchHeld'] as const)(
    'does not spend a recovery attempt for a saved %s session', async marker => {
      const f = fixture();
      f.saved.get(f.root.sessionId)![marker] = true;
      const recovery = new CompanyWake(f.deps);
      expect(await recovery.wakeOne(f.root.id, { explicitStart: true })).toEqual({
        awakened: [], skipped: [{ employeeId: f.root.id, reason: 'start-unconfirmed' }],
      });
      expect(f.deps.claim).not.toHaveBeenCalled();
      expect(f.deps.wake).not.toHaveBeenCalled();
      expect(f.deps.kickoff).not.toHaveBeenCalled();
    },
  );

  it('does not announce a restore with an unconfirmed dispatch', async () => {
    const f = fixture();
    const resumeDelivery = vi.fn();
    const recovery = new CompanyWake({ ...f.deps, resumeDelivery, wake: async () => 'unconfirmed' as const });
    expect(await recovery.tick()).toEqual({
      awakened: [], skipped: [{ employeeId: f.root.id, reason: 'start-unconfirmed' }],
    });
    expect(resumeDelivery).not.toHaveBeenCalled();
    expect(f.deps.kickoff).not.toHaveBeenCalled();
  });

  it('authority loss after issuing wake preserves an unconfirmed start instead of a safe refusal', async () => {
    const f = fixture();
    let granted = true;
    f.deps.wake.mockImplementationOnce(async () => { granted = false; return 'restored'; });
    const result = await new CompanyWake(f.deps).wakeOne(f.root.id, {stillCurrent: () => granted});
    expect(result).toEqual({awakened: [], skipped: [{employeeId: f.root.id, reason: 'start-unconfirmed'}]});
    expect(f.deps.wake).toHaveBeenCalledOnce();
    expect(f.deps.kickoff).not.toHaveBeenCalled();
  });
  it('a wake that throws after it was called is unconfirmed, never "did not start"; a throw before it is wake-failed', async () => {
    const f = fixture();
    const recovery = new CompanyWake(f.deps);
    f.deps.wake.mockRejectedValueOnce(new Error('lost after the session was created'));
    expect(await recovery.wakeOne(f.report.id)).toEqual({ awakened: [], skipped: [{ employeeId: 'report', reason: 'start-unconfirmed' }] });
    expect(f.deps.kickoff).not.toHaveBeenCalled();
    const before = fixture();
    before.deps.claim.mockRejectedValueOnce(new Error('store unavailable'));
    expect(await new CompanyWake(before.deps).wakeOne(before.report.id)).toEqual({ awakened: [], skipped: [{ employeeId: 'report', reason: 'wake-failed' }] });
    expect(before.deps.wake).not.toHaveBeenCalled();
    const refused = fixture();
    refused.deps.wake.mockResolvedValueOnce('refused');
    expect((await new CompanyWake(refused.deps).wakeOne(refused.report.id)).skipped).toEqual([{ employeeId: 'report', reason: 'wake-failed' }]);
  });

  it('explicit delegated wake starts a report without another kickoff or duplicate process', async () => {
    const f = fixture();
    const recovery = new CompanyWake(f.deps);
    expect((await recovery.wakeOne(f.report.id)).awakened).toEqual(['report']);
    await recovery.wakeOne(f.report.id);
    expect(f.deps.wake).toHaveBeenCalledTimes(1);
    expect(f.deps.kickoff).not.toHaveBeenCalled();
  });
});

describe('exclusive Docker-bound wake',()=>{
 it('returns the stopped destination as the reason for a held owner wake', async () => {
   const f = fixture();
   const report = await new CompanyWake({ ...f.deps, dockerWake: async () => 'stopped' }).wakeOne(f.root.id);
   expect(report).toEqual({ awakened: [], skipped: [{ employeeId: f.root.id, reason: 'docker-destination-stopped' }] });
   expect(f.deps.wake).not.toHaveBeenCalled();
 });
 it('uses the boxed service even when native health is unknown and saved Docker is excluded by local reboot planner',async()=>{
  const f=fixture(),saved=f.saved.get(f.root.sessionId)!;saved.docker={containerName:'a'.repeat(64)} as never;
  const dockerWake=vi.fn(async(_employee,allowed)=>allowed() ? 'attached' as const : 'unconfirmed' as const);
  const result=await new CompanyWake({...f.deps,nativeHealth:()=> 'unknown',dockerWake}).wakeOne(f.root.id);
  expect(result.awakened).toEqual([f.root.id]);expect(dockerWake).toHaveBeenCalledOnce();expect(f.deps.wake).not.toHaveBeenCalled();
 });
 it('a boxed refusal never starts a local/native provider, even with an alive legacy viewer',async()=>{
  const f=fixture();f.live.add(f.root.sessionId);const dockerWake=vi.fn(async()=>'unconfirmed' as const);
  const result=await new CompanyWake({...f.deps,nativeHealth:()=> 'healthy',dockerWake}).wakeOne(f.root.id);
  expect(result.awakened).toEqual([]);expect(result.skipped).toEqual([{employeeId:f.root.id,reason:'wake-failed'}]);expect(f.deps.wake).not.toHaveBeenCalled();expect(f.deps.noteRunning).not.toHaveBeenCalled();
 });
 it('actual office revocation after the claim denies boxed effects too',async()=>{
  const f=fixture(),dockerWake=vi.fn(async()=>'attached' as const);f.deps.claim.mockImplementationOnce(async()=>{f.root.onVacation=true;return true;});
  await new CompanyWake({...f.deps,dockerWake}).wakeOne(f.root.id);expect(dockerWake).not.toHaveBeenCalled();expect(f.deps.wake).not.toHaveBeenCalled();
 });
  // Vale on 2026-12-07: the agent had exited, the office terminal's pane had ended with it, and the laptop runtime
  // still held that terminal as attached. Two wakes by a colleague answered "awakened" and changed nothing.
  it('does not report an employee awakened whose terminal has ended, and sends no recovery prompt', async () => {
    const f = fixture();
    const dockerWake = vi.fn(async () => 'attached' as const);
    const observeTerminal = vi.fn(async () => () => 'ended' as const);
    const resumeDelivery = vi.fn();
    const wake = new CompanyWake({ ...f.deps, dockerWake, observeTerminal, resumeDelivery });
    expect(await wake.wakeOne(f.root.id)).toEqual({
      awakened: [],
      skipped: [{ employeeId: f.root.id, reason: 'terminal-ended' }],
    });
    expect(observeTerminal).toHaveBeenCalledWith(f.root.sessionId);
    expect(resumeDelivery).not.toHaveBeenCalled();
    expect((await wake.tick()).awakened).toEqual([]);
    expect(f.deps.kickoff).not.toHaveBeenCalled();
    expect(f.deps.wake).not.toHaveBeenCalled();
  });
  it('withholds a Docker attachment when no terminal observer is installed', async () => {
    const f = fixture();
    const wake = new CompanyWake({ ...f.deps, dockerWake: async () => 'attached', observeTerminal: undefined });
    expect(await wake.tick()).toEqual({
      awakened: [], skipped: [{ employeeId: f.root.id, reason: 'start-unconfirmed' }],
    });
    expect(f.deps.kickoff).not.toHaveBeenCalled();
  });

  it('does not read the terminal of an employee the laptop runtime did not attach', async () => {
    const f = fixture();
    const observeTerminal = vi.fn(async () => () => 'ended' as const);
    const report = await new CompanyWake({ ...f.deps, dockerWake: async () => 'unconfirmed', observeTerminal }).wakeOne(f.root.id);
    expect(report.skipped).toEqual([{ employeeId: f.root.id, reason: 'wake-failed' }]);
    expect(observeTerminal).not.toHaveBeenCalled();
  });
});

describe('what the office terminal says of its own pane', () => {
  type Options = NonNullable<ConstructorParameters<typeof Session>[0]>;
  function terminal(sessionId: string, read: () => Promise<PaneLiveness>) {
    const { subject, getSession } = registeredMuxFixture({
      sessionId, muxName: 'reverie-test', pid: 42, mode: 'claude',
    });
    const mux = { isAvailable: () => true, getSession, readPaneLiveness: vi.fn(read) } as unknown as Options['mux'];
    return new Session({ id: sessionId, workingDir: '/tmp', mode: 'claude', mux, muxSession: subject });
  }

  it('reports only confirmed death as ended and resumes delivery for an unchanged attachment', async () => {
    for (const state of ['live', 'unreadable', 'ambiguous', 'missing', 'rejected', 'dead'] as const) {
      const f = fixture(), id = f.root.sessionId;
      const session = terminal(id, async () => {
        if (state === 'rejected') throw Error('tmux did not answer');
        return state === 'live' ? { state, pid: 42 } : { state };
      });
      const sessions = new LiveSessionMap().set(id, session);
      const resumeDelivery = vi.fn();
      const wake = new CompanyWake({
        ...f.deps, dockerWake: async () => 'attached', resumeDelivery,
        observeTerminal: key => sessions.observeWakeTerminal(key),
      });
      const expected = state === 'dead'
        ? { awakened: [], skipped: [{ employeeId: f.root.id, reason: 'terminal-ended' }] }
        : { awakened: [f.root.id], skipped: [] };
      expect(await wake.wakeOne(f.root.id), state).toEqual(expected);
      expect(resumeDelivery.mock.calls, state).toEqual(state === 'dead' ? [] : [[id]]);
    }
  });

  it.each(['before read', 'during read', 'before publication'] as const)(
    'withholds the prompt and delivery on lost session registration %s', async when => {
      const f = fixture(), id = f.root.sessionId;
      const sessions = new LiveSessionMap();
      const resumeDelivery = vi.fn(), finish = vi.fn();
      const replace = () => {
        sessions.set(id, terminal(id, async () => ({ state: 'dead' })));
        sessions.set(id, original);
      };
      const original = terminal(id, async () => {
        if (when === 'during read') replace();
        return { state: 'unreadable' };
      });
      if (when !== 'before read') sessions.set(id, original);
      const wake = new CompanyWake({
        ...f.deps, dockerWake: async () => 'attached', resumeDelivery,
        begin: () => ({ current: () => true, finish }),
        observeTerminal: async key => {
          const settle = await sessions.observeWakeTerminal(key);
          if (when === 'before publication') replace();
          return settle;
        },
      });
      expect(await wake.tick()).toEqual({
        awakened: [], skipped: [{ employeeId: f.root.id, reason: 'start-unconfirmed' }],
      });
      expect(resumeDelivery).not.toHaveBeenCalled();
      expect(f.deps.kickoff).not.toHaveBeenCalled();
      expect(f.deps.wake).not.toHaveBeenCalled();
      expect(finish).toHaveBeenCalledOnce();
    },
  );
});

describe('crash wake pass deadline', () => {
  /** A Docker wake that never returns until the test lets it. */
  function hanging() {
    let release!: (outcome: 'attached') => void;
    const gate = new Promise<'attached'>((resolve) => { release = resolve; });
    const seen: Array<() => boolean> = [];
    const dockerWake = vi.fn((_employee: unknown, allowed: () => boolean) => { seen.push(allowed); return gate; });
    return { dockerWake, release: () => release('attached'), seen };
  }

  it('ends a pass whose wake hangs at its deadline, so later passes and owner starts do not wait for ever', async () => {
    const f = fixture();
    const stuck = hanging();
    // One lease per session, as CompanyService.prepareWake keeps them.
    const leases = new Set<string>();
    const begin = (_id: string, sessionId: string) => {
      if (leases.has(sessionId)) return undefined;
      leases.add(sessionId);
      return { current: () => true, finish: () => leases.delete(sessionId) };
    };
    const wake = new CompanyWake({ ...f.deps, begin, dockerWake: stuck.dockerWake, deadlineMs: 30 });
    const first = await wake.tick();
    expect(first).toEqual({ awakened: [], skipped: [{ employeeId: f.root.id, reason: 'wake-deadline' }] });
    // The step that hangs is told to stop at its next check.
    expect(stuck.seen[0]!()).toBe(false);
    // A new pass runs; the employee whose step still hangs keeps its lease and is not started a second time.
    const second = await wake.tick();
    expect(second.skipped).toEqual([{ employeeId: f.root.id, reason: 'lifecycle-in-progress' }]);
    expect(stuck.dockerWake).toHaveBeenCalledOnce();
    // An owner's explicit start queues behind a flight only until the flight's deadline.
    const owner = await wake.wakeOne(f.root.id, { explicitStart: true });
    expect(owner.skipped).toEqual([{ employeeId: f.root.id, reason: 'lifecycle-in-progress' }]);
    // The hung start returns late: no recovery prompt follows it, and the lease is given back.
    stuck.release();
    await new Promise((r) => setTimeout(r, 0));
    expect(f.deps.kickoff).not.toHaveBeenCalled();
    expect(leases.size).toBe(0);
  });

  it('leaves a pass that finishes in time untouched', async () => {
    const f = fixture();
    const dockerWake = vi.fn(async () => 'attached' as const);
    const report = await new CompanyWake({ ...f.deps, dockerWake, deadlineMs: 1000 }).tick();
    expect(report.awakened).toEqual([f.root.id]);
    expect(f.deps.kickoff).toHaveBeenCalledOnce();
  });
});

describe('what an office restart waits for', () => {
  it('reports a wake pass as running until it has ended', async () => {
    const f = fixture();
    let attach!: () => void;
    const started = vi.fn(() => new Promise<'restored'>((resolve) => (attach = () => resolve('restored'))));
    const wake = new CompanyWake({ ...f.deps, wake: started });
    expect(wake.passRunning()).toBeUndefined();
    const pass = wake.wakeOne(f.root.id);
    await vi.waitFor(() => expect(started).toHaveBeenCalled());
    expect(wake.passRunning()).toBe('a wake pass that is running');
    attach();
    await pass;
    expect(wake.passRunning()).toBeUndefined();
  });
});
