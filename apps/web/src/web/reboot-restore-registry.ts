/** Connect console visibility and launch effects to the native reboot offer. */
import { nativeOffice } from '../owner-auth/native-module.js';
import type { LaptopBinding } from '../laptop-reconnect.js';
import {
  stockProtocolWire,
  type NativeSavedBootOffer, type RebootAdmission, type RebootEvidence,
  type RebootObservations, type RebootRestoreEntry, type RebootRestoreRejection,
} from '../reboot-restore.js';

type SelectSession = (owner: string | undefined, sessionId: string) => boolean;
type RestoreRow = { id: string; owner?: string };
declare const automaticPass: unique symbol;
interface NativeAutomaticPass {
  readonly [automaticPass]: true;
}

declare const restoreFlight: unique symbol;
interface NativeRebootFlight {
  readonly [restoreFlight]: true;
  readonly owner?: string | null;
}

type RebootCaller = { username: string; admin: boolean; multiUser: boolean; flightOwner?: string };
export type RebootOperation = 'list' | 'restore' | 'dismiss';
declare const rebootRequest: unique symbol;
interface NativeRebootRequest {
  readonly [rebootRequest]: true;
  readonly ids: string[];
}

type RebootReply =
  | { kind: 'banner'; wire: string }
  | { kind: 'dismissed'; dismissed: number }
  | { kind: 'changed' }
  | { kind: 'busy' }
  | { kind: 'restore'; flight: NativeRebootFlight; entries: string[] };

interface NativeLaptopAttachment {
  readonly sessionId: string;
  readonly owner?: string | null;
  current(employee?: LaptopBinding): boolean;
}

declare const preparedBoot: unique symbol;
interface NativeBootOffer {
  readonly [preparedBoot]: true;
}
interface NativeBootScan {
  prepare(
    saved: NativeSavedBootOffer, observed: RebootEvidence, protocol: (mode: string) => string,
  ): NativeBootOffer | null | undefined;
}
interface BootSummary {
  offered: number;
  skipped: RebootRestoreRejection[];
}

export interface NativeRebootPlan {
  beginBoot(): NativeBootScan;
  installBoot(offer: NativeBootOffer, now: number): BootSummary | null | undefined;
  laptopAttachments(bindings: LaptopBinding[], now: number, running?: unknown[]): NativeLaptopAttachment[];
  laptopConnected(attempt: NativeLaptopAttachment, now: number, employee?: LaptopBinding): boolean;
  review(caller: RebootCaller, operation: RebootOperation, now: number, body?: string): NativeRebootRequest | null | undefined;
  settle(request: NativeRebootRequest, personal: string[], now: number): RebootReply;
  set(entries: string[], now: number): void;
  view(includeHeld: boolean, now: number, automaticOnly: boolean, flight?: NativeRebootFlight): {
    revision: string;
    rows: RestoreRow[];
  };
  selected(revision: string, ids: string[]): string[];
  automaticPass(revision: string, ids: string[]): NativeAutomaticPass;
  nextAutomatic(pass: NativeAutomaticPass, now: number): NativeRebootFlight | null | undefined;
  take(flight: NativeRebootFlight, revision: string, ids: string[], automaticOnly: boolean): string[];
  dismiss(revision: string, ids: string[]): number;
  begin(owner?: string): NativeRebootFlight | null | undefined;
  current(flight: NativeRebootFlight, id: string, now: number): boolean;
  admitRebuild(flight: NativeRebootFlight, id: string, now: number, observations: RebootObservations): RebootAdmission;
  consume(flight: NativeRebootFlight, id: string): void;
  finish(flight: NativeRebootFlight, now: number): void;
  reset(): void;
}

export interface RebootClaim {
  current(sessionId: string): boolean;
  admitRebuild(sessionId: string, observations: RebootObservations): RebootAdmission;
  consume(sessionId: string): void;
}

interface RebootRestoreFlight extends RebootClaim {
  take(canAccess: SelectSession, sessionIds?: readonly string[], automaticOnly?: boolean): RebootRestoreEntry[];
  finish(): void;
}

/** Only the owner and id cross the visibility check. The native plan checks
 * the same revision again before returning records or acting on the ids. */
function select(
  plan: NativeRebootPlan,
  canAccess: SelectSession,
  options: {
    sessionIds?: readonly string[];
    automaticOnly?: boolean;
    includeHeld?: boolean;
    flight?: NativeRebootFlight;
  }
): [revision: string, ids: string[]] {
  const { sessionIds, automaticOnly = false, includeHeld = false, flight } = options;
  const { revision, rows } = plan.view(includeHeld, Date.now(), automaticOnly, flight);
  const wanted = sessionIds ? new Set(sessionIds) : undefined;
  const ids = rows.filter(({ id, owner }) => (!wanted || wanted.has(id)) && canAccess(owner, id)).map(row => row.id);
  return [revision, ids];
}

function wrapClaim(plan: NativeRebootPlan, flight: NativeRebootFlight): RebootClaim {
  return {
    current: sessionId => plan.current(flight, sessionId, Date.now()),
    admitRebuild: (sessionId, observations) => plan.admitRebuild(flight, sessionId, Date.now(), observations),
    consume: sessionId => plan.consume(flight, sessionId),
  };
}

function wrapFlight(plan: NativeRebootPlan, flight: NativeRebootFlight): RebootRestoreFlight {
  return {
    ...wrapClaim(plan, flight),
    take: (canAccess, sessionIds, automaticOnly = false) => {
      const [revision, ids] = select(plan, canAccess, { sessionIds, automaticOnly, flight });
      return plan.take(flight, revision, ids, automaticOnly).map(decodeEntry);
    },
    finish: () => plan.finish(flight, Date.now()),
  };
}

export class RebootRestoreRegistry {
  private binding?: NativeRebootPlan;

  private get plan(): NativeRebootPlan {
    return this.binding ??= new (nativeOffice().OfficeRebootPlan)();
  }

  /** Capture the current offer before account or company lookups can yield.
   * Only the count and rejected rows return to the startup logger. */
  beginBoot() {
    const plan = this.plan;
    const scan = plan.beginBoot();
    return (saved: NativeSavedBootOffer, observed: RebootEvidence): BootSummary | undefined => {
      const offer = scan.prepare(saved, observed, stockProtocolWire);
      return offer ? plan.installBoot(offer, Date.now()) ?? undefined : undefined;
    };
  }

  set(entries: readonly RebootRestoreEntry[]): void {
    this.plan.set(entries.map((entry) => JSON.stringify(entry)), Date.now());
  }

  laptopAttachments(bindings: LaptopBinding[], running: unknown): NativeLaptopAttachment[] {
    return this.plan.laptopAttachments(bindings, Date.now(), Array.isArray(running) ? running : undefined);
  }

  laptopConnected(attempt: NativeLaptopAttachment, employee?: LaptopBinding): boolean {
    return this.plan.laptopConnected(attempt, Date.now(), employee);
  }

  /** The company lookup can re-enter the plan. Settle the original scope
   * synchronously, and always release a claim, even if decoding fails. */
  async request<T>(
    caller: RebootCaller, operation: RebootOperation, body: unknown,
    personal: (id: string) => boolean,
    spend: (entries: RebootRestoreEntry[], claim: RebootClaim) => Promise<T>,
  ) {
    const plan = this.plan;
    const request = plan.review(caller, operation, Date.now(), operation === 'restore' ? JSON.stringify(body) : undefined);
    if (!request) return { kind: 'invalid' } as const;
    const ids = request.ids.filter(id => personal(id));
    const result = plan.settle(request, ids, Date.now());
    if (result.kind !== 'restore') return result;
    try {
      const data = await spend(result.entries.map(decodeEntry), wrapClaim(plan, result.flight));
      return { kind: 'spent', data } as const;
    } finally {
      plan.finish(result.flight, Date.now());
    }
  }

  list(canAccess: SelectSession, automaticOnly = false): RebootRestoreEntry[] {
    return this.plan.selected(...select(this.plan, canAccess, { automaticOnly })).map(decodeEntry);
  }

  begin(owner?: string): RebootRestoreFlight | undefined {
    const flight = this.plan.begin(owner);
    return flight ? wrapFlight(this.plan, flight) : undefined;
  }

  *automatic(canAccess: SelectSession): Generator<{ owner?: string; flight: RebootRestoreFlight }> {
    const plan = this.plan;
    const pass = plan.automaticPass(...select(plan, canAccess, { automaticOnly: true }));
    for (;;) {
      const native = plan.nextAutomatic(pass, Date.now());
      if (!native) return;
      const flight = wrapFlight(plan, native);
      try {
        yield { owner: native.owner ?? undefined, flight };
      } finally {
        flight.finish();
      }
    }
  }

  clear(canAccess: SelectSession, includeHeld = true): number {
    return this.plan.dismiss(...select(this.plan, canAccess, { includeHeld }));
  }

  reset(): void {
    this.binding?.reset();
  }
}

function decodeEntry(wire: string): RebootRestoreEntry {
  return JSON.parse(wire) as RebootRestoreEntry;
}

export const rebootRestoreRegistry = new RebootRestoreRegistry();
