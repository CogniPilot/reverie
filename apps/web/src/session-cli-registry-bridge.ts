/**
 * @fileoverview Bridges the legacy per-mode spawn options (`buildSpawnCommand`'s option bag
 * in tmux-manager.ts, unchanged on the wire since before this registry existed) onto the CLI
 * registry's generic argv engine (`renderLaunch`).
 *
 * The per-mode `<Mode>Config` objects on `POST /api/sessions` predate the registry and stay
 * on the wire for API compatibility (`docs/versioning-policy.md`), so SOMETHING has to know
 * which field holds which CLI's config. That knowledge is DATA — `launch.legacyConfigField`
 * and `launch.legacyConfigAliases`, declared once per entry in `config/cli-registry/stock.ts`
 * — which is what lets this file stay a generic reader rather than a `switch (mode)`.
 *
 * An entry declaring NO `legacyConfigField` reads its params straight off the top-level
 * option bag. That is claude, whose discrete `claudeMode`/`allowedTools`/`model`/
 * `resumeSessionId` fields predate the `<Mode>Config` pattern — not a special case for
 * claude, just the other of the two shapes the wire has always had.
 *
 * @module session-cli-registry-bridge
 */

import type { CliEntry } from './config/cli-registry/types.js';
import { renderLaunch, type EngineValues, type ParamValues } from './config/cli-registry/argv.js';
import { compareVersions } from './utils/dependency-checker.js';
import { getClaudeCliVersion } from './utils/claude-cli-resolver.js';
import { launcherDefaultTarget } from './utils/cli-launcher.js';
import { getCli } from './config/cli-registry/registry.js';
import {startupAccountProfileForEntry} from './utils/startup-account-profile.js';
import type {
  AntigravityConfig,
  ClaudeMode,
  CodexConfig,
  DeepSeekConfig,
  EffortLevel,
  GeminiConfig,
  GrokConfig,
  OmpConfig,
  OpenCodeConfig,
  PiConfig,
} from './types/session.js';

import { nativeOffice } from './owner-auth/native-module.js';
export interface SpawnBridgeOptions {
  /** Internal fixed capsule settings; never part of persisted provider recipes. */
  boxedWorkerHooks?:boolean;
  mode: string;
  /** Internal, launch-only workspace trust resolved by Session for an authorized container Codex runtime. */
  codexTrustWorkspace?: string;
  /** Internal, launch-only trust for Reverie's own Codex hooks, resolved by Session from the workspace's hooks.json. */
  codexHookTrust?: string;
  sessionId: string;
  model?: string;
  claudeMode?: ClaudeMode;
  allowedTools?: string;
  openCodeConfig?: OpenCodeConfig;
  codexConfig?: CodexConfig;
  geminiConfig?: GeminiConfig;
  antigravityConfig?: AntigravityConfig;
  piConfig?: PiConfig;
  grokConfig?: GrokConfig;
  deepSeekConfig?: DeepSeekConfig;
  ompConfig?: OmpConfig;
  resumeSessionId?: string;
  claudeResumeCandidates?: readonly string[];
  freshClaudeConversation?: string;
  effort?: EffortLevel;
  /** Claude advisor model; rides the same `--settings` JSON as ultracode. */
  advisorModel?: string;
  sessionName?: string;
  claudeCliVersion?: string | null;
  /**
   * Resolved by resolveStatusLineCliCommand (hooks-config.ts) — undefined skips the
   * exporter. Claude only. Rides the SAME `--settings` JSON object as `effortSettingsJson`
   * (see buildSpawnCommandFromRegistry): Claude Code accepts only one `--settings` flag
   * per invocation, so the two must be merged before reaching the argv engine rather than
   * rendered as two independent params.
   */
  statusLineCommand?: string;
}

/**
 * The raw legacy config object this entry's params should be read from: the declared
 * `<Mode>Config` field, or the option bag itself when none is declared.
 */
function legacyConfigFor(entry: CliEntry, options: SpawnBridgeOptions): Record<string, unknown> | undefined {
  const field = entry.launch.legacyConfigField;
  if (field === undefined) return options as unknown as Record<string, unknown>;
  return (options as unknown as Record<string, unknown>)[field] as Record<string, unknown> | undefined;
}

/**
 * Same lookup, addressed by mode rather than by entry, for callers holding only a mode and an
 * option bag (tmux-manager's env configuration). Returns undefined for an unregistered mode.
 */
export function legacyConfigForMode(
  mode: string,
  options: Record<string, unknown>
): Record<string, unknown> | undefined {
  const entry = getCli(mode);
  if (!entry) return undefined;
  return legacyConfigFor(entry, options as unknown as SpawnBridgeOptions);
}

function serializeScalarSettings(rawConfig: Record<string, unknown> | undefined): string {
  return JSON.stringify(Object.fromEntries(Object.entries(rawConfig ?? {}).filter(
    ([, value]) => typeof value === 'string' || typeof value === 'boolean',
  )));
}

/**
 * The env vars this CLI declares in `env.configSetenv`, resolved from its legacy config
 * object — i.e. the ones whose value comes from the CALLER rather than the server's own
 * environment.
 *
 * ⚠️ Re-validated here against the declared `ParamSpec` even though the wire shape is already
 * Zod-checked upstream. These values reach `tmux setenv`, and for DeepSeek the value IS a
 * permission level: a builder must never trust its caller on a security-relevant field, and
 * the cost of re-checking an enum is nothing.
 *
 * A value that fails validation is DROPPED, not defaulted — which is the safe direction: the
 * var goes unset, and the CLI falls back to its own default (for dsh, `workspace-write`,
 * which asks) rather than to something we guessed.
 */
export function configSetenvValues(
  entry: CliEntry,
  rawConfig: Record<string, unknown> | undefined
): Record<string, string> {
  const mappings = entry.env.configSetenv;
  if (!mappings || !rawConfig) return {};
  return JSON.parse(nativeOffice().officeCliConfigEnvironment(
    JSON.stringify(entry.launch), serializeScalarSettings(rawConfig), JSON.stringify(mappings),
  ));
}

/**
 * Which `capabilities.gates` are currently satisfied. `resolveVersion` is called AT MOST
 * ONCE, and only when the entry actually declares a gate — a `--version` subprocess probe
 * has no reason to run for an entry with none.
 */
function resolveGatesPassed(entry: CliEntry, resolveVersion: () => string | null): Set<string> {
  const passed = new Set<string>();
  const gateEntries = Object.entries(entry.capabilities.gates);
  if (gateEntries.length === 0) return passed;
  const cliVersion = resolveVersion();
  if (!cliVersion) return passed; // fail-closed: an unknown version satisfies no gate
  for (const [name, gate] of gateEntries) {
    if (compareVersions(cliVersion, gate.minVersion) >= 0) passed.add(name);
  }
  return passed;
}

/**
 * Render the spawn command for `entry` from the legacy option bag. Returns `undefined` for a
 * `shell`-kind entry (or any entry declaring no launch variants), which callers take as "fall
 * back to the local login-shell resolution" — shell has no CLI to template.
 */
export function buildSpawnCommandFromRegistry(entry: CliEntry, options: SpawnBridgeOptions): string | undefined {
  if (options.freshClaudeConversation !== undefined &&
      startupAccountProfileForEntry(entry)?.name !== 'anthropic-local-account-v1')
    throw Error('Fresh Claude launch requires the shipped launch protocol');
  if (entry.kind === 'shell' || entry.launch.variants.length === 0) return undefined;

  const office = nativeOffice();
  const params: ParamValues = JSON.parse(office.officeCliLegacyParameters(
    JSON.stringify(entry.launch), serializeScalarSettings(legacyConfigFor(entry, options)),
  ));
  const preferences = office.officeClaudePreferences(
    options.effort, options.advisorModel, options.statusLineCommand, options.boxedWorkerHooks === true,
  );

  const engineValues: EngineValues = {
    sessionId: options.sessionId,
    claudeResumeCandidates: options.claudeResumeCandidates,
    freshClaudeConversation: options.freshClaudeConversation,
    sessionName: options.sessionName ? office.officeSanitizeCliSessionName(options.sessionName) ?? undefined : undefined,
    effortLevel: preferences.effortLevel ?? undefined,
    effortSettingsJson: preferences.settingsJson ?? undefined,
  };

  // Only a launcher CLI has one, and resolving it means a filesystem scan of the launcher's
  // profile tree, so skip the lookup entirely for the eight entries that declare no profile.
  if (entry.discovery.launcherProfile !== undefined) {
    engineValues.launcherDefaultTarget = launcherDefaultTarget(entry) ?? undefined;
  }

  // Preserves buildSpawnCommand's original fallback exactly: an EXPLICIT `undefined` probes
  // the local claude CLI (getClaudeCliVersion, null under vitest); an explicit `null` means
  // "known to be unresolvable" and must not probe. The probe only ever runs from
  // resolveGatesPassed, and only for an entry that actually declares a gate, so this stays
  // generic without spawning a stray `claude --version` for every other CLI's launch.
  const gatesPassed = resolveGatesPassed(entry, () =>
    options.claudeCliVersion !== undefined ? options.claudeCliVersion : getClaudeCliVersion()
  );

  const command = renderLaunch(entry.launch, params, engineValues, gatesPassed);
  const trust = options.codexTrustWorkspace && startupAccountProfileForEntry(entry)?.workspaceTrustArgument;
  return trust
    ? `${command} --config ${trust(options.codexTrustWorkspace!)}` +
      (options.codexHookTrust ? ` --config ${options.codexHookTrust}` : '')
    : command;
}
