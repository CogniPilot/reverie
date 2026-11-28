/**
 * @fileoverview Which goal the office set for each employee.
 *
 * One small JSON file (`assignment-goals.json`, mode 0600): per employee, the goal line the office typed, the Board items
 * it named, its state and when. It is how a goal set by hand is told apart from the office's own, across office
 * restarts. Kept apart from company.json for the reason the model store is: the employee record is compared whole by
 * plan approvals and continuation digests, and an automatic goal must never fence one of those. A lost or unreadable
 * file only means the office treats a goal on screen as one it did not set, and leaves it alone.
 *
 * DATA only: it authorizes nothing. Every change goes through AssignmentGoalService.
 *
 * @module assignment-goal-store
 */
import fs from 'node:fs';
import { z } from 'zod';
import type { AssignmentGoalRecord } from './assignment-goal-policy.js';
import { writeCompanyStateFile } from './company-store.js';

const Shown = z
  .object({
    text: z.string().min(1).max(4000),
    items: z.array(z.string().min(1).max(64)).max(100),
    at: z.number().int().nonnegative().safe(),
    /** The open items and their statuses the goal stood for. */
    key: z.string().max(16_384).optional(),
  })
  .strict();
const Record_ = Shown.extend({
  state: z.enum(['typed', 'set', 'ended', 'superseded', 'cleared']),
  /** A replacement still typed: the office's goal it replaces, on screen until the replacement shows. */
  previous: Shown.optional(),
}).strict();
const File = z
  .object({
    version: z.literal(1),
    purpose: z.literal('assignment-goals-v1'),
    employees: z.record(z.string().min(1).max(100), Record_),
  })
  .strict();

const MAX_EMPLOYEES = 512;
const MAX_BYTES = 512 * 1024;

export class AssignmentGoalStore {
  #records = new Map<string, AssignmentGoalRecord>();
  #writing: Promise<void> = Promise.resolve();

  constructor(private readonly file: string | undefined) {
    this.#records = this.load();
  }

  private load(): Map<string, AssignmentGoalRecord> {
    if (!this.file) return new Map();
    try {
      const stat = fs.statSync(this.file);
      if (!stat.isFile() || stat.size > MAX_BYTES) return new Map();
      const parsed = File.parse(JSON.parse(fs.readFileSync(this.file, 'utf8')));
      return new Map(Object.entries(parsed.employees).slice(0, MAX_EMPLOYEES));
    } catch {
      return new Map();
    }
  }

  get(employeeId: string): AssignmentGoalRecord | undefined {
    const record = this.#records.get(employeeId);
    return record && structuredClone(record);
  }

  /** Replace one employee's record and write the file. */
  set(employeeId: string, record: AssignmentGoalRecord): Promise<void> {
    this.#records.set(employeeId, Record_.parse(record));
    return this.save();
  }

  /** Remove one employee's record and write the file. */
  delete(employeeId: string): Promise<void> {
    if (!this.#records.delete(employeeId)) return Promise.resolve();
    return this.save();
  }

  /** Serialized whole-file writes; a failed write is reported to the caller. */
  private save(): Promise<void> {
    if (!this.file) return Promise.resolve();
    const file = this.file;
    const body = JSON.stringify(
      File.parse({
        version: 1,
        purpose: 'assignment-goals-v1',
        employees: Object.fromEntries([...this.#records].slice(0, MAX_EMPLOYEES)),
      })
    );
    const write = this.#writing.then(() => writeCompanyStateFile(file, body));
    this.#writing = write.catch(() => {});
    return write;
  }
}
