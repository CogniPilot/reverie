/**
 * @fileoverview Loads and unloads the office's local model server as its demand changes.
 *
 * Every tick reads the runtime's status, computes who needs the server (local-model-demand.ts) and
 * sends `start` or `stop` when the plan says so. It ticks on a timer and whenever the office
 * changes something demand is made of (attendance, a recipe). Each order it sends is written to
 * the log and to the admin audit trail.
 *
 * Where the server runs in the model container (office-model-container.ts), every tick first makes
 * sure that container runs. While it does not (the container engine refuses its GPU, or it exited
 * and waits for its next try) nothing is ordered and the owner sees the model as unavailable with
 * the reason. The container itself is kept running without the model loaded; only the server in
 * it is loaded and unloaded here. A model the runtime cannot set up (a missing file, a setting that
 * is not valid) is shown the same way, with the runtime's reason and its next try.
 */
import {
  describeLocalModelUser,
  planLocalModel,
  type LocalModelPlan,
  type LocalModelUser,
} from './local-model-demand.js';
import type { LocalModelOrder, LocalModelServerStatus } from './local-model-server.js';
import type { OfficeModelContainerView } from './office-model-container.js';
import type { RuntimePart } from './runtime-parts.js';

/** How often demand is computed again when nothing has asked for it sooner. */
export const LOCAL_MODEL_TICK_MS = 10_000;

export interface LocalModelAuditEntry {
  readonly admin: 'office';
  readonly action: 'local_model_load' | 'local_model_unload';
  readonly target: 'local model server';
  readonly detail: Record<string, unknown>;
}

export interface LocalModelOnDemandPorts {
  order(order: LocalModelOrder): Promise<LocalModelServerStatus>;
  /** Who needs the server. Without a status (the model container is not running) no request can be open. */
  users(server: LocalModelServerStatus | undefined): Promise<readonly LocalModelUser[]>;
  /**
   * Where the server runs in the model container (office-model-container.ts): makes sure that container runs, and
   * says why it does not. Absent where the server runs in the office container.
   */
  container?(): Promise<OfficeModelContainerView>;
  /**
   * The container runtime's own state of the local model (its `model` part, runtime-parts.ts): failing while a model
   * setting, file, socket or the key cannot be set up, and set up again by the runtime with backoff.
   */
  part?(): Promise<RuntimePart | undefined>;
  now(): number;
  log(line: string): void;
  audit(entry: LocalModelAuditEntry): void;
}

/** What the owner is shown: the server's state and who it is loaded for. */
export interface LocalModelView {
  /** `unavailable`: the model container is not running, and the office tries it again at `nextStartAt`. */
  readonly state: LocalModelServerStatus['state'] | 'unknown' | 'unavailable';
  readonly users: readonly string[];
  /** When the server is unloaded if nobody needs it before then (ms since the epoch). */
  readonly unloadAt?: number;
  readonly waiting: number;
  readonly restarts: number;
  readonly nextStartAt?: number;
  readonly lastExit?: string;
  /** Why the office could not read the server, when it could not. */
  readonly error?: string;
  /** Why the model container is not running, while it is not. */
  readonly reason?: string;
}

export class LocalModelOnDemand {
  #idleSince?: number;
  #view?: LocalModelView;
  #running?: Promise<void>;
  #again = false;
  #lastError?: string;

  constructor(private readonly ports: LocalModelOnDemandPorts) {}

  /** One computation, or a second one right after the running one when asked during it. */
  tick(): Promise<void> {
    if (this.#running) {
      this.#again = true;
      return this.#running;
    }
    this.#running = this.#loop().finally(() => (this.#running = undefined));
    return this.#running;
  }

  /** Something demand is made of changed: compute it now rather than at the next timer tick. */
  nudge(): void {
    void this.tick();
  }

  view(): LocalModelView | undefined {
    return this.#view;
  }

  /** The server is not ready, so the office's own periodic reads of its endpoint must not wake it. */
  quiet(): boolean {
    return this.#view?.state !== 'ready';
  }

  async #loop(): Promise<void> {
    do {
      this.#again = false;
      try {
        await this.#once();
        this.#lastError = undefined;
      } catch (error) {
        this.#failed(error);
      }
    } while (this.#again);
  }

  async #once(): Promise<void> {
    const container = await this.ports.container?.();
    if (container?.state === 'unavailable') {
      this.#unavailable(container, await this.ports.users(undefined));
      return;
    }
    const part = await this.ports.part?.();
    if (part?.state === 'failing') {
      const reason = 'the local model could not be set up: ' + part.reason;
      this.#unavailable(
        { reason, failures: part.failures, nextTryAt: part.nextTryAt },
        await this.ports.users(undefined)
      );
      return;
    }
    const status = await this.ports.order('status');
    const users = await this.ports.users(status);
    const plan = planLocalModel(users, status, this.#idleSince, this.ports.now());
    this.#idleSince = plan.idleSince;
    const after = plan.order ? await this.#send(plan.order, users, status) : status;
    this.#show(after, users, plan);
  }

  async #send(
    order: 'start' | 'stop',
    users: readonly LocalModelUser[],
    before: LocalModelServerStatus
  ): Promise<LocalModelServerStatus> {
    const after = await this.ports.order(order);
    const names = users.map(describeLocalModelUser);
    if (order === 'stop' && !after.accepted) {
      // A request arrived since the status was read: it is demand, and the next tick sees it.
      this.ports.log(`[local-model] unload deferred: ${after.connections} request(s) open`);
      return after;
    }
    this.ports.log(
      order === 'start'
        ? `[local-model] load requested for ${names.join(', ')} (was ${before.state})`
        : `[local-model] unloaded after ${Math.round(this.#idleMs() / 60_000)} min without demand (was ${before.state})`
    );
    this.ports.audit({
      admin: 'office',
      action: order === 'start' ? 'local_model_load' : 'local_model_unload',
      target: 'local model server',
      detail: { before: before.state, after: after.state, ...(order === 'start' ? { users: names } : {}) },
    });
    return after;
  }

  #idleMs(): number {
    return this.#idleSince === undefined ? 0 : this.ports.now() - this.#idleSince;
  }

  #show(status: LocalModelServerStatus, users: readonly LocalModelUser[], plan: LocalModelPlan): void {
    this.#view = {
      state: status.state,
      users: users.map(describeLocalModelUser),
      ...(plan.unloadAt !== undefined && !plan.order ? { unloadAt: plan.unloadAt } : {}),
      waiting: status.waiting,
      restarts: status.restarts,
      ...(status.nextStartAt !== null ? { nextStartAt: status.nextStartAt } : {}),
      ...(status.lastExit !== null ? { lastExit: status.lastExit } : {}),
    };
  }

  /** The model container is not running: nobody can be served, whoever needs the server, until it runs again. */
  #unavailable(
    container: Pick<Extract<OfficeModelContainerView, { state: 'unavailable' }>, 'reason' | 'failures' | 'nextTryAt'>,
    users: readonly LocalModelUser[]
  ): void {
    this.#view = {
      state: 'unavailable',
      users: users.map(describeLocalModelUser),
      waiting: 0,
      restarts: container.failures,
      nextStartAt: container.nextTryAt,
      reason: container.reason,
    };
  }

  #failed(error: unknown): void {
    const message = error instanceof Error ? error.message : String(error);
    if (message !== this.#lastError) this.ports.log(`[local-model] ${message}`);
    this.#lastError = message;
    this.#view = { state: 'unknown', users: [], waiting: 0, restarts: 0, error: message };
  }
}
