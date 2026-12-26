/**
 * @fileoverview Named value patterns for the CLI registry's argv engine.
 *
 * Config entries select a pattern BY NAME; the regexes themselves live here, in code.
 * That is deliberate and is the reason a user-editable `clis.json` cannot widen its own
 * validation: there is no field anywhere in the schema that accepts a raw regex for a
 * shell token, so no entry can supply `.*` (nor a catastrophically backtracking one).
 *
 * The sole user-supplied regex in the whole registry is `discovery.version.regex`, which
 * is applied to `--version` OUTPUT rather than to a shell token, and goes through
 * `compileVersionRegex()` below.
 *
 * Every pattern here is transcribed from the builder it replaces in tmux-manager.ts, so
 * the argv engine accepts and rejects exactly the values the hand-written builders did.
 *
 * @module config/cli-registry/patterns
 */

import { nativeOffice } from '../../owner-auth/native-module.js';

/** Names a value pattern. Config may only reference these. */
export type TokenPattern =
  | 'model'
  | 'model-claude'
  | 'model-pi'
  | 'id'
  | 'id-dotted'
  | 'uuid'
  | 'slug'
  | 'path-segment'
  | 'tool-list'
  | 'config-kv';

/** Does the value satisfy the registry's named argument pattern? */
export function matchesPattern(pattern: TokenPattern, value: string): boolean {
  return nativeOffice().officeCliTokenMatches(pattern, value);
}

/** Every pattern name, for schema validation and error messages. */
export const TOKEN_PATTERNS: TokenPattern[] = [
  'model', 'model-claude', 'model-pi', 'id', 'id-dotted', 'uuid', 'slug', 'path-segment', 'tool-list', 'config-kv',
];

/**
 * Characters a token may contain and still be emitted UNQUOTED into the `bash -c "..."`
 * command string. Intentionally narrower than "what bash tolerates": anything outside it
 * gets single-quoted, so the classification can only ever err toward more quoting.
 */
export const SAFE_BARE_TOKEN = /^[A-Za-z0-9._:@=+/,-]+$/;

/**
 * Longest `--version` output we will run a user-supplied regex over. A version banner is a
 * line or two; anything larger is a misconfiguration, and capping the input is what keeps a
 * sloppy (not necessarily malicious) regex from becoming a stall.
 */
export const MAX_VERSION_OUTPUT = 200;

/** Longest permitted `discovery.version.regex` source. */
const MAX_VERSION_REGEX_SOURCE = 200;

/**
 * Nested quantifiers — `(a+)+`, `(a*)*`, `(a+)*` and friends — the classic catastrophic
 * backtracking shape. Rejected outright rather than analysed: this field exists to pull a
 * semver out of a banner, and nothing legitimate for that job needs a nested quantifier.
 */
const NESTED_QUANTIFIER = /\([^)]*[+*][^)]*\)\s*[+*{]/;

/**
 * Compile a user-supplied version regex, or return null if it is not one we are willing to
 * run. Returning null (rather than throwing) lets the caller degrade to "version unknown",
 * which every consumer already handles.
 */
export function compileVersionRegex(source: string): RegExp | null {
  if (source.length > MAX_VERSION_REGEX_SOURCE) return null;
  if (NESTED_QUANTIFIER.test(source)) return null;
  try {
    // No `g`: a global regex carries lastIndex state across calls, which is a documented
    // footgun in this codebase (see utils/regex-patterns.ts).
    return new RegExp(source);
  } catch {
    return null;
  }
}

/**
 * How many capture groups a regex source declares (named ones included), or -1 when it
 * does not compile. Matching the empty string against `source|` always succeeds through
 * the empty alternative, and the match array then has one slot per group.
 */
export function countCaptureGroups(source: string): number {
  try {
    return (new RegExp(`${source}|`).exec('') as RegExpExecArray).length - 1;
  } catch {
    return -1;
  }
}
