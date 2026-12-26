/**
 * @fileoverview Expert templates and hires, as the console's hiring code sees them.
 *
 * `experts.json` is owned by the Rust store (`reverie_store::experts`), which checks the whole
 * state on every read and before every write, seeds a missing file, and publishes under
 * `experts.json.lock`. The Office answers the template, settings and hiring-permission routes
 * from it directly. Hiring, hire requests, retiring and the budget stop are still here, so this
 * file keeps the record types, the request schemas those routes parse with, and `ExpertStore`: a
 * thin adapter that holds no copy of the file. Every read is the state now on disk, and every
 * change replaces exactly the state it read, so neither writer can undo the other's change.
 */
import { createHash } from 'node:crypto';
import { dirname } from 'node:path';
import { z } from 'zod';
import { getCli } from './config/cli-registry/registry.js';
import { nativeOffice, type NativeExpertsProblem } from './owner-auth/native-module.js';

/** Hire records are kept (never trimmed); past this many, a new hire is refused. */
export const MAX_HIRE_RECORDS = 5000;
export const DAY_MS = 24 * 60 * 60 * 1000;

export class ExpertError extends Error {
  constructor(
    message: string,
    readonly status = 400
  ) {
    super(message);
  }
}

/** Patterns of common secrets. A hit refuses the whole value; the text itself is never reported. */
const CREDENTIAL_PATTERNS: RegExp[] = [
  /\bsk-[A-Za-z0-9_-]{16,}/,
  /\bghp_[A-Za-z0-9]{20,}/,
  /\bgithub_pa[t]_[A-Za-z0-9_]{20,}/,
  /\bxox[abprs]-[A-Za-z0-9-]{10,}/,
  /\bAKIA[0-9A-Z]{16}\b/,
  /BEGIN [A-Z ]*PRIVATE KEY/,
  /[A-Za-z0-9_-]{40,}/,
  /:\/\/[^\s/@:]+:[^\s/@]+@/,
];

export function looksLikeCredential(text: string): boolean {
  return CREDENTIAL_PATTERNS.some((p) => p.test(text));
}

/** The dotted path of the first string inside `value` that looks like a credential, if any. */
export function findCredential(value: unknown, path = ''): string | undefined {
  if (typeof value === 'string') return looksLikeCredential(value) ? path || 'value' : undefined;
  if (Array.isArray(value)) {
    for (let i = 0; i < value.length; i++) {
      const hit = findCredential(value[i], `${path}[${i}]`);
      if (hit) return hit;
    }
    return undefined;
  }
  if (value && typeof value === 'object') {
    for (const [key, inner] of Object.entries(value)) {
      const hit = findCredential(inner, path ? `${path}.${key}` : key);
      if (hit) return hit;
    }
  }
  return undefined;
}

export const ModelIdSchema = z
  .string()
  .max(100)
  .regex(/^[a-zA-Z0-9][a-zA-Z0-9._\-[\]/:]*$/, 'Invalid model id');
export const EffortSchema = z.enum(['low', 'medium', 'high', 'xhigh', 'max', 'ultracode']);
export const AccountProfileIdSchema = z.string().regex(/^[a-z0-9][a-z0-9_-]{0,63}$/, 'Invalid account profile id');
export const CliModeSchema = z
  .string()
  .min(1)
  .max(24)
  .refine((mode) => !!getCli(mode), 'Unknown CLI mode');

/** A launch spec the owner keeps: no data directory, self-model or directive list. */
export interface ExpertTemplate {
  id: string;
  name: string;
  icon: string;
  role: string;
  persona: string;
  expertise: string[];
  kind: 'expert' | 'implementer';
  defaults: { mode: string; model?: string; effort?: z.infer<typeof EffortSchema>; accountProfileId?: string };
  rooms: string[];
  createdAt: number;
  updatedAt: number;
}

export interface ExpertSettings {
  /** Session ids (owner-managed) that may hire and retire on the owner's behalf. */
  hireDelegates: string[];
  /** Employee identities; authorization follows only their current session. */
  hireEmployeeDelegates: string[];
  /** Hires in any rolling 24 hours, across every caller. */
  maxHiresPerDay: number;
  /** Hires not yet retired. */
  maxActive: number;
  /** The room each hire and retirement is announced in. */
  noticeRoomId?: string;
  /** A delegate's hire must carry a budget stop. */
  requireBudgetStopForDelegates: boolean;
  /** The only directory (or below it) a delegate may give as `workingDir`; unset refuses delegate hires. */
  delegateWorkingRoot?: string;
  /** Minutes between the budget-stop checkpoint request and the retirement. */
  budgetStopGraceMinutes: number;
}

/** What a hire body sets: stop the hire once this plan's weekly usage reaches `weeklyPercent`. */
export const BudgetStopBodySchema = z
  .object({
    planId: z.string().trim().min(1).max(200),
    weeklyPercent: z.number().min(1).max(100),
  })
  .strict();

export interface BudgetStop extends z.infer<typeof BudgetStopBodySchema> {
  /** When the stop fired (the checkpoint request was sent); the retirement follows after the grace. */
  triggeredAt?: number;
  /** The last "cannot be checked" notice, so it is posted at most once a day per hire. */
  uncheckedNoticeAt?: number;
  /** The last "could not retire" notice, so it is posted at most once an hour per hire. */
  retireFailNoticeAt?: number;
}

/** Launch return is a dispatch acknowledgement, never proof of readiness or current presence. */
export type ExpertStartup =
  | { phase: 'legacy' }
  | {
      phase: 'prepared' | 'issued' | 'launch-returned' | 'recovery-required' | 'not-issued';
      sessionGeneration: number;
    };

export interface ExpertHire {
  id: string;
  templateId: string;
  sessionId: string;
  employeeId: string;
  /** Canonical company scope at hire time. Missing legacy values stay unscoped. */
  owner?: string;
  /** 'owner' or 'agent:<session id>'. */
  by: string;
  reason: string;
  hiredAt: number;
  status: 'active' | 'retired';
  retiredAt?: number;
  retiredBy?: string;
  retireReason?: string;
  budgetStop?: BudgetStop;
  /** Set when the owner hired by approving a delegate's request. */
  requestId?: string;
  startup: ExpertStartup;
  notice?: 'unconfirmed' | 'posted';
  audit?: 'unconfirmed' | 'recorded';
}

/** The binding a hire request holds on its template: every field, so a same-millisecond edit is a different template. */
export function templateDigest(template: ExpertTemplate): string {
  return createHash('sha256').update(JSON.stringify(template)).digest('hex');
}

export const MAX_HIRE_REQUESTS = 500;
/** Open requests one delegate may have waiting at once. */
export const MAX_PENDING_HIRE_REQUESTS = 5;

/**
 * What a delegate asks the owner to hire: the hire body (as the owner would send it, harness and account included)
 * plus optional identity overrides. Nothing in it takes effect until the owner approves it.
 */
export const HireRequestFieldsSchema = z.object({
  workingDir: z
    .string()
    .min(1)
    .max(4096)
    .refine((p) => p.startsWith('/'), 'workingDir is an absolute path'),
  mode: CliModeSchema.optional(),
  model: ModelIdSchema.optional(),
  effort: EffortSchema.optional(),
  accountProfileId: AccountProfileIdSchema.optional(),
  reason: z.string().trim().min(3).max(500),
  budgetStop: BudgetStopBodySchema.optional(),
  name: z
    .string()
    .trim()
    .min(1)
    .max(100)
    .refine((s) => !/[\p{Cc}\u2028\u2029]/u.test(s), 'A name is one line of text')
    .optional(),
  position: z.string().trim().min(1).max(100).optional(),
  reportsTo: z.string().trim().min(1).max(100).optional(),
  rooms: z.array(z.string().trim().min(1).max(100)).max(20).optional(),
});
export type HireRequestFields = z.infer<typeof HireRequestFieldsSchema>;

/** A creation attempt may have no returned SID. Only session-bound carries the genuine returned SID. */
export type HireReservation =
  | { phase: 'creation-issued'; at: number }
  | { phase: 'session-bound'; at: number; sessionId: string };

export interface ExpertHireRequest {
  id: string;
  /** Canonical owner at request time; missing legacy scope remains unscoped. */
  owner?: string;
  templateId: string;
  /** sha256 of the whole template as it stood at the request; the hire refuses any other template, at every step. */
  templateSha256: string;
  fields: HireRequestFields;
  /** 'agent:<session id>'. */
  requestedBy: string;
  requestedAt: number;
  /** `approving` is held while the owner's hire runs, so a second approval cannot start another. */
  status: 'pending' | 'approving' | 'approved' | 'declined' | 'withdrawn';
  decidedAt?: number;
  decidedBy?: string;
  note?: string;
  hireId?: string;
  reservation?: HireReservation;
}

/** The whole of `experts.json` as the Rust store checked it (a version 1 file is read as version 2). */
export interface ExpertState {
  version: 2;
  templates: ExpertTemplate[];
  settings: ExpertSettings;
  hires: ExpertHire[];
  hireRequests: ExpertHireRequest[];
}

/** An approval with an unresolved canonical-creation result keeps a capacity reservation across restarts. */
export function expertHireUsage(
  state: ExpertState,
  at: number,
  excludeHireId?: string,
  excludeRequestId?: string
): { recent: number; active: number } {
  const reserved = state.hireRequests.filter(
    (request) =>
      request.id !== excludeRequestId &&
      request.status === 'approving' &&
      request.reservation &&
      !state.hires.some((hire) => hire.id === request.hireId || hire.requestId === request.id)
  );
  return {
    recent:
      state.hires.filter((hire) => hire.id !== excludeHireId && hire.hiredAt > at - DAY_MS).length +
      reserved.filter((request) => request.reservation!.at > at - DAY_MS).length,
    active:
      state.hires.filter((hire) => hire.id !== excludeHireId && hire.status === 'active').length + reserved.length,
  };
}

/** How often a change is repeated on a fresh read when the Office changed the file in between. */
const MAX_REPLACE_ATTEMPTS = 8;

function refused(problem: NativeExpertsProblem | null | undefined): ExpertError {
  return new ExpertError(problem?.message ?? 'Experts are unavailable', problem?.status ?? 503);
}

/**
 * The hiring code's view of `experts.json` through the Rust store. It keeps no copy: `snapshot()`
 * reads the checked state now on disk, and `update()` reads, changes that copy and replaces the
 * file only if it still holds what was read, repeating on a fresh read otherwise. A damaged file is
 * reported (503) and never overwritten. The Rust store applies the schema and the retained-hire
 * rules to every write.
 */
export class ExpertStore {
  /**
   * A write of this process may or may not have reached the disk. The hiring code decides from
   * this flag whether a failed step may be offered again, so it holds for the life of the process,
   * as it always did.
   */
  private writeUncertain = false;
  /** The state a running change read; what `snapshot()` shows until that change is decided. */
  private held: ExpertState | undefined;

  get storageUncertain(): boolean {
    return this.writeUncertain;
  }

  assertWritable(): void {
    if (this.writeUncertain)
      throw new ExpertError(
        'Hiring storage has an unconfirmed write; reload it through a fresh console process before changing hires',
        503
      );
  }

  constructor(
    readonly file: string,
    private readonly seedDir?: string,
    private readonly now: () => number = Date.now
  ) {}

  private read(): { state: ExpertState; text: string } {
    const { state, problem } = nativeOffice().officeExpertsRead(dirname(this.file), this.seedDir, this.now());
    if (problem || typeof state !== 'string') throw refused(problem);
    return { state: JSON.parse(state) as ExpertState, text: state };
  }

  /** Read the file now (seeding a missing one). Throws 503 on a damaged file. */
  async load(): Promise<void> {
    this.read();
  }

  snapshot(): ExpertState {
    return this.held ? structuredClone(this.held) : this.read().state;
  }

  /**
   * Change the state on disk. `mutate` and `validateAuthority` run with no await before the
   * replacement, so the authority checked is the authority published under. An unconfirmed write
   * fences every later write of this process.
   */
  async update<T>(mutate: (state: ExpertState) => T, validateAuthority: () => void = () => {}): Promise<T> {
    this.assertWritable();
    for (let attempt = 0; attempt < MAX_REPLACE_ATTEMPTS; attempt++) {
      const { state, text } = this.read();
      let result: T;
      let next: string;
      this.held = state;
      try {
        validateAuthority();
        const draft = structuredClone(state);
        result = mutate(draft);
        validateAuthority();
        next = JSON.stringify(draft);
      } finally {
        this.held = undefined;
      }
      const { replaced, problem } = nativeOffice().officeExpertsReplace(
        dirname(this.file), this.seedDir, this.now(), text, next
      );
      if (problem) {
        if (problem.uncertain) this.writeUncertain = true;
        throw refused(problem);
      }
      if (replaced) return structuredClone(result);
    }
    throw new ExpertError('Experts kept changing while this change was saved (nothing was changed); try again', 503);
  }
}

export interface SessionLaunch {
  workingDir: string;
  mode: string;
  name: string;
  icon: string;
  model?: string;
  effort?: string;
  accountProfileId?: string;
}

/**
 * The `POST /api/sessions` body for a launch. A Claude model is the top-level `model`; a CLI that
 * takes `--model` gets it in its own config object, as the session route reads it; a CLI with no
 * model is refused rather than silently dropping one.
 */
export function sessionCreateBody(launch: SessionLaunch): Record<string, unknown> {
  const body: Record<string, unknown> = {
    workingDir: launch.workingDir,
    mode: launch.mode,
    name: launch.name,
    icon: launch.icon,
  };
  if (launch.accountProfileId) body.subscriptionProfileId = launch.accountProfileId;
  if (launch.effort) body.effort = launch.effort;
  if (launch.model) {
    const entry = getCli(launch.mode);
    const source = entry?.capabilities.model;
    const field = entry?.launch.legacyConfigField;
    if (source?.source === 'claude-settings-file') body.model = launch.model;
    else if (source?.source === 'flag' && field) body[field] = { [source.param ?? 'model']: launch.model };
    else throw new ExpertError(`The ${launch.mode} CLI takes no model setting here`);
  }
  return body;
}
