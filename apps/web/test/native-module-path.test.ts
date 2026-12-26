import { describe, expect, it } from 'vitest';
import { officeModulePath, WORKER_CLIENT_OFFICE_MODULE } from '../src/owner-auth/native-module.js';

describe('office native module location', () => {
  it('loads the copy the agent client capsule carries when it runs from that capsule', () => {
    expect(officeModulePath('/opt/reverie-worker-client/bin/node')).toBe(WORKER_CLIENT_OFFICE_MODULE);
    expect(WORKER_CLIENT_OFFICE_MODULE).toBe('/opt/reverie-worker-client/lib/owner-sessions.node');
  });

  it('never takes the capsule copy for another Node', () => {
    const previous = process.env.REVERIE_OWNER_STORE_BIN;
    process.env.REVERIE_OWNER_STORE_BIN = '/nonexistent/reverie-backend/bin/reverie-backend';
    try {
      for (const node of ['/opt/reverie-worker-client/bin/node2', '/usr/bin/node', '/opt/reverie-worker-client/node'])
        expect(() => officeModulePath(node)).toThrow();
    } finally {
      if (previous === undefined) delete process.env.REVERIE_OWNER_STORE_BIN;
      else process.env.REVERIE_OWNER_STORE_BIN = previous;
    }
  });
});
