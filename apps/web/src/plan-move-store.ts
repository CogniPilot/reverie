import { DOCKER_REFUSAL_CODE_MAX, dockerRefusalCode } from './docker-refusal-code.js';
import { requireDockerPlanDisjointReservation } from './docker-plan-disjoint-generation.js';
import type { DockerEmployeePlanReplacementWorkRecord } from './docker-employee-continuation-data.js';
import { DockerPlanMoveJournalState } from './docker-plan-move-data.js';
import { dockerContinuationDigest } from './docker-employee-continuation.js';
import { withPlanMoveFileLock } from './canonical-state-lock.js';
import { z } from 'zod';
import type { PlanMoveRecord } from './plan-move.js';
import { canSettleRestoredPlanSource } from './plan-move-docker.js';
import {
  nativeOffice,
  type NativePlanMoveActivity,
  type NativePlanMoveCapacity,
  type NativePlanMoveJournalDraft,
  type NativePlanMoveJournalLock,
  type NativePlanMoveJournalRevision,
  type NativePlanMoveRetentionObservation,
} from './owner-auth/native-module.js';

/** Explicit terminal closure of a native move whose recorded containers the
 * Engine positively reported absent. History only; never a retry grant. */
export const DockerPlanMoveAbsentAbandonment = z
  .object({
    version: z.literal(1),
    reason: z.literal('recorded-containers-absent'),
    operationId: z
      .string()
      .uuid()
      .regex(/^[0-9a-f-]+$/),
    at: z.number().int().nonnegative().safe(),
  })
  .strict();
const containerId = z.string().regex(/^[a-f0-9]{64}$/);
/** Explicit terminal closure by the signed-in owner of a move held for
 * recovery. The containers its own journal named are kept as DATA for the
 * owner's laptop rebuild, which must still prove each one belongs to the
 * employee before it discards it. Never a retry, stop or removal grant. */
export const DockerPlanMoveOwnerAbandonment = z
  .object({
    version: z.literal(1),
    reason: z.literal('owner-abandoned'),
    at: z.number().int().nonnegative().safe(),
    containers: z
      .object({
        /** The laptop the move started from. */
        source: containerId,
        /** The candidate laptop the move created for the new plan, if any. */
        target: containerId.optional(),
        /** The read-only holder of the stopped source, if one was created. */
        sourceHolder: containerId.optional(),
        /** Per-operation helpers of the candidate; never the shared pool's. */
        helpers: z
          .array(z.object({ role: z.enum(['storage-holder', 'leaf-helper', 'identity-helper']), containerId }).strict())
          .max(8),
      })
      .strict(),
  })
  .strict();
export type DockerPlanMoveOwnerAbandonment = z.infer<typeof DockerPlanMoveOwnerAbandonment>;
export const DockerPlanMoveAbandonment = z.discriminatedUnion('reason', [
  DockerPlanMoveAbsentAbandonment,
  DockerPlanMoveOwnerAbandonment,
]);
export type DockerPlanMoveAbandonment = z.infer<typeof DockerPlanMoveAbandonment>;
/** Containers one move's private journal names as its own. Shared pool tasks
 * (the anchor and its helper) belong to every laptop and are left out. */
export function dockerPlanMoveContainers(
  state: Readonly<DockerPlanMoveJournalState>
): DockerPlanMoveOwnerAbandonment['containers'] {
  return JSON.parse(nativeOffice().officePlanMoveContainers(JSON.stringify(state)));
}

type DockerMoveStatus = { phase: PlanMoveRecord['phase']; error?: string; errorCode?: string };
type DockerJournalEdit =
  | { kind: 'phase'; status: DockerMoveStatus }
  | { kind: 'publish'; next: DockerPlanMoveJournalState }
  | { kind: 'claim'; epoch: string }
  | { kind: 'restore'; init: NonNullable<PlanMoveRecord['restoredSource']> }
  | { kind: 'abandon-absent'; abandonment: z.infer<typeof DockerPlanMoveAbsentAbandonment> }
  | { kind: 'abandon-owner'; at: number; note?: string };
const RecordSchema = z
  .object({
    dockerAbandonment: DockerPlanMoveAbandonment.optional(),
    dockerReplacement: DockerPlanMoveJournalState.optional(),
    dockerSettlementBudget: z
      .object({
        version: z.literal(1),
        purpose: z.literal('docker-plan-settlement-budget-v1'),
        maxRecordBytes: z
          .number()
          .int()
          .positive()
          .safe()
          .max(8 * 1024 * 1024),
      })
      .strict()
      .optional(),
    id: z.string().min(1).max(100),
    owner: z.string().max(200).optional(),
    employeeId: z.string().min(1).max(100),
    name: z.string().max(100),
    oldSession: z.string().min(1).max(100),
    newSession: z.string().min(1).max(100).optional(),
    fromAccount: z.string().min(1).max(100),
    toAccount: z.string().min(1).max(100),
    phase: z.enum([
      'waiting',
      'creating',
      'starting',
      'checking',
      'stopping',
      'completed',
      'failed',
      'recovery-required',
    ]),
    at: z.number().finite().nonnegative(),
    sourceStopRequested: z.boolean().optional(),
    sourceCleanupVerified: z.boolean().optional(),
    restoredSource: z
      .object({
        pid: z.number().int().positive().max(2147483647),
        startTicks: z.string().regex(/^[1-9][0-9]{0,19}$/),
      })
      .strict()
      .optional(),
    recoveryAction: z.literal('adopt-existing').optional(),
    recoveredAt: z.number().finite().nonnegative().optional(),
    error: z.string().max(4000).optional(),
    errorCode: z.string().max(DOCKER_REFUSAL_CODE_MAX).regex(dockerRefusalCode).optional(),
    requestDigest: z
      .string()
      .regex(/^[a-f0-9]{64}$/)
      .optional(),
    purpose: z.literal('runtime-refresh').optional(),
    runtimeDigest: z
      .string()
      .regex(/^[a-f0-9]{64}$/)
      .optional(),
    resourceIntent: z
      .object({
        operationId: z
          .string()
          .uuid()
          .regex(/^[0-9a-f-]+$/),
        reservationId: z
          .string()
          .uuid()
          .regex(/^[0-9a-f-]+$/),
        profileVersion: z
          .string()
          .regex(/^(?:0|[1-9][0-9]{0,19})$/)
          .refine((value) => /^(?:0|[1-9][0-9]{0,19})$/.test(value) && BigInt(value) <= 18446744073709551615n),
        profileDigest: z.string().regex(/^[a-f0-9]{64}$/),
        previewDigest: z.string().regex(/^[a-f0-9]{64}$/),
      })
      .strict()
      .optional(),
    resourceOwnerScope: z
      .string()
      .regex(/^[a-f0-9]{64}$/)
      .optional(),
    resourcePhase: z.enum(['reserved', 'preparing', 'prepared', 'verifying', 'verified']).optional(),
  })
  .strict()
  .superRefine((record, context) => {
    const docker = record.dockerReplacement;
    if (record.dockerSettlementBudget && !docker)
      context.addIssue({ code: 'custom', message: 'Native settlement reserve requires its original Docker journal' });
    if (
      docker &&
      (!Number.isSafeInteger(record.at) ||
        (record.recoveredAt !== undefined && !Number.isSafeInteger(record.recoveredAt)))
    )
      context.addIssue({ code: 'custom', message: 'Native timestamps require safe integers' });
    if (
      docker &&
      (record.resourceIntent ||
        record.purpose ||
        docker.seed.moveId !== record.id ||
        docker.seed.source.record.employeeId !== record.employeeId ||
        docker.seed.source.record.owner !== record.owner ||
        docker.seed.source.binding.sessionId !== record.oldSession ||
        docker.seed.target.accountId !== record.toAccount ||
        docker.seed.requestDigest !== record.requestDigest ||
        record.newSession !== docker.seed.target.sessionId)
    )
      context.addIssue({ code: 'custom', message: 'Docker plan journal must bind its original request and target' });
    if (
      record.restoredSource &&
      (!docker || record.phase !== 'failed' || !canSettleRestoredPlanSource(docker, record.restoredSource))
    )
      context.addIssue({ code: 'custom', message: 'Restored source settlement requires an untouched target' });
    if (record.dockerAbandonment && (!docker || record.phase !== 'failed' || record.restoredSource))
      context.addIssue({ code: 'custom', message: 'Abandonment closes only its original failed Docker journal' });
    if (
      docker &&
      record.phase === 'failed' &&
      !record.restoredSource &&
      !record.dockerAbandonment &&
      (docker.sourceStop || docker.work || docker.paidDispatch)
    )
      context.addIssue({ code: 'custom', message: 'Issued Docker plan work retains recovery' });
    if (
      docker &&
      record.phase === 'completed' &&
      (docker.sourceStop?.phase !== 'closed' ||
        !docker.paidDispatch ||
        docker.companyPublication?.phase !== 'published' ||
        docker.handoff?.phase !== 'submitted' ||
        docker.work?.phase !== 'ready')
    )
      context.addIssue({
        code: 'custom',
        message: 'Docker plan completion requires its native target and published handoff',
      });

    if (
      record.purpose === 'runtime-refresh'
        ? record.fromAccount !== record.toAccount || !record.runtimeDigest
        : record.runtimeDigest !== undefined
    )
      context.addIssue({ code: 'custom', message: 'A refresh journal must bind its unchanged account and runtime' });
    if (record.resourceIntent ? record.purpose !== 'runtime-refresh' : record.resourcePhase !== undefined)
      context.addIssue({ code: 'custom', message: 'Resource state requires its same-account refresh intent' });
    if (record.resourceOwnerScope !== undefined && !record.resourceIntent)
      context.addIssue({ code: 'custom', message: 'A private resource owner scope requires resource intent' });
    if (record.resourceIntent && !record.owner && !record.resourceOwnerScope)
      context.addIssue({ code: 'custom', message: 'Resource intent requires its explicit owner scope' });
    if (record.resourceIntent && record.phase === 'failed')
      context.addIssue({
        code: 'custom',
        message: 'Resource failures retain recovery until their separate actor reconciles them',
      });
    if (record.resourcePhase !== undefined && !record.newSession)
      context.addIssue({ code: 'custom', message: 'Resource preparation requires the durable candidate SID' });
    if (record.resourceIntent && record.phase === 'completed' && record.resourcePhase !== 'verified')
      context.addIssue({ code: 'custom', message: 'Resource completion requires verified replacement evidence' });
    if (record.sourceCleanupVerified && (!record.sourceStopRequested || !record.newSession))
      context.addIssue({
        code: 'custom',
        message: 'Source cleanup proof requires its stopped-source candidate binding',
      });
    if (
      (record.recoveryAction !== undefined || record.recoveredAt !== undefined) &&
      (!['completed', 'recovery-required'].includes(record.phase) ||
        record.recoveryAction !== 'adopt-existing' ||
        record.recoveredAt === undefined ||
        !record.sourceCleanupVerified)
    )
      context.addIssue({
        code: 'custom',
        message: 'Recovery completion requires verified cleanup and its terminal receipt',
      });
  });
const JournalSchema = z
  .array(RecordSchema)
  .max(100)
  .superRefine((records, context) => {
    if (new Set(records.map((record) => record.id)).size !== records.length)
      context.addIssue({ code: 'custom', message: 'Duplicate move identifiers' });
  });

type ResourceAttemptRecord = {
  operationId: string;
  employeeId: string;
  owner: string | null;
  phase: 'preparing' | 'dispatching' | 'not-started';
};

export interface DockerPlanMoveNotIssuedReceipt {
  readonly version: 1;
  readonly purpose: 'docker-plan-move-not-issued-v1';
  readonly code: 'CAPACITY';
  readonly action: 'begin';
  readonly publication: 'not-issued';
  readonly id: string;
  readonly employeeId: string;
  readonly sessionId: string;
  readonly sessionGeneration: number;
  readonly toAccount: string;
  readonly requestDigest: string;
}
const notIssued = new WeakMap<object, DockerPlanMoveNotIssuedReceipt>();
class SettlementCapacityLimit extends Error {
  constructor() {
    super('Plan move settlement capacity is unavailable');
  }
}
class NativeMoveNotIssued extends Error {
  constructor(record: PlanMoveRecord) {
    super('Plan move settlement capacity is unavailable; no move was published');
    const receipt: DockerPlanMoveNotIssuedReceipt = {
      version: 1,
      purpose: 'docker-plan-move-not-issued-v1',
      code: 'CAPACITY',
      action: 'begin',
      publication: 'not-issued',
      id: record.id,
      employeeId: record.employeeId,
      sessionId: record.oldSession,
      sessionGeneration: record.dockerReplacement!.seed.source.binding.sessionGeneration,
      toAccount: record.toAccount,
      requestDigest: record.requestDigest!,
    };
    notIssued.set(this, Object.freeze(receipt));
    Object.freeze(this);
  }
}
/** Origin-only: never inspect arbitrary status/message/cause/JSON fields. */
export function dockerPlanMoveNotIssuedOf(error: unknown): DockerPlanMoveNotIssuedReceipt | undefined {
  return error && typeof error === 'object' && notIssued.has(error)
    ? structuredClone(notIssued.get(error)!)
    : undefined;
}
export class PlanMoveStore {
  private chain: Promise<void> = Promise.resolve();
  private capacity?: NativePlanMoveCapacity;
  private journalObservation?: InstanceType<ReturnType<typeof nativeOffice>['OfficePlanMoveJournal']>;
  /** Finished records this process moved to the history file. */
  private readonly archived = new Set<string>();

  constructor(readonly file: string) {}

  /** Private live actor inspection only. Unlike load(), this does not turn a
   * current completed record into restart recovery. It grants no execution or
   * native completion authority; the caller must retain its current binding.
   */
  async resourceRecord(id: string): Promise<Readonly<PlanMoveRecord>> {
    await this.chain;
    const bytes = await nativeOffice().officeReadPlanMoveJournal(this.file);
    if (!bytes) throw new Error('Current private resource move is unavailable');
    const text = new TextDecoder('utf-8', { fatal: true }).decode(bytes);
    const decoded: unknown = JSON.parse(text);
    if (JSON.stringify(decoded) !== text) throw new Error('Noncanonical private move journal');
    const matches = JournalSchema.parse(decoded).filter((record) => record.id === id);
    if (matches.length !== 1 || !matches[0].resourceIntent || !matches[0].resourceOwnerScope)
      throw new Error('Current private resource move is unavailable');
    return Object.freeze(structuredClone(matches[0]));
  }

  async resourceAttempts(owner: string | undefined): Promise<ResourceAttemptRecord[]> {
    await this.chain;
    return JSON.parse(await nativeOffice().officeReadPlanResourceAttempts(this.file, owner));
  }

  async settledResourceAttempt(
    operationId: string,
    owner: string | undefined
  ): Promise<ResourceAttemptRecord | undefined> {
    await this.chain;
    const [row] = JSON.parse(await nativeOffice().officeReadPlanResourceAttempts(this.file, owner, operationId));
    return row;
  }

  resourceAttemptStart(
    operationId: string,
    employeeId: string,
    owner: string | undefined,
    completed: string[]
  ): Promise<void> {
    const write = this.chain.then(() =>
      nativeOffice().officeStartPlanResourceAttempt(this.file, operationId, employeeId, owner, completed)
    );
    this.chain = write.catch(() => {});
    return write;
  }

  resourceAttemptPhase(
    operationId: string,
    owner: string | undefined,
    phase: 'dispatching' | 'not-started'
  ): Promise<void> {
    const write = this.chain.then(() =>
      nativeOffice().officeSetPlanResourceAttemptPhase(this.file, operationId, owner, phase)
    );
    this.chain = write.catch(() => {});
    return write;
  }

  async recoveryPending(record: Readonly<PlanMoveRecord>): Promise<void> {
    await this.chain;
    await nativeOffice().officePlanRecoveryReceipt(this.file, record.id, 'pending');
  }

  async recoveryConfirmed(record: Readonly<PlanMoveRecord>): Promise<void> {
    await this.chain;
    const wire = JSON.stringify(RecordSchema.parse(record));
    await nativeOffice().officePlanRecoveryReceipt(this.file, record.id, 'confirm', wire);
  }

  async load(): Promise<PlanMoveRecord[]> {
    await this.chain;
    const snapshot = await nativeOffice().officeLoadPlanMoveStartup(this.file);
    const records = JournalSchema.parse(JSON.parse(snapshot.wire));
    for (const { index, phase, reason } of snapshot.changes) {
      const record = records[index]!;
      record.phase = phase;
      if (reason != null) record.error ??= reason;
    }
    return records;
  }

  /** Private read for the SAME native journal owner. No physical credit. */
  async dockerReserve(
    input: Readonly<PlanMoveRecord>,
    current: (published?: boolean) => void,
    disjoint?: unknown,
    beforePublication?: () => Promise<void>
  ): Promise<Readonly<PlanMoveRecord>> {
    const record = RecordSchema.parse(structuredClone(input));
    const wire = JSON.stringify(record);
    let result: Readonly<PlanMoveRecord> | undefined, capacity: unknown;
    const write = this.chain.then(() =>
      this.withJournalLock(
        async (lock) => {
          current();
          const { revision, records: disk } = await this.readJournal(lock);
          const reservation = await revision.reserveDocker(wire, this.settlementCapacity());
          current();
          const held = reservation.requiresDisjointAdmission();
          const requireAdmission = (published = false) => {
            current(published);
            // A supplied historical admission must still match the disk rows
            // even if their earlier hold disappeared while this call waited.
            if (held || disjoint !== undefined) requireDockerPlanDisjointReservation(disjoint, record, disk);
          };
          requireAdmission();
          const draft = await reservation.stage();
          if (draft == null) {
            requireAdmission();
            capacity = new SettlementCapacityLimit();
            throw capacity;
          }
          let saved: PlanMoveRecord | undefined;
          await this.publishDraft(lock, draft, requireAdmission, async () => {
            requireAdmission();
            const row = draft.reservedRow();
            if (row == null) throw Error('The original Docker reservation is unavailable');
            saved = RecordSchema.parse(JSON.parse(row));
            await beforePublication?.();
          });
          requireAdmission(true);
          result = Object.freeze(saved!);
        }
      )
    );
    const outcome = write.catch((error) => {
      if (capacity !== undefined && capacity === error) throw new NativeMoveNotIssued(record);
      throw error;
    });
    this.chain = outcome.catch(() => {});
    await outcome;
    return result!;
  }
  async dockerRecord(id: string): Promise<Readonly<PlanMoveRecord>> {
    await this.chain;
    return this.requireDockerRecord(await this.readInstalledJournal(), id);
  }

  /** Fixed Runtime composition only: canonical staged destinations supplement
   * bound workers during their handoff. Every physical member remains subject to
   * the native controller's independent CID/label/PID/cgroup checks. */
  async stagedDockerResourceInventory(): Promise<readonly DockerEmployeePlanReplacementWorkRecord[]> {
    await this.chain;
    const records = await this.readInstalledJournal();
    const work = records
      .filter(
        (record) =>
          !['completed', 'failed'].includes(record.phase) &&
          record.dockerReplacement?.sourceStop?.phase === 'closed' &&
          record.dockerReplacement.work?.destination
      )
      .map((record) => record.dockerReplacement!.work!);
    if (work.length > 64) throw Error('Staged Docker plan member inventory exceeds its bound');
    return structuredClone(work);
  }

  private requireDockerRecord(records: PlanMoveRecord[], id: string): Readonly<PlanMoveRecord> {
    const record = records.find((item) => item.id === id);
    if (!record?.dockerReplacement) throw Error('Original Docker plan move is unavailable');
    return Object.freeze(structuredClone(record));
  }

  /** Called immediately before every native effect/publication. Old epochs and
   * late callbacks lose authority even if another process performed takeover. */
  dockerCurrent(id: string, epoch: string, seedDigest: string): void {
    this.dockerCurrency(id, epoch, seedDigest, false);
  }
  dockerReadCurrent(id: string, epoch: string, seedDigest: string): void {
    this.dockerCurrency(id, epoch, seedDigest, true);
  }
  private dockerCurrency(id: string, epoch: string, seedDigest: string, readonlyTerminal: boolean): void {
    const journal = this.journalObservation ??= new (nativeOffice().OfficePlanMoveJournal)(this.file, this.settlementCapacity());
    journal.requireCurrent(id, epoch, seedDigest, readonlyTerminal, (wire) => { this.decodeJournal(wire); });
  }

  private async dockerTransaction(
    id: string,
    before: Readonly<DockerPlanMoveJournalState>,
    current: () => void,
    edit: DockerJournalEdit,
    requireNative?: () => void
  ): Promise<Readonly<PlanMoveRecord>> {
    const expected = JSON.stringify(DockerPlanMoveJournalState.parse(before));
    const command = JSON.stringify(edit);
    let result: Readonly<PlanMoveRecord> | undefined;
    const write = this.chain.then(() =>
      this.withJournalLock(
        async (lock) => {
          current();
          const revision = await lock.read();
          const wire = revision.wire();
          if (wire != null) this.decodeJournal(wire.replace(/^\uFEFF/, ''));
          const draft = await revision.stageDockerEdit(id, expected, command, this.settlementCapacity());
          if (!draft) throw new SettlementCapacityLimit();
          let actual: Readonly<PlanMoveRecord> | undefined;
          await this.publishDraft(lock, draft, () => {
            current();
            requireNative?.();
          }, () => {
            actual = this.requireDockerRecord(this.decodeJournal(draft.wire()), id);
          });
          current(); // the old cursor changed as part of publication
          result = actual;
        }
      )
    );
    this.chain = write.catch(() => {});
    await write;
    return result!;
  }

  dockerPhase(
    id: string,
    before: Readonly<DockerPlanMoveJournalState>,
    status: DockerMoveStatus,
    current: () => void
  ): Promise<Readonly<PlanMoveRecord>> {
    return this.dockerTransaction(id, before, current, { kind: 'phase', status });
  }

  closeRestoredDockerMove(
    id: string,
    before: Readonly<DockerPlanMoveJournalState>,
    init: NonNullable<PlanMoveRecord['restoredSource']>,
    current: () => void
  ): Promise<Readonly<PlanMoveRecord>> {
    return this.dockerTransaction(id, before, current, { kind: 'restore', init });
  }

  /** Terminal `failed` with an explicit abandonment record. The caller holds
   * fresh positive Engine proof that every recorded container is absent. The
   * native journal is retained verbatim and becomes immutable history. */
  abandonAbsentDockerMove(
    id: string,
    before: Readonly<DockerPlanMoveJournalState>,
    abandonment: DockerPlanMoveAbandonment,
    current: () => void
  ): Promise<Readonly<PlanMoveRecord>> {
    return this.dockerTransaction(id, before, current, {
      kind: 'abandon-absent',
      abandonment: DockerPlanMoveAbsentAbandonment.parse(abandonment),
    });
  }

  /** Terminal `failed` because the signed-in owner abandoned a held move. The
   * containers recorded are exactly the ones this same journal cursor names;
   * a caller cannot add one. The native journal is retained verbatim and
   * becomes immutable history, so no late actor can dispatch from it. Nothing
   * is started, stopped or removed here.
   *
   * `note` is given when the office closed the move on the owner's standing
   * rule instead of the owner in person: it says so and why, in the record's
   * error text. It is description only and changes nothing else. */
  abandonOwnerDockerMove(
    id: string,
    before: Readonly<DockerPlanMoveJournalState>,
    at: number,
    current: () => void,
    note?: string
  ): Promise<Readonly<PlanMoveRecord>> {
    const said = z.string().min(1).max(1000).optional().parse(note);
    return this.dockerTransaction(id, before, current, { kind: 'abandon-owner', at, ...(said === undefined ? {} : { note: said }) });
  }

  dockerPublish(
    id: string,
    before: Readonly<DockerPlanMoveJournalState>,
    next: Readonly<DockerPlanMoveJournalState>,
    current: () => void
  ): Promise<Readonly<PlanMoveRecord>> {
    return this.dockerTransaction(id, before, current, {
      kind: 'publish',
      next: DockerPlanMoveJournalState.parse(next),
    });
  }

  /** A fresh native proof must settle EVERY prior effect before a new epoch can
   * own pre-paid work. Neither DATA nor this CAS permits replaying an old START. */
  dockerClaim(
    id: string,
    before: Readonly<DockerPlanMoveJournalState>,
    epoch: string,
    requireNative: () => void,
    current: () => void
  ): Promise<Readonly<PlanMoveRecord>> {
    return this.dockerTransaction(id, before, current, { kind: 'claim', epoch }, requireNative);
  }

  private withJournalLock<T>(body: (lock: NativePlanMoveJournalLock) => Promise<T>): Promise<T> {
    return withPlanMoveFileLock(this.file, body);
  }

  private async readInstalledJournal(): Promise<PlanMoveRecord[]> {
    const bytes = await nativeOffice().officeReadPlanMoveJournal(this.file);
    if (!bytes) return [];
    return this.decodeJournal(new TextDecoder('utf-8', { fatal: true }).decode(bytes));
  }

  private decodeJournal(text: string): PlanMoveRecord[] {
    const records = JournalSchema.parse(JSON.parse(text));
    if (JSON.stringify(records) !== text) throw Error('Noncanonical Docker plan move journal');
    return records;
  }

  private async readJournal(lock: NativePlanMoveJournalLock) {
    const revision = await lock.read();
    const text = revision.wire();
    return { revision, records: text == null ? [] : this.decodeJournal(text.replace(/^\uFEFF/, '')) };
  }

  private async publishJournal(
    lock: NativePlanMoveJournalLock,
    revision: NativePlanMoveJournalRevision,
    data: string,
    current: () => void = () => {},
    beforePublication?: () => Promise<void> | void
  ): Promise<void> {
    return this.publishDraft(lock, await revision.prepare(data), current, beforePublication);
  }

  private async publishDraft(
    lock: NativePlanMoveJournalLock,
    draft: NativePlanMoveJournalDraft,
    current: () => void,
    beforePublication?: () => Promise<void> | void
  ): Promise<void> {
    try {
      if (beforePublication) await beforePublication();
      current();
      await draft.publish(lock);
    } finally {
      await draft.discard();
    }
  }

  private settlementCapacity(): NativePlanMoveCapacity {
    return this.capacity ??= new (nativeOffice().OfficePlanMoveCapacity)();
  }

  private nativeSettlement(record: PlanMoveRecord): void {
    if (!record.dockerReplacement && !record.dockerSettlementBudget) return;
    const budget = this.settlementCapacity().budget(JSON.stringify(record));
    if (budget != null) record.dockerSettlementBudget = JSON.parse(budget);
  }

  private async encode(records: PlanMoveRecord[]): Promise<string> {
    for (const record of records) this.nativeSettlement(record);
    const data = JSON.stringify(JournalSchema.parse(records));
    if (!(await nativeOffice().officePlanMoveJournalFits(data))) throw new SettlementCapacityLimit();
    return data;
  }

  /** History file for finished moves that left the live journal. */
  get historyFile(): string {
    return this.file + '.history.jsonl';
  }

  /**
   * Move finished records out of the live journal so it always has room for new moves. Each record is first
   * appended to the private history file and synced, then removed from the journal; a crash between the two leaves
   * a duplicate history line, never a lost record. Only `completed` and `failed` records move: they are immutable.
   */
  archiveSettled(
    observations: readonly NativePlanMoveRetentionObservation[],
    activity: NativePlanMoveActivity
  ): Promise<string[]> {
    const write = this.chain.then(() =>
      this.withJournalLock(
        async (lock) => {
          const archived = await lock.archiveSettled(observations, activity);
          for (const id of archived) this.archived.add(id);
          return archived;
        }
      )
    );
    this.chain = write.then(() => {}, () => {});
    return write;
  }

  save(records: PlanMoveRecord[]): Promise<void> {
    // A caller's snapshot taken before archiving may still carry finished records that now live in history.
    const keep = (record: PlanMoveRecord) =>
      !(this.archived.has(record.id) && ['completed', 'failed'].includes(record.phase));
    const candidates = structuredClone(records).filter(keep);
    for (const record of candidates) this.nativeSettlement(record);
    JournalSchema.parse(candidates); // synchronous DATA rejection, not a capacity-outcome claim
    let candidate: { error: unknown; record: PlanMoveRecord } | undefined;
    const write = this.chain.then(() =>
      this.withJournalLock(
        async (lock) => {
          const supplied = candidates.filter(keep);
          const { revision, records: disk } = await this.readJournal(lock);
          for (const original of disk) {
            if (!original.dockerReplacement) continue;
            const next = supplied.find((item) => item.id === original.id);
            if (
              !next?.dockerReplacement ||
              dockerContinuationDigest(original.dockerReplacement) !== dockerContinuationDigest(next.dockerReplacement)
            )
              throw Error('Native Docker plan cursor requires its original CAS writer');
            if (
              ['completed', 'failed'].includes(original.phase) &&
              dockerContinuationDigest(original) !== dockerContinuationDigest(next)
            )
              throw Error('Terminal native plan history is immutable');
          }
          for (const record of supplied) {
            if (!record.dockerReplacement || disk.some((item) => item.id === record.id)) continue;
            const state = record.dockerReplacement;
            if (state.sourceStop || state.work || state.paidDispatch || state.companyPublication)
              throw Error('Docker plan native effects require a previously reserved journal');
          }
          let data: string;
          try {
            data = await this.encode(supplied);
          } catch (error) {
            const fresh = supplied.filter(
              (record) => record.dockerReplacement && !disk.some((old) => old.id === record.id)
            );
            if (error instanceof SettlementCapacityLimit && fresh.length === 1) {
              const state = fresh[0]!.dockerReplacement!;
              if (!state.sourceStop && !state.work && !state.paidDispatch && !state.companyPublication)
                candidate = { error, record: fresh[0]! };
            }
            throw error;
          }
          await this.publishJournal(lock, revision, data);
        }
      )
    );
    const outcome = write.catch((error) => {
      // This catch is AFTER the journal lock's consuming close. Any close,
      // publication or aggregate failure is a different error and stays unknown.
      if (candidate && candidate.error === error) throw new NativeMoveNotIssued(candidate.record);
      throw error;
    });
    this.chain = outcome.catch(() => {});
    return outcome;
  }
}
