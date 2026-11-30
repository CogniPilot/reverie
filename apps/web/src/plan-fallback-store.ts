/**
 * @fileoverview What the plan fallback remembers between office restarts (`plan-fallback.json`).
 *
 * Per employee the office moved off their own plan: that plan (the one to move them back to) and the plan it moved
 * them to. The automatic move in flight, so a restart in the middle of one neither forgets it nor starts a second.
 * Per plan that cannot be used: why, since when, and when the owner was last told. It is DATA for pacing and for
 * the move back only. It never authorizes a move: each one is requested again through the plan move service, with
 * its own checks, from a fresh look. A lost or unreadable file only loses the way back and the pacing.
 */
import fs from 'node:fs';
import { dirname } from 'node:path';
import { z } from 'zod';

const time = z.number().int().nonnegative().safe();
const id = z.string().min(1).max(100);
const label = z.string().min(1).max(100);

const Placement = z
  .object({
    /** The employee's own plan, before the office first moved them. */
    originalAccountId: id,
    originalLabel: label,
    /** The plan the office moved them to last. */
    movedTo: id,
    movedToLabel: label,
    movedAt: time,
    /**
     * Why they were moved: their own plan could not be used (absent, as in records before this field), it was at its
     * limit, or it was on course to run out before its reset (`rebalance`).
     */
    cause: z.enum(['limit', 'rebalance']).optional(),
    /** For a move ahead of a limit: the plan they were moved off, whose rate still counts them for a while. */
    movedFrom: id.optional(),
  })
  .strict();

const InFlight = z
  .object({
    moveId: id,
    employeeId: id,
    owner: z.string().max(200).optional(),
    /**
     * `away`: off a plan that cannot be used. `limit`: off a plan at its usage limit. `rebalance`: off a plan on
     * course to run out before its reset. `back`: to the employee's own plan. `choice`: an appointed caller's.
     */
    kind: z.enum(['away', 'limit', 'rebalance', 'back', 'choice']),
    /** Who asked, for the audit and the office room: `office supervisor`, or the appointed caller's name. */
    actor: z.string().min(1).max(100),
    fromAccount: id,
    fromLabel: label,
    toAccount: id,
    toLabel: label,
    originalAccountId: id,
    originalLabel: label,
    reason: z.string().max(300),
    at: time,
  })
  .strict();

const Mark = z
  .object({
    kind: z.enum(['signed-out', 'refused']),
    reason: z.string().max(300),
    since: time,
    lastAt: time,
    /** How often the plan was found unusable again within a day of being taken as usable. */
    strikes: z.number().int().min(0).max(100),
    clearedAt: time.optional(),
  })
  .strict();

const Notice = z.object({ since: time, at: time }).strict();

const File = z
  .object({
    version: z.literal(1),
    purpose: z.literal('plan-fallback-v1'),
    placements: z.record(id, Placement),
    inFlight: InFlight.optional(),
    marks: z.record(id, Mark),
    failed: z.record(id, z.record(id, time)),
    lastMoveAt: z.record(id, time),
    notices: z.record(id, Notice),
    extraUsage: z.record(id, time),
    /** The moves requested here, by id, with when (eight days): any other move of an employee was someone's choice. */
    ownMoves: z.record(z.string().min(1).max(100), time).optional(),
  })
  .strict();

export type PlanFallbackPlacement = z.infer<typeof Placement>;
export type PlanFallbackInFlight = z.infer<typeof InFlight>;
export type PlanFallbackMark = z.infer<typeof Mark>;
export type PlanFallbackState = Omit<z.infer<typeof File>, 'version' | 'purpose'>;

const MAX_BYTES = 1024 * 1024;

export function emptyPlanFallbackState(): PlanFallbackState {
  return { placements: {}, marks: {}, failed: {}, lastMoveAt: {}, notices: {}, extraUsage: {} };
}

export class PlanFallbackStore {
  #writing: Promise<void> = Promise.resolve();
  constructor(private readonly file: string) {}

  /** The remembered state. An absent, oversized or malformed file reads as nothing remembered. */
  load(): PlanFallbackState {
    try {
      const stat = fs.statSync(this.file);
      if (!stat.isFile() || stat.size > MAX_BYTES) return emptyPlanFallbackState();
      const { version: _v, purpose: _p, ...state } = File.parse(JSON.parse(fs.readFileSync(this.file, 'utf8')));
      return state;
    } catch {
      return emptyPlanFallbackState();
    }
  }

  /** Replace the file. Writes are serialized; a failed write is reported to the caller and never thrown later. */
  save(state: PlanFallbackState): Promise<void> {
    const body = JSON.stringify(File.parse({ version: 1, purpose: 'plan-fallback-v1', ...state }));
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
