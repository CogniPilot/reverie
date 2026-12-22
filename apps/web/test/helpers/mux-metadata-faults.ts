import { expect } from 'vitest';
import type { nativeOffice } from '../../src/owner-auth/native-module.js';

type Publish = ReturnType<typeof nativeOffice>['officePublishMuxMetadata'];

/** Lose the reply only after the real native transaction has settled. */
export function lostMuxPublicationReceipt(publish: Publish): Publish {
  return async (...args) => {
    expect(await publish(...args)).toBeFalsy();
    return { code: 'STORE_IO', uncertain: true, cleanup: [] };
  };
}
