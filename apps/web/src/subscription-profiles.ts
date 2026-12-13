/** Named subscription profiles. Stores paths and labels only; credentials stay with each CLI. */
import { homedir } from 'node:os';
import { join, resolve } from 'node:path';
import { getDataDir } from './config/instance.js';
import { handlerPath } from './rust-routes/config.js';
import { nativeRequest } from './native-request.js';
import type { PlanAccount } from './plan-accounts.js';
import { getCli, listClis } from './config/cli-registry/registry.js';
import { ensureOpenCodeSubscriptionAuth } from './opencode-subscription-auth.js';

export type SubscriptionProvider = 'anthropic' | 'openai';
export interface SubscriptionProfile {
  id: string;
  label: string;
  provider: SubscriptionProvider;
  configDir: string;
  openCodeDataDir: string;
}
export type SubscriptionSelection = Pick<SubscriptionProfile, 'id' | 'label' | 'provider'>;

export function defaultSubscriptionProfiles(): SubscriptionProfile[] {
  const h = homedir();
  const openCodeDataDir = process.env.XDG_DATA_HOME || join(h, '.local/share');
  return [
    {
      id: 'anthropic-default',
      label: 'Default Claude',
      provider: 'anthropic',
      configDir: process.env.CLAUDE_CONFIG_DIR || join(h, '.claude'),
      openCodeDataDir,
    },
    {
      id: 'openai-default',
      label: 'Default Codex',
      provider: 'openai',
      configDir: process.env.CODEX_HOME || join(h, '.codex'),
      openCodeDataDir,
    },
  ];
}

/** Environment observed by the console. Login-directory paths are sent on stdin. */
export function subscriptionProfileRequest() {
  return {
    env: {
      CLAUDE_CONFIG_DIR: process.env.CLAUDE_CONFIG_DIR,
      CODEX_HOME: process.env.CODEX_HOME,
      XDG_DATA_HOME: process.env.XDG_DATA_HOME,
    },
    home: homedir(),
    cwd: process.cwd(),
    platform: process.platform,
    dataDir: getDataDir(),
  };
}

export async function readSubscriptionProfiles(): Promise<SubscriptionProfile[]> {
  return (await subscriptionCatalogue(
    '--profile-catalogue', subscriptionProfileRequest()
  )).profiles;
}

type ProfileRequest = ReturnType<typeof subscriptionProfileRequest>;
// Matches the native catalogue transport bound. Large rosters can send more than one request.
const MAX_PLAN_REQUEST_BYTES = 8 * 1024 * 1024;
export class PlanCatalogueRequestTooLarge extends Error {}
export interface PlanSelection {
  profileId?: number[];
  claudeConfigDir?: number[];
  codexHome?: number[];
  nativeProvider?: SubscriptionProvider;
}

interface PlanIdentity {
  profileId?: number[];
  provider: SubscriptionProvider;
  realDir: string;
  isDefault: boolean;
}

interface Catalogues {
  '--profile-catalogue': { request: ProfileRequest; data: { profiles: SubscriptionProfile[] } };
  '--plan-catalogue': {
    request: { request: ProfileRequest; accountsHome: string; sessions?: PlanSelection[] };
    data: { accounts: PlanAccount[]; bindings: Array<number | null> };
  };
  '--plan-bindings': {
    request: { cwd: string; platform: string; accounts: PlanIdentity[]; sessions: PlanSelection[] };
    data: { bindings: Array<number | null> };
  };
}

export async function subscriptionCatalogue<K extends keyof Catalogues>(
  command: K,
  request: Catalogues[K]['request']
): Promise<Catalogues[K]['data']> {
  const input = JSON.stringify(request);
  if (command !== '--profile-catalogue' && Buffer.byteLength(input) > MAX_PLAN_REQUEST_BYTES)
    throw new PlanCatalogueRequestTooLarge('Plan catalogue request is too large');
  const response = await nativeRequest(
    handlerPath(process.env), [command], input, 8 * 1024 * 1024
  );
  const result = JSON.parse(response) as
    | { success: true; data: Catalogues[K]['data'] }
    | { success: false; error: string };
  if (!result.success) throw new Error(result.error);
  return result.data;
}

export class DuplicateLabelError extends Error {}
export class ProfileStoreUnavailable extends Error {}
export class ProfileWriteUnconfirmed extends Error {
  constructor() {
    super('The account update could not be confirmed. Refresh the account list before trying again.');
  }
}

type ProfileMutation =
  | { kind: 'add'; label: number[]; provider: SubscriptionProvider; configDir?: number[] }
  | { kind: 'rename'; id: number[]; label: number[] }
  | { kind: 'remove'; id: number[] };

type MutationReceipt = { profile: SubscriptionProfile | null; from?: string };
type MutationReply =
  | { success: true; data: MutationReceipt }
  | { success: false; error: string; errorCode: string };

export function codeUnits(value: string): number[] {
  return Array.from({ length: value.length }, (_, index) => value.charCodeAt(index));
}

async function changeProfile(mutation: ProfileMutation): Promise<MutationReceipt> {
  const handler = handlerPath(process.env);
  const input = JSON.stringify({ request: subscriptionProfileRequest(), mutation });
  let reply: MutationReply;
  try {
    reply = JSON.parse(await nativeRequest(handler, ['--profile-mutation'], input, 8 * 1024 * 1024));
  } catch {
    // If the helper disappears after dispatch, the publication may already exist.
    throw new ProfileWriteUnconfirmed();
  }
  if (reply?.success === true && reply.data && typeof reply.data === 'object' && 'profile' in reply.data)
    return reply.data;
  if (reply?.success !== false) throw new ProfileWriteUnconfirmed();
  switch (reply.errorCode) {
    case 'DUPLICATE_LABEL': throw new DuplicateLabelError(reply.error);
    case 'STORE_UNAVAILABLE': throw new ProfileStoreUnavailable(reply.error);
    case 'WRITE_UNCONFIRMED': throw new ProfileWriteUnconfirmed();
    default: throw new Error(reply.error);
  }
}

export async function addSubscriptionProfile(input: {
  label: string;
  provider: SubscriptionProvider;
  configDir?: string;
}): Promise<SubscriptionProfile> {
  const { profile } = await changeProfile({
    kind: 'add',
    label: codeUnits(input.label),
    provider: input.provider,
    configDir: input.configDir ? codeUnits(input.configDir) : undefined,
  });
  if (!profile) throw new ProfileWriteUnconfirmed();
  return profile;
}

export async function renameSubscriptionProfile(
  id: string,
  label: string
): Promise<{ profile: SubscriptionProfile; from: string } | null> {
  const { profile, from } = await changeProfile({ kind: 'rename', id: codeUnits(id), label: codeUnits(label) });
  if (!profile) return null;
  if (typeof from !== 'string') throw new ProfileWriteUnconfirmed();
  return { profile, from };
}

export async function removeSubscriptionProfile(id: string): Promise<SubscriptionProfile | null> {
  return (await changeProfile({ kind: 'remove', id: codeUnits(id) })).profile;
}

/** Resolve by existing registry capabilities, so custom CLI entries can take the same profiles. */
export function subscriptionBinding(mode: string, provider: SubscriptionProvider): 'native' | 'opencode' | null {
  const cap = getCli(mode)?.capabilities;
  const relocation = cap?.mcpConfig?.relocation?.envVar;
  if (
    (provider === 'anthropic' && relocation === 'CLAUDE_CONFIG_DIR') ||
    (provider === 'openai' && relocation === 'CODEX_HOME')
  )
    return 'native';
  const injection = cap?.customModelInjection;
  // A Claude subscription is only for Claude Code; OpenCode takes OpenAI accounts, API keys or local models.
  if (provider === 'openai' && injection?.kind === 'configContentEnv' && injection.envVar === 'OPENCODE_CONFIG_CONTENT')
    return 'opencode';
  return null;
}

export function subscriptionModes(provider: SubscriptionProvider): string[] {
  return listClis()
    .filter((c) => subscriptionBinding(c.id, provider))
    .map((c) => c.id);
}

export function subscriptionEnvironment(profile: SubscriptionProfile, mode: string): Record<string, string> {
  const binding = subscriptionBinding(mode, profile.provider);
  if (!binding) throw new Error('This agent does not support the selected account provider');
  // Leaving the default Claude directory unset preserves its existing ~/.claude.json.
  const defaults = defaultSubscriptionProfiles().find((p) => p.id === profile.id);
  const env: Record<string, string> = {};
  if (!defaults || resolve(defaults.configDir) !== resolve(profile.configDir)) {
    env[profile.provider === 'anthropic' ? 'CLAUDE_CONFIG_DIR' : 'CODEX_HOME'] = profile.configDir;
  }
  if (binding === 'opencode') {
    env.XDG_DATA_HOME = profile.openCodeDataDir;
    env.OPENCODE_CONFIG_CONTENT = JSON.stringify({ model: 'openai/gpt-5.4' });
  }
  return env;
}

export async function selectedSubscription(
  id: string | undefined,
  mode: string
): Promise<{ selection?: SubscriptionSelection; env: Record<string, string> }> {
  if (!id) return { env: {} };
  const profile = (await readSubscriptionProfiles()).find((p) => p.id === id);
  if (!profile) throw new Error('The selected account profile no longer exists');
  if (profile.provider === 'openai' && subscriptionBinding(mode, profile.provider) === 'opencode') {
    await ensureOpenCodeSubscriptionAuth(profile);
  }
  return {
    selection: { id: profile.id, label: profile.label, provider: profile.provider },
    env: subscriptionEnvironment(profile, mode),
  };
}
