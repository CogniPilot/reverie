/** Build-paired fixed-role compatibility is earned before stopping a source.
 * A version string, image label or refusal prefix alone grants nothing. */
import { nativeOffice } from './owner-auth/native-module.js';
import { PlanMoveError } from './plan-move.js';
export function parseDockerPlanProtocol(text: string): void {
  try {
    if (!nativeOffice().officeVerifyPlanProtocol(text)) throw Error();
  } catch {
    throw new PlanMoveError('The packaged native plan protocol is unavailable', 503);
  }
}
export async function requireDockerPlanProtocol(manifestDigest: string, current: () => void): Promise<void> {
  current();
  let confirmed: boolean;
  try {
    confirmed = await nativeOffice().officeVerifyInstalledPlanProtocol(manifestDigest);
  } catch {
    confirmed = false;
  }
  current();
  if (!confirmed)
    throw new PlanMoveError('The current protected worker/client pairing cannot install and verify plan generations', 503);
}
