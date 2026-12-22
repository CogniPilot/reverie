/**
 * @fileoverview Tells the Rust Office which custom CLI ids this console's registry accepts.
 *
 * The Office checks the CLI mode of an expert template, and the registry with its entry schema is
 * still here. A shipped id is known to both. For every other id the verdict of this schema is
 * published to `cli-modes.json` beside `clis.json`, bound to the SHA-256 of the exact bytes
 * judged, so the Office uses it only while `clis.json` is still that file and never guesses.
 * Published at console start and after each registry change. This bridge goes when the registry
 * moves to Rust.
 *
 * @module config/cli-registry/published-modes
 */
import { createHash } from 'node:crypto';
import { readFileSync } from 'node:fs';
import { dirname } from 'node:path';
import { nativeOffice } from '../../owner-auth/native-module.js';
import { isUnsafePermissions, registryFilePath, resolveRegistry } from './registry.js';
import { STOCK_CLIS } from './stock.js';
import type { CliRegistryFile } from './types.js';

/** The registry file as `loadCliRegistry` takes it: ignored when unsafe, unparsable or without a `clis` object. */
function judged(path: string, raw: Buffer | undefined): CliRegistryFile | null {
  if (raw === undefined || isUnsafePermissions(path)) return null;
  try {
    const parsed = JSON.parse(raw.toString('utf-8')) as CliRegistryFile;
    return typeof parsed !== 'object' || parsed === null || typeof parsed.clis !== 'object' ? null : parsed;
  } catch {
    return null;
  }
}

/** Publish the custom ids the entry schema accepts in the `clis.json` now on disk. Never throws. */
export function publishCliModes(): void {
  try {
    const path = registryFilePath();
    let raw: Buffer | undefined;
    try {
      raw = readFileSync(path);
    } catch (error) {
      if ((error as NodeJS.ErrnoException).code !== 'ENOENT') throw error;
    }
    const custom = resolveRegistry(STOCK_CLIS, judged(path, raw), [])
      .entries.filter((entry) => !entry.stock)
      .map((entry) => entry.id as string);
    const digest = raw === undefined ? undefined : createHash('sha256').update(raw).digest('hex');
    nativeOffice().officePublishCliModes(dirname(path), digest, custom);
  } catch (error) {
    console.warn('[cli-registry] custom CLI modes were not published to the Office:', error instanceof Error ? error.message : error);
  }
}
