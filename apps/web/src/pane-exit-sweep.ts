import { nativeOffice } from './owner-auth/native-module.js';
import type { PaneExit } from './types/index.js';

/** Audit reason for a session closed by the clean-exit sweep. */
export const CLEAN_EXIT_CLOSE_REASON = 'agent exited cleanly (status 0)';

export function isCleanPaneExit(exit: PaneExit | undefined): boolean {
  const status = typeof exit?.status === 'number' ? exit.status : undefined;
  return nativeOffice().officeIsCleanPaneExit(status, exit?.signal !== undefined);
}
