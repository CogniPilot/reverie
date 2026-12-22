/** Transport for bounded provider turn observations. */
import { nativeOffice } from './owner-auth/native-module.js';

export type ProviderErrorKind = 'usage-limit' | 'prompt-too-long' | 'api-error' | 'account-refused';

export interface PaneTurn {
  prompt: string;
  errors: ProviderErrorKind[];
  acted: boolean;
  errorRows: string[];
}

export function accountRefusal(text: string): string | undefined {
  return nativeOffice().officePaneAccountRefusal(text) ?? undefined;
}

export function paneTurns(screen: string | null | undefined, glyph: string): PaneTurn[] {
  return nativeOffice().officePaneTurns(screen, glyph);
}

export function lastPaneTurn(screen: string | null | undefined, glyph: string): PaneTurn | undefined {
  return paneTurns(screen, glyph).at(-1);
}

export function failedAtOnce(turn: PaneTurn | undefined): boolean {
  return nativeOffice().officePaneFailedAtOnce(turn?.acted ?? false, !!turn?.errors.length);
}
