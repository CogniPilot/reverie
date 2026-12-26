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
import { dirname } from 'node:path';
import { nativeOffice } from '../../owner-auth/native-module.js';
import { registryFilePath, resolveRegistry } from './registry.js';
import { STOCK_CLIS } from './stock.js';
import type { CliRegistryFile } from './types.js';

/** Publish the custom ids the entry schema accepts in the `clis.json` now on disk. Never throws. */
export function publishCliModes(): void {
  try {
    const root = dirname(registryFilePath());
    const snapshot = nativeOffice().officeReadCliRegistry(root, false);
    if (snapshot.kind === 'malformed') return;
    const raw = snapshot.kind === 'ready' ? snapshot.raw : undefined;
    const file = raw === undefined ? null : JSON.parse(raw.toString('utf8')) as CliRegistryFile;
    const custom = resolveRegistry(STOCK_CLIS, file, [])
      .entries.filter((entry) => !entry.stock)
      .map((entry) => entry.id as string);
    nativeOffice().officePublishCliModes(root, raw, custom);
  } catch (error) {
    console.warn('[cli-registry] custom CLI modes were not published to the Office:', error instanceof Error ? error.message : error);
  }
}
