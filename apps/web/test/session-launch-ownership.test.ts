import { describe, expect, it } from 'vitest';
import { nativeOffice } from '../src/owner-auth/native-module.js';
import { sessionTerminalFixture } from './helpers/session-terminal-fixture.js';

describe('native session launch ownership', () => {
  it.each(['assignment', 'runtime', 'same mode'] as const)(
    'revokes all pending operations on an intervening %s selection without a console notification',
    change => {
      const { terminal, identity, runtime } = sessionTerminalFixture();
      const hooks = new (nativeOffice().OfficeHookAuthority)();
      const original = hooks.beginWorkspaceStart(terminal, false)!;
      expect(hooks.configureWorkspaceStart(original, 'prepared')).toBe(true);
      const ticket = hooks.stage(undefined, false, true, false, original);
      const permit = terminal.beginLifecycle()!;
      const started = terminal.startedAt;
      const stop = new (nativeOffice().OfficeSessionStop)(terminal, 'direct');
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
      expect(() => hooks.stage(undefined, false, true, false, original)).toThrow(/generation changed/);
      expect(hooks.reserveWorkspaceCompletion(original, ticket).step).toBe('changed');
      expect(terminal.lifecycleCurrent(permit)).toBe(false);
      expect(stop.current(terminal)).toBe(false);
      expect(terminal.finishLifecycle(permit, 19)).toBe(false);
      expect(terminal.startedAt).toBe(started);
      expect(terminal.lifecycleInFlight).toBe(false);
      expect(hooks.finishWorkspaceStart(original)).toBe(true);

      const next = hooks.beginWorkspaceStart(terminal, false)!;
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
