/**
 * @fileoverview What the container start said of the records backup made before this image version first ran.
 *
 * `reverie-start` (`crates/reverie-container-runtime/src/bin/reverie-container-start/backup.rs`) copies the
 * office's own records when the image version changes. A backup that cannot be made never stops the office; the
 * start passes the reason as `REVERIE_VERSION_BACKUP_FAILED`, and the office logs it once and shows it in its
 * status until the next start. DATA only: it decides nothing.
 */
import { plainReason } from './runtime-parts.js';

export interface VersionBackupFailure {
  state: 'failed';
  reason: string;
}

/** The failure the start reported, or undefined when the backup was made or no version changed. */
export function versionBackupFailure(
  env: Record<string, string | undefined> = process.env
): VersionBackupFailure | undefined {
  const reason = env.REVERIE_VERSION_BACKUP_FAILED?.trim();
  return reason ? { state: 'failed', reason: plainReason(reason) } : undefined;
}

/** The log line for a failed backup, or undefined. */
export function versionBackupWarning(failure: VersionBackupFailure | undefined): string | undefined {
  return failure
    ? `Office records were not backed up before this version first started (${failure.reason}). ` +
        'The office runs on its current records; the next version change backs them up again.'
    : undefined;
}
