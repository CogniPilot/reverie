/**
 * @fileoverview The ports of the office's escalations (supervisor-escalation.ts), composed from the running office.
 *
 * Every read and effect is a call to a service the office already has: the company record, the supervisor's
 * reports and its rebuild step, the office terminal of a session, the plan fallback (its read of the plans and its one
 * entry for a plan move), and the chat rooms.
 * Nothing here holds an Engine, an HTTP client or a credential.
 */
import type { CompanyEmployee, CompanySettings } from './company-types.js';
import type { SupervisorActionResult, SupervisorAuditEntry, SupervisorReport } from './employee-supervisor.js';
import { readTerminalTurn, type SupervisedTerminal } from './employee-supervisor-policy.js';
import type { PlanFallback, PlanFallbackPlanView } from './plan-fallback.js';
import { PLAN_FALLBACK_POLICY } from './plan-fallback-policy.js';
import { withPlanLimitReports } from './plan-fallback-limits.js';
import { fullAccessAlertRoom } from './full-access-default.js';
import {
  typeEscalationKey,
  type EscalationEmployee,
  type EscalationPlanRow,
  type EscalationTerminal,
  type SupervisorEscalationPorts,
} from './supervisor-escalation.js';
import type { EscalationState } from './supervisor-escalation-policy.js';
import type { CrossAccountCopyDecision } from './cross-account-decision.js';

type OfficeTerminal = SupervisedTerminal &
  EscalationTerminal & {
    readonly mode: string;
    readonly displayModel?: { model: string };
    captureCrossAccountCopyDecision?(): CrossAccountCopyDecision | undefined;
  };

export interface OfficeEscalationDeps {
  readonly company: {
    registeredEmployees(): CompanyEmployee[];
    settings(owner: string | undefined): CompanySettings;
  };
  session(sessionId: string): OfficeTerminal | undefined;
  ready(): boolean;
  reports(owner: string | undefined): readonly SupervisorReport[];
  rebuild(employeeId: string): Promise<SupervisorActionResult>;
  readonly fallback: Pick<PlanFallback, 'planView' | 'requestPlanMove' | 'inFlight'> &
    Partial<Pick<PlanFallback, 'escalationReports'>>;
  glyph(mode: string): string;
  readonly chat: {
    rooms(): readonly { id: string; name: string; kind?: string; owner?: string; archivedAt?: number }[];
    openDm(sessionId: string, owner: string | undefined): { id: string; owner?: string };
    noticeMember(roomId: string, sessionId: string, text: string): unknown;
    post(
      roomId: string,
      from: { kind: 'system'; name: string } | { kind: 'agent'; sessionId: string; name: string; employeeId: string },
      text: string,
      to: 'all',
      options: { deliver: false }
    ): unknown;
  };
  newId(): string;
  load(): EscalationState;
  save(state: EscalationState): Promise<void>;
  audit(entry: SupervisorAuditEntry): void;
  log(line: string): void;
}

function employeeOf(deps: OfficeEscalationDeps, employee: CompanyEmployee): EscalationEmployee {
  const recipe = employee.runtimeRecipe;
  const model = deps.session(employee.sessionId)?.displayModel?.model ?? recipe?.model;
  return {
    employeeId: employee.id,
    sessionId: employee.sessionId,
    sessionGeneration: employee.sessionGeneration,
    name: employee.name,
    ...(employee.owner !== undefined ? { owner: employee.owner } : {}),
    ...(employee.desiredRunning !== undefined ? { desiredRunning: employee.desiredRunning } : {}),
    onVacation: employee.onVacation,
    bindingMigration: !!employee.bindingMigration,
    ...(model ? { model } : {}),
    // A subscription plan, and no endpoint of its own that is paid by the token.
    subscription: !!recipe?.subscriptionProfile && !recipe.customModel,
    ...(recipe?.subscriptionProfile ? { planAccountId: recipe.subscriptionProfile.id } : {}),
    ...(recipe?.mode ? { harness: recipe.mode } : {}),
  };
}

/** The usage the plan fallback reads for a plan, in a few words. */
function usageOf(row: PlanFallbackPlanView): string | undefined {
  const parts = [
    row.fiveHour !== null ? `five-hour ${Math.round(row.fiveHour)}%` : '',
    row.weekly !== null ? `weekly ${Math.round(row.weekly)}%` : '',
    `${row.occupants} on it`,
  ].filter(Boolean);
  return parts.join(', ');
}

/** One plan as the agent is shown it. Extra usage counts within the plan fallback's own week. */
function planOf(row: PlanFallbackPlanView, now: number): EscalationPlanRow {
  return {
    id: row.id,
    label: row.label,
    provider: row.provider,
    signedIn: row.signedIn,
    status: row.unusableReason ? `cannot be used: ${row.unusableReason}` : row.harness ? 'usable' : 'no harness',
    usage: usageOf(row),
    payPerUse: row.payPerUse,
    extraUsage: row.extraUsageAt !== undefined && now - row.extraUsageAt < PLAN_FALLBACK_POLICY.extraUsageMs,
    ...(row.notTarget ? { notTarget: row.notTarget } : {}),
  };
}

export function escalationNotifier(
  chat: Pick<OfficeEscalationDeps['chat'], 'openDm' | 'noticeMember'>
): SupervisorEscalationPorts['notice'] {
  return (owner, sessionId, text) => {
    const dm = chat.openDm(sessionId, owner);
    if (dm.owner !== owner) throw new Error('The direct conversation belongs to a different owner');
    chat.noticeMember(dm.id, sessionId, text);
  };
}

export function officeEscalationPorts(deps: OfficeEscalationDeps): SupervisorEscalationPorts {
  return {
    now: Date.now,
    ready: deps.ready,
    settings: (owner) => {
      const settings = deps.company.settings(owner);
      return {
        enabled: settings.supervisorEscalation !== false && settings.supervisorEnabled !== false,
        ...(settings.supervisorEscalationEmployeeId ? { employeeId: settings.supervisorEscalationEmployeeId } : {}),
        ...(settings.supervisorEscalationModel ? { model: settings.supervisorEscalationModel } : {}),
      };
    },
    employees: () => deps.company.registeredEmployees().map((employee) => employeeOf(deps, employee)),
    // An employee left on a plan at its usage limit is escalated as the plan fallback reports them.
    reports: (owner) => withPlanLimitReports(deps.reports(owner), deps.fallback.escalationReports?.(owner) ?? []),
    idle: (sessionId) => readTerminalTurn(deps.session(sessionId)).turn === 'idle',
    plans: async () => (await deps.fallback.planView()).map((row) => planOf(row, Date.now())),
    movePlan: (input, actor) => deps.fallback.requestPlanMove({ ...input, kind: 'choice' }, actor),
    moveInFlight: () => deps.fallback.inFlight()?.moveId,
    notice: escalationNotifier(deps.chat),
    tellOwner: (owner, text, from) => {
      const room = fullAccessAlertRoom(deps.chat.rooms(), owner);
      if (room && !room.archivedAt)
        deps.chat.post(
          room.id,
          from
            ? { kind: 'agent', sessionId: from.sessionId, name: from.name, employeeId: from.employeeId }
            : { kind: 'system', name: 'Office supervisor' },
          text,
          'all',
          { deliver: false }
        );
    },
    rebuild: deps.rebuild,
    input: (sessionId, key, current) => {
      const session = deps.session(sessionId);
      return typeEscalationKey(session, key, deps.glyph(session?.mode ?? 'claude'), () =>
        current() && deps.session(sessionId) === session
      );
    },
    captureCopyDecision: sessionId => {
      const session = deps.session(sessionId);
      const decision = session?.captureCrossAccountCopyDecision?.();
      if (!decision) return;
      const current = () => deps.session(sessionId) === session;
      return {
        read: () => current() ? decision.read() : undefined,
        press: (step, granted) => decision.press(step, () => current() && granted()),
      };
    },
    newId: deps.newId,
    load: deps.load,
    save: deps.save,
    audit: deps.audit,
    log: deps.log,
  };
}
