/**
 * @fileoverview The five-minute plan usage refresh: read every plan, then record one usage sample per plan.
 *
 * The sample is what fills the Plans page's history and burn rate. It is taken on every refresh, whatever happened
 * to the readings: a profile file that cannot be read or a provider read that never returns used to skip it, and a
 * read that never returned also left the refresh "in flight" forever, so no later refresh ran. The plan history then
 * grew only when someone opened the Plans page. Pure orchestration over injected ports; no clock of its own beyond
 * the deadline timer.
 */

/** How long one refresh waits for its readings before it records the sample anyway. */
export const PLAN_USAGE_READ_DEADLINE_MS = 90_000;

export interface PlanUsageRefreshPorts<P, R> {
  profiles(): Promise<readonly P[]>;
  read(profile: P): Promise<R>;
  /** Keep one reading as the latest for its plan. */
  keep(reading: R): void;
  /** Record one usage sample per plan (the plan service's `rows()`). */
  sample(): Promise<unknown>;
  /** One line about a refresh whose readings did not all arrive. */
  log?(line: string): void;
  deadlineMs?: number;
}

/** Reads in groups of three, as before; resolves once the sample is taken. Never rejects. */
export async function refreshPlanUsage<P, R>(ports: PlanUsageRefreshPorts<P, R>): Promise<void> {
  const deadlineMs = ports.deadlineMs ?? PLAN_USAGE_READ_DEADLINE_MS;
  let timer: NodeJS.Timeout | undefined;
  const deadline = new Promise<'deadline'>((resolve) => {
    timer = setTimeout(() => resolve('deadline'), deadlineMs);
    timer.unref?.();
  });
  const readAll = async (): Promise<'read'> => {
    const profiles = await ports.profiles();
    for (let i = 0; i < profiles.length; i += 3) {
      const readings = await Promise.all(profiles.slice(i, i + 3).map((profile) => ports.read(profile)));
      for (const reading of readings) ports.keep(reading);
    }
    return 'read';
  };
  try {
    const outcome = await Promise.race([readAll(), deadline]);
    if (outcome === 'deadline')
      ports.log?.(
        `[plans] usage readings did not all arrive within ${Math.round(deadlineMs / 1000)} s; sampling the rest`
      );
  } catch (error) {
    ports.log?.(
      `[plans] usage readings failed (${error instanceof Error ? error.message : String(error)}); sampling the rest`
    );
  } finally {
    clearTimeout(timer);
  }
  await ports.sample().catch(() => {});
}
