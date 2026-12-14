/** Application adapter for the native pending delivery ledger. */
import { nativeOffice } from './owner-auth/native-module.js';

export interface PendingDelivery {
  id: string;
  sessionId: string;
  roomId: string;
  messageId: string;
  passive: boolean;
  at: number;
  state: 'queued' | 'uncertain';
}

export type NativePendingDeliveries = Pick<
  PendingDeliveryStore,
  'list' | 'add' | 'state' | 'remove' | 'acknowledge' | 'forget' | 'probe' | 'close'
> & { quarantined?: string | null };

export class PendingDeliveryStore {
  private constructor(private readonly store: NativePendingDeliveries) {}

  static open(file: string): PendingDeliveryStore {
    return new PendingDeliveryStore(nativeOffice().OfficePendingDeliveries.open(file, false));
  }

  static openRecoverable(file: string): { store: PendingDeliveryStore; quarantined?: string } {
    const store = nativeOffice().OfficePendingDeliveries.open(file, true);
    return { store: new PendingDeliveryStore(store), quarantined: store.quarantined ?? undefined };
  }

  list(): PendingDelivery[] {
    return this.store.list();
  }

  add(entry: PendingDelivery): void {
    this.store.add(entry);
  }

  state(ids: string[], state: PendingDelivery['state']): void {
    this.store.state(ids, state);
  }

  remove(ids: string[]): void {
    this.store.remove(ids);
  }

  acknowledge(sessionId: string, roomId: string, messageIds: string[]): void {
    this.store.acknowledge(sessionId, roomId, messageIds);
  }

  forget(sessionId?: string, roomId?: string, messageId?: string): void {
    this.store.forget(sessionId, roomId, messageId);
  }

  probe(): void {
    this.store.probe();
  }

  close(): void {
    this.store.close();
  }
}
