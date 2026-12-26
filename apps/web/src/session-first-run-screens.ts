/** Console adapter for the native first-run scan. */
import { nativeOffice } from './owner-auth/native-module.js';

/** Move the selection one row down / up. Literal, so `send-keys -l` carries them. */
export const SCREEN_KEY_DOWN = '\x1b[B';
export const SCREEN_KEY_UP = '\x1b[A';

/** Confirm the highlighted option, or continue past a notice. */
export const SCREEN_KEY_CONFIRM = '\r';

/** The owner's standing answer for a conversation started under a different account. */
export type CrossAccountResumePolicy = 'ask' | 'copy';

export interface ProviderScreenReadOptions {
  readonly composerMark?: string;
  readonly composerGlyph?: string;
  readonly crossAccount?: CrossAccountResumePolicy;
}

/** The supported way out of either screen under an explicit `ask`. */
export const CROSS_ACCOUNT_OWNER_ACTION =
  'The office answers this by itself unless the company settings say "ask" for this employee. To let it copy the ' +
  'conversation to the new account and continue, remove that answer or set it to "copy" (PUT /api/company/settings, ' +
  '{"crossAccountResumeByEmployee": {"<employee id>": "copy"}}), or choose in the employee\'s terminal. Exit ' +
  'and Go Back are never chosen.';

/**
 * How the office knows a named screen is really what the pane shows:
 * - `widget`: this frame shows the screen's own live widget.
 * - `launch`: this frame carries only its words (or is a screen the table does not know), on a pane this office
 *   launched that has not shown its composer since, and that shows no composer now.
 * - `words`: only its words are there. A conversation that quotes the screen reads the same, so this names a
 *   screen and proves nothing.
 */
export type StartupScreenProof = 'widget' | 'launch' | 'words';

export interface DecisionAge {
  readonly heldMs: number;
  readonly expired: boolean;
}

/** Why a session has not reached its composer. */
export interface StartupScreenStatus {
  readonly id: string;
  readonly label: string;
  /**
   * `first-run`: one the office answers. `credential`: a sign-in, which it never types into. `decision`: a choice
   * that is the owner's and has no standing answer from them (the cross-account screens under `ask`), never typed
   * into.
   */
  readonly kind: 'first-run' | 'credential' | 'decision';
  /** True while the office is still working through it; false once it has given up or never would. */
  readonly answering: boolean;
  readonly shown: StartupScreenProof;
  /** The provider's usage-limit menu only: when the limit it states resets, epoch ms, where that parses. */
  readonly resetAt?: number;
  /** Continuous positive reads of the same widget on the original provider. */
  readonly decisionAge?: DecisionAge;
}


/**
 * The shape of a screen for the log, so a row can be written for one the table does not answer: its last rows, each
 * shortened, with everything that could be a secret or a private detail replaced. These screens are provider
 * chrome, but one of them prints part of an API key and another the workspace path, so links, addresses, paths and
 * every long run of letters and digits are removed before anything is logged.
 */
export function screenShape(text: string): string {
  return nativeOffice().officeStartupScreenShape(text);
}

/**
 * One plain sentence for a session parked on a start-up screen, e.g.
 * "Stan's new session is waiting at Claude's sign-in screen. …".
 *
 * @param who the session's owner-facing name, e.g. "Stan's new session"
 */
export function describeStartupScreen(
  who: string,
  status: Pick<StartupScreenStatus, 'label' | 'kind' | 'answering'>
): string {
  if (status.kind === 'credential')
    return `${who} is waiting at ${status.label}. The office never answers a sign-in prompt: that plan has to be signed in before this session can start.`;
  if (status.kind === 'decision')
    return `${who} is waiting at ${status.label}. That choice is the owner's, so the office has not answered it. ${CROSS_ACCOUNT_OWNER_ACTION}`;
  if (status.answering)
    return `${who} has not reached its composer yet: the office is still answering ${status.label}.`;
  return `${who} is stuck at ${status.label}, which the office could not answer on its own.`;
}


export interface FirstRunScanLimits {
  readonly windowMs: number;
  readonly extensionMs: number;
  readonly maxMs: number;
  readonly retryMs: number;
  readonly maxAttempts: number;
}

/** Why a scan stopped. It never restarts by itself; only a new launch arms it again. */
export type FirstRunScanEnd = 'composer' | 'window' | 'attempts';

interface FirstRunScreen {
  readonly id: string;
  readonly label: string;
}

export type FirstRunScanStep =
  /** Nothing to type at this frame. `screen` is set when a reported screen is showing. */
  | { readonly action: 'none'; readonly screen?: FirstRunScreen }
  /** Send exactly this key, then read the screen again. `attempt` counts keys at this screen. */
  | { readonly action: 'press'; readonly key: string; readonly screen: FirstRunScreen; readonly attempt: number }
  /** The scan is over. `screen` is the one it gave up on, for `attempts`. */
  | { readonly action: 'ended'; readonly reason: FirstRunScanEnd; readonly screen?: FirstRunScreen };

export function nativeScreenOptions(options: ProviderScreenReadOptions) {
  return {
    composerMark: options.composerMark,
    composerGlyph: options.composerGlyph,
    askCrossAccount: options.crossAccount === 'ask',
  };
}

export function observeStartupScreen(text: string, options: ProviderScreenReadOptions): StartupScreenStatus | null {
  return nativeOffice().officeNamedStartupScreen(text, nativeScreenOptions(options)) ?? null;
}
