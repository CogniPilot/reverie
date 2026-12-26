import { getCli } from './config/cli-registry/registry.js';
import { nativeOffice } from './owner-auth/native-module.js';
import { composerGlyphVerified, composerIsEmpty } from './session-submit-verifier.js';

/** Observe Claude's empty composer while its footer lists background tasks. */
export function claudeComposerIsReady(screen: string): boolean {
  return nativeOffice().officeClaudeBackgroundComposer(screen);
}

/** Whether plan recovery can read this CLI's composer from a pane capture: its registry glyph is one
 * `composerIsEmpty` is verified to read. Check before capturing. */
export function planMoveComposerReadable(mode: string): boolean {
  return composerGlyphVerified(getCli(mode)?.capabilities.workDetect?.promptGlyph ?? '');
}

/** The pane shows this CLI's empty composer: its named stricter reader (`capabilities.composerReader`), else its
 * verified registry glyph read empty. Reads only; types nothing. */
export function planMoveComposerReady(mode: string, screen: string | null | undefined): boolean {
  const capabilities = getCli(mode)?.capabilities;
  const glyph = capabilities?.workDetect?.promptGlyph ?? '';
  if (!composerGlyphVerified(glyph)) return false;
  return capabilities?.composerReader === 'claude-framed-composer'
    ? claudeComposerIsReady(screen ?? '')
    : composerIsEmpty(screen, glyph);
}
