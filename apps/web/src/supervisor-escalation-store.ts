/**
 * @fileoverview The office's record of its escalations (supervisor-escalation-policy.ts), kept across restarts.
 *
 * One small JSON file. An open escalation keeps its grant across an office restart: the grant names the one agent
 * binding it was given to and is checked against the live binding on every use, so a restart neither widens nor
 * renews it. A lost or unreadable file reads as no escalation at all, which grants nothing.
 */
import fs from 'node:fs';
import { dirname } from 'node:path';
import { z } from 'zod';
import {
  ESCALATION_POLICY,
  EMPTY_ESCALATION_STATE,
  type EscalationState,
  type SupervisorEscalation,
} from './supervisor-escalation-policy.js';

const time = z.number().int().nonnegative().safe();
const id = z.string().min(1).max(100);
const phrase = (max: number) => z.string().max(max);
const Binding = { employeeId: id, sessionId: id, sessionGeneration: z.number().int().positive().safe() };
const Step = z
  .object({ at: time, kind: phrase(60), outcome: phrase(40).optional(), detail: phrase(400).optional() })
  .strict();
const Better = z.object({ label: phrase(100), url: phrase(300), reason: phrase(400) }).strict();
const Escalation = z
  .object({
    id,
    owner: z.string().max(100).optional(),
    employeeId: id,
    employeeName: phrase(100),
    sessionId: id,
    sessionGeneration: z.number().int().positive().safe(),
    fingerprint: phrase(200),
    condition: z.string().max(40),
    code: phrase(120).optional(),
    sentence: phrase(2000),
    trigger: z.enum(['needs-human', 'stood', 'failed-steps']),
    openedAt: time,
    deadlineAt: time,
    fixer: z.object({ ...Binding, name: phrase(100) }).strict(),
    briefedAt: time.optional(),
    grant: z
      .object({
        id,
        permissions: z.array(z.enum(['recoverEmployees', 'manageModels', 'movePlan', 'input', 'rebuild'])).max(8),
        revokedAt: time.optional(),
      })
      .strict(),
    healthySince: time.optional(),
    planMove: z
      .object({ at: time, accountId: id, moveId: id.optional(), queuedBehind: phrase(100).optional() })
      .strict()
      .optional(),
    planChoice: z
      .object({
        at: time,
        accountId: id,
        label: phrase(100),
        reason: phrase(400),
        better: Better.optional(),
        ownerTold: z.literal(true).optional(),
      })
      .strict()
      .optional(),
    before: z.array(Step).max(8),
    steps: z.array(Step).max(ESCALATION_POLICY.maxSteps),
    closedAt: time.optional(),
    outcome: z
      .enum(['fixed', 'needs-owner', 'recovered', 'timed-out', 'fixer-lost', 'withdrawn', 'switched-off'])
      .optional(),
    reason: phrase(400).optional(),
  })
  .strict();
// Discard obsolete channel references at the storage boundary without losing grants or cooldowns.
const StoredEscalation = Escalation.extend({ roomId: id.optional() }).transform(({ roomId: _removed, ...row }) => row);
const File = z
  .object({
    version: z.literal(1),
    purpose: z.literal('supervisor-escalations-v1'),
    escalations: z.array(StoredEscalation).max(ESCALATION_POLICY.maxClosed + ESCALATION_POLICY.maxOpen),
    cooldowns: z
      .array(z.object({ employeeId: id, fingerprint: phrase(200), until: time, fixerId: id.optional() }).strict())
      .max(512),
    streaks: z.record(
      id,
      z
        .object({
          fingerprint: phrase(200),
          count: z.number().int().min(0).max(1000),
          lastAt: time,
          steps: z.array(Step).max(8),
        })
        .strict()
    ),
    planNotices: z.record(phrase(100), time),
  })
  .strict();
const MAX_BYTES = 1024 * 1024;

export class SupervisorEscalationStore {
  #writing: Promise<void> = Promise.resolve();
  constructor(private readonly file: string) {}

  /** The record. An absent, oversized or malformed file reads as empty: no escalation, so no grant. */
  load(): EscalationState {
    try {
      const stat = fs.statSync(this.file);
      if (!stat.isFile() || stat.size > MAX_BYTES) return EMPTY_ESCALATION_STATE;
      const parsed = File.parse(JSON.parse(fs.readFileSync(this.file, 'utf8')));
      return {
        escalations: parsed.escalations as SupervisorEscalation[],
        cooldowns: parsed.cooldowns,
        streaks: parsed.streaks,
        planNotices: parsed.planNotices,
      };
    } catch {
      return EMPTY_ESCALATION_STATE;
    }
  }

  /** Replace the file. Writes are serialized; a failed write is reported to the caller and never thrown later. */
  save(state: EscalationState): Promise<void> {
    const body = JSON.stringify(File.parse({ version: 1, purpose: 'supervisor-escalations-v1', ...state }));
    const write = this.#writing.then(async () => {
      const temporary = `${this.file}.${process.pid}.tmp`;
      await fs.promises.mkdir(dirname(this.file), { recursive: true });
      await fs.promises.writeFile(temporary, body, { mode: 0o600 });
      await fs.promises.rename(temporary, this.file);
    });
    this.#writing = write.catch(() => {});
    return write;
  }
}
