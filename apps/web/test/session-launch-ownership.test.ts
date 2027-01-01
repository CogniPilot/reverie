import { describe, expect, it } from 'vitest';
import { Session } from '../src/session.js';
import { sessionProviderLeaseCurrent } from '../src/session-provider-lease.js';
import { nativeOffice } from '../src/owner-auth/native-module.js';
import { sessionTerminalFixture } from './helpers/session-terminal-fixture.js';

describe('native session launch ownership', () => {
  const observed = { admitted: true, muxAvailable: false, pane: false, client: false, ownerStop: false };
  const local = {
    useMux: false,
    docker: false, remote: false, resourceLaunch: false, remoteViewer: false,
    discovered: false, dockerContinuation: false, restoredHold: false,
  };

  it.each([true, false])('keeps the original terminal choice when console fields change (mux %s)', useMux => {
    const session = new Session({ workingDir: '/tmp', mode: 'shell', useMux });
    Object.assign(session, { _useMux: !useMux });
    expect(session.usesMux).toBe(useMux);
  });

  it.each(['original', 'absent', 'wrong-kind', 'replaced', 'cleared', 'after-dispatch', 'exiting'])(
    'settles only the shell installed by the launch (%s)', async outcome => {
      const { terminal, hooks } = sessionTerminalFixture();
      const start = hooks.beginWorkspaceStart('shell')!;
      expect(hooks.configureWorkspaceStart(start, 'prepared')).toBe(true);
      const ticket = hooks.stage(start, { dockerLaunch: false }, terminal);
      const driver = hooks.reserveTerminalLaunch(start, terminal, observed);
      if (typeof driver === 'string') throw new Error(driver);
      const complete = await driver.run(async turn => {
        const admitted = hooks.authorizeTerminalLaunch(start, turn, terminal,
          turn.effect === 'complete' ? undefined : observed);
        if (admitted !== true) return false;
        if (turn.effect === 'direct' && outcome !== 'absent') {
          const slot = terminal.stageClient();
          const client = terminal.bindClient(outcome === 'wrong-kind' ? 'interactive' : 'shell', slot);
          if (outcome === 'replaced') terminal.bindClient('shell', terminal.stageClient());
          if (outcome === 'cleared') terminal.clearClient(slot);
          if (outcome === 'exiting') terminal.beginClientExit(client);
        }
        return true;
      });
      if (outcome === 'after-dispatch') terminal.bindClient('shell', terminal.stageClient());
      expect(complete).toBe(outcome === 'original' || outcome === 'after-dispatch');
      expect(hooks.current(ticket)).toBe(outcome === 'original');
      expect(hooks.reserveWorkspaceCompletion(start).step).toBe(outcome === 'original' ? 'complete' : 'changed');
      expect(hooks.finishWorkspaceStart(start)).toBe(true);
    },
  );

  it('refuses a direct launch if the original mux is unavailable despite a stale request flag', () => {
    const { identity, runtime } = sessionTerminalFixture();
    const placement = { ...local, useMux: true };
    const { terminal, hooks } = nativeOffice().officeCreateSessionControls(placement, identity.source(), runtime);
    const start = hooks.beginWorkspaceStart('shell')!;
    const stale = { ...observed, muxRequested: false };
    expect(hooks.reserveTerminalLaunch(start, terminal, stale)).toBe('changed');
    expect(hooks.finishWorkspaceStart(start)).toBe(true);
  });

  it.each([true, false])('chooses hook dispatch from the native terminal despite stale placement (mux %s)', useMux => {
    const { identity, runtime } = sessionTerminalFixture();
    const placement = { ...local, useMux };
    const { terminal, hooks } = nativeOffice().officeCreateSessionControls(placement, identity.source(), runtime);
    const stale = { multiplexed: !useMux, dockerLaunch: false };
    const dispatch = hooks.stagePreparedWorkspace('/fixture', undefined, stale, terminal);
    expect(dispatch.transport).toBe(useMux ? 'local-mux' : 'local-pty');
  });

  it('rejects a replacement terminal even with the same session and runtime', () => {
    const { identity, runtime, hooks } = sessionTerminalFixture();
    const placement = { ...local, useMux: false };
    const other = nativeOffice().officeCreateSessionControls(placement, identity.source(), runtime);
    const stale = { multiplexed: false, dockerLaunch: false };
    expect(() => hooks.stagePreparedWorkspace('/fixture', undefined, stale, other.terminal)).toThrow(/placement changed/);
  });

  it.each([true, false])('filters output with the original terminal policy (mux %s)', useMux => {
    const { terminal } = sessionTerminalFixture(useMux);
    const text = '\x1b[?1049hhello';
    expect(terminal.filterOutput(text, undefined).text ?? text).toBe(useMux ? 'hello' : text);
  });

  it('allows only the original idle Docker continuation to bind a viewer', () => {
    const { identity, runtime, terminal: localTerminal, hooks: localHooks } = sessionTerminalFixture();
    const placement = { ...local, docker: true, dockerContinuation: true };
    const create = () => nativeOffice().officeCreateSessionControls(placement, identity.source(), runtime);
    const { terminal, hooks } = create();
    expect(localTerminal.bindBoxedViewer(localHooks)).toBe(false);
    expect(terminal.bindBoxedViewer(create().hooks)).toBe(false);
    const permit = terminal.beginLifecycle()!;
    expect(terminal.bindBoxedViewer(hooks)).toBe(false);
    expect(terminal.usesMux).toBe(false);
    expect(terminal.finishLifecycle(permit, 10)).toBe(true);
    expect(terminal.bindBoxedViewer(hooks)).toBe(true);
    expect(terminal.usesMux).toBe(true);
    expect(localTerminal.usesMux).toBe(false);
  });

  it.each(['before fence', 'after fence', 'removed and restored'])(
    'rejects an old stopped recovery after a provider hold is replaced (%s)',
    when => {
      const { terminal } = sessionTerminalFixture();
      const recovery = new (nativeOffice().OfficeEmployeeRecoveryDispatch)();
      terminal.replaceProviderHold('intrinsic');
      expect(terminal.retainEmployeeRecovery(recovery)).toBe(true);
      expect(terminal.stoppedEmployeeRecovery(recovery, 'capture')).toBe(true);
      if (when !== 'before fence') expect(terminal.stoppedEmployeeRecovery(recovery, 'fence')).toBe(true);
      if (when === 'removed and restored') terminal.replaceProviderHold();
      terminal.replaceProviderHold('intrinsic');
      expect(terminal.stoppedEmployeeRecovery(recovery, 'capture')).toBe(false);
      expect(terminal.stoppedEmployeeRecovery(recovery, 'fence')).toBe(false);
      expect(terminal.stoppedEmployeeRecovery(recovery, 'can-release')).toBe(false);
      expect(terminal.stoppedEmployeeRecovery(recovery, 'release')).toBe(false);
      expect(terminal.providerHoldKind).toBe('intrinsic');
      expect(terminal.inputRecoveryHeld).toBe(true);
    }
  );

  it('clears only the original provider hold when the stopped recovery is released', () => {
    const { terminal } = sessionTerminalFixture();
    const recovery = new (nativeOffice().OfficeEmployeeRecoveryDispatch)();
    terminal.replaceProviderHold('loaded-intent');
    expect(terminal.retainEmployeeRecovery(recovery)).toBe(true);
    for (const step of ['capture', 'capture', 'fence', 'can-release', 'release', 'released'] as const)
      expect(terminal.stoppedEmployeeRecovery(recovery, step)).toBe(true);
    expect(terminal.providerHoldKind == null).toBe(true);
    terminal.replaceProviderHold('intrinsic');
    expect(terminal.stoppedEmployeeRecovery(recovery, 'release')).toBe(false);
    expect(terminal.providerHoldKind).toBe('intrinsic');
  });

  it('requires the terminal paired with the hook authority, even for the same identity and runtime', () => {
    const { terminal, hooks, identity, runtime } = sessionTerminalFixture();
    const other = nativeOffice().officeCreateSessionControls(local, identity.source(), runtime);
    const start = hooks.beginWorkspaceStart('shell')!;
    expect(hooks.reserveTerminalLaunch(start, other.terminal, observed)).toBe('changed');
    expect(hooks.reserveTerminalLaunch(start, terminal, observed)).toBeTypeOf('object');
    expect(hooks.finishWorkspaceStart(start)).toBe(true);
  });

  it.each([
    [{ ...local, resourceLaunch: true, remoteViewer: true }, 'local-mux-required'],
    [{ ...local, docker: true, dockerContinuation: true }, 'boxed-mux-required'],
  ] as const)('keeps the original launch restrictions for %j', (placement, refusal) => {
    const { identity, runtime } = sessionTerminalFixture();
    const { terminal, hooks } = nativeOffice().officeCreateSessionControls(placement, identity.source(), runtime);
    const start = hooks.beginWorkspaceStart('interactive')!;
    const stale = { ...observed, resourceReplacement: false, boxedContinuation: false };
    expect(hooks.reserveTerminalLaunch(start, terminal, stale)).toBe(refusal);
    expect(hooks.finishWorkspaceStart(start)).toBe(true);
  });

  it.each(['assignment', 'runtime', 'same mode'] as const)(
    'revokes all pending operations on an intervening %s selection without a console notification',
    change => {
      const { terminal, identity, runtime, hooks } = sessionTerminalFixture();
      const original = hooks.beginWorkspaceStart('shell')!;
      expect(hooks.configureWorkspaceStart(original, 'prepared')).toBe(true);
      const observed = { dockerLaunch: false };
      const ticket = hooks.stage(original, observed, terminal);
      const permit = terminal.beginLifecycle()!;
      const started = terminal.startedAt;
      const stop = new (nativeOffice().OfficeSessionStop)(terminal, true, false);
      identity.assignOwner(undefined);
      expect(terminal.lifecycleCurrent(permit)).toBe(true);
      expect(hooks.current(ticket)).toBe(true);
      expect(stop.current(terminal)).toBe(true);

      if (change === 'assignment') {
        identity.assignOwner('other');
        identity.assignOwner(undefined);
      } else {
        if (change === 'runtime') runtime.select('claude', true);
        runtime.select('shell', false);
      }

      expect(hooks.workspaceStartCurrent(original, true)).toBe(false);
      expect(hooks.workspaceStartCurrent(original, false)).toBe(false);
      expect(hooks.current(ticket)).toBe(false);
      expect(() => hooks.stage(original, observed, terminal)).toThrow(/generation changed/);
      expect(hooks.reserveWorkspaceCompletion(original, ticket).step).toBe('changed');
      expect(terminal.lifecycleCurrent(permit)).toBe(false);
      expect(stop.current(terminal)).toBe(false);
      expect(terminal.finishLifecycle(permit, 19)).toBe(false);
      expect(terminal.startedAt).toBe(started);
      expect(terminal.lifecycleInFlight).toBe(false);
      expect(hooks.finishWorkspaceStart(original)).toBe(true);

      const next = hooks.beginWorkspaceStart('shell')!;
      const fresh = terminal.beginLifecycle()!;
      expect(hooks.finishWorkspaceStart(original)).toBe(false);
      expect(terminal.finishLifecycle(permit, 21)).toBe(false);
      expect(hooks.workspaceStartCurrent(next, true)).toBe(true);
      expect(terminal.lifecycleCurrent(fresh)).toBe(true);
      expect(hooks.finishWorkspaceStart(next)).toBe(true);
      expect(terminal.finishLifecycle(fresh, 24)).toBe(true);
      expect(terminal.startedAt).toBe(24);
    },
  );
});

describe('provider selection continuity', () => {
  it('declines an initial launch when the first protocol callback reassigns the session', () => {
    const session = new Session({ workingDir: '/tmp', mode: 'shell', owner: 'first' });
    expect(() => session.bindInitialLaunchAdmission(() => {
      session.owner = 'second';
      return true;
    })).toThrow(/initial launch protocol changed/i);
  });

  it('denies a provider effect when the policy callback puts input on hold', () => {
    const session = new Session({ workingDir: '/tmp', mode: 'shell' });
    const cause = new Error('missing write result');
    let calls = 0;
    let diagnostic: Error | undefined;
    session.bindInitialLaunchAdmission(() => {
      // The first call binds the policy. The next call runs during preflight.
      if (++calls === 2) diagnostic = session.holdUnconfirmedInput(cause);
      return true;
    });

    for (let attempt = 0; attempt < 2; attempt++) {
      let denial: unknown;
      try { session.assertProviderLaunchAdmission(); } catch (error) { denial = error; }
      expect(diagnostic).toBeInstanceOf(Error);
      expect(denial).toBe(diagnostic);
    }
    expect(calls).toBe(2);
    expect(session.terminalInputHeld).toBe(true);
  });

  it('cannot reuse an initial launch after an identical runtime selection', () => {
    const session = new Session({ workingDir: '/tmp', mode: 'shell' });
    session.bindInitialLaunchAdmission(() => true);
    session.setMode('shell');
    expect(session.initialLaunchAdmitted()).toBe(false);
  });

  it('rechecks the approval after the external ownership callback returns', () => {
    const session = new Session({ workingDir: '/tmp', mode: 'claude', discoveredMuxSession: true });
    const lease = session.captureApprovalProviderLease(() => {
      session.owner = 'later';
      return true;
    });
    expect(lease).toBeDefined();
    expect(sessionProviderLeaseCurrent(lease, session)).toBe(false);
  });

  it('keeps the original account on revoked approvals without granting a replacement worker consent', () => {
    const { identity, hooks } = sessionTerminalFixture();
    const other = sessionTerminalFixture().hooks;
    identity.assignOwner('original');
    hooks.attachVerifiedWorker('worker');
    other.attachVerifiedWorker('worker');
    const approval = hooks.captureApproval(true, 'always')!;
    const repeated = hooks.captureApproval(true, 'always')!;
    expect(approval.sameEpoch(repeated)).toBe(true);
    expect(hooks.approvalCurrent(approval, true, 'always')).toBe(true);
    expect(other.approvalCurrent(approval, true, 'always')).toBe(false);
    expect(approval.sameEpoch(other.captureApproval(true, 'always')!)).toBe(false);
    hooks.attachVerifiedWorker('worker');
    const replacement = hooks.captureApproval(true, 'always')!;
    expect(hooks.approvalCurrent(approval, true, 'always')).toBe(false);
    expect(approval.sameEpoch(replacement)).toBe(false);
    identity.assignOwner('later');
    expect(hooks.approvalCurrent(replacement, true, 'always')).toBe(false);
    expect(approval.owner).toBe('original');
  });

  it.each(['assignment', 'same mode'] as const)(
    'retires reports, poll, pending publication and non-start dispatch after %s changes',
    change => {
      const { identity, runtime, hooks, terminal } = sessionTerminalFixture(true);
      const replaceSelection = () => {
        if (change === 'assignment') {
          identity.assignOwner('other');
          identity.assignOwner(undefined);
        } else runtime.select('shell', false);
      };
      const generation = 'hook-1';
      hooks.attachVerifiedWorker(generation);
      const poll = hooks.admitManagedPoll(true, 'always', generation);
      if (poll.status !== 'open') throw new Error('Expected a verified worker');
      const dispatch = hooks.stagePreparedWorkspace('/fixture', undefined, { dockerLaunch: false }, terminal);
      const publication = hooks.capturePublication(false);
      const recovery = hooks.capturePublication(true);
      const current = () => [
        hooks.managedPollCurrent(poll.lease, true, 'always'),
        hooks.current(dispatch),
        hooks.publicationCurrent(publication, true),
        hooks.publicationCurrent(recovery, true),
        hooks.admit(true, 'always', generation),
        hooks.configuration, hooks.generation ?? null,
      ];
      expect(current()).toEqual([true, true, true, true, 'current', 'prepared', generation]);
      replaceSelection();
      expect(current()).toEqual([false, false, false, false, 'refused', 'unknown', null]);

      hooks.attachVerifiedWorker(generation);
      expect(hooks.admit(true, 'always', generation)).toBe('current');
      const stopped = hooks.fenceStoppedPublication();
      expect(hooks.stoppedPublicationCurrent(stopped)).toBe(true);
      replaceSelection();
      expect(hooks.stoppedPublicationCurrent(stopped)).toBe(false);
    },
  );
});
