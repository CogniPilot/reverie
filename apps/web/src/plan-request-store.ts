import { resolve } from 'node:path';
import { nativeOffice } from './owner-auth/native-module.js';
import type { PlanRequestRecord } from './plan-request-data.js';

export class PlanRequestStore {
  private readonly journal;

  constructor(readonly file: string) {
    this.journal = new (nativeOffice().OfficePlanRequestJournal)(resolve(file));
  }

  async load(): Promise<PlanRequestRecord[]> {
    return JSON.parse(await this.journal.load()) as PlanRequestRecord[];
  }

  save(records: PlanRequestRecord[]): Promise<void> {
    return this.journal.save(JSON.stringify(records));
  }
}
