import { dataPath } from '../instance.js';
import { nativeOffice } from '../../owner-auth/native-module.js';
import type { NiceConfig } from '../../types.js';
import { getAugmentedPath } from '../../utils/claude-cli-resolver.js';
import { getCli } from './registry.js';

function cliEnvironment(mode: string) {
  const cli = getCli(mode)?.env;
  return { unset: cli?.unset ?? [], exports: cli?.exports ?? [] };
}

interface LocalPane {
  mode: string;
  sessionId: string;
  muxName: string;
  cliDir: string | null;
}

/** Only registry declarations and the hook secret path go in the command. */
export function captureLocalMuxStartup(local: LocalPane) {
  return JSON.stringify({
    sessionId: local.sessionId,
    muxName: local.muxName,
    cliDir: local.cliDir,
    apiUrl: process.env.REVERIE_API_URL,
    workerSocket: Boolean(process.env.REVERIE_WORKER_SOCKET),
    hookSecretFile: dataPath('hook-secret'),
    cli: cliEnvironment(local.mode),
  });
}

export function muxStartupProgram(command: string, nice?: NiceConfig, local?: string): string {
  return nativeOffice().officeMuxStartupProgram(
    command, nice?.enabled ? nice.niceValue : undefined, local,
  );
}

function terminalEnvironmentWire(launch: object): string {
  return nativeOffice().officeDirectEnvironment(JSON.stringify(process.env), JSON.stringify(launch));
}

export function directPtyEnvironmentWire(kind: 'claude' | 'shell', sessionId: string): string {
  const identity = { kind, sessionId, hookSecretFile: dataPath('hook-secret') };
  return terminalEnvironmentWire(kind === 'claude' ? {
    ...identity,
    path: getAugmentedPath(),
    cli: cliEnvironment('claude'),
  } : identity);
}

export function directClaudeEnvironment(sessionId: string): Record<string, string | undefined> {
  return JSON.parse(directPtyEnvironmentWire('claude', sessionId));
}

export function directShellEnvironment(sessionId: string): Record<string, string | undefined> {
  return JSON.parse(directPtyEnvironmentWire('shell', sessionId));
}

export function muxAttachEnvironment(truecolor = false): Record<string, string | undefined> {
  return JSON.parse(terminalEnvironmentWire({ kind: 'muxAttach', truecolor }));
}
