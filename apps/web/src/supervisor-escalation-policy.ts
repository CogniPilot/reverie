/**
 * @fileoverview The last rung of the office supervisor: when its fixed rules have not settled a problem within a
 * bound, the office asks another agent to look into it, the way a person would, through the product's own owner
 * workflows. This file is pure: when an escalation opens and closes, who is asked, what that agent is allowed to
 * do, what it is told, and how its choice of plan is checked. The driver is `supervisor-escalation.ts`.
 *
 * WHO IS ASKED. A colleague of the stuck employee: the employee the owner named in the company setting
 * `supervisorEscalationEmployeeId` when that one is healthy and idle, otherwise the healthiest idle employee on a
 * subscription plan. A temporary agent cannot be started for this without the owner today: a laptop exists only
 * for an employee (it is made from the record of an earlier laptop and an office network the host set up), and a
 * session started outside a laptop would run inside the office container, beside every credential the office
 * holds. An employee already has a laptop of its own, a machine identity the office checks on every request, and
 * a plan that does not spend usage credits. It is briefed in a room of its own.
 *
 * WHAT IT MAY DO. Exactly what `ESCALATION_GRANT` lists, for exactly the one employee the escalation is about, for
 * as long as the escalation is open, and only from the one laptop binding it was granted to. Nothing a title, a
 * room seat or an owner-set list grants is widened by it, and nothing else is granted: no other employee, no
 * credentials, no settings, no deletes, no sign-in, no usage credits, never `/clear` (the input it may send is a
 * closed set of keys, so `/clear` cannot be expressed).
 */
import { STOCK_CLIS } from './config/cli-registry/stock.js';
import type { SupervisorReport } from './employee-supervisor.js';
import { SUPERVISOR_GPU_RETURNED, type SupervisorCondition } from './employee-supervisor-policy.js';

const MINUTE = 60_000;
const HOUR = 60 * MINUTE;

export const ESCALATION_POLICY = {
  /** A report that says a person is needed has stood this long: the agent is asked. */
  needsHumanDwellMs: 5 * MINUTE,
  /** The same not-healthy condition has stood this long with no step of the office left in this round. */
  stuckIdleMs: 30 * MINUTE,
  /** The same not-healthy condition has stood this long while the office still has steps it will take. */
  stuckMs: 2 * HOUR,
  /** Steps that were refused or failed one after the other for the same problem. */
  failedSteps: 3,
  /** Escalations open at once, across the office. */
  maxOpen: 2,
  /** After an escalation closed, the same problem of the same employee is not escalated again for this long. */
  cooldownMs: 6 * HOUR,
  /**
   * An escalation that timed out with its problem unchanged did nothing: another agent is asked this soon after it
   * closed, and the same agent again only after `cooldownMs`. The office's own repair steps go on meanwhile.
   */
  noEffectRetryMs: 15 * MINUTE,
  /** After the agent said that only the owner can settle it. */
  needsOwnerCooldownMs: 24 * HOUR,
  /** After the agent that was asked went away (its binding changed, it left the office). */
  fixerLostCooldownMs: 30 * MINUTE,
  /**
   * After any escalation of an employee closed, no problem of theirs is escalated for this long: the code of a
   * problem drifts, so a cooldown kept per problem alone lets the same employee be escalated again soon.
   */
  employeeFloorMs: 2 * HOUR,
  /** The same floor after the agent said that only the owner can settle it. */
  needsOwnerEmployeeFloorMs: 24 * HOUR,
  /** Healthy this long without a break closes the escalation as recovered. */
  healthyCloseMs: 10 * MINUTE,
  /** An escalation that is still open this long after it opened closes as timed out. */
  deadlineMs: 2 * HOUR,
  /** Steps kept on one escalation. */
  maxSteps: 40,
  /** Closed escalations kept for the record. */
  maxClosed: 64,
  /** The same advice about a plan the office does not have is told to the owner at most once in this long. */
  ownerPlanNoticeMs: 24 * HOUR,
} as const;
export type EscalationPolicy = typeof ESCALATION_POLICY;

/** Why an escalation was opened. */
export type EscalationTrigger = 'needs-human' | 'stood' | 'failed-steps';
/** How an escalation ended. */
export type EscalationOutcome =
  | 'fixed'
  | 'needs-owner'
  | 'recovered'
  | 'timed-out'
  | 'fixer-lost'
  | 'withdrawn'
  | 'switched-off';

/**
 * What the grant of an escalation covers, for its one employee:
 * - `recoverEmployees`: the reads and retries of the recovery grant (`CompanyService.recoveryAction`): the laptop
 *   read (`docker-policy`, `docker-continuation/observe`), a wake, a terminal reconnect, continuing or repairing the
 *   recorded laptop operation. Never attendance, never a change to resource limits, never the pool every laptop
 *   shares (`CompanyService.sharedPoolRecoveryAction` takes the owner-granted permission only), never another
 *   employee;
 * - `manageModels`: the employee's model through the model service (it types `/model` only at an idle, empty
 *   composer);
 * - `movePlan`: a forced plan move through the plan-move service, only to the plan recorded as the escalation's
 *   choice, which must be signed in (`checkPlanChoice`). The paid-dispatch fences of the move are unchanged;
 * - `input`: `compact` or `escape`, typed by the office through the escalation route;
 * - `rebuild`: the supervisor's own rebuild step, under its own bounds (`EmployeeSupervisor.requestRebuild`).
 */
export type EscalationPermission = 'recoverEmployees' | 'manageModels' | 'movePlan' | 'input' | 'rebuild';
export const ESCALATION_GRANT: readonly EscalationPermission[] = Object.freeze([
  'recoverEmployees',
  'manageModels',
  'movePlan',
  'input',
  'rebuild',
]);
/** The only input an escalation agent can have typed. `/clear` is not among them and cannot be expressed. */
export const ESCALATION_KEYS = ['compact', 'escape'] as const;
export type EscalationKey = (typeof ESCALATION_KEYS)[number];

/** One exact employee binding. */
export interface EscalationBinding {
  readonly employeeId: string;
  readonly sessionId: string;
  readonly sessionGeneration: number;
}
export interface EscalationActor extends EscalationBinding {
  readonly name: string;
}
/** Something that happened on an escalation: a supervisor step before it, a grant used, an action, a choice. */
export interface EscalationStep {
  readonly at: number;
  readonly kind: string;
  readonly outcome?: string;
  readonly detail?: string;
}
/** A plan the office does not have, that the agent judged best. Told to the owner once. */
export interface BetterPlan {
  readonly label: string;
  readonly url: string;
  readonly reason: string;
}
export interface PlanChoice {
  readonly at: number;
  readonly accountId: string;
  readonly label: string;
  readonly reason: string;
  readonly better?: BetterPlan;
  /** The owner was told about `better` in the office room. */
  readonly ownerTold?: true;
}
export interface SupervisorEscalation {
  readonly id: string;
  readonly owner?: string;
  readonly employeeId: string;
  readonly employeeName: string;
  /** The binding the employee had when the escalation opened. A plan move gives it a new one; the grant follows the employee. */
  readonly sessionId: string;
  readonly sessionGeneration: number;
  readonly fingerprint: string;
  readonly condition: SupervisorCondition;
  readonly code?: string;
  readonly sentence: string;
  readonly trigger: EscalationTrigger;
  readonly openedAt: number;
  readonly deadlineAt: number;
  readonly fixer: EscalationActor;
  readonly roomId?: string;
  readonly briefedAt?: number;
  readonly grant: {
    readonly id: string;
    readonly permissions: readonly EscalationPermission[];
    readonly revokedAt?: number;
  };
  readonly healthySince?: number;
  readonly planChoice?: PlanChoice;
  /** The plan move the agent asked for through the escalation (the plan fallback's move id, once it was given). */
  readonly planMove?: {
    readonly at: number;
    readonly accountId: string;
    readonly moveId?: string;
    /**
     * The move waits: another move the office requested was in flight when the agent asked (its id, where known).
     * The agent is told in its room once that move has ended, and asks again (`SupervisorEscalations`).
     */
    readonly queuedBehind?: string;
  };
  /** The supervisor's own steps for this problem before the escalation opened, for the brief. */
  readonly before: readonly EscalationStep[];
  /** What happened on the escalation: the grant used, the agent's actions, its choice, the close. */
  readonly steps: readonly EscalationStep[];
  readonly closedAt?: number;
  readonly outcome?: EscalationOutcome;
  readonly reason?: string;
}
/** Steps refused or failed in a row for one problem of one employee, and the recent steps for the brief. */
export interface EscalationStreak {
  readonly fingerprint: string;
  readonly count: number;
  readonly lastAt: number;
  readonly steps: readonly EscalationStep[];
}
export interface EscalationCooldown {
  readonly employeeId: string;
  /** The problem, or `EMPLOYEE_FLOOR` for every problem of the employee. */
  readonly fingerprint: string;
  readonly until: number;
  /** Only this agent is not asked about the problem until then; another may be. */
  readonly fixerId?: string;
}

/** The fingerprint of a cooldown that holds for every problem of one employee. No problem has it. */
export const EMPLOYEE_FLOOR = '*';
export interface EscalationState {
  readonly escalations: readonly SupervisorEscalation[];
  readonly cooldowns: readonly EscalationCooldown[];
  readonly streaks: Readonly<Record<string, EscalationStreak>>;
  /** When the owner was last told about a plan the office does not have, by its label. */
  readonly planNotices: Readonly<Record<string, number>>;
}
export const EMPTY_ESCALATION_STATE: EscalationState = Object.freeze({
  escalations: Object.freeze([]),
  cooldowns: Object.freeze([]),
  streaks: Object.freeze({}),
  planNotices: Object.freeze({}),
});

/** States that never escalate: nothing is wrong, the owner chose it, or something is in progress. */
const QUIET: ReadonlySet<SupervisorCondition> = new Set<SupervisorCondition>([
  'healthy',
  'owner-stopped',
  'starting',
  'move-in-progress',
  'waiting-first-run-screen',
]);
/** Codes of conditions that are no fault: a laptop that runs without the GPU and waits to be given it back. */
const QUIET_CODES: ReadonlySet<string> = new Set([SUPERVISOR_GPU_RETURNED]);

/** What one problem of one employee is, for cooldowns and streaks. */
export function escalationFingerprint(report: Pick<SupervisorReport, 'condition' | 'code'>): string {
  return `${report.condition}:${report.code ?? ''}`.slice(0, 200);
}

/** A step of the supervisor is running for the employee. Nothing escalates beside it. */
function stepRunning(report: SupervisorReport): boolean {
  return report.last?.outcome === 'issued';
}

/** Why the agent should be asked now, or undefined. See `ESCALATION_POLICY` for the bounds. */
export function escalationTrigger(
  report: SupervisorReport,
  streak: EscalationStreak | undefined,
  now: number,
  policy: EscalationPolicy = ESCALATION_POLICY
): EscalationTrigger | undefined {
  if (QUIET.has(report.condition) || QUIET_CODES.has(report.code ?? '') || stepRunning(report)) return undefined;
  const since = report.since ?? report.checkedAt;
  if (report.needsHuman && now - since >= policy.needsHumanDwellMs) return 'needs-human';
  if (streak && streak.fingerprint === escalationFingerprint(report) && streak.count >= policy.failedSteps)
    return 'failed-steps';
  return now - since >= (report.next ? policy.stuckMs : policy.stuckIdleMs) ? 'stood' : undefined;
}

/**
 * The streak after one more report. A step that came back refused or failed adds one; a step that was done ends the
 * streak; a step that found the employee busy tried nothing and changes nothing. Each step is counted once.
 */
export function nextStreak(
  previous: EscalationStreak | undefined,
  report: SupervisorReport
): EscalationStreak | undefined {
  const last = report.last;
  if (!last || last.outcome === 'issued' || (previous && previous.lastAt >= last.at)) return previous;
  const fingerprint = escalationFingerprint(report);
  const step: EscalationStep = {
    at: last.at,
    kind: last.action,
    outcome: last.outcome,
    ...(last.detail ? { detail: redact(last.detail, 200) } : {}),
  };
  const steps = [...(previous?.steps ?? []), step].slice(-8);
  if (last.outcome === 'busy') return { fingerprint, count: previous?.count ?? 0, lastAt: last.at, steps };
  if (last.outcome === 'done') return { fingerprint, count: 0, lastAt: last.at, steps };
  const count = previous?.fingerprint === fingerprint ? previous.count + 1 : 1;
  return { fingerprint, count, lastAt: last.at, steps };
}

/** Why no escalation may be opened for this problem now, or undefined when one may. */
export function escalationRefusal(
  state: EscalationState,
  employeeId: string,
  fingerprint: string,
  now: number,
  policy: EscalationPolicy = ESCALATION_POLICY
): 'open' | 'office-limit' | 'cooldown' | undefined {
  const open = state.escalations.filter((row) => row.closedAt === undefined);
  if (open.some((row) => row.employeeId === employeeId)) return 'open';
  if (open.length >= policy.maxOpen) return 'office-limit';
  if (
    state.cooldowns.some(
      (row) =>
        row.fixerId === undefined &&
        row.employeeId === employeeId &&
        (row.fingerprint === fingerprint || row.fingerprint === EMPLOYEE_FLOOR) &&
        row.until > now
    )
  )
    return 'cooldown';
  return undefined;
}

/** How long no problem of the employee is escalated after an escalation of theirs ended this way. */
export function employeeFloorAfter(outcome: EscalationOutcome, policy: EscalationPolicy = ESCALATION_POLICY): number {
  if (outcome === 'needs-owner') return policy.needsOwnerEmployeeFloorMs;
  if (outcome === 'fixer-lost' || outcome === 'withdrawn' || outcome === 'switched-off') return 0;
  return policy.employeeFloorMs;
}

/** How long the same problem is not escalated again after an escalation ended this way. */
export function cooldownAfter(outcome: EscalationOutcome, policy: EscalationPolicy = ESCALATION_POLICY): number {
  if (outcome === 'needs-owner') return policy.needsOwnerCooldownMs;
  if (outcome === 'fixer-lost') return policy.fixerLostCooldownMs;
  if (outcome === 'withdrawn' || outcome === 'switched-off') return 0;
  return policy.cooldownMs;
}

/** What the driver knows about the employee and the agent of an open escalation, read now. */
export interface EscalationCloseFacts {
  readonly enabled: boolean;
  /** The employee is on the books and meant to be in the office. */
  readonly targetInOffice: boolean;
  readonly targetKnown: boolean;
  /** The agent asked still has exactly the binding it was granted to and is in the office. */
  readonly fixerCurrent: boolean;
  readonly report?: SupervisorReport;
}

/** Whether an open escalation ends now, and how. The agent's own report closes it through `close` instead. */
export function escalationClosing(
  escalation: SupervisorEscalation,
  facts: EscalationCloseFacts,
  now: number,
  policy: EscalationPolicy = ESCALATION_POLICY
): { readonly outcome: EscalationOutcome; readonly reason: string } | undefined {
  if (!facts.enabled) return { outcome: 'switched-off', reason: 'the owner switched escalations off' };
  if (!facts.targetKnown) return { outcome: 'withdrawn', reason: 'the employee is no longer on the books' };
  if (!facts.targetInOffice)
    return { outcome: 'withdrawn', reason: 'the owner stopped the employee or sent them out of the office' };
  if (!facts.fixerCurrent)
    return { outcome: 'fixer-lost', reason: `${escalation.fixer.name} is no longer available with the same binding` };
  if (escalation.healthySince !== undefined && now - escalation.healthySince >= policy.healthyCloseMs)
    return { outcome: 'recovered', reason: 'the employee has been healthy for ten minutes' };
  if (now >= escalation.deadlineAt) return { outcome: 'timed-out', reason: 'the escalation was open for two hours' };
  return undefined;
}

/** The healthy clock of an open escalation after one more report. */
export function trackHealthy(escalation: SupervisorEscalation, report: SupervisorReport | undefined, now: number) {
  if (report?.condition === 'healthy') return escalation.healthySince ?? now;
  return undefined;
}

// ─── Who is asked ─────────────────────────────────────────────────────────────

export interface FixerCandidate extends EscalationActor {
  readonly owner?: string;
  readonly inOffice: boolean;
  /** The supervisor's last condition for this employee. */
  readonly condition?: SupervisorCondition;
  /** Since when the employee has been healthy without a break, where known. */
  readonly healthySince?: number;
  /** The office terminal shows the agent between turns. */
  readonly idle: boolean;
  /** The model the agent runs now, where known. */
  readonly model?: string;
  /** On a subscription plan, not a paid endpoint: the agent's work spends no usage credits. */
  readonly subscription: boolean;
  /** Already the subject or the agent of an open escalation. */
  readonly engaged: boolean;
}

/** A rough order of models by what they can do, best first. Unknown models come last. */
const MODEL_ORDER: readonly RegExp[] = [/opus|fable/i, /gpt-5|codex/i, /sonnet/i, /haiku|mini/i];
export function modelRank(model: string | undefined): number {
  if (!model) return MODEL_ORDER.length;
  const index = MODEL_ORDER.findIndex((pattern) => pattern.test(model));
  return index < 0 ? MODEL_ORDER.length : index;
}

function eligibleFixer(candidate: FixerCandidate, target: { employeeId: string; owner?: string }): boolean {
  return (
    candidate.employeeId !== target.employeeId &&
    candidate.owner === target.owner &&
    candidate.inOffice &&
    candidate.condition === 'healthy' &&
    candidate.idle &&
    candidate.subscription &&
    !candidate.engaged
  );
}

/**
 * The agent to ask: the designated employee when it can be asked now, otherwise the best eligible one. With a model
 * named in the settings only agents on that model are asked; otherwise the best model first, then the longest
 * healthy, then by name. Undefined when nobody can be asked now.
 */
export function chooseFixer(
  candidates: readonly FixerCandidate[],
  target: { readonly employeeId: string; readonly owner?: string },
  settings: { readonly employeeId?: string; readonly model?: string }
): FixerCandidate | undefined {
  const eligible = candidates.filter((row) => eligibleFixer(row, target));
  const designated = settings.employeeId ? eligible.find((row) => row.employeeId === settings.employeeId) : undefined;
  if (designated) return designated;
  const model = settings.model;
  const pool = model ? eligible.filter((row) => row.model === model) : eligible;
  return [...pool].sort(
    (a, b) =>
      modelRank(a.model) - modelRank(b.model) ||
      (a.healthySince ?? Number.MAX_SAFE_INTEGER) - (b.healthySince ?? Number.MAX_SAFE_INTEGER) ||
      a.name.localeCompare(b.name)
  )[0];
}

// ─── The grant ────────────────────────────────────────────────────────────────

/**
 * Whether an open escalation lets this caller do this to this employee. The caller must be exactly the agent it was
 * granted to (employee, session and generation), the employee must be the one it is about, and the permission must
 * be on the grant. A plan move must go to the plan recorded as the escalation's choice, which must still be signed
 * in, and only while the escalation's own move request is being made or that move is in flight (`moving`): a move
 * the agent forced past the plan fallback's checks is refused. Everything else is refused.
 */
export function escalationPermits(
  escalation: SupervisorEscalation,
  caller: EscalationBinding,
  targetEmployeeId: string,
  permission: EscalationPermission,
  context: {
    readonly toAccount?: string;
    readonly signedIn?: (accountId: string) => boolean;
    readonly moving?: boolean;
  } = {}
): boolean {
  if (escalation.closedAt !== undefined || escalation.grant.revokedAt !== undefined) return false;
  if (escalation.employeeId !== targetEmployeeId || !escalation.grant.permissions.includes(permission)) return false;
  const fixer = escalation.fixer;
  if (
    fixer.employeeId !== caller.employeeId ||
    fixer.sessionId !== caller.sessionId ||
    fixer.sessionGeneration !== caller.sessionGeneration
  )
    return false;
  if (permission !== 'movePlan') return true;
  const choice = escalation.planChoice?.accountId;
  return !!choice && context.toAccount === choice && context.signedIn?.(choice) === true && context.moving === true;
}

// ─── Plans ────────────────────────────────────────────────────────────────────

/** One plan the office has, as the agent is shown it. */
export interface EscalationPlan {
  readonly id: string;
  readonly label: string;
  readonly provider: string;
  readonly signedIn: boolean;
  readonly status: string;
  /** The usage the office reads for it, in a few words, where it reads any. */
  readonly usage?: string;
  /** Billed per use rather than a subscription: never chosen. */
  readonly payPerUse: boolean;
  /** Extra (paid) usage was seen on it within the plan fallback's week: never chosen. */
  readonly extraUsage: boolean;
  /** Why the plan fallback's fixed rule would not move an employee there now (room, a recent failure …). */
  readonly notTarget?: string;
  /** The employee runs on it now. */
  readonly current: boolean;
}
export interface PlanChoiceInput {
  readonly accountId: string;
  readonly reason: string;
  readonly better?: BetterPlan;
}
export type PlanChoiceCheck =
  | { readonly ok: true; readonly plan: EscalationPlan }
  | { readonly ok: false; readonly code: string; readonly message: string };

/**
 * The agent's choice of plan, checked against the plans the office has. It must be one of them and signed in: the
 * office never signs a plan in, subscribes, buys or enables usage credits. A better plan the office does not have
 * is named separately (`better`), with a link the owner can open.
 */
export function checkPlanChoice(plans: readonly EscalationPlan[], input: PlanChoiceInput): PlanChoiceCheck {
  const plan = plans.find((row) => row.id === input.accountId);
  if (!plan)
    return {
      ok: false,
      code: 'ESCALATION_PLAN_UNKNOWN',
      message: 'Choose one of the plans the office has (GET the escalation).',
    };
  if (!plan.signedIn)
    return {
      ok: false,
      code: 'ESCALATION_PLAN_NOT_SIGNED_IN',
      message:
        'That plan is not signed in. The office never signs a plan in: choose a plan that is signed in, and name the ' +
        'better one as "better" so that the owner is told.',
    };
  if (plan.payPerUse || plan.extraUsage)
    return {
      ok: false,
      code: 'ESCALATION_PLAN_SPENDS_MONEY',
      message:
        'That plan is billed per use, or extra (paid) usage was seen on it this week. The office never spends money on ' +
        'a move: choose a subscription plan with no extra usage.',
    };
  if (input.better && !pricingLink(input.better.url))
    return {
      ok: false,
      code: 'ESCALATION_PLAN_LINK',
      message: `Give the better plan as an https link to its provider's own page, on ${pricingDomains().join(', ')}.`,
    };
  return { ok: true, plan };
}

/**
 * The providers' own domains a better-plan link may point to, by the stock CLI that runs on that provider's plans.
 * Data, kept short on purpose: the owner opens this link from a message in his own office room, so a link anywhere
 * else is refused. A subdomain counts (`www.anthropic.com`, `gemini.google.com`).
 */
export const PROVIDER_PRICING_DOMAINS: Readonly<Record<string, readonly string[]>> = Object.freeze({
  claude: Object.freeze(['anthropic.com', 'claude.com']),
  codex: Object.freeze(['openai.com', 'chatgpt.com']),
  gemini: Object.freeze(['google.com']),
});

/** The domains of `PROVIDER_PRICING_DOMAINS` for the providers the CLI registry knows. */
export function pricingDomains(): string[] {
  return STOCK_CLIS.flatMap((entry) => PROVIDER_PRICING_DOMAINS[entry.id as string] ?? []);
}

/** An https link to a provider's own page: no credentials, the standard port, a host on `pricingDomains`. */
export function pricingLink(value: string): boolean {
  try {
    const url = new URL(value);
    if (url.protocol !== 'https:' || url.username || url.password || url.port || value.length > 300) return false;
    const host = url.hostname.toLowerCase();
    return pricingDomains().some((domain) => host === domain || host.endsWith('.' + domain));
  } catch {
    return false;
  }
}

/** The one message the owner gets about a plan the office does not have. */
export function betterPlanNotice(escalation: SupervisorEscalation, choice: PlanChoice): string {
  const better = choice.better!;
  return (
    `${escalation.fixer.name} looked into ${escalation.employeeName}'s plan: the best plan for this work would be ` +
    `${clean(better.label, 100)} (${clean(better.reason, 300)}), which the office does not have signed in. ` +
    `${better.url} Meanwhile ${escalation.employeeName} uses ${clean(choice.label, 100)}. Nothing was bought or ` +
    'signed in; that stays yours.'
  );
}

/** The one message the owner gets when the agent found that only the owner can settle it. */
export function needsOwnerNotice(escalation: SupervisorEscalation, reason: string): string {
  return (
    `${escalation.fixer.name} looked into ${escalation.employeeName} (${escalation.sentence}) and could not settle it: ` +
    `${clean(reason, 300)}. The office does not ask about this again for a day; its own repair steps go on.`
  );
}

// ─── What is never the owner's ────────────────────────────────────────────────

/**
 * The code the laptop set-up route answers for a laptop record that a plan move made, and the limits check while
 * that move is open. Its name is older than the rule that no move is kept for the owner.
 */
const LAPTOP_LEFT_TO_MOVE = 'DOCKER_PLAN_REPLACEMENT_PRIVATE_OWNER_REQUIRED';

/** What an agent asked about a plan move, held or in flight, is told about it. */
const MOVE_HINT =
  "A plan move is the office's own to finish. A held move is continued between the turns of the agent in its new " +
  'laptop and, when it cannot be finished, closed by the office itself; the laptop repairs apply again after that. ' +
  'No move is ever kept for the owner, and none needs his review. A laptop that a plan move made belongs to the ' +
  `move while it is open: the laptop set-up route and the limits check answer ${LAPTOP_LEFT_TO_MOVE} for it, which ` +
  'says only that, never that the owner is needed.';

/**
 * A plan move, in flight or held, is what the employee's report shows. The supervisor's own `move-in-progress`
 * carries no code; the plan fallback's report of an employee left on a plan at its limit borrows the condition with
 * a code of its own, and may be one where only the owner can add room, so it is not counted here.
 */
function moveOpen(report: Pick<SupervisorReport, 'condition' | 'code'> | undefined): boolean {
  if (!report) return false;
  return report.condition.startsWith('move-held') || (report.condition === 'move-in-progress' && !report.code);
}

/**
 * What the office settles by itself for this escalation, as a sentence, or undefined when nothing here is known to
 * be its own. While it is, the agent's report that only the owner can settle the problem is refused: the owner is
 * never asked for something the office does (Stan and Burt, 2026-12-06).
 *
 * - A plan move the agent asked for that waits behind another move the office has in flight: that move ends by
 *   itself, and the agent is told when it has.
 * - An open plan move of the employee, in flight or held: the supervisor continues it and closes it itself.
 */
export function officeSettles(
  escalation: Pick<SupervisorEscalation, 'employeeName' | 'planMove'>,
  report: Pick<SupervisorReport, 'condition' | 'code'> | undefined
): string | undefined {
  if (escalation.planMove?.queuedBehind !== undefined)
    return (
      'The plan move you asked for waits behind another plan move the office has in flight. That move ends by ' +
      'itself: the office continues it, and closes it when it cannot be finished. You are told in this room when ' +
      `it has ended, and ${escalation.employeeName}'s move is asked for again then.`
    );
  if (moveOpen(report))
    return (
      `${escalation.employeeName} has a plan move open, and a plan move is the office's own to finish: it continues ` +
      'a held move between the turns of the agent in its new laptop, and closes it by itself when it cannot be finished.'
    );
  return undefined;
}

/** The refusal of `needs-owner` for something the office settles by itself (`officeSettles`). */
export function notTheOwners(settles: string): string {
  return (
    `${settles} Nothing here is the owner's, so he is not asked. Report "fixed" once the employee works again, or ` +
    'leave the escalation open: it closes by itself, and the office keeps up its own steps meanwhile.'
  );
}

/** What the agent is told when its plan move was queued behind another move of the office. */
export function moveQueuedNotice(escalation: Pick<SupervisorEscalation, 'employeeName'>, label: string): string {
  return (
    'Another plan move the office requested is in flight, and the office makes one such move at a time, so ' +
    `${escalation.employeeName}'s move to ${clean(label, 100)} waits behind it. That move ends by itself: the office ` +
    'continues it, and closes it when it cannot be finished. You are told in this room when it has ended. Nothing ' +
    "here is the owner's: do not report needs-owner for it."
  );
}

/** What the agent is told once the move its own waited behind has ended. */
export function moveSlotFreeNotice(
  escalation: Pick<SupervisorEscalation, 'id' | 'employeeName'>,
  accountId: string
): string {
  return (
    `The plan move that ${escalation.employeeName}'s move waited behind has ended. Ask for it again now: POST ` +
    `/api/company/escalations/${escalation.id}/plan-move {accountId: "${accountId}", reason} (reverie agent ` +
    `escalation plan-move ${escalation.id} ${accountId} --reason "…"). If ${escalation.employeeName} works again by ` +
    'then, the office moved them itself: report "fixed".'
  );
}

// ─── An escalation that changed nothing ───────────────────────────────────────

/** The agents not to ask about this employee now, about this problem or any: each was asked, and nothing changed. */
export function barredFixers(
  state: Pick<EscalationState, 'cooldowns'>,
  employeeId: string,
  fingerprint: string,
  now: number
): ReadonlySet<string> {
  const barred = state.cooldowns.filter(
    (row) =>
      row.fixerId !== undefined &&
      row.employeeId === employeeId &&
      (row.fingerprint === fingerprint || row.fingerprint === EMPLOYEE_FLOOR) &&
      row.until > now
  );
  return new Set(barred.map((row) => row.fixerId!));
}

/** Steps on an escalation that are the office's own record keeping, not something the agent did. */
const BOOKKEEPING: ReadonlySet<string> = new Set(['opened', 'briefed', 'closed', 'owner-told']);

/** What the agent of an escalation did, in words, from its steps: each kind once, with its last outcome. */
export function agentDid(escalation: Pick<SupervisorEscalation, 'steps'>): string {
  const done = new Map<string, string>();
  for (const step of escalation.steps) {
    if (BOOKKEEPING.has(step.kind)) continue;
    const what = step.kind === 'grant-used' || step.kind === 'acted' ? `used ${step.detail ?? 'its grant'}` : step.kind;
    done.set(what, step.outcome ? `${what} (${step.outcome})` : what);
  }
  return done.size ? [...done.values()].join(', ') : 'nothing the office could see';
}

/**
 * The one line in the office room when an escalation ran to its deadline and its problem still stands: what the
 * agent did, that it changed nothing, and who is asked next and when.
 */
export function noEffectNotice(escalation: SupervisorEscalation, did: string, otherAt: number, sameAt: number): string {
  return (
    `${escalation.employeeName} is still not working: ${clean(escalation.sentence, 300)} ${escalation.fixer.name} was ` +
    `asked to look into it at ${when(escalation.openedAt)} and did: ${did}. That did not change it. The office asks ` +
    `another colleague from ${when(otherAt)}, or ${escalation.fixer.name} again from ${when(sameAt)}, and keeps up ` +
    'its own repair steps meanwhile.'
  );
}

// ─── The brief ────────────────────────────────────────────────────────────────

/** Remove what could be a secret, then clip. Codes, sentences and short phrases pass unchanged. */
export function redact(text: string, max = 400): string {
  const cleaned = text
    .replace(/\b(?:sk|pk|rk|ghp|gho|ghs|ghu|github_pat|xox[abprs])[-_][A-Za-z0-9_-]{6,}/g, '[redacted]')
    .replace(/\bBearer\s+\S+/gi, 'Bearer [redacted]')
    .replace(/\b(password|passwd|secret|token|cookie|api[_-]?key|authorization)(\s*[:=]\s*)\S+/gi, '$1$2[redacted]')
    .replace(/\b[A-Fa-f0-9]{32,}\b/g, '[redacted]')
    .replace(/[A-Za-z0-9+/_-]{40,}={0,2}/g, '[redacted]')
    .replace(/(?:\/home|\/root|~)\/[^\s'"]*/g, '[path]');
  return clean(cleaned, max);
}

function clean(text: string, max: number): string {
  // eslint-disable-next-line no-control-regex
  const flat = text.replace(/[\u0000-\u001f\u007f]+/g, ' ').trim();
  return flat.length > max ? flat.slice(0, max - 1) + '…' : flat;
}

const when = (at: number) => new Date(at).toISOString().slice(0, 16).replace('T', ' ') + ' UTC';

export interface EscalationBriefInput {
  readonly escalation: SupervisorEscalation;
  readonly report?: SupervisorReport;
  readonly plans: readonly EscalationPlan[];
  /** The employee's harness (claude, codex …), where known. */
  readonly harness?: string;
}

function briefSituation(input: EscalationBriefInput): string[] {
  const { escalation: e, report } = input;
  const lines = [
    `Office supervisor escalation ${e.id}. You (${e.fixer.name}) are asked to look into ${e.employeeName} ` +
      `(employee ${e.employeeId}) and fix what the office's fixed repair rules could not, the way a person would.`,
    `Why you: ${TRIGGER_TEXT[e.trigger]}. Opened ${when(e.openedAt)}; it closes by itself at ${when(e.deadlineAt)}, ` +
      'or once the employee has been healthy for ten minutes.',
    `Condition: ${e.condition}${e.code ? ` (${e.code})` : ''}. ${redact(e.sentence)}`,
  ];
  if (report?.waitingFor) lines.push(`The office is waiting for: ${redact(report.waitingFor)}`);
  if (report?.needsHuman) lines.push(`The office says a person is needed for: ${redact(report.needsHuman, 600)}`);
  if (report?.next) lines.push(`Its next step: ${report.next.action}, no earlier than ${when(report.next.at)}.`);
  if (e.condition === 'stuck-first-run-screen' || e.condition === 'needs-sign-in') lines.push(PARKED_HINT);
  if (moveOpen(report ?? e)) lines.push(MOVE_HINT);
  if (input.harness) lines.push(`${e.employeeName}'s harness: ${input.harness}.`);
  return lines;
}

/** What an agent asked about an employee parked short of their composer is told about such a screen. */
const PARKED_HINT =
  "The employee's agent never reached its composer. A start-up screen that a fresh laptop shows again is tied to " +
  "the plan's account rather than to the laptop (its usage limit, a notice of the account, a sign-in): a move to " +
  'another signed-in plan with room starts the agent afresh there, where a rebuild keeps the same plan.';

const TRIGGER_TEXT: Readonly<Record<EscalationTrigger, string>> = {
  'needs-human': 'the office reported that a person or a granted agent is needed',
  stood: 'the same problem has stood longer than the office allows its fixed rules',
  'failed-steps': "the office's repair steps for this problem were refused or failed several times in a row",
};

function briefSteps(steps: readonly EscalationStep[]): string[] {
  if (!steps.length) return ['Steps the office already took: none on record.'];
  return [
    'Steps the office already took, oldest first (codes and short phrases from its log):',
    ...steps.map(
      (step) =>
        `- ${when(step.at)} ${step.kind} -> ${step.outcome ?? 'recorded'}${step.detail ? `: ${redact(step.detail, 200)}` : ''}`
    ),
  ];
}

function briefPlans(plans: readonly EscalationPlan[]): string[] {
  if (!plans.length) return ['Plans the office has: none could be read just now (GET the escalation again).'];
  return [
    'Plans the office has (id, label, provider, signed in, status, usage):',
    ...plans.map(
      (plan) =>
        `- ${plan.id} "${clean(plan.label, 80)}" ${plan.provider} ${plan.signedIn ? 'signed in' : 'NOT signed in'} ` +
        `${plan.status}${plan.usage ? `, ${clean(plan.usage, 120)}` : ''}${plan.current ? ' (current)' : ''}` +
        `${plan.payPerUse ? ', BILLED PER USE' : ''}${plan.extraUsage ? ', EXTRA USAGE SEEN' : ''}` +
        `${plan.notTarget ? `; the office would not move anyone there now: ${clean(plan.notTarget, 160)}` : ''}`
    ),
  ];
}

function briefRules(e: SupervisorEscalation): string[] {
  const id = e.employeeId;
  return [
    `What you may do, for ${e.employeeName} only, while this escalation is open (any other target is refused):`,
    `- Read: GET /api/company (the employee's "supervisor" report), GET /api/company/escalations/${e.id} (this brief, the plans, what was done), GET /api/company/employees/${id}/docker-policy and POST /api/company/employees/${id}/docker-continuation/observe {operationId} (the laptop).`,
    `- Retry what the office retries: POST /api/company/employees/${id}/wake (reverie agent wake-employee ${id}), POST /api/company/employees/${id}/reconnect (reverie agent reconnect-viewer ${id}), POST /api/company/employees/${id}/docker-continuation and …/docker-continuation/repair.`,
    `- Model: PUT /api/company/employees/${id}/model {model} (reverie agent model ${id} <model>). The office types /model only at an idle, empty composer.`,
    `- Input: POST /api/company/escalations/${e.id}/input {key: "compact" | "escape"} (reverie agent escalation input ${e.id} compact). Escape closes a menu or a limit prompt; it is refused while a turn runs.`,
    `- Rebuild the laptop: POST /api/company/escalations/${e.id}/rebuild (reverie agent escalation rebuild ${e.id}). The office does it between turns only, under its own limits (two a day, one an hour across the office); the home directory and the conversation are kept.`,
    `- Plan: decide which plan is best for the owner. Read the plans above; if you do not know which is best, or what a plan costs or offers now, look the latest plans up on the providers' own pricing pages with your own web tools. Record your choice first: POST /api/company/escalations/${e.id}/plan-choice {accountId, reason, better?: {label, url, reason}} (reverie agent escalation plan-choice ${e.id} <account-id> --reason "…"). Only a signed-in subscription plan can be chosen: never one billed per use or with extra usage seen. If the best plan is one the office does not have, name it as "better" with a link to the provider's own page (${pricingDomains().join(', ')} only): the owner is told once, as a message from you, and you choose the best signed-in plan meanwhile. Then move the employee: POST /api/company/escalations/${e.id}/plan-move {accountId, reason} (reverie agent escalation plan-move ${e.id} <account-id> --reason "…"), only to the plan you recorded. The office moves them through its plan fallback, between turns, one move at a time, to a plan with room (below 80% of the five-hour window and 90% of the week). While another move of the office is in flight yours is queued (the answer says "queued"): that move ends by itself, you are told here when it has, and you ask again then.`,
    `- Each step names its route. If your reverie client has no command for one, call the route itself with your laptop's own credential: reverie agent api <METHOD> <route> [--data '<json>'], for example reverie agent api POST /api/company/escalations/${e.id}/rebuild.`,
    "- Never: another employee, credentials, settings, resource limits, attendance, deleting a home, plan or history, /clear, signing a plan in, subscribing, buying or enabling usage credits. Those are refused or are the owner's.",
    `Report back when done: POST /api/company/escalations/${e.id}/close {outcome: "fixed" | "needs-owner", reason} (reverie agent escalation close ${e.id} --outcome fixed --reason "…"). "needs-owner" with a one-line reason tells the owner once; the office then does not ask again about this for a day. It is only for what the office cannot do at all (a sign-in, a purchase, a decision that is his) and is refused for what the office settles itself: a plan move that is in flight, held or queued is never the owner's.`,
  ];
}

/** The brief the agent is sent. Built from the supervisor's report and the office's own records; no secrets. */
export function escalationBrief(input: EscalationBriefInput): string {
  return [
    ...briefSituation(input),
    ...briefSteps(input.escalation.before),
    ...briefPlans(input.plans),
    ...briefRules(input.escalation),
  ].join('\n');
}
