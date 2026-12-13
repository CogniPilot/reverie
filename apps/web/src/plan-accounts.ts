import type{SessionState}from'./types.js';
/**
 * @fileoverview Plans: every subscription account on this machine, its usage pace, the
 * sessions running on it, and the local GPU, for the Plans view and `/api/plans`.
 *
 * Accounts come from two places, merged by the real login directory:
 * - Reverie's subscription profiles (`subscription-profiles.json`, the Run menu's picker);
 * - the `acct` tool's accounts (`~/.claude-accounts/<name>`, `~/.codex-accounts/<name>`),
 *   which `acct spawn` selects with a `CLAUDE_CONFIG_DIR` / `CODEX_HOME` override.
 * A profile and an `acct` account that resolve to the same directory are one account,
 * named by its `acct` name (e.g. `~/.claude` is "primary").
 *
 * A session's account is its profile, else its `CLAUDE_CONFIG_DIR`/`CODEX_HOME` override,
 * else the default account of its CLI. Usage samples are kept (8 days, one per 5 min per
 * account, `plan-usage-history.json`) for the burn rate. Credentials are never read here:
 * login state and quotas come from `SubscriptionUsageReader`.
 */

import { execFile } from 'node:child_process';
import fs from 'node:fs/promises';
import { homedir } from 'node:os';
import { basename, dirname, join } from 'node:path';
import { promisify } from 'node:util';
import {
  subscriptionBinding,
  subscriptionCatalogue,
  subscriptionProfileRequest,
  codeUnits,
  PlanCatalogueRequestTooLarge,
  type PlanSelection,
  type SubscriptionProfile,
  type SubscriptionProvider,
} from './subscription-profiles.js';
import type { SubscriptionUsage } from './subscription-usage.js';
import { getLatestAccountPlanUsage } from './web/plan-usage-latest.js';
import type { BankedResets } from './usage-telemetry.js';
import { addSample, planPace, suggestAccount, toMs, type PlanPace, type UsageSample } from './plan-pace.js';
import {
  cachedBurnCheck,
  moveImpact,
  planAgentBurn,
  planConversion,
  type BurnCheck,
  type PlanAgentBurn,
  type PlanCostTracker,
} from './plan-agent-burn.js';

export interface PlanAccount {
  /** The profile id when there is one, else `acct-<provider>-<name>`. */
  id: string;
  label: string;
  provider: SubscriptionProvider;
  configDir: string;
  realDir: string;
  profileId?: string;
  acctName?: string;
  isDefault: boolean;
  profile: SubscriptionProfile;
}

export interface PlanSession {
  id: string;
  name: string;
  mode: string;
  status: string;
}

/** Status-line numbers older than this are shown as stale, with their as-of time. */
export const USAGE_STALE_MS = 30 * 60 * 1000;

export interface PlanRow {
  id: string;
  label: string;
  provider: SubscriptionProvider;
  profileId: string | null;
  acctName: string | null;
  isDefault: boolean;
  authState?: SubscriptionUsage['authState'];
  usageError?: string;
  /** Why the usage history could not be saved, when the last write failed; samples then live only until the server restarts. */
  historyError?: string | null;
  /** When this server process started and when it last saved the usage history (epoch ms; null if it has not saved yet). */
  historyStatus?: { serverStartedAt: number; savedAt: number | null };
  signedIn: boolean;
  status: SubscriptionUsage['status'];
  updatedAt: number;
  /** Where the usage numbers came from: Claude Code's status line, the last saved sample, or the provider read. */
  usageSource: 'statusline' | 'history' | 'provider' | null;
  /** When the numbers were reported (epoch ms); null when there are none. */
  usageAsOf: number | null;
  /** True when the numbers are older than `USAGE_STALE_MS`. */
  usageStale: boolean;
  pace: PlanPace;
  /** Codex banked resets; null when not read (shown as "unknown"), and always null for Claude. */
  bankedResets: BankedResets | null;
  sessions: PlanSession[];
  orchestrator: boolean;
  /** Each session's share of this plan's burn from its status-line cost, and the realtime rate; null without cost reports. */
  agentBurn: PlanAgentBurn | null;
}

export interface GpuStatus {
  available: boolean;
  utilization: number | null;
  memoryUsedMb: number | null;
  memoryTotalMb: number | null;
  models: string[];
  lastHolder: { role: string; ageS: number } | null;
}

export interface PlanSessionLike {
  id: string;
  name: string;
  mode: string;
  status: string;
  subscriptionProfile?: { id: string } | undefined;
  getEnvOverridesForPersist(): Record<string, string> | undefined;
}

function planSelection(session: PlanSessionLike): PlanSelection {
  const id = session.subscriptionProfile?.id;
  if (id) return { profileId: codeUnits(id) };
  const env = session.getEnvOverridesForPersist() ?? {};
  return {
    claudeConfigDir: env.CLAUDE_CONFIG_DIR ? codeUnits(env.CLAUDE_CONFIG_DIR) : undefined,
    codexHome: env.CODEX_HOME ? codeUnits(env.CODEX_HOME) : undefined,
    nativeProvider: (['anthropic', 'openai'] as const).find(
      (candidate) => subscriptionBinding(session.mode, candidate) === 'native'
    ),
  };
}

/** Reverie profiles plus `acct` accounts, one entry per real login directory. */
export async function planCatalogue(home = homedir()): Promise<PlanAccount[]> {
  return (await catalogueWithBindings(home, [])).accounts;
}

async function catalogueWithBindings(home: string, sessions: PlanSessionLike[]) {
  const request = subscriptionProfileRequest();
  const selections = sessions.map(planSelection);
  try {
    return await subscriptionCatalogue('--plan-catalogue', { request, accountsHome: home, sessions: selections });
  } catch (error) {
    if (!(error instanceof PlanCatalogueRequestTooLarge) || !sessions.length) throw error;
    const { accounts } = await subscriptionCatalogue('--plan-catalogue', { request, accountsHome: home });
    return { accounts, bindings: await bindObservedAccounts(accounts, selections) };
  }
}

async function bindObservedAccounts(accounts: PlanAccount[], sessions: PlanSelection[]): Promise<Array<number | null>> {
  const request = {
    cwd: process.cwd(),
    platform: process.platform,
    accounts: accounts.map(({ profileId, provider, realDir, isDefault }) => ({
      profileId: profileId ? codeUnits(profileId) : undefined,
      provider, realDir, isDefault,
    })),
    sessions,
  };
  try {
    return (await subscriptionCatalogue('--plan-bindings', request)).bindings;
  } catch (error) {
    if (!(error instanceof PlanCatalogueRequestTooLarge) || sessions.length < 2) throw error;
    const middle = Math.floor(sessions.length / 2);
    const first = await bindObservedAccounts(accounts, sessions.slice(0, middle));
    return first.concat(await bindObservedAccounts(accounts, sessions.slice(middle)));
  }
}

/** Resolve status telemetry against its already observed catalogue. */
export async function accountForSession(
  session: PlanSessionLike,
  accounts: PlanAccount[]
): Promise<PlanAccount | undefined> {
  const [binding] = await bindObservedAccounts(accounts, [planSelection(session)]);
  return binding == null ? undefined : accounts[binding];
}

/** What a new session needs to run on `account`: the profile id and/or the env override `acct spawn` uses. */
export function launchFor(account: PlanAccount): {
  subscriptionProfileId?: string;
  envOverrides: Record<string, string>;
} {
  const envOverrides: Record<string, string> = account.isDefault
    ? {}
    : { [account.provider === 'anthropic' ? 'CLAUDE_CONFIG_DIR' : 'CODEX_HOME']: account.configDir };
  return { ...(account.profileId ? { subscriptionProfileId: account.profileId } : {}), envOverrides };
}

const run = promisify(execFile);

/** nvidia-smi utilization and memory, the models the GPU processes serve, and the last lock holder. */
export async function gpuStatus(home = homedir()): Promise<GpuStatus> {
  const status: GpuStatus = {
    available: false,
    utilization: null,
    memoryUsedMb: null,
    memoryTotalMb: null,
    models: [],
    lastHolder: null,
  };
  if (process.env.VITEST) return status;
  try {
    const { stdout } = await run(
      'nvidia-smi',
      ['--query-gpu=utilization.gpu,memory.used,memory.total', '--format=csv,noheader,nounits'],
      { timeout: 3000 }
    );
    const [util, used, total] = stdout
      .split('\n')[0]
      .split(',')
      .map((v) => Number(v.trim()));
    Object.assign(status, { available: true, utilization: util, memoryUsedMb: used, memoryTotalMb: total });
    const apps = await run('nvidia-smi', ['--query-compute-apps=pid', '--format=csv,noheader'], { timeout: 3000 });
    for (const pid of apps.stdout
      .split('\n')
      .map((l) => l.trim())
      .filter((l) => /^\d+$/.test(l))) {
      try {
        const args = (await fs.readFile(`/proc/${pid}/cmdline`, 'utf8')).split('\0');
        const i = args.findIndex((a) => a === '-m' || a === '--model');
        const model = i >= 0 ? args[i + 1] : args.find((a) => /\.(gguf|safetensors|bin)$/.test(a));
        if (model) status.models.push(basename(model));
      } catch {
        /* the process ended */
      }
    }
  } catch {
    /* no NVIDIA GPU or driver */
  }
  try {
    const lines = (await fs.readFile(join(home, '.cache', 'gpu.activity'), 'utf8')).trim().split('\n');
    const last = JSON.parse(lines[lines.length - 1]) as { role?: string; at?: number };
    if (last.role && Number.isFinite(last.at)) {
      status.lastHolder = { role: last.role, ageS: Math.max(0, Math.round(Date.now() / 1000 - (last.at as number))) };
    }
  } catch {
    /* no GPU router activity recorded */
  }
  return status;
}

export interface PlanServiceDeps {
  reader: { read(profile: SubscriptionProfile): Promise<SubscriptionUsage> };
  sessions(): Iterable<PlanSessionLike>;
  /** Session ids that coordinate a chatroom: their accounts are marked as the orchestrator's. */
  coordinatorIds(): string[];
  historyFile: string;
  /** Per-session status-line cost samples (Claude Code only); without it no per-agent burn is computed. */
  costs?: PlanCostTracker;
  home?: string;
  now?: () => number;
  gpu?: () => Promise<GpuStatus>;
}

/** When this server process started: a restart shows as a later time, and samples older than it survive only if saved. */
const SERVER_STARTED_AT = Date.now() - Math.round(process.uptime() * 1000);

export class PlanService {
  private history: Record<string, UsageSample[]> | null = null;
  private saving: Promise<void> = Promise.resolve();
  /** The last history write failure, cleared by the next write that succeeds. */
  private historySaveError: string | null = null;
  /** When a history write last succeeded in this process. */
  private lastHistorySaveAt: number | null = null;
  /** Each plan's last `burnCheck` from this service's own history, by account id (see `cachedBurnCheck`). */
  private readonly burnChecks = new Map<string, { at: number; weekReset: number | null; check: BurnCheck | null }>();

  constructor(private readonly deps: PlanServiceDeps) {}

  private now(): number {
    return (this.deps.now ?? Date.now)();
  }

  private async loadHistory(): Promise<Record<string, UsageSample[]>> {
    if (this.history) return this.history;
    try {
      this.history = JSON.parse(await fs.readFile(this.deps.historyFile, 'utf8')) as Record<string, UsageSample[]>;
    } catch {
      this.history = {};
    }
    if (await this.applyMarks(this.history)) this.saveHistory();
    return this.history;
  }

  /**
   * `plan-usage-marks.json` beside the history: a list of `{ account, at }` naming readings that were filed under the wrong
   * account. Read once, as the history loads; each exact match gets `misattributed: true` in memory and is saved through the
   * normal path. The file is never written here, a missing or unreadable one is ignored, and a second load changes nothing.
   * Returns whether any sample changed.
   */
  private async applyMarks(history: Record<string, UsageSample[]>): Promise<boolean> {
    let marks: unknown;
    try {
      marks = JSON.parse(await fs.readFile(join(dirname(this.deps.historyFile), 'plan-usage-marks.json'), 'utf8'));
    } catch {
      return false;
    }
    if (!Array.isArray(marks)) return false;
    let changed = false;
    for (const mark of marks as { account?: unknown; at?: unknown }[]) {
      if (!mark || typeof mark.account !== 'string' || typeof mark.at !== 'number' || !Array.isArray(history[mark.account])) continue;
      for (const sample of history[mark.account]) {
        if (sample && sample.at === mark.at && !sample.misattributed) {
          sample.misattributed = true;
          changed = true;
        }
      }
    }
    return changed;
  }

  private saveHistory(): void {
    const snapshot = JSON.stringify(this.history ?? {});
    this.saving = this.saving
      .then(async () => {
        const tmp = `${this.deps.historyFile}.${process.pid}.tmp`;
        await fs.writeFile(tmp, snapshot, { mode: 0o600 });
        await fs.rename(tmp, this.deps.historyFile);
        this.historySaveError = null;
        this.lastHistorySaveAt = Date.now();
      })
      .catch((error: unknown) => {
        const code = (error as NodeJS.ErrnoException)?.code ?? (error instanceof Error ? error.message : String(error));
        const message = `Usage history could not be saved (${code}); new samples live only until the server restarts.`;
        // Log a failure once, not on every five-minute refresh.
        if (message !== this.historySaveError) console.warn(`[plans] ${message} File: ${this.deps.historyFile}`);
        this.historySaveError = message;
      });
  }

  /** When a history write last succeeded in this process, or null. */
  historySavedAt(): number | null {
    return this.lastHistorySaveAt;
  }

  /** Why the last history write failed, or null when it succeeded (or none has run). */
  historyError(): string | null {
    return this.historySaveError;
  }

  /** Resolves once every history write started so far has finished (for shutdown and for tests that remove the file's directory). */
  settled(): Promise<void> {
    return this.saving;
  }

  private async assignedCatalogue() {
    const sessions = Array.from(this.deps.sessions());
    const members = sessions.map(({ id, name, mode, status }) => ({ id, name, mode, status }));
    const { accounts: catalogue, bindings } = await catalogueWithBindings(this.deps.home ?? homedir(), sessions);
    if (bindings.length !== sessions.length) throw Error('Unexpected plan allocation response');
    const assigned = new Map<string, PlanSession[]>();
    for (const [index, binding] of bindings.entries()) {
      if (binding === null) continue;
      const account = catalogue[binding];
      if (!account) throw Error('Unknown account in plan allocation response');
      const assignedMembers = assigned.get(account.id) ?? [];
      assignedMembers.push(members[index]);
      assigned.set(account.id, assignedMembers);
    }
    return { catalogue, assigned };
  }

  async allocations(): Promise<{ generatedAt: number; accounts: Array<{ id: string; sessionIds: string[] }> }> {
    const { catalogue, assigned } = await this.assignedCatalogue();
    return {
      generatedAt: this.now(),
      accounts: catalogue.map((account) => ({
        id: account.id,
        sessionIds: (assigned.get(account.id) ?? []).map((session) => session.id),
      })),
    };
  }

  /** Every account with its pace and sessions; records one usage sample per account. */
  async rows(): Promise<{ accounts: PlanRow[]; catalogue: PlanAccount[] }> {
    const { catalogue, assigned: sessionsByAccount } = await this.assignedCatalogue();
    const history = await this.loadHistory();
    const now = this.now();
    const readings = await Promise.all(
      catalogue.map((a) =>
        this.deps.reader.read(a.profile).catch(
          (): SubscriptionUsage => ({
            id: a.id,
            label: a.label,
            provider: a.provider,
            status: 'unavailable',
            updatedAt: now,
            usage: null,
          })
        )
      )
    );
    const coordinators = new Set(this.deps.coordinatorIds());
    const costs = this.deps.costs ? await this.deps.costs.snapshot() : null;
    let changed = false;
    const accounts = catalogue.map((a, i): PlanRow => {
      let reading = readings[i];
      let usageSource: PlanRow['usageSource'] = reading.usage ? 'provider' : null;
      let usageAsOf: number | null = reading.usage ? reading.updatedAt : null;
      let seeded = false;
      if (a.provider === 'anthropic' && !reading.usage && (reading.authState === 'signed-in' || reading.status === 'ready')) {
        // Claude Code reports its own limits through its status line; use the newest report from any
        // session on this account when polling is unavailable. After a restart, fall back to the last saved sample.
        const reported = getLatestAccountPlanUsage(a.id);
        if (reported?.usage) {
          reading = { ...reading, usage: reported.usage };
          usageSource = 'statusline';
          usageAsOf = reported.updatedAt;
        } else {
          const last = (history[a.id] ?? []).at(-1);
          if (last) {
            // The saved sample keeps its reset, so a restart does not blank the period; a reset already past means a new
            // period whose end is not known yet.
            const savedReset = last.resetAt !== undefined && last.resetAt > now ? last.resetAt : Number.NaN;
            reading = { ...reading, usage: { sevenDay: { usedPercentage: last.weekly, resetAt: savedReset } } };
            usageSource = 'history';
            usageAsOf = last.at;
            seeded = true;
          }
        }
      }
      const weekly = reading.usage?.sevenDay?.usedPercentage;
      const sampleReset = toMs(reading.usage?.sevenDay?.resetAt);
      const withReset = (weeklyValue: number): UsageSample => ({
        at: now,
        weekly: weeklyValue,
        ...(sampleReset !== null ? { resetAt: sampleReset } : {}),
      });
      if (
        !seeded &&
        usageSource !== 'provider' &&
        Number.isFinite(weekly) &&
        now - (usageAsOf ?? 0) <= USAGE_STALE_MS
      ) {
        history[a.id] = addSample(history[a.id] ?? [], withReset(weekly as number));
        changed = true;
      } else if (usageSource === 'provider' && Number.isFinite(weekly)) {
        history[a.id] = addSample(history[a.id] ?? [], withReset(weekly as number));
        changed = true;
      }
      const sessions = sessionsByAccount.get(a.id) ?? [];
      const burnInput = costs && a.provider === 'anthropic'
        ? {
            provider: a.provider,
            label: a.label,
            usage: history[a.id] ?? [],
            sessions: sessions.map((s) => ({ id: s.id, name: s.name, costs: costs[s.id] ?? [] })),
            weekReset: toMs(reading.usage?.sevenDay?.resetAt),
            now,
          }
        : null;
      const agentBurn = burnInput
        ? planAgentBurn({
            ...burnInput,
            check: cachedBurnCheck(this.burnChecks, a.id, { ...burnInput, sessionCosts: burnInput.sessions.map((s) => s.costs) }),
          })
        : null;
      return {
        id: a.id,
        label: a.label,
        provider: a.provider,
        profileId: a.profileId ?? null,
        acctName: a.acctName ?? null,
        isDefault: a.isDefault,
        signedIn: reading.authState ? reading.authState === 'signed-in' : reading.status === 'ready',
        status: reading.status,
        authState: reading.authState,
        usageError: reading.usageError,
        historyError: this.historySaveError,
        historyStatus: { serverStartedAt: SERVER_STARTED_AT, savedAt: this.lastHistorySaveAt },
        updatedAt: reading.updatedAt,
        usageSource,
        usageAsOf,
        usageStale: usageAsOf !== null && usageSource !== 'provider' && now - usageAsOf > USAGE_STALE_MS,
        pace: planPace({
          signedIn: reading.authState ? reading.authState === 'signed-in' : reading.status === 'ready',
          fiveHour: reading.usage?.fiveHour ?? null,
          sevenDay: reading.usage?.sevenDay ?? null,
          samples: history[a.id] ?? [],
          bankedResets: reading.usage?.bankedResets,
          now,
        }),
        bankedResets: reading.usage?.bankedResets ?? null,
        sessions,
        orchestrator: sessions.some((s) => coordinators.has(s.id)),
        agentBurn,
      };
    });
    if (changed) this.saveHistory();
    return { accounts, catalogue };
  }

  /** A copy of the per-account weekly usage samples (the board draws its burn lines from them). */
  async usageHistory(): Promise<Record<string, UsageSample[]>> {
    return structuredClone(await this.loadHistory());
  }

  async plans(): Promise<{ generatedAt: number; accounts: PlanRow[]; gpu: GpuStatus }> {
    const [{ accounts }, gpu] = await Promise.all([
      this.rows(),
      (this.deps.gpu ?? (() => gpuStatus(this.deps.home)))(),
    ]);
    return { generatedAt: this.now(), accounts, gpu };
  }

  /**
   * What moving one session to another plan would do to both plans, from that session's last 30 minutes of work (see
   * `moveImpact` in plan-agent-burn.ts). A plan with no cost reports converts with its provider/tier prior. Each plan's
   * rate now is its realtime rate when its sessions report cost, else its 6-hour slope, else 0 (`rateBasis` says which).
   * Null when the session or the
   * target plan is unknown, or the session has no work rate yet.
   */
  async moveImpact(sessionId: string, toId: string) {
    const { accounts } = await this.rows();
    const from = accounts.find((r) => r.sessions.some((s) => s.id === sessionId));
    const to = accounts.find((r) => r.id === toId);
    const usdPerHour = from?.agentBurn?.agents.find((a) => a.sessionId === sessionId)?.usdPerHour ?? null;
    if (!from || !to || from.id === to.id || usdPerHour === null) return null;
    const now = this.now();
    const rated = (row: PlanRow) => Boolean(row.agentBurn?.agents.some((a) => a.usdPerHour !== null));
    const rateBasis = (row: PlanRow): 'realtime' | 'steady' | 'none' =>
      rated(row) ? 'realtime' : row.pace.burnPerHour !== null ? 'steady' : 'none';
    // A plan with neither a reporting session nor a steady rate is taken as idle (0 %/h), and says so.
    const side = (row: PlanRow) => ({
      used: row.pace.weekly,
      rate: rated(row) ? row.agentBurn!.realtimePerHour : (row.pace.burnPerHour ?? 0),
      conversion:
        row.agentBurn?.conversion ??
        planConversion({ provider: row.provider, label: row.label, usage: [], sessionCosts: [], now, weekReset: row.pace.weekReset }),
      budgetStop: row.pace.budgetStop,
    });
    const impact = moveImpact({ usdPerHour, from: side(from), to: side(to), now });
    return {
      sessionId,
      usdPerHour,
      from: { id: from.id, label: from.label, rateBasis: rateBasis(from), conversion: side(from).conversion, ...impact.left },
      to: { id: to.id, label: to.label, rateBasis: rateBasis(to), conversion: side(to).conversion, ...impact.joined },
    };
  }

  /** One catalogue account by id (a Plans row id), or undefined. */
  async account(id: string): Promise<PlanAccount | undefined> {
    return (await planCatalogue(this.deps.home)).find((a) => a.id === id);
  }

  /** Read-only account selection for a retained native worker whose controller
   * viewer is absent. This describes saved recipe DATA and grants no launch. */
  async accountForSavedState(saved:SessionState):Promise<PlanAccount|undefined>{
    const raw=(saved as SessionState&{__envOverrides?:unknown}).__envOverrides;
    if(raw!==undefined&&(!raw||typeof raw!=='object'||Array.isArray(raw)||Object.values(raw).some(v=>typeof v!=='string')))throw Error('Saved account selection unconfirmed');
    const env=raw as Record<string,string>|undefined;
    const session = {
      id: saved.id,
      name: saved.name ?? '',
      mode: saved.mode ?? 'claude',
      status: saved.status,
      subscriptionProfile: saved.subscriptionProfile,
      getEnvOverridesForPersist: () => env,
    };
    const { accounts, bindings } = await catalogueWithBindings(this.deps.home ?? homedir(), [session]);
    const binding = bindings[0];
    return binding == null ? undefined : accounts[binding];
  }
  /** The account a new session should use, and how to launch on it; null when none fits. */
  async suggest(provider: SubscriptionProvider) {
    const { accounts, catalogue } = await this.rows();
    const pick = suggestAccount(accounts, provider);
    if (!pick) return null;
    const account = catalogue.find((a) => a.id === pick.id)!;
    return { account: pick, launch: launchFor(account) };
  }
}
