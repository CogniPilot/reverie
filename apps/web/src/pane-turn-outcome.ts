/**
 * @fileoverview How the turns on a captured Claude Code pane ended. Pure: it reads a frame and returns data.
 *
 * Claude Code shows each submitted prompt at column zero after its composer glyph (`❯ text`), then what the turn did: a
 * `●` row for each tool call or answer, and `⎿` rows under them or under the prompt. A request the provider refused ends
 * at once with one `⎿` row naming the error: a usage limit, "Prompt is too long", or an API error. The last row that
 * starts with the glyph is the composer itself and is not a turn.
 *
 * Read by chat delivery (a wake whose turn failed at once is not typed again at once, chatroom-delivery.ts) and by the
 * model service (a turn that still fails with "Prompt is too long" after a model switch, employee-model-service.ts).
 *
 * Tests: `test/pane-turn-outcome.test.ts`.
 *
 * @module pane-turn-outcome
 */
import { stripAnsi } from './utils/index.js';

/** A provider error a turn ended with. */
export type ProviderErrorKind = 'usage-limit' | 'prompt-too-long' | 'api-error' | 'account-refused';

/** One submitted prompt on screen and what its turn showed. */
export interface PaneTurn {
  /** The prompt as shown, wrapped rows joined with single spaces. */
  prompt: string;
  /** Provider errors on the turn's `⎿` rows, in the order of PROVIDER_ERRORS. */
  errors: ProviderErrorKind[];
  /** True when the turn showed a tool call or an answer (a `●` row). */
  acted: boolean;
  /** The text of the turn's `⎿` rows, without the glyph, one entry per row. */
  errorRows: string[];
}

/**
 * The provider's refusals of the account behind a signed-in plan, each with the plain reason the owner reads. Most
 * specific first. Read only on a turn's `⎿` rows, where the provider's own error is drawn; an agent's answer is on
 * `●` rows and never matches here. A refused or revoked sign-in (401, "Please run /login") is not one: that is one copy
 * of the sign-in, which the sign-in reconciler replaces.
 */
export const ACCOUNT_REFUSALS: readonly { readonly pattern: RegExp; readonly reason: string }[] = [
  {
    pattern:
      /\b(?:account|organi[sz]ation|workspace)\b[^\n]{0,40}\b(?:disabled|suspended|deactivated|banned|terminated)\b/i,
    reason: 'the provider reports the account disabled or suspended',
  },
  {
    pattern:
      /\b(?:subscription|plan)\b[^\n]{0,40}\b(?:expired|lapsed|ended|cancell?ed|not active|inactive)\b|\bno active subscription\b/i,
    reason: 'the provider reports the subscription is not active',
  },
  {
    pattern: /\bcredit balance is too low\b/i,
    reason: 'the provider asks for credit, which the office never buys',
  },
  {
    pattern: /\bAPI Error:?\s*403\b|\bpermission_error\b|\b403 Forbidden\b/i,
    reason: 'the provider refuses use of the account (403)',
  },
];

/** The reason of the first refusal in `text`, or undefined. */
export function accountRefusal(text: string): string | undefined {
  return ACCOUNT_REFUSALS.find((row) => row.pattern.test(text))?.reason;
}

const PROVIDER_ERRORS: ReadonlyArray<readonly [ProviderErrorKind, { test(text: string): boolean }]> = [
  ['prompt-too-long', /\bprompt is too long\b/i],
  ['usage-limit', /\b(?:hit|reached)\s+your\s+(?:\w+\s+)?limit\b|\blimit\s+reached\b|\bout\s+of\s+extra\s+usage\b/i],
  ['api-error', /\bAPI\s+Error\b/i],
  ['account-refused', { test: (text) => accountRefusal(text) !== undefined }],
];

const RULE = /^[─━═]/u;
/** Rows that end a wrapped prompt: a turn's own rows, a status row, a rule. */
const TURN_ROW = /^\s*(?:⎿|●|✻|⏺|[─━═])/u;

function errorRowsOf(rows: readonly string[]): string[] {
  return rows.filter((row) => row.trimStart().startsWith('⎿')).map((row) => row.trimStart().slice(1).trim());
}

function errorsOf(errorRows: readonly string[]): ProviderErrorKind[] {
  const text = errorRows.join('\n');
  return PROVIDER_ERRORS.filter(([, pattern]) => pattern.test(text)).map(([kind]) => kind);
}

function turnOf(rows: readonly string[], glyph: string): PaneTurn {
  const head = [rows[0]!.slice(glyph.length).trim()];
  let at = 1;
  for (; at < rows.length && rows[at]!.trim() !== '' && !TURN_ROW.test(rows[at]!); at++) head.push(rows[at]!.trim());
  const body = rows.slice(at);
  const errorRows = errorRowsOf(body);
  return {
    prompt: head.join(' ').replace(/\s+/g, ' ').trim(),
    errors: errorsOf(errorRows),
    acted: body.some((row) => /^\s*[●⏺]/u.test(row)),
    errorRows,
  };
}

/**
 * Every submitted prompt on the frame, oldest first, without the composer. Empty for an unreadable frame, a glyph this
 * reader does not know or a frame with no composer.
 */
export function paneTurns(screen: string | null | undefined, glyph: string): PaneTurn[] {
  if (!screen || glyph !== '❯' || screen.length > 1_048_576) return [];
  const rows = stripAnsi(screen)
    .split('\n')
    .map((row) => row.trimEnd());
  const starts = rows.flatMap((row, i) => (row.startsWith(glyph) ? [i] : []));
  const composer = starts.pop();
  if (composer === undefined) return [];
  return starts.map((start, n) =>
    turnOf(
      rows.slice(start, starts[n + 1] ?? composer).filter((row) => !RULE.test(row.trim())),
      glyph
    )
  );
}

/** The newest turn on the frame, or undefined. */
export function lastPaneTurn(screen: string | null | undefined, glyph: string): PaneTurn | undefined {
  return paneTurns(screen, glyph).at(-1);
}

/** A turn that ended at once on a provider error: an error row and no tool call or answer. */
export function failedAtOnce(turn: PaneTurn | undefined): boolean {
  return !!turn && turn.errors.length > 0 && !turn.acted;
}
