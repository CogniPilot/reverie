/** Prepare an explicitly selected local Claude account without touching its credentials. */
import { resolve } from 'node:path';
import { nativeOffice } from './owner-auth/native-module.js';
import type { ClaudeMode } from './types.js';
import {startupAccountProfile} from './utils/startup-account-profile.js';
import { readSubscriptionProfiles, type SubscriptionSelection } from './subscription-profiles.js';

interface Preparation {
  selection?: SubscriptionSelection;
  mode: string;
  configDir?: string;
  workingDir: string;
  claudeMode: ClaudeMode;
  remote?: unknown;
  docker?: unknown;
  customModel?: unknown;
}

export async function prepareSelectedClaudeProfile(options: Preparation): Promise<void> {
  // Legacy default accounts intentionally leave CLAUDE_CONFIG_DIR unset and use
  // ~/.claude.json. Never change that global file or another runtime's profile.
  const selected = startupAccountProfile(options.mode)?.selectedAccount;
  if (!selected || options.selection?.provider !== selected.provider || !options.configDir ||
      options.remote || options.docker || options.customModel) return;
  const profile = (await readSubscriptionProfiles()).find(p => p.id === options.selection!.id);
  if (!profile || profile.provider !== selected.provider || resolve(profile.configDir) !== resolve(options.configDir)) {
    throw new Error('Selected Claude account does not match the launch directory. Select the account again before starting the expert.');
  }
  await nativeOffice().officePrepareSelectedClaudeProfile(
    resolve(profile.configDir),
    options.workingDir,
    options.claudeMode === 'dangerously-skip-permissions',
  );
}
