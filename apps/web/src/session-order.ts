import { nativeOffice } from './owner-auth/native-module.js';

/**
 * @fileoverview Pure helpers for the global session tab-order (COD-131).
 *
 * Tab order (drag-and-drop reorder + Ctrl+Shift+{/}) is persisted server-side
 * so it follows the user across devices. The server is authoritative; the
 * browser's localStorage (`reverie-session-order`) is the offline fallback.
 *
 * These helpers are pure (no IO) so they can be unit-tested in isolation and
 * reused by both the PUT /api/session-order route and the StateStore accessor.
 *
 * - `normalizeSessionOrder` coerces arbitrary input into a clean string[]
 *   (non-empty strings only, deduped with first occurrence winning).
 * - `mergeSessionOrder` lets the pushing device's order win, while preserving
 *   any server-only ids the pushing device didn't know about — they fall to the
 *   END in their existing relative order, never dropped.
 */

/**
 * Coerce arbitrary input into a clean ordered list of session ids:
 * keep only non-empty strings and dedup (first occurrence wins).
 *
 * @param order - unknown input (expected to be a string[], but defensive)
 * @returns a normalized string[] (empty array for non-array / all-junk input)
 */
export function normalizeSessionOrder(order: unknown): string[] {
  return nativeOffice().officeNormalizeSessionOrder(sessionOrderStrings(order));
}

export function sessionOrderStrings(order: unknown): string[] {
  return Array.isArray(order) ? order.filter((entry): entry is string => typeof entry === 'string') : [];
}

/**
 * Merge an incoming order from a pushing device with the existing server order.
 *
 * The incoming order wins; any ids present in `existing` but NOT in `incoming`
 * are appended at the END, preserving their relative order. This is the
 * "server-only ids the pushing device didn't know about fall to the end, never
 * dropped" rule.
 *
 * Both arguments are normalized first, so callers may pass raw input safely.
 *
 * @param incoming - the order the pushing device wants
 * @param existing - the current server-side order
 * @returns the merged, normalized order
 */
export function mergeSessionOrder(incoming: string[], existing: string[]): string[] {
  return nativeOffice().officeMergeSessionOrder(sessionOrderStrings(incoming), sessionOrderStrings(existing));
}

export interface OwnerOrderProjection {
  owner: string;
  ownedIds: readonly string[];
  order: readonly string[];
}

export function recomposeGlobalSessionOrder(
  current: readonly string[],
  projections: readonly OwnerOrderProjection[],
  preferred?: readonly string[]
): string[] {
  return nativeOffice().officeRecomposeSessionOrder(
    sessionOrderStrings(current),
    projections.map(({ ownedIds, order }) => ({
      ownedIds: sessionOrderStrings(ownedIds),
      order: sessionOrderStrings(order),
    })),
    preferred == null ? undefined : sessionOrderStrings(preferred)
  );
}
