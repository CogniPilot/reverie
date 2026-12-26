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
import { basename, join } from 'node:path';
import { promisify } from 'node:util';
import { nativeOffice } from './owner-auth/native-module.js';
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
import { toMs, type PlanPace } from './plan-pace.js';
import { PlanUsageHistory, type PlanMoveQuery, type UsageHistory } from './plan-usage-history.js';
import type { CostSample, PlanAgentBurn, PlanCostTracker } from './plan-agent-burn.js';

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
  /** True when a status-line or stored reading exceeds the history service's freshness threshold. */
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
  historyRoot: string;
  /** Per-session status-line cost samples (Claude Code only); without it no per-agent burn is computed. */
  costs?: PlanCostTracker;
  home?: string;
  now?: () => number;
  gpu?: () => Promise<GpuStatus>;
}

function readingWire({ status, authState, updatedAt, usageError, usage }: SubscriptionUsage) {
  return { status, authState, updatedAt, usageError, usage: usageWire(usage) };
}

function usageWire(value: SubscriptionUsage['usage']) {
  const window = (reading?: NonNullable<SubscriptionUsage['usage']>['fiveHour']) =>
    reading && { usedPercentage: reading.usedPercentage, resetAt: toMs(reading.resetAt) };
  return value && {
    fiveHour: window(value.fiveHour),
    sevenDay: window(value.sevenDay),
    bankedResets: value.bankedResets,
  };
}

function costSessions(sessions: PlanSession[], costs: Record<string, CostSample[]>) {
  return sessions.map(({ id, name }) => ({ id, name, costs: costs[id] ?? [] }))
    .sort((a, b) => a.name.localeCompare(b.name));
}

export class PlanService {
  private readonly usage: PlanUsageHistory;

  constructor(private readonly deps: PlanServiceDeps) {
    this.usage = new PlanUsageHistory(deps.historyRoot);
  }

  private now(): number {
    return (this.deps.now ?? Date.now)();
  }

  /** Resolves once every history write started so far has finished (for shutdown and for tests that remove the file's directory). */
  settled(): Promise<void> {
    return this.usage.settled();
  }

  private async assignedCatalogue() {
    const sessions = Array.from(this.deps.sessions());
    const members = sessions.map(({ id, name, mode, status }) => ({ id, name, mode, status }));
    const { accounts: catalogue, bindings } = await catalogueWithBindings(this.deps.home ?? homedir(), sessions);
    const assigned = nativeOffice().officePlanAllocationGroups(catalogue.length, sessions.length, bindings)
      .map(group => group.map(index => members[index]));
    return { catalogue, assigned };
  }

  async allocations(): Promise<{ generatedAt: number; accounts: Array<{ id: string; sessionIds: string[] }> }> {
    const { catalogue, assigned } = await this.assignedCatalogue();
    return {
      generatedAt: this.now(),
      accounts: catalogue.map((account, index) => ({
        id: account.id,
        sessionIds: assigned[index].map(session => session.id),
      })),
    };
  }

  /** Every account with its pace and sessions; records one usage sample per account. */
  async rows(includePoints = false, move?: PlanMoveQuery) {
    const { catalogue, assigned: sessionsByAccount } = await this.assignedCatalogue();
    const now = this.now();
    const providerReadings = Promise.all(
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
    const [readings, costs] = await Promise.all([providerReadings, this.deps.costs?.snapshot().catch(() => null) ?? null]);
    const accounts = catalogue.map(({ id, label, provider, profileId, acctName, isDefault }, index) => {
      const sessions = sessionsByAccount[index];
      const latest = getLatestAccountPlanUsage(id);
      return {
        subject: { id, label, provider, profileId, acctName, isDefault, sessions },
        reading: readingWire(readings[index]),
        statusline: latest?.usage ? { updatedAt: latest.updatedAt, usage: usageWire(latest.usage) } : undefined,
        burn: provider === 'anthropic' && costs ? { sessions: costSessions(sessions, costs) } : undefined,
      };
    });
    const data = await this.usage.rows({
      at: now, accounts, includePoints, moveImpact: move, coordinatorIds: this.deps.coordinatorIds(),
    });
    return { ...data, catalogue };
  }

  /** A copy of the per-account weekly usage samples. */
  async usageHistory(): Promise<UsageHistory> {
    return (await this.usage.refresh(this.now(), [])).history;
  }

  async plans(): Promise<{ generatedAt: number; accounts: PlanRow[]; gpu: GpuStatus }> {
    const [{ accounts }, gpu] = await Promise.all([
      this.rows(),
      (this.deps.gpu ?? (() => gpuStatus(this.deps.home)))(),
    ]);
    return { generatedAt: this.now(), accounts, gpu };
  }

  /** Preview a session move against the same usage snapshot as the plan rows. */
  async moveImpact(sessionId: string, toId: string) {
    const { impact } = await this.rows(false, { sessionId, toId });
    return impact;
  }

  /** One catalogue account by id (a Plans row id), or undefined. */
  async account(id: string): Promise<PlanAccount | undefined> {
    return (await this.catalogue()).find((a) => a.id === id);
  }

  catalogue(): Promise<PlanAccount[]> {
    return planCatalogue(this.deps.home);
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
    const { accounts, catalogue, suggestions } = await this.rows();
    const id = suggestions[provider];
    if (id === undefined) return null;
    const pick = accounts.find((account) => account.id === id);
    const account = catalogue.find((account) => account.id === id);
    if (!pick || !account) throw Error('The native recommendation did not match the plan catalogue');
    return { account: pick, launch: launchFor(account) };
  }
}
