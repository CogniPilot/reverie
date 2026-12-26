/** Project-hook trust for the original launch and Reverie's managed Codex recipe. */
import { isAbsolute, join } from 'node:path';
import { contextHookScripts } from './hooks-config.js';
import { nativeOffice } from './owner-auth/native-module.js';

export async function reverieCodexHookTrust(workingDir: string): Promise<Record<string, string>> {
  const snapshot = await nativeOffice().officeReadCodexWorkspaceHooks(workingDir);
  if (!snapshot) return {};
  const roots = [workingDir];
  if (snapshot.realRoot && snapshot.realRoot !== workingDir) roots.push(snapshot.realRoot);
  return reverieCodexHookTrustFromText(snapshot.text, roots);
}

export function reverieCodexHookTrustFromText(text: string, roots: readonly string[]): Record<string, string> {
  if (roots.some(root => !isAbsolute(root) || /[\0\r\n]/.test(root))) return {};
  const paths = roots.map(root => join(root, '.codex', 'hooks.json'));
  return JSON.parse(nativeOffice().officeClassifyCodexHookTrust(text, paths, contextHookScripts())) as Record<string, string>;
}

export function codexHookTrustArgument(trust: Record<string, string>): string | undefined {
  return nativeOffice().officeCodexHookTrustArgument(JSON.stringify(trust)) ?? undefined;
}
