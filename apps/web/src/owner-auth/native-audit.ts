import { nativeOffice } from './native-module.js';

export async function appendOwnerAudit(
  file: string, event: string, nowMs: number, detail: Record<string, unknown>,
): Promise<void> {
  await nativeOffice().officeOwnerAppendAudit(file, JSON.stringify({ event, nowMs, detail }));
}
