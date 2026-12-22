/** Node adapter for the Rust assignment-goal store. */
import type { AssignmentGoalRecord } from './assignment-goal-policy.js';
import { nativeOffice } from './owner-auth/native-module.js';

export class AssignmentGoalStore {
  private readonly native;

  constructor(root: string | undefined) {
    this.native = new (nativeOffice().OfficeAssignmentGoals)(root);
  }

  get(employeeId: string): AssignmentGoalRecord | undefined {
    const record = this.native.get(employeeId);
    return record == null ? undefined : (JSON.parse(record) as AssignmentGoalRecord);
  }

  async set(employeeId: string, record: AssignmentGoalRecord): Promise<void> {
    this.native.update(employeeId, JSON.stringify(record));
  }

  async delete(employeeId: string): Promise<void> {
    this.native.update(employeeId);
  }
}
