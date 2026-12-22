/**
 * @fileoverview Write side of the CLI registry (docs/cli-enable-disable-plan.md, Phases 3/5).
 *
 * Kept deliberately SEPARATE from `registry.ts`, whose reading path does no writes on import
 * (`schemas.ts` imports it, transitively). Only `cli-registry-routes.ts` imports this module,
 * so that property still holds for every OTHER importer of the registry.
 *
 * Each mutation reads, validates, commits, and reloads before the next starts.
 * The Rust store publishes the edit under its document lock and checks the original
 * bytes again so an intervening manual edit survives. Only ENOENT starts a new file.
 */

import fs from 'node:fs/promises';
import { dirname } from 'node:path';
import { nativeOffice } from '../../owner-auth/native-module.js';
import { publishCliModes } from './published-modes.js';
import { isUnsafePermissions, registryFilePath, reloadCliRegistry } from './registry.js';
import type { CliRegistryFile } from './types.js';

/** A write refused because the existing `clis.json` must not be overwritten. The message is user-facing. */
export class RegistryWriteRefusedError extends Error {
  constructor(message: string) {
    super(message);
    this.name = 'RegistryWriteRefusedError';
  }
}

/**
 * Read the raw override file for mutation. Only a MISSING file starts fresh. A file with
 * unsafe permissions, one that cannot be read, or one that does not parse is refused rather
 * than overwritten, because the user's hand-edit is worth more than one toggle.
 */
async function readRegistryFileForWrite(path: string): Promise<{ raw?: Buffer; file: CliRegistryFile }> {
  let raw: Buffer;
  try {
    raw = await fs.readFile(path);
  } catch (err) {
    if ((err as NodeJS.ErrnoException).code === 'ENOENT') return { file: { schemaVersion: 1, clis: {} } };
    throw new RegistryWriteRefusedError(`Cannot read ${path} (${(err as Error).message}); not changing it.`);
  }
  if (isUnsafePermissions(path)) {
    throw new RegistryWriteRefusedError(
      `${path} has group/world permission bits, so Reverie ignores it. Run \`chmod 600 ${path}\` and check its contents before changing CLIs here.`
    );
  }
  let parsed: unknown;
  try {
    parsed = JSON.parse(raw.toString('utf-8'));
  } catch (err) {
    throw new RegistryWriteRefusedError(
      `${path} is not valid JSON (${(err as Error).message}). Fix or remove it before changing CLIs here.`
    );
  }
  const clis = (parsed as { clis?: unknown } | null)?.clis;
  if (typeof parsed !== 'object' || parsed === null || typeof clis !== 'object' || clis === null) {
    throw new RegistryWriteRefusedError(`${path} has no "clis" object. Fix or remove it before changing CLIs here.`);
  }
  return { raw, file: parsed as CliRegistryFile };
}

async function writeRegistryFile(path: string, file: CliRegistryFile, expected: Buffer | undefined): Promise<void> {
  const dir = dirname(path);
  await fs.mkdir(dir, { recursive: true });
  let replaced: boolean;
  try {
    replaced = await nativeOffice().officeReplaceCliRegistry(dir, expected, JSON.stringify(file, null, 2));
  } catch (err) {
    throw new RegistryWriteRefusedError(`Cannot confirm a change to ${path} (${(err as Error).message}). Check the file before retrying.`);
  }
  if (!replaced) throw new RegistryWriteRefusedError(`${path} changed while saving. Review the current file before retrying.`);
}

let mutationChain: Promise<unknown> = Promise.resolve();

/**
 * Run one registry mutation. The chain holds exactly one at a time: `fn` receives the
 * current file and returns `{ file, result }`. If `file` is set it is written and the
 * registry reloaded before the next mutation starts; if not, nothing is written, which is
 * how a validation failure returns early. Checks made inside `fn` (does this id exist,
 * is it a duplicate) therefore see every earlier mutation's result.
 *
 * A failed mutation rejects its own caller only. The chain keeps going.
 */
export function mutateRegistryFile<T>(
  fn: (file: CliRegistryFile) => Promise<{ file?: CliRegistryFile; result: T }> | { file?: CliRegistryFile; result: T }
): Promise<T> {
  const run = mutationChain.then(async () => {
    const path = registryFilePath();
    const current = await readRegistryFileForWrite(path);
    const { file, result } = await fn(current.file);
    if (file) {
      await writeRegistryFile(path, file, current.raw);
      reloadCliRegistry();
      publishCliModes();
    }
    return result;
  });
  mutationChain = run.catch(() => {});
  return run;
}
