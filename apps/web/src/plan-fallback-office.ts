/**
 * @fileoverview The plan fallback's ports, composed from the running office.
 *
 * Every read is one the office already makes for the owner: the company's employees, the office terminal of each
 * (its screen and what it shows of the agent's turn, as the supervisor reads them), the sign-in reconciler's last
 * read of a Claude plan, and the Plans page's own rows. The one effect is a plan move, through the server's
 * `supervisorExecutor`, which carries the supervisor's plan fallback requester.
 */
import type { CompanyService } from './company-service.js';
import type { CompanySettings } from './company-types.js';
import { getCli } from './config/cli-registry/registry.js';
import { readParkedScreen, readTerminalTurn, type SupervisedScreenTerminal } from './employee-supervisor-policy.js';
import type { PlanAccount, PlanRow } from './plan-accounts.js';
import type { FallbackEmployee, FallbackPlanReading, PlanFallbackPorts, PlanMoveGrant } from './plan-fallback.js';
import type { PlanFallbackState } from './plan-fallback-store.js';
import type { PlanMoveExecutor, PlanMoves } from './plan-move.js';
import { planMoveHarness } from './plan-move-launch.js';
import type { PlanSignInReport } from './plan-signin-reconciler.js';
import { nativeOffice } from './owner-auth/native-module.js';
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
  /** The Plans page's sign-ins: when the owner last signed each plan in there (`recordedPlanSignIns`). */
  readonly logins?: { signedInAt(accountId: string): number | undefined };
  /** The supervisor's executor for a new move under the plan fallback grant, while `current` holds. */
  supervisorExecutor(owner: string | undefined, current: () => boolean): PlanMoveExecutor;
  busy(employeeId: string): string | undefined;
  post(owner: string | undefined, text: string): void;
  /** The same line delivered to the agents who coordinate the owner's rooms. */
  tellCoordinators?(owner: string | undefined, text: string): void;
  /** The session coordinates one of its owner's open rooms. */
  coordinates?(sessionId: string): boolean;
  audit: PlanFallbackPorts['audit'];
  load(): PlanFallbackState;
  storeReadable(): boolean;
  save(state: PlanFallbackState): Promise<void>;
  log?(line: string): void;
  now?(): number;
}

/**
 * When the owner last signed each plan in on the Plans page. The Rust Office runs those sign-ins and records each
 * one that ended signed in under the data directory `root`; this console holds no sign-in registry. Read again on
 * every call, so a sign-in made a moment ago counts. Undefined when none is recorded or the record cannot be read.
 */
export function recordedPlanSignIns(root: string): { signedInAt(accountId: string): number | undefined } {
  return { signedInAt: (accountId) => nativeOffice().officePlanSignedInAt(root, accountId) ?? undefined };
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

/**
 * The owner's standing grant for one kind of the office's own moves: `unusable`, the plan fallback above; `limit`,
 * that and `supervisorPlanLimitMove`; `rebalance`, that and `supervisorPlanRebalance`. All are on when absent.
 */
export function planMoveGranted(
  settings: Pick<
    CompanySettings,
    | 'supervisorEnabled'
    | 'supervisorAutoRepair'
    | 'supervisorPlanFallback'
    | 'supervisorPlanLimitMove'
    | 'supervisorPlanRebalance'
  >,
  grant: PlanMoveGrant = 'unusable'
): boolean {
  if (!planFallbackGranted(settings)) return false;
  if (grant === 'limit') return settings.supervisorPlanLimitMove !== false;
  if (grant === 'rebalance') return settings.supervisorPlanRebalance !== false;
  return true;
}

/**
 * Usage numbers count only from a reading that is not stale: a saved sample says nothing of the room left now. A
 * fresh reading that gives the week but no five-hour window has no five-hour window open, and nothing is used in a
 * window that is not open: Claude's usage read names the five-hour window only once a request has opened one (it has
 * no reset time before that), and Codex's names only the windows a plan has. Such a plan has the whole five-hour
 * window as room, not an unknown one.
 */
export function fallbackPlanReading(row: PlanRow): FallbackPlanReading {
  const fresh = row.usageSource === 'provider' || (row.usageSource === 'statusline' && !row.usageStale);
  const weekly = fresh ? row.pace.weekly : null;
  return {
    id: row.id,
    label: row.label,
    provider: row.provider,
    signedIn: row.signedIn,
    signedOut: row.authState === 'signed-out',
    fiveHour: fresh ? (row.pace.fiveHour ?? (weekly === null ? null : 0)) : null,
    weekly,
    fiveHourResetAt: fresh ? (row.pace.fiveHourReset ?? null) : null,
    weeklyResetAt: fresh ? row.pace.weekReset : null,
    weeklyPerHour: fresh ? weeklyRate(row.pace) : null,
    // Every plan the office lists is a subscription login (subscription-profiles.ts); an API key or a local model
    // is never a plan. The target rule refuses one billed per use all the same.
    payPerUse: false,
    harness: !!accountReplacementForProvider(row.provider),
  };
}

/**
 * The weekly points per hour the Plans page projects with: its recent burn rate, else the average since the week
 * began (`planPace`), which it gives only as the projection, so the rate is read back from it. Null without either.
 */
function weeklyRate(pace: PlanRow['pace']): number | null {
  if (pace.burnPerHour !== null) return pace.burnPerHour;
  if (pace.burnBasis !== 'average' || pace.projected === null || pace.weekly === null || !pace.hoursToReset)
    return null;
  return Math.max(0, (pace.projected - pace.weekly) / pace.hoursToReset);
}

export function officePlanFallbackPorts(deps: OfficePlanFallbackDeps): PlanFallbackPorts {
  const now = deps.now ?? Date.now;
  const granted = (owner: string | undefined, grant?: PlanMoveGrant) =>
    planMoveGranted(deps.company.view(owner).settings, grant);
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
        ...(deps.coordinates?.(employee.sessionId) ? { coordinator: true } : {}),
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
    ownerSignedInAt: (accountId) => deps.logins?.signedInAt(accountId),
    moves: deps.moves,
    targetMode: async (accountId) => {
      const account = await deps.plans.account(accountId);
      if (!account) throw new Error('Unknown destination plan');
      return planMoveHarness(account);
    },
    busy: (employee) => deps.busy(employee.id),
    supervisor: {
      name: 'office supervisor',
      executor: (owner, grant) => deps.supervisorExecutor(owner, () => deps.ready() && granted(owner, grant)),
    },
    post: deps.post,
    ...(deps.tellCoordinators ? { tellCoordinators: deps.tellCoordinators } : {}),
    audit: deps.audit,
    log: deps.log ?? ((line) => console.log(line)),
    load: deps.load,
    storeReadable: deps.storeReadable,
    save: deps.save,
  };
}
