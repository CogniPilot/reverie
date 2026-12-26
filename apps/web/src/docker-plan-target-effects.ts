import type { PlanMoveDockerJournal } from './plan-move-docker.js';
import { PlanMoveError } from './plan-move.js';
import type { NativePlanCursorWrite, NativePlanTargetFlow, NativePlanTargetReply } from './owner-auth/native-module.js';

export async function runTargetFlow<Step>(
  flow: NativePlanTargetFlow,
  journal: PlanMoveDockerJournal,
  effect: (step: Step) => Promise<NativePlanTargetReply>
): Promise<void> {
  let failure: { cause: unknown } | undefined;
  await flow(JSON.stringify(journal.read()), async (wire) => {
    try {
      journal.current();
      return JSON.stringify(await effect(JSON.parse(wire) as Step));
    } catch (cause) {
      failure = { cause };
      throw cause;
    }
  }).catch((error: unknown) => {
    if (failure) throw failure.cause;
    throw new PlanMoveError(error instanceof Error ? error.message : 'The original target is unconfirmed', 409);
  });
}

export async function writeTargetCursor(
  journal: PlanMoveDockerJournal, step: NativePlanCursorWrite
): Promise<NativePlanTargetReply> {
  await journal.publish(JSON.parse(step.before), JSON.parse(step.after));
  journal.current();
  return { kind: 'committed', wire: JSON.stringify(journal.read()) };
}
