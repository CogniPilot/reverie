/** Docker I/O for the Rust identity-helper configuration and observation rules. */
import type { DockerEmployeeContinuationRecord } from './docker-employee-continuation-data.js';
import type { DockerCredentialHome } from './docker-employee-credential-installer.js';
import type { DockerEngineCommand } from './docker-engine-command.js';
import { DockerEmployeeContinuationError } from './docker-employee-continuation.js';
import { nativeOffice } from './owner-auth/native-module.js';

export interface DockerPlanHelperAction {
  readonly projectionDigest: string;
  readonly payloadDigest: string;
  readonly attempt: string;
  readonly contextSource?: string;
}

type RecordedPlanMaterial = Pick<DockerPlanHelperAction, 'payloadDigest' | 'contextSource'>;

function decode<T>(read: () => string): T {
  try {
    return JSON.parse(read()) as T;
  } catch (error) {
    throw new DockerEmployeeContinuationError(
      error instanceof Error ? error.message : 'DOCKER_PLAN_INSTALL_UNCONFIRMED'
    );
  }
}

export async function identityHelperConfiguration(
  command: DockerEngineCommand,
  row: DockerEmployeeContinuationRecord,
  home: DockerCredentialHome,
  boxId: string,
  plan?: DockerPlanHelperAction
): Promise<Record<string, unknown>> {
  const { version, employeeId, workerImage, request, destination } = row;
  const { user, source, dev, ino } = home;
  const selection = JSON.stringify({
    version,
    employeeId,
    imageId: workerImage.imageId,
    clientManifestDigest: workerImage.clientManifestDigest,
    operationId: request.operationId,
    sessionId: request.sessionId,
    containerId: destination?.containerId,
    accountProjection: version === 3 ? row.planReplacement.account.projectionDigest : undefined,
    home: { user, source, dev, ino },
    boxId,
    plan,
  });
  const image = await command.run(['image', 'inspect', workerImage.imageId]);
  return decode(() => nativeOffice().officeIdentityHelperConfiguration(selection, image));
}

async function observedHelper(command: DockerEngineCommand, id: string): Promise<string> {
  const args = nativeOffice().officeIdentityHelperInspectArguments(id);
  return command.run(args);
}

export async function inspectIdentityHelper(
  command: DockerEngineCommand,
  id: string,
  config: Record<string, unknown>,
  state?: 'created' | 'successful-exit'
): Promise<Record<string, unknown>> {
  const observed = await observedHelper(command, id);
  return decode(() => nativeOffice().officeInspectIdentityHelper(id, JSON.stringify(config), observed, state));
}

export async function readRecordedPlanHelperMaterial(
  command: DockerEngineCommand,
  id: string
): Promise<RecordedPlanMaterial> {
  const observed = await observedHelper(command, id);
  return decode(() => nativeOffice().officeRecordedPlanHelperMaterial(id, observed));
}
