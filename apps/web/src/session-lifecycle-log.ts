import { resolve } from 'node:path';
import { dataPath } from './config/instance.js';
import { nativeOffice } from './owner-auth/native-module.js';
import type { LifecycleEntry, LifecycleEventType } from './types.js';

export class SessionLifecycleLog {
  private readonly filePath: string;
  private writeQueue: Promise<void> = Promise.resolve();

  constructor(filePath?: string) {
    this.filePath = resolve(filePath || dataPath('session-lifecycle.jsonl'));
  }

  /** Keep the order in which the Office observed events across async addon calls. */
  log(entry: Omit<LifecycleEntry, 'ts'> & { ts?: number }): void {
    const record = JSON.stringify({ ts: Date.now(), ...entry });
    void this.enqueue(
      () => nativeOffice().officeLifecycleAppend(this.filePath, record),
      '[LifecycleLog] Failed to write:',
    );
  }

  flushed(): Promise<void> {
    return this.writeQueue;
  }

  async query(opts?: {
    sessionId?: string;
    event?: LifecycleEventType;
    since?: number;
    limit?: number;
  }): Promise<LifecycleEntry[]> {
    return JSON.parse(await nativeOffice().officeLifecycleQuery(this.filePath, opts ?? {}));
  }

  trimIfNeeded(): Promise<void> {
    return this.enqueue(
      () => nativeOffice().officeLifecycleTrim(this.filePath),
      '[LifecycleLog] Trim skipped:',
    );
  }

  private enqueue(action: () => Promise<string>, errorMessage: string): Promise<void> {
    this.writeQueue = this.writeQueue.then(async () => {
      await action();
    }).catch((error) => {
      console.error(errorMessage, error);
    });
    return this.writeQueue;
  }
}

let instance: SessionLifecycleLog | null = null;

export function getLifecycleLog(filePath?: string): SessionLifecycleLog {
  return instance ??= new SessionLifecycleLog(filePath);
}

/** Shutdown must not initialize a log that the Office never used. */
export async function flushLifecycleLog(): Promise<void> {
  await instance?.flushed();
}
