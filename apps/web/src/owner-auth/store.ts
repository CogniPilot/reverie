/**
 * @fileoverview The owner account file: `<data>/owner-auth.json`, mode 0600, written atomically.
 *
 * Holds the owner's username and scrypt password hash, the must-change flag, the TOTP secret
 * (0600 like the rest; an encryption key would sit in the same directory, so it would add
 * nothing), hashed recovery codes, hashed remembered-device and service tokens, the account
 * lockout state, the session epoch ("log out everywhere" bumps it) and the enforcement policy.
 *
 * The console and the host CLI (`reverie owner ...`) both edit it, so every read checks the file's
 * mtime. The native writer holds flock(2) on `<data>/owner-auth.json.lock` while this adapter
 * applies an edit to its snapshot. The CLI writes while the console runs, and the console reads
 * the new account on its next request.
 *
 * The policy is also kept in its own small file, `<data>/owner-auth.policy`, rewritten with every
 * account write. If the account file disappears, a restarted console still knows that owner
 * sign-in was set up and keeps the policy (failing closed) instead of turning it off.
 */
import { promises as fs, statSync, lstatSync, readFileSync } from 'node:fs';
import { basename, dirname, join } from 'node:path';
import type { PasswordHash } from '../types.js';
import { OwnerAccountTransaction, type OwnerAccountAction } from './native-store.js';
import { manageOwnerFactor, type FactorAction } from './native-factor.js';
import { changeOwnerPassword, endOwnerSessions, type PasswordChange } from './native-credential-changes.js';
import { ownerRetry, type RetryAction } from './native-retry.js';
import { lookupLoginDevice, verifyOwnerLogin, type PasswordAttempt } from './native-login.js';
import { nativeChallenge, type ChallengeAction } from './native-challenge.js';
import { editOwnerDevice, readOwnerStatus, type DeviceAction } from './native-device.js';
import { claimOwner, type SetupInput } from './native-setup.js';
import type { RouteChannel } from '../rust-routes/channel.js';

const LOCK_WAIT_SECONDS = 10;

export type OwnerPolicy = 'off' | 'log' | 'enforce';

/** One retry bucket (a network source, a remembered device or an owner session). */
export interface Throttle {
  failures: number;
  lastFailureAt: number;
  lockedUntil: number;
  lockouts?: number;
}

export interface OwnerDevice {
  id: string;
  /** sha256 of the device cookie's secret part. */
  hash: string;
  label: string;
  createdAt: number;
  lastSeenAt: number;
  expiresAt: number;
}

export interface OwnerService {
  id: string;
  hash: string;
  name: string;
  createdAt: number;
}

export interface OwnerAccount {
  version: 1;
  /** Account incarnation, distinct from names, display ids and session epochs.
   * Legacy accounts acquire it only during explicit authenticated enrollment. */
  accountId?: string;
  username: string;
  password: PasswordHash;
  /** Set by the host CLI's one-time password: the first login may only change the password. */
  mustChange: boolean;
  /** When a host-issued one-time password stops working (30 min after it was printed). */
  oneTimeExpiresAt?: number;
  passwordChangedAt: number;
  totp?: { secret: string; enabledAt: number; lastStep: number };
  /** A secret offered for enrolment but not yet confirmed by a first code. */
  totpPending?: { secret: string; createdAt: number };
  recovery: Array<{ hash: string; usedAt?: number }>;
  devices: OwnerDevice[];
  services: OwnerService[];
  /** Retry buckets, kept on disk so a restart does not reset them (pruned to the 200 most recent). */
  throttles?: Record<string, Throttle>;
  /** Bumped by "log out everywhere" and by a password change: every older session is invalid. */
  epoch: number;
  policy: OwnerPolicy;
  /** Owner-set keepers (company employee ids): may nudge, interrupt and read any agent session. */
  keepers?: string[];
  /** Owner-set employee IDs that may call the native admin routes. */
  admins?: string[];
}

export class OwnerAuthStore {
  private cache: { mtimeMs: number; size: number; account: OwnerAccount | undefined } | undefined;
  private chain: Promise<unknown> = Promise.resolve();

  /** `lockWaitSeconds`: how long a writer waits for the account lock before failing closed. */
  constructor(
    readonly file: string,
    private readonly lockWaitSeconds = LOCK_WAIT_SECONDS
  ) {}

  get markerFile(): string {
    return join(dirname(this.file), 'owner-auth.policy');
  }

  /** The policy marker: the policy, `unreadable`, or undefined when there is none. */
  readMarker(): OwnerPolicy | 'unreadable' | undefined {
    let text: string;
    try {
      text = readFileSync(this.markerFile, 'utf8');
    } catch (error) {
      return (error as NodeJS.ErrnoException).code === 'ENOENT' ? undefined : 'unreadable';
    }
    const policy = text.trim();
    return policy === 'off' || policy === 'log' || policy === 'enforce' ? policy : 'unreadable';
  }

  async writeMarker(policy: OwnerPolicy): Promise<void> {
    await this.enqueue(async () => {
      await (await this.transaction('repair-marker', policy)).submit();
    });
  }

  /** The account, or undefined before the host has bootstrapped one. Cheap: re-reads only on change. */
  read(): OwnerAccount | undefined {
    let stat: { mtimeMs: number; size: number };
    try {
      stat = statSync(this.file);
    } catch {
      this.cache = undefined;
      return undefined;
    }
    if (this.cache && this.cache.mtimeMs === stat.mtimeMs && this.cache.size === stat.size) return this.cache.account;
    const account = JSON.parse(readFileSync(this.file, 'utf8')) as OwnerAccount;
    this.cache = { mtimeMs: stat.mtimeMs, size: stat.size, account };
    return account;
  }

  /** Current registration checks must not use an mtime-cached or last-good account. */
  readCurrent(): OwnerAccount | undefined {
    this.cache = undefined;
    return this.read();
  }

  /** The lock file every writer holds (flock(2), exclusive) from its read to its rename. Never removed. */
  get lockFile(): string {
    return `${this.file}.lock`;
  }

  private async nativeAccountPath(create: boolean): Promise<string> {
    const directory = dirname(this.file);
    if (create) await fs.mkdir(directory, { recursive: true, mode: 0o700 });
    return join(await fs.realpath(directory), basename(this.file));
  }

  private async transaction(action: OwnerAccountAction, marker?: OwnerPolicy) {
    const file = await this.nativeAccountPath(action !== 'repair-marker');
    return new OwnerAccountTransaction(file, this.lockWaitSeconds, action, marker);
  }

  changePassword(expected: Pick<OwnerAccount, 'accountId' | 'epoch'>, input: PasswordChange, restricted: boolean, bucket: string, nowMs: number) {
    return this.enqueue(async () => changeOwnerPassword(
      await this.nativeAccountPath(false), this.lockWaitSeconds, expected, input, restricted, bucket, nowMs,
    ));
  }

  endSessions(expected: Pick<OwnerAccount, 'accountId' | 'epoch'>) {
    return this.enqueue(async () => endOwnerSessions(await this.nativeAccountPath(false), this.lockWaitSeconds, expected));
  }

  manageFactor(expected: Pick<OwnerAccount, 'accountId' | 'epoch' | 'totp'>, action: FactorAction, nowMs: number) {
    return this.enqueue(async () => manageOwnerFactor(await this.nativeAccountPath(false), this.lockWaitSeconds, expected, action, nowMs));
  }

  async loginDevice(expected: Pick<OwnerAccount, 'accountId' | 'epoch'>, cookie: string | undefined, nowMs: number) {
    if (!cookie) return undefined;
    return lookupLoginDevice(await this.nativeAccountPath(false), expected, cookie, nowMs);
  }

  editDevice(expected: Pick<OwnerAccount, 'accountId' | 'epoch'>, action: DeviceAction, nowMs: number) {
    return this.enqueue(async () => editOwnerDevice(await this.nativeAccountPath(false), this.lockWaitSeconds, expected, action, nowMs));
  }

  async readStatus(expected: Pick<OwnerAccount, 'accountId' | 'epoch'>, nowMs: number) {
    return readOwnerStatus(await this.nativeAccountPath(false), expected, nowMs);
  }

  async verifyLogin(expected: Pick<OwnerAccount, 'accountId' | 'epoch'>, attempt: PasswordAttempt, now: () => number) {
    return verifyOwnerLogin(await this.nativeAccountPath(false), this.lockWaitSeconds, expected, attempt, now);
  }

  retry(expected: Pick<OwnerAccount, 'accountId' | 'epoch'>, action: RetryAction, bucket: string, nowMs: number) {
    const invoke = async () => ownerRetry(await this.nativeAccountPath(false), this.lockWaitSeconds, expected, action, bucket, nowMs);
    return action === 'admit' ? invoke() : this.enqueue(invoke);
  }

  challenge(channel: RouteChannel, subject: string, expected: Pick<OwnerAccount, 'accountId' | 'epoch'>, action: ChallengeAction, nowMs: number) {
    const invoke = async () => nativeChallenge(channel, await this.nativeAccountPath(false), this.lockWaitSeconds, subject, expected, action, nowMs);
    return action.kind === 'verify' ? this.enqueue(invoke) : invoke();
  }

  private enqueue<T>(operation: () => Promise<T>): Promise<T> {
    const run = this.chain.then(async () => {
      this.cache = undefined;
      try { return await operation(); }
      finally { this.cache = undefined; }
    });
    this.chain = run.catch(() => undefined);
    return run;
  }

  /**
   * Read-modify-write under the account lock (and a process-local queue); the result is written
   * atomically with mode 0600. `change` sees the account as it is on disk inside the lock, and may
   * throw to write nothing.
   */
  update<T>(change: (account: OwnerAccount) => T): Promise<T> {
    return this.edit(account => {
      if (!account) throw new Error('No owner account; bootstrap it with `reverie owner bootstrap`');
      return { account, result: change(account) };
    });
  }

  /** Host bootstrap must check the original account under the same lock as browser setup. */
  bootstrap(make: (current: OwnerAccount | undefined) => OwnerAccount): Promise<OwnerAccount> {
    return this.edit(current => {
      const account = make(current);
      return { account, result: account };
    });
  }

  private edit<T>(change: (current: OwnerAccount | undefined) => { account: OwnerAccount; result: T }): Promise<T> {
    return this.enqueue(async () => {
      const transaction = await this.transaction('edit');
      try {
        const raw = await transaction.snapshot();
        let current: OwnerAccount | undefined;
        try { current = raw === null ? undefined : JSON.parse(raw) as OwnerAccount; }
        catch { throw new Error('Cannot decode the owner account'); }
        const { account, result } = change(current);
        if (!(await transaction.submit(JSON.stringify(account, null, 2) + '\n')))
          throw new Error('The owner account update was not committed');
        return result;
      } finally {
        await transaction.close();
      }
    });
  }

  /** Only genuine absence is unclaimed: unreadable paths, symlinks and old policy markers fail closed. */
  isUnclaimed(): boolean {
    return [this.file, this.markerFile].every((file) => {
      try {
        lstatSync(file);
        return false;
      } catch (error) {
        return (error as NodeJS.ErrnoException).code === 'ENOENT';
      }
    });
  }

  /** First browser registration competes under the same cross-process lock as every account writer. */
  claimOwner(input: SetupInput, nowMs: number) {
    return this.enqueue(async () => claimOwner(await this.nativeAccountPath(true), this.lockWaitSeconds, input, nowMs));
  }
}
