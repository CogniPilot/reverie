/** Recover only the owner-selected crash expert. Never hires or changes identities. */
import type { CompanyEmployee, CompanyState } from './company-types.js';
import type { SessionState } from './types.js';
import type { WakeTerminalRead } from './session.js';
import { planRebootRestore, type RebootRestoreEntry } from './reboot-restore.js';
import { nativeOffice, type RestoreWakeOutcome, type WakeObservation } from './owner-auth/native-module.js';

export type DockerWakeOutcome = 'attached' | 'stopped' | 'unconfirmed';

export interface CompanyWakeDeps {
  company(): CompanyState;
  saved(sessionId: string): SessionState | undefined;
  /** Fresh bounded native facts for every wake; viewer/PID liveness is not provider health. */
  nativeHealth?(sessionId: string): 'healthy' | 'dead' | 'unknown';
  live(sessionId: string): boolean;
  closing(sessionId: string): boolean;
  noteRunning(sessionId: string): Promise<void>;
  begin(employeeId: string, sessionId: string): { current(): boolean; finish(): void } | undefined;
  claim(employeeId: string, sessionId: string, now: number, automatic: boolean, stillCurrent?: () => boolean): Promise<boolean>;
  wake(entry: RebootRestoreEntry, allowed: () => boolean): Promise<RestoreWakeOutcome>;
  /** Exclusive explicit backend. Its refusal never invokes local/native restore. */
  dockerWake?(employee: CompanyEmployee, allowed: () => boolean): Promise<DockerWakeOutcome>;
  /** Settle once, after the last await. Only a dead command means ended.
   * Missing or revoked proof means the attachment cannot be confirmed. */
  observeTerminal?(sessionId: string): Promise<WakeTerminalRead>;
  resumeDelivery?(sessionId: string): void;
  now?(): number;
  kickoff?(employee: CompanyEmployee, allowed: () => boolean): Promise<void>;
  /** How long one pass may run before later passes stop waiting for it (WAKE_PASS_DEADLINE_MS by default). */
  deadlineMs?: number;
}

/**
 * A pass awaits Docker reads, a process start and the recovery prompt, and each of those can hang. Past this time the
 * pass is given up: its report says `wake-deadline` for the employee it was on, its permission to go on is withdrawn
 * (every step checks it, so a start that comes back late is not followed by the prompt), and the next pass or owner
 * start no longer waits for it. The step that hangs keeps that employee's lifecycle lease until it returns, so no later
 * pass starts the same employee a second time meanwhile. Ten minutes is far beyond a slow laptop attach (each Engine
 * call is bounded to 30 s) and the recovery prompt's minute of waiting for the composer together.
 */
export const WAKE_PASS_DEADLINE_MS = 10 * 60_000;
export interface CompanyWakeReport {
  awakened: string[];
  skipped: Array<{ employeeId: string; reason: string }>;
}

function wakePlan(state: CompanyState) {
  return nativeOffice().officeEmployeeWakePlan(
    state.employees.map(({ id, owner, reportsTo }) => ({ id, owner, reportsTo })),
    state.settings.map(({ owner, coordinatorEmployeeId, crashWakeEmployeeId, autoWakeEnabled }) =>
      ({ owner, coordinatorEmployeeId, crashWakeEmployeeId, autoWakeEnabled })),
  );
}

const wakeOrder = (a: CompanyEmployee, b: CompanyEmployee) => a.createdAt - b.createdAt || a.id.localeCompare(b.id);

/** The roots available for implicit selection and the roster entries with unresolved reporting lines. */
export function companyWakeOrder(state: CompanyState): { employees: CompanyEmployee[]; blocked: CompanyEmployee[] } {
  const plan = wakePlan(state);
  return {
    employees: plan.roots.map(index => state.employees[index]!).sort(wakeOrder),
    blocked: plan.blocked.map(index => state.employees[index]!),
  };
}

export class CompanyWake {
  private flight?: Promise<CompanyWakeReport>;
  constructor(private readonly deps: CompanyWakeDeps) {}

  /** A crash wake or owner start pass is running and not past its deadline: an office restart would cut it off. */
  passRunning(): string | undefined {
    return this.flight ? 'a wake pass that is running' : undefined;
  }

  /** Startup and timer passes share one flight, including all awaited process starts, until its deadline. */
  tick(): Promise<CompanyWakeReport> {
    return this.flight ?? this.fly((stillCurrent, progress) => this.run(undefined, false, stillCurrent, progress));
  }

  /** Run one pass as the flight, ended at the latest by the deadline. */
  private fly(
    work: (stillCurrent: () => boolean, progress: { employeeId?: string }) => Promise<CompanyWakeReport>
  ): Promise<CompanyWakeReport> {
    let abandoned = false;
    const progress: { employeeId?: string } = {};
    const pass = work(() => !abandoned, progress);
    let timer: ReturnType<typeof setTimeout> | undefined;
    const deadline = new Promise<CompanyWakeReport>((resolve) => {
      timer = setTimeout(() => {
        abandoned = true;
        resolve({ awakened: [], skipped: [{ employeeId: progress.employeeId ?? '', reason: 'wake-deadline' }] });
      }, this.deps.deadlineMs ?? WAKE_PASS_DEADLINE_MS);
      timer.unref?.();
    });
    // A pass given up may still settle, or fail, long after; nobody waits for it then.
    pass.catch(() => {});
    const flight = Promise.race([pass, deadline]).finally(() => clearTimeout(timer));
    this.flight = flight;
    void flight
      .finally(() => {
        if (this.flight === flight) this.flight = undefined;
      })
      .catch(() => {});
    return flight;
  }

  async wakeOne(employeeId: string, options: { explicitStart?: boolean; stillCurrent?: () => boolean } = {}): Promise<CompanyWakeReport> {
    // Owner starts queue behind an existing launch instead of dropping a click.
    // Eligibility is read again after the wait, so leaving/stopping still wins.
    if (options.explicitStart) {
      while (this.flight) await this.flight.catch(() => {});
    }
    if (this.flight) return { awakened: [], skipped: [{ employeeId, reason: 'recovery-in-progress' }] };
    const asked = options.stillCurrent ?? (() => true);
    return this.fly((current, progress) =>
      this.run(employeeId, options.explicitStart === true, () => current() && asked(), progress)
    );
  }

  private observe(sessionId: string): WakeObservation {
    if (this.deps.dockerWake) return 'docker';
    if (this.deps.nativeHealth) return this.deps.nativeHealth(sessionId);
    return this.deps.live(sessionId) ? 'local-running' : 'local-stopped';
  }

  private async run(
    manualId: string | undefined,
    explicitStart: boolean,
    stillCurrent: () => boolean,
    progress: { employeeId?: string }
  ): Promise<CompanyWakeReport> {
    const report: CompanyWakeReport = { awakened: [], skipped: [] };
    const snapshot = this.deps.company();
    const targets = (manualId
      ? snapshot.employees.filter(employee => employee.id === manualId)
      : wakePlan(snapshot).automatic.map(index => snapshot.employees[index]!)
    ).sort(wakeOrder);
    if (manualId && targets.length === 0) report.skipped.push({ employeeId: manualId, reason: 'changed-or-stopping' });
    for (const planned of targets) {
      progress.employeeId = planned.id;
      const binding = {
        id: planned.id,
        sessionId: planned.sessionId,
        owner: planned.owner,
        generation: planned.sessionGeneration,
      };
      const current = (state = this.deps.company()) =>
        state.employees.find((e) => e.id === binding.id && e.sessionId === binding.sessionId && e.owner === binding.owner &&
            e.sessionGeneration === binding.generation && !e.bindingMigration);
      const baseAllowed = () => {
        const state = this.deps.company();
        const employee = current(state);
        return (
          stillCurrent() && !!employee &&
          !employee.onVacation &&
          employee.desiredRunning !== false &&
          !this.deps.closing(employee.sessionId) &&
          (!!manualId || wakePlan(state).automatic.some(index => state.employees[index] === employee))
        );
      };
      const skip = (reason: string) => report.skipped.push({ employeeId: planned.id, reason });
      const employee = current();
      if (!employee || this.deps.closing(planned.sessionId)) {
        skip('changed-or-stopping');
        continue;
      }
      const settings = this.deps.company().settings.find((s) => s.owner === employee.owner);
      if (!manualId && settings?.autoWakeEnabled === false) {
        skip('disabled');
        continue;
      }
      if (employee.onVacation || employee.desiredRunning === false) {
        skip('not-desired');
        continue;
      }
      if (!stillCurrent()) { skip('changed-or-stopping'); continue; }
      const dispatch = new (nativeOffice().OfficeWakeDispatch)(!manualId);
      const initial = dispatch.prepare(this.observe(employee.sessionId));
      if (initial !== 'claim') {
        if (initial === 'record-running') await this.deps.noteRunning(employee.sessionId);
        else skip(initial);
        continue;
      }
      if (!baseAllowed()) {
        skip('not-desired');
        continue;
      }
      const saved = this.deps.saved(employee.sessionId);
      if (!saved || saved.id !== employee.sessionId || saved.owner !== employee.owner) {
        skip('no-owned-session-record');
        continue;
      }
      if (employee.desiredRunning !== true && (saved.pid === null || saved.pid === undefined)) {
        skip('not-previously-running');
        continue;
      }
      // Returning to the office is a fresh owner start, not crash recovery. The
      // old leave-office stop marker must not veto it. Keep the stored recipe
      // untouched and retain every ownership, capacity and in-flight stop check.
      const startState = manualId && explicitStart
        ? { ...saved, status: 'idle' as const, paneExit: undefined, respawnBlocked: false }
        : saved;
      const plan = planRebootRestore([employee.sessionId], { [employee.sessionId]: startState }, () => true, {
        allowMissingPid: employee.desiredRunning === true,
      });
      const entry = plan.restore[0];
      if (!entry && !this.deps.dockerWake) {
        skip(plan.skipped[0]?.reason ?? 'ineligible');
        continue;
      }
      // A stale saved intent must not consume the wake budget or reach
      // cleanup. Docker attaches an existing viewer through its own protocol.
      if (entry && !this.deps.dockerWake &&
          nativeOffice().officeAdmitRebootRequest(JSON.stringify(entry), { ownerCurrent: baseAllowed() }) === 'operation-unconfirmed') {
        skip('start-unconfirmed');
        continue;
      }
      const lease = this.deps.begin(employee.id, employee.sessionId);
      if (!lease) { skip('lifecycle-in-progress'); continue; }
      const allowed = () => lease.current() && baseAllowed();
      try {
        const granted = await this.deps.claim(
          employee.id, employee.sessionId, (this.deps.now ?? Date.now)(), !manualId, allowed,
        );
        // The claim may have awaited disk I/O. Take a single fresh sample and
        // let the same native dispatch select the only permitted effect.
        const currentClaim = allowed();
        const observed = granted && currentClaim ? this.observe(employee.sessionId) : undefined;
        const action = dispatch.claimed(currentClaim && allowed(), observed);
        if (action === 'record-running') {
          await this.deps.noteRunning(employee.sessionId);
          continue;
        }
        if (action !== 'attach' && action !== 'restore') {
          skip(action);
          continue;
        }
        const reply = action === 'attach'
          ? await this.deps.dockerWake!(employee, allowed)
          : await this.deps.wake(entry!, allowed);
        let outcome = dispatch.started(allowed(), reply);
        if (outcome === 'inspect') {
          const settle = await this.deps.observeTerminal?.(employee.sessionId);
          const observation = settle?.() ?? 'changed';
          outcome = dispatch.inspected(allowed(), observation);
        }
        if (outcome !== 'announce' && outcome !== 'prompt') {
          skip(outcome);
          continue;
        }
        report.awakened.push(employee.id);
        this.deps.resumeDelivery?.(employee.sessionId);
        if (outcome === 'prompt' && allowed()) {
          try {
            await this.deps.kickoff?.(employee, allowed);
          } catch {
            skip('kickoff-failed');
          }
        }
      } catch {
        skip(dispatch.interrupt());
      } finally {
        lease.finish();
      }
    }
    return report;
  }
}
