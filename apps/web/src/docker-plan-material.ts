/** Paired Office bindings for the worker's native installer wire. */
import type { DockerPlanSourceContext } from './docker-plan-source-data.js';
import { nativeOffice } from './owner-auth/native-module.js';

type Selection = {
  operationId: string;
  sessionId: string;
  provider: 'anthropic' | 'openai';
  accountId: string;
  context: DockerPlanSourceContext;
};

type Projection = {
  material: Selection & { version: 1; purpose: 'reverie-plan-material-v1'; authDigest: string };
  projectionDigest: string;
  contextInputDigest: string;
};

export function dockerPlanMaterial(input: Selection, authDigest: string): Readonly<Projection> {
  const wire = nativeOffice().officeProjectPlanMaterial(JSON.stringify(input), authDigest);
  return Object.freeze(JSON.parse(wire) as Projection);
}

export function dockerPlanPayload(input: Selection, containerId: string, auth: string, token: string): string {
  return nativeOffice().officeEncodePlanPayload(JSON.stringify(input), containerId, auth, token);
}

export function dockerPlanAuthDigest(text: string): string {
  return nativeOffice().officePlanAuthDigest(text);
}
