/**
 * @fileoverview Loads, merges and re-validates the CLI registry.
 *
 * `~/.reverie/clis.json` holds OVERRIDES and CUSTOM entries only — never a full copy of the
 * stock catalog — so a shipped fix to a stock definition actually reaches an existing
 * install, and the file stays small enough to hand-edit.
 *
 * Resolution: start from `STOCK_CLIS` → deep-merge each override by id (objects merge
 * key-wise, arrays replace wholesale) → validate every resulting entry. A stock entry that
 * fails validation after merge falls back to its pristine stock definition (a fat-fingered
 * override cannot brick a shipped CLI); a custom entry that fails is dropped with a warning
 * rather than failing the whole load. Stock entries are always emitted, so `shell` and
 * `claude` can be disabled but can never go missing — large parts of the app assume at
 * minimum that a shell fallback exists.
 *
 * The Rust store checks file ownership and permissions before reading. On first use it
 * can quarantine malformed overrides, preserving the original bytes. Imports only define
 * the registry. Load warnings are logged once per reload.
 *
 * @module config/cli-registry/registry
 */

import { dirname, join } from 'node:path';
import { dataPath } from '../instance.js';
import type { CliEntry, CliId, CliRegistryFile } from './types.js';
import { CliEntrySchema } from './schema.js';
import { STOCK_CLIS } from './stock.js';
import { nativeOffice } from '../../owner-auth/native-module.js';

/** Construct a validated CliId. Throws if `raw` is not a well-formed id — call at API boundaries. */
export function asCliId(raw: string): CliId {
  if (!/^[a-z][a-z0-9-]{0,23}$/.test(raw)) {
    throw new Error(`invalid CLI id: ${JSON.stringify(raw)}`);
  }
  return raw as CliId;
}

function filePath(): string {
  return dataPath('clis.json');
}

/**
 * The resolved path of `~/.reverie/clis.json`, exported for the write API
 * (`cli-registry-writer.ts`, docs/cli-enable-disable-plan.md Phases 3/5) so both the read and
 * write sides resolve the SAME path through the SAME instance-scoped helper — never a second
 * `dataPath('clis.json')` call that could drift from this one under a future `dataPath()` change.
 */
export function registryFilePath(): string {
  return filePath();
}

export interface LoadResult {
  entries: CliEntry[];
  warnings: string[];
}

function readRegistryFile(path: string, warnings: string[]): CliRegistryFile | null {
  try {
    const root = dirname(path);
    const snapshot = nativeOffice().officeReadCliRegistry(root, true);
    if (snapshot.kind === 'ready') return JSON.parse(snapshot.raw.toString('utf8')) as CliRegistryFile;
    if (snapshot.kind === 'malformed') {
      const quarantined = snapshot.quarantined;
      warnings.push(quarantined
        ? `${path} was not valid JSON. Reverie moved it to ${join(root, quarantined)}.`
        : `${path} was not valid JSON. Reverie is using the shipped CLI definitions.`);
    }
  } catch (err) {
    const reason = (err as Error).message;
    warnings.push(reason === 'PRIVATE_STORE_FILE'
      ? `Reverie is using the shipped CLI definitions because ${path} must be an owner-controlled regular file with mode 0600.`
      : `Failed to read ${path}: ${reason}. Falling back to stock CLIs.`);
  }
  return null;
}

/**
 * Merge the stock catalog with a (possibly absent) registry file. PURE — no IO, which is
 * what lets the load tests drive every merge case directly.
 */
export function resolveRegistry(stock: CliEntry[], file: CliRegistryFile | null, warnings: string[]): LoadResult {
  const stockById = new Map(stock.map((e) => [e.id as string, e]));
  const overrides = file?.clis ?? {};
  const entries: CliEntry[] = [];

  for (const stockEntry of stock) {
    const id = stockEntry.id as string;
    const override = overrides[id];
    let merged: unknown = stockEntry;
    if (override) {
      try {
        merged = JSON.parse(nativeOffice().officeMergeCliDefinition(JSON.stringify(stockEntry), JSON.stringify(override)));
      } catch {
        warnings.push(`Override for stock CLI "${id}" failed validation; using the shipped definition.`);
        entries.push(stockEntry);
        continue;
      }
    }
    // `stock: true` is forced here rather than read from the merged object, so an override
    // can never flip a custom entry's provenance or vice versa.
    const parsed = CliEntrySchema.safeParse({ ...(merged as object), id, stock: true });
    const refused = parsed.success && override ? nativeOffice().officeCliScreenPatternError(JSON.stringify(parsed.data)) : undefined;
    if (parsed.success && !refused) {
      entries.push(parsed.data as CliEntry);
    } else {
      warnings.push(
        `Override for stock CLI "${id}" failed validation; using the shipped definition. ${parsed.success ? refused : parsed.error.message}`
      );
      entries.push(stockEntry);
    }
  }

  for (const [id, raw] of Object.entries(overrides)) {
    if (stockById.has(id)) continue; // already merged above
    // Same forcing in the other direction: a custom entry claiming `stock: true` cannot
    // shadow or impersonate a shipped one.
    const parsed = CliEntrySchema.safeParse({ ...(raw as object), id, stock: false });
    const refused = parsed.success ? nativeOffice().officeCliScreenPatternError(JSON.stringify(parsed.data)) : undefined;
    if (parsed.success && !refused) {
      entries.push(parsed.data as CliEntry);
    } else {
      warnings.push(`Custom CLI "${id}" failed validation and was dropped. ${parsed.success ? refused : parsed.error.message}`);
    }
  }

  entries.sort((a, b) => a.order - b.order);
  return { entries, warnings };
}

let cache: LoadResult | null = null;

/**
 * Load the effective registry (stock + user overrides). Memoized for the process lifetime;
 * `reloadCliRegistry()` invalidates.
 */
export function loadCliRegistry(): LoadResult {
  if (cache) return cache;
  const warnings: string[] = [];
  const existing = readRegistryFile(filePath(), warnings);
  cache = resolveRegistry(STOCK_CLIS, existing, warnings);
  // Once per process (the result is memoized): silence here is what made a 0644 file look
  // like "the override feature does nothing".
  for (const warning of warnings) console.warn(`[cli-registry] ${warning}`);
  return cache;
}

/** Drop the memoized registry so the next `loadCliRegistry()` re-reads the file. */
export function reloadCliRegistry(): void {
  cache = null;
}

export function listClis(): CliEntry[] {
  return loadCliRegistry().entries;
}

export function enabledClis(): CliEntry[] {
  return listClis().filter((e) => e.enabled);
}

export function getCli(id: string): CliEntry | undefined {
  return listClis().find((e) => (e.id as string) === id);
}

export function cliIds(): string[] {
  return listClis().map((e) => e.id as string);
}

/** Every enabled entry's id, in registry order. */
export function enabledCliIds(): string[] {
  return enabledClis().map((e) => e.id as string);
}

/**
 * Resolve the install command for the current platform, falling back to the linux one (the
 * common case for a `curl | bash` or `npm install -g` line) and then to whatever is
 * declared. Display text only — never executed. See CliDiscovery.install.command.
 */
export function resolveInstallCommandForPlatform(entry: CliEntry): string | undefined {
  const { command } = entry.discovery.install;
  const platform = process.platform as 'linux' | 'darwin' | 'win32';
  return command[platform] ?? command.linux ?? Object.values(command)[0];
}
