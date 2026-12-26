/** Access the installed hook credential through its Rust owner. */
import { resolve } from 'node:path';
import { getDataDir } from './instance.js';
import { nativeOffice } from '../owner-auth/native-module.js';

export const HOOK_SECRET_HEADER = 'X-Reverie-Hook-Secret';

type Credential = InstanceType<ReturnType<typeof nativeOffice>['OfficeHookCredential']>;
let loaded: { root: string; credential: Credential } | undefined;

function hookCredential(): Credential {
  const root = resolve(getDataDir());
  if (loaded?.root !== root) loaded = { root, credential: new (nativeOffice().OfficeHookCredential)(root) };
  return loaded.credential;
}

export function getHookSecret(): string {
  return hookCredential().value;
}

export function initializeHookSecret(): void {
  try {
    hookCredential();
  } catch (error) {
    console.error('[hooks] Could not initialize provider hook credentials', error);
  }
}

export function matchesHookSecret(presented: unknown): boolean {
  if (typeof presented !== 'string' || !presented) return false;
  try {
    return hookCredential().matches(presented);
  } catch {
    return false;
  }
}
