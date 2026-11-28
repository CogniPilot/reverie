/**
 * @fileoverview The plan fallback's ports, composed from the running office.
 *
 * Every read is one the office already makes for the owner: the company's employees, the office terminal of each
 * (its screen and what it shows of the agent's turn, as the supervisor reads them), the sign-in reconciler's last
 * read of a Claude plan, and the Plans page's own rows. The one effect is a plan move, through the server's
 * `supervisorExecutor`, which carries the supervisor's plan fallback requester.
 */
import fs from 'node:fs/promises';
import { join } from 'node:path';
import type { CompanyService } from './company-service.js';
import type { CompanySettings } from './company-types.js';
import { getCli } from './config/cli-registry/registry.js';
import { readParkedScreen, readTerminalTurn, type SupervisedScreenTerminal } from './employee-supervisor-policy.js';
import type { PlanAccount, PlanRow } from './plan-accounts.js';
import type { FallbackEmployee, FallbackPlanReading, PlanFallbackPorts } from './plan-fallback.js';
import type { PlanFallbackState } from './plan-fallback-store.js';
import type { PlanMoveExecutor, PlanMoves } from './plan-move.js';
import { planMoveHarness } from './plan-move-launch.js';
import type { PlanSignInReport } from './plan-signin-reconciler.js';
import { accountReplacementForProvider } from './utils/account-replacement-profile.js';

/** How old the reconciler's last read of a plan may be and still say what it found. It reads once a minute. */
const SIGN_IN_FRESH_MS = 3 * 60_000;

interface FallbackSession extends SupervisedScreenTerminal {
  readonly mode?: string;
  readScreenAsync(): Promise<string | null>;
}

export interface OfficePlanFallbackDeps {
  readonly company: Pick<CompanyService, 'registeredEmployees' | 'view'>;
  session(sessionId: string): FallbackSession | undefined;
  ready(): boolean;
  readonly signIn?: {
    report(accountId: string): PlanSignInReport | undefined;
    signedInNowhere(accountId: string): boolean;
  };
  readonly plans: {
    rows(): Promise<{ accounts: PlanRow[] }>;
    account(id: string): Promise<PlanAccount | undefined>;
  };
  readonly moves: Pick<PlanMoves, 'list' | 'get' | 'begin'>;
  /** The supervisor's executor for a new move under the plan fallback grant, while `current` holds. */
  supervisorExecutor(owner: string | undefined, current: () => boolean): PlanMoveExecutor;
  busy(employeeId: string): string | undefined;
  post(owner: string | undefined, text: string): void;
  audit: PlanFallbackPorts['audit'];
  load(): PlanFallbackState;
  save(state: PlanFallbackState): Promise<void>;
  log?(line: string): void;
  now?(): number;
}

/** The owner's standing grant, with the supervisor's two switches. All three are on when absent. */
export function planFallbackGranted(
  settings: Pick<CompanySettings, 'supervisorEnabled' | 'supervisorAutoRepair' | 'supervisorPlanFallback'>
): boolean {
  return (
    settings.supervisorEnabled !== false &&
    settings.supervisorAutoRepair !== false &&
    settings.supervisorPlanFallback !== false
  );
}

/** Usage numbers count only from a reading that is not stale: a saved sample says nothing of the room left now. */
export function fallbackPlanReading(row: PlanRow): FallbackPlanReading {
  const fresh = row.usageSource === 'provider' || (row.usageSource === 'statusline' && !row.usageStale);
  return {
    id: row.id,
    label: row.label,
    provider: row.provider,
    signedIn: row.signedIn,
    signedOut: row.authState === 'signed-out',
    fiveHour: fresh ? row.pace.fiveHour : null,
    weekly: fresh ? row.pace.weekly : null,
    // Every plan the office lists is a subscription login (subscription-profiles.ts); an API key or a local model
    // is never a plan. The target rule refuses one billed per use all the same.
    payPerUse: false,
    harness: !!accountReplacementForProvider(row.provider),
  };
}

export function officePlanFallbackPorts(deps: OfficePlanFallbackDeps): PlanFallbackPorts {
  const now = deps.now ?? Date.now;
  const granted = (owner: string | undefined) => planFallbackGranted(deps.company.view(owner).settings);
  const fresh = (accountId: string) => {
    const report = deps.signIn?.report(accountId);
    return report && now() - report.checkedAt < SIGN_IN_FRESH_MS ? report : undefined;
  };
  const employees = (): FallbackEmployee[] =>
    deps.company.registeredEmployees().map((employee) => {
      const profile = employee.runtimeRecipe?.subscriptionProfile;
      return {
        id: employee.id,
        name: employee.name,
        ...(employee.owner === undefined ? {} : { owner: employee.owner }),
        sessionId: employee.sessionId,
        sessionGeneration: employee.sessionGeneration,
        inOffice: !employee.onVacation && employee.desiredRunning === true,
        bindingMigration: !!employee.bindingMigration,
        docker: !!employee.dockerBinding,
        ...(profile ? { plan: { id: profile.id, label: profile.label, provider: profile.provider } } : {}),
      };
    });
  return {
    now,
    ready: deps.ready,
    granted,
    employees,
    screen: async (employee) => (await deps.session(employee.sessionId)?.readScreenAsync()) ?? null,
    glyph: (employee) => {
      const mode = deps.session(employee.sessionId)?.mode;
      return (mode && getCli(mode)?.capabilities.workDetect?.promptGlyph) || '';
    },
    turn: (employee) => {
      const session = deps.session(employee.sessionId);
      const parked = readParkedScreen(session).startupScreen;
      return { ...readTerminalTurn(session), ...(parked?.kind === 'credential' ? { parkedAtSignIn: true } : {}) };
    },
    signedInNowhere: (accountId) => {
      const report = fresh(accountId);
      return !!report && !report.usable && deps.signIn!.signedInNowhere(accountId);
    },
    signedInSomewhere: (accountId) => fresh(accountId)?.usable === true,
    plans: async () => (await deps.plans.rows()).accounts.map(fallbackPlanReading),
    signInChangedAt: async (accountId) => {
      const account = await deps.plans.account(accountId);
      if (!account) return undefined;
      const file = join(account.realDir, account.provider === 'anthropic' ? '.credentials.json' : 'auth.json');
      return (await fs.stat(file).catch(() => undefined))?.mtimeMs;
    },
    moves: deps.moves,
    targetMode: async (accountId) => {
      const account = await deps.plans.account(accountId);
      if (!account) throw new Error('Unknown destination plan');
      return planMoveHarness(account);
    },
    busy: (employee) => deps.busy(employee.id),
    supervisor: {
      name: 'office supervisor',
      executor: (owner) => deps.supervisorExecutor(owner, () => deps.ready() && granted(owner)),
    },
    post: deps.post,
    audit: deps.audit,
    log: deps.log ?? ((line) => console.log(line)),
    load: deps.load,
    save: deps.save,
  };
}
