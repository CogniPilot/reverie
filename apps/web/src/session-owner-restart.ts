import { nativeOffice } from './owner-auth/native-module.js';
import { ProviderDispatchUnconfirmedError } from './session.js';

export type OwnerRestartEffect = 'claim-intent' | 'launch' | 'rollback' | 'preserve-unconfirmed';
export type OwnerRestartFeedback = 'completed' | 'refused' | 'failed' | 'dispatch-unconfirmed';

type OwnerRestartEffects = {
  'claim-intent': () => void | Promise<void>;
  launch: () => Promise<boolean>;
  rollback: () => void | Promise<void>;
  'preserve-unconfirmed': () => void;
};

/** Apply the existing store and provider boundaries on turns selected by Rust. */
export async function runOwnerRestart(effects: OwnerRestartEffects): Promise<boolean> {
  const errors = new Map<OwnerRestartEffect, unknown>();
  const result = await nativeOffice().officeRunOwnerRestart(async effect => {
    try {
      return await effects[effect]() === false ? 'refused' : 'completed';
    } catch (error) {
      errors.set(effect, error);
      return error instanceof ProviderDispatchUnconfirmedError ? 'dispatch-unconfirmed' : 'failed';
    }
  });
  if (!result.failed) return result.restarted;
  if (!errors.has(result.failed)) throw new Error('The original restart could not be confirmed');
  throw errors.get(result.failed);
}
