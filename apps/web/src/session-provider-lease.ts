import type { NativeHookApproval, NativeHookAuthority } from './owner-auth/native-module.js';
import { sessionHookOptions, supervisorContext, type ProviderHookReport } from './provider-hook-report.js';
import { getCli } from './config/cli-registry/registry.js';

type ReportingSession = {
  id: string;
  mode: string;
  deepSeekStatusReporting?: boolean;
  docker?: unknown;
  remote?: unknown;
};

/** Keep the private provider evidence with the exact effects selected by the session owner. */
export function acceptProviderReport(
  owner: ReportingSession,
  hooks: NativeHookAuthority,
  report: ProviderHookReport,
  presented: unknown,
  current: () => boolean
) {
  if (report.sessionId !== owner.id) return;
  const capability = () => getCli(owner.mode)?.capabilities.hooks;
  const { event, data } = report;
  const accepted = hooks.acceptReport({
    event,
    live: current(),
    modeCapability: capability(),
    presented: typeof presented === 'string' ? presented : undefined,
    source: typeof data?.source === 'string' ? data.source : undefined,
    sequence: typeof data?.seq === 'number' ? data.seq : undefined,
    ...supervisorContext(sessionHookOptions(owner)),
  });
  if (!accepted) return;
  const { approval, ...effects } = accepted;
  const lease = issueSessionProviderLease(owner, () => hooks.approvalCurrent(approval, current(), capability()), approval);
  return { lease, effects };
}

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
