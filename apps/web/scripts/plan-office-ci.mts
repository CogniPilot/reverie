/** Mandatory hosted acceptance. All model executables and credentials are synthetic;
 * the ordinary owner API, HMAC client, Docker lifecycle and native verifier are real.
 * The default hosted gate runs every supported scenario. A manual workflow may
 * select one scenario for diagnosis; it does not establish suite acceptance. */
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { randomBytes, randomUUID, createHash } from 'node:crypto';
import { spawnSync, type SpawnSyncOptionsWithStringEncoding } from 'node:child_process';
import { fileURLToPath, pathToFileURL } from 'node:url';
import { requirePlanOfficeViewerAcceptance } from './plan-office-viewer-acceptance.mts';
import { isDockerRefusalCode } from '../src/docker-refusal-code.ts';
// The hosted command executes this source with Node --experimental-strip-types.
import {
  readPlanOfficeStartupDiagnostic,
  projectPlanOfficeStartupDiagnostic,
  readPlanOfficeBuildDiagnosticFile,
  projectPlanOfficeBuildDiagnostic,
} from '../test/helpers/plan-office-startup-diagnostic.ts';

type Json = Record<string, unknown>;
const imageId = /^sha256:[a-f0-9]{64}$/;
const uuid = /^[a-f0-9]{8}(?:-[a-f0-9]{4}){3}-[a-f0-9]{12}$/;
export const PLAN_OFFICE_CI_SCENARIOS = Object.freeze([
  'ordinary-self',
  'self-roundtrip',
  'self-owner-force',
  'self-agent-force',
  'team-plan-move',
  'self-provider-recovery',
] as const);
export type PlanOfficeCiSelection = (typeof PLAN_OFFICE_CI_SCENARIOS)[number];
function requireSelection(value: string): asserts value is PlanOfficeCiSelection {
  assert.ok((PLAN_OFFICE_CI_SCENARIOS as readonly string[]).includes(value));
}
function object(value: unknown): Json {
  assert.ok(value && typeof value === 'object' && !Array.isArray(value));
  return value as Json;
}
export function requireHostedPlanOffice(
  args: readonly string[],
  env: NodeJS.ProcessEnv,
  platform = process.platform,
  arch = process.arch
) {
  const selection = args.length === 1 ? 'ordinary-self' : args[2];
  assert.ok(selection);
  requireSelection(selection);
  assert.deepEqual(args, args.length === 1 ? ['--ci'] : ['--ci', '--scenario', selection]);
  assert.equal(env.GITHUB_ACTIONS, 'true');
  assert.equal(env.REVERIE_CI_RUNNER_ENVIRONMENT, 'github-hosted', 'Never use a self-hosted employee Engine');
  assert.equal(platform, 'linux');
  assert.equal(arch, 'x64');
  assert.ok(env.RUNNER_TEMP && path.isAbsolute(env.RUNNER_TEMP));
  return selection;
}
/** Closed execution plan only. No fixture, image, credential or business result
 * is manufactured by selecting the suite. Every case still admits its own run. */
export function planOfficeCiSelections(
  args: readonly string[],
  env: NodeJS.ProcessEnv,
  platform = process.platform,
  arch = process.arch
): readonly PlanOfficeCiSelection[] {
  if (args.length === 3 && args[2] === 'all') {
    assert.deepEqual(args, ['--ci', '--scenario', 'all']);
    requireHostedPlanOffice(['--ci'], env, platform, arch);
    return PLAN_OFFICE_CI_SCENARIOS;
  }
  return [requireHostedPlanOffice(args, env, platform, arch)];
}
/** Fail fast on the original failed/unconfirmed case. Never repeat it or launch
 * another case as a recovery attempt. The CLI always supplies the real runner. */
export async function runPlanOfficeCiSuite(
  args: readonly string[],
  env = process.env,
  run: (args: readonly string[], env: NodeJS.ProcessEnv) => Promise<void> = runPlanOfficeCi
): Promise<void> {
  for (const selection of planOfficeCiSelections(args, env)) await run(['--ci', '--scenario', selection], env);
}
/** One public artifact slot per scenario. Existing slots are attempt latches,
 * including failed attempts: they cannot be overwritten to manufacture green. */
export function createPlanOfficeCiPublishedDirectory(source: string, selection: PlanOfficeCiSelection): string {
  requireSelection(selection);
  assert.ok(path.isAbsolute(source));
  const root = path.resolve(source);
  assert.equal(fs.realpathSync(root), root);
  let parent = root;
  for (const leaf of ['acceptance', 'plan-office']) {
    parent = path.join(parent, leaf);
    try {
      fs.mkdirSync(parent, { mode: 0o700 });
    } catch (error) {
      if ((error as NodeJS.ErrnoException).code !== 'EEXIST') throw error;
    }
    assert.equal(fs.realpathSync(parent), parent);
    const stat = fs.lstatSync(parent);
    assert.ok(stat.isDirectory() && stat.uid === process.getuid!() && (stat.mode & 0o022) === 0);
  }
  const published = path.join(parent, selection);
  fs.mkdirSync(published, { mode: 0o700 });
  return published;
}
export function planOfficeCiNamespace(instance: string) {
  assert.match(instance, /^[a-f0-9]{32}$/);
  return 'reverie-ci-plan-office-' + instance;
}
export function planOfficeCiImage(value: unknown, namespace: string, role: string) {
  assert.match(namespace, /^reverie-ci-plan-office-[a-f0-9]{32}$/);
  assert.ok(['source', 'worker', 'helper', 'control'].includes(role));
  const image = object(value);
  assert.match(String(image.Id), imageId);
  assert.equal(image.Os, 'linux');
  assert.equal(image.Architecture, 'amd64');
  assert.ok(Array.isArray(image.RepoTags));
  assert.ok(image.RepoTags.includes(namespace + '-' + role + ':latest'));
  assert.ok(image.RepoTags.every((tag: unknown) => typeof tag === 'string' && tag.startsWith(namespace + '-')));
  // A laptop image names the worker-tools capsule it was built with. One without the label has no tmux: no agent can
  // be started in a laptop made from it, and the office and the deployment tool refuse it.
  if (PLAN_OFFICE_CI_LAPTOP_IMAGE_ROLES.includes(role)) {
    const labels = (image.Config as Json | null | undefined)?.Labels as Json | null | undefined;
    assert.match(
      String(labels?.[PLAN_OFFICE_CI_WORKER_TOOLS_LABEL]),
      /^[a-f0-9]{64}$/,
      'The ' + role + ' laptop image was built without the worker tools'
    );
  }
  return image.Id as string;
}
/** The images laptops are made from. Each must carry the worker-tools capsule. */
export const PLAN_OFFICE_CI_LAPTOP_IMAGE_ROLES: readonly string[] = ['source', 'worker'];
export const PLAN_OFFICE_CI_WORKER_TOOLS_LABEL = 'org.reverie.worker-tools.manifest';
/**
 * The capsule's tmux, run once in a throwaway container of the loaded laptop image: no network, a read-only root, no
 * capabilities. The label says the capsule was built in; this shows its tmux starts in that image. The locale is the
 * one the office gives tmux in a laptop: without a UTF-8 locale tmux exits before it answers.
 */
export function planOfficeCiWorkerToolsArgv(imageId: string): string[] {
  assert.match(imageId, /^sha256:[a-f0-9]{64}$/);
  return [
    'run',
    '--rm',
    '--network',
    'none',
    '--read-only',
    '--cap-drop',
    'ALL',
    '--security-opt',
    'no-new-privileges',
    '--env',
    'LANG=C.UTF-8',
    '--env',
    'LC_ALL=C.UTF-8',
    '--env',
    'LOCALE_ARCHIVE=/opt/reverie-worker-tools/share/locale/locale-archive',
    '--entrypoint',
    '/opt/reverie-worker-tools/bin/tmux',
    imageId,
    '-V',
  ];
}
/** Actual import/identity-read sequence. The caller first admits the original
 * absent tag, immutable archive and disposable disk reserve. No failed load is
 * retried or followed by an identity read that could disguise its outcome. */
export function loadPlanOfficeCiImage(
  role: string,
  file: string,
  namespace: string,
  docker: (label: string, argv: string[], timeout?: number) => string
): string {
  assert.ok(['source', 'worker', 'helper', 'control'].includes(role));
  assert.match(namespace, /^reverie-ci-plan-office-[a-f0-9]{32}$/);
  // Compressed control imports exceeded the metadata command's two minutes on
  // the hosted runner. This bounds only that one daemon import, without retry.
  docker('load-' + role, ['image', 'load', '--input', file], 600000);
  const rows: unknown[] = JSON.parse(
    docker('inspect-' + role, ['image', 'inspect', namespace + '-' + role + ':latest'])
  );
  assert.equal(rows.length, 1);
  const id = planOfficeCiImage(rows[0], namespace, role);
  if (PLAN_OFFICE_CI_LAPTOP_IMAGE_ROLES.includes(role))
    assert.match(
      docker('worker-tools-' + role, planOfficeCiWorkerToolsArgv(id)),
      /^tmux \S/,
      'tmux of the ' + role + ' laptop image did not answer'
    );
  return id;
}
export function planOfficeCiContract(
  metadata: unknown,
  instance: string,
  ids: Record<string, string>,
  selection: PlanOfficeCiSelection = 'ordinary-self'
) {
  requireSelection(selection);
  const m = object(metadata);
  assert.equal(m.version, 1);
  assert.equal(m.purpose, 'reverie-ci-plan-office-inputs-v1');
  assert.equal(m.imageNamespace, planOfficeCiNamespace(instance));
  for (const key of ['sourcePath', 'runtimePath', 'platformClosure'])
    assert.match(String(m[key]), /^\/nix\/store\/[a-z0-9]{32}-[^/]+$/);
  assert.match(String(m.clientManifestDigest), /^[a-f0-9]{64}$/);
  for (const role of ['source', 'worker', 'helper', 'control']) assert.match(ids[role] ?? '', imageId);
  const employeeId = randomUUID(),
    sessionId = randomUUID(),
    nativeThreadId = randomUUID();
  return {
    version: 1,
    purpose: 'reverie-ci-plan-office-baseline-v1',
    acceptance: selection,
    instance,
    sourcePath: m.sourcePath,
    runtimePath: m.runtimePath,
    platformClosure: m.platformClosure,
    sourceImageId: ids.source,
    workerImageId: ids.worker,
    helperImageId: ids.helper,
    controlImageId: ids.control,
    clientManifestDigest: m.clientManifestDigest,
    bootstrap: {
      version: 1,
      purpose: 'reverie-ci-plan-office-bootstrap-v1',
      employees: [
        {
          employeeId,
          sessionId,
          nativeThreadId,
          name: selection === 'team-plan-move' ? 'CI Team Caller' : 'CI Ordinary Self',
          account: 'ci-plan-a',
          permissions: { moveOwnPlan: selection !== 'team-plan-move', managePlans: false },
        },
        ...(selection === 'team-plan-move'
          ? [
              {
                employeeId: randomUUID(),
                sessionId: randomUUID(),
                nativeThreadId: randomUUID(),
                name: 'CI Team Target',
                account: 'ci-plan-a',
                permissions: { moveOwnPlan: true, managePlans: false },
              },
            ]
          : []),
      ],
    },
    sourceProviders: [{ employeeId, mode: 'ordinary' }],
    sourceLayouts: [{ employeeId, layout: 'operator-recovery', missingEphemeral: true }],
  };
}
/** Baseline readiness or an HTTP acknowledgement can never satisfy this gate. */
export function requirePlanOfficeCiAcceptance(
  result: unknown,
  receipt: unknown,
  root: string,
  employeeId: string,
  selection: PlanOfficeCiSelection = 'ordinary-self',
  roundtrip?: { returned: unknown; summary: unknown; physical?: unknown },
  recovery?: { restart: unknown; completion: unknown; physical: unknown }
) {
  requireSelection(selection);
  assert.notEqual(selection, 'team-plan-move', 'Team acceptance requires its separate permission/native receipts');
  const r = object(result),
    proof = object(receipt);
  assert.equal(r.status, 0);
  assert.equal(r.baselineReady, true);
  assert.equal(r.planMovesAccepted, true);
  assert.equal(r.acceptedScenario, selection);
  assert.equal(r.evidence, root);
  const ownerForce = selection === 'self-owner-force';
  const agentForce = selection === 'self-agent-force';
  const forced = ownerForce || agentForce;
  assert.equal(r.forceAccepted, forced);
  if (agentForce) assert.equal(r.agentForceAccepted, true);
  else assert.notEqual(r.agentForceAccepted, true);
  if (!ownerForce) assert.notEqual(r.ownerForceAccepted, true);
  assert.equal(r.refreshReuseAccepted, false);
  assert.match(String(proof.id), uuid);
  assert.equal(proof.employeeId, employeeId);
  assert.equal(proof.fromAccount, 'ci-plan-a');
  assert.equal(proof.toAccount, 'ci-plan-b');
  assert.equal(proof.realCapsuleHmac, true);
  assert.equal(proof.originalOnly, true);
  const acceptance = {
    scenarioId: proof.id,
    employeeId,
    ordinarySelfAccepted: true,
    forceAccepted: forced,
    agentForceAccepted: agentForce,
    exhaustedSourceAccepted: false,
    deadViewerAccepted: false,
    teamAccepted: false,
    permissionMatrixAccepted: false,
    officeReentryAccepted: false,
  };
  if (selection === 'self-provider-recovery') {
    assert.equal(roundtrip, undefined);
    assert.notEqual(r.selfRoundtripAccepted, true);
    assert.equal(r.providerRecoveryAccepted, true);
    assert.ok(recovery);
    verifyPlanOfficeProviderRecovery(r, proof, recovery);
    return {
      ...acceptance,
      ordinarySelfAccepted: false,
      selfRoundtripAccepted: false,
      officeReentryAccepted: true,
      providerRecoveryAccepted: true,
    };
  }
  assert.equal(recovery, undefined);
  if (selection === 'ordinary-self') {
    assert.notEqual(r.selfRoundtripAccepted, true);
    assert.equal(roundtrip, undefined);
    return { ...acceptance, selfRoundtripAccepted: false };
  }
  assert.equal(r.selfRoundtripAccepted, !forced);
  if (ownerForce) assert.equal(r.ownerForceAccepted, true);
  assert.ok(roundtrip);
  const returned = object(roundtrip.returned),
    summary = object(roundtrip.summary);
  assert.match(String(returned.id), uuid);
  assert.notEqual(returned.id, proof.id);
  assert.equal(returned.employeeId, employeeId);
  assert.equal(returned.fromAccount, 'ci-plan-b');
  assert.equal(returned.toAccount, 'ci-plan-a');
  assert.equal(returned.realCapsuleHmac, !ownerForce);
  if (agentForce) assert.equal(returned.ownerApiForce, false);
  if (ownerForce) assert.equal(returned.ownerApiForce, true);
  assert.equal(returned.originalOnly, true);
  for (const value of [proof.sessionId, proof.newSession, returned.sessionId, returned.newSession])
    assert.match(String(value), uuid);
  assert.ok(Number.isSafeInteger(proof.sessionGeneration) && Number(proof.sessionGeneration) > 0);
  assert.equal(returned.sessionId, proof.newSession);
  assert.equal(returned.sessionGeneration, Number(proof.sessionGeneration) + 1);
  assert.notEqual(returned.newSession, proof.sessionId);
  assert.notEqual(returned.newSession, returned.sessionId);
  assert.equal(summary.employeeId, employeeId);
  assert.equal(summary.firstMoveId, proof.id);
  assert.equal(summary.returnMoveId, returned.id);
  assert.equal(summary.firstNewSession, proof.newSession);
  assert.equal(summary.returnNewSession, returned.newSession);
  assert.deepEqual(summary.accounts, ['ci-plan-a', 'ci-plan-b', 'ci-plan-a']);
  assert.equal(summary.firstReceipt, 'first-self-move-completed');
  assert.equal(
    summary.returnReceipt,
    (ownerForce ? 'owner-force-move-' : agentForce ? 'agent-force-move-' : 'self-move-') + returned.id + '-completed'
  );
  if (forced) {
    assert.equal(summary.returnKind, agentForce ? 'agent-force' : 'owner-force');
    assert.equal(returned.physicalReceipt, 'physical-move-' + returned.id);
    const physical = object(roundtrip.physical);
    assert.equal(physical.sourceStopped, true);
    for (const id of [physical.sourceId, physical.targetId]) assert.match(String(id), /^[a-f0-9]{64}$/);
    assert.equal(physical.sourceId, returned.sourceContainerId);
    assert.match(String(proof.targetContainerId), /^[a-f0-9]{64}$/);
    assert.equal(physical.sourceId, proof.targetContainerId);
    assert.equal(physical.targetId, returned.targetContainerId);
    assert.notEqual(physical.targetId, physical.sourceId);
    assert.match(String(returned.targetOperationId), uuid);
    assert.equal(physical.operationId, returned.targetOperationId);
    assert.equal(physical.sessionId, returned.newSession);
    assert.equal(physical.sessionGeneration, Number(returned.sessionGeneration) + 1);
    assert.match(String(proof.nativeThreadId), uuid);
    assert.equal(returned.nativeThreadId, proof.nativeThreadId);
    assert.equal(physical.nativeThreadId, proof.nativeThreadId);
    assert.equal(physical.actualCallbacksAndConsumingCloses, true);
    if (agentForce) {
      const sdk = object(returned.agentForce),
        prepared = object(sdk.prepared),
        issued = object(sdk.issued),
        native = object(sdk.native);
      assert.equal(sdk.inheritedMinusOnlyMux, true);
      assert.equal(sdk.actualCompletedForceJournal, true);
      assert.equal(sdk.forceBusy, true);
      assert.match(String(sdk.handoffDigest), /^[a-f0-9]{64}$/);
      assert.match(String(sdk.journalHandoffDigest), /^[a-f0-9]{64}$/);
      for (const [receipt, kind] of [
        [prepared, 'prepared'],
        [issued, 'issued'],
      ] as const) {
        assert.equal(receipt.version, 1);
        assert.equal(receipt.purpose, 'reverie-ci-sdk-agent-force-v1');
        assert.equal(receipt.kind, kind);
        assert.equal(receipt.id, returned.id);
        assert.equal(receipt.employeeId, employeeId);
        assert.equal(receipt.sessionId, returned.sessionId);
        assert.equal(receipt.sessionGeneration, returned.sessionGeneration);
        assert.equal(receipt.fromAccount, 'ci-plan-b');
        assert.equal(receipt.toAccount, 'ci-plan-a');
        assert.equal(receipt.namespacePid, native.panePid);
        assert.equal(receipt.nativeBirthTicks, native.paneStartTicks);
        assert.equal(receipt.childMuxAbsent, true);
        assert.equal(typeof receipt.inheritedMuxPresent, 'boolean');
        assert.equal(receipt.moveOwnPlan, true);
        assert.equal(receipt.managePlans, false);
        assert.equal(receipt.handoffDigest, sdk.handoffDigest);
        assert.match(String(receipt.identityFileDigest), /^[a-f0-9]{64}$/);
        assert.ok(Number.isSafeInteger(receipt.capabilitiesCheckedAt) && Number(receipt.capabilitiesCheckedAt) >= 0);
      }
      assert.equal(prepared.identityFileDigest, issued.identityFileDigest);
      assert.equal(prepared.inheritedMuxPresent, issued.inheritedMuxPresent);
      assert.ok(Number(issued.capabilitiesCheckedAt) >= Number(prepared.capabilitiesCheckedAt));
      assert.ok(Number.isSafeInteger(native.panePid) && Number(native.panePid) > 1);
      assert.match(String(native.paneStartTicks), /^[1-9][0-9]{0,19}$/);
      const spawned = object(sdk.spawned),
        { child: childValue, ...spawnScope } = spawned,
        child = object(childValue),
        closed = object(sdk.childClosed);
      assert.deepEqual({ ...spawnScope, kind: 'issued' }, issued);
      assert.equal(spawned.kind, 'spawned');
      assert.ok(Number.isSafeInteger(child.childPid) && Number(child.childPid) > 1);
      assert.notEqual(child.childPid, native.panePid);
      assert.equal(child.parentPid, native.panePid);
      assert.match(String(child.childBirthTicks), /^[1-9][0-9]{0,19}$/);
      assert.equal(child.nodeStage, '/opt/reverie-worker-client/bin/node');
      assert.equal(child.childMuxAbsent, true);
      assert.equal(child.requiredEnvironmentMatched, true);
      assert.equal(child.sessionId, returned.sessionId);
      assert.equal(child.identityFileDigest, issued.identityFileDigest);
      assert.match(String(child.argsDigest), /^[a-f0-9]{64}$/);
      assert.equal(closed.version, 1);
      assert.equal(closed.purpose, 'sdk-force-child-proof-after-close-v1');
      assert.equal(closed.id, returned.id);
      assert.equal(closed.proofDigest, createHash('sha256').update(JSON.stringify(spawned)).digest('hex'));
      const journal = object(sdk.forceJournal);
      assert.equal(journal.id, returned.id);
      assert.equal(journal.employeeId, employeeId);
      assert.equal(journal.oldSession, returned.sessionId);
      assert.equal(journal.newSession, returned.newSession);
      assert.equal(journal.phase, 'completed');
      assert.equal(journal.forceBusy, true);
      assert.equal(journal.sourceGeneration, returned.sessionGeneration);
      assert.equal(journal.targetGeneration, physical.sessionGeneration);
      assert.equal(journal.handoffDigest, sdk.handoffDigest);
      assert.equal(journal.submittedHandoffDigest, sdk.journalHandoffDigest);
    }
  }
  return {
    ...acceptance,
    selfRoundtripAccepted: !forced,
    ownerForceAccepted: ownerForce,
    returnScenarioId: returned.id,
  };
}

function verifyPlanOfficeProviderRecovery(
  result: Json, proof: Json, evidence: { restart: unknown; completion: unknown; physical: unknown }
) {
  const restart = object(evidence.restart),
    completion = object(evidence.completion),
    physical = object(evidence.physical);
  assert.match(String(result.controlId), /^[a-f0-9]{64}$/);
  assert.equal(restart.control, result.controlId);
  assert.equal(completion.control, result.controlId);
  assert.ok(Date.parse(String(restart.restarted)) > Date.parse(String(restart.previous)));
  assert.ok(['stopIssued', 'stopped', 'startIssued', 'freshObserved', 'adopted'].includes(String(restart.phase)));
  assert.ok(Number.isSafeInteger(restart.observedForMs) && Number(restart.observedForMs) >= 15 * 60_000);
  assert.equal(completion.id, proof.id);
  assert.equal(completion.employeeId, proof.employeeId);
  assert.equal(completion.sessionId, proof.newSession);
  assert.equal(completion.originalConversation, proof.nativeThreadId);
  for (const value of [completion.sessionId, completion.originalConversation, completion.freshConversation])
    assert.match(String(value), uuid);
  assert.notEqual(completion.freshConversation, completion.originalConversation);
  assert.equal(completion.physicalReceipt, 'physical-move-' + proof.id);
  assert.equal(completion.originalWorker, proof.targetContainerId);
  assert.equal(physical.targetId, proof.targetContainerId);
  assert.equal(physical.operationId, proof.targetOperationId);
  assert.equal(physical.sessionId, proof.newSession);
  assert.equal(physical.sessionGeneration, Number(proof.sessionGeneration) + 1);
  assert.equal(physical.nativeThreadId, completion.freshConversation);
  assert.equal(physical.sourceId, proof.sourceContainerId);
  for (const value of [physical.sourceId, physical.targetId]) assert.match(String(value), /^[a-f0-9]{64}$/);
  assert.notEqual(physical.sourceId, physical.targetId);
  assert.match(String(physical.operationId), uuid);
  assert.match(String(physical.handoffTurnId), uuid);
  assert.equal(physical.sourceStopped, true);
  assert.equal(physical.actualCallbacksAndConsumingCloses, true);
}
/** Compare Docker UTC start times at their recorded precision, including fractional seconds. */
function controlStart(receipt: Json, controlId: unknown): string {
  assert.equal(receipt.control, controlId);
  const time = receipt.startedAt;
  assert.ok(typeof time === 'string' && Number.isFinite(Date.parse(time)));
  const parts = /^(\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2})(?:\.(\d{1,9}))?Z$/.exec(time);
  assert.ok(parts);
  return parts[1] + '.' + (parts[2] ?? '').padEnd(9, '0');
}

/** Team permission scope is explicit: two denied API requests, two granted
 * read-only probes, one actual capsule request and physically verified target. */
export function requirePlanOfficeCiTeamAcceptance(
  result: unknown,
  summary: unknown,
  receipt: unknown,
  physical: unknown,
  root: string,
  callerEmployeeId: string,
  employeeId: string,
  viewer: unknown,
  caller: { sessionId: string; nativeThreadId: string }
) {
  const r = object(result),
    s = object(summary),
    p = object(receipt),
    native = object(physical);
  assert.equal(r.status, 0);
  assert.equal(r.acceptedScenario, 'team-plan-move');
  assert.equal(r.baselineReady, true);
  assert.equal(r.planMovesAccepted, true);
  assert.equal(r.teamAccepted, true);
  assert.equal(r.viewerRepairAccepted, true);
  assert.equal(r.evidence, root);
  assert.equal(r.forceAccepted, false);
  assert.equal(r.refreshReuseAccepted, false);
  for (const id of [
    callerEmployeeId,
    employeeId,
    s.id,
    s.callerSessionId,
    p.sessionId,
    p.newSession,
    p.targetOperationId,
  ])
    assert.match(String(id), uuid);
  assert.notEqual(callerEmployeeId, employeeId);
  assert.equal(s.employeeId, employeeId);
  assert.equal(s.callerEmployeeId, callerEmployeeId);
  assert.equal(s.apiDenialsObserved, true);
  assert.equal(s.capsulePositive, true);
  assert.equal(s.callerPreserved, true);
  assert.equal(p.id, s.id);
  assert.equal(s.receipt, 'team-move-' + s.id + '-completed');
  assert.equal(s.physicalReceipt, 'physical-move-' + s.id);
  assert.equal(p.employeeId, employeeId);
  assert.equal(p.callerEmployeeId, callerEmployeeId);
  assert.equal(p.callerSessionId, s.callerSessionId);
  assert.equal(p.callerSessionId, caller.sessionId);
  assert.notEqual(p.sessionId, p.callerSessionId);
  const recovered = object(s.restartRecovered);
  assert.match(String(r.controlId), /^[a-f0-9]{64}$/);
  assert.ok(controlStart(recovered, r.controlId) > controlStart(object(s.restartIssued), r.controlId));
  assert.deepEqual(recovered.sessions, [caller.sessionId, p.sessionId]);
  assert.equal(p.fromAccount, 'ci-plan-a');
  assert.equal(p.toAccount, 'ci-plan-b');
  assert.equal(p.realCapsuleHmac, true);
  assert.equal(p.originalOnly, true);
  assert.equal(p.physicalReceipt, s.physicalReceipt);
  assert.notEqual(p.newSession, p.sessionId);
  assert.notEqual(p.callerContainerId, p.sourceContainerId);
  assert.notEqual(p.callerContainerId, p.targetContainerId);
  for (const id of [p.sourceContainerId, p.targetContainerId, p.callerContainerId])
    assert.match(String(id), /^[a-f0-9]{64}$/);
  assert.equal(native.sourceStopped, true);
  assert.equal(native.sourceId, p.sourceContainerId);
  assert.equal(native.targetId, p.targetContainerId);
  assert.notEqual(native.sourceId, native.targetId);
  assert.equal(native.operationId, p.targetOperationId);
  assert.equal(native.sessionId, p.newSession);
  assert.ok(Number.isSafeInteger(p.sessionGeneration) && Number(p.sessionGeneration) > 0);
  assert.equal(native.sessionGeneration, Number(p.sessionGeneration) + 1);
  assert.match(String(p.nativeThreadId), uuid);
  assert.equal(native.nativeThreadId, p.nativeThreadId);
  assert.equal(native.actualCallbacksAndConsumingCloses, true);
  assert.ok(Array.isArray(s.permissionReceipts) && s.permissionReceipts.length === 4);
  assert.ok(Array.isArray(s.permissionChecks) && s.permissionChecks.length === 4);
  const ids = new Set([s.id]);
  let pid: unknown;
  for (const [i, raw] of s.permissionReceipts.entries()) {
    const v = object(raw),
      denied = i % 2 === 0;
    const checked = object(s.permissionChecks[i]);
    assert.equal(checked.unchangedNativeAndJournals, true);
    assert.equal(checked.actualSdkProcess, true);
    for (const key of Object.keys(v)) assert.equal(checked[key], v[key]);
    assert.match(String(v.id), uuid);
    assert.ok(!ids.has(v.id));
    ids.add(v.id);
    assert.equal(v.callerEmployeeId, callerEmployeeId);
    assert.equal(v.callerSessionId, s.callerSessionId);
    assert.equal(v.employeeId, employeeId);
    assert.equal(v.sessionId, p.sessionId);
    assert.equal(v.scope, denied ? 'team-request' : 'team-pending');
    assert.equal(v.status, denied ? 403 : 200);
    assert.equal(v.code, denied ? 'FORBIDDEN' : null);
    assert.equal(v.success, !denied);
    assert.ok(Number.isSafeInteger(v.namespacePid) && Number(v.namespacePid) > 1);
    if (i) assert.equal(v.namespacePid, pid);
    else pid = v.namespacePid;
  }
  const viewerAcceptance = requirePlanOfficeViewerAcceptance(viewer, {
    controlId: r.controlId,
    callerEmployeeId,
    callerSessionId: caller.sessionId,
    callerThreadId: caller.nativeThreadId,
    callerPid: pid,
    employeeId,
    sessionId: p.newSession,
    sessionGeneration: native.sessionGeneration,
    operationId: p.targetOperationId,
    containerId: p.targetContainerId,
    nativeThreadId: p.nativeThreadId,
    pane: native.pane,
  });
  return {
    ...viewerAcceptance,
    scenarioId: s.id,
    employeeId,
    callerEmployeeId,
    teamAccepted: true,
    teamManagePlansGrantRevocationAccepted: true,
    originalEmployeeTerminalsRecoveredAfterControlRestart: true,
    ordinarySelfAccepted: false,
    selfRoundtripAccepted: false,
    forceAccepted: false,
    agentForceAccepted: false,
    exhaustedSourceAccepted: false,
    deadViewerAccepted: false,
    permissionMatrixAccepted: false,
    officeReentryAccepted: false,
  };
}
function save(file: string, value: unknown) {
  const fd = fs.openSync(file, 'wx', 0o600);
  try {
    fs.writeFileSync(fd, JSON.stringify(value, null, 2) + '\n');
    fs.fsyncSync(fd);
  } finally {
    fs.closeSync(fd);
  }
}
const diagnosticPhases = new Set([
  'staged',
  'office-issued',
  'office-ready',
  'pool-issued',
  'pool-ready',
  'destination-issued',
  'destination-ready',
  'start-issued',
  'container-running',
  'resources-issued',
  'resources-ready',
  'identity-issued',
  'identity-ready',
  'provider-issued',
  'ready',
  'pending',
  'held',
  'waiting',
  'creating',
  'starting',
  'checking',
  'stopping',
  'executing',
  'completed',
  'failed',
  'recovery-required',
  'reauthorize-required',
  'rejected',
  'cancelled',
  'expired',
  'unknown',
]);
const diagnosticCodes = new Set([
  'BAD_REQUEST',
  'CONFLICT',
  'CAPACITY',
  'UNAUTHORIZED',
  'FORBIDDEN',
  'NOT_FOUND',
  'INTERNAL_ERROR',
  'INVALID_INPUT',
  'SESSION_BUSY',
  'ALREADY_EXISTS',
  'RATE_LIMITED',
  'OPERATION_FAILED',
  'PASSWORD_CHANGE_REQUIRED',
  'USER_EXISTS',
  'USER_NOT_FOUND',
  'LAST_ADMIN',
]);
/** A move or request that failed with no coded refusal: its reason was free text, which is never published. */
const UNCODED = 'uncoded';
const failedMoveKinds = new Set(['canonical-move', 'canonical-request']);
const moveFailureKinds = new Set([...failedMoveKinds, 'request-status']);
// The supervisor can close a held move before CI reads its journal. Keep the
// reason for that hold only when it is one of the product's fixed sentences.
const moveFailureReasons = new Map([
  ['The employee did not yield before the deadline', 'source-idle-deadline'],
  ['The cooperative source viewer is unavailable', 'source-viewer-unavailable'],
  ['The cooperative source has no protected composer', 'source-composer-unavailable'],
  ['The cooperative source scope changed', 'source-scope-changed'],
  ['The original source continuation changed', 'source-continuation-changed'],
  ['The actual source permission or recipe changed', 'source-recipe-changed'],
  ['The stopped source recipe changed', 'stopped-source-recipe-changed'],
  ['The selected account material changed after reservation', 'account-snapshot-changed'],
  ['The Docker plan requester or permission changed', 'requester-changed'],
  ['The current protected worker/client pairing cannot install and verify plan generations', 'plan-protocol-unconfirmed'],
  ['The packaged native plan protocol is unavailable', 'plan-protocol-unavailable'],
  ['The original shared pool must be reconciled first', 'source-pool-reconcile'],
  ['The original source STOP reply is unconfirmed', 'source-stop-unconfirmed'],
  ['The original target binding or recipe changed', 'target-recipe-changed'],
  ['The target account status is unconfirmed', 'target-account-unconfirmed'],
  ['The selected account is not authenticated', 'target-account-unauthenticated'],
  ['The existing candidate is not at its verified composer', 'target-composer-unconfirmed'],
  ['The original handoff outcome is unconfirmed; it will not be typed again', 'handoff-unconfirmed'],
  ['A fresh target view is required before handoff', 'handoff-view-unavailable'],
  ['The verified target viewer changed', 'target-view-changed'],
  ['The published target viewer is unavailable', 'target-original-view-unavailable'],
  ['The target application viewer is unavailable', 'target-view-unavailable'],
  ['The target provider has no protected composer', 'target-composer-unavailable'],
  ['The original target publication failed', 'target-publication-failed'],
  ['The original target publication is unavailable', 'target-publication-unavailable'],
  ['The original published target reader cannot be renewed', 'target-view-renewal-unavailable'],
]);
function closedMoveFailure(reason: string): string | undefined {
  if (reason.slice(0, 600).endsWith(' is up and working on a turn; the move is finished at its next idle composer'))
    return 'target-working';
  if (reason.slice(0, 600).includes("That choice is the owner's, so the office has not answered it."))
    return 'target-owner-decision';
  if (reason.slice(0, 600).includes('The office never answers a sign-in prompt:'))
    return 'target-sign-in';
  return moveFailureReasons.get(reason);
}
const supervisorClosePrefix =
  "Closed by the office on the owner's standing rule (company setting supervisorAutoRepair), because it could " +
  'not be finished. It had stopped with: ';
const moveMilestones = new Set([
  'reserved', 'material-staged', 'source-stop-issued', 'source-stopped',
  'target-work', 'provider-issued', 'company-published', 'target-ready', 'handoff-issued', 'handoff-submitted',
]);
function closedMoveMilestone(cursor: Json): string | undefined {
  if (!Object.hasOwn(cursor, 'seed') || cursor.purpose !== 'docker-plan-replacement-v1') return undefined;
  const handoff = diagnosticSnapshot(cursor.handoff, ['phase']).phase;
  if (handoff === 'submitted') return 'handoff-submitted';
  if (handoff === 'issued') return 'handoff-issued';
  if (diagnosticSnapshot(cursor.work, ['phase']).phase === 'ready') return 'target-ready';
  if (diagnosticSnapshot(cursor.companyPublication, ['phase']).phase === 'published') return 'company-published';
  if (diagnosticSnapshot(cursor.paidDispatch, ['phase']).phase === 'issued') return 'provider-issued';
  if (cursor.work && typeof cursor.work === 'object' && !Array.isArray(cursor.work)) return 'target-work';
  const stop = diagnosticSnapshot(cursor.sourceStop, ['phase']).phase;
  if (stop === 'closed') return 'source-stopped';
  if (stop === 'issued') return 'source-stop-issued';
  if (cursor.material && typeof cursor.material === 'object' && !Array.isArray(cursor.material)) return 'material-staged';
  return 'reserved';
}
const providerRecoveryPhases = new Set([
  'reserved', 'stopIssued', 'stopped', 'startIssued', 'freshObserved', 'adopted', 'finished', 'abandoned',
]);
const providerRecoveryLaunches = new Set(['resume-decision', 'other-resume', 'fresh-session', 'fresh-recovery']);
const providerRecoverySavedStates = new Set(['unavailable', 'changed', 'idle', 'busy', 'stopped', 'held', 'unknown']);
const pendingProbeStages = new Set([
  'hook-stop', 'hook-wake', 'hook-prompt', 'hook-context', 'plans', 'move-list', 'move-status', 'move-approve',
]);
const diagnosticKinds = new Set([
  'recovery-status',
  'request-status',
  'canonical-continuation',
  'canonical-request',
  'canonical-move',
  'begin-unconfirmed',
  'owner-refusal',
]);
function diagnosticSnapshot(value: unknown, keys: readonly string[]): Json {
  const snapshot: Json = {};
  if (!value || typeof value !== 'object' || Array.isArray(value)) return snapshot;
  for (const key of keys) {
    try {
      snapshot[key] = (value as Json)[key];
    } catch {
      /* An unreadable field supplies no public diagnostic. */
    }
  }
  return snapshot;
}
/** Capture the real child result without promoting messages, paths or args. */
export function planOfficeCiSpawnDiagnostic(value: unknown): Json {
  const result = diagnosticSnapshot(value, ['status', 'signal', 'error']);
  const error = diagnosticSnapshot(result.error, ['name', 'code']);
  return planOfficeCiFailureDiagnostic(
    { status: result.status, signal: result.signal, errorName: error.name, errorCode: error.code },
    []
  ).child;
}
/** Explicit projection only: even a public DTO's message/error/stack can contain credentials. */
export function planOfficeCiFailureDiagnostic(child: unknown, observations: readonly unknown[], instance?: string) {
  const c = diagnosticSnapshot(child, ['status', 'signal', 'errorName', 'errorCode', 'startup', 'build']);
  const childStatus: Json = {};
  if (c.status === null || (Number.isInteger(c.status) && Number(c.status) >= 0 && Number(c.status) <= 255))
    childStatus.status = c.status;
  if (
    c.signal === null ||
    (typeof c.signal === 'string' &&
      ['SIGTERM', 'SIGKILL', 'SIGABRT', 'SIGSEGV', 'SIGINT', 'SIGPIPE'].includes(c.signal))
  )
    childStatus.signal = c.signal;
  if (
    typeof c.errorName === 'string' &&
    ['Error', 'TimeoutError', 'AbortError', 'TypeError', 'RangeError'].includes(c.errorName)
  )
    childStatus.errorName = c.errorName;
  if (typeof c.errorCode === 'string' && ['ETIMEDOUT', 'ENOBUFS', 'ENOENT', 'EACCES'].includes(c.errorCode))
    childStatus.errorCode = c.errorCode;
  const operations = observations.slice(-16).flatMap((value) => {
    if (!value || typeof value !== 'object' || Array.isArray(value)) return [];
    const v = diagnosticSnapshot(value, [
      'kind',
      'id',
      'employeeId',
      'sessionId',
      'newSession',
      'phase',
      'movePhase',
      'state',
      'httpStatus',
      'errorCode',
      'error',
      'moveMilestone',
      'providerRecovery',
      'providerLaunches',
      'providerRecoverySavedState',
      'notified',
      'pendingProbe',
    ]);
    if (typeof v.kind !== 'string' || !diagnosticKinds.has(v.kind)) return [];
    const result: Json = { kind: v.kind };
    for (const key of ['id', 'employeeId', 'sessionId', 'newSession'])
      if (typeof v[key] === 'string' && uuid.test(v[key] as string)) result[key] = v[key];
    for (const key of ['phase', 'movePhase', 'state'])
      if (typeof v[key] === 'string' && diagnosticPhases.has(v[key] as string)) result[key] = v[key];
    if (Number.isInteger(v.httpStatus) && Number(v.httpStatus) >= 100 && Number(v.httpStatus) <= 599)
      result.httpStatus = v.httpStatus;
    // The product's own Docker refusal codes are fixed upper-case names (isDockerRefusalCode owns their shape): it
    // admits those and nothing a credential, path or sentence could be.
    if (typeof v.errorCode === 'string' && (diagnosticCodes.has(v.errorCode) || isDockerRefusalCode(v.errorCode)))
      result.errorCode = v.errorCode;
    else if (failedMoveKinds.has(v.kind) && (result.phase === 'recovery-required' || result.phase === 'failed'))
      result.errorCode = UNCODED;
    if (moveFailureKinds.has(v.kind) && typeof v.error === 'string') {
      const closed = v.error.startsWith(supervisorClosePrefix);
      const reason = closedMoveFailure(closed ? v.error.slice(supervisorClosePrefix.length) : v.error);
      if (reason) result.failureReason = reason;
      if (closed) result.supervisorClosed = true;
    }
    if (v.kind === 'canonical-request' && result.phase === 'pending' && result.sessionId && result.employeeId && result.id) {
      if (typeof v.notified === 'boolean') result.notified = v.notified;
      const { stage, state, exitCode } = diagnosticSnapshot(v.pendingProbe, ['stage', 'state', 'exitCode']);
      if (typeof stage === 'string' && pendingProbeStages.has(stage) &&
          (state === 'issued' || state === 'returned' || state === 'failed'))
        result.pendingProbe = {
          stage, state,
          ...(stage === 'hook-wake' && state === 'returned' && (exitCode === 0 || exitCode === 2)
            ? { wakeOffered: exitCode === 2 } : {}),
        };
    }
    if (v.kind === 'canonical-move') {
      if (typeof v.moveMilestone === 'string' && moveMilestones.has(v.moveMilestone))
        result.moveMilestone = v.moveMilestone;
      if (typeof v.providerRecovery === 'string' && providerRecoveryPhases.has(v.providerRecovery))
        result.providerRecovery = v.providerRecovery;
      if (typeof v.providerRecoverySavedState === 'string' && providerRecoverySavedStates.has(v.providerRecoverySavedState))
        result.providerRecoverySavedState = v.providerRecoverySavedState;
      if (Array.isArray(v.providerLaunches)) {
        const launches = [...providerRecoveryLaunches].filter((launch) => (v.providerLaunches as unknown[]).includes(launch));
        if (launches.length) result.providerLaunches = launches;
      }
    }
    return Object.keys(result).length > 1 ? [result] : [];
  });
  const startup = instance ? projectPlanOfficeStartupDiagnostic(c.startup, instance) : undefined;
  let fixtureBuild: ReturnType<typeof projectPlanOfficeBuildDiagnostic>;
  try {
    fixtureBuild = projectPlanOfficeBuildDiagnostic(c.build, instance);
  } catch {
    /* An untrusted getter supplies no public diagnostic. */
  }
  return {
    child: childStatus,
    operations,
    ...(startup ? { startup } : {}),
    ...(fixtureBuild ? { fixtureBuild } : {}),
    observation: operations.length
      ? 'last-known-retained-data'
      : startup
        ? 'last-known-entered-stage'
        : fixtureBuild
          ? fixtureBuild.builder
            ? 'last-known-build-stage'
            : 'last-reported-nix-error'
          : 'unavailable',
  };
}
/** Resource routes put the refusal under error.code. Only the closed diagnostic projection can publish a code. */
function refusalCode(response: unknown): unknown {
  const { errorCode, error } = diagnosticSnapshot(response, ['errorCode', 'error']);
  return errorCode ?? diagnosticSnapshot(error, ['code']).code;
}
/** Fixed files in this run's owned fixture only. Missing/partial evidence is not a reason to replay or sign in. */
export function readPlanOfficeCiFailureState(root: string, employeeId: string): unknown[] {
  if (!uuid.test(employeeId)) return [];
  const read = (relative: string): unknown => {
    let fd: number | undefined;
    try {
      assert.equal(fs.realpathSync(root), root);
      const parent = fs.lstatSync(root);
      assert.ok(parent.isDirectory() && parent.uid === process.getuid!() && (parent.mode & 0o777) === 0o700);
      const file = path.join(root, relative);
      assert.equal(fs.realpathSync(path.dirname(file)), path.dirname(file));
      fd = fs.openSync(file, fs.constants.O_RDONLY | fs.constants.O_NOFOLLOW | fs.constants.O_NONBLOCK);
      const st = fs.fstatSync(fd);
      assert.ok(st.isFile() && st.uid === process.getuid!() && st.nlink === 1 && (st.mode & 0o777) === 0o600);
      assert.ok(st.size > 0 && st.size <= 8 * 1024 ** 2);
      const bytes = Buffer.alloc(st.size + 1),
        length = fs.readSync(fd, bytes, 0, bytes.length, 0);
      assert.equal(length, st.size);
      return JSON.parse(bytes.subarray(0, length).toString('utf8'));
    } catch {
      return undefined;
    } finally {
      if (fd !== undefined) {
        try {
          fs.closeSync(fd);
        } catch {
          /* Best-effort diagnostic read only. */
        }
      }
    }
  };
  const observeRecoverySavedState = (session: string, operation: string): string => {
    const state = diagnosticSnapshot(read('data/state.json'), ['sessions']);
    const value = diagnosticSnapshot(state.sessions, [session])[session];
    if (!value) return 'unavailable';
    const saved = diagnosticSnapshot(value, ['id', 'status', 'docker', 'terminalInputHeld', 'providerDispatchHeld']);
    const docker = diagnosticSnapshot(saved.docker, ['continuation']);
    const continuation = diagnosticSnapshot(docker.continuation, ['employeeId', 'operationId']);
    if (saved.id !== session || continuation.employeeId !== employeeId || continuation.operationId !== operation)
      return 'changed';
    if (saved.terminalInputHeld === true || saved.providerDispatchHeld === true) return 'held';
    return saved.status === 'idle' || saved.status === 'busy' || saved.status === 'stopped' ? saved.status : 'unknown';
  };
  const result: unknown[] = [];
  const observeMove = (move: Json) => {
    const cursor = diagnosticSnapshot(move.dockerReplacement, [
      'purpose', 'seed', 'material', 'sourceStop', 'work', 'paidDispatch', 'companyPublication', 'handoff',
    ]);
    const moveMilestone = closedMoveMilestone(cursor);
    const paid = diagnosticSnapshot(cursor.paidDispatch, ['sessionId', 'operationId']);
    if (!moveMilestone || typeof paid.sessionId !== 'string' || !uuid.test(paid.sessionId) ||
        typeof paid.operationId !== 'string' || !uuid.test(paid.operationId) || paid.sessionId !== move.newSession)
      return { moveMilestone };
    const session = paid.sessionId;
    const journal = diagnosticSnapshot(read('data/boxed-provider-recovery-' + session + '.json'), [
      'version', 'session', 'continuation', 'phase',
    ]);
    const providerRecovery = journal.version === 1 && journal.session === session && journal.continuation === paid.operationId
      ? journal.phase : undefined;
    const fixture = 'workers/' + employeeId + '/home/.fixture';
    const prefix = 'plan-recovery-launch-' + session + '-';
    const providerLaunches: unknown[] = [];
    try {
      const directory = path.join(root, fixture);
      assert.equal(fs.realpathSync(directory), directory);
      for (const name of fs.readdirSync(directory).filter((name) => name.startsWith(prefix)).slice(-16)) {
        if (!name.endsWith('.json') || !uuid.test(name.slice(prefix.length, -5))) continue;
        const row = diagnosticSnapshot(read(fixture + '/' + name), ['version', 'session', 'launch']);
        if (row.version === 1 && row.session === session) providerLaunches.push(row.launch);
      }
    } catch {
      /* The SDK fixture may not have started in the target. */
    }
    return {
      moveMilestone,
      providerRecovery,
      providerLaunches,
      // A published target can stall before the recovery fixture ever runs.
      // Report only the bounded state of that same employee, session and operation.
      ...(providerLaunches.includes('resume-decision') ||
        (moveMilestone === 'company-published' && (move.phase === 'recovery-required' || move.phase === 'failed'))
        ? { providerRecoverySavedState: observeRecoverySavedState(session, paid.operationId) }
        : {}),
    };
  };
  // Keep only the last callback of the publication that produced this target's turn.
  // A replacement can reuse a PID. Never choose between publications by file age.
  const pendingProbe = (session: unknown) => {
    if (typeof session !== 'string' || !uuid.test(session)) return;
    const fixture = 'workers/' + employeeId + '/home/.fixture';
    const directory = path.join(root, fixture);
    try {
      assert.equal(fs.realpathSync(directory), directory);
      const names = fs.readdirSync(directory);
      if (names.length > 512) return;
      const prefix = 'plan-turn-' + session + '-';
      const publishers = new Map<string, string>();
      for (const name of names) {
        if (!name.startsWith(prefix)) continue;
        const match = /^([1-9]\d{0,9})-([a-f0-9-]{36})-(?:0|[1-9]\d{0,9})\.json$/.exec(name.slice(prefix.length));
        if (!match || !uuid.test(match[2]!)) continue;
        publishers.set(match[1] + '-' + match[2], name);
      }
      if (publishers.size !== 1) return;
      const [publisher, turn] = [...publishers][0]!;
      const row = diagnosticSnapshot(read(fixture + '/' + turn), ['version', 'purpose', 'employeeId', 'sessionId', 'namespacePid']);
      if (row.version !== 1 || row.purpose !== 'synthetic-plan-provider-turn-v1' || row.employeeId !== employeeId ||
          row.sessionId !== session || row.namespacePid !== Number(publisher.split('-')[0])) return;
      const marker = 'plan-diagnostic-' + publisher + '-';
      const probes = names.filter((name) => name.startsWith(marker) && /^(?:0|[1-9]\d{0,9})\.json$/.test(name.slice(marker.length)));
      const sequence = (name: string) => Number(name.slice(marker.length, -5));
      const latest = probes.sort((a, b) => sequence(b) - sequence(a))[0];
      if (!latest) return;
      const probe = diagnosticSnapshot(read(fixture + '/' + latest),
        ['version', 'purpose', 'namespacePid', 'stage', 'state', 'exitCode']);
      if (probe.version === 1 && probe.purpose === 'synthetic-plan-provider-diagnostic-v1' &&
          probe.namespacePid === row.namespacePid) return probe;
    } catch {
      // Missing or changing observations cannot confirm a callback.
    }
    return undefined;
  };
  const add = (raw: unknown, kind: string) => {
    if (!raw || typeof raw !== 'object') return;
    const v = raw as Json,
      request = v.request as Json | undefined,
      operation =
        v.operation && typeof v.operation === 'object' && !Array.isArray(v.operation)
          ? (v.operation as Json)
          : undefined;
    if (v.employeeId !== employeeId) return;
    if (operation && Object.hasOwn(operation, 'employeeId') && operation.employeeId !== employeeId) return;
    result.push({
      kind,
      id: v.operationId ?? operation?.operationId ?? v.id ?? request?.operationId,
      employeeId,
      sessionId: v.sessionId ?? operation?.sessionId ?? v.oldSession ?? request?.sessionId,
      newSession: v.newSession,
      phase: operation?.phase ?? v.phase,
      movePhase: v.movePhase,
      state: operation?.state ?? v.state,
      httpStatus: v.httpStatus,
      error: v.error,
      ...(kind === 'canonical-move' ? observeMove(v) : {}),
      ...(kind === 'canonical-request' && v.phase === 'pending'
        ? { notified: v.notified, pendingProbe: pendingProbe(v.sessionId) } : {}),
      errorCode:
        operation?.code ?? operation?.errorCode ?? v.errorCode ?? v.code ?? (v.startRefusal as Json | undefined)?.code,
    });
  };
  try {
    // Retain only the latest bounded public observation receipts; never read intent latches or auth files.
    const files = fs
      .readdirSync(root)
      .filter((name) =>
        /^(?:original-\d+-[a-f0-9-]{36}|status-[a-f0-9-]{36}-(?:(?:absent-|timeout-)?\d+))\.json$/.test(name)
      )
      .slice(-512)
      .sort((a, b) => fs.lstatSync(path.join(root, a)).mtimeMs - fs.lstatSync(path.join(root, b)).mtimeMs)
      .slice(-8);
    for (const name of files) {
      const value = read(name);
      if (!value || typeof value !== 'object' || Array.isArray(value)) continue;
      const v = value as Json;
      // The owned filename can supply missing scope, but must never relabel a supplied foreign employee.
      if (Object.hasOwn(v, 'employeeId') && v.employeeId !== employeeId) continue;
      // Original policy selections carry their public phase/state/code in operation, not at the top level.
      if (name.startsWith('original-') && name.endsWith('-' + employeeId + '.json') && value)
        add({ ...value, employeeId }, 'recovery-status');
      else if (name.startsWith('status-')) {
        if (typeof v.id === 'string' && uuid.test(v.id) && name.startsWith('status-' + v.id + '-'))
          add(
            { ...v, employeeId, ...(name.includes('-absent-') ? { httpStatus: 404, state: 'unknown' } : {}) },
            'request-status'
          );
      }
    }
  } catch {
    /* A missing or changing observation directory remains explicitly unconfirmed. */
  }
  const company = read('data/company.json') as Json | undefined;
  for (const row of (Array.isArray(company?.dockerEmployeeContinuations)
    ? company.dockerEmployeeContinuations
    : []
  ).slice(-4))
    add(row, 'canonical-continuation');
  for (const [file, kind] of [
    ['plan-requests.json', 'canonical-request'],
    ['plan-moves.json', 'canonical-move'],
  ]) {
    const rows = read('data/' + file);
    if (Array.isArray(rows)) for (const row of rows.slice(-4)) add(row, kind);
  }
  // The one request that begins the original laptop set-up, when its reply was not a confirmed success. A refusal
  // carries its HTTP status and code: without them a refused begin reads as an unexplained assertion at the first
  // observation, with nothing recorded to project. A reply that did not arrive in the driver's wait carries neither;
  // the set-up of a laptop usually outlasts that wait and is then only observed, so that entry alone is no failure.
  const begin = read('begin-unconfirmed-' + employeeId + '.json') as Json | undefined;
  if (begin && typeof begin === 'object' && !Array.isArray(begin)) {
    result.push({
      kind: 'begin-unconfirmed',
      id: begin.operationId,
      employeeId,
      httpStatus: begin.httpStatus,
      errorCode: refusalCode(begin.response),
    });
  }
  const refusal = read('owner-api-refused.json') as Json | undefined;
  if (refusal)
    result.push({
      kind: 'owner-refusal',
      httpStatus: refusal.status,
      errorCode: refusalCode(refusal.response),
    });
  return result;
}
/** Keep Nix's verbose stderr in runner-private storage. JSON replies and the
 * other child commands still use their existing bounded pipes. */
export function spawnPlanOfficeCiChild(
  program: string,
  argv: string[],
  options: SpawnSyncOptionsWithStringEncoding,
  stderrFile?: string
) {
  if (!stderrFile) return spawnSync(program, argv, options);
  const stderr = fs.openSync(stderrFile, 'wx', 0o600);
  try {
    return spawnSync(program, argv, { ...options, stdio: ['pipe', 'pipe', stderr] });
  } finally {
    fs.closeSync(stderr);
  }
}

export async function runPlanOfficeCi(args: readonly string[], env = process.env) {
  const selection = requireHostedPlanOffice(args, env);
  assert.ok(process.getuid!() > 0 && process.getgid!() > 0);
  const source = fileURLToPath(new URL('../../..', import.meta.url));
  const instance = randomBytes(16).toString('hex'),
    namespace = planOfficeCiNamespace(instance);
  const evidence = path.join(env.RUNNER_TEMP!, namespace);
  fs.mkdirSync(evidence, { mode: 0o700 });
  const dockerConfig = path.join(evidence, 'docker-config');
  fs.mkdirSync(dockerConfig, { mode: 0o700 });
  const published = createPlanOfficeCiPublishedDirectory(source, selection);
  let serial = 0,
    lastStage = 'admission';
  let lastChild: Json | undefined;
  let ownedEmployeeIds: string[] = [];
  const run = (label: string, program: string, argv: string[], timeout = 120000) => {
    lastStage = label;
    lastChild = undefined;
    console.log('Plan office: ' + label);
    const key = String(++serial).padStart(3, '0') + '-' + label;
    save(path.join(evidence, key + '-intent.json'), { program, argv });
    const stderrFile =
      label === 'build-fixture-inputs' || label === 'build-control'
        ? path.join(evidence, key + '-stderr.log')
        : undefined;
    const result = spawnPlanOfficeCiChild(
      program,
      argv,
      {
        cwd: source,
        encoding: 'utf8',
        timeout,
        maxBuffer: 32 * 1024 * 1024,
        env: { ...env, DOCKER_CONFIG: dockerConfig, DOCKER_HOST: 'unix:///var/run/docker.sock' },
      },
      stderrFile
    );
    lastChild = {
      ...planOfficeCiSpawnDiagnostic(result),
      ...(label === 'actual-' + selection ? { startup: readPlanOfficeStartupDiagnostic(result.stdout, instance) } : {}),
    };
    // Raw replies can contain synthetic passwords/tokens. They stay outside artifacts and console logs.
    save(path.join(evidence, key + '-result.json'), {
      status: result.status,
      signal: result.signal,
      errorName: result.error?.name,
      stdout: result.stdout,
      ...(stderrFile ? { stderrFile } : { stderr: result.stderr }),
    });
    if (stderrFile && (result.error || result.signal || result.status !== 0)) {
      lastChild = { ...lastChild, build: readPlanOfficeBuildDiagnosticFile(stderrFile, instance) };
    }
    assert.equal(result.error, undefined, label + ' outcome unconfirmed');
    assert.equal(result.signal, null, label + ' interrupted');
    assert.equal(result.status, 0, label + ' failed; private raw replies are not published');
    return result.stdout;
  };
  const docker = (label: string, argv: string[], timeout?: number) =>
    run(label, 'docker', ['--host', 'unix:///var/run/docker.sock', ...argv], timeout);
  const build = (label: string, expression: string, output: string, timeout = 45 * 60_000) =>
    run(
      label,
      'nix',
      [
        'build',
        '--expr',
        expression,
        '--log-format',
        'internal-json',
        '--no-write-lock-file',
        '--max-jobs',
        '2',
        '--cores',
        '2',
        '--out-link',
        output,
        '-L',
      ],
      timeout
    );
  try {
    const head = run('head', 'git', ['rev-parse', 'HEAD']).trim();
    run('tracked-entry', 'git', [
      'ls-files',
      '--error-unmatch',
      'apps/web/scripts/plan-office-ci.mts',
      'nix/ci-plan-office-inputs.nix',
    ]);
    assert.equal(run('clean', 'git', ['status', '--porcelain', '--untracked-files=no']), '');
    const archived = object(
      JSON.parse(run('archive-source', 'nix', ['flake', 'archive', '--json', '--no-write-lock-file', source]))
    );
    assert.match(String(archived.path), /^\/nix\/store\/[a-z0-9]{32}-source$/);
    const locked = object(
      JSON.parse(
        run('lock-source', 'nix', ['flake', 'metadata', '--json', '--no-write-lock-file', String(archived.path)])
      )
    );
    const lockedValue = object(locked.locked);
    assert.equal(lockedValue.type, 'path');
    assert.equal(lockedValue.path, archived.path);
    assert.match(String(lockedValue.narHash), /^sha256-[A-Za-z0-9+/]+=*$/);
    assert.ok(String(locked.url).startsWith('path:' + archived.path + '?'));
    // The image job runs the checked package build. This fixture needs the
    // same compilation and installation, followed by its own Docker checks.
    const expression = `let source = builtins.getFlake ${JSON.stringify(locked.url)};
      pkgs = import (source.outPath + "/nix/build-policy.nix") {
        pkgs = import source.inputs.nixpkgs { system = "x86_64-linux"; };
        runChecks = false;
      };
      src = import (source.outPath + "/nix/source-filter.nix") { inherit (pkgs) lib; src = source.outPath; };
      in import (source.outPath + "/nix/ci-plan-office-inputs.nix") {
        inherit pkgs src;
        dependencyConsole = source.legacyPackages.x86_64-linux.unchecked.console;
        imageNamespace = ${JSON.stringify(namespace)};
      }`;
    const stage = path.join(evidence, 'inputs');
    build('build-fixture-inputs', '(' + expression + ').stage', stage, 165 * 60_000);
    const metadata = object(JSON.parse(fs.readFileSync(path.join(stage, 'metadata.json'), 'utf8')));
    const ids: Record<string, string> = {};
    const load = (role: string, archive: string) => {
      const tag = namespace + '-' + role + ':latest';
      assert.equal(docker('tag-absent-' + role, ['image', 'ls', '--quiet', '--filter', 'reference=' + tag]).trim(), '');
      const file = fs.realpathSync(archive),
        stat = fs.statSync(file);
      assert.ok(file.startsWith('/nix/store/') && stat.isFile() && stat.uid === 0 && (stat.mode & 0o222) === 0);
      // Full archived size, including already-known layers, can consume daemon staging/chain storage.
      const free = fs.statfsSync(evidence);
      assert.ok(
        free.bavail * free.bsize > 3 * 1024 ** 3 + 5 * stat.size,
        'Insufficient disposable runner disk reserve'
      );
      ids[role] = loadPlanOfficeCiImage(role, file, namespace, docker);
    };
    for (const role of ['source', 'worker', 'helper']) load(role, path.join(stage, role + '.tar.gz'));
    const control = path.join(evidence, 'control-image');
    build(
      'build-control',
      '(' +
        expression +
        ').mkControl ' +
        `{ workerImageId = ${JSON.stringify(ids.worker)}; sourceImageIds = [${JSON.stringify(ids.source)}]; helperImageId = ${JSON.stringify(ids.helper)}; }`,
      control
    );
    load('control', control);
    const contract = planOfficeCiContract(metadata, instance, ids, selection);
    ownedEmployeeIds = contract.bootstrap.employees.map((employee) => employee.employeeId);
    const file = path.join(evidence, 'contract.json');
    save(file, contract);
    assert.equal(run('head-current', 'git', ['rev-parse', 'HEAD']).trim(), head);
    assert.equal(run('clean-current', 'git', ['status', '--porcelain', '--untracked-files=no']), '');
    const runtime = String(metadata.runtimePath);
    const runtimeMetadata = object(JSON.parse(fs.readFileSync(path.join(runtime, 'metadata.json'), 'utf8')));
    const stdout = run(
      'actual-' + selection,
      String(runtimeMetadata.nodeExecutable),
      [
        path.join(runtime, 'lib/reverie/test/fixtures/plan-office-canary.mjs'),
        '--contract',
        file,
        '--diagnostic-instance',
        instance,
      ],
      selection === 'self-provider-recovery' ? 35 * 60_000 : 600000
    );
    const root = path.join(evidence, 'office-' + instance);
    let acceptance: Json;
    if (selection === 'team-plan-move') {
      const summary = object(JSON.parse(fs.readFileSync(path.join(root, 'team-plan-move-completed.json'), 'utf8')));
      assert.match(String(summary.id), uuid);
      acceptance = requirePlanOfficeCiTeamAcceptance(
        JSON.parse(stdout),
        {
          ...summary,
          restartIssued: JSON.parse(fs.readFileSync(path.join(root, 'team-control-restart-issued.json'), 'utf8')),
          restartRecovered: JSON.parse(fs.readFileSync(path.join(root, 'team-control-restart-recovered.json'), 'utf8')),
        },
        JSON.parse(fs.readFileSync(path.join(root, 'team-move-' + summary.id + '-completed.json'), 'utf8')),
        JSON.parse(fs.readFileSync(path.join(root, 'physical-move-' + summary.id + '.json'), 'utf8')),
        root,
        contract.bootstrap.employees[0]!.employeeId,
        contract.bootstrap.employees[1]!.employeeId,
        JSON.parse(fs.readFileSync(path.join(root, 'team-viewer-repair-completed.json'), 'utf8')),
        contract.bootstrap.employees[0]!
      );
    } else {
      const proof = JSON.parse(fs.readFileSync(path.join(root, 'first-self-move-completed.json'), 'utf8'));
      let roundtrip: { returned: unknown; summary: unknown; physical?: unknown } | undefined;
      if (selection !== 'ordinary-self' && selection !== 'self-provider-recovery') {
        const ownerForce = selection === 'self-owner-force';
        const agentForce = selection === 'self-agent-force';
        const summary = object(
          JSON.parse(
            fs.readFileSync(
              path.join(
                root,
                ownerForce
                  ? 'self-owner-force-completed.json'
                  : agentForce
                    ? 'self-agent-force-completed.json'
                    : 'self-roundtrip-completed.json'
              ),
              'utf8'
            )
          )
        );
        assert.match(String(summary.returnMoveId), uuid);
        roundtrip = {
          summary,
          returned: JSON.parse(
            fs.readFileSync(
              path.join(
                root,
                (ownerForce ? 'owner-force-move-' : agentForce ? 'agent-force-move-' : 'self-move-') +
                  summary.returnMoveId +
                  '-completed.json'
              ),
              'utf8'
            )
          ),
          ...(ownerForce || agentForce
            ? {
                physical: JSON.parse(
                  fs.readFileSync(path.join(root, 'physical-move-' + summary.returnMoveId + '.json'), 'utf8')
                ),
              }
            : {}),
        };
      }
      if (selection === 'self-provider-recovery') assert.match(String(proof.id), uuid);
      acceptance = requirePlanOfficeCiAcceptance(
        JSON.parse(stdout),
        proof,
        root,
        contract.bootstrap.employees[0]!.employeeId,
        selection,
        roundtrip,
        selection === 'self-provider-recovery' ? {
          restart: JSON.parse(fs.readFileSync(path.join(root, 'provider-recovery-restart-' + proof.id + '.json'), 'utf8')),
          completion: JSON.parse(fs.readFileSync(path.join(root, 'provider-recovery-completed.json'), 'utf8')),
          physical: JSON.parse(fs.readFileSync(path.join(root, 'physical-move-' + proof.id + '.json'), 'utf8')),
        } : undefined
      );
    }
    save(path.join(published, 'result.json'), {
      status: 0,
      head,
      namespace,
      ...acceptance,
      recoveryMatrixAccepted: false,
    });
  } catch {
    // Publish a closed diagnostic only. Do not serialize exceptions, raw replies, owner cookies or fixture homes.
    save(path.join(published, 'failure.json'), {
      status: 1,
      namespace,
      failedStage: lastStage,
      ordinarySelfAccepted: false,
      selfRoundtripAccepted: false,
      selectedScenario: selection,
      diagnostic: planOfficeCiFailureDiagnostic(
        lastChild,
        ownedEmployeeIds.flatMap((employeeId) =>
          readPlanOfficeCiFailureState(path.join(evidence, 'office-' + instance), employeeId)
        ),
        instance
      ),
    });
    throw Error('Actual ' + selection + ' plan acceptance failed at ' + lastStage);
  }
}
if (process.argv[1] && import.meta.url === pathToFileURL(fs.realpathSync(process.argv[1])).href)
  await runPlanOfficeCiSuite(process.argv.slice(2));
