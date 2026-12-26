import { join } from 'node:path';
import { nativeOffice } from './owner-auth/native-module.js';

export async function scanClaudeHistory(home: string, projectKey?: string) {
  const rows = await nativeOffice().officeClaudeHistory(join(home, '.claude', 'projects'), home, projectKey);
  return rows.map(({ modifiedMs, ...row }) => ({ ...row, lastModified: new Date(modifiedMs).toISOString() }));
}
