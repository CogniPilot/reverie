/** Transport for the native plan fallback snapshot. */
import { nativeOffice } from './owner-auth/native-module.js';

export interface PlanFallbackPlacement {
  /** The employee's own plan, before the office first moved them. */
  originalAccountId: string;
  originalLabel: string;
  movedTo: string;
  movedToLabel: string;
  movedAt: number;
  cause?: 'limit' | 'rebalance';
  movedFrom?: string;
}

export interface PlanFallbackInFlight {
  moveId: string;
  employeeId: string;
  owner?: string;
  kind: 'away' | 'limit' | 'rebalance' | 'back' | 'choice';
  actor: string;
  fromAccount: string;
  fromLabel: string;
  toAccount: string;
  toLabel: string;
  originalAccountId: string;
  originalLabel: string;
  reason: string;
  at: number;
}

export interface PlanFallbackMark {
  kind: 'signed-out' | 'refused';
  reason: string;
  since: number;
  lastAt: number;
  strikes: number;
  clearedAt?: number;
}

export interface PlanFallbackState {
  placements: Record<string, PlanFallbackPlacement>;
  inFlight?: PlanFallbackInFlight;
  marks: Record<string, PlanFallbackMark>;
  failed: Record<string, Record<string, number>>;
  lastMoveAt: Record<string, number>;
  notices: Record<string, { since: number; at: number }>;
  extraUsage: Record<string, number>;
  ownMoves?: Record<string, number>;
}

export function emptyPlanFallbackState(): PlanFallbackState {
  return JSON.parse(nativeOffice().officeEmptyPlanFallbackState()) as PlanFallbackState;
}

export class PlanFallbackStore {
  readonly #store: InstanceType<ReturnType<typeof nativeOffice>['OfficePlanFallbackStore']>;
  #writing: Promise<void> = Promise.resolve();

  constructor(file: string) {
    this.#store = new (nativeOffice().OfficePlanFallbackStore)(file);
  }

  load(): PlanFallbackState {
    const wire = this.#store.load();
    return wire == null ? emptyPlanFallbackState() : (JSON.parse(wire) as PlanFallbackState);
  }

  readable(): boolean {
    return this.#store.readable();
  }

  save(state: PlanFallbackState): Promise<void> {
    const wire = JSON.stringify(state);
    const write = this.#writing.then(() => this.#store.save(wire));
    this.#writing = write.catch(() => {});
    return write;
  }
}
