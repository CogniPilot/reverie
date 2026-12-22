/** Adapt the saved employee recipe and locked stock registry to the Rust codec. */
import type { CompanyEmployee } from './company-types.js';
import type { RuntimeRecipe } from './expert-runtime-recipe.js';
import { nativeOffice, type NativeDockerSource } from './owner-auth/native-module.js';
import type { SessionState } from './types.js';
import { nativeThreadProfile, observedStockThreadProtocol } from './utils/native-thread-profile.js';

let savedFields: readonly string[] | undefined;

export function observeDockerWorkerSource(saved: SessionState) {
  savedFields ??= nativeOffice().officeDockerRecipeFields();
  const state = saved as unknown as Record<string, unknown>;
  const fields = Object.fromEntries(savedFields.map((name) => [name, state[name]]));
  const { id, owner, remote, providerDispatchHeld, terminalInputHeld, docker } = saved;
  return {
    saved: JSON.stringify({ id, owner, remote: Boolean(remote), providerDispatchHeld, terminalInputHeld,
      docker: docker && { containerName: docker.containerName }, ...fields }),
    protocol: JSON.stringify(observedStockThreadProtocol(saved.mode ?? 'claude')),
  };
}

export function dockerEmployeeSource(employee: CompanyEmployee, saved: SessionState): NativeDockerSource {
  const office = nativeOffice();
  const source = observeDockerWorkerSource(saved);
  const { id: employeeId, owner, sessionId, sessionGeneration: generation, runtimeRecipe: recipe, threadId: thread } = employee;
  return office.officeDockerSource(
    JSON.stringify({ employeeId, owner, sessionId, generation, recipe, thread }),
    source.saved,
    source.protocol
  );
}

export function dockerEmployeeSourceDigest(employee: CompanyEmployee, saved: SessionState): string {
  return dockerEmployeeSource(employee, saved).launchDigest();
}

export function dockerEmployeeProviderSourceDigest(employee: CompanyEmployee, saved: SessionState): string {
  return dockerEmployeeSource(employee, saved).providerDigest();
}

export function dockerProviderRuntimeRecipeDigest(recipe: RuntimeRecipe | undefined): string {
  return nativeOffice().officeDockerRecipeDigest(
    JSON.stringify(recipe ?? null),
    nativeThreadProfile(recipe?.mode)?.name
  );
}

export function legacyDockerProviderSourceMatches(
  employee: CompanyEmployee,
  saved: SessionState,
  originalDigest: string
): boolean {
  return dockerEmployeeSource(employee, saved).legacyMatches(originalDigest);
}
