/**
 * @fileoverview The office's escalations: the driver of supervisor-escalation-policy.ts.
 *
 * After every pass of the office supervisor it reads each employee's report and keeps a short record per employee
 * of the steps that came back refused or failed. It then:
 *
 * - follows every open escalation: its healthy clock, and whether it closes (recovered, timed out, the agent asked
 *   gone, the employee stopped by the owner, the setting switched off). Closing revokes the grant at once;
 * - opens at most `maxOpen` escalations across the office, one per employee, for a problem that the policy says has
 *   outlasted the fixed rules, and not again for the same problem within its cooldown. For each it chooses the agent
 *   to ask and sends a private pointer to the access-controlled brief.
 *
 * The agent acts through the owner workflows the product already has. Where a route admits an employee by an
 * owner-granted permission (`recoverEmployees`, `manageModels`, a plan move), `permits` lets the one agent of an
 * open escalation through for its one employee, and nothing more (CompanyService.employeeAction and the plan-move
 * requester ask it). What no route lets an agent do today is offered here, narrowed to the escalation: typing one
 * of two keys (`input`), the supervisor's own rebuild step under its own bounds (`rebuild`), recording a choice of
 * plan (`choosePlan`), and the agent's report (`close`). Every escalation, grant, use of the grant, action and
 * outcome is in the audit log as `office supervisor` and on the escalation itself, which `GET /api/company` shows
 * on the employee.
 */
import type { SupervisorActionResult, SupervisorAuditEntry, SupervisorReport } from './employee-supervisor.js';
import { OWNER_DECISION_SCREEN } from './employee-supervisor-policy.js';
import { sameCopyStep, type CrossAccountCopyDecision } from './cross-account-decision.js';
import type { PlanMoveActor } from './plan-fallback.js';
import { limitPromptSurface, paneRefusesCommand } from './employee-model-policy.js';
import { MOVE_IN_FLIGHT } from './plan-fallback-policy.js';
import { nativeOffice, type NativeCrossAccountCopyStep } from './owner-auth/native-module.js';
import {
  agentDid,
  barredFixers,
  betterPlanNotice,
  checkPlanChoice,
  chooseFixer,
  cooldownAfter,
  EMPLOYEE_FLOOR,
  employeeFloorAfter,
  escalationBrief,
  escalationClosing,
  escalationFingerprint,
  escalationPermits,
  escalationRefusal,
  escalationTrigger,
  moveQueuedNotice,
  moveSlotFreeNotice,
  needsOwnerNotice,
  nextStreak,
  noEffectNotice,
  notTheOwners,
  officeSettles,
  redact,
  trackHealthy,
  ESCALATION_GRANT,
  ESCALATION_POLICY,
  type EscalationBinding,
  type EscalationKey,
  type EscalationOutcome,
  type EscalationPermission,
  type EscalationPlan,
  type EscalationPolicy,
  type EscalationState,
  type EscalationStep,
  type FixerCandidate,
  type PlanChoiceInput,
  type SupervisorEscalation,
} from './supervisor-escalation-policy.js';

/** One employee as the escalations need it, read now. */
export interface EscalationEmployee extends EscalationBinding {
  readonly name: string;
  readonly owner?: string;
  readonly desiredRunning?: boolean;
  readonly onVacation: boolean;
  readonly bindingMigration: boolean;
  /** The model the agent runs now, where known. */
  readonly model?: string;
  /** On a subscription plan, not a paid endpoint. */
  readonly subscription: boolean;
  /** The plan the employee runs on, where it is one. */
  readonly planAccountId?: string;
  /** Its harness (claude, codex …), where known. */
  readonly harness?: string;
}
/** The owner's standing choices about escalations. */
export interface EscalationSettings {
  /** `supervisorEscalation` (absent means on), and the supervisor itself on. */
  readonly enabled: boolean;
  /** `supervisorEscalationEmployeeId`: the employee to ask first. */
  readonly employeeId?: string;
  /** `supervisorEscalationModel`: only agents on this model are asked. */
  readonly model?: string;
}
export interface EscalationInputResult {
  readonly outcome: 'done' | 'refused' | 'busy';
  readonly detail?: string;
}

interface CopyOffer {
  readonly id: string;
  readonly step: NativeCrossAccountCopyStep;
  phase: 'ready' | 'issuing' | 'spent';
}

interface HeldCopyDecision {
  readonly grantId: string;
  readonly scope: CrossAccountCopyDecision;
  offer?: CopyOffer;
}

interface CopyDecisionView {
  readonly decisionId: string;
  readonly prompt: string;
  readonly choice: 'copy';
}

type CopyDecisionResult = EscalationInputResult | { readonly outcome: 'unconfirmed'; readonly detail: string };
export type EscalationPlanRow = Omit<EscalationPlan, 'current'>;
/** How a plan move the agent asked for was taken: begun (`moveId`), or `queued` behind another move of the office. */
export interface EscalationPlanMoveResult {
  readonly phase: string;
  readonly moveId?: string;
  readonly queued?: true;
  /** For a queued move: what it waits for and what happens next, in words for the agent. */
  readonly detail?: string;
}

export interface SupervisorEscalationPorts {
  now(): number;
  /** The office is ready and its supervisor has looked at everyone at least once. */
  ready(): boolean;
  settings(owner: string | undefined): EscalationSettings;
  employees(): readonly EscalationEmployee[];
  /** The supervisor's latest reports for one owner. */
  reports(owner: string | undefined): readonly SupervisorReport[];
  /** The office terminal shows this session's agent between turns. */
  idle(sessionId: string): boolean;
  /** The plans the office has, as the plan fallback reads them (`PlanFallback.planView`). */
  plans(): Promise<readonly EscalationPlanRow[]>;
  /**
   * A plan move through the plan fallback's one entry (`PlanFallback.requestPlanMove`): its checks of the employee
   * and the target, its rule of one move in flight, and the move service with the agent's own executor.
   */
  movePlan(
    input: { readonly employeeId: string; readonly toAccount: string; readonly reason: string },
    actor: PlanMoveActor
  ): Promise<{ readonly id: string; readonly phase: string }>;
  /** The id of the move the plan fallback has in flight, if any. */
  moveInFlight(): string | undefined;
  /** A private system notice to the assigned agent. */
  notice(owner: string | undefined, sessionId: string, text: string): void;
  /**
   * One message in the owner's office room. `from`: the agent whose words it carries, who is shown as its sender;
   * without it the message is the office supervisor's own.
   */
  tellOwner(
    owner: string | undefined,
    text: string,
    from?: { readonly employeeId: string; readonly sessionId: string; readonly name: string }
  ): void;
  /** The supervisor's own rebuild step for this employee (`EmployeeSupervisor.requestRebuild`). */
  rebuild(employeeId: string): Promise<SupervisorActionResult>;
  /** Type one key into this session's terminal (`typeEscalationKey`). */
  input(sessionId: string, key: EscalationKey, current: () => boolean): Promise<EscalationInputResult>;
  captureCopyDecision?(sessionId: string): CrossAccountCopyDecision | undefined;
  newId(): string;
  load(): EscalationState;
  save(state: EscalationState): Promise<void>;
  audit(entry: SupervisorAuditEntry): void;
  log(line: string): void;
}

/** A refusal of an escalation route, with a stable code. */
export class EscalationError extends Error {
  constructor(
    readonly code: string,
    readonly status: number,
    message: string
  ) {
    super(message);
    this.name = 'EscalationError';
  }
}

/** Who calls an escalation route: the verified owner, or an agent proved by its laptop identity. */
export type EscalationCaller =
  | { readonly kind: 'owner'; readonly owner?: string }
  | { readonly kind: 'agent'; readonly owner?: string; readonly binding: EscalationBinding };

/** What `GET /api/company` shows of an escalation. No brief, no secrets. */
export interface EscalationView {
  readonly id: string;
  readonly state: 'open' | 'closed';
  readonly trigger: SupervisorEscalation['trigger'];
  readonly condition: string;
  readonly code?: string;
  readonly openedAt: number;
  readonly deadlineAt: number;
  readonly fixer: { readonly employeeId: string; readonly name: string };
  readonly grant: { readonly permissions: readonly EscalationPermission[]; readonly revokedAt?: number };
  readonly planChoice?: SupervisorEscalation['planChoice'];
  readonly steps: readonly EscalationStep[];
  readonly closedAt?: number;
  readonly outcome?: EscalationOutcome;
  readonly reason?: string;
}

/** How long a closed escalation is still shown on the employee. */
const SHOWN_CLOSED_MS = 24 * 60 * 60_000;
/** One use of one permission is recorded at most this often. */
const GRANT_USE_MS = 60_000;
/** How long an employee nobody could be asked for is logged again at the earliest. */
const UNSTAFFED_LOG_MS = 60 * 60_000;

const inOffice = (row: EscalationEmployee | undefined): boolean =>
  !!row && row.desiredRunning === true && !row.onVacation && !row.bindingMigration;
const sameBinding = (a: EscalationBinding, b: EscalationBinding | undefined): boolean =>
  !!b && a.employeeId === b.employeeId && a.sessionId === b.sessionId && a.sessionGeneration === b.sessionGeneration;

export class SupervisorEscalations {
  #state: EscalationState;
  #plans: readonly EscalationPlanRow[] = [];
  readonly #grantUses = new Map<string, number>();
  readonly #unstaffed = new Map<string, number>();
  readonly #healthySince = new Map<string, number>();
  readonly #copyDecisions = new Map<string, HeldCopyDecision>();
  /** Escalations whose own plan move request is being made right now. */
  readonly #requesting = new Set<string>();
  /** Keys being typed into a terminal right now. */
  #typing = 0;
  #flight?: Promise<void>;
  #dirty = false;

  constructor(
    private readonly ports: SupervisorEscalationPorts,
    private readonly policy: EscalationPolicy = ESCALATION_POLICY
  ) {
    this.#state = ports.load();
  }

  /** One look at every employee. A look that is still running is joined. Never rejects. */
  tick(): Promise<void> {
    if (this.#flight) return this.#flight;
    const flight = this.#pass()
      .catch((error: unknown) => this.ports.log(`[escalation] pass failed: ${describe(error)}`))
      .finally(() => {
        if (this.#flight === flight) this.#flight = undefined;
      });
    this.#flight = flight;
    return flight;
  }

  async #pass(): Promise<void> {
    if (!this.ports.ready()) return;
    await this.#readPlans();
    const now = this.ports.now();
    const employees = this.ports.employees();
    const reports = this.#currentReports(employees);
    this.#noteReports(employees, reports, now);
    for (const escalation of this.#open()) this.#follow(escalation, employees, reports, now);
    for (const escalation of this.#open()) if (escalation.briefedAt === undefined) this.#brief(escalation);
    for (const escalation of this.#open()) this.#releaseQueuedMove(escalation);
    this.#openNew(employees, reports, now);
    this.#prune(now);
    await this.#persist();
  }

  /**
   * A plan move that waited behind another move of the office: once the office has no move in flight, the agent is
   * told privately, once, to ask for it again. The move itself stays the agent's own request, so that the move
   * service captures the agent's laptop identity as for any move it asks for.
   */
  #releaseQueuedMove(escalation: SupervisorEscalation): void {
    const queued = escalation.planMove;
    if (queued?.queuedBehind === undefined || this.ports.moveInFlight() !== undefined) return;
    try {
      this.ports.notice(escalation.owner, escalation.fixer.sessionId, moveSlotFreeNotice(escalation, queued.accountId));
    } catch (error) {
      this.ports.log(`[escalation] ${escalation.employeeName}: the agent could not be told: ${describe(error)}`);
      return;
    }
    const { planMove: _queued, ...without } = escalation;
    this.#replace(this.#step(without, { kind: 'plan-move', outcome: 'slot-free', detail: queued.accountId }));
  }

  async #readPlans(): Promise<void> {
    try {
      this.#plans = await this.ports.plans();
    } catch (error) {
      this.ports.log(`[escalation] the plans could not be read: ${describe(error)}`);
    }
  }

  /** Each employee's report, only where it was read for the binding the employee has now. */
  #currentReports(employees: readonly EscalationEmployee[]): Map<string, SupervisorReport> {
    const reports = new Map<string, SupervisorReport>();
    for (const owner of new Set(employees.map((row) => row.owner)))
      for (const report of this.ports.reports(owner)) {
        const employee = employees.find((row) => row.employeeId === report.employeeId);
        if (employee && sameBinding(employee, { ...report })) reports.set(report.employeeId, report);
      }
    return reports;
  }

  #noteReports(employees: readonly EscalationEmployee[], reports: Map<string, SupervisorReport>, now: number): void {
    const streaks = { ...this.#state.streaks };
    for (const employee of employees) {
      const report = reports.get(employee.employeeId);
      if (report?.condition === 'healthy') {
        if (!this.#healthySince.has(employee.employeeId)) this.#healthySince.set(employee.employeeId, now);
      } else this.#healthySince.delete(employee.employeeId);
      if (!report) continue;
      const next = nextStreak(streaks[employee.employeeId], report);
      if (next && next !== streaks[employee.employeeId]) streaks[employee.employeeId] = next;
    }
    for (const id of Object.keys(streaks)) if (!employees.some((row) => row.employeeId === id)) delete streaks[id];
    if (JSON.stringify(streaks) !== JSON.stringify(this.#state.streaks)) this.#set({ streaks });
  }

  #open(): SupervisorEscalation[] {
    return this.#state.escalations.filter((row) => row.closedAt === undefined);
  }

  #fixerCurrent(escalation: SupervisorEscalation, employees: readonly EscalationEmployee[]): boolean {
    const fixer = employees.find((row) => row.employeeId === escalation.fixer.employeeId);
    return inOffice(fixer) && fixer?.owner === escalation.owner && sameBinding(escalation.fixer, fixer);
  }

  #follow(
    escalation: SupervisorEscalation,
    employees: readonly EscalationEmployee[],
    reports: Map<string, SupervisorReport>,
    now: number
  ): void {
    const target = employees.find((row) => row.employeeId === escalation.employeeId);
    const report = reports.get(escalation.employeeId);
    const healthySince = report ? trackHealthy(escalation, report, now) : escalation.healthySince;
    const followed = healthySince === escalation.healthySince ? escalation : { ...escalation, healthySince };
    if (followed !== escalation) this.#replace(followed);
    const closing = escalationClosing(
      followed,
      {
        enabled: this.ports.settings(escalation.owner).enabled,
        targetKnown: !!target,
        targetInOffice: inOffice(target),
        fixerCurrent: this.#fixerCurrent(followed, employees),
        ...(report ? { report } : {}),
      },
      now,
      this.policy
    );
    // A move the agent started is not cut off by the clock or by a healthy reading: it ends first.
    if (closing && this.#moving(followed) && (closing.outcome === 'recovered' || closing.outcome === 'timed-out'))
      return;
    if (closing) this.#close(followed, closing.outcome, closing.reason, 'office', report);
  }

  #candidates(employees: readonly EscalationEmployee[], reports: Map<string, SupervisorReport>): FixerCandidate[] {
    const engaged = new Set(this.#open().flatMap((row) => [row.employeeId, row.fixer.employeeId]));
    return employees.map((row) => ({
      employeeId: row.employeeId,
      sessionId: row.sessionId,
      sessionGeneration: row.sessionGeneration,
      name: row.name,
      ...(row.owner !== undefined ? { owner: row.owner } : {}),
      inOffice: inOffice(row),
      ...(reports.get(row.employeeId) ? { condition: reports.get(row.employeeId)!.condition } : {}),
      ...(this.#healthySince.has(row.employeeId) ? { healthySince: this.#healthySince.get(row.employeeId)! } : {}),
      idle: this.ports.idle(row.sessionId),
      ...(row.model ? { model: row.model } : {}),
      subscription: row.subscription,
      engaged: engaged.has(row.employeeId),
    }));
  }

  #openNew(employees: readonly EscalationEmployee[], reports: Map<string, SupervisorReport>, now: number): void {
    // The problem that has stood longest goes first.
    const due = [...reports.values()].sort((a, b) => (a.since ?? a.checkedAt) - (b.since ?? b.checkedAt));
    for (const report of due) {
      const employee = employees.find((row) => row.employeeId === report.employeeId)!;
      if (!inOffice(employee) || !this.ports.settings(employee.owner).enabled) continue;
      // An agent that was asked to fix someone else is not also the subject of an escalation meanwhile.
      if (this.#open().some((row) => row.fixer.employeeId === employee.employeeId)) continue;
      const streak = this.#state.streaks[employee.employeeId];
      const trigger = escalationTrigger(report, streak, now, this.policy);
      if (!trigger) continue;
      const fingerprint = escalationFingerprint(report);
      if (escalationRefusal(this.#state, employee.employeeId, fingerprint, now, this.policy)) continue;
      const settings = this.ports.settings(employee.owner);
      const barred = barredFixers(this.#state, employee.employeeId, fingerprint, now);
      const candidates = this.#candidates(employees, reports).filter((row) => !barred.has(row.employeeId));
      const fixer = chooseFixer(candidates, employee, settings);
      if (!fixer) {
        this.#unstaffedNote(employee, now);
        continue;
      }
      this.#start(employee, report, trigger, fixer, streak?.fingerprint === fingerprint ? streak.steps : [], now);
    }
  }

  #unstaffedNote(employee: EscalationEmployee, now: number): void {
    const last = this.#unstaffed.get(employee.employeeId);
    if (last !== undefined && now - last < UNSTAFFED_LOG_MS) return;
    this.#unstaffed.set(employee.employeeId, now);
    this.ports.log(
      `[escalation] ${employee.name} (${employee.employeeId}): no colleague is healthy, idle and on a plan right now ` +
        "to be asked; the office's own repair steps go on and it asks again later"
    );
  }

  #start(
    employee: EscalationEmployee,
    report: SupervisorReport,
    trigger: SupervisorEscalation['trigger'],
    fixer: FixerCandidate,
    before: readonly EscalationStep[],
    now: number
  ): void {
    const copy = report.code === OWNER_DECISION_SCREEN ? this.ports.captureCopyDecision?.(employee.sessionId) : undefined;
    const escalation: SupervisorEscalation = {
      id: this.ports.newId(),
      ...(employee.owner !== undefined ? { owner: employee.owner } : {}),
      employeeId: employee.employeeId,
      employeeName: employee.name,
      sessionId: employee.sessionId,
      sessionGeneration: employee.sessionGeneration,
      fingerprint: escalationFingerprint(report),
      condition: report.condition,
      ...(report.code ? { code: report.code } : {}),
      sentence: redact(report.sentence, 2000),
      trigger,
      openedAt: now,
      deadlineAt: now + this.policy.deadlineMs,
      fixer: {
        employeeId: fixer.employeeId,
        sessionId: fixer.sessionId,
        sessionGeneration: fixer.sessionGeneration,
        name: fixer.name,
      },
      grant: { id: this.ports.newId(), permissions: [...ESCALATION_GRANT] },
      before: before.slice(-8),
      steps: [{ at: now, kind: 'opened', detail: trigger }],
    };
    if (copy) this.#copyDecisions.set(escalation.id, { grantId: escalation.grant.id, scope: copy });
    this.#set({ escalations: [...this.#state.escalations, escalation] });
    this.#record(escalation, 'supervisor_escalation_open', { trigger, fixer: fixer.name, fixerId: fixer.employeeId });
    this.#record(escalation, 'supervisor_escalation_grant', {
      grantId: escalation.grant.id,
      grantee: fixer.employeeId,
      granteeSession: fixer.sessionId,
      granteeGeneration: fixer.sessionGeneration,
      permissions: escalation.grant.permissions,
    });
    if (copy) this.#record(escalation, 'supervisor_escalation_copy_grant', {
      grantId: escalation.grant.id,
      granteeSession: fixer.sessionId,
      targetSession: employee.sessionId,
      targetGeneration: employee.sessionGeneration,
    });
    this.ports.log(
      `[escalation] ${employee.name} (${employee.employeeId}): ${trigger}; ${fixer.name} is asked to look into it ` +
        `(escalation ${escalation.id})`
    );
    this.#brief(escalation);
  }

  /** Keep plan details and diagnostics behind the grant check. Retry an unsent notice on the next pass. */
  #brief(escalation: SupervisorEscalation): void {
    try {
      this.ports.notice(
        escalation.owner,
        escalation.fixer.sessionId,
        `Office supervisor requests help with ${redact(escalation.employeeName, 100)}. Read the brief before acting. ` +
          `Run reverie agent escalation show ${escalation.id} or reverie agent api GET /api/company/escalations/${escalation.id}`
      );
      const briefed = { ...this.#find(escalation.id)!, briefedAt: this.ports.now() };
      this.#replace(this.#step(briefed, { kind: 'briefed' }));
    } catch (error) {
      this.ports.log(`[escalation] ${escalation.employeeName}: the brief could not be sent: ${describe(error)}`);
    }
  }

  /** The brief for one escalation, built now. */
  brief(id: string, report?: SupervisorReport): string {
    const escalation = this.#find(id);
    if (!escalation) throw new EscalationError('ESCALATION_UNKNOWN', 404, 'Unknown escalation');
    const employee = this.ports.employees().find((row) => row.employeeId === escalation.employeeId);
    return escalationBrief({
      escalation,
      ...(report ? { report } : {}),
      plans: this.#plansFor(employee),
      ...(employee?.harness ? { harness: employee.harness } : {}),
    });
  }

  #plansFor(employee: EscalationEmployee | undefined): EscalationPlan[] {
    return this.#plans.map((plan) => ({ ...plan, current: plan.id === employee?.planAccountId }));
  }

  #close(
    escalation: SupervisorEscalation,
    outcome: EscalationOutcome,
    reason: string,
    by: string,
    /** The employee's report at the close, where one was read for their binding. */
    report?: SupervisorReport
  ): void {
    const now = this.ports.now(),
      did = agentDid(escalation),
      noEffect = this.#noEffect(escalation, outcome, report);
    const closed = this.#step(
      {
        ...escalation,
        closedAt: now,
        outcome,
        reason: redact(reason, 400),
        grant: { ...escalation.grant, revokedAt: now },
      },
      { kind: 'closed', outcome, detail: `${by}: ${redact(reason, 200)}; ${escalation.fixer.name} did: ${did}` }
    );
    this.#replace(closed);
    this.#copyDecisions.delete(closed.id);
    if (noEffect) this.#askAnother(closed, did, now);
    else {
      this.#coolDown(escalation.employeeId, escalation.fingerprint, now + cooldownAfter(outcome, this.policy));
      this.#coolDown(escalation.employeeId, EMPLOYEE_FLOOR, now + employeeFloorAfter(outcome, this.policy));
    }
    this.#record(closed, 'supervisor_escalation_close', { outcome, reason: closed.reason, by, did, noEffect });
    this.#record(closed, 'supervisor_escalation_grant_revoked', { grantId: closed.grant.id });
    if (outcome === 'needs-owner')
      this.#tellOwner(closed, needsOwnerNotice(closed, reason), by === closed.fixer.name ? closed.fixer : undefined);
    this.ports.log(`[escalation] ${closed.employeeName}: closed (${outcome}): ${closed.reason}`);
    if (closed.briefedAt === undefined || !this.#fixerCurrent(closed, this.ports.employees())) return;
    try {
      this.ports.notice(
        closed.owner,
        closed.fixer.sessionId,
        `Escalation ${closed.id} closed (${outcome}). Your grant for ${redact(closed.employeeName, 100)} has ended.`
      );
    } catch (error) {
      this.ports.log(`[escalation] ${closed.employeeName}: closure notice failed: ${describe(error)}`);
    }
  }

  /**
   * The escalation ran to its deadline and the employee still shows the same problem: what the agent did changed
   * nothing. Such an escalation is not closed and forgotten for hours.
   */
  #noEffect(
    escalation: SupervisorEscalation,
    outcome: EscalationOutcome,
    report: SupervisorReport | undefined
  ): boolean {
    return (
      outcome === 'timed-out' &&
      !!report &&
      report.condition !== 'healthy' &&
      escalationFingerprint(report) === escalation.fingerprint
    );
  }

  /**
   * After an escalation that changed nothing: another agent may be asked about the same problem after
   * `noEffectRetryMs`, the same agent about this employee only after `cooldownMs`. The owner's office room is told
   * once, with what the agent did, and the next agent's brief lists this escalation among the steps already taken.
   */
  #askAnother(closed: SupervisorEscalation, did: string, now: number): void {
    const otherAt = now + this.policy.noEffectRetryMs,
      sameAt = now + this.policy.cooldownMs;
    this.#coolDown(closed.employeeId, closed.fingerprint, otherAt);
    this.#coolDown(closed.employeeId, EMPLOYEE_FLOOR, otherAt);
    // The code of a problem drifts, so the agent is not asked again about this employee at all meanwhile.
    this.#coolDown(closed.employeeId, EMPLOYEE_FLOOR, sameAt, closed.fixer.employeeId);
    const streak = this.#state.streaks[closed.employeeId];
    const step: EscalationStep = {
      at: now,
      kind: 'escalation',
      outcome: 'no change',
      detail: redact(`${closed.fixer.name} was asked; did: ${did}`, 200),
    };
    const steps = [...(streak?.fingerprint === closed.fingerprint ? streak.steps : []), step].slice(-8);
    this.#set({
      streaks: {
        ...this.#state.streaks,
        [closed.employeeId]: {
          fingerprint: closed.fingerprint,
          count: streak?.count ?? 0,
          lastAt: streak?.lastAt ?? now,
          steps,
        },
      },
    });
    this.#tellOwner(closed, noEffectNotice(closed, did, otherAt, sameAt));
  }

  /**
   * One cooldown of one employee, replacing an earlier one of the same fingerprint and agent. One that has ended adds
   * none. With `fixerId` it bars only that agent.
   */
  #coolDown(employeeId: string, fingerprint: string, until: number, fixerId?: string): void {
    if (until <= this.ports.now()) return;
    const same = (row: EscalationState['cooldowns'][number]) =>
      row.employeeId === employeeId && row.fingerprint === fingerprint && row.fixerId === fixerId;
    this.#set({
      cooldowns: [
        ...this.#state.cooldowns.filter((row) => !same(row)),
        { employeeId, fingerprint, until, ...(fixerId === undefined ? {} : { fixerId }) },
      ],
    });
  }

  #tellOwner(escalation: SupervisorEscalation, text: string, from?: SupervisorEscalation['fixer']): void {
    try {
      this.ports.tellOwner(
        escalation.owner,
        text,
        from ? { employeeId: from.employeeId, sessionId: from.sessionId, name: from.name } : undefined
      );
    } catch (error) {
      this.ports.log(`[escalation] the owner could not be told: ${describe(error)}`);
    }
  }

  #prune(now: number): void {
    const cooldowns = this.#state.cooldowns.filter((row) => row.until > now);
    const closed = this.#state.escalations.filter((row) => row.closedAt !== undefined);
    const keep = new Set(closed.slice(-this.policy.maxClosed).map((row) => row.id));
    const escalations = this.#state.escalations.filter((row) => row.closedAt === undefined || keep.has(row.id));
    const notices = Object.fromEntries(
      Object.entries(this.#state.planNotices).filter(([, at]) => now - at < this.policy.ownerPlanNoticeMs)
    );
    if (
      cooldowns.length !== this.#state.cooldowns.length ||
      escalations.length !== this.#state.escalations.length ||
      Object.keys(notices).length !== Object.keys(this.#state.planNotices).length
    )
      this.#set({ cooldowns, escalations, planNotices: notices });
  }

  // ─── The grant ──────────────────────────────────────────────────────────────

  /**
   * Whether an open escalation lets this exact agent binding do this to this employee now. Asked by the services
   * behind the owner routes in place of an owner-granted permission. Each use is recorded, at most once a minute.
   */
  permits(
    caller: EscalationBinding,
    targetEmployeeId: string,
    permission: EscalationPermission,
    context: { readonly toAccount?: string } = {}
  ): boolean {
    const employees = this.ports.employees();
    const signedIn = (accountId: string) => this.#plans.some((plan) => plan.id === accountId && plan.signedIn);
    const escalation = this.#open().find(
      (row) =>
        this.ports.settings(row.owner).enabled &&
        this.#fixerCurrent(row, employees) &&
        inOffice(employees.find((employee) => employee.employeeId === row.employeeId)) &&
        escalationPermits(row, caller, targetEmployeeId, permission, {
          ...context,
          signedIn,
          moving: this.#moving(row),
        })
    );
    if (escalation) this.#grantUsed(escalation, permission);
    return !!escalation;
  }

  /**
   * A plan move of this employee by this agent: to `toAccount`, which must be the plan recorded as the escalation's
   * choice. Without `toAccount` it is a read the move service makes before it reserves a move (its snapshot), allowed
   * once a choice is recorded.
   */
  permitsPlanMove(caller: EscalationBinding, targetEmployeeId: string, toAccount: string | undefined): boolean {
    const choice = this.#open().find((row) => row.employeeId === targetEmployeeId)?.planChoice?.accountId;
    return this.permits(caller, targetEmployeeId, 'movePlan', { toAccount: toAccount ?? choice });
  }

  /** The escalation's own move request is being made, or the move it started is the plan fallback's move in flight. */
  #moving(escalation: SupervisorEscalation): boolean {
    const moveId = escalation.planMove?.moveId;
    return this.#requesting.has(escalation.id) || (moveId !== undefined && this.ports.moveInFlight() === moveId);
  }

  /** The agent holds an open escalation's grant for some other employee: why a refusal names the escalation. */
  grantScope(caller: EscalationBinding): string | undefined {
    const row = this.#open().find((escalation) => sameBinding(escalation.fixer, caller));
    return row ? row.employeeName : undefined;
  }

  /**
   * The agent of an open escalation acted on its employee through an owner route that its own owner-granted
   * permission admitted, so the escalation's grant was not asked (`permits`). It is recorded on the escalation all
   * the same, so that what the agent did is known when the escalation closes. Grants nothing.
   */
  noteAction(caller: EscalationBinding, targetEmployeeId: string, permission: EscalationPermission): void {
    const escalation = this.#open().find(
      (row) => row.employeeId === targetEmployeeId && sameBinding(row.fixer, caller)
    );
    if (escalation) this.#grantUsed(escalation, permission, 'acted');
  }

  #grantUsed(escalation: SupervisorEscalation, permission: EscalationPermission, kind = 'grant-used'): void {
    const key = `${escalation.id}:${kind}:${permission}`,
      now = this.ports.now(),
      last = this.#grantUses.get(key);
    if (last !== undefined && now - last < GRANT_USE_MS) return;
    this.#grantUses.set(key, now);
    this.#replace(this.#step(escalation, { kind, detail: permission }));
    this.#record(escalation, `supervisor_escalation_${kind.replaceAll('-', '_')}`, { permission });
    void this.#persist();
  }

  // ─── What the agent asks for ────────────────────────────────────────────────

  /** The escalation's agent, exactly, or the owner for what the owner may do here. */
  #authorize(id: string, caller: EscalationCaller, permission?: EscalationPermission): SupervisorEscalation {
    const escalation = this.#find(id);
    if (!escalation || escalation.owner !== caller.owner)
      throw new EscalationError('ESCALATION_UNKNOWN', 404, 'Unknown escalation');
    if (caller.kind === 'owner') {
      if (permission) throw new EscalationError('ESCALATION_AGENT_ONLY', 403, 'Only the agent asked acts here');
      return escalation;
    }
    if (!sameBinding(escalation.fixer, caller.binding))
      throw new EscalationError(
        'ESCALATION_NOT_GRANTED',
        403,
        `Only ${escalation.fixer.name}, who was asked, acts on this escalation`
      );
    if (escalation.closedAt !== undefined)
      throw new EscalationError('ESCALATION_CLOSED', 409, `This escalation is closed (${escalation.outcome})`);
    const employees = this.ports.employees();
    const current =
      this.#fixerCurrent(escalation, employees) &&
      inOffice(employees.find((row) => row.employeeId === escalation.employeeId));
    if (!current || (permission && !this.permits(caller.binding, escalation.employeeId, permission)))
      throw new EscalationError(
        'ESCALATION_NOT_GRANTED',
        403,
        'The grant of this escalation is not current for you (your binding changed, or the employee left the office)'
      );
    return escalation;
  }

  /**
   * The employee is healthy again: their report says so now, or the escalation's healthy clock runs. The escalation
   * stays open for a while to see that it holds, and nothing that acts on the employee (a key typed, a rebuild, a
   * plan move) is taken meanwhile; the agent may still read and report back.
   */
  #refuseWhileHealthy(escalation: SupervisorEscalation): void {
    const report = this.ports.reports(escalation.owner).find((row) => row.employeeId === escalation.employeeId);
    if (report?.condition !== 'healthy' && escalation.healthySince === undefined) return;
    throw new EscalationError(
      'ESCALATION_EMPLOYEE_HEALTHY',
      409,
      `${escalation.employeeName} is healthy again; nothing was done. Report back with close if the problem is fixed`
    );
  }

  /** What the agent (or the owner) reads: the escalation, the brief and the plans. */
  read(id: string, caller: EscalationCaller): {
    escalation: EscalationView; brief: string; plans: EscalationPlan[]; decision?: CopyDecisionView;
  } {
    const escalation = this.#authorize(id, caller);
    const employee = this.ports.employees().find((row) => row.employeeId === escalation.employeeId);
    const report = this.ports.reports(escalation.owner).find((row) => row.employeeId === escalation.employeeId);
    const decision = caller.kind === 'agent' && report?.condition !== 'healthy' && escalation.healthySince === undefined
      ? this.#offerCopy(escalation, employee)
      : undefined;
    const brief = this.brief(id, report);
    return {
      escalation: view(escalation),
      brief: decision ? `${brief}\nCurrent decision is ${decision.prompt}. Copy with decisionId ${decision.decisionId}.` : brief,
      plans: this.#plansFor(employee),
      ...(decision ? { decision } : {}),
    };
  }

  #offerCopy(escalation: SupervisorEscalation, employee: EscalationEmployee | undefined): CopyDecisionView | undefined {
    const held = this.#copyDecisions.get(escalation.id);
    if (!held || !sameBinding(escalation, employee) || !this.#copyGrantCurrent(escalation, held)) return;
    if (held.offer?.phase === 'issuing') return;
    const step = held.scope.read();
    if (!step) return;
    if (!held.offer || !sameCopyStep(held.offer.step, step))
      held.offer = { id: this.ports.newId(), step, phase: 'ready' };
    return held.offer.phase === 'ready'
      ? { decisionId: held.offer.id, prompt: step.label, choice: 'copy' }
      : undefined;
  }

  #copyGrantCurrent(escalation: SupervisorEscalation, held: HeldCopyDecision) {
    return held.grantId === escalation.grant.id && escalation.grant.permissions.includes('input') &&
      escalation.grant.revokedAt === undefined &&
      this.ports.settings(escalation.owner).enabled && this.ports.now() < escalation.deadlineAt;
  }

  async copyDecision(id: string, caller: EscalationCaller, decisionId: string): Promise<CopyDecisionResult> {
    const escalation = this.#authorize(id, caller, 'input');
    this.#refuseWhileHealthy(escalation);
    const held = this.#copyDecisions.get(id);
    const offer = held?.offer;
    if (!held || !offer || offer.id !== decisionId || offer.phase !== 'ready' ||
        !this.#copyTargetCurrent(escalation, held) || !sameCopyStep(offer.step, held.scope.read()))
      return { outcome: 'refused', detail: 'The held decision has changed or its step was already used. Read the escalation again.' };
    offer.phase = 'issuing';
    this.#typing++;
    let result: CopyDecisionResult;
    try {
      const sent = await held.scope.press(offer.step, () => this.#copyCallerCurrent(id, caller, held));
      result = sent === 'written'
        ? { outcome: 'done', detail: 'One Copy step reached the provider. Read the current decision before continuing.' }
        : sent === 'refused'
          ? { outcome: 'refused', detail: 'The Copy step was refused before input. Read the escalation again.' }
          : { outcome: 'unconfirmed', detail: 'The Copy step could not be confirmed. Read the current decision before continuing.' };
    } catch {
      result = { outcome: 'unconfirmed', detail: 'The Copy step could not be confirmed. Inspect the decision before continuing.' };
    } finally {
      offer.phase = 'spent';
      this.#typing--;
    }
    if (result.outcome === 'refused') held.offer = undefined;
    this.#acted(escalation.id, 'decision-copy', result);
    return result;
  }

  #copyTargetCurrent(escalation: SupervisorEscalation, held: HeldCopyDecision): boolean {
    const employee = this.ports.employees().find((row) => row.employeeId === escalation.employeeId);
    return this.#copyGrantCurrent(escalation, held) && sameBinding(escalation, employee);
  }

  #copyCallerCurrent(id: string, caller: EscalationCaller, held: HeldCopyDecision): boolean {
    try {
      const escalation = this.#authorize(id, caller, 'input');
      this.#refuseWhileHealthy(escalation);
      return this.#copyDecisions.get(id) === held && this.#copyTargetCurrent(escalation, held);
    } catch {
      return false;
    }
  }

  /** Type `compact` or `escape` into the employee's terminal, as the office types its own commands. */
  async input(id: string, caller: EscalationCaller, key: EscalationKey): Promise<EscalationInputResult> {
    const escalation = this.#authorize(id, caller, 'input');
    this.#refuseWhileHealthy(escalation);
    const employee = this.ports.employees().find((row) => row.employeeId === escalation.employeeId)!;
    const current = () => {
      try {
        const grant = this.#authorize(id, caller, 'input');
        this.#refuseWhileHealthy(grant);
        const target = this.ports.employees().find((row) => row.employeeId === employee.employeeId);
        return this.ports.now() < grant.deadlineAt && grant.grant.revokedAt === undefined &&
          grant.grant.permissions.includes('input') && sameBinding(employee, target);
      } catch {
        return false;
      }
    };
    this.#typing++;
    let result: EscalationInputResult;
    try {
      result = await this.ports.input(employee.sessionId, key, current);
    } finally {
      this.#typing--;
    }
    this.#acted(escalation.id, `input-${key}`, result);
    return result;
  }

  /** A key an escalation asked for is being typed now: an office restart would cut it off. */
  typing(): string | undefined {
    return this.#typing > 0 ? 'a key an escalation asked for that is being typed' : undefined;
  }

  /** The supervisor's own rebuild step, asked for now. Resolves with how it ended, or `busy`. */
  async rebuild(id: string, caller: EscalationCaller): Promise<SupervisorActionResult> {
    const escalation = this.#authorize(id, caller, 'rebuild');
    this.#refuseWhileHealthy(escalation);
    const result = await this.ports.rebuild(escalation.employeeId);
    this.#acted(escalation.id, 'rebuild', result);
    return result;
  }

  /**
   * Record the agent's choice of plan for the employee and its reasons. Only a signed-in plan of the office can be
   * chosen; the plan move it allows afterwards goes to this plan only. A better plan the office does not have is
   * told to the owner once.
   */
  async choosePlan(
    id: string,
    caller: EscalationCaller,
    input: PlanChoiceInput
  ): Promise<SupervisorEscalation['planChoice']> {
    if (caller.kind !== 'agent')
      throw new EscalationError('ESCALATION_AGENT_ONLY', 403, 'Only the agent asked chooses');
    const escalation = this.#authorize(id, caller);
    await this.#readPlans();
    const employee = this.ports.employees().find((row) => row.employeeId === escalation.employeeId);
    const checked = checkPlanChoice(this.#plansFor(employee), input);
    if (!checked.ok) throw new EscalationError(checked.code, 409, checked.message);
    const now = this.ports.now();
    let choice: NonNullable<SupervisorEscalation['planChoice']> = {
      at: now,
      accountId: checked.plan.id,
      label: redact(checked.plan.label, 100),
      reason: redact(input.reason, 400),
      ...(input.better
        ? {
            better: {
              label: redact(input.better.label, 100),
              url: input.better.url,
              reason: redact(input.better.reason, 400),
            },
          }
        : {}),
    };
    const updated = this.#step(
      { ...this.#find(id)!, planChoice: choice },
      { kind: 'plan-choice', detail: `${choice.label}: ${choice.reason}`.slice(0, 400) }
    );
    this.#replace(updated);
    this.#record(updated, 'supervisor_escalation_plan_choice', {
      accountId: choice.accountId,
      reason: choice.reason,
      ...(choice.better ? { better: choice.better } : {}),
    });
    choice = this.#adviseOwner(updated, choice, now);
    await this.#persist();
    return choice;
  }

  /** Tell the owner about a better plan the office does not have: once per escalation, once a day per plan. */
  #adviseOwner(
    escalation: SupervisorEscalation,
    choice: NonNullable<SupervisorEscalation['planChoice']>,
    now: number
  ): NonNullable<SupervisorEscalation['planChoice']> {
    const better = choice.better;
    if (!better) return choice;
    const told = this.#state.planNotices[better.label];
    if (escalation.planChoice?.ownerTold || (told !== undefined && now - told < this.policy.ownerPlanNoticeMs))
      return choice;
    // The agent's own words and link: shown as the agent's message, never as the office's.
    this.#tellOwner(escalation, betterPlanNotice(escalation, choice), escalation.fixer);
    const marked = { ...choice, ownerTold: true as const };
    this.#set({ planNotices: { ...this.#state.planNotices, [better.label]: now } });
    this.#replace(
      this.#step({ ...this.#find(escalation.id)!, planChoice: marked }, { kind: 'owner-told', detail: better.label })
    );
    return marked;
  }

  /** The agent's report, or the owner's: the escalation closes and its grant is revoked. */
  async close(
    id: string,
    caller: EscalationCaller,
    outcome: 'fixed' | 'needs-owner',
    reason: string
  ): Promise<EscalationView> {
    const escalation = this.#authorize(id, caller);
    if (escalation.closedAt !== undefined)
      throw new EscalationError('ESCALATION_CLOSED', 409, `This escalation is closed (${escalation.outcome})`);
    if (caller.kind === 'agent' && this.#moving(escalation))
      throw new EscalationError(
        'ESCALATION_MOVE_IN_FLIGHT',
        409,
        'The plan move you started is still in flight; report back once it has ended'
      );
    if (caller.kind === 'agent' && outcome === 'needs-owner') this.#refuseWhatTheOfficeSettles(escalation);
    this.#close(escalation, outcome, reason, caller.kind === 'owner' ? 'owner' : escalation.fixer.name);
    await this.#persist();
    return view(this.#find(id)!);
  }

  /**
   * The agent may not hand the owner what the office settles by itself (`officeSettles`): an open plan move of the
   * employee, or a plan move of the agent's own that waits behind another one. Judged by the employee's report now,
   * and by the problem the escalation was opened for while no report is read. The refusal is recorded; the
   * escalation stays open, no cooldown starts and the owner is told nothing.
   */
  #refuseWhatTheOfficeSettles(escalation: SupervisorEscalation): void {
    const report = this.ports.reports(escalation.owner).find((row) => row.employeeId === escalation.employeeId);
    const settles = officeSettles(escalation, report ?? escalation);
    if (!settles) return;
    this.#acted(escalation.id, 'needs-owner', { outcome: 'refused', detail: 'the office settles this itself' });
    throw new EscalationError('ESCALATION_OFFICE_SETTLES', 409, notTheOwners(settles));
  }

  /**
   * The plan fallback makes one move at a time, and another one is in flight: the agent's move waits behind it
   * instead of being refused. The wait is recorded on the escalation, across an office restart too, and ends when
   * the office has no move in flight (`#releaseQueuedMove`).
   */
  #queueMove(id: string, accountId: string, behind: string): EscalationPlanMoveResult {
    const escalation = this.#find(id)!;
    this.#replace({ ...escalation, planMove: { at: this.ports.now(), accountId, queuedBehind: behind } });
    this.#acted(id, 'plan-move', {
      outcome: 'queued',
      detail: `${accountId}: behind ${behind || 'a move that is being requested'}`,
    });
    return {
      phase: 'queued',
      queued: true,
      detail: moveQueuedNotice(escalation, escalation.planChoice?.label ?? accountId),
    };
  }

  /**
   * Move the employee to the plan recorded as the escalation's choice, through the plan fallback's one entry for a
   * plan move. `actor` builds the move's executor from the agent's own request, so the move service captures the
   * agent's laptop identity, and the grant is asked again at every later check of the move. While another move the
   * office requested is in flight, this one is queued behind it (`#queueMove`).
   */
  async movePlan(
    id: string,
    caller: EscalationCaller,
    input: { readonly accountId: string; readonly reason: string },
    actor: (name: string, current: () => boolean) => PlanMoveActor
  ): Promise<EscalationPlanMoveResult> {
    if (caller.kind !== 'agent') throw new EscalationError('ESCALATION_AGENT_ONLY', 403, 'Only the agent asked moves');
    const escalation = this.#authorize(id, caller);
    this.#refuseWhileHealthy(escalation);
    if (escalation.planChoice?.accountId !== input.accountId)
      throw new EscalationError(
        'ESCALATION_PLAN_NOT_CHOSEN',
        409,
        'Record this plan as your choice first (plan-choice); a move goes only to the recorded plan'
      );
    const binding = caller.binding,
      toAccount = input.accountId;
    const current = () => this.permits(binding, escalation.employeeId, 'movePlan', { toAccount });
    // The move this escalation itself started is not one to wait behind, and its record is what keeps its grant.
    if (this.#moving(escalation))
      throw new EscalationError(
        'ESCALATION_MOVE_IN_FLIGHT',
        409,
        'The plan move you started is still in flight; it is not asked for again'
      );
    const behind = this.ports.moveInFlight();
    if (behind !== undefined) return this.#queueMove(id, toAccount, behind);
    this.#replace({ ...escalation, planMove: { at: this.ports.now(), accountId: toAccount } });
    this.#requesting.add(id);
    try {
      const record = await this.ports.movePlan(
        { employeeId: escalation.employeeId, toAccount, reason: redact(input.reason, 300) },
        actor(escalation.fixer.name, current)
      );
      this.#replace({
        ...this.#find(id)!,
        planMove: { at: this.ports.now(), accountId: toAccount, moveId: record.id },
      });
      this.#acted(id, 'plan-move', { outcome: 'done', detail: `${toAccount}: move ${record.id} ${record.phase}` });
      return { moveId: record.id, phase: record.phase };
    } catch (error) {
      // Another request took the office's one move between the look above and this one.
      if (describe(error) === MOVE_IN_FLIGHT) return this.#queueMove(id, toAccount, this.ports.moveInFlight() ?? '');
      const { planMove: _move, ...without } = this.#find(id)!;
      this.#replace(without);
      this.#acted(id, 'plan-move', { outcome: 'refused', detail: describe(error) });
      const status = (error as { status?: unknown }).status;
      throw new EscalationError(
        'ESCALATION_PLAN_MOVE_REFUSED',
        typeof status === 'number' && status >= 400 && status < 600 ? status : 409,
        describe(error)
      );
    } finally {
      this.#requesting.delete(id);
    }
  }

  #acted(id: string, kind: string, result: { outcome: string; detail?: string }): void {
    const escalation = this.#find(id);
    if (!escalation) return;
    const updated = this.#step(escalation, {
      kind,
      outcome: result.outcome,
      ...(result.detail ? { detail: redact(result.detail, 300) } : {}),
    });
    this.#replace(updated);
    this.#record(updated, 'supervisor_escalation_' + kind.replaceAll('-', '_'), {
      outcome: result.outcome,
      ...(result.detail ? { detail: redact(result.detail, 300) } : {}),
    });
    void this.#persist();
  }

  // ─── What the office shows ──────────────────────────────────────────────────

  /** The open escalation of this employee, else the last one that closed within a day. */
  forEmployee(employeeId: string): EscalationView | undefined {
    const now = this.ports.now();
    const rows = this.#state.escalations.filter((row) => row.employeeId === employeeId);
    const open = rows.find((row) => row.closedAt === undefined);
    const last = rows.filter((row) => row.closedAt !== undefined && now - row.closedAt < SHOWN_CLOSED_MS).at(-1);
    const shown = open ?? last;
    return shown ? view(shown) : undefined;
  }

  // ─── Record keeping ─────────────────────────────────────────────────────────

  #find(id: string): SupervisorEscalation | undefined {
    return this.#state.escalations.find((row) => row.id === id);
  }

  #replace(escalation: SupervisorEscalation): void {
    this.#set({ escalations: this.#state.escalations.map((row) => (row.id === escalation.id ? escalation : row)) });
  }

  #step(escalation: SupervisorEscalation, step: Omit<EscalationStep, 'at'>): SupervisorEscalation {
    const steps = [...escalation.steps, { at: this.ports.now(), ...step }].slice(-this.policy.maxSteps);
    return { ...escalation, steps };
  }

  #set(change: Partial<EscalationState>): void {
    this.#state = { ...this.#state, ...change };
    this.#dirty = true;
  }

  #record(escalation: SupervisorEscalation, action: string, detail: Record<string, unknown>): void {
    try {
      this.ports.audit({
        admin: 'office supervisor',
        action,
        target: escalation.employeeName,
        detail: { id: escalation.employeeId, escalation: escalation.id, ...detail },
      });
    } catch {
      /* best-effort */
    }
  }

  async #persist(): Promise<void> {
    if (!this.#dirty) return;
    this.#dirty = false;
    try {
      await this.ports.save(this.#state);
    } catch (error) {
      this.#dirty = true;
      this.ports.log(`[escalation] could not save its state: ${describe(error)}`);
    }
  }
}

function view(escalation: SupervisorEscalation): EscalationView {
  return {
    id: escalation.id,
    state: escalation.closedAt === undefined ? 'open' : 'closed',
    trigger: escalation.trigger,
    condition: escalation.condition,
    ...(escalation.code ? { code: escalation.code } : {}),
    openedAt: escalation.openedAt,
    deadlineAt: escalation.deadlineAt,
    fixer: { employeeId: escalation.fixer.employeeId, name: escalation.fixer.name },
    grant: {
      permissions: escalation.grant.permissions,
      ...(escalation.grant.revokedAt !== undefined ? { revokedAt: escalation.grant.revokedAt } : {}),
    },
    ...(escalation.planChoice ? { planChoice: escalation.planChoice } : {}),
    steps: escalation.steps.slice(-10),
    ...(escalation.closedAt !== undefined ? { closedAt: escalation.closedAt } : {}),
    ...(escalation.outcome ? { outcome: escalation.outcome } : {}),
    ...(escalation.reason ? { reason: escalation.reason } : {}),
  };
}

function describe(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}

// ─── Typing a key ─────────────────────────────────────────────────────────────

/** What the office reads and writes of a terminal to type an escalation key. */
export interface EscalationTerminal {
  readonly pid: number | null;
  readonly isWorking: boolean;
  /**
   * Input to the RUNNING provider is not admitted (`Session.providerInputHeld`). Not `providerDispatchHeld`: that
   * fences only a new launch, and stays set on every attached laptop whose provider the office verified in place.
   */
  readonly providerInputHeld: boolean;
  readonly terminalInputHeld: boolean;
  startupScreen(): unknown;
  readScreen(): string | null;
  writeViaMux(data: string, options?: { requireIdle?: boolean; requireEmptyComposer?: boolean; admitted?: () => boolean }): Promise<boolean>;
}

/**
 * Type one escalation key, the way the model service types its commands. `compact` is typed as `/compact` only at
 * an idle, empty composer with no dialog, menu or start-up screen up, and the write itself is idle-and-empty gated.
 * `escape` is sent only while a menu, a dialog or a limit prompt is up and no turn runs: Escape on a running turn
 * would interrupt it. Escape is the one key the office answers a limit prompt with, never a digit or Enter (one of
 * its options buys usage credits).
 */
export async function typeEscalationKey(
  terminal: EscalationTerminal | undefined,
  key: EscalationKey,
  glyph: string,
  current: () => boolean
): Promise<EscalationInputResult> {
  if (!current()) return { outcome: 'refused', detail: 'the escalation grant changed before input' };
  if (!terminal || terminal.pid === null)
    return { outcome: 'refused', detail: "the employee's terminal is not running" };
  if (terminal.providerInputHeld || terminal.terminalInputHeld)
    return {
      outcome: 'refused',
      detail: "the terminal's input is held; a rebuild or the office's own steps settle that",
    };
  if (terminal.isWorking) return { outcome: 'busy', detail: 'a turn is running; nothing was typed' };
  const screen = terminal.readScreen();
  const refusal = paneRefusesCommand(screen, glyph);
  if (key === 'escape') {
    const decision = (frame: string | null) => frame === null || nativeOffice().officeDecisionInputRefused(frame, '\x1b', glyph);
    if (decision(screen))
      return { outcome: 'refused', detail: 'Escape is held at a decision screen or while the pane is unreadable' };
    if (refusal !== 'dialog' && refusal !== 'limit-prompt' && !limitPromptSurface(screen))
      return { outcome: 'refused', detail: 'no menu, dialog or limit prompt is up; Escape was not sent' };
    const pid = terminal.pid;
    const admitted = () => {
      if (!current() || terminal.pid !== pid || terminal.isWorking || terminal.providerInputHeld || terminal.terminalInputHeld) return false;
      const frame = terminal.readScreen();
      const currentRefusal = paneRefusesCommand(frame, glyph);
      return !decision(frame) && (currentRefusal === 'dialog' || currentRefusal === 'limit-prompt' || !!limitPromptSurface(frame));
    };
    return (await terminal.writeViaMux('\x1b', { admitted }))
      ? { outcome: 'done' }
      : { outcome: 'busy', detail: 'the write was refused' };
  }
  if (terminal.startupScreen()) return { outcome: 'refused', detail: 'a start-up screen is up; nothing was typed' };
  if (refusal)
    return { outcome: 'busy', detail: `the composer does not take a command now (${refusal}); nothing was typed` };
  const sent = await terminal.writeViaMux('/compact\r', { requireIdle: true, requireEmptyComposer: true, admitted: current });
  return sent
    ? { outcome: 'done' }
    : { outcome: 'busy', detail: 'the composer was not idle and empty; nothing was typed' };
}
