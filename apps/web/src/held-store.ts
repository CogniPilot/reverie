/**
 * @fileoverview An optional store whose file could not be loaded holds only its own feature.
 *
 * A store's file can fail to load for many reasons: bad JSON, an empty file, an unknown version, a folder in its
 * place, an input/output error. None of them may stop the office from starting. The store then keeps the file
 * exactly as it is (it never writes over what it could not read), its feature answers 503 with the reason, the
 * owner's status lists it (`heldStores()`, shown in GET /api/status), and the load is tried again on a timer,
 * with backoff, until it succeeds. On the first successful load the feature works again by itself.
 */
import type { FastifyInstance, FastifyRequest } from 'fastify';

/** One held store, as the owner's status shows it. */
export interface HeldStoreStatus {
  /** The store's file name under the data folder. */
  readonly store: string;
  /** What its feature is, in plain words. */
  readonly feature: string;
  readonly reason: string;
  /** When the hold began and when its load is tried next (epoch ms). */
  readonly since: number;
  readonly nextTryAt: number;
  readonly failures: number;
}

/** Thrown by a held store's write: nothing is written over a file that could not be read. */
export class StoreHeldError extends Error {
  readonly code = 'STORE_HELD';
  readonly statusCode = 503;
  constructor(readonly status: HeldStoreStatus) {
    super(heldSentence(status));
    this.name = 'StoreHeldError';
  }
}

function heldSentence(status: HeldStoreStatus): string {
  return (
    `held: ${status.feature} is unavailable because ${status.store} could not be loaded (${status.reason}); ` +
    `the file is kept as it is and loading is tried again at ${new Date(status.nextTryAt).toISOString()}`
  );
}

const FIRST_RETRY_MS = 30_000;
const MAX_RETRY_MS = 10 * 60_000;
const MAX_REASON = 300;

export interface StoreHoldOptions {
  now?: () => number;
  firstRetryMs?: number;
  maxRetryMs?: number;
  log?: (line: string) => void;
}

const live = new Set<StoreHold>();

/** Every store that is held now, for the owner's status. */
export function heldStores(): HeldStoreStatus[] {
  return [...live].flatMap((hold) => (hold.status ? [hold.status] : []));
}

/**
 * What a user who is not an admin is shown of the held stores: only which features are held. The file, the reason
 * (error text and paths) and the retry times are the owner's.
 */
export function heldFeatures(stores: readonly HeldStoreStatus[]): Array<{ readonly feature: string }> {
  return [...new Set(stores.map((status) => status.feature))].map((feature) => ({ feature }));
}

function reasonOf(error: unknown): string {
  const text = error instanceof Error ? error.message : String(error);
  // eslint-disable-next-line no-control-regex
  const line = text.replace(/[\u0000-\u001f\u007f]+/g, ' ').trim() || 'unknown error';
  return line.length > MAX_REASON ? line.slice(0, MAX_REASON - 1) + '…' : line;
}

/**
 * The load of one optional store. `load` reads the file into the store and throws when it cannot; it must take
 * nothing into memory from a load that fails. `attempt` never throws.
 */
export class StoreHold {
  #status: HeldStoreStatus | undefined;
  #timer: ReturnType<typeof setTimeout> | undefined;
  #delayMs = 0;
  #stopped = false;
  readonly #now: () => number;
  readonly #log: (line: string) => void;

  constructor(
    readonly store: string,
    readonly feature: string,
    private readonly load: () => void | Promise<void>,
    private readonly options: StoreHoldOptions = {}
  ) {
    this.#now = options.now ?? Date.now;
    this.#log = options.log ?? ((line) => console.error(line));
  }

  /** Undefined while the store is loaded. */
  get status(): HeldStoreStatus | undefined {
    return this.#status;
  }

  /** Throws `StoreHeldError` while the store is held. Every write of the store calls it first. */
  assertLoaded(): void {
    if (this.#status) throw new StoreHeldError(this.#status);
  }

  /** Load now. True when the store is loaded; false when it is held and a retry is scheduled. */
  async attempt(): Promise<boolean> {
    try {
      await this.load();
    } catch (error) {
      this.#held(error);
      return false;
    }
    if (this.#status) this.#log(`[held-store] ${this.store} loaded again; ${this.feature} works again`);
    this.#status = undefined;
    this.#delayMs = 0;
    live.delete(this);
    return true;
  }

  stop(): void {
    this.#stopped = true;
    if (this.#timer) clearTimeout(this.#timer);
    this.#timer = undefined;
    live.delete(this);
  }

  #held(error: unknown): void {
    const first = this.options.firstRetryMs ?? FIRST_RETRY_MS;
    this.#delayMs = Math.min(this.options.maxRetryMs ?? MAX_RETRY_MS, this.#delayMs ? this.#delayMs * 2 : first);
    const now = this.#now();
    const before = this.#status;
    this.#status = Object.freeze({
      store: this.store,
      feature: this.feature,
      reason: reasonOf(error),
      since: before?.since ?? now,
      nextTryAt: now + this.#delayMs,
      failures: (before?.failures ?? 0) + 1,
    });
    if (!before || before.reason !== this.#status.reason) this.#log(`[held-store] ${heldSentence(this.#status)}`);
    if (this.#stopped) return;
    live.add(this);
    if (this.#timer) clearTimeout(this.#timer);
    this.#timer = setTimeout(() => {
      this.#timer = undefined;
      void this.attempt();
    }, this.#delayMs);
    this.#timer.unref?.();
  }
}

/**
 * While `hold` is held, every request whose path starts with one of `prefixes` is answered 503. `admin` says whether
 * the caller is the owner or an admin: only they are told the file, the reason and the retry times; anyone else, a
 * guest or a pairing peer included, is told only which feature is held.
 */
export function guardHeldRoutes(
  app: FastifyInstance,
  hold: StoreHold,
  prefixes: readonly string[],
  admin: (request: FastifyRequest) => boolean
): void {
  app.addHook('onRequest', async (request, reply) => {
    const status = hold.status;
    if (!status) return;
    const path = request.url.split('?')[0];
    if (!prefixes.some((prefix) => path === prefix || path.startsWith(prefix + '/'))) return;
    reply.code(503).header('Cache-Control', 'no-store');
    if (!isAdmin(admin, request))
      return reply.send({
        success: false,
        code: 'STORE_HELD',
        error: `held: ${status.feature} is unavailable for now and is tried again by itself`,
        held: heldFeatures([status])[0],
      });
    return reply.send({ success: false, code: 'STORE_HELD', error: heldSentence(status), held: status });
  });
}

/** A predicate that throws answers no. */
function isAdmin(admin: (request: FastifyRequest) => boolean, request: FastifyRequest): boolean {
  try {
    return admin(request) === true;
  } catch {
    return false;
  }
}
