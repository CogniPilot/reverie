/** Client limits and fallback text for the Office memory brief. */
export const MEMORY_BRIEF_MAX = 1800;
export const MEMORY_BRIEF_UNREADABLE =
  'Your memory: your memory brief could not be read at session start, so do not act on what you think you remember of earlier work. Say that your memory is unavailable; your journal is still on the office server, so check it again with `reverie agent journal recall "<topic>"` before relying on an earlier decision.';
/** The same, on a laptop whose reverie CLI predates the journal: it names the gap instead of a command that is not there. */
export const MEMORY_BRIEF_NO_CLI =
  "Your memory: this laptop's reverie CLI has no journal commands yet, so your memory brief could not be loaded. Do not act on what you think you remember of earlier work; say that your memory is unavailable here and ask for a harness update. Your journal is still on the office server.";
