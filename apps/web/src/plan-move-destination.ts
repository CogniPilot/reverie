import type { PlanService } from './plan-accounts.js';
import { nativeOffice } from './owner-auth/native-module.js';
import { PlanMoveError } from './plan-move.js';
import { resolveCodexBinaryPath } from './utils/codex-cli-resolver.js';
import type { DockerPlanMoveSeed } from './docker-plan-move-data.js';

type SeedTarget = Pick<DockerPlanMoveSeed['target'], 'accountId' | 'provider' | 'accountSnapshotDigest'>;

export interface PlanMoveDestinationReservation {
  require(target: SeedTarget): void;
  refresh(): Promise<void>;
}

export interface PlanMoveDestination {
  mode: 'codex' | 'claude';
  reservation?: PlanMoveDestinationReservation;
}

function destinationError(error: unknown): never {
  switch (error instanceof Error && error.message) {
    case 'PLAN_DESTINATION_NOT_SIGNED_IN':
      throw new PlanMoveError('Sign in to the destination plan before moving an expert');
    case 'PLAN_DESTINATION_CHANGED':
      throw new PlanMoveError('The destination plan changed while checking sign-in');
    default:
      throw new PlanMoveError('The destination plan sign-in could not be verified');
  }
}

/** Resolve only the requested plan. Rust holds its credential during the probe and catalogue recheck. */
export async function planMoveDestination(
  plans: Pick<PlanService, 'account'>,
  target: string
): Promise<PlanMoveDestination> {
  const selected = await plans.account(target);
  if (!selected) throw new PlanMoveError('Choose an available destination plan');
  try {
    const checked = await nativeOffice().officeCheckPlanDestination(
      JSON.stringify(selected),
      selected.provider === 'openai' ? resolveCodexBinaryPath() ?? undefined : undefined
    );
    const observe = async () => JSON.stringify(await plans.account(target).catch(() => undefined));
    const verified = checked.seal(await observe());
    return {
      mode: verified.mode(),
      reservation: Object.freeze({
        require: (candidate: SeedTarget) => {
          try {
            verified.requireReservation(candidate.accountId, candidate.provider, candidate.accountSnapshotDigest);
          } catch (error) {
            destinationError(error);
          }
        },
        refresh: async () => {
          try {
            verified.requireSelection(await observe());
          } catch (error) {
            destinationError(error);
          }
        },
      }),
    };
  } catch (error) {
    destinationError(error);
  }
}
