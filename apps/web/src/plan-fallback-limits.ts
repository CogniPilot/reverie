/**
 * @fileoverview What the plan fallback (plan-fallback.ts) knows of plans at their usage limit, from one pass to the
 * next. Rust classifies the plans at their limits from provider readings and
 * parsed terminal notices. The supervisor retains the observation times,
 * consecutive move refusals and the reports used by escalations.
 *
 * It is memory only. After an office restart the next looks find it all again within a minute or two; the owner's
 * one line per limit is keyed by the limit's reset time in `plan-fallback.json`, so a restart does not say it again.
 */
import { z } from 'zod';
import type { SupervisorReport } from './employee-supervisor.js';
import { nativeRequest } from './native-request.js';
import type { FallbackPlan, PlanFallbackPolicy } from './plan-fallback-policy.js';
import {
  PLAN_LIMIT_POLICY,
  readAccountLimit,
  type PlanExhaustion,
  type PlanLimitPolicy,
  type ScreenLimit,
} from './plan-limit-policy.js';
import { handlerPath } from './rust-routes/config.js';

/** The code of the report an escalation reads for an employee left on a plan at its limit. */
export const PLAN_LIMIT_NO_MOVE = 'PLAN_LIMIT_NO_MOVE';

type LimitRow = Pick<FallbackPlan, 'id' | 'fiveHour' | 'weekly' | 'fiveHourResetAt' | 'weeklyResetAt'>;
type ScreenObservation = { readonly accountId: string; readonly limit: ScreenLimit; readonly at: number };
type LimitPolicy = Pick<PlanFallbackPolicy, 'roomFiveHour' | 'roomWeekly'> &
  Pick<PlanLimitPolicy, 'nearResetMs' | 'screenLimitMs'>;

const limitReceipt = z.object({
  limits: z.array(z.tuple([z.string(), z.object({
    window: z.enum(['weekly', 'five-hour', 'unnamed']),
    resetAt: z.number().nullable(),
    source: z.enum(['reading', 'screen']),
  })])),
  expiredScreens: z.array(z.number().int().nonnegative()),
});

export async function assessPlanLimits(
  rows: readonly LimitRow[],
  screens: readonly ScreenObservation[],
  now: number,
  policy: LimitPolicy
) {
  if (!rows.length && !screens.length) return { limits: [], expiredScreens: [] };
  const observations = rows.map(({ id, fiveHour, weekly, fiveHourResetAt, weeklyResetAt }) =>
    ({ id, fiveHour, weekly, fiveHourResetAt, weeklyResetAt }));
  const raw = await nativeRequest(handlerPath(process.env), ['--plan-limits'],
    JSON.stringify({ rows: observations, screens, now, policy }), 4 * 1024 * 1024);
  const receipt = limitReceipt.parse(JSON.parse(raw));
  if (receipt.expiredScreens.some((index) => index >= screens.length))
    throw Error('The native limit assessment did not match the terminal observations');
  return receipt;
}

/** One employee, as a report for the escalations names them. */
export interface LimitReportEmployee {
  readonly id: string;
  readonly sessionId: string;
  readonly sessionGeneration: number;
}

export class PlanLimits {
  readonly #screens = new Map<string, ScreenObservation>();
  #limits = new Map<string, PlanExhaustion>();
  readonly #since = new Map<string, number>();
  readonly #refused = new Map<string, number>();
  readonly #reports = new Map<string, SupervisorReport>();

  constructor(
    private readonly fallback: Pick<PlanFallbackPolicy, 'roomFiveHour' | 'roomWeekly'>,
    readonly policy: PlanLimitPolicy = PLAN_LIMIT_POLICY
  ) {}

  /**
   * One look at the screen of an agent that is not in a turn. A screen that shows no account-wide limit ends what an
   * earlier look saw; one that could not be read keeps it.
   */
  observe(employeeId: string, accountId: string, screen: string | null, now: number): void {
    const limit = readAccountLimit(screen, now);
    if (limit) this.#screens.set(employeeId, { accountId, limit, at: now });
    else if (screen !== null) this.#screens.delete(employeeId);
  }

  /** The agent is in a turn, or no longer watched: whatever its screen showed before says nothing now. */
  forget(employeeId: string): void {
    this.#screens.delete(employeeId);
  }

  /** The plans at their limit now, from their readings and from the screens seen within `screenLimitMs`. */
  async update(rows: readonly LimitRow[], now: number): Promise<void> {
    const { nearResetMs, screenLimitMs } = this.policy;
    const { roomFiveHour, roomWeekly } = this.fallback;
    const screens = [...this.#screens];
    const receipt = await assessPlanLimits(rows, screens.map(([, observation]) => observation), now, {
      nearResetMs, screenLimitMs, roomFiveHour, roomWeekly,
    });
    const next = new Map<string, PlanExhaustion>(receipt.limits);
    for (const index of receipt.expiredScreens) {
      const [employeeId, observation] = screens[index];
      if (this.#screens.get(employeeId) === observation) this.#screens.delete(employeeId);
    }
    for (const id of this.#since.keys()) if (!next.has(id)) this.#since.delete(id);
    for (const id of next.keys()) if (!this.#since.has(id)) this.#since.set(id, now);
    this.#limits = next;
  }

  of(accountId: string): PlanExhaustion | undefined {
    return this.#limits.get(accountId);
  }

  /** When this pass's run of looks first found the plan at its limit. */
  since(accountId: string): number | undefined {
    return this.#since.get(accountId);
  }

  entries(): IterableIterator<[string, PlanExhaustion]> {
    return this.#limits.entries();
  }

  /** A limit move request of this employee was refused; how many in a row now. */
  noteRefused(employeeId: string): number {
    const count = (this.#refused.get(employeeId) ?? 0) + 1;
    this.#refused.set(employeeId, count);
    return count;
  }

  refused(employeeId: string): number {
    return this.#refused.get(employeeId) ?? 0;
  }

  clearRefused(employeeId: string): void {
    this.#refused.delete(employeeId);
  }

  /**
   * What the escalations read for one employee on a plan at its limit (`PlanFallback.escalationReports`). `stuck`:
   * the office's own move cannot be made or keeps failing, so an agent is asked (`needsHuman`). Otherwise the office
   * is moving them or only the owner can add room: `move-in-progress`, which never escalates and keeps the employee
   * from being asked to help while their own plan cannot serve them.
   */
  report(
    employee: LimitReportEmployee,
    input: { readonly stuck: boolean; readonly sentence: string; readonly since: number; readonly now: number }
  ): void {
    this.#reports.set(employee.id, {
      employeeId: employee.id,
      sessionId: employee.sessionId,
      sessionGeneration: employee.sessionGeneration,
      condition: input.stuck ? 'unknown' : 'move-in-progress',
      code: PLAN_LIMIT_NO_MOVE,
      sentence: input.sentence,
      since: input.since,
      checkedAt: input.now,
      ...(input.stuck
        ? {
            needsHuman:
              'Choose a plan with room for them among the plans the office has signed in, and move them there ' +
              "through the escalation; the office's fixed rule found none it may move them to, or its move failed.",
          }
        : {}),
    });
  }

  clearReports(): void {
    this.#reports.clear();
  }

  reports(employeeIds: ReadonlySet<string>): SupervisorReport[] {
    return [...this.#reports.values()].filter((row) => employeeIds.has(row.employeeId));
  }
}

/**
 * The supervisor's reports as the escalations read them, with each employee on a plan at its limit reported as the
 * plan fallback sees them (`PlanLimits.report`) where the supervisor found the laptop healthy. A laptop problem the
 * supervisor found is kept: it is repaired, or escalated, first.
 */
export function withPlanLimitReports(
  supervisor: readonly SupervisorReport[],
  limits: readonly SupervisorReport[]
): SupervisorReport[] {
  const byEmployee = new Map(limits.map((row) => [row.employeeId, row]));
  const merged = supervisor.map((row) =>
    row.condition === 'healthy' && byEmployee.has(row.employeeId) ? byEmployee.get(row.employeeId)! : row
  );
  const seen = new Set(supervisor.map((row) => row.employeeId));
  return [...merged, ...limits.filter((row) => !seen.has(row.employeeId))];
}
