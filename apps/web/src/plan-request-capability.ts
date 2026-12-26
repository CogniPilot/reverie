/** Wire adapter for native plan approval custody. */
import { resolve } from 'node:path';
import { z } from 'zod';
import { dataPath } from './config/instance.js';
import { nativeOffice } from './owner-auth/native-module.js';

export const PlanRequestId = z.string().regex(/^[a-zA-Z0-9][a-zA-Z0-9_-]{0,99}$/);

export interface PlanRequestCapability {
  requestId: string;
  sessionId: string;
  nonce: string;
}

export class PlanRequestCapabilities {
  private readonly store;

  constructor(readonly root = dataPath('plan-request-capabilities')) {
    this.store = new (nativeOffice().OfficePlanCapabilities)(resolve(root));
  }

  write(input: PlanRequestCapability): Promise<string> {
    return this.store.write(JSON.stringify(input));
  }

  async read(sessionId: string, requestId: string): Promise<PlanRequestCapability> {
    return JSON.parse(await this.store.read(sessionId, requestId)) as PlanRequestCapability;
  }

  remove(sessionId: string, requestId: string): Promise<void> {
    return this.store.remove(sessionId, requestId);
  }
}
