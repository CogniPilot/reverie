import { describe, expect, it } from 'vitest';
import { nativeOffice } from '../src/owner-auth/native-module.js';
import { dockerProviderViewEnvironment } from '../src/docker-employee-provider-view-native.js';

const selection = {
  clientManifestDigest: 'c'.repeat(64),
  operationId: '10000000-0000-4000-8000-000000000001',
  projectionDigest: 'a'.repeat(64),
  containerId: 'b'.repeat(64),
  provider: 'anthropic' as const,
};

describe('native selected-account observer', () => {
  it('uses the sanitized Docker transport and exact installed client role', () => {
    const args = nativeOffice().officePlanAccountStatusArguments(JSON.stringify(selection));
    expect(args).toEqual([
      'exec', ...dockerProviderViewEnvironment(), '--workdir', '/', selection.containerId,
      '/opt/reverie-worker-client/bin/reverie', 'worker-client', 'plan-account-status',
      '--expected-digest', selection.clientManifestDigest,
      '--operation', selection.operationId,
      '--projection-digest', selection.projectionDigest,
      '--provider', 'anthropic',
    ]);
  });

  it('refuses invalid selectors before a command can be issued', () => {
    for (const extra of [{ containerId: 'b' }, { provider: 'foreign' }, { operationId: '../other' }, { credential: '/other' }])
      expect(() => nativeOffice().officePlanAccountStatusArguments(JSON.stringify({ ...selection, ...extra }))).toThrow();
  });

  it('requires an exact authenticated receipt from the selected provider', () => {
    const verify = (data: object) => nativeOffice().officeVerifyPlanAccountStatus(JSON.stringify(data), 'anthropic');
    const receipt = { version: 1, purpose: 'reverie-plan-account-status-v1', provider: 'anthropic', authenticated: true };
    expect(verify(receipt)).toBe(true);
    expect(verify({ ...receipt, provider: 'openai' })).toBe(false);
    expect(verify({ ...receipt, authenticated: false })).toBe(false);
    expect(verify({ ...receipt, credential: 'untrusted extra field' })).toBe(false);
  });
});
