import { z } from 'zod';
import { nativeOffice } from '../../src/owner-auth/native-module.js';
import { DockerPlanMoveJournalState, type DockerPlanMoveSeed } from '../../src/docker-plan-move-data.js';

const states = z.tuple([DockerPlanMoveJournalState, DockerPlanMoveJournalState]);

export function dockerPlanMaximumStates(seed: DockerPlanMoveSeed, epoch: string): DockerPlanMoveJournalState[] {
  return states.parse(JSON.parse(nativeOffice().officePlanMoveMaximumStates(JSON.stringify(seed), epoch)));
}

export function dockerPlanMaximumStateBytes(seed: DockerPlanMoveSeed, epoch: string): number {
  return Math.max(...dockerPlanMaximumStates(seed, epoch).map((value) => Buffer.byteLength(JSON.stringify(value))));
}
