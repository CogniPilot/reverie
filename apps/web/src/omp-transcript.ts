import { homedir } from 'node:os';
import { nativeOffice } from './owner-auth/native-module.js';

/** Past Sessions also includes conversations without a saved Reverie session row. */
export async function scanOmpSessionsHistory() {
  const rows = await nativeOffice().officeOmpHistory(homedir());
  return rows.map(({ modifiedMs, ...row }) => ({ ...row, lastModified: new Date(modifiedMs).toISOString() }));
}
