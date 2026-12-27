import { nativeOffice } from './owner-auth/native-module.js';
import type { HookEventType } from './types/api.js';

export type ProviderHookReport = {
  event: HookEventType | 'chat_wake';
  sessionId: string;
  data?: Record<string, unknown> | null;
};

function record(value: unknown): value is Record<string, unknown> {
  return value !== null && typeof value === 'object' && !Array.isArray(value);
}

export function readProviderHookReport(value: unknown): ProviderHookReport | string {
  if (!record(value)) return 'Expected a hook report object';
  const { event, sessionId, data } = value;
  const error = nativeOffice().officeProviderCallbackError(
    typeof event === 'string' ? event : undefined,
    typeof sessionId === 'string' && sessionId.length > 0,
    data == null || record(data),
  );
  if (error) return error;
  return { event, sessionId, data } as ProviderHookReport;
}

export interface HookCapabilityOptions {
  /** Absent only when querying the CLI catalog. */
  workspaceHookConfiguration?: 'prepared' | 'opted-out' | 'unknown';
  /** The supervisor bridge is enabled by default for local sessions. */
  deepSeekStatusReporting?: boolean;
  deepSeekBridgeUnreachable?: boolean;
}

/** Wait eligibility and report processing use the same session observations. */
export function sessionHookOptions(session: {
  deepSeekStatusReporting?: boolean;
  docker?: unknown;
  remote?: unknown;
  workspaceHookConfiguration?: 'prepared' | 'opted-out' | 'unknown';
}): HookCapabilityOptions {
  return {
    workspaceHookConfiguration: session.workspaceHookConfiguration ?? 'unknown',
    deepSeekStatusReporting: session.deepSeekStatusReporting,
    deepSeekBridgeUnreachable: Boolean(session.docker || session.remote),
  };
}

export function supervisorContext(options: HookCapabilityOptions) {
  return {
    reporting: options.deepSeekStatusReporting !== false,
    reachable: options.deepSeekBridgeUnreachable !== true,
  };
}
