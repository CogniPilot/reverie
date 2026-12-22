import type { NativeCrossAccountCopyStep } from './owner-auth/native-module.js';

/** A copy decision observed on one provider launch. The probe checks that
 * launch again before returning a step, and the writer checks it before input.
 */
export interface CrossAccountCopyDecision {
  read(): NativeCrossAccountCopyStep | null | undefined;
  press(step: NativeCrossAccountCopyStep, granted: () => boolean): Promise<'written' | 'refused' | 'unconfirmed'>;
}

export function sameCopyStep(
  expected: NativeCrossAccountCopyStep,
  found: NativeCrossAccountCopyStep | null | undefined,
): boolean {
  return !!found && expected.screen === found.screen && expected.selection === found.selection && expected.key === found.key;
}
