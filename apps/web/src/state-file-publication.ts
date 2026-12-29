import { resolve } from 'node:path';
import { nativeOffice, type MainStateProblem, type NativeMainStatePublication, type NativeStateSubmission } from './owner-auth/native-module.js';

export class StateFileWriteError extends Error {
  constructor(
    readonly uncertain: boolean,
    readonly detail: unknown,
    readonly cleanupErrors: readonly unknown[] = []
  ) {
    super('Main state write failed');
  }
}

function report(problem: MainStateProblem | null | undefined, cause?: unknown): void {
  if (problem) throw new StateFileWriteError(problem.uncertain, cause ?? new Error(problem.code), problem.cleanup);
}

export function publishStateFile(
  file: string, ticket: NativeStateSubmission, publication: NativeMainStatePublication,
  validate?: () => void
): void {
  const office = nativeOffice();
  let cause: unknown;
  const guard = validate && (() => {
    try {
      validate();
      return true;
    } catch (error) {
      cause = error;
      return false;
    }
  });
  let problem;
  try {
    problem = office.officePublishMainState(resolve(file), ticket, publication, guard);
  } catch (error) {
    throw new StateFileWriteError(true, error);
  }
  report(problem, cause);
}

export async function saveStateFile(file: string, ticket: NativeStateSubmission, publication: NativeMainStatePublication): Promise<void> {
  const office = nativeOffice();
  let problem;
  try {
    problem = await office.officeSaveMainState(resolve(file), ticket, publication);
  } catch (error) {
    throw new StateFileWriteError(true, error);
  }
  report(problem);
}
