/**
 * The durable record of a newly hired employee's first laptop: one private append-only file beside the company store
 * (`docker-first-laptop.jsonl`), in the custody every Docker box journal shares (docker-private-journal.ts).
 *
 * The hire writes the request, keyed by the session it made for the employee, before the employee is published. A
 * request whose session never became an employee is never acted on. An employee with no laptop of their own on
 * record, and no such request, is not given a first laptop: this record is what says that the employee was hired
 * into the laptop runtime and has never had a laptop anywhere.
 *
 * One operation then moves through three steps, each written before its effect: the plan (where the private home
 * is, the layout and the sign-in routing, all derived once and never changed), the intent to create the source
 * laptop (its name, image and network), and the source that was created. An operation whose source the Engine
 * positively lists as gone, or that was made for an image the office no longer accepts, is followed by one new
 * operation with the same plan; nothing else is ever replaced. A line is DATA: it approves no limit and grants no
 * Engine, launch or provider authority.
 */
import { randomUUID } from 'node:crypto';
import { isDeepStrictEqual } from 'node:util';
import { z } from 'zod';
import { withCanonicalStateLock } from './canonical-state-lock.js';
import { DockerEmployeeContinuationError } from './docker-employee-continuation.js';
import {
  DockerLaptopTemplate,
  DockerReprovisionAccount,
  DockerReprovisionSourceCursor,
} from './docker-absent-reprovision-data.js';
import {
  appendDockerPrivateJournal,
  readDockerPrivateJournal,
  type DockerPrivateJournalRefusals,
} from './docker-private-journal.js';

const uuid = z
  .string()
  .uuid()
  .refine((value) => value === value.toLowerCase());
const digest = z.string().regex(/^[a-f0-9]{64}$/);
const hostPath = z
  .string()
  .min(2)
  .max(4096)
  .refine(
    (value) =>
      value.startsWith('/') &&
      !value.endsWith('/') &&
      !value.includes('//') &&
      !value.split('/').some((part) => part === '..' || part === '.'),
    'Absolute normalized host path required'
  );

/** Derived once, from what the owner approved for the other laptops of the office, and never changed. */
export const DockerFirstLaptopPlan = z
  .object({
    employeeId: uuid,
    sessionGeneration: z.number().int().positive().safe(),
    /** `<stateRoot>/employees/<employeeId>/home` is the private home, `<stateRoot>/nix` the shared store. */
    stateRoot: hostPath,
    template: DockerLaptopTemplate,
    account: DockerReprovisionAccount,
  })
  .strict();
export type DockerFirstLaptopPlan = z.infer<typeof DockerFirstLaptopPlan>;

export const DockerFirstLaptopEntry = z
  .object({
    version: z.literal(1),
    purpose: z.literal('docker-first-laptop-v1'),
    boxId: digest,
    operationId: uuid,
    /** The operation this one follows, after its source was gone or outdated. */
    previous: uuid.optional(),
    sessionId: uuid,
    owner: z.string().max(200).optional(),
    requestedAt: z.number().int().nonnegative().safe(),
    plan: DockerFirstLaptopPlan.optional(),
    source: DockerReprovisionSourceCursor,
  })
  .strict()
  .refine((entry) => entry.source.phase === 'pending' || entry.plan !== undefined, 'A source needs its plan first')
  .refine((entry) => entry.previous !== entry.operationId, 'An operation cannot follow itself');
export type DockerFirstLaptopEntry = z.infer<typeof DockerFirstLaptopEntry>;

function refuse(code: string): never {
  throw new DockerEmployeeContinuationError(code);
}
const refusals: DockerPrivateJournalRefusals = {
  unconfirmed: () => refuse('DOCKER_FIRST_LAPTOP_JOURNAL_UNCONFIRMED'),
  full: () => refuse('DOCKER_FIRST_LAPTOP_JOURNAL_FULL'),
};

const ORDER = { pending: 0, issued: 1, created: 2 } as const;

/** One step of one operation: its fixed fields kept, the plan written once, the source one step further. */
export function allowedFirstLaptopTransition(before: DockerFirstLaptopEntry, next: DockerFirstLaptopEntry): boolean {
  const fixed = (entry: DockerFirstLaptopEntry) => ({ ...entry, plan: undefined, source: undefined });
  if (!isDeepStrictEqual(fixed(before), fixed(next))) return false;
  if (before.plan && !isDeepStrictEqual(before.plan, next.plan)) return false;
  const a = before.source,
    b = next.source;
  if (ORDER[b.phase] < ORDER[a.phase] || ORDER[b.phase] > ORDER[a.phase] + 1) return false;
  if (a.phase === 'created') return isDeepStrictEqual(a, b);
  if (a.phase === 'issued') {
    const intent = (value: typeof a | typeof b) => ({ ...value, phase: undefined, containerId: undefined });
    return isDeepStrictEqual(intent(a), intent(b));
  }
  return !!next.plan || b.phase === 'pending';
}

export class DockerFirstLaptopJournal {
  #turns: Promise<unknown> = Promise.resolve();
  constructor(
    private readonly path: string,
    private readonly boxId: string,
    private readonly now: () => number = Date.now
  ) {
    digest.parse(boxId);
  }

  /** Every line of this box, oldest first. */
  #entries(): DockerFirstLaptopEntry[] {
    return readDockerPrivateJournal(this.path, refusals, { emptyAllowed: true })
      .map((line) => DockerFirstLaptopEntry.parse(JSON.parse(line)))
      .filter((value) => value.boxId === this.boxId);
  }

  /** The newest state of the newest operation for this session, if the hire asked for one. */
  entry(sessionId: string): DockerFirstLaptopEntry | undefined {
    return this.#entries()
      .filter((value) => value.sessionId === sessionId)
      .at(-1);
  }

  /** The newest state of every session's newest operation that has a plan: every hire the office has begun to make
   * a laptop for, and so may have made an office network for. */
  planned(): DockerFirstLaptopEntry[] {
    const newest = new Map<string, DockerFirstLaptopEntry>();
    for (const entry of this.#entries()) newest.set(entry.sessionId, entry);
    return [...newest.values()].filter((entry) => entry.plan !== undefined);
  }

  #append(next: DockerFirstLaptopEntry): DockerFirstLaptopEntry {
    const parsed = DockerFirstLaptopEntry.parse(next);
    appendDockerPrivateJournal(this.path, JSON.stringify(parsed) + '\n', refusals);
    return parsed;
  }

  /** Serialized with every other writer of this journal in this office, and with other processes by the lock. */
  #turn<T>(current: () => void, work: () => T): Promise<T> {
    const locked = () =>
      withCanonicalStateLock(this.path, async () => {
        current();
        return work();
      });
    const turn = this.#turns.then(locked, locked);
    this.#turns = turn.catch(() => undefined);
    return turn;
  }

  /** The hire's request for the session it made. Asking again for the same session changes nothing. */
  request(sessionId: string, owner: string | undefined, current: () => void): Promise<DockerFirstLaptopEntry> {
    uuid.parse(sessionId);
    return this.#turn(
      current,
      () =>
        this.entry(sessionId) ??
        this.#append({
          version: 1,
          purpose: 'docker-first-laptop-v1',
          boxId: this.boxId,
          operationId: randomUUID(),
          sessionId,
          ...(owner !== undefined ? { owner } : {}),
          requestedAt: this.now(),
          source: { phase: 'pending' },
        })
    );
  }

  /** One step of the newest operation. `before` must still be what is on record. */
  advance(
    before: DockerFirstLaptopEntry,
    next: DockerFirstLaptopEntry,
    current: () => void
  ): Promise<DockerFirstLaptopEntry> {
    return this.#turn(current, () => {
      if (!isDeepStrictEqual(this.entry(before.sessionId), before) || !allowedFirstLaptopTransition(before, next))
        refuse('DOCKER_FIRST_LAPTOP_JOURNAL_CHANGED');
      return this.#append(next);
    });
  }

  /** A new operation with the same plan, after the source of `before` was positively gone or outdated. */
  follow(before: DockerFirstLaptopEntry, current: () => void): Promise<DockerFirstLaptopEntry> {
    return this.#turn(current, () => {
      if (!isDeepStrictEqual(this.entry(before.sessionId), before) || before.source.phase !== 'created' || !before.plan)
        refuse('DOCKER_FIRST_LAPTOP_JOURNAL_CHANGED');
      return this.#append({
        ...before,
        operationId: randomUUID(),
        previous: before.operationId,
        source: { phase: 'pending' },
      });
    });
  }
}
