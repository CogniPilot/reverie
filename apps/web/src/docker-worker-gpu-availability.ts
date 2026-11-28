/**
 * @fileoverview Whether the deployment's laptop GPU can be attached right now, as this office process has seen it.
 *
 * Every laptop of a deployment with a `workerGpu` profile is given that one GPU by a CDI device request. The
 * container engine refuses to start a container whose CDI device it cannot resolve (the driver failed or was
 * updated, the card is gone, the CDI specification is missing), and refuses to create one whose driver files are
 * gone. No laptop states that it needs the GPU, so a laptop is never kept down for it: after such a refusal the
 * office makes the next laptops without the GPU, and tries the GPU again later.
 *
 * - A refusal (`refused`) withholds the GPU from new laptops until `retryAt`: 15 minutes after the first, doubling
 *   up to 4 hours. After that the next new laptop is given the GPU again, which is the try.
 * - A laptop that runs without the GPU is given it back only by a rebuild between its agent's turns
 *   (employee-supervisor-policy.ts, `gpu-returned`). Such a rebuild is due once a laptop with the GPU has started
 *   since the last refusal (`attached`), or, without that evidence, once `retryAt` has passed; then one laptop at a
 *   time is tried (`claimReturn`), and the others wait for its outcome for at most 30 minutes.
 * - Nothing is remembered across office restarts: a new office process counts every wait from its own start, and
 *   before its first evidence treats the GPU as possibly back only 15 minutes after it started.
 *
 * DATA and a rate limit only. No grant, device choice or laptop identity is held here.
 */

const MINUTE = 60_000;
/** The wait after the first refusal. Each further refusal doubles it. */
export const GPU_RETRY_FIRST_MS = 15 * MINUTE;
/** The longest wait before the GPU is tried again. */
export const GPU_RETRY_LONGEST_MS = 4 * 60 * MINUTE;
/** How long the other laptops wait for the outcome of one laptop's rebuild with the GPU. */
export const GPU_TRIAL_MS = 30 * MINUTE;
const OPERATIONS_KEPT = 64;

/** What the supervisor is told about the GPU of a laptop made without it. */
export interface DockerWorkerGpuView {
  /** A rebuild with the GPU may be tried now. */
  readonly returnDue: boolean;
  /** Why the GPU was last refused, in plain words. */
  readonly reason?: string;
  /** When the GPU is next tried, while it is not due. */
  readonly retryAt?: number;
}

export class DockerWorkerGpuAvailability {
  #state: 'unknown' | 'attached' | 'refused' = 'unknown';
  #refusals = 0;
  #retryAt: number;
  #trialUntil = 0;
  #reason?: string;
  /** Set-up operations whose laptop the engine refused for the GPU, newest last. */
  readonly #operations: string[] = [];

  constructor(private readonly now: () => number = Date.now) {
    this.#retryAt = now() + GPU_RETRY_FIRST_MS;
  }

  /** A laptop made now is given the GPU. */
  forNewLaptop(): boolean {
    return this.#state !== 'refused' || this.now() >= this.#retryAt;
  }

  /** The engine refused a laptop for its GPU. */
  refused(operationId: string, reason: string): void {
    const now = this.now();
    this.#state = 'refused';
    this.#refusals += 1;
    this.#retryAt = now + Math.min(GPU_RETRY_FIRST_MS * 2 ** Math.min(this.#refusals - 1, 16), GPU_RETRY_LONGEST_MS);
    this.#trialUntil = 0;
    this.#reason = reason;
    if (!this.#operations.includes(operationId)) this.#operations.push(operationId);
    if (this.#operations.length > OPERATIONS_KEPT) this.#operations.shift();
  }

  /** A laptop with the GPU started. */
  attached(): void {
    this.#state = 'attached';
    this.#refusals = 0;
    this.#trialUntil = 0;
    this.#reason = undefined;
  }

  /** The engine refused this set-up operation's laptop for its GPU, in this office process. */
  refusedOperation(operationId: string): boolean {
    return this.#operations.includes(operationId);
  }

  /**
   * Why the last attempt to attach the GPU was refused, while no laptop with the GPU has started since; undefined
   * otherwise. A container that requests the same GPU would be refused the same way.
   */
  standingRefusal(): string | undefined {
    return this.#state === 'refused' ? this.#reason : undefined;
  }

  view(): DockerWorkerGpuView {
    const now = this.now(),
      next = Math.max(this.#retryAt, this.#trialUntil);
    const returnDue = this.#state === 'attached' || now >= next;
    return {
      returnDue,
      ...(this.#reason ? { reason: this.#reason } : {}),
      ...(returnDue ? {} : { retryAt: next }),
    };
  }

  /** One laptop's rebuild with the GPU may begin now; the others wait for its outcome. */
  claimReturn(): boolean {
    if (this.#state === 'attached') return true;
    if (!this.view().returnDue) return false;
    this.#trialUntil = this.now() + GPU_TRIAL_MS;
    return true;
  }
}

/**
 * Why the engine refused to start or create a laptop, when the refusal is about its GPU; undefined for any other
 * refusal. Only the engine's own words are read, and only this closed set of phrases is recognized.
 */
export function dockerGpuRefusal(text: string): string | undefined {
  if (/CDI device injection failed|unresolvable CDI devices?|failed to (?:stat|inject) CDI/i.test(text))
    return 'the container engine could not resolve the GPU device (CDI)';
  if (/could not select device driver "[^"]*" with capabilities/i.test(text))
    return 'the container engine has no driver for the GPU device';
  if (/nvidia-container-cli|nvidia-cdi-hook|nvidia-ctk|nvidia-container-runtime-hook/i.test(text))
    return 'the NVIDIA container hook failed';
  if (/error gathering device information while adding custom device "\/dev\/(?:nvidia|dri)/i.test(text))
    return 'a GPU device node is missing on the host';
  return undefined;
}
