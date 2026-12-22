/** Closed terminal protocol selection. This is behavior data, never an input grant. */
import { getCli } from './config/cli-registry/registry.js';

interface InputProtocol {
  readonly requiresEmptyComposer: boolean;
  readonly shellKeyGuard: boolean;
  readonly keyBurstMaxChars?: number;
}
export function cliInputProtocol(mode: string): InputProtocol {
  const input = getCli(mode)?.capabilities.terminalInput;
  return Object.freeze({
    requiresEmptyComposer: input?.requiresEmptyComposer ?? false,
    shellKeyGuard: input?.shellKeyGuard === 'bang-shell',
    ...(input?.keyBurstMaxChars === undefined ? {} : { keyBurstMaxChars: input.keyBurstMaxChars }),
  });
}
