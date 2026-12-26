import { nativeOffice } from '../../src/owner-auth/native-module.js';
import type { ClaudeMode, EffortLevel } from '../../src/types.js';

export function buildInteractiveArgs(
  sessionId: string,
  claudeMode: ClaudeMode,
  model?: string,
  allowedTools?: string,
  effort?: EffortLevel,
  sessionName?: string,
  cliVersion?: string | null,
  advisorModel?: string,
): string[] {
  return nativeOffice().officeDirectClaudeArguments(JSON.stringify({
    kind: 'interactive', sessionId, claudeMode, model, allowedTools, effort, sessionName, cliVersion, advisorModel,
  }));
}

export function buildNameCliArgs(name: string | undefined, version: string | null | undefined): string[] {
  return buildInteractiveArgs('fixture', 'normal', undefined, undefined, undefined, name, version).slice(2);
}

export function sanitizeCliSessionName(name?: string): string | undefined {
  return name ? nativeOffice().officeSanitizeCliSessionName(name) ?? undefined : undefined;
}

export function buildEffortCliArgs(effort?: EffortLevel): string[] {
  const { effortLevel, settingsJson } = nativeOffice().officeClaudePreferences(effort, undefined, undefined, false);
  if (effortLevel) return ['--effort', effortLevel];
  return settingsJson ? ['--settings', settingsJson] : [];
}

export function buildAdvisorSettings(advisor?: string): { advisorModel?: string } {
  const { settingsJson } = nativeOffice().officeClaudePreferences(undefined, advisor, undefined, false);
  return settingsJson ? JSON.parse(settingsJson) as { advisorModel?: string } : {};
}
