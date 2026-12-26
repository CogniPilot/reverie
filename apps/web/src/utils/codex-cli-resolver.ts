/**
 * @fileoverview Resolve the Codex (OpenAI) CLI binary across common install paths.
 *
 * Mirrors opencode-cli-resolver.ts pattern. Finds the `codex` binary
 * and provides an augmented PATH string for tmux sessions.
 *
 * @module utils/codex-cli-resolver
 */

import { getCli } from '../config/cli-registry/registry.js';
import { expandHome } from './cli-resolver.js';
import { createCliExecutableResolver, formatCliNotFoundMessage } from './cli-executable-resolver.js';
import { nativeOffice } from '../owner-auth/native-module.js';
import type { StatusTelemetry } from '../usage-telemetry.js';

/**
 * Directories probed after `which`, read from this CLI's registry entry so the spawn
 * path, `reverie doctor` and this resolver cannot disagree about where to look.
 * `~` is expanded by `expandHome`; nothing else is interpreted.
 */
const CODEX_SEARCH_DIRS = (): string[] => (getCli('codex')?.discovery.searchDirs ?? []).map(expandHome);

const CODEX_BINARY = process.platform === 'win32' ? 'codex.exe' : 'codex';
const codexResolver = createCliExecutableResolver({ binary: CODEX_BINARY, searchDirs: CODEX_SEARCH_DIRS });
const CODEX_NOT_FOUND = 'Codex CLI not found. Install with: npm install -g @openai/codex';

/**
 * Finds the directory containing the `codex` binary.
 * Checks `which codex` first, then falls back to common install locations.
 * Result is cached for subsequent calls.
 *
 * @returns Directory path, or null if not found
 */
export function resolveCodexDir(): string | null {
  return codexResolver.resolve()?.directory ?? null;
}

/** Absolute Codex executable path, for direct app-server requests. */
export function resolveCodexBinaryPath(): string | null {
  return codexResolver.resolve()?.binaryPath ?? null;
}

/**
 * Check if Codex CLI is available on the system.
 */
export function isCodexAvailable(): boolean {
  return resolveCodexDir() !== null;
}

export function getCodexNotFoundMessage(): string {
  return formatCliNotFoundMessage(CODEX_NOT_FOUND, codexResolver.diagnostics());
}

/** Read the signed-in host account's main Codex limits. */
export async function readCodexPlanUsage(binaryPath: string, clientVersion: string): Promise<StatusTelemetry | null> {
  const wire = await nativeOffice().officeReadCodexUsage(binaryPath, clientVersion);
  return wire == null ? null : (JSON.parse(wire) as StatusTelemetry);
}
