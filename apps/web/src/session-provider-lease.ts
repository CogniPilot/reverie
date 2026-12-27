import type { NativeHookApproval } from './owner-auth/native-module.js';

/** In-process provider-epoch evidence. Neither JSON nor a matching SID can create a lease. */
class ProviderLease {
  #owner: object;
  #current: () => boolean;
  #approval: NativeHookApproval;
  constructor(owner: object, current: () => boolean, approval: NativeHookApproval) {
    this.#owner = owner;
    this.#approval = approval;
    this.#current = current;
    Object.freeze(this);
  }
  sameEpoch(other: ProviderLease): boolean {return this.#owner === other.#owner && this.#approval.sameEpoch(other.#approval);}
  originalOwner(): {owner: string | undefined} {return {owner: this.#approval.owner ?? undefined};}
  current(owner: object = this.#owner): boolean {return owner === this.#owner && this.#current();}
}
export type SessionProviderLease = ProviderLease;
export function issueSessionProviderLease(owner: object, current: () => boolean, approval: NativeHookApproval): SessionProviderLease {
  return new ProviderLease(owner, current, approval);
}
export function sessionProviderLeaseCurrent(lease: unknown, owner?: object): boolean {
  return lease instanceof ProviderLease && lease.current(owner);
}

/** Original account evidence stays in process and is never copied to a public item. */
export function sessionProviderLeaseOwner(lease: unknown): {owner: string | undefined} | undefined {
  return lease instanceof ProviderLease ? lease.originalOwner() : undefined;
}

/** Private epoch equality never treats a new HTTP report as fresh consent. */
export function sessionProviderLeaseSameEpoch(first: unknown, second: unknown): boolean {
  return first instanceof ProviderLease && second instanceof ProviderLease && first.sameEpoch(second);
}
