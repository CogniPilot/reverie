/** Map-compatible access to native live session registrations. */
import { nativeOffice } from '../owner-auth/native-module.js';
import type { Session } from '../session.js';

export interface NativeLiveSessions {
  readonly size: number;
  get(id: string): number | null | undefined;
  register(id: string): number;
  remove(id: string): number | null | undefined;
  clear(): void;
  next(slot: number): { id: string; slot: number } | null | undefined;
}

export class LiveSessionMap implements Map<string, Session> {
  readonly [Symbol.toStringTag] = 'Map';
  private readonly records = new (nativeOffice().OfficeLiveSessions)();
  // Keep Session objects in the JavaScript heap so collection can see their
  // references back to the WebServer. Slots and their lifetime come from Rust.
  private readonly projections = new Map<number, Session>();

  get size(): number {
    return this.records.size;
  }

  get(id: string): Session | undefined {
    const slot = this.records.get(id);
    return slot == null ? undefined : this.projections.get(slot);
  }

  has(id: string): boolean {
    return this.records.get(id) != null;
  }

  set(id: string, session: Session): this {
    this.projections.set(this.records.register(id), session);
    return this;
  }

  delete(id: string): boolean {
    const slot = this.records.remove(id);
    if (slot == null) return false;
    this.projections.delete(slot);
    return true;
  }

  clear(): void {
    this.records.clear();
    this.projections.clear();
  }

  *entries(): MapIterator<[string, Session]> {
    let cursor = 0;
    for (;;) {
      const row = this.records.next(cursor);
      if (!row) return;
      cursor = row.slot;
      const session = this.projections.get(row.slot);
      if (!session) throw new Error('Live session registration has no console projection');
      yield [row.id, session];
    }
  }

  *keys(): MapIterator<string> {
    for (const [id] of this.entries()) yield id;
  }

  *values(): MapIterator<Session> {
    for (const [, session] of this.entries()) yield session;
  }

  [Symbol.iterator](): MapIterator<[string, Session]> {
    return this.entries();
  }

  forEach(callback: (session: Session, id: string, map: Map<string, Session>) => void, thisArg?: unknown): void {
    for (const [id, session] of this) callback.call(thisArg, session, id, this);
  }
}
