import { homedir } from 'node:os';
import { join } from 'node:path';
import { nativeOffice, type NativeCodexHistory, type NativeCodexHistoryRow } from './owner-auth/native-module.js';

export interface CodexHistorySession extends Omit<NativeCodexHistoryRow, 'modifiedMs'> {
  lastModified: string;
}

let history: NativeCodexHistory | undefined;

function codexSessionsRoot(): string {
  return join(process.env.CODEX_HOME || join(homedir(), '.codex'), 'sessions');
}

export async function scanCodexSessionsHistory(
  root = codexSessionsRoot(),
  { includePreviews = true }: { includePreviews?: boolean } = {},
): Promise<CodexHistorySession[]> {
  history ??= new (nativeOffice().OfficeCodexHistory)();
  const rows = await history.scan(root, includePreviews);
  return rows.map(({ modifiedMs, ...row }) => ({ ...row, lastModified: new Date(modifiedMs).toISOString() }));
}

/** Rows are newest first, so an originator keeps its latest Codex thread. */
export function codexThreadBySessionId(rows: CodexHistorySession[]): Map<string, string> {
  return new Map(nativeOffice().officeCodexThreadAliases(rows).map(({ session, thread }) => [session, thread]));
}

export function __clearCodexIdentityCache(): void {
  history = undefined;
}
