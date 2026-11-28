/**
 * @fileoverview The ports of the office's escalations (supervisor-escalation.ts), composed from the running office.
 *
 * Every read and effect is a call to a service the office already has: the company record, the supervisor's
 * reports and its rebuild step, the office terminal of a session, the plans the office reads, and the chat rooms.
 * Nothing here holds an Engine, an HTTP client or a credential.
 */
import type { CompanyEmployee, CompanySettings } from './company-types.js';
import type { SupervisorActionResult, SupervisorAuditEntry, SupervisorReport } from './employee-supervisor.js';
import { readTerminalTurn, type SupervisedTerminal } from './employee-supervisor-policy.js';
import type { PlanRow } from './plan-accounts.js';
import { fullAccessAlertRoom } from './full-access-default.js';
import {
  typeEscalationKey,
  type EscalationEmployee,
  type EscalationPlanRow,
  type EscalationTerminal,
  type SupervisorEscalationPorts,
} from './supervisor-escalation.js';
import type { EscalationState } from './supervisor-escalation-policy.js';

type OfficeTerminal = SupervisedTerminal &
  EscalationTerminal & { readonly mode: string; readonly displayModel?: { model: string } };

export interface OfficeEscalationDeps {
  readonly company: {
    registeredEmployees(): CompanyEmployee[];
    settings(owner: string | undefined): CompanySettings;
  };
  session(sessionId: string): OfficeTerminal | undefined;
  ready(): boolean;
  reports(owner: string | undefined): readonly SupervisorReport[];
  rebuild(employeeId: string): Promise<SupervisorActionResult>;
  planRows(): Promise<readonly PlanRow[]>;
  glyph(mode: string): string;
  readonly chat: {
    rooms(): readonly { id: string; name: string; kind?: string; owner?: string; archivedAt?: number }[];
    createRoom(name: string, owner: string | undefined): { id: string };
    addMember(roomId: string, sessionId: string): unknown;
    noticeMember(roomId: string, sessionId: string, text: string): unknown;
    archiveRoom(roomId: string, archived: boolean): unknown;
    post(
      roomId: string,
      from: { kind: 'system'; name: string },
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

/** The usage the office reads for a plan, in a few words. */
function usageOf(row: PlanRow): string | undefined {
  const parts = [
    row.pace.fiveHour !== null ? `five-hour ${Math.round(row.pace.fiveHour)}%` : '',
    row.pace.weekly !== null ? `weekly ${Math.round(row.pace.weekly)}%` : '',
    row.usageStale ? 'stale' : '',
  ].filter(Boolean);
  return parts.length ? parts.join(', ') : undefined;
}

function planOf(row: PlanRow): EscalationPlanRow {
  const usage = usageOf(row);
  return {
    id: row.id,
    label: row.label,
    provider: row.provider,
    signedIn: row.signedIn,
    status: row.status,
    ...(usage ? { usage } : {}),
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
    reports: deps.reports,
    idle: (sessionId) => readTerminalTurn(deps.session(sessionId)).turn === 'idle',
    plans: async () => (await deps.planRows()).map(planOf),
    openRoom: (owner, name, sessionId) => {
      const room = deps.chat.createRoom(name, owner);
      deps.chat.addMember(room.id, sessionId);
      return room.id;
    },
    notice: (roomId, sessionId, text) => void deps.chat.noticeMember(roomId, sessionId, text),
    closeRoom: (roomId) => void deps.chat.archiveRoom(roomId, true),
    tellOwner: (owner, text) => {
      const room = fullAccessAlertRoom(deps.chat.rooms(), owner);
      if (room && !room.archivedAt)
        deps.chat.post(room.id, { kind: 'system', name: 'Office supervisor' }, text, 'all', { deliver: false });
    },
    rebuild: deps.rebuild,
    input: (sessionId, key) => {
      const session = deps.session(sessionId);
      return typeEscalationKey(session, key, deps.glyph(session?.mode ?? 'claude'));
    },
    newId: deps.newId,
    load: deps.load,
    save: deps.save,
    audit: deps.audit,
    log: deps.log,
  };
}
