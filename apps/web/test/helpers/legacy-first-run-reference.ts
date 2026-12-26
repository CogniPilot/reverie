// Reference matcher for the pane parity corpus and historical frame fixtures.
import { limitPromptSurface } from '../../src/employee-model-policy.js';
import { nativeOffice } from '../../src/owner-auth/native-module.js';
import { stripAnsi } from '../../src/utils/index.js';
import {
  SCREEN_KEY_CONFIRM, SCREEN_KEY_DOWN, SCREEN_KEY_UP,
  type FirstRunScanEnd, type ProviderScreenReadOptions,
  type StartupScreenStatus,
} from '../../src/session-first-run-screens.js';

export * from '../../src/session-first-run-screens.js';
export { FirstRunScan } from './native-first-run-scan.js';

const SELECTION_MARK = '❯';

/**
 * Charset-select sequences (`ESC ( B`), which tmux emits around styled runs and
 * `stripAnsi` does not cover. Left in, they would land inside a phrase as a
 * literal `(B` and break the match.
 */
// eslint-disable-next-line no-control-regex
const CHARSET_SELECT = /\x1b[()][AB0]/g;

/**
 * What may stand between `❯` and an option's text: the `1.` of a numbered
 * layout and the check mark Claude puts on the current setting.
 */
const OPTION_PREFIX = /^(?:\d+\.|[✔✓])+/;

/** What may follow a `continue` prompt at the end of the screen: its own ellipsis. */
const CONTINUE_TAIL = /^[.…]{0,3}$/;

/**
 * Normalize a screen or PTY chunk for phrase matching: escapes dropped, every
 * whitespace run removed, lowercased.
 */
export function compactScreenText(text: string): string {
  return stripAnsi(text).replace(CHARSET_SELECT, '').replace(/\s+/g, '').toLowerCase();
}

/** How a recognised screen is dealt with. Every phrase is compacted and lowercased. */
export type ProviderScreenAnswer =
  | {
      /** A menu: Enter once `❯` is on an `accept` option, an arrow while it is on a `decline` one. */
      readonly kind: 'choose';
      /** The glyph that marks the selected option, when it is not `SELECTION_MARK`. */
      readonly mark?: string;
      readonly accept: readonly string[];
      readonly decline: readonly string[];
    }
  | {
      /** A notice: Enter, only while `anchor` is the last thing on the screen. */
      readonly kind: 'continue';
      readonly anchor: string;
    }
  | {
      /** A credential prompt, or a choice that is the owner's: named, never answered by this table. */
      readonly kind: 'report';
      readonly reason: 'credential' | 'decision';
      /** What shows that the screen itself is up, since no key is ever read from it. */
      readonly live: ProviderScreenLiveness;
    };

/**
 * The live-widget proof of a screen the office never answers, in the two forms the answered rows use:
 * the LAST `❯` on the screen sits on one of the screen's own options, or its prompt is the last thing on it.
 */
export type ProviderScreenLiveness =
  | { readonly kind: 'selection'; readonly options: readonly string[] }
  | { readonly kind: 'prompt'; readonly anchor: string };

export interface ProviderScreenPattern {
  /** Stable key for the attempt budget and logs. */
  readonly id: string;
  /** What to call the screen when talking to the owner, e.g. "Claude's sign-in screen". */
  readonly label: string;
  /** Two groups of phrases; the screen must carry at least one phrase from EACH. */
  readonly markers: readonly [readonly string[], readonly string[]];
  readonly answer: ProviderScreenAnswer;
}

/** The workspace-trust dialog. Exported because `session-trust-dialog.ts` is a view onto it. */
export const WORKSPACE_TRUST_SCREEN: ProviderScreenPattern = {
  id: 'claude-workspace-trust',
  label: "Claude's workspace trust question",
  markers: [
    [
      'trustthisfolder', // 2.x: "1. Yes, I trust this folder"
      'trustthefiles', // older: "Do you trust the files in this folder?"
      'oneyoutrust', // 2.x question: "a project you created or one you trust?"
    ],
    // The dialog's own affordances. Prose that quotes the question will not have these.
    ['entertoconfirm', 'esctocancel', '2.no,exit'],
  ],
  // "No, exit" is the highlighted DEFAULT since 2.1.252.
  answer: { kind: 'choose', accept: ['yes,itrustthisfolder'], decline: ['no,exit'] },
};

/**
 * Every screen the office knows. Order does not decide a match: when more than
 * one row fits (an append-only buffer still holding an earlier screen), the row
 * whose markers sit latest in the text wins.
 */
export const PROVIDER_SCREENS: readonly ProviderScreenPattern[] = [
  {
    id: 'claude-theme',
    label: "Claude's theme chooser",
    markers: [['choosethetextstylethatlooksbestwithyourterminal'], ['darkmode', 'lightmode']],
    // Any highlighted theme will do. The preselected one was the dark default; since 2.1.326 it is a new first
    // option, "Auto (match terminal)". Without it in this list the office named the screen and never answered it,
    // and a rebuilt laptop sat at the chooser (measured 2026-11-24).
    answer: { kind: 'choose', accept: ['auto(matchterminal)', 'darkmode', 'lightmode'], decline: [] },
  },
  {
    id: 'claude-security-notes',
    label: "Claude's security notes",
    markers: [['securitynotes:'], ['pressentertocontinue']],
    answer: { kind: 'continue', anchor: 'pressentertocontinue' },
  },
  WORKSPACE_TRUST_SCREEN,
  {
    // Codex 0.172. The office already launches Codex with the folder trusted; this is the same answer on its screen.
    id: 'codex-workspace-trust',
    label: "Codex's folder trust question",
    markers: [['trustthisfolder?'], ['backtoagentcommandcenter']],
    answer: { kind: 'choose', mark: '›', accept: ['trustandcontinue'], decline: ['backtoagentcommandcenter'] },
  },
  {
    id: 'claude-bypass-permissions',
    label: "Claude's Bypass Permissions warning",
    markers: [['bypasspermissionsmode'], ['yes,iaccept']],
    answer: { kind: 'choose', accept: ['yes,iaccept'], decline: ['no,exit'] },
  },
  {
    // A decision with a standing answer. "Yes" would bill the key found in the environment for every request, so
    // the office only ever confirms "No (recommended)", the option Claude highlights by default, and steers back
    // onto it from "Yes". An employee whose plan is then not signed in reaches the sign-in screen below.
    id: 'claude-api-key',
    label: "Claude's API key question",
    markers: [['doyouwanttousethisapikey'], ['no(recommended)', 'customapikey']],
    answer: { kind: 'choose', accept: ['no(recommended)'], decline: ['yes'] },
  },
  // ── Reported, never answered ────────────────────────────────────────────────
  {
    id: 'claude-sign-in',
    label: "Claude's sign-in screen",
    markers: [['selectloginmethod'], ['claudeaccountwithsubscription', 'anthropicconsoleaccount']],
    answer: {
      kind: 'report',
      reason: 'credential',
      live: { kind: 'selection', options: ['claudeaccountwithsubscription', 'anthropicconsoleaccount'] },
    },
  },
  {
    id: 'claude-sign-in-code',
    label: "Claude's sign-in screen",
    markers: [['pastecodehere'], ['signin', 'login', 'browser']],
    // An empty prompt. Once somebody has typed at it, a person is signing in and the screen is theirs.
    answer: { kind: 'report', reason: 'credential', live: { kind: 'prompt', anchor: 'pastecodehereifprompted>' } },
  },
  {
    // Resuming a conversation after a plan move to another Claude account. The highlighted default is "Exit Claude
    // Code", so a plain Enter would end the agent. Answered "copy" unless the owner said `ask` (`crossAccount`);
    // the row itself only reports, so nothing is typed without that answer.
    id: 'claude-cross-account-resume',
    label: "Claude's question about a conversation from another account",
    markers: [
      ['thissessionbelongstoanotheraccount', 'startedasanotheraccount'],
      ['copyto', 'changelogin', 'exitclaudecode'],
    ],
    answer: {
      kind: 'report',
      reason: 'decision',
      live: { kind: 'selection', options: ['exitclaudecode', 'changelogin', 'copyto'] },
    },
  },
  {
    // Its confirmation, which opens on "Go Back".
    id: 'claude-cross-account-copy',
    label: "Claude's question about copying a conversation to another account",
    markers: [['copythissessionto'], ['goback']],
    answer: { kind: 'report', reason: 'decision', live: { kind: 'selection', options: ['continue', 'goback'] } },
  },
  {
    id: 'codex-sign-in',
    label: "Codex's sign-in screen",
    markers: [['welcometocodex'], ['signinwithchatgpt']],
    answer: { kind: 'report', reason: 'credential', live: { kind: 'prompt', anchor: 'pressentertocontinue' } },
  },
];

/** A recognised screen and the single keystroke that moves it forward, if the office answers it. */
export interface ProviderScreenReading {
  readonly screen: ProviderScreenPattern;
  /** Null for a `report` screen: nothing is ever typed at it. */
  readonly key: string | null;
  /**
   * The frame shows the screen's own widget: `❯` on one of its options, or its prompt last on the screen. False
   * when only its words are there, which a conversation that quotes the screen shows as well.
   */
  readonly live: boolean;
}

/** The two screens Claude shows for a conversation started under another account, in order. */
export const CROSS_ACCOUNT_SCREEN_IDS = ['claude-cross-account-resume', 'claude-cross-account-copy'] as const;
/**
 * The owner's "copy" answer to each of them. The first menu opens on "Exit Claude Code", so the office moves the
 * selection down twice, past "Change login", to "Copy to <account> and continue" and confirms only there. The
 * second opens on "Go Back"; the office moves up once to "Continue" and confirms only there. One key per frame, and
 * Enter only once this frame shows the selection on the accepted option (`chooseNextKey`). Exit and Go Back are
 * never confirmed.
 */
export const CROSS_ACCOUNT_COPY: Readonly<Record<(typeof CROSS_ACCOUNT_SCREEN_IDS)[number], ProviderScreenAnswer>> = {
  'claude-cross-account-resume': { kind: 'choose', accept: ['copyto'], decline: ['exitclaudecode', 'changelogin'] },
  'claude-cross-account-copy': { kind: 'choose', accept: ['continue'], decline: ['goback'] },
};
function lastIndexOfAny(compact: string, phrases: readonly string[]): number {
  let last = -1;
  for (const phrase of phrases) last = Math.max(last, compact.lastIndexOf(phrase));
  return last;
}

/** Where a row's markers put it in the text, or -1 when either group is missing. */
function markerPosition(compact: string, pattern: ProviderScreenPattern): number {
  const first = lastIndexOfAny(compact, pattern.markers[0]);
  const second = lastIndexOfAny(compact, pattern.markers[1]);
  return first < 0 || second < 0 ? -1 : Math.min(first, second);
}

/**
 * True when the text carries both of a row's markers. This is the cheap half of
 * a match: it says the words are present, not that the widget is live.
 */
export function hasScreenMarkers(text: string, pattern: ProviderScreenPattern): boolean {
  return markerPosition(compactScreenText(text), pattern) >= 0;
}

/**
 * The keystroke that moves a menu one step closer to an accepted option, or null
 * when this text does not show clearly enough to touch.
 *
 * The LAST `❯` decides. A pane capture holds one frame and so one marker, while
 * the direct-PTY fallback reads an append-only buffer where every repaint since
 * launch is still present: there the freshest frame is the one at the end. And a
 * `❯` that is not on one of this menu's options (a composer under a transcript
 * that quotes the menu) means the menu is not what is on screen.
 *
 * Which way the accepted option lies is read from THIS frame. The trust dialog
 * has put it both above and below "No, exit"; the order flipping again costs a
 * repaint, not a killed session.
 */
export function chooseNextKey(text: string, answer: ProviderScreenAnswer & { kind: 'choose' }): string | null {
  return chooseNextKeyCompact(compactScreenText(text), answer);
}

function chooseNextKeyCompact(compact: string, answer: ProviderScreenAnswer & { kind: 'choose' }): string | null {
  const mark = answer.mark ?? SELECTION_MARK;
  const at = compact.lastIndexOf(mark);
  if (at < 0) return null; // marker missing: wait for the next repaint
  const selected = compact.slice(at + mark.length).replace(OPTION_PREFIX, '');
  if (answer.accept.some((option) => selected.startsWith(option))) return SCREEN_KEY_CONFIRM;
  if (!answer.decline.some((option) => selected.startsWith(option))) return null; // not on an option we can name
  if (answer.accept.some((option) => compact.includes(option, at))) return SCREEN_KEY_DOWN;
  if (answer.accept.some((option) => compact.lastIndexOf(option, at) >= 0)) return SCREEN_KEY_UP;
  return null; // nothing to steer onto
}

function continueKeyCompact(compact: string, anchor: string): string | null {
  const at = compact.lastIndexOf(anchor);
  return at >= 0 && CONTINUE_TAIL.test(compact.slice(at + anchor.length)) ? SCREEN_KEY_CONFIRM : null;
}

/** Whether the LAST `❯` on the screen sits on one of these options. */
function selectionOn(compact: string, options: readonly string[], mark = SELECTION_MARK): boolean {
  const at = compact.lastIndexOf(mark);
  if (at < 0) return false;
  const selected = compact.slice(at + mark.length).replace(OPTION_PREFIX, '');
  return options.some((option) => selected.startsWith(option));
}

/** Whether the frame shows this row's own widget, by the row's own options or prompt. Never a reason to type. */
function screenLive(compact: string, screen: ProviderScreenPattern): boolean {
  const answer = screen.answer;
  if (answer.kind === 'choose') return selectionOn(compact, [...answer.accept, ...answer.decline], answer.mark);
  if (answer.kind === 'continue') return continueKeyCompact(compact, answer.anchor) !== null;
  return answer.live.kind === 'selection'
    ? selectionOn(compact, answer.live.options)
    : continueKeyCompact(compact, answer.live.anchor) !== null;
}

function composerVisible(compact: string, composerMark: string | undefined): boolean {
  const mark = composerMark ? compactScreenText(composerMark) : '';
  // A mark that is just a glyph (one CLI's is `❯` itself) cannot tell a composer from a menu.
  return mark.length >= 3 && compact.includes(mark);
}

/**
 * Whether this text shows the CLI's composer. The scan ends for good at the
 * first sighting: from then on the pane is a conversation.
 */
export function showsComposer(text: string, composerMark: string | undefined): boolean {
  return composerVisible(compactScreenText(text), composerMark);
}

/** The row as the owner's standing answer makes it: a cross-account screen is a menu unless the answer is `ask`. */
function withStandingAnswer(screen: ProviderScreenPattern, crossAccount: CrossAccountResumePolicy | undefined) {
  const copy = crossAccount === 'ask' ? undefined : CROSS_ACCOUNT_COPY[screen.id as keyof typeof CROSS_ACCOUNT_COPY];
  return copy ? { ...screen, answer: copy } : screen;
}

/**
 * The known screen this text shows, and the one key that answers it.
 *
 * Feed the RENDERED SCREEN where possible. Returns null when no row fits, when a
 * row's words are present but its widget is not live (see the file comment), or
 * when the composer is on screen.
 *
 * Returning null is the safe answer, not a failure: an unreadable frame means
 * wait for the next repaint, and a layout this cannot read means leave the
 * screen to the human.
 */
export function readProviderScreen(
  text: string,
  options: ProviderScreenReadOptions = {}
): ProviderScreenReading | null {
  const compact = compactScreenText(text);
  if (composerVisible(compact, options.composerMark)) return null;
  let best: ProviderScreenReading | null = null;
  let bestAt = -1;
  for (const table of PROVIDER_SCREENS) {
    const screen = withStandingAnswer(table, options.crossAccount);
    const at = markerPosition(compact, screen);
    if (at < 0 || at <= bestAt) continue;
    const answer = screen.answer;
    let key: string | null = null;
    if (answer.kind === 'choose') key = chooseNextKeyCompact(compact, answer);
    else if (answer.kind === 'continue') key = continueKeyCompact(compact, answer.anchor);
    // An answerable row with no key is words about the screen, or a frame still painting.
    if (answer.kind !== 'report' && key === null) continue;
    best = { screen, key, live: screenLive(compact, screen) };
    bestAt = at;
  }
  return best;
}

// ─── Reporting ────────────────────────────────────────────────────────────────

/**
 * The known screen a session that is short of its composer is showing, for
 * saying where it is stuck. NEVER a reason to type: `key` is only set when
 * {@link readProviderScreen} itself would answer the frame.
 *
 * Looser than the matcher on purpose. A screen whose words are there but whose
 * widget this cannot read (Claude redrew the menu, the highlight sits on an
 * option the table does not name) is exactly the one the office fails to answer,
 * and "stuck at Claude's theme chooser" is what the owner needs to hear then.
 * The cost of naming on words alone is a wrong label, never a keystroke.
 */
export function nameProviderScreen(
  text: string,
  options: ProviderScreenReadOptions = {}
): ProviderScreenReading | null {
  const live = readProviderScreen(text, options);
  if (live) return live;
  const compact = compactScreenText(text);
  if (composerVisible(compact, options.composerMark)) return null;
  let best: ProviderScreenReading | null = null;
  let bestAt = -1;
  for (const screen of PROVIDER_SCREENS) {
    const at = markerPosition(compact, screen);
    if (at > bestAt) {
      // A menu whose highlight sits on a declined option with nothing to steer onto is still that menu.
      best = { screen, key: null, live: screenLive(compact, screen) };
      bestAt = at;
    }
  }
  return best;
}

export function startupScreenStatus(
  reading: ProviderScreenReading,
  answering: boolean,
  /** The pane was launched by this office and has not shown its composer since, nor does it now. */
  shortOfComposer = false
): StartupScreenStatus {
  const answer = reading.screen.answer;
  return {
    id: reading.screen.id,
    label: reading.screen.label,
    kind: answer.kind === 'report' ? answer.reason : 'first-run',
    answering: answer.kind !== 'report' && answering,
    shown: reading.live ? 'widget' : shortOfComposer ? 'launch' : 'words',
  };
}

/** A row that begins with a rule: the line Claude draws above and below its composer. */
const RULE_ROW = /^[─━═]{8}/;

/**
 * Whether the frame shows a composer by its shape. A second, independent sign of a conversation beside the composer
 * mark, which a footer can drop (`· 1 shell · ↓ to manage` carries no `shift+tab`). Only ever a reason NOT to act.
 *
 * A CLI whose composer glyph is its own (Codex's `›`) shows a composer wherever a row starts with it. Claude's
 * glyph is the selection mark of its menus as well, so there the last row that starts with it must have a rule row
 * under it: a menu's highlighted option has its other options under it instead.
 */
export function showsComposerRow(text: string, glyph: string = SELECTION_MARK): boolean {
  const rows = stripAnsi(text)
    .replace(CHARSET_SELECT, '')
    .split('\n')
    .map((row) => row.trim());
  if (glyph !== SELECTION_MARK) return glyph !== '' && rows.some((row) => row.startsWith(glyph));
  let last = -1;
  rows.forEach((row, index) => {
    if (row.startsWith(SELECTION_MARK)) last = index;
  });
  return last >= 0 && rows.slice(last + 1).some((row) => RULE_ROW.test(row));
}

/** The status of a pane that is short of its composer on a screen no row of the table names. */
export const UNKNOWN_STARTUP_SCREEN: StartupScreenStatus = Object.freeze({
  id: 'unknown-startup-screen',
  label: 'a start-up screen the office does not know',
  kind: 'first-run',
  answering: false,
  shown: 'launch',
});

/**
 * The status of a pane that is short of its composer on the provider's usage-limit menu ("What do you want to do?
 * … Stop and wait for limit to reset"). It takes the place of the composer, so a launch that resumes a conversation
 * on a plan at its limit stops there. No row of the table answers it: one of its options buys usage credits. It is
 * named so that the supervisor and the agents it asks know what holds the employee: a fresh laptop shows the same
 * menu until the limit resets, and a plan with room is what helps.
 */
export const USAGE_LIMIT_MENU_SCREEN: StartupScreenStatus = Object.freeze({
  id: 'usage-limit-menu',
  label: "the provider's usage-limit menu",
  kind: 'first-run',
  answering: false,
  shown: 'launch',
});

/** A screen no row names, read as the usage-limit menu where it is that menu, with the reset it states. */
function unnamedStartupScreen(text: string, now: number): StartupScreenStatus {
  if (limitPromptSurface(text) !== 'menu') return UNKNOWN_STARTUP_SCREEN;
  const resetAt = nativeOffice().officeUsageLimitPause(stripAnsi(text), now)?.resetAt;
  return resetAt !== undefined && resetAt > now ? { ...USAGE_LIMIT_MENU_SCREEN, resetAt } : USAGE_LIMIT_MENU_SCREEN;
}

/** What a session's own scan says about its launch, for {@link readStartupScreen}. */
export interface StartupScanView {
  readonly active: boolean;
  readonly endReason: FirstRunScanEnd | null;
  /** The pane was launched by this office and has not been seen at its composer since. */
  readonly shortOfComposer: boolean;
  answering(screenId: string, now: number): boolean;
}

/**
 * The start-up screen a pane is parked on, with how the office knows.
 *
 * A screen the table names is returned on its words, as {@link nameProviderScreen} names it, with the proof beside
 * it. A screen the table does NOT name is returned only on positive evidence that the pane never left its start-up:
 * this office launched it, its scan closed (the start-up window ran out, or a screen would not answer) without one
 * sight of the composer, the CLI declares both a composer mark the scan could have seen and its composer glyph, and
 * the frame shows text and neither. Anything less reads null, which is what a conversation reads.
 */
export function readStartupScreen(
  text: string,
  scan: StartupScanView,
  now: number,
  options: ProviderScreenReadOptions = {}
): StartupScreenStatus | null {
  const reading = nameProviderScreen(text, options);
  const shortOfComposer = scan.shortOfComposer && !showsComposerRow(text, options.composerGlyph);
  if (reading) return startupScreenStatus(reading, scan.answering(reading.screen.id, now), shortOfComposer);
  // Still open: the pane may only be slow. Never ended: the session is going away.
  if (!shortOfComposer || scan.active || scan.endReason === null) return null;
  const compact = compactScreenText(text);
  const mark = options.composerMark ? compactScreenText(options.composerMark) : '';
  // Without a usable mark the scan could never have seen a composer, so its silence about one says nothing. And a
  // CLI that does not say where its composer is cannot be shown to be without one.
  if (mark.length < 3 || !options.composerGlyph || compact === '' || compact.includes(mark)) return null;
  return unnamedStartupScreen(text, now);
}

/**
 * How long after the pane starts a first-run screen is still plausible. They
 * render before the main UI, so this only has to cover a slow first launch;
 * leaving it open forever would let a transcript that quotes one trigger a key.
 */
export const FIRST_RUN_WINDOW_MS = 90_000;

/**
 * How much longer the scan stays open after it starts answering a screen it has
 * not answered before in this launch. A fresh config directory shows several in
 * a row, and each may take its time to paint.
 */
export const FIRST_RUN_EXTENSION_MS = 60_000;

/** However many screens extend it, the scan never outlives this, measured from the launch. */
export const FIRST_RUN_MAX_MS = 5 * 60_000;

/** Minimum gap between two keystrokes, and between two screen reads. */
export const FIRST_RUN_RETRY_MS = 1500;

/**
 * Keystrokes at ONE screen before giving up and leaving it to the user. A key
 * can land while Ink is still mounting the widget and be dropped; retrying costs
 * nothing, but retrying forever would hammer Enter into whatever came next.
 *
 * Six rather than three because a menu needs an arrow and then Enter, each
 * confirmed against a re-read of the screen, so three left one dropped key of
 * slack. Each screen has its own six: a budget shared by the whole sequence
 * would be spent by the first two screens and strand the session on the third.
 */
export const FIRST_RUN_MAX_ATTEMPTS = 6;

/**
 * How much of the append-only terminal buffer to read on a direct-PTY session,
 * which has no pane to capture. Small on purpose: a screen scrolls out of a
 * short tail as soon as the CLI repaints its main UI, which is what keeps a
 * fallback retry from firing at an already-answered screen.
 */
export const FIRST_RUN_SCAN_BYTES = 4000;
