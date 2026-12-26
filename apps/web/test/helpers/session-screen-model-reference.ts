/** Previous JavaScript pane reader used to compare the shipped Rust recognizer. */
import { stripAnsi } from '../../src/utils/index.js';

export const MAX_DISPLAY_MODEL_CHARS = 64;

// eslint-disable-next-line no-control-regex
const CONTROL_CHARS = /[\u0000-\u001f\u007f-\u009f\u200b-\u200f\u2028-\u202e\u2060-\u206f\ufeff]/g;

/**
 * A model name fit to publish, or undefined when nothing printable is left.
 *
 * @param raw anything; only a string can yield a name
 */
function sanitizeModelName(raw: unknown): string | undefined {
  if (typeof raw !== 'string') return undefined;
  const clean = stripAnsi(raw).replace(CONTROL_CHARS, ' ').replace(/\s+/g, ' ').trim();
  if (!clean) return undefined;
  return clean.slice(0, MAX_DISPLAY_MODEL_CHARS).trimEnd();
}

/** What a footer field can show that is never the model. */
export interface ScreenModelRejects {
  /** The CLI's declared non-model words (`capabilities.modelDetect.rejectWords`), lower-cased compare. */
  rejectWords?: readonly string[];
  /** The session's working-directory basename: a footer field equal to it is the folder, exact compare. */
  cwdBasename?: string;
}

/**
 * The model a pane's own chrome shows, read with the CLI's `modelDetect` pattern.
 *
 * Only the last `tailRows` non-blank rows are searched (joined with `\n`, so a pattern
 * can anchor on the row above), which keeps the search below the transcript: the
 * pattern itself must still anchor on chrome only that CLI draws.
 *
 * A footer whose model field is switched off shows its NEXT field where the model
 * was, so the captured field is not taken when it is one of the CLI's declared
 * non-model words (an effort level, a mode) or the session's own folder name, which a
 * footer field equal to is the folder, never the model, whatever the CLI. Anything
 * else the pattern captures is read as the model.
 *
 * @param paneText a plain `capture-pane -p` frame, or null when it could not be read
 * @param pattern compiled through `compileVersionRegex()`, capture group 1 = the model
 * @param tailRows how many non-blank rows from the bottom the pattern sees
 * @param rejects fields that are never the model (see {@link ScreenModelRejects})
 * @returns the model, or undefined when the frame shows none
 */
export function readScreenModel(
  paneText: string | null | undefined,
  pattern: RegExp,
  tailRows: number = 1,
  rejects: ScreenModelRejects = {}
): string | undefined {
  if (!paneText) return undefined;
  const rows = stripAnsi(paneText)
    .split('\n')
    .map((row) => row.trimEnd())
    .filter((row) => row !== '');
  const window = rows.slice(-Math.max(1, Math.min(tailRows, 8))).join('\n');
  // compileVersionRegex() never sets `g`, but a pattern from elsewhere might, and a
  // stale lastIndex would make the same frame match every other call.
  pattern.lastIndex = 0;
  const match = pattern.exec(window);
  if (!match) return undefined;
  const field = match[1] ?? '';
  if (rejects.cwdBasename && field === rejects.cwdBasename) return undefined;
  if (rejects.rejectWords?.some((word) => word.toLowerCase() === field.toLowerCase())) return undefined;
  return sanitizeModelName(field);
}
