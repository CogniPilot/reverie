import { nativeOffice } from './owner-auth/native-module.js';

export type AlertMode = 'ring' | 'vibrate' | 'silent';
export interface AlertLease {
  mode: AlertMode;
  until: number;
}
export type AlertState =
  | { mode: AlertMode; source: 'lease'; until: number; then: AlertMode }
  | { mode: AlertMode; source: 'preference' | 'default' };

export const MAX_ALERT_LEASE_MS = 8 * 60 * 60 * 1000;
export const DEFAULT_EMPLOYEE_ALERT_MODE: AlertMode = 'vibrate';

/** Transport for the Rust phone-mode store used by both listeners. */
export class EmployeeAlertModes {
  private readonly store: InstanceType<ReturnType<typeof nativeOffice>['OfficePhoneModes']>;

  constructor(directory: string | undefined, private readonly now: () => number = Date.now) {
    this.store = new (nativeOffice().OfficePhoneModes)(directory);
    try {
      this.reload();
    } catch (error) {
      console.error('[chatroom] phone modes could not be read; using the default until they load:', error);
    }
  }

  get held(): boolean {
    return this.store.held;
  }

  reload(): void {
    this.store.reload(this.now());
  }

  get(id: string): AlertLease | undefined {
    const status = this.effective(id, DEFAULT_EMPLOYEE_ALERT_MODE);
    return status.source === 'lease' ? { mode: status.mode, until: status.until } : undefined;
  }

  effective(id: string, fallback: AlertMode): AlertState {
    return JSON.parse(this.store.status(id, fallback, this.now())) as AlertState;
  }

  prefer(id: string, mode: AlertMode): void {
    this.store.prefer(id, mode, this.now());
  }

  set(id: string, mode: AlertMode, durationMs: number): AlertLease | undefined {
    this.store.set(id, mode, durationMs, this.now());
    return this.get(id);
  }
}
