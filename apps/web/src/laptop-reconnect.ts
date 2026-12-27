/** Reconnect durable laptops after replacing the disposable website container. */
import type { CompanyEmployee } from './company-types.js';
import { employeeStartupOrder } from './employee-startup-order.js';
import type { SessionState } from './types.js';
import { planRebootRestore, type RebootRestoreEntry } from './reboot-restore.js';
import { rebootRestoreRegistry } from './web/reboot-restore-registry.js';

export interface LaptopReconnectDeps {
  inventory(): Promise<Record<string, unknown>>;
  employees(): CompanyEmployee[];
  current(id: string, owner: string | undefined): CompanyEmployee | undefined;
  saved(id: string): SessionState | undefined;
  live(id: string): boolean;
  /** Must enforce attach-only at the host broker, including races after inventory. */
  restore(entry: RebootRestoreEntry, allowed: () => boolean): Promise<boolean>;
}

function observe(employee: CompanyEmployee) {
  return {
    id: employee.id, owner: employee.owner, sessionId: employee.sessionId,
    sessionGeneration: employee.sessionGeneration, desiredRunning: employee.desiredRunning === true,
    onVacation: employee.onVacation, bindingMigration: !!employee.bindingMigration, dockerBinding: !!employee.dockerBinding,
  };
}

export type LaptopBinding = ReturnType<typeof observe>;

export async function reattachLaptops(deps: LaptopReconnectDeps): Promise<{ connected: string[]; failed: string[] }> {
  const report = { connected: [] as string[], failed: [] as string[] };
  const bindings = employeeStartupOrder(deps.employees()).map(observe);
  const inventory = await deps.inventory();
  for (const attempt of rebootRestoreRegistry.laptopAttachments(bindings, inventory.runningSessionIds)) {
    const sessionId = attempt.sessionId;
    const owner = attempt.owner ?? undefined;
    const current = () => {
      const employee = deps.current(sessionId, owner);
      return employee && observe(employee);
    };
    const allowed = () => attempt.current(current());
    try {
      if (!allowed() || deps.live(sessionId)) continue;
      const saved = deps.saved(sessionId);
      if (!saved || saved.owner !== owner) continue;
      const entry = planRebootRestore([sessionId], { [sessionId]: saved }, () => true, { allowMissingPid: true }).restore[0];
      if (!entry) continue;
      if (await deps.restore(entry, allowed) && rebootRestoreRegistry.laptopConnected(attempt, current()))
        report.connected.push(sessionId);
      else report.failed.push(sessionId);
    } catch { report.failed.push(sessionId); }
  }
  return report;
}
