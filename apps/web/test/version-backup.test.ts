/**
 * The records backup reverie-start makes before a new image version first runs never stops the office. When it
 * cannot be made, the start passes the reason on, and the office logs it and shows it in its status.
 */
import { describe, expect, it } from 'vitest';
import { versionBackupFailure, versionBackupWarning } from '../src/version-backup.js';

describe('the version-change backup the start reports', () => {
  it('is nothing to show when the backup was made or no version changed', () => {
    expect(versionBackupFailure({})).toBeUndefined();
    expect(versionBackupFailure({ REVERIE_VERSION_BACKUP_FAILED: '  ' })).toBeUndefined();
    expect(versionBackupWarning(undefined)).toBeUndefined();
  });

  it('passes a failure on as one bounded line and says the office runs anyway', () => {
    const failure = versionBackupFailure({
      REVERIE_VERSION_BACKUP_FAILED:
        'the office records of v1 could not be backed up\nbefore v2 first started: disk full',
    });
    expect(failure).toEqual({
      state: 'failed',
      reason: 'the office records of v1 could not be backed up before v2 first started: disk full',
    });
    expect(versionBackupWarning(failure)).toMatch(
      /not backed up before this version first started .*disk full.*runs on/
    );
    const long = versionBackupFailure({ REVERIE_VERSION_BACKUP_FAILED: 'x'.repeat(5000) });
    expect(long?.reason.length).toBeLessThanOrEqual(300);
  });
});
