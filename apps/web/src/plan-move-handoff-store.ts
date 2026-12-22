/** Wire adapter for the Rust ledger of handoffs typed after a plan move closed. */
import {
  nativeOffice, type NativeOwedHandoffEffect, type NativeOwedHandoffEvidence,
} from './owner-auth/native-module.js';
import type { PlanMoveOwedHandoff } from './plan-move.js';

export class PlanMoveHandoffStore {
  private readonly store;

  constructor(file: string, private readonly now: () => number = Date.now) {
    this.store = new (nativeOffice().OfficePlanMoveHandoffs)(file);
  }

  initialize(): void {
    this.store.initialize(this.now());
  }

  owed(candidates: readonly PlanMoveOwedHandoff[], employee: string, session: string) {
    return this.store.owed(candidates, employee, session, this.now()) ?? undefined;
  }

  deliver(
    candidates: readonly PlanMoveOwedHandoff[],
    request: { moveId: string; employeeId: string; sessionId: string },
    effect: (step: NativeOwedHandoffEffect) => Promise<NativeOwedHandoffEvidence>
  ) {
    return this.store.deliver(candidates, { ...request, now: this.now() }, effect);
  }
}
