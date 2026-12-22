/** Browser and CLI representation of a Rust-validated plan request. */
import { nativeOffice } from './owner-auth/native-module.js';
import type { DockerPlanMoveNotIssuedReceipt } from './plan-move-store.js';

export const PLAN_REQUEST_PHASES = [
  'pending', 'reauthorize-required', 'executing', 'completed', 'failed',
  'recovery-required', 'rejected', 'cancelled', 'expired',
] as const;

export interface PlanRequestRecord {
  id: string;
  owner?: string;
  requestedBy?: string;
  employeeId: string;
  sessionId: string;
  name: string;
  fromAccount: string;
  toAccount: string;
  mode: string;
  targetMode?: 'codex' | 'claude';
  model?: string;
  purpose?: 'runtime-refresh';
  runtimeDigest?: string;
  phase: typeof PLAN_REQUEST_PHASES[number];
  createdAt: number;
  expiresAt: number;
  notified: boolean;
  nonceHash?: string;
  error?: string;
  startRefusal?: DockerPlanMoveNotIssuedReceipt;
  newSession?: string;
  movePhase?: string;
}

export type PlanRequestView = Omit<PlanRequestRecord, 'nonceHash'>;

export function parsePlanRequestRecord(value: unknown): PlanRequestRecord {
  const wire = JSON.stringify(value);
  if (wire === undefined) throw new Error('Invalid plan request');
  nativeOffice().officeValidatePlanRequest(wire);
  return JSON.parse(wire) as PlanRequestRecord;
}
