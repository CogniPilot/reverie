/** Recheck the live move actor around the native selected-account custody boundary. */
import type { PlanAccount, PlanService } from './plan-accounts.js';
import { DockerEmployeeContinuationError } from './docker-employee-continuation.js';
import { nativeOffice, type NativePlanAccountSnapshot, type NativePlanMoveIntent } from './owner-auth/native-module.js';

const origin = Symbol('protected selected plan account');
const CLOSE_UNCONFIRMED = 'DOCKER_PLAN_ACCOUNT_CLOSE_UNCONFIRMED';

function refuse(code = 'DOCKER_PLAN_ACCOUNT_UNCONFIRMED'): never {
  throw new DockerEmployeeContinuationError(code);
}

export class DockerPlanAccountSnapshot {
  readonly #snapshot: NativePlanAccountSnapshot;
  readonly #current: () => void;

  private constructor(token: symbol, snapshot: NativePlanAccountSnapshot, current: () => void) {
    if (token !== origin) refuse();
    this.#snapshot = snapshot;
    this.#current = current;
    Object.freeze(this);
  }

  static async capture(
    plans: Pick<PlanService, 'account'>,
    id: string,
    current: () => void
  ): Promise<DockerPlanAccountSnapshot> {
    current();
    let held: NativePlanAccountSnapshot | undefined;
    try {
      const account = await plans.account(id);
      current();
      if (!account || account.id !== id) refuse();
      held = nativeOffice().OfficePlanAccountSnapshot.capture(JSON.stringify(account));
      const snapshot = new DockerPlanAccountSnapshot(origin, held, current);
      snapshot.require();
      const again = await plans.account(id);
      current();
      if (!again) refuse();
      snapshot.selected(again);
      return snapshot;
    } catch (error) {
      let closeFailed = error instanceof Error && error.message === CLOSE_UNCONFIRMED;
      if (held) {
        try {
          held.close();
        } catch {
          closeFailed = true;
        }
      }
      current();
      refuse(closeFailed ? CLOSE_UNCONFIRMED : undefined);
    }
  }

  rootIdentity(): Readonly<{ dev: string; ino: string; uid: number; gid: number; mode: number }> {
    return this.#checked(() => Object.freeze(JSON.parse(this.#snapshot.rootIdentity())));
  }

  get descriptor(): Readonly<{
    id: string;
    provider: 'anthropic' | 'openai';
    selectionDigest: string;
    authDigest: string;
    canonicalSnapshotDigest: string;
  }> {
    return this.#checked(() => Object.freeze(JSON.parse(this.#snapshot.descriptor())));
  }

  require(): void {
    this.#checked(() => this.#snapshot.require());
  }

  prepareSeed(intent: NativePlanMoveIntent, digest: string, evidence: string): string {
    this.#current();
    try {
      return intent.prepareSeed(digest, evidence, this.#snapshot);
    } catch (error) {
      if (error instanceof Error &&
          (error.message === 'DOCKER_PLAN_ACCOUNT_UNCONFIRMED' || error.message === CLOSE_UNCONFIRMED)) {
        refuse(error.message);
      }
      throw error;
    } finally {
      this.#current();
    }
  }

  /** Only private stdin payload construction may consume these secret bytes. */
  authText(): string {
    return this.#checked(() => this.#snapshot.authText());
  }

  selected(account: PlanAccount): void {
    this.require();
    if (!this.#snapshot.matchesSelection(JSON.stringify(account))) refuse();
  }

  close(): void {
    try {
      this.#snapshot.close();
    } catch (error) {
      refuse(error instanceof Error && error.message === CLOSE_UNCONFIRMED ? CLOSE_UNCONFIRMED : undefined);
    }
  }

  #checked<T>(read: () => T): T {
    if (!this.#snapshot.available()) refuse();
    try {
      this.#current();
      const value = read();
      this.#current();
      return value;
    } catch {
      this.#snapshot.revoke();
      this.#current();
      refuse();
    }
  }
}

Object.freeze(DockerPlanAccountSnapshot.prototype);
