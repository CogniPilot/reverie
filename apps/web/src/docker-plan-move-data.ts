/** Private PlanMoves journal DATA. None of these references mint effect authority.
 * An actor epoch fences publishers; it never changes an already-issued task. */
import { z } from 'zod';
import { nativeOffice } from './owner-auth/native-module.js';
import { containsHandoffControls } from './text-controls.js';
import {
  DockerEmployeeBinding,
  DockerEmployeeContinuationRecord,
  DockerEmployeePlanReplacementWorkRecord,
  DockerEmployeeWorkerImage,
} from './docker-employee-continuation-data.js';
import { dockerContinuationDigest } from './docker-employee-continuation.js';
import { DockerPlanSourceContext, dockerPlanContextForProvider } from './docker-plan-source-data.js';
import { dockerPlanMaterial } from './docker-plan-material.js';
const uuid = z
  .string()
  .uuid()
  .refine((value) => value === value.toLowerCase());
const digest = z.string().regex(/^[a-f0-9]{64}$/);
const identifier = z
  .string()
  .min(1)
  .max(100)
  .regex(/^[a-zA-Z0-9_-]+$/);
const ticks = z.string().regex(/^[1-9][0-9]{0,19}$/);
const readerBase = {
  version: z.literal(1),
  purpose: z.literal('docker-plan-source-reader-v1'),
  name: z.string().regex(/^reverie-boxed-[a-z0-9-]{1,100}$/),
  imageId: z.string().regex(/^sha256:[a-f0-9]{64}$/),
  configurationDigest: digest,
};
const readerInit = z.object({ pid: z.number().int().positive().safe(), startTicks: ticks }).strict();
export const DockerPlanMoveSourceReader = z.discriminatedUnion('phase', [
  z.object({ ...readerBase, phase: z.literal('create-issued'), containerId: digest.optional() }).strict(),
  z.object({ ...readerBase, phase: z.literal('created'), containerId: digest }).strict(),
  z.object({ ...readerBase, phase: z.literal('start-issued'), containerId: digest }).strict(),
  z.object({ ...readerBase, phase: z.literal('running'), containerId: digest, init: readerInit }).strict(),
  z.object({ ...readerBase, phase: z.literal('close-issued'), containerId: digest, init: readerInit }).strict(),
  z
    .object({
      ...readerBase,
      phase: z.literal('closed'),
      containerId: digest,
      init: readerInit.optional(),
      terminalStateDigest: digest,
    })
    .strict(),
]);
export type DockerPlanMoveSourceReader = z.infer<typeof DockerPlanMoveSourceReader>;
export const DockerPlanMoveSeed = z
  .object({
    version: z.literal(1),
    purpose: z.literal('docker-plan-replacement-seed-v1'),
    moveId: identifier,
    forceBusy: z.boolean(),
    returnToOffice: z.literal(true).optional(),
    handoff: z
      .string()
      .min(1)
      .max(12000)
      .refine((value) => !!value.trim() && !containsHandoffControls(value)),
    source: z
      .object({
        record: DockerEmployeeContinuationRecord,
        binding: DockerEmployeeBinding,
        providerSourceDigest: digest,
        observation: z.discriminatedUnion('kind', [
          z
            .object({
              kind: z.literal('running'),
              init: z.object({ pid: z.number().int().positive().max(2147483647), startTicks: ticks }).strict(),
              provider: z.discriminatedUnion('kind', [
                z.object({ kind: z.literal('observed'), viewDigest: digest }).strict(),
                z.object({ kind: z.literal('unobserved') }).strict(),
              ]),
            })
            .strict(),
          z.object({ kind: z.literal('stopped'), terminalStateDigest: digest }).strict(),
        ]),
      })
      .strict(),
    target: z
      .object({
        sessionId: uuid,
        sessionGeneration: z.number().int().positive().safe(),
        operationId: uuid,
        credentialId: uuid,
        accountId: identifier,
        runtimeNamespace: z.literal('session-v1').optional(),
        provider: z.enum(['anthropic', 'openai']),
        accountSnapshotDigest: digest,
        accountSource: z.discriminatedUnion('kind', [
          z.object({ kind: z.literal('canonical') }).strict(),
          z
            .object({
              kind: z.literal('retained-generation'),
              moveId: identifier,
              operationId: uuid,
              containerId: digest,
              projectionDigest: digest,
              originalCanonicalSnapshotDigest: digest,
            })
            .strict(),
        ]),
        /** Stable canonical RuntimeRecipe digest from the shared stock codec. */
        templateDigest: digest,
        /** Resolved selected model, retained to reconstruct the same recipe. */
        model: z.string().min(1).max(1024).optional(),
        workerImage: DockerEmployeeWorkerImage,
      })
      .strict(),
    requestDigest: digest,
  })
  .strict()
  .refine((seed) => nativeOffice().officePlanMoveSeedScope(JSON.stringify(seed)));
export type DockerPlanMoveSeed = z.infer<typeof DockerPlanMoveSeed>;
const sourceStopBase = {
  epoch: uuid,
  sourceContainerId: digest,
  sourceConfigurationDigest: digest,
  sourceInit: z
    .object({ pid: z.number().int().positive().max(2147483647), startTicks: ticks })
    .strict()
    .nullable(),
};
export const DockerPlanMoveSourceStop = z.discriminatedUnion('phase', [
  z.object({ ...sourceStopBase, phase: z.literal('issued') }).strict(),
  z.object({ ...sourceStopBase, phase: z.literal('closed'), terminalStateDigest: digest }).strict(),
]);
export type DockerPlanMoveSourceStop = z.infer<typeof DockerPlanMoveSourceStop>;
/** Exact bytes submitted by the shared guarded recovery-prompt writer. */
export function dockerPlanMoveHandoffDigest(text: string): string {
  return nativeOffice().officePlanMoveHandoffDigest(text);
}
export const DockerPlanMoveJournalState = z
  .object({
    version: z.literal(1),
    purpose: z.literal('docker-plan-replacement-v1'),
    epoch: uuid,
    seed: DockerPlanMoveSeed,
    sourceStop: DockerPlanMoveSourceStop.optional(),
    sourceReader: DockerPlanMoveSourceReader.optional(),
    // Resolved metadata only. Credentials and context file contents never enter
    // the journal; these hashes do not grant installer or provider authority.
    material: z.object({ context: DockerPlanSourceContext, authDigest: digest }).strict().optional(),
    work: DockerEmployeePlanReplacementWorkRecord.optional(),
    paidDispatch: z
      .object({
        phase: z.literal('issued'),
        epoch: uuid,
        operationId: uuid,
        sessionId: uuid,
        containerId: digest,
        recipeDigest: digest,
      })
      .strict()
      .optional(),
    companyPublication: z
      .discriminatedUnion('phase', [
        z.object({ phase: z.literal('issued'), digest }).strict(),
        z.object({ phase: z.literal('published'), digest }).strict(),
      ])
      .optional(),
    handoff: z
      .object({ phase: z.enum(['issued', 'submitted']), digest })
      .strict()
      .optional(),
  })
  .strict()
  .refine((state) => {
    const {
      seed,
      sourceStop: stop,
      sourceReader: reader,
      material,
      work,
      paidDispatch: paid,
      companyPublication: publication,
      handoff,
    } = state;
    const source = seed.source.record.destination!,
      target = seed.target;
    if (
      stop &&
      (stop.sourceContainerId !== source.containerId ||
        stop.sourceConfigurationDigest !== source.configurationDigest ||
        !isEqual(stop.sourceInit, seed.source.observation.kind === 'running' ? seed.source.observation.init : null) ||
        (stop.phase === 'issued' && seed.source.observation.kind === 'stopped'))
    )
      return false;
    if (
      reader &&
      (stop?.phase !== 'closed' || reader.imageId !== target.workerImage.imageId || (paid && reader.phase !== 'closed'))
    )
      return false;
    if (
      work &&
      (stop?.phase !== 'closed' ||
        work.employeeId !== seed.source.record.employeeId ||
        work.owner !== seed.source.record.owner ||
        work.request.sessionId !== target.sessionId ||
        work.request.sessionGeneration !== target.sessionGeneration ||
        work.request.operationId !== target.operationId ||
        work.credentialId !== target.credentialId ||
        !isEqual(work.original, source) ||
        !isEqual(work.workerImage, target.workerImage) ||
        work.planReplacement.moveId !== seed.moveId ||
        work.planReplacement.runtimeNamespace !== target.runtimeNamespace ||
        !isEqual(work.planReplacement.source.binding, seed.source.binding) ||
        work.planReplacement.source.continuationDigest !== dockerContinuationDigest(seed.source.record) ||
        work.planReplacement.source.providerSourceDigest !== seed.source.providerSourceDigest ||
        work.planReplacement.account.id !== target.accountId ||
        work.planReplacement.account.provider !== target.provider)
    )
      return false;
    if (material) {
      if (!work) return false;
      try {
        dockerPlanContextForProvider(material.context, target.provider);
        const resolved = dockerPlanMaterial(
          {
            operationId: target.operationId,
            sessionId: target.sessionId,
            provider: target.provider,
            accountId: target.accountId,
            context: material.context,
          },
          material.authDigest
        );
        if (
          work.planReplacement.account.projectionDigest !== resolved.projectionDigest ||
          work.planReplacement.account.contextDigest !== resolved.contextInputDigest
        )
          return false;
      } catch {
        return false;
      }
    }
    if (
      paid &&
      (!work ||
        !['provider-issued', 'ready'].includes(work.phase) ||
        paid.epoch !== state.epoch ||
        paid.operationId !== target.operationId ||
        paid.sessionId !== target.sessionId ||
        paid.containerId !== work.destination?.containerId ||
        paid.recipeDigest !== work.sourceDigest ||
        !DockerEmployeeContinuationRecord.safeParse(work).success)
    )
      return false;
    if (work && ['provider-issued', 'ready'].includes(work.phase) && !paid) return false;
    if (publication && !paid) return false;
    if (
      handoff &&
      (publication?.phase !== 'published' ||
        work?.phase !== 'ready' ||
        handoff.digest !== dockerPlanMoveHandoffDigest(seed.handoff))
    )
      return false;
    return true;
  });
function isEqual(left: unknown, right: unknown): boolean {
  return dockerContinuationDigest(left) === dockerContinuationDigest(right);
}
export type DockerPlanMoveJournalState = z.infer<typeof DockerPlanMoveJournalState>;

/** Publish only monotonic native cursor DATA. This function supplies no native
 * completion credit; each actor must still earn its physical proof. */
export function assertDockerPlanMoveTransition(
  before: DockerPlanMoveJournalState,
  next: DockerPlanMoveJournalState
): { original: DockerPlanMoveJournalState; checked: DockerPlanMoveJournalState } {
  const original = DockerPlanMoveJournalState.parse(before);
  const checked = DockerPlanMoveJournalState.parse(next);
  const error = nativeOffice().officePlanMoveTransition(JSON.stringify(original), JSON.stringify(checked));
  if (error) throw Error(error);
  return { original, checked };
}
