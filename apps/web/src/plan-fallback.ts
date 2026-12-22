/**
 * @fileoverview The plan fallback: an employee whose own plan cannot be used keeps working (the driver).
 *
 * Once a minute it looks at every employee on a plan, decides which plans cannot be used (plan-fallback-policy.ts
 * says what that is, and what it is not: a usage limit), and, under the owner's standing grant (company setting
 * `supervisorPlanFallback`, with `supervisorEnabled` and `supervisorAutoRepair`; absent means on), moves one
 * employee at a time off such a plan, and back to their own plan once it can be used again.
 *
 * Two more kinds of move stand on standing grants beside it: off a plan at its usage limit with the reset more than
 * half an hour away (`supervisorPlanLimitMove`, plan-limit-policy.ts, with what it remembers in
 * plan-fallback-limits.ts), and ahead of a plan's limit, when its forecast says it runs out before its reset
 * (`supervisorPlanRebalance`, plan-forecast.ts). Both go the same way back once the plan has room again.
 *
 * Every move is `requestPlanMove`, the one entry for a plan move the office or an appointed caller asks for itself.
 * It checks the employee (in the office, in a laptop, no move open, no other step of theirs running, between turns),
 * the target (the fixed safe rule: signed in, room, never billed per use), and then calls `PlanMoves.begin` exactly
 * as the owner's forced move does, with the caller's executor. For the office that executor carries the supervisor's
 * plan fallback requester (`captureDockerPlanMoveFallbackRequester`), which checks the grant at capture and at every
 * later check of the move. The move service's own checks and its paid-dispatch fences are not touched: a move that
 * stops part-way is held and closed by the supervisor's existing move ladder, and is counted as in flight until then.
 *
 * Bounds it keeps itself:
 * - one move it requested in flight office-wide, remembered across an office restart (`plan-fallback.json`);
 * - one automatic move per employee per `employeeSpacingMs`; a plan a move of theirs failed to reach is passed over
 *   for `failedTargetMs`;
 * - the notice about one plan once, then at most once per `noticeRepeatMs` while it lasts.
 *
 * It never signs a plan in, never types into a sign-in screen and never automates a provider login: that stays the
 * owner's. What it asks of him is said in the office room and in the employee's report.
 */
import { createHash, randomUUID } from 'node:crypto';
import { PlanMoveError, type PlanMoveExecutor, type PlanMoveRecord, type PlanMoves } from './plan-move.js';
import { chooseFallbackTarget, planClock, projectedFallbackPlans, targetRefusals } from './plan-fallback-decisions.js';
import {
  PLAN_FALLBACK_POLICY,
  bottomRows,
  describePlanUnusable,
  describeWaiting,
  fallbackHandoff,
  fallbackTurnGate,
  nextRefusalRun,
  readPlanScreen,
  refusalHolds,
  MOVE_IN_FLIGHT,
  type FallbackPlan,
  type FallbackTargetChoice,
  type FallbackTurnGate,
  type FallbackTurnReading,
  type NoticeEmployee,
  type PlanFallbackPolicy,
  type PlanUnusable,
  type RefusalRun,
  unusableWords,
} from './plan-fallback-policy.js';
import {
  emptyPlanFallbackState,
  type PlanFallbackInFlight,
  type PlanFallbackMark,
  type PlanFallbackState,
} from './plan-fallback-store.js';
import type { SupervisorReport } from './employee-supervisor.js';
import {
  describeForecast,
  forecastReason,
  PLAN_FORECAST_POLICY,
  type ForecastNoticeOutcome,
  type PlanForecast,
  type PlanForecastPolicy,
  type PlanSpread,
} from './plan-forecast.js';
import { PlanLimits } from './plan-fallback-limits.js';
import { nativeOffice } from './owner-auth/native-module.js';
import {
  describePlanLimit,
  limitReason,
  limitWords,
  PLAN_LIMIT_POLICY,
  type LimitNoticeOutcome,
  type PlanExhaustion,
  type PlanLimitPolicy,
} from './plan-limit-policy.js';

const HOUR = 3_600_000;
/** How long a read of the office's plans is reused for looking (a move reads them again). */
const PLANS_REUSE_MS = 2 * 60_000;
/** A request the move service refused is asked again no sooner than this. */
const REFUSED_RETRY_MS = 10 * 60_000;
/** A plan found unusable again within this long of being taken as usable earns a strike (a longer wait next time). */
const STRIKE_WINDOW_MS = 24 * HOUR;
/** Without a new sign-in, an unusable plan nobody is on is tried again after this, doubled per strike. */
const PROBE_MS = 24 * HOUR;
const CLOSED = new Set(['completed', 'failed']);
/** What only the owner can do when no plan the office has can take an employee off a plan at its limit. */
const OWNER_ADDS_ROOM =
  'Sign in another plan, or add one (Plans): every other plan the office has is at its limit, signed out or cannot take them.';

/** What a pass saw that says a plan works. */
type Evidence = 'working' | 'signed-in';

/** One employee, as the fallback reads them from the company. */
export interface FallbackEmployee {
  readonly id: string;
  readonly name: string;
  readonly owner?: string;
  readonly sessionId: string;
  readonly sessionGeneration: number;
  /** In the office: not on vacation and meant to be running. */
  readonly inOffice: boolean;
  readonly bindingMigration: boolean;
  /** Works in a laptop (a Docker binding). */
  readonly docker: boolean;
  readonly plan?: { readonly id: string; readonly label: string; readonly provider: string };
  /** Coordinates one of the owner's rooms: moved last ahead of a limit. */
  readonly coordinator?: boolean;
}

/** One plan as the office's Plans page reads it, before the fallback adds what it knows. */
export type FallbackPlanReading = Omit<FallbackPlan, 'unusable' | 'extraUsageAt' | 'occupants'> & {
  /** The provider read says this plan is signed out. */
  readonly signedOut: boolean;
};

/**
 * Which of the owner's standing grants a move of the office's own stands on: `unusable`, the plan fallback
 * (`supervisorPlanFallback`); `limit`, that and the move off a plan at its usage limit (`supervisorPlanLimitMove`);
 * `rebalance`, that and the move ahead of a plan's limit (`supervisorPlanRebalance`).
 */
export type PlanMoveGrant = 'unusable' | 'limit' | 'rebalance';

/** Who asks for a move: their name for the audit, and an executor that carries their own plan move authority. */
export interface PlanMoveActor {
  readonly name: string;
  /** `grant`: the office's own standing grant the move stands on; an appointed caller brings its own. */
  executor(owner: string | undefined, grant?: PlanMoveGrant): PlanMoveExecutor;
}

/** What a move requested here is for. */
export type FallbackMoveKind = 'away' | 'limit' | 'rebalance' | 'back' | 'choice';

export interface PlanMoveRequestInput {
  readonly employeeId: string;
  readonly toAccount: string;
  /** In words, for the audit, the handoff and the office room. */
  readonly reason: string;
  /**
   * `away` is allowed only off a plan that cannot be used, `limit` only off a plan at its usage limit, `back` only to
   * the employee's own plan.
   */
  readonly kind?: FallbackMoveKind;
}

export interface PlanFallbackAuditEntry {
  readonly admin: string;
  readonly action: string;
  readonly target: string;
  readonly detail: Record<string, unknown>;
}

export interface PlanFallbackPorts {
  now(): number;
  /** The office has restored its sessions and its laptop runtime is current. */
  ready(): boolean;
  /** The owner's standing grant (`unusable` when absent), with the supervisor's two switches. */
  granted(owner: string | undefined, grant?: PlanMoveGrant): boolean;
  employees(): readonly FallbackEmployee[];
  /** The agent's screen, or null when it cannot be read. */
  screen(employee: FallbackEmployee): Promise<string | null>;
  /** The composer glyph of the agent's CLI, by which its turns are told apart on the screen. */
  glyph(employee: FallbackEmployee): string;
  /** What the office's terminal shows of the agent's turn. From memory. */
  turn(employee: FallbackEmployee): FallbackTurnReading;
  /** The sign-in reconciler's fresh verdict that this Claude plan is signed in nowhere. */
  signedInNowhere(accountId: string): boolean;
  /** The sign-in reconciler's fresh read found a usable sign-in of this Claude plan. */
  signedInSomewhere(accountId: string): boolean;
  plans(): Promise<readonly FallbackPlanReading[]>;
  /**
   * When the owner last signed the plan in (a sign-in on the Plans page that ended signed in). A token refresh or a
   * copy of the sign-in placed by the office is not one, though it rewrites the credential file.
   */
  ownerSignedInAt(accountId: string): number | undefined;
  readonly moves: Pick<PlanMoves, 'list' | 'get' | 'begin'>;
  /** The harness a move to this plan starts (`planMoveHarness`). */
  targetMode(accountId: string): Promise<'codex' | 'claude'>;
  /** Another step for this employee that a move must not run beside, in words. */
  busy(employee: FallbackEmployee): string | undefined;
  /** The office's own actor: the supervisor's executor under the plan fallback grant. */
  readonly supervisor: PlanMoveActor;
  /** One line in the owner's office room. Must not throw. */
  post(owner: string | undefined, text: string): void;
  /** The same line delivered to the agents who coordinate the owner's rooms, between their turns. Must not throw. */
  tellCoordinators?(owner: string | undefined, text: string): void;
  audit(entry: PlanFallbackAuditEntry): void;
  log(line: string): void;
  load(): PlanFallbackState;
  storeReadable(): boolean;
  save(state: PlanFallbackState): Promise<void>;
}

/** What `GET /api/company` shows for one employee the fallback is concerned with. */
export interface PlanFallbackReport {
  readonly employeeId: string;
  readonly state: 'waiting' | 'moving' | 'moved' | 'moving-back';
  /** The plan that cannot be used, or the employee's own plan they were moved off. */
  readonly plan: string;
  readonly sentence: string;
  readonly since: number;
  /** What only the owner can do, while it is needed: sign which plan in. Information; the office keeps trying. */
  readonly needsOwner?: string;
}

/**
 * What the plan fallback is doing by itself for one employee, as a sentence, while it needs nothing of the owner: a
 * move that waits for its turn or is running. Undefined once the employee was moved (they work on the other plan,
 * so whatever holds them now is something else) and while only the owner can add room or sign the plan in.
 */
export function fallbackHandles(report: PlanFallbackReport | undefined): string | undefined {
  if (!report || report.needsOwner || report.state === 'moved') return undefined;
  return report.sentence;
}

/** One plan for the owner's read and for an appointed caller choosing a target. */
/** What the office knows of what one plan's turns cost (`PlanFallback.moneyFacts`). DATA only. */
export interface PlanMoneyFacts {
  /** The office's plan list names the plan, so what it says of its billing can be read. */
  readonly readable: boolean;
  readonly payPerUse: boolean;
  /** When a screen on it last showed extra (paid) usage. */
  readonly extraUsageAt?: number;
  /** When a screen on it last showed a usage limit. */
  readonly limitAt?: number;
}

export interface PlanFallbackPlanView extends FallbackPlan {
  /** Why the fixed rule would not move an employee there, or absent when it would. */
  readonly notTarget?: string;
  readonly unusableReason?: string;
  /** The plan is at its usage limit, with the reset further away than the office waits for. */
  readonly limit?: PlanExhaustion;
  /** Both windows projected to their resets at the current rate (plan-forecast.ts). */
  readonly forecast?: PlanForecast;
  /** On course to run out: how many of its employees the office moves ahead of it, and has moved. */
  readonly spread?: { readonly need: number; readonly moved: number };
}

const quoted = (label: string) => `“${label}”`;
const digest = (text: string) => createHash('sha256').update(text).digest('hex').slice(0, 32);

export class PlanFallback {
  #state: PlanFallbackState;
  readonly #runs = new Map<string, RefusalRun>();
  /** A refusal screen that predates a new sign-in of its plan: it is not read again until it changes. */
  readonly #stale = new Map<string, string>();
  readonly #signedOutSince = new Map<string, number>();
  readonly #background = new Map<string, number>();
  readonly #money = new (nativeOffice().OfficePlanMoney)();
  readonly #retryAt = new Map<string, number>();
  readonly #reports = new Map<string, PlanFallbackReport>();
  #open = new Map<string, PlanMoveRecord>();
  #plansRead?: { at: number; rows: readonly FallbackPlanReading[] };
  #requesting: string | undefined;
  #queue: Promise<unknown> = Promise.resolve();
  #nextAt = 0;
  #dirty = false;
  #closed = false;
  readonly #limits: PlanLimits;
  #limitAssessment: Promise<void> = Promise.resolve();
  /** Each plan on course to run out at the last pass, with whether a plan of its provider has room for one of them. */
  readonly #spreads = new Map<string, PlanSpread & { room: boolean }>();
  /** Every move record the move service lists, from the last pass. */
  #records: readonly PlanMoveRecord[] = [];

  constructor(
    private readonly ports: PlanFallbackPorts,
    private readonly policy: PlanFallbackPolicy = PLAN_FALLBACK_POLICY,
    limitPolicy: PlanLimitPolicy = PLAN_LIMIT_POLICY,
    private readonly forecastPolicy: PlanForecastPolicy = PLAN_FORECAST_POLICY
  ) {
    this.#state = ports.load();
    this.#limits = new PlanLimits(policy, limitPolicy);
  }

  close(): void {
    this.#closed = true;
  }

  /** The latest report for each employee of one owner. DATA only. */
  reports(owner: string | undefined): readonly PlanFallbackReport[] {
    const ids = new Set(
      this.ports
        .employees()
        .filter((employee) => employee.owner === owner)
        .map((employee) => employee.id)
    );
    return [...this.#reports.values()].filter((report) => ids.has(report.employeeId));
  }

  /**
   * What the escalations read for the owner's employees on a plan at its usage limit, in the supervisor's report
   * shape (`PlanLimits.report`): an employee the office cannot move off it is one an agent is asked about. DATA only.
   */
  escalationReports(owner: string | undefined): readonly SupervisorReport[] {
    const ids = new Set(
      this.ports
        .employees()
        .filter((employee) => employee.owner === owner)
        .map((employee) => employee.id)
    );
    return this.#limits.reports(ids);
  }

  /** What is remembered of one employee the office moved: their own plan and where they are now. DATA only. */
  placement(employeeId: string): PlanFallbackState['placements'][string] | undefined {
    const value = this.#state.placements[employeeId];
    return value ? { ...value } : undefined;
  }

  /**
   * What the plan fallback knows of the money one plan costs: whether its last plan list said it bills per use, and
   * when a screen on it last showed extra (paid) usage. DATA only, never a reading of its own.
   */
  async moneyFacts(accountId: string): Promise<PlanMoneyFacts> {
    // The plan list read within the last two minutes, or a new read. A plan the office does not list, or a list it
    // cannot read, is one whose billing it cannot tell: `readable` false, and the caller refuses.
    const rows = await this.#plans(this.ports.employees(), false).catch(() => undefined);
    const row = rows?.find((plan) => plan.id === accountId);
    const extraUsageAt = this.#state.extraUsage[accountId];
    const limitAt = this.#money.limitAt(accountId) ?? undefined;
    return {
      readable: row !== undefined && this.ports.storeReadable(),
      payPerUse: row?.payPerUse === true,
      ...(extraUsageAt === undefined ? {} : { extraUsageAt }),
      ...(limitAt === undefined ? {} : { limitAt }),
    };
  }

  /**
   * Another reader of an agent's screen (the goal service, which reads working panes too) saw extra (paid) usage or a
   * usage limit on this plan. Extra usage is kept like the fallback's own sighting; a limit is kept in memory.
   */
  noteMoneyScreen(accountId: string, seen: 'extra-usage' | 'limit'): void {
    this.#rememberMoney(accountId, seen, this.ports.now());
  }

  /** The move requested here that has not closed yet. DATA only. */
  inFlight(): PlanFallbackInFlight | undefined {
    return this.#state.inFlight ? { ...this.#state.inFlight } : undefined;
  }

  /**
   * Every plan as the target rule reads it, with why the rule would not choose it. For the owner's read and for an
   * appointed caller that chooses a target itself: `requestPlanMove` checks its choice by the same rule.
   */
  async planView(): Promise<readonly PlanFallbackPlanView[]> {
    const now = this.ports.now();
    const plans = await this.#plans(this.ports.employees(), true);
    const { refusals, projections } = await projectedFallbackPlans({
      plans, now, policy: this.policy, forecastPolicy: this.forecastPolicy,
      project: () => ({ on: 0, moved: 0 }),
    });
    return plans.map((plan, index) => {
      const notTarget = this.#limitRefusal(plan) ?? refusals[index]?.why,
        mark = this.#active(plan.id),
        limit = this.#limits.of(plan.id),
        spread = this.#spreads.get(plan.id);
      return {
        ...plan,
        ...(notTarget ? { notTarget } : {}),
        ...(mark ? { unusableReason: mark.reason } : {}),
        ...(limit ? { limit } : {}),
        forecast: projections[index]!.forecast,
        ...(spread ? { spread: { need: spread.need, moved: this.#movedOff(plan.id, now) } } : {}),
      };
    });
  }

  /** Called often; does nothing until the next look is due. Never rejects. */
  tick(): Promise<void> {
    const run = this.#queue.then(async () => {
      const now = this.ports.now();
      if (this.#closed || !this.ports.ready() || now < this.#nextAt) return;
      this.#nextAt = now + this.policy.lookMs;
      try {
        await this.#pass(now);
      } catch (error) {
        this.ports.log(`[plan-fallback] pass failed: ${describe(error)}`);
      }
      if (this.#dirty) await this.#save();
    });
    this.#queue = run.catch(() => undefined);
    return run.catch(() => undefined);
  }

  /**
   * Request one plan move, applying every check this office makes before the move service's own: the employee is
   * registered once, in the office, in a laptop, not between bindings, with no move open and no other step of theirs
   * running, no move requested here of this employee within `employeeSpacingMs`, and between turns
   * (`fallbackTurnGate`, read again just before the move starts); no other move requested here is in flight; the target is signed in, has room and is never billed per use (`targetRefusal`); `away` only
   * off a plan that cannot be used, `limit` only off a plan at its usage limit, `back` only to the employee's own
   * plan. The move is then `PlanMoves.begin` with
   * the actor's executor, as the owner's forced move: the agent of a plan that cannot be used cannot approve its own
   * switch, so the move does not ask it to. Rejects with a `PlanMoveError` and changes nothing when a check fails.
   */
  async requestPlanMove(
    input: PlanMoveRequestInput,
    actor: PlanMoveActor = this.ports.supervisor
  ): Promise<PlanMoveRecord> {
    await this.#settledLimits();
    const now = this.ports.now(),
      kind = input.kind ?? 'choice';
    if (!this.ports.ready()) throw new PlanMoveError('The office is not ready to move anybody', 503);
    if (!this.ports.storeReadable()) throw new PlanMoveError('The office cannot read its plan moves', 503);
    if (this.#state.inFlight || this.#requesting) throw new PlanMoveError(MOVE_IN_FLIGHT, 409);
    const employee = this.#employee(input.employeeId);
    // The office's own requests stand on the owner's standing grant; an appointed caller brings its own.
    if (actor === this.ports.supervisor && !this.ports.granted(employee.owner, grantOf(kind)))
      throw new PlanMoveError(
        kind === 'limit'
          ? 'The company setting supervisorPlanLimitMove or supervisorPlanFallback is off'
          : 'The company setting supervisorPlanFallback is off',
        403
      );
    this.#admitEmployee(employee, input, kind, now);
    const moveId = randomUUID();
    this.#requesting = moveId;
    try {
      return await this.#begin(employee, input, kind, actor, moveId);
    } catch (error) {
      await this.#unreserved(moveId, employee.owner);
      throw error;
    } finally {
      this.#requesting = undefined;
    }
  }

  #employee(id: string): FallbackEmployee {
    const rows = this.ports.employees().filter((row) => row.id === id);
    if (rows.length !== 1) throw new PlanMoveError('Unknown employee', 404);
    return rows[0]!;
  }

  #admitEmployee(employee: FallbackEmployee, input: PlanMoveRequestInput, kind: string, now: number): void {
    const refuse = (why: string): never => {
      throw new PlanMoveError(why, 409);
    };
    if (!employee.inOffice) refuse('The employee is out of the office; the office never moves them there');
    if (!employee.docker || employee.bindingMigration || !employee.plan)
      refuse('The employee does not work on a plan in a laptop of their own right now');
    if (employee.plan!.id === input.toAccount) refuse('The employee is already on that plan');
    const mark = this.#active(employee.plan!.id);
    if (kind === 'away' && !mark) refuse('The employee’s plan can be used');
    if (kind === 'away' && mark!.kind === 'refused' && !this.#showsRefusal(employee, mark!))
      refuse('The employee’s own screen does not show the provider’s refusal');
    const spread = this.#spreads.get(employee.plan!.id);
    if (kind === 'rebalance' && (!spread || spread.need <= spread.moved))
      refuse('The employee’s plan is not on course to run out before its reset');
    if (kind === 'limit' && !this.#limits.of(employee.plan!.id))
      refuse('The employee’s plan has not reached a usage limit the office moves anyone off');
    if (kind === 'back' && this.#state.placements[employee.id]?.originalAccountId !== input.toAccount)
      refuse('That is not the plan the office moved the employee off');
    const busy = this.ports.busy(employee);
    if (busy) refuse(`Another step for the employee is running: ${busy}`);
    // Every move requested here counts, whoever asked for it and of whatever kind.
    const last = this.#state.lastMoveAt[employee.id];
    if (last !== undefined && now - last < this.policy.employeeSpacingMs)
      refuse(
        `The office moves one employee at most once an hour; the next move may be asked for at ${iso(last + this.policy.employeeSpacingMs)}`
      );
    const gate = this.#gate(employee, now);
    if (!gate.ok) refuse(`Not between turns: ${gate.waitingFor}`);
  }

  async #begin(
    employee: FallbackEmployee,
    input: PlanMoveRequestInput,
    kind: FallbackMoveKind,
    actor: PlanMoveActor,
    moveId: string
  ): Promise<PlanMoveRecord> {
    const owner = employee.owner,
      plan = employee.plan!;
    if ((await this.ports.moves.list(owner)).some((row) => row.employeeId === employee.id && !CLOSED.has(row.phase)))
      throw new PlanMoveError('The employee already has a plan move open', 409);
    const plans = await this.#plans(this.ports.employees(), true);
    const target = plans.find((row) => row.id === input.toAccount);
    if (!target) throw new PlanMoveError('Unknown destination plan', 404);
    const refusal = await this.#targetRefusal(employee, target, plans, kind);
    if (refusal) throw new PlanMoveError(`The plan ${quoted(target.label)} cannot take them: ${refusal}`, 409);
    const executor = actor.executor(owner, grantOf(kind));
    const snapshot = await executor.snapshot(employee.id, owner);
    if (
      snapshot.backend !== 'docker' ||
      snapshot.sessionId !== employee.sessionId ||
      snapshot.account !== plan.id ||
      snapshot.working
    )
      throw new PlanMoveError('The employee changed or is working; nothing was moved', 409);
    const gate = this.#gate(employee, this.ports.now());
    if (!gate.ok) throw new PlanMoveError(`Not between turns: ${gate.waitingFor}`, 409);
    const mode = await this.ports.targetMode(target.id);
    const placement = this.#state.placements[employee.id];
    const flight: PlanFallbackInFlight = {
      moveId,
      employeeId: employee.id,
      ...(owner === undefined ? {} : { owner }),
      kind,
      actor: actor.name.slice(0, 100),
      fromAccount: plan.id,
      fromLabel: plan.label,
      toAccount: target.id,
      toLabel: target.label,
      originalAccountId: placement?.originalAccountId ?? plan.id,
      originalLabel: placement?.originalLabel ?? plan.label,
      reason: input.reason.slice(0, 300),
      at: this.ports.now(),
    };
    // Recorded before the move is asked for, so an office restart in the middle of it neither loses the way back
    // nor starts a second move.
    this.#state = {
      ...this.#state,
      inFlight: flight,
      lastMoveAt: { ...this.#state.lastMoveAt, [employee.id]: flight.at },
      ownMoves: ownMovesWith(this.#state.ownMoves, moveId, flight.at),
    };
    if (!(await this.#save())) throw new PlanMoveError('The office could not record the plan move', 503);
    const otherProvider = target.provider !== plan.provider;
    this.ports.audit({
      admin: flight.actor,
      action: AUDIT_ACTION[kind],
      target: employee.id,
      detail: { moveId, from: plan.id, to: target.id, reason: flight.reason, otherProvider, proof: gate.proof },
    });
    this.ports.log(
      `[plan-fallback] ${employee.name} (${employee.id}): moving from ${plan.id} to ${target.id} (${flight.reason})`
    );
    return this.ports.moves.begin(
      {
        id: moveId,
        employeeId: employee.id,
        sessionId: snapshot.sessionId,
        ...(snapshot.sessionGeneration === undefined ? {} : { sessionGeneration: snapshot.sessionGeneration }),
        fromAccount: snapshot.account,
        toAccount: target.id,
        forceBusy: true,
        targetMode: mode,
        ...(snapshot.model ? { model: snapshot.model } : {}),
        handoff: fallbackHandoff({
          fromLabel: plan.label,
          toLabel: target.label,
          back: kind === 'back',
          otherProvider,
          reason: input.reason,
          cause:
            kind === 'limit' || kind === 'rebalance' || (kind === 'back' && placement?.cause !== undefined)
              ? 'limit'
              : 'unusable',
        }),
      },
      owner,
      executor
    );
  }

  /**
   * Read by the move immediately before it stops the source laptop of a move requested here (`beforeSourceStop`,
   * plan-move.ts), also when it is continued later. The move is forced, so the agent's own idle gate is skipped; a
   * turn that started after the move was asked for would be lost with the laptop. The same rule as before the move is
   * asked again (`fallbackTurnGate`: between turns, idle and silent for two minutes, work left running given its time,
   * or parked at the sign-in screen), on the session the move stops. When it does not hold, this throws: the move is
   * held there with nothing stopped, and the supervisor's move ladder continues it later, when this is read again. A
   * move this office did not request here (the owner's own forced move) passes unread.
   */
  sourceStopFence(record: Readonly<Pick<PlanMoveRecord, 'id' | 'employeeId' | 'oldSession'>>): void {
    const flight = this.#state.inFlight;
    if (flight?.moveId !== record.id) return;
    const employee = this.ports.employees().find((row) => row.id === record.employeeId);
    const gate: FallbackTurnGate = employee
      ? this.#gate({ ...employee, sessionId: record.oldSession }, this.ports.now())
      : { ok: false, waitingFor: 'the employee is not on the books' };
    if (gate.ok) return;
    this.ports.log(
      `[plan-fallback] ${record.employeeId}: the move ${record.id} is held before the stop (${gate.waitingFor})`
    );
    this.ports.audit({
      admin: flight.actor,
      action: 'plan-fallback-move-held',
      target: record.employeeId,
      detail: { moveId: record.id, waitingFor: gate.waitingFor },
    });
    throw new PlanMoveError(
      `The move is held before the old laptop is stopped: ${gate.waitingFor}. Nothing was stopped; the move is continued later.`,
      409
    );
  }

  /**
   * Why the target cannot take this employee now, or undefined. A plan at its usage limit takes nobody. A plan with no
   * recent usage reading takes an employee who cannot work where they are (moved off a plan that cannot be used or is
   * at its limit) only as the last resort: when the fixed rule, asked now, finds no plan with a reading that qualifies.
   */
  async #targetRefusal(
    employee: FallbackEmployee,
    target: FallbackPlan,
    plans: readonly FallbackPlan[],
    kind: FallbackMoveKind
  ): Promise<string | undefined> {
    await this.#settledLimits();
    const now = this.ports.now();
    const limited = this.#limitRefusal(target);
    if (limited) return limited;
    if (kind !== 'away' && kind !== 'limit') {
      const from = employee.plan!;
      const spread = kind === 'rebalance' ? this.#spreads.get(from.id) : undefined;
      const [strict] = await targetRefusals({
        plans: [target], now, policy: this.policy,
        refuse: () => kind === 'rebalance' && !spread ? 'their plan is not on course to run out' : undefined,
        fit: spread && this.#spreadFit(from, spread, now),
      });
      await this.#settledLimits();
      return this.#limitRefusal(target) ?? strict?.why;
    }
    const choice = await chooseFallbackTarget({
      currentAccountId: employee.plan!.id,
      currentProvider: employee.plan!.provider,
      plans,
      now,
      policy: this.policy,
      lastResort: true,
      refuse: (plan) => this.#limitRefusal(plan),
    });
    const strict = choice.passed.find((row) => row.id === target.id);
    await this.#settledLimits();
    return this.#limitRefusal(target) ?? (strict?.code === 'usage-unread' && choice.lastResort ? undefined : strict?.why);
  }

  /** A move may be requested while the supervisor is assessing a fresh observation. */
  async #settledLimits(): Promise<void> {
    try {
      await this.#limitAssessment;
    } catch {
      throw new PlanMoveError('Current plan limits are temporarily unavailable', 503);
    }
  }

  /**
   * Ahead of a limit (`supervisorPlanRebalance`): every plan someone works on that is on course to run out more than
   * `lostMs` before its reset (plan-forecast.ts), not at its limit and not unusable, has just enough of its employees
   * moved, one per pass and between turns, to plans of the same provider that keep room with their share of its rate.
   */
  async #spread(employees: readonly FallbackEmployee[], now: number): Promise<void> {
    this.#spreads.clear();
    if (!this.#plansRead) return;
    const plans = await this.#plans(employees, false);
    const roster = new Map<string, FallbackEmployee[]>();
    for (const employee of employees) {
      if (!employee.plan || !employee.inOffice || !employee.docker) continue;
      const group = roster.get(employee.plan.id);
      if (group) group.push(employee);
      else roster.set(employee.plan.id, [employee]);
    }
    if (!roster.size) return;
    const { projections } = await projectedFallbackPlans({
      plans, now, policy: this.policy, forecastPolicy: this.forecastPolicy,
      project: (plan) => {
        const on = roster.get(plan.id);
        if (!on || this.#limits.of(plan.id) || this.#active(plan.id)) return;
        return { on: on.length, moved: this.#movedOff(plan.id, now) };
      },
    });
    for (const [index, plan] of plans.entries()) {
      if (this.#limits.of(plan.id) || this.#active(plan.id)) continue;
      const on = roster.get(plan.id);
      const projection = projections[index];
      if (!on || !projection?.spread) continue;
      const spread = { ...projection.spread, forecast: projection.forecast };
      const ready = spread.need > spread.moved && !this.#state.inFlight && !this.#requesting;
      const choice = await this.#spreadChoice(plan, plans, spread, now, undefined, ready ? on : undefined);
      const room = !!choice.target;
      this.#spreads.set(plan.id, { ...spread, room });
      if (room && choice.order && !this.#state.inFlight && !this.#requesting) {
        await this.#spreadOne(plan, choice.order.map((index) => on[index]), plans, spread, now);
      }
    }
  }

  /** One employee of a plan on course to run out moved, the one whose move disturbs least; or nobody this pass. */
  async #spreadOne(
    plan: FallbackPlan,
    on: readonly FallbackEmployee[],
    plans: readonly FallbackPlan[],
    spread: PlanSpread,
    now: number
  ): Promise<void> {
    for (const employee of on) {
      if (this.#held(employee, now, 'rebalance') || this.#chosenElsewhere(employee, now)) continue;
      const target = (await this.#spreadChoice(plan, plans, spread, now, employee)).target;
      if (!target) continue;
      const reason = forecastReason(plan.label, spread.forecast);
      try {
        await this.requestPlanMove({ employeeId: employee.id, toAccount: target.id, reason, kind: 'rebalance' });
      } catch (error) {
        this.ports.log(
          `[plan-fallback] ${employee.id}: the move ahead of a limit was not started (${describe(error)})`
        );
      }
      return;
    }
  }

  #spreadChoice(
    plan: FallbackPlan,
    plans: readonly FallbackPlan[],
    spread: PlanSpread,
    now: number,
    employee: FallbackEmployee | undefined,
    on?: readonly FallbackEmployee[],
  ) {
    return chooseFallbackTarget({
      currentAccountId: plan.id,
      currentProvider: plan.provider,
      plans,
      ...(employee ? { failed: new Map(Object.entries(this.#state.failed[employee.id] ?? {})) } : {}),
      now,
      policy: this.policy,
      refuse: (row) => this.#limitRefusal(row),
      fit: this.#spreadFit(plan, spread, now, on),
    });
  }

  /**
   * Why a plan cannot take an employee moved ahead of a limit off `from`: another provider (a move made in advance
   * keeps the conversation), or it would come near its own limit with their share of the rate.
   */
  #spreadFit(
    from: Pick<FallbackPlan, 'provider'>,
    spread: Pick<PlanSpread, 'share'>,
    now: number,
    on?: readonly FallbackEmployee[],
  ) {
    return {
      policy: this.forecastPolicy,
      employees: on?.map((employee) => ({
        id: employee.id, coordinator: !!employee.coordinator, idleSince: this.ports.turn(employee).idleSince,
      })),
      incoming: (target: FallbackPlan) => ({
        kind: 'departure' as const, provider: from.provider, share: spread.share, arrived: this.#arrivedAt(target.id, now),
      }),
    };
  }

  /** Employees the office moved to this plan within `settleMs`, for any reason, or on their way there. */
  #arrivedAt(accountId: string, now: number): number {
    const flight = this.#state.inFlight;
    const placed = Object.values(this.#state.placements).filter(
      (row) => row.movedTo === accountId && now - row.movedAt < this.forecastPolicy.settleMs
    ).length;
    return placed + (flight && flight.kind !== 'back' && flight.toAccount === accountId ? 1 : 0);
  }

  /**
   * The way back of an employee moved ahead of a limit waits `settleMs` (their old plan's rate still counts them),
   * and until their own plan keeps room with their share of the rate of the plan they are on.
   */
  #backAheadFit(
    employee: FallbackEmployee,
    placement: PlanFallbackState['placements'][string],
    plans: readonly FallbackPlan[],
    now: number
  ) {
    if (placement.cause !== 'rebalance') return {};
    const settled = placement.movedAt + this.forecastPolicy.settleMs;
    if (now < settled) return { settling: `the office lets the plans settle until ${iso(settled)}` };
    const current = plans.find((row) => row.id === employee.plan?.id);
    const from = current ? {
      clock: planClock(current), weekly: current.weekly, fiveHour: current.fiveHour,
      occupants: this.ports.employees().filter((row) => row.plan?.id === current.id).length,
    } : undefined;
    return { fit: { policy: this.forecastPolicy, incoming: () => ({ kind: 'return' as const, from }) } };
  }

  /** Employees moved off this plan ahead of a limit within `settleMs`, or on their way: its rate still counts them. */
  #movedOff(accountId: string, now: number): number {
    const flight = this.#state.inFlight;
    const placed = Object.values(this.#state.placements).filter(
      (row) => row.movedFrom === accountId && now - row.movedAt < this.forecastPolicy.settleMs
    ).length;
    return placed + (flight?.kind === 'rebalance' && flight.fromAccount === accountId ? 1 : 0);
  }

  /**
   * Someone other than the office (the owner, or an appointed agent) moved this employee onto the plan they are on
   * within `chosenMs`: that choice is left alone ahead of a limit. At the limit itself they are moved all the same.
   */
  #chosenElsewhere(employee: FallbackEmployee, now: number): boolean {
    const own = this.#state.ownMoves ?? {};
    return this.#records.some(
      (row) =>
        row.employeeId === employee.id &&
        row.phase === 'completed' &&
        row.toAccount === employee.plan?.id &&
        now - row.at < this.forecastPolicy.chosenMs &&
        own[row.id] === undefined
    );
  }

  /** A plan at its usage limit, by its reading or by a screen, takes nobody. */
  #limitRefusal(plan: Pick<FallbackPlan, 'id'>): string | undefined {
    const limit = this.#limits.of(plan.id);
    return limit ? `it ${limitWords(limit)}` : undefined;
  }

  /** A request that failed before the move service recorded its move leaves nothing in flight. */
  async #unreserved(moveId: string, owner: string | undefined): Promise<void> {
    const flight = this.#state.inFlight;
    if (flight?.moveId !== moveId) return;
    const record = await this.ports.moves.get(moveId, owner).catch(() => null);
    if (record !== undefined) return;
    const { inFlight: _gone, ...rest } = this.#state;
    this.#state = rest;
    this.#retryAt.set(flight.employeeId, this.ports.now() + REFUSED_RETRY_MS);
    await this.#save();
  }

  #gate(employee: FallbackEmployee, now: number): FallbackTurnGate {
    const reading = this.ports.turn(employee);
    if (!reading.background) this.#background.delete(employee.id);
    else if (!this.#background.has(employee.id)) this.#background.set(employee.id, now);
    return fallbackTurnGate(reading, this.#background.get(employee.id), now, this.policy);
  }

  /**
   * The employee's own screen shows the provider's refusal of their plan now: the newest turn on it failed at once on
   * a refusal row at the last look. A plan another employee's screen marked refused moves only such an employee.
   */
  #showsRefusal(employee: FallbackEmployee, mark: PlanFallbackMark): boolean {
    if (mark.kind !== 'refused') return true;
    const run = this.#runs.get(employee.id);
    return !!run && run.accountId === employee.plan?.id;
  }

  #active(accountId: string): PlanFallbackMark | undefined {
    const mark = this.#state.marks[accountId];
    return mark && mark.clearedAt === undefined ? mark : undefined;
  }

  #unusable(mark: PlanFallbackMark): PlanUnusable {
    return mark.kind === 'signed-out'
      ? { kind: 'signed-out' }
      : { kind: 'refused', reason: mark.reason, since: mark.since };
  }

  async #save(): Promise<boolean> {
    this.#dirty = false;
    try {
      await this.ports.save(this.#state);
      return true;
    } catch (error) {
      this.#dirty = true;
      this.ports.log(`[plan-fallback] could not save: ${describe(error)}`);
      return false;
    }
  }

  async #plans(employees: readonly FallbackEmployee[], fresh: boolean): Promise<FallbackPlan[]> {
    const now = this.ports.now();
    if (fresh || !this.#plansRead || now - this.#plansRead.at >= PLANS_REUSE_MS)
      this.#plansRead = { at: now, rows: await this.ports.plans() };
    const flight = this.#state.inFlight;
    return this.#plansRead.rows.map(({ signedOut: _s, ...row }) => ({
      ...row,
      unusable: !!this.#active(row.id),
      ...(this.#state.extraUsage[row.id] === undefined ? {} : { extraUsageAt: this.#state.extraUsage[row.id] }),
      occupants:
        employees.filter((employee) => employee.plan?.id === row.id).length + (flight?.toAccount === row.id ? 1 : 0),
    }));
  }

  async #pass(now: number): Promise<void> {
    const employees = this.ports.employees();
    this.#open = await this.#openMoves(employees);
    await this.#settle(employees, now);
    await this.#look(employees, now);
    if (this.#needsPlans(employees)) await this.#plans(employees, false);
    const readings = this.#plansRead && this.#plansRead.at >= now - PLANS_REUSE_MS ? this.#plansRead.rows : undefined;
    await this.#updateMarks(employees, readings, now);
    this.#limitAssessment = this.#limits.update(this.#plansRead?.rows ?? [], now);
    await this.#limitAssessment;
    this.#forgetMovedByOthers(employees);
    this.#reports.clear();
    this.#limits.clearReports();
    await this.#decide(employees, now);
    await this.#spread(employees, now);
    this.#tell(employees, now);
    this.#tellLimits(employees, now);
    this.#tellForecasts(employees, now);
  }

  async #openMoves(employees: readonly FallbackEmployee[]): Promise<Map<string, PlanMoveRecord>> {
    const open = new Map<string, PlanMoveRecord>();
    const records: PlanMoveRecord[] = [];
    for (const owner of new Set(employees.map((employee) => employee.owner)))
      for (const row of await this.ports.moves.list(owner)) {
        records.push(row);
        if (!CLOSED.has(row.phase)) open.set(row.employeeId, row);
      }
    this.#records = records;
    return open;
  }

  /** The move in flight, once the move service closed it: where the employee is now decides what is remembered. */
  async #settle(employees: readonly FallbackEmployee[], now: number): Promise<void> {
    const flight = this.#state.inFlight;
    if (!flight || this.#requesting === flight.moveId) return;
    let record: PlanMoveRecord | undefined;
    try {
      record = await this.ports.moves.get(flight.moveId, flight.owner);
    } catch {
      return;
    }
    if (record && !CLOSED.has(record.phase)) return;
    const employee = employees.find((row) => row.id === flight.employeeId);
    const { inFlight: _done, ...rest } = this.#state;
    this.#state = rest;
    this.#dirty = true;
    if (record && employee?.plan?.id === flight.toAccount) this.#arrived(employee, flight, now);
    else if (record) this.#failedMove(flight, record, now);
  }

  #arrived(employee: FallbackEmployee, flight: PlanFallbackInFlight, now: number): void {
    const placements = { ...this.#state.placements };
    const prior = placements[employee.id];
    const line = arrivalLine(employee.name, flight, prior?.cause);
    // A move off a plan at or near its limit, away from a plan that could not be used: the way back still waits for
    // that plan first, so the record keeps its cause.
    const ahead = flight.kind === 'rebalance';
    const cause = (flight.kind === 'limit' || ahead) && (prior === undefined || prior.cause !== undefined);
    if (flight.kind === 'away' || flight.kind === 'limit' || ahead)
      placements[employee.id] = {
        originalAccountId: flight.originalAccountId,
        originalLabel: flight.originalLabel,
        movedTo: flight.toAccount,
        movedToLabel: flight.toLabel,
        movedAt: now,
        ...(cause ? { cause: ahead ? ('rebalance' as const) : ('limit' as const) } : {}),
        ...(ahead ? { movedFrom: flight.fromAccount } : {}),
      };
    else delete placements[employee.id];
    this.#state = { ...this.#state, placements };
    this.ports.post(employee.owner, line);
    if (flight.kind === 'limit' || ahead) this.ports.tellCoordinators?.(employee.owner, line);
    this.ports.audit({
      admin: flight.actor,
      action: 'plan-fallback-moved',
      target: employee.id,
      detail: { moveId: flight.moveId, kind: flight.kind, from: flight.fromAccount, to: flight.toAccount },
    });
  }

  #failedMove(flight: PlanFallbackInFlight, record: PlanMoveRecord, now: number): void {
    const failed = { ...this.#state.failed, [flight.employeeId]: { ...this.#state.failed[flight.employeeId] } };
    failed[flight.employeeId]![flight.toAccount] = now;
    this.#state = { ...this.#state, failed };
    this.ports.log(
      `[plan-fallback] the move of ${flight.employeeId} to ${flight.toAccount} ended without moving them (${record.phase})`
    );
    this.ports.audit({
      admin: flight.actor,
      action: 'plan-fallback-move-failed',
      target: flight.employeeId,
      detail: { moveId: flight.moveId, kind: flight.kind, to: flight.toAccount, phase: record.phase },
    });
  }

  /** Who may be looked at: in the office, in a laptop, on a plan, and not being moved. */
  #watched(employee: FallbackEmployee): boolean {
    return (
      employee.inOffice &&
      employee.docker &&
      !employee.bindingMigration &&
      !!employee.plan &&
      !this.#open.has(employee.id) &&
      this.#state.inFlight?.employeeId !== employee.id
    );
  }

  /** One read of each watched agent's screen: refusals, and extra (paid) usage on its plan. */
  async #look(employees: readonly FallbackEmployee[], now: number): Promise<void> {
    for (const employee of employees) {
      if (!this.#watched(employee)) {
        this.#runs.delete(employee.id);
        this.#limits.forget(employee.id);
        continue;
      }
      if (this.ports.turn(employee).turn === 'working') {
        this.#runs.delete(employee.id);
        this.#stale.delete(employee.id);
        this.#limits.forget(employee.id);
        continue;
      }
      const screen = await this.ports.screen(employee).catch(() => null);
      this.#limits.observe(employee.id, employee.plan!.id, screen, now);
      const stale = screen !== null && this.#stale.get(employee.id) === digest(bottomRows(screen));
      if (!stale) this.#stale.delete(employee.id);
      const reading = stale ? null : readPlanScreen(screen, now, this.ports.glyph(employee));
      const run = nextRefusalRun(this.#runs.get(employee.id), reading, employee.plan!.id, now);
      if (run) this.#runs.set(employee.id, run);
      else this.#runs.delete(employee.id);
      if (reading && reading.kind !== 'limit' && reading.extraUsage)
        this.#rememberMoney(employee.plan!.id, 'extra-usage', now);
    }
  }

  #rememberMoney(accountId: string, seen: 'extra-usage' | 'limit', now: number): void {
    const at = this.#money.note(accountId, seen, now, this.#state.extraUsage[accountId]);
    if (at == null) return;
    this.#state = { ...this.#state, extraUsage: { ...this.#state.extraUsage, [accountId]: at } };
    this.#dirty = true;
  }

  #needsPlans(employees: readonly FallbackEmployee[]): boolean {
    return (
      Object.keys(this.#state.placements).length > 0 ||
      Object.values(this.#state.marks).some((mark) => mark.clearedAt === undefined) ||
      [...this.#runs.values()].some((run) => refusalHolds(run, this.policy)) ||
      // Every plan someone works on: its reading says when it reaches its usage limit.
      employees.some((employee) => this.#watched(employee))
    );
  }

  /** What this pass found of each plan that someone works on: unusable (and why), usable, or nothing either way. */
  #evidence(
    employees: readonly FallbackEmployee[],
    readings: readonly FallbackPlanReading[] | undefined,
    now: number
  ): { bad: Map<string, { kind: 'signed-out' | 'refused'; reason: string }>; good: Map<string, Evidence> } {
    const bad = new Map<string, { kind: 'signed-out' | 'refused'; reason: string }>(),
      good = new Map<string, Evidence>();
    // `working`: an agent on the plan is in a turn, so the provider serves it. `signed-in`: a sign-in of it works,
    // which says nothing of a provider that refuses a signed-in plan.
    const better = (id: string, value: Evidence) => good.set(id, good.get(id) === 'working' ? 'working' : value);
    for (const employee of employees.filter((row) => this.#watched(row))) {
      const plan = employee.plan!;
      if (this.ports.turn(employee).turn === 'working') better(plan.id, 'working');
      if (plan.provider === 'anthropic' && this.ports.signedInSomewhere(plan.id)) better(plan.id, 'signed-in');
      if (plan.provider === 'anthropic' && this.ports.signedInNowhere(plan.id))
        bad.set(plan.id, { kind: 'signed-out', reason: 'signed in nowhere' });
      const run = this.#runs.get(employee.id);
      if (refusalHolds(run, this.policy) && run!.accountId === plan.id && bad.get(plan.id)?.kind !== 'signed-out')
        bad.set(plan.id, { kind: 'refused', reason: run!.reason });
    }
    for (const reading of readings ?? []) {
      if (reading.provider === 'anthropic') continue;
      const watched = employees.some((row) => this.#watched(row) && row.plan!.id === reading.id);
      if (!reading.signedOut || !watched) this.#signedOutSince.delete(reading.id);
      else if (!this.#signedOutSince.has(reading.id)) this.#signedOutSince.set(reading.id, now);
      if (reading.signedIn && watched) better(reading.id, 'signed-in');
      const since = this.#signedOutSince.get(reading.id);
      if (since !== undefined && now - since >= this.policy.signedOutPersistMs)
        bad.set(reading.id, { kind: 'signed-out', reason: 'signed out' });
    }
    // A plan signed in nowhere is so whatever runs on it: a running client goes on until its next request. A
    // refusal on one screen is not the plan's while another agent on it is served.
    for (const [id, found] of bad)
      if (found.kind === 'refused' && good.get(id) === 'working') bad.delete(id);
      else good.delete(id);
    return { bad, good };
  }

  async #updateMarks(
    employees: readonly FallbackEmployee[],
    readings: readonly FallbackPlanReading[] | undefined,
    now: number
  ): Promise<void> {
    const { bad, good } = this.#evidence(employees, readings, now);
    const marks = { ...this.#state.marks };
    for (const [id, found] of bad) marks[id] = raise(marks[id], found, now);
    for (const [id, mark] of Object.entries(marks)) {
      if (mark.clearedAt !== undefined) {
        if (now - mark.clearedAt > 7 * 24 * HOUR) delete marks[id];
        continue;
      }
      if (bad.has(id)) continue;
      const seen = good.get(id),
        usable = seen === 'working' || (seen === 'signed-in' && mark.kind === 'signed-out');
      if (usable || (await this.#signedInAgain(id, mark, now))) marks[id] = { ...mark, clearedAt: now };
    }
    await this.#dropStaleRefusals(employees, marks);
    if (JSON.stringify(marks) !== JSON.stringify(this.#state.marks)) {
      this.#state = { ...this.#state, marks };
      this.#dirty = true;
    }
  }

  /**
   * An unusable plan nobody can be watched on is taken as usable again once the owner signed it in on the Plans page
   * after it was last found unusable (`ownerSignedInAt`; a token refresh does not count), or, without that, after a long wait that doubles with each
   * time it turned out unusable again soon after: the move back is then the only way to find out.
   */
  async #signedInAgain(id: string, mark: PlanFallbackMark, now: number): Promise<boolean> {
    const wait = Math.min(mark.strikes, 8) * 6 * HOUR;
    if (now - mark.lastAt < wait) return false;
    const signedIn = this.#ownerSignedInAt(id);
    if (signedIn !== undefined && signedIn > mark.lastAt) return true;
    return now - mark.lastAt >= PROBE_MS * 2 ** Math.min(mark.strikes, 3);
  }

  #ownerSignedInAt(accountId: string): number | undefined {
    try {
      return this.ports.ownerSignedInAt(accountId);
    } catch {
      return undefined;
    }
  }

  /** A refusal on screen from before the owner's latest sign-in of the plan says nothing about it now. */
  async #dropStaleRefusals(employees: readonly FallbackEmployee[], marks: PlanFallbackState['marks']): Promise<void> {
    for (const [employeeId, run] of this.#runs) {
      const changed = this.#ownerSignedInAt(run.accountId);
      if (changed === undefined || changed <= run.since) continue;
      this.#runs.delete(employeeId);
      const employee = employees.find((row) => row.id === employeeId);
      const screen = employee ? await this.ports.screen(employee).catch(() => null) : null;
      if (screen !== null) this.#stale.set(employeeId, digest(bottomRows(screen)));
      const mark = marks[run.accountId];
      if (mark && mark.clearedAt === undefined && mark.kind === 'refused' && changed > mark.lastAt)
        marks[run.accountId] = { ...mark, clearedAt: this.ports.now() };
    }
  }

  /** An employee the office moved who is now on another plan was moved by someone else: they stay there. */
  #forgetMovedByOthers(employees: readonly FallbackEmployee[]): void {
    const placements = { ...this.#state.placements };
    for (const [id, placement] of Object.entries(placements)) {
      const employee = employees.find((row) => row.id === id);
      if (employee && (this.#state.inFlight?.employeeId === id || this.#open.has(id))) continue;
      if (employee?.plan?.id === placement.movedTo) continue;
      delete placements[id];
      const where = !employee
        ? 'is no longer registered'
        : employee.plan?.id === placement.originalAccountId
          ? 'is on their own plan again'
          : 'was moved by someone else; the office leaves them where they are';
      this.ports.log(`[plan-fallback] ${id} ${where}`);
      this.ports.audit({
        admin: 'office supervisor',
        action: 'plan-fallback-forget',
        target: id,
        detail: { original: placement.originalAccountId, movedTo: placement.movedTo, now: employee?.plan?.id ?? null },
      });
    }
    if (Object.keys(placements).length !== Object.keys(this.#state.placements).length) {
      this.#state = { ...this.#state, placements };
      this.#dirty = true;
    }
  }

  /** Why the office does not move this employee now, or undefined when it may try. */
  #held(employee: FallbackEmployee, now: number, grant: PlanMoveGrant = 'unusable'): string | undefined {
    if (!this.ports.granted(employee.owner, grant))
      return grant === 'limit'
        ? 'the company setting supervisorPlanLimitMove (or supervisorPlanFallback, supervisorEnabled or supervisorAutoRepair) is off'
        : 'the company setting supervisorPlanFallback (or supervisorEnabled or supervisorAutoRepair) is off';
    if (!employee.inOffice) return 'they are out of the office, and the office moves nobody who is';
    if (!employee.docker || employee.bindingMigration) return 'they do not work in a laptop of their own right now';
    if (this.#open.has(employee.id)) return 'a plan move of theirs is open';
    if (this.#state.inFlight || this.#requesting) return 'another move the office requested has to finish first';
    const busy = this.ports.busy(employee);
    if (busy) return `another step is running: ${busy}`;
    const last = this.#state.lastMoveAt[employee.id];
    if (last !== undefined && now - last < this.policy.employeeSpacingMs)
      return 'the office moves one employee at most once an hour';
    if ((this.#retryAt.get(employee.id) ?? 0) > now) return 'the last request was refused; it is asked again shortly';
    const gate = this.#gate(employee, now);
    return gate.ok ? undefined : gate.waitingFor;
  }

  async #decide(employees: readonly FallbackEmployee[], now: number): Promise<void> {
    let plans: FallbackPlan[] | undefined;
    const read = async () => (plans ??= await this.#plans(employees, false));
    for (const employee of [...employees].sort((a, b) => (a.id < b.id ? -1 : a.id > b.id ? 1 : 0))) {
      const plan = employee.plan;
      if (!plan) continue;
      const mark = this.#active(plan.id),
        limit = this.#limits.of(plan.id),
        placement = this.#state.placements[employee.id];
      if (this.#state.inFlight?.employeeId === employee.id) this.#reportMoving(employee, this.#state.inFlight);
      else if (mark && this.#showsRefusal(employee, mark)) await this.#away(employee, mark, await read(), now);
      else if (limit && employee.inOffice && employee.docker) await this.#offLimit(employee, limit, await read(), now);
      else if (placement && placement.movedTo === plan.id) await this.#back(employee, placement, await read(), now);
    }
  }

  #reportMoving(employee: FallbackEmployee, flight: PlanFallbackInFlight): void {
    this.#reports.set(employee.id, {
      employeeId: employee.id,
      state: flight.kind === 'back' ? 'moving-back' : 'moving',
      plan: flight.kind === 'back' ? flight.toLabel : flight.fromLabel,
      sentence: `The office is moving them from ${quoted(flight.fromLabel)} to ${quoted(flight.toLabel)} (${flight.reason}).`,
      since: flight.at,
    });
  }

  async #away(employee: FallbackEmployee, mark: PlanFallbackMark, plans: FallbackPlan[], now: number): Promise<void> {
    const plan = employee.plan!,
      unusable = this.#unusable(mark);
    const choice = await chooseFallbackTarget({
      currentAccountId: plan.id,
      currentProvider: plan.provider,
      plans,
      failed: new Map(Object.entries(this.#state.failed[employee.id] ?? {})),
      now,
      policy: this.policy,
      lastResort: true,
    });
    const needsOwner = `Sign the plan ${quoted(plan.label)} in again (Plans).`;
    const held = choice.target ? this.#held(employee, now) : undefined;
    if (choice.target && !held) {
      const reason = mark.kind === 'signed-out' ? 'it is signed in nowhere' : mark.reason;
      try {
        await this.requestPlanMove({ employeeId: employee.id, toAccount: choice.target.id, reason, kind: 'away' });
        if (this.#state.inFlight) return this.#reportMoving(employee, this.#state.inFlight);
      } catch (error) {
        this.ports.log(`[plan-fallback] ${employee.id}: the move was not started (${describe(error)})`);
      }
    }
    const sentence = choice.target
      ? `Their plan ${quoted(plan.label)} cannot be used (${unusableWords(unusable)}). The office moves them to ` +
        `${quoted(choice.target.label)}; it is waiting because ${held ?? 'the move service did not accept the move yet'}.`
      : describeWaiting(plan.label, unusable, choice);
    this.#reports.set(employee.id, {
      employeeId: employee.id,
      state: 'waiting',
      plan: plan.label,
      sentence,
      since: mark.since,
      needsOwner,
    });
  }

  async #back(
    employee: FallbackEmployee,
    placement: PlanFallbackState['placements'][string],
    plans: FallbackPlan[],
    now: number
  ): Promise<void> {
    const original = plans.find((row) => row.id === placement.originalAccountId);
    const ahead = this.#backAheadFit(employee, placement, plans, now);
    const [strict] = original ? await targetRefusals({
      plans: [original],
      now,
      policy: this.policy,
      failed: new Map(Object.entries(this.#state.failed[employee.id] ?? {})),
      refuse: (plan) => this.#limitRefusal(plan) ?? ahead.settling,
      fit: ahead.fit,
    }) : [];
    const originalMark = this.#active(placement.originalAccountId);
    const refusal = original
      ? (strict?.why ?? this.#limitRefusal(original))
      : 'it is no longer listed';
    const limit = placement.cause !== undefined;
    const report = (sentence: string, needsOwner?: string): void => {
      this.#reports.set(employee.id, {
        employeeId: employee.id,
        state: 'moved',
        plan: placement.originalLabel,
        sentence,
        since: placement.movedAt,
        ...(needsOwner ? { needsOwner } : {}),
      });
    };
    const moved = `The office moved them off their own plan ${quoted(placement.originalLabel)} to ${quoted(placement.movedToLabel)}.`;
    if (originalMark)
      return report(
        `${moved} It moves them back once ${quoted(placement.originalLabel)} can be used again.`,
        `Sign the plan ${quoted(placement.originalLabel)} in again (Plans).`
      );
    const held = refusal ?? this.#held(employee, now);
    if (!held)
      try {
        await this.requestPlanMove({
          employeeId: employee.id,
          toAccount: placement.originalAccountId,
          reason: limit ? 'their own plan has room again' : 'their own plan can be used again',
          kind: 'back',
        });
        if (this.#state.inFlight) return this.#reportMoving(employee, this.#state.inFlight);
      } catch (error) {
        this.ports.log(`[plan-fallback] ${employee.id}: the move back was not started (${describe(error)})`);
      }
    report(
      limit && refusal
        ? `${moved} It moves them back once ${quoted(placement.originalLabel)} has room again (now ${refusal}).`
        : `${moved} Their own plan ${limit ? 'has room' : 'can be used'} again. The move back is waiting because ` +
            `${held ?? 'the move service did not accept it yet'}.`
    );
  }

  /**
   * An employee on a plan at its usage limit, with the reset further away than the office waits for: moved, between
   * turns, to the plan the fixed rule chooses (the last resort included, never one at its limit). When no move can be
   * made or the office's own requests keep failing, the escalations are told (`PlanLimits.report`), and when only the
   * owner can add room the report says so.
   */
  async #offLimit(
    employee: FallbackEmployee,
    limit: PlanExhaustion,
    plans: FallbackPlan[],
    now: number
  ): Promise<void> {
    const plan = employee.plan!;
    const choice = await chooseFallbackTarget({
      currentAccountId: plan.id,
      currentProvider: plan.provider,
      plans,
      failed: new Map(Object.entries(this.#state.failed[employee.id] ?? {})),
      now,
      policy: this.policy,
      lastResort: true,
      refuse: (row) => this.#limitRefusal(row),
    });
    const held = choice.target ? this.#held(employee, now, 'limit') : undefined;
    if (choice.target && !held) {
      try {
        const reason = limitReason(plan.label, limit);
        await this.requestPlanMove({ employeeId: employee.id, toAccount: choice.target.id, reason, kind: 'limit' });
        this.#limits.clearRefused(employee.id);
        if (this.#state.inFlight) return this.#reportMoving(employee, this.#state.inFlight);
      } catch (error) {
        this.#limits.noteRefused(employee.id);
        this.ports.log(`[plan-fallback] ${employee.id}: the limit move was not started (${describe(error)})`);
      }
    }
    this.#reportOnLimit(employee, limit, choice, held, now);
  }

  #reportOnLimit(
    employee: FallbackEmployee,
    limit: PlanExhaustion,
    choice: FallbackTargetChoice,
    held: string | undefined,
    now: number
  ): void {
    const plan = employee.plan!,
      since = this.#limits.since(plan.id) ?? now;
    // Only the owner can add room when no plan was passed over for a reason that passes: a move there failed lately.
    const ownerOnly = !choice.target && !choice.passed.some((row) => row.code === 'recent-failure');
    const head = `Their plan ${quoted(plan.label)} ${limitWords(limit)}.`;
    const sentence = choice.target
      ? `${head} The office moves them to ${quoted(choice.target.label)}; it is waiting because ` +
        `${held ?? 'the move service did not accept the move yet'}.`
      : `${head} No other plan qualifies for a move: ` +
        `${choice.passed.map((row) => `${quoted(row.label)}: ${row.why}`).join('; ') || 'there is no other plan'}. ` +
        (ownerOnly
          ? 'They carry on by themselves after the reset.'
          : 'The office keeps looking and asks an agent to look into it.');
    this.#reports.set(employee.id, {
      employeeId: employee.id,
      state: 'waiting',
      plan: plan.label,
      sentence,
      since,
      ...(ownerOnly ? { needsOwner: OWNER_ADDS_ROOM } : {}),
    });
    // Nobody is asked while the owner switched these moves off, or when only the owner can add room.
    const grantOff = !this.ports.granted(employee.owner, 'limit');
    const stuck =
      !grantOff &&
      !ownerOnly &&
      (!choice.target ||
        this.#limits.refused(employee.id) >= this.#limits.policy.refusedRequests ||
        now - since >= this.#limits.policy.stuckMs);
    this.#limits.report(employee, { stuck, sentence, since, now });
  }

  /** The owner is told about each unusable plan once, and again at most once a day while it lasts. */
  #tell(employees: readonly FallbackEmployee[], now: number): void {
    for (const [id, mark] of Object.entries(this.#state.marks)) {
      if (mark.clearedAt !== undefined) continue;
      const notice = this.#state.notices[id];
      if (notice && notice.since === mark.since && now - notice.at < this.policy.noticeRepeatMs) continue;
      const affected = employees.filter(
        (row) =>
          (row.plan?.id === id && this.#showsRefusal(row, mark)) ||
          this.#state.placements[row.id]?.originalAccountId === id
      );
      if (!affected.length) continue;
      const label = affected.find((row) => row.plan?.id === id)?.plan?.label ?? this.#labelOf(id, affected);
      for (const owner of new Set(affected.map((row) => row.owner))) {
        const rows = affected.filter((row) => row.owner === owner).map((row) => this.#noticeRow(row));
        this.ports.post(owner, describePlanUnusable(label, this.#unusable(mark), rows, !this.ports.granted(owner)));
      }
      this.#state = { ...this.#state, notices: { ...this.#state.notices, [id]: { since: mark.since, at: now } } };
      this.#dirty = true;
    }
  }

  /**
   * One line per plan at its usage limit, in the office room and to the coordinating agents: which limit, when it
   * resets, who is on it and what the office does. Said once per limit (by its reset time, which survives a restart),
   * and again at most once per `noticeRepeatMs` while it lasts.
   */
  #tellLimits(employees: readonly FallbackEmployee[], now: number): void {
    const notices = { ...this.#state.notices };
    for (const key of Object.keys(notices))
      if (key.startsWith(LIMIT_NOTICE) && now - notices[key]!.at > 8 * 24 * HOUR) delete notices[key];
    for (const [id, limit] of this.#limits.entries()) {
      const key = `${LIMIT_NOTICE}${id}`,
        episode = limitEpisode(limit, this.#limits.since(id) ?? now),
        notice = notices[key];
      if (notice && notice.since === episode && now - notice.at < this.policy.noticeRepeatMs) continue;
      const affected = employees.filter((row) => row.plan?.id === id && row.inOffice && row.docker);
      if (!affected.length) continue;
      const label = affected[0]!.plan!.label;
      for (const owner of new Set(affected.map((row) => row.owner))) {
        const mine = affected.filter((row) => row.owner === owner);
        const line = describePlanLimit(
          label,
          limit,
          mine.map((row) => row.name),
          this.#limitOutcome(owner, mine)
        );
        this.ports.post(owner, line);
        this.ports.tellCoordinators?.(owner, line);
      }
      notices[key] = { since: episode, at: now };
    }
    if (JSON.stringify(notices) !== JSON.stringify(this.#state.notices)) {
      this.#state = { ...this.#state, notices };
      this.#dirty = true;
    }
  }

  /**
   * One line per plan on course to run out, in the office room and to the coordinating agents, before it does: when,
   * how long before its reset, and what the office does. Said once per reset, and again at most once per
   * `noticeRepeatMs` while it lasts.
   */
  #tellForecasts(employees: readonly FallbackEmployee[], now: number): void {
    const notices = { ...this.#state.notices };
    for (const key of Object.keys(notices))
      if (key.startsWith(FORECAST_NOTICE) && now - notices[key]!.at > 8 * 24 * HOUR) delete notices[key];
    for (const [id, spread] of this.#spreads) {
      const short = spread.forecast.short!,
        key = `${FORECAST_NOTICE}${id}`,
        episode = Math.round(short.resetAt / HOUR) * HOUR,
        notice = notices[key];
      if (notice && notice.since === episode && now - notice.at < this.forecastPolicy.noticeRepeatMs) continue;
      const on = employees.filter((row) => row.plan?.id === id && row.inOffice && row.docker);
      for (const owner of new Set(on.map((row) => row.owner))) {
        const outcome: ForecastNoticeOutcome = !this.ports.granted(owner, 'rebalance')
          ? { kind: 'grant-off' }
          : spread.room
            ? { kind: 'moving', count: Math.max(1, spread.need - spread.moved) }
            : { kind: 'no-room' };
        const line = describeForecast(on[0]!.plan!.label, spread.forecast, on.length, outcome);
        this.ports.post(owner, line);
        this.ports.tellCoordinators?.(owner, line);
      }
      notices[key] = { since: episode, at: now };
    }
    if (JSON.stringify(notices) !== JSON.stringify(this.#state.notices)) {
      this.#state = { ...this.#state, notices };
      this.#dirty = true;
    }
  }

  #limitOutcome(owner: string | undefined, affected: readonly FallbackEmployee[]): LimitNoticeOutcome {
    if (!this.ports.granted(owner, 'limit')) return { kind: 'grant-off' };
    const reports = affected.map((row) => this.#reports.get(row.id));
    if (reports.some((row) => row?.state === 'moving')) return { kind: 'moving' };
    if (reports.every((row) => row?.needsOwner)) {
      let soonest: { label: string; resetAt: number } | undefined;
      for (const [other, limit] of this.#limits.entries()) {
        const label = this.#plansRead?.rows.find((row) => row.id === other)?.label ?? other;
        if (limit.resetAt !== null && (!soonest || limit.resetAt < soonest.resetAt))
          soonest = { label, resetAt: limit.resetAt };
      }
      return { kind: 'owner', ...(soonest ? { soonest } : {}) };
    }
    const escalating = affected.some((row) =>
      this.#limits.reports(new Set([row.id])).some((report) => report.needsHuman !== undefined)
    );
    return escalating ? { kind: 'escalating' } : { kind: 'moving' };
  }

  #labelOf(id: string, affected: readonly FallbackEmployee[]): string {
    for (const row of affected) {
      const placement = this.#state.placements[row.id];
      if (placement?.originalAccountId === id) return placement.originalLabel;
    }
    return id;
  }

  #noticeRow(employee: FallbackEmployee): NoticeEmployee {
    const flight = this.#state.inFlight,
      placement = this.#state.placements[employee.id];
    if (flight?.employeeId === employee.id && flight.kind === 'away')
      return { name: employee.name, movedTo: flight.toLabel, moving: true, otherProvider: this.#otherProvider(flight) };
    if (placement && employee.plan?.id === placement.movedTo)
      return { name: employee.name, movedTo: placement.movedToLabel, otherProvider: false };
    return { name: employee.name };
  }

  #otherProvider(flight: PlanFallbackInFlight): boolean {
    const rows = this.#plansRead?.rows ?? [];
    const from = rows.find((row) => row.id === flight.fromAccount)?.provider,
      to = rows.find((row) => row.id === flight.toAccount)?.provider;
    return !!from && !!to && from !== to;
  }
}

/** A plan found unusable on this pass. A plan found so again within a day of being taken as usable earns a strike. */
function raise(
  mark: PlanFallbackMark | undefined,
  found: { kind: 'signed-out' | 'refused'; reason: string },
  now: number
): PlanFallbackMark {
  if (mark && mark.clearedAt === undefined) return { ...mark, kind: found.kind, reason: found.reason, lastAt: now };
  const strikes = mark?.clearedAt !== undefined && now - mark.clearedAt < STRIKE_WINDOW_MS ? mark.strikes + 1 : 0;
  return { kind: found.kind, reason: found.reason, since: now, lastAt: now, strikes };
}

const iso = (at: number) => new Date(at).toISOString();

/** The office-room line for a move requested here that arrived. `cause`: why the employee was moved off their plan. */
function arrivalLine(name: string, flight: PlanFallbackInFlight, cause: 'limit' | 'rebalance' | undefined): string {
  const from = quoted(flight.fromLabel),
    to = quoted(flight.toLabel);
  switch (flight.kind) {
    case 'back':
      return cause !== undefined
        ? `The plan ${to} has room again: the office moved ${name} back to it from ${from}.`
        : `The plan ${to} can be used again: the office moved ${name} back to it from ${from}.`;
    case 'away':
      return `The office moved ${name} from ${from} to ${to} because ${from} cannot be used (${flight.reason}).`;
    case 'limit':
      return `The office moved ${name} from ${from} to ${to}: ${flight.reason}.`;
    case 'rebalance':
      return `The office moved ${name} from ${from} to ${to} ahead of its limit: ${flight.reason}.`;
    case 'choice':
      return `${name} was moved from ${from} to ${to} at the request of ${flight.actor}: ${flight.reason}.`;
  }
}

/** The key prefix in `notices` of the owner's line about a plan at its usage limit. */
const LIMIT_NOTICE = 'limit:';
/** The key prefix in `notices` of the line about a plan on course to run out. */
const FORECAST_NOTICE = 'forecast:';

/** One limit, the same across looks and restarts: its reset to the hour, or when the office first saw it. */
function limitEpisode(limit: PlanExhaustion, since: number): number {
  return limit.resetAt === null ? since : Math.round(limit.resetAt / HOUR) * HOUR;
}

/** The standing grant a move of the office's own of this kind stands on. */
function grantOf(kind: FallbackMoveKind): PlanMoveGrant {
  return kind === 'limit' || kind === 'rebalance' ? kind : 'unusable';
}

/** The moves requested here with one more, kept eight days. */
function ownMovesWith(
  own: PlanFallbackState['ownMoves'],
  moveId: string,
  at: number
): NonNullable<PlanFallbackState['ownMoves']> {
  const kept = Object.entries(own ?? {}).filter(([, when]) => at - when < 8 * 24 * HOUR);
  return Object.fromEntries([...kept, [moveId, at]]);
}

const AUDIT_ACTION: Readonly<Record<FallbackMoveKind, string>> = {
  away: 'plan-fallback-move',
  limit: 'plan-fallback-limit-move',
  rebalance: 'plan-fallback-rebalance-move',
  back: 'plan-fallback-move-back',
  choice: 'plan-move-request',
};

/** The type of a failure and its message when it is the move service's own sentence. Never a path. */
function describe(error: unknown): string {
  if (error instanceof PlanMoveError) return error.message.slice(0, 300);
  if (!error || typeof error !== 'object') return 'unknown failure';
  const value = error as { name?: unknown; code?: unknown };
  const code = typeof value.code === 'string' && /^[A-Z][A-Z0-9_]{1,96}$/.test(value.code) ? value.code : undefined;
  const name = typeof value.name === 'string' && /^[A-Za-z]{1,40}$/.test(value.name) ? value.name : 'Error';
  return code ?? name;
}

export { emptyPlanFallbackState };
