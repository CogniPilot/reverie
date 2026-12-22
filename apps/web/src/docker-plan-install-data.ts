/** Closed path/receipt DATA for the fixed native installer. None of these values
 * provides source-stop, account, request, paid-dispatch or provider authority. */
import type { DockerEmployeeContinuationRecord } from './docker-employee-continuation-data.js';
import { DockerEmployeeContinuationError } from './docker-employee-continuation.js';
import { nativeOffice } from './owner-auth/native-module.js';
export interface DockerPlanGeneration {
  operationId: string;
  projectionDigest: string;
  provider: 'anthropic' | 'openai';
  containerId: string;
}
export function dockerPlanGeneration(input: DockerPlanGeneration): Readonly<{
  generation: string;
  configDir: string;
  identityFile: string;
}> {
  return Object.freeze(JSON.parse(nativeOffice().officePlanGenerationPaths(JSON.stringify(input))));
}
export function dockerPlanDestinationEnvironment(
  source: readonly string[],
  input: Omit<DockerPlanGeneration, 'containerId'>
): readonly string[] {
  const wire = nativeOffice().officePlanDestinationEnvironment(JSON.stringify(input), JSON.stringify(source));
  return Object.freeze(JSON.parse(wire) as string[]);
}
type PlanReceipt = {
  version: 1;
  operationId: string;
  sessionId: string;
  containerId: string;
  projectionDigest: string;
  accountId: string;
  provider: 'anthropic' | 'openai';
  contextInputDigest: string;
  installedAuthDigest: string;
  observedAuthDigest: string;
  tokenDigest: string;
  contextDigest: string;
  observedContextDigest: string;
  homeDev: string;
  homeIno: string;
  configDev: string;
  configIno: string;
};
export type DockerPlanInitialReceipt = PlanReceipt & { purpose: 'reverie-plan-installed-v1'; readMode: 'initial' };
/** Historical installed facts are distinct from fresh SDK observations. This
 * never asserts the provider's current authenticated account or launch credit. */
export type DockerPlanLiveReceipt = PlanReceipt & { purpose: 'reverie-plan-live-observation-v1'; readMode: 'live' };

type ReceiptRow = Extract<DockerEmployeeContinuationRecord, { version: 3 }>;
type ReceiptHome = Readonly<{ dev: string; ino: string }>;

export function dockerPlanReceiptScope(row: ReceiptRow): string {
  return nativeOffice().officePlanReceiptScope(JSON.stringify(row));
}

export function readDockerPlanReceipt(wire: string, live: false, row?: ReceiptRow, home?: ReceiptHome): DockerPlanInitialReceipt;
export function readDockerPlanReceipt(wire: string, live: true, row?: ReceiptRow, home?: ReceiptHome): DockerPlanLiveReceipt;
export function readDockerPlanReceipt(wire: string, live: boolean, row?: ReceiptRow, home?: ReceiptHome): PlanReceipt {
  try {
    return JSON.parse(nativeOffice().officeReadPlanReceipt(wire, live, row && dockerPlanReceiptScope(row), home));
  } catch (cause) {
    throw new DockerEmployeeContinuationError(cause instanceof Error ? cause.message : 'DOCKER_PLAN_INSTALL_UNCONFIRMED');
  }
}
