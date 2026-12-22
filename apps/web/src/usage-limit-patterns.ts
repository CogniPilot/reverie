import { nativeOffice } from './owner-auth/native-module.js';

export interface UsageLimitDetection {
  /** Epoch milliseconds of the provider's stated reset. */
  resetAt: number;
  /** Bounded excerpt for the session log and UI. */
  matched: string;
}

/** Read a usage limit from an ANSI-stripped terminal capture. */
export function detectUsageLimitPause(cleanData: string, now: number = Date.now()): UsageLimitDetection | null {
  return nativeOffice().officeUsageLimitPause(cleanData, now) ?? null;
}
