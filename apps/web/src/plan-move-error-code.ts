/**
 * The code of a coded refusal, as a plan move keeps it beside its error text. Only the office's own coded refusal
 * classes supply one, from their `code` field and never from a message: a code is built from fixed words in the
 * source (some with a fixed word a fixed helper program printed), so it can be shown where free text cannot.
 */
import { DockerEmployeeContinuationError } from './docker-employee-continuation.js';
import { dockerResourceProbeRaceCode } from './docker-engine-command.js';
import { DockerOwnerStopDiagnosticError } from './docker-owner-stop-status.js';
import { PlanMoveError } from './plan-move.js';

import { isDockerRefusalCode } from './docker-refusal-code.js';
export { DOCKER_REFUSAL_CODE_MAX, dockerRefusalCode, isDockerRefusalCode } from './docker-refusal-code.js';

/** The first coded refusal on the error or its causes, at most eight deep. */
export function planMoveErrorCode(error: unknown): string | undefined {
  let current = error;
  for (let depth = 0; depth < 8 && current instanceof Error; depth++) {
    const code =
      current instanceof DockerEmployeeContinuationError || current instanceof DockerOwnerStopDiagnosticError
        ? current.code
        : current instanceof PlanMoveError
          ? (current as PlanMoveError & { readonly code?: unknown }).code
          : dockerResourceProbeRaceCode(current);
    if (code !== undefined) return isDockerRefusalCode(code) ? code : undefined;
    current = current.cause;
  }
  return undefined;
}
