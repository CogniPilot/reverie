import type { sessionCaller } from './session-reads.js';
import type { Session } from '../session.js';

export interface SessionModelTarget {
  endpointId: string;
  modelId: string;
  confirmed?: boolean;
  confirmedSwap?: boolean;
  confirmedContext?: boolean;
}

type Caller = ReturnType<typeof sessionCaller>;
export interface ModelUse {
  id: string;
  owner?: string;
  endpointId: string;
  modelId: string;
}

interface ModelLoad {
  claim(caller: Caller, selected: ModelUse, peers: ModelUse[]): string | null | undefined;
}

type ModelReview =
  | { kind: 'changed' }
  | { kind: 'confirm'; displaced: string; visible: number[] }
  | { kind: 'ready'; load?: ModelLoad | null };

interface ModelProbe {
  review(caller: Caller, peers: ModelUse[], running?: RunningModel[]): ModelReview;
}

export type NativeModelCheck =
  | { kind: 'warn'; minimum: number }
  | { kind: 'inspect'; probe: ModelProbe };

interface RunningModel { model: string; state: string }
export interface ModelReading { endpointId: string; running: RunningModel[] }
export interface ModelDisplacement {
  sessionId: string;
  endpointId: string;
  previousModel: string;
  currentlyLoadedModel: string;
}

export interface NativeModelSweep {
  readonly endpoints: string[];
}

export function useOf(session: Session): ModelUse | undefined {
  const choice = session.customModel;
  if (!choice) return;
  return { id: session.id, owner: session.owner, endpointId: choice.endpointId, modelId: choice.modelId };
}

export function observeModels(sessions: Iterable<Session>) {
  const rows: ModelUse[] = [];
  const sources: Session[] = [];
  for (const session of sessions) {
    const use = useOf(session);
    if (!use) continue;
    rows.push(use);
    sources.push(session);
  }
  return { rows, sources };
}
