import { expect, it } from 'vitest';
import { nativeOffice, type NativeSessionCreation } from '../src/owner-auth/native-module.js';

function setup(): NativeSessionCreation {
  return {
    identity: { id: 'original', workingDir: '/workspace', remote: false, createdAt: 17, historyLimit: 100, workerAttachOnly: false, owner: 'owner', parentSessionId: 'original' },
    runtime: { mode: 'claude', acceptsPrompts: true, resumeId: 'resumed', priority: { enabled: true, niceValue: 7 } },
    placement: { useMux: false, docker: false, remote: false, resourceLaunch: false, remoteViewer: false, discovered: false, dockerContinuation: false, restoredHold: false },
    tab: { name: 'w1-original', source: 'placeholder' },
    conversation: { ompResume: 'secondary', chain: [], pending: false },
  };
}

it('creates coupled views with one identity, resume source, tab and launch environment', () => {
  const office = nativeOffice();
  const state = office.officeCreateSessionState(setup(), new office.OfficeSessionUsage());
  expect(state.identity.id).toBe('original');
  expect(state.identity.parentSessionId ?? null).toBeNull();
  expect(state.runtime.resumeId).toBe('resumed');
  expect(state.runtime.priority).toEqual({ enabled: true, niceValue: 7 });
  expect(state.conversation.id).toBe('resumed');
  expect(state.tab.name).toBe('w1-original');
  expect(state.controls.terminal.usesMux).toBe(false);
  const seed = office.officeSeedSessionLaunch(state.runtime, state.environment, {
    providers: [], overrides: [{ key: 'EXAMPLE', value: 'value\ud800' }], effort: 'high',
  });
  expect(seed.finish(state.runtime)).toBe(true);
  expect(state.environment.get('EXAMPLE')).toBe('value\ud800');
  expect(state.runtime.launchText('effort')).toBe('high');
});

it('keeps the original assignment visible to the registry and rejects an older read after reassignment', () => {
  const office = nativeOffice();
  const state = office.officeCreateSessionState(setup(), new office.OfficeSessionUsage());
  const registry = new office.OfficeLiveSessions();
  registry.register(state.identity.id, false, state.identity.source());
  const caller = { username: 'owner', multiUser: true, admin: false };
  const original = registry.selectSessionRequest(state.identity.id, caller)!;
  expect(registry.sessionRequestCurrent(original, caller, state.identity.id, false, 'owner')).toBe(true);
  state.identity.assignOwner('next-owner');
  expect(registry.sessionRequestCurrent(original, caller, state.identity.id, false, 'owner')).toBe(false);
});

it('preserves the restored conversation chain and refuses conflicting source placement', () => {
  const office = nativeOffice();
  const config = setup();
  config.conversation.chain = ['resumed', 'restored\ud800'];
  const state = office.officeCreateSessionState(config, new office.OfficeSessionUsage());
  expect(state.conversation.id).toBe('restored\ud800');
  expect(state.conversation.firstHand).toBe(false);
  const conflict = setup();
  conflict.placement.remote = true;
  expect(() => office.officeCreateSessionState(conflict, new office.OfficeSessionUsage()))
    .toThrow('Session placement does not match its original source');
});
