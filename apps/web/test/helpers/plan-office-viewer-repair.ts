/** Test-office only. Receipts are closed observations, never product authority.
 * The hosted driver must join them to independent physical provider/client reads. */
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { execFileSync } from 'node:child_process';
import { createHash, randomUUID } from 'node:crypto';
import { fileURLToPath } from 'node:url';
import { setTimeout as wait } from 'node:timers/promises';
import { z } from 'zod';
import { frontLaunch } from '../../src/rust-front/launch.js';
import { resolveAgentContext } from '../../src/cli-agent.js';
import { viewerRecoveryStatus } from '../../src/cli-agent-viewer.js';
import { dockerProviderProbeArguments } from '../../src/docker-employee-provider-view-native.js';
import { LEGACY as boxedCanary } from '../fixtures/boxed-canary-fixture-contract.mjs';
import { PlanOfficeForceChild, planOfficeForceChildArgs } from './plan-office-force-child.js';
import {
  PLAN_OFFICE_STARTUP_PREFIX,
  PLAN_OFFICE_WEBSITE_CLIENT_STAGES,
  planOfficeStartupDiagnostic,
  readPlanOfficeStartupDiagnostic,
  type PlanOfficeStartupCheckpoint,
} from './plan-office-startup-diagnostic.js';
import { planOfficeViewerProgress } from './plan-office-client-argv.js';
import { viewerChecks, viewerDiagnosticKey } from '../../src/docker-viewer-diagnostic.js';

/** The Office's private debug stream is untrusted. Only a fixed checkpoint
 * for this session may leave the fixture, and only on an already failed run. */
export function lastMissingViewerCheck(log: string, sessionId: string) {
  const key = viewerDiagnosticKey(sessionId);
  for (const line of log.split('\n').reverse()) {
    const match = /^REVERIE-VIEWER [1-9]\d*: ([a-f0-9]{64}) (.*)$/.exec(line);
    if (match?.[1] !== key) continue;
    const step = viewerChecks.find(value => value === match[2]);
    return step && (`team-viewer-no-client-${step}` as const);
  }
  return undefined;
}

/** The raw readonly facts of one file, as the hosted observer reads them. */
export interface DockerViewerFileStat {
  readonly dev: string;
  readonly ino: string;
  readonly rdev: string;
  readonly uid: number;
  readonly gid: number;
  readonly mode: number;
  readonly size: string;
  readonly changed: string;
  readonly modified: string;
}
export interface DockerViewerExecutableObservation {
  readonly path: string;
  readonly stat: DockerViewerFileStat;
  readonly parents: readonly { readonly path: string; readonly uid: number; readonly mode: number }[];
}
export type DockerViewerSocketObservation = DockerViewerExecutableObservation;
export interface DockerViewerExecutablePin extends DockerViewerExecutableObservation {
  readonly entry: DockerViewerExecutableObservation;
  readonly argv0: string;
}
export const DOCKER_VIEWER_EXECUTABLES = ['/bin/docker', '/bin/bash', '/bin/tmux'] as const;
export type DockerViewerExecutable = (typeof DOCKER_VIEWER_EXECUTABLES)[number];
export interface DockerViewerManifestObservation extends DockerViewerExecutableObservation {
  readonly text: string;
}
/** One process as the hosted observer reads it from `/proc`: the same evidence the terminal owner reads
 * (`reverie_contracts::docker_viewer::Observation`). DATA, never authority. */
export interface DockerViewerProcessObservation {
  readonly procfs: number;
  readonly selfStat: string;
  readonly selfNamespace: string;
  readonly namespace: string;
  readonly directoryUid: number;
  readonly stat: string;
  readonly statAfter: string;
  readonly status: string;
  readonly statusAfter: string;
  readonly namespaceAfter: string;
  readonly cmdline: Buffer;
  readonly exe: string;
  readonly exeStat: DockerViewerFileStat;
  readonly executables: Readonly<Record<DockerViewerExecutable, DockerViewerExecutablePin>>;
  readonly manifest: DockerViewerManifestObservation;
}
const viewerPin = z.object({ entry: z.string().min(1), executable: z.string().min(1), argv0: z.string().min(1) }).strict();
const viewerManifest = z
  .object({
    version: z.literal(1),
    purpose: z.literal('reverie-docker-viewer-executables-v1'),
    executables: z.object({ '/bin/docker': viewerPin, '/bin/bash': viewerPin, '/bin/tmux': viewerPin }).strict(),
  })
  .strict();
function observedFile(stat: fs.BigIntStats): DockerViewerFileStat {
  return {
    dev: String(stat.dev),
    ino: String(stat.ino),
    rdev: String(stat.rdev),
    uid: Number(stat.uid),
    gid: Number(stat.gid),
    mode: Number(stat.mode),
    size: String(stat.size),
    changed: String(stat.ctimeNs),
    modified: String(stat.mtimeNs),
  };
}
function readBounded(file: string, maximum: number, owner = process.getuid!()): Buffer {
  const fd = fs.openSync(file, fs.constants.O_RDONLY | fs.constants.O_NOFOLLOW | fs.constants.O_NONBLOCK);
  try {
    const stat = fs.fstatSync(fd);
    assert.ok(stat.isFile() && stat.uid === owner);
    const out = Buffer.alloc(maximum + 1);
    let offset = 0;
    for (;;) {
      const count = fs.readSync(fd, out, offset, out.length - offset, null);
      offset += count;
      assert.ok(offset <= maximum);
      if (count === 0) return out.subarray(0, offset);
    }
  } finally {
    fs.closeSync(fd);
  }
}
function parentsOf(canonical: string) {
  const parents: Array<{ path: string; uid: number; mode: number }> = [];
  for (let parent = path.dirname(canonical); ; parent = path.dirname(parent)) {
    assert.ok(parents.length < 128);
    const stat = fs.lstatSync(parent);
    parents.push({ path: parent, uid: stat.uid, mode: stat.mode });
    if (parent === '/') break;
  }
  return parents;
}
function observedExecutable(file: string): DockerViewerExecutableObservation {
  const canonical = fs.realpathSync(file);
  assert.ok(path.isAbsolute(canonical) && canonical.length <= 4096 && !canonical.includes('\0'));
  return { path: canonical, stat: observedFile(fs.statSync(canonical, { bigint: true })), parents: parentsOf(canonical) };
}
/** The hosted observer's own readonly read of the Office socket. The console no longer reads it. */
export function readDockerViewerSocket(socketPath: string): DockerViewerSocketObservation {
  assert.ok(
    process.platform === 'linux' &&
      path.isAbsolute(socketPath) &&
      path.normalize(socketPath) === socketPath &&
      socketPath.length <= 4096 &&
      !/[\0\r\n]/.test(socketPath)
  );
  return {
    path: fs.realpathSync(socketPath),
    stat: observedFile(fs.lstatSync(socketPath, { bigint: true })),
    parents: parentsOf(socketPath),
  };
}
/** The hosted observer's own readonly `/proc` read of one process. The console no longer reads it: the terminal
 * owner does. The packaged manifest sits beside the console in `lib/reverie/dist`. */
export function readDockerViewerProcess(pid: number): DockerViewerProcessObservation {
  assert.ok(process.platform === 'linux' && Number.isSafeInteger(pid) && pid > 1 && pid <= 2147483647);
  const root = '/proc/' + pid,
    directory = fs.lstatSync(root);
  assert.ok(directory.isDirectory() && directory.uid === process.getuid!());
  const selfStat = readBounded('/proc/self/stat', 8192).toString('utf8'),
    before = readBounded(root + '/stat', 8192).toString('utf8');
  const manifestFile = fileURLToPath(new URL('../../dist/docker-viewer-executables.json', import.meta.url));
  const manifest = { ...observedExecutable(manifestFile), text: readBounded(manifestFile, 16384, 0).toString('utf8') };
  const pins = viewerManifest.parse(JSON.parse(manifest.text));
  const fixed = (name: DockerViewerExecutable): DockerViewerExecutablePin => {
    const pin = pins.executables[name],
      entry = observedExecutable(name),
      leaf = observedExecutable(pin.executable);
    assert.ok(entry.path === pin.entry && leaf.path === pin.executable);
    return { ...leaf, entry, argv0: pin.argv0 };
  };
  return {
    procfs: fs.statfsSync('/proc').type,
    selfStat,
    selfNamespace: fs.readlinkSync('/proc/self/ns/pid'),
    namespace: fs.readlinkSync(root + '/ns/pid'),
    directoryUid: directory.uid,
    stat: before,
    status: readBounded(root + '/status', 65536).toString('utf8'),
    cmdline: readBounded(root + '/cmdline', 262144),
    exe: fs.readlinkSync(root + '/exe'),
    exeStat: observedFile(fs.statSync(root + '/exe', { bigint: true })),
    executables: {
      '/bin/docker': fixed('/bin/docker'),
      '/bin/bash': fixed('/bin/bash'),
      '/bin/tmux': fixed('/bin/tmux'),
    },
    manifest,
    statusAfter: readBounded(root + '/status', 65536).toString('utf8'),
    namespaceAfter: fs.readlinkSync(root + '/ns/pid'),
    statAfter: readBounded(root + '/stat', 8192).toString('utf8'),
  };
}
const uuid = z
    .string()
    .uuid()
    .regex(/^[a-f0-9-]+$/),
  hash = z.string().regex(/^[a-f0-9]{64}$/);
export const planOfficeViewerDigest = (value: string | Buffer) => createHash('sha256').update(value).digest('hex');
const viewerExpectation = z.enum(['allowed', 'denied', 'already-connected']);
export const PlanOfficeViewerCommandInput = z
  .object({
    version: z.literal(1),
    purpose: z.literal('reverie-ci-sdk-viewer-command-v1'),
    id: uuid,
    command: z.enum(['viewer-status', 'reconnect-viewer']),
    expected: viewerExpectation,
    callerEmployeeId: uuid,
    callerSessionId: uuid,
    employeeId: uuid,
    sessionId: uuid,
    sessionGeneration: z.number().int().positive().safe(),
  })
  .strict()
  .refine((value) => value.callerEmployeeId !== value.employeeId && value.callerSessionId !== value.sessionId)
  .refine((value) => value.expected === 'allowed' ||
    (value.command === 'viewer-status' ? value.expected === 'denied' : value.expected === 'already-connected'));
export type PlanOfficeViewerCommandInput = z.infer<typeof PlanOfficeViewerCommandInput>;
const reconnect = z
  .object({
    state: z.enum(['idle', 'connecting', 'connected', 'blocked']),
    reason: z.string().regex(/^[A-Za-z0-9_-]{1,96}$/),
    attempts: z.number().int().min(0).max(1000),
    retryAfterMs: z.number().int().min(0).max(60000),
  })
  .strict();
export const PlanOfficeViewerCommandReceipt = z
  .object({
    version: z.literal(1),
    purpose: z.literal('reverie-ci-sdk-viewer-command-returned-v1'),
    id: uuid,
    command: z.enum(['viewer-status', 'reconnect-viewer']),
    expected: viewerExpectation,
    callerEmployeeId: uuid,
    callerSessionId: uuid,
    employeeId: uuid,
    sessionId: uuid,
    sessionGeneration: z.number().int().positive().safe(),
    namespacePid: z.number().int().min(2),
    child: PlanOfficeForceChild,
    exitCode: z.union([z.literal(0), z.literal(4)]),
    reconnect: reconnect.nullable(),
    stdoutSha256: hash,
    stderrSha256: hash,
  })
  .strict();
export type PlanOfficeViewerCommandReceipt = z.infer<typeof PlanOfficeViewerCommandReceipt>;
export function planOfficeViewerArgs(input: PlanOfficeViewerCommandInput) {
  PlanOfficeViewerCommandInput.parse(input);
  return Object.freeze(['agent', input.command, input.employeeId, '--json']);
}
export function planOfficeViewerPrompt(id: string) {
  uuid.parse(id);
  return { input: 'BOXED_VIEWER_COMMAND_' + id + '\r', useMux: true as const };
}
interface ViewerCommandFiles {
  viewerCommandRecord(kind: 'issued', value: PlanOfficeViewerCommandInput): void;
  viewerCommandRecord(kind: 'returned', value: PlanOfficeViewerCommandReceipt): void;
}
interface ViewerCli {
  (
    args: readonly string[],
    input: undefined,
    context: 'sdk-without-mux',
    observed: (value: PlanOfficeForceChild) => void
  ): Promise<{ exitCode: number | null; signal: string | null; stdout: string; stderr: string }>;
}
/** Invoked only by the current external fake SDK's fixed UUID trigger. The
 * actual adapter clones its inherited environment and deletes ONLY MUX; the
 * existing /proc observer independently attests the post-entry Node child. */
export async function runPlanOfficeViewerCommand(
  unchecked: unknown,
  callerEmployeeId: string,
  files: ViewerCommandFiles,
  cli: ViewerCli,
  env: NodeJS.ProcessEnv = process.env
) {
  const input = PlanOfficeViewerCommandInput.parse(unchecked);
  assert.equal(env.HOME, '/home/agent');
  assert.equal(input.callerEmployeeId, callerEmployeeId);
  assert.ok(env.REVERIE_WORKER_IDENTITY_FILE, 'Actual SDK protected credential required');
  const context = resolveAgentContext(env);
  assert.ok(context.workerIdentity, 'The actual protected SDK reader must select worker identity');
  assert.equal(context.auth, undefined);
  assert.equal(context.selfId, input.callerSessionId);
  const args = planOfficeViewerArgs(input);
  files.viewerCommandRecord('issued', input); // exclusive close before binding GET or repair; never replay
  let child: PlanOfficeForceChild | undefined;
  const reply = await cli(args, undefined, 'sdk-without-mux', (value) => {
    assert.equal(child, undefined, 'One actual SDK CLI child observation only');
    child = PlanOfficeForceChild.parse(value);
  });
  assert.ok(child, 'Unobservable SDK child cannot qualify a returned CLI result');
  assert.equal(child.parentPid, process.pid);
  assert.equal(child.sessionId, input.callerSessionId);
  assert.equal(child.argsDigest, planOfficeViewerDigest(JSON.stringify(planOfficeForceChildArgs(args))));
  assert.equal(child.identityFileDigest, planOfficeViewerDigest(env.REVERIE_WORKER_IDENTITY_FILE));
  assert.equal(reply.signal, null);
  assert.equal(reply.exitCode, input.expected === 'allowed' ? 0 : 4);
  assert.ok(Buffer.byteLength(reply.stdout) <= 65536 && Buffer.byteLength(reply.stderr) <= 65536);
  let status: z.infer<typeof reconnect> | null = null;
  if (input.expected !== 'denied') {
    const result = z
      .object({ state: z.literal('viewer-connected').optional(), reconnect })
      .strict()
      .parse(JSON.parse(reply.stdout));
    status = reconnect.parse(viewerRecoveryStatus(result.reconnect));
    if (input.expected === 'already-connected') {
      // The grant is still live. A refusal without the existing connected
      // viewer's status cannot establish that the request was redundant.
      assert.equal(result.state, undefined);
      assert.equal(planOfficeViewerProgress(status), 'connected');
    } else if (input.command === 'reconnect-viewer') {
      assert.equal(result.state, 'viewer-connected');
      assert.equal(planOfficeViewerProgress(status), 'connected');
    } else assert.equal(result.state, undefined);
  }
  const receipt = PlanOfficeViewerCommandReceipt.parse({
    ...input,
    purpose: 'reverie-ci-sdk-viewer-command-returned-v1',
    namespacePid: process.pid,
    child,
    exitCode: reply.exitCode,
    reconnect: status,
    stdoutSha256: planOfficeViewerDigest(reply.stdout),
    stderrSha256: planOfficeViewerDigest(reply.stderr),
  });
  files.viewerCommandRecord('returned', receipt); // consuming closes precede SDK stdout barrier
  return receipt;
}

/** Ordering port for the mandatory hosted team tail. Tests of this coordinator
 * are source contract checks; only the Driver supplies actual Engine/API ports. */
export interface PlanOfficeViewerRepairPorts {
  entered?: PlanOfficeStartupCheckpoint;
  current(): void;
  grant(enabled: boolean): Promise<void>;
  snapshot(): Promise<unknown>;
  draft(): Promise<void>;
  detach(): Promise<void>;
  observe(): Promise<unknown>;
  unsettled?(): Promise<void>;
  command(
    command: 'viewer-status' | 'reconnect-viewer',
    expected: PlanOfficeViewerCommandInput['expected'],
    id: string
  ): Promise<PlanOfficeViewerCommandReceipt>;
  verify(before: unknown, after: unknown, website: 'replaced' | 'same'): void;
  record(name: string, value: unknown): void;
}
const ownerObservation = reconnect.extend({
  observation: z.enum(['outer-pane-responsive', 'pane-observation-unconfirmed']),
});

/** Read only the original binding. Never turn an in-flight or ambiguous
 * observation into permission for a manual attach, including at timeout. */
async function observeBeforeReconnect(ports: PlanOfficeViewerRepairPorts, initial: z.infer<typeof reconnect>) {
  const first = planOfficeViewerProgress(initial);
  assert.ok(first);
  let started = first !== 'not-attempted';
  let attempts = initial.attempts;
  const limit = 100;
  for (let attempt = 0; attempt < limit; attempt++) {
    ports.current();
    const status = ownerObservation.parse(await ports.observe());
    ports.current();
    const phase = planOfficeViewerProgress(status);
    if (status.observation === 'outer-pane-responsive') {
      if (phase === 'connected') return status;
      if (!started && phase === 'not-attempted') {
        // Give the normal two-second pane watcher one sweep before choosing
        // the manual path. Elapsed time never qualifies a reconnect.
        if (attempt > 0) return status;
        await wait(2250);
        continue;
      }
    }
    // A lifecycle transition can briefly exclude the read-only pane query.
    // Only a subsequent positive observation can complete this path.
    if (first === 'connected' || status.attempts < attempts || phase === 'not-attempted') {
      ports.entered?.('team-viewer-status-regressed');
      throw Error('Viewer repair status went backwards');
    }
    if (status.observation === 'pane-observation-unconfirmed') {
      ports.entered?.('team-viewer-observation-unconfirmed');
      assert.equal(status.state, 'blocked');
      assert.equal(status.reason, 'pane-observation-unconfirmed');
    } else if (phase === 'connecting') {
      ports.entered?.('team-viewer-already-connecting');
    } else if (!phase || phase === 'connected') {
      ports.entered?.(status.state === 'idle' ? 'team-viewer-status-idle' :
        ['authority-changed', 'binding-or-authority-changed', 'viewer-subject-changed', 'stale-binding'].includes(status.reason)
          ? 'team-viewer-status-revoked' : 'team-viewer-status-inconsistent');
      throw Error('Viewer recovery is unconfirmed');
    } else {
      ports.entered?.(`team-viewer-watcher-${phase}`);
      if (phase === 'readiness-unconfirmed' && attempt + 1 === limit) await ports.unsettled?.();
    }
    attempts = status.attempts;
    started = true;
    await wait(250);
  }
  throw Error('Automatic viewer outcome unconfirmed');
}
export async function runPlanOfficeViewerRepair(ports: PlanOfficeViewerRepairPorts) {
  ports.current();
  await ports.grant(true);
  ports.current();
  await ports.draft();
  const before = await ports.snapshot();
  ports.current();
  const id = randomUUID();
  ports.record('viewer-repair-' + id + '-intent', { id, noReplay: true });
  await ports.detach(); // exactly one owned website client; never a pane/provider stop
  ports.current();
  const status = await ports.command('viewer-status', 'allowed', randomUUID());
  ports.entered?.('team-viewer-before-repair');
  assert.ok(status.reconnect);
  // An automatic repair can race the delegated command. A connected
  // observation alone cannot qualify the manual repair or justify a retry.
  if (status.reconnect.state === 'connecting') ports.entered?.('team-viewer-already-connecting');
  if (status.reconnect.state === 'connected') ports.entered?.('team-viewer-already-connected');
  if (status.reconnect.reason === 'native-health-unavailable') ports.entered?.('team-viewer-await-health');
  if (status.reconnect.reason === 'pane-observation-unconfirmed')
    ports.entered?.('team-viewer-observation-unconfirmed');
  const beforeReconnect = await observeBeforeReconnect(ports, status.reconnect);
  const alreadyConnected = beforeReconnect.state === 'connected';
  const automatic = alreadyConnected ? await ports.snapshot() : null;
  if (alreadyConnected) {
    assert.ok(automatic);
    ports.verify(before, automatic, 'replaced');
  }
  ports.current();
  const repaired = await ports.command('reconnect-viewer', alreadyConnected ? 'already-connected' : 'allowed', randomUUID());
  ports.entered?.('team-viewer-check-repair');
  assert.equal(repaired.exitCode, alreadyConnected ? 4 : 0);
  assert.ok(repaired.reconnect && planOfficeViewerProgress(repaired.reconnect) === 'connected');
  const connected = await ports.command('viewer-status', 'allowed', randomUUID());
  ports.entered?.('team-viewer-after-repair');
  assert.ok(connected.reconnect && planOfficeViewerProgress(connected.reconnect) === 'connected');
  ports.current();
  const after = await ports.snapshot();
  if (alreadyConnected) ports.verify(automatic, after, 'same');
  else ports.verify(before, after, 'replaced');
  await ports.grant(false);
  ports.current();
  const denied = await ports.command('viewer-status', 'denied', randomUUID());
  ports.entered?.('team-viewer-check-denial');
  assert.equal(denied.exitCode, 4);
  const revoked = await ports.snapshot();
  ports.verify(after, revoked, 'same'); // caller grant lifetime never owns target view lifetime
  ports.current();
  const result = { id, status, repaired, connected, denied, before, beforeReconnect, automatic, after, revoked };
  ports.record('viewer-repair-' + id + '-completed', result);
  return result;
}

const positivePid = z.number().int().min(2).max(2147483647);
const birth = z.string().regex(/^[1-9][0-9]{0,19}$/);
export const PlanOfficeViewerPane = z
  .object({
    paneId: z.string().regex(/^%[0-9]+$/),
    panePid: positivePid,
    paneStartTicks: birth,
    hooks: z.object({ kind: z.literal('generation'), generation: z.string().min(1) }).strict(),
  })
  .strict();
const paidLaunch = z.literal('paid-launch');
const restoredAttachment = z.literal('restored-attachment');
const viewerTransport = z.discriminatedUnion('kind', [
  z.object({ kind: paidLaunch }).strict(),
  z.object({ kind: restoredAttachment, pane: PlanOfficeViewerPane }).strict(),
]);
export const PlanOfficeWebsiteClient = z
  .object({
    sessionId: uuid,
    muxName: z.string().regex(/^reverie-[a-f0-9]{8}$/),
    pid: positivePid,
    birth,
    tty: z.string().regex(/^\/dev\/pts\/(?:0|[1-9][0-9]*)$/),
    ttyStamp: z.string().min(1).max(512),
    parentBirth: birth,
    parentCommandDigest: hash,
    serverPid: positivePid,
    serverBirth: birth,
    socketPath: z.string().min(1).max(4096),
    socketStamp: z.string().min(1).max(512),
    outerPid: positivePid,
    outerBirth: birth,
    outerCommandDigest: hash,
    outerForm: z.union([paidLaunch, restoredAttachment]),
    manifestDigest: hash,
  })
  .strict();
export type PlanOfficeWebsiteClient = z.infer<typeof PlanOfficeWebsiteClient>;
const targetClient = PlanOfficeWebsiteClient.extend({ outerForm: paidLaunch });
const websiteReceipt = targetClient.omit({ socketPath: true }).extend({ socketPathSha256: hash });
const flagPresence = z
  .object({ present: z.boolean(), value: z.boolean().nullable() })
  .strict()
  .refine((value) => (value.present ? value.value !== null : value.value === null));
const nativeReceipt = z
  .object({
    paneId: z.string().regex(/^%[0-9]+$/),
    panePid: positivePid,
    paneStartTicks: birth,
    threadId: uuid,
    hookGenerationSha256: hash,
  })
  .strict();
/** Approved artifact projection only; all full replies/configuration stay private. */
export const PlanOfficeViewerRepairCompletion = z
  .object({
    version: z.literal(1),
    purpose: z.literal('reverie-ci-team-viewer-repair-completed-v1'),
    id: uuid,
    controlId: z.string().regex(/^[a-f0-9]{64}$/),
    callerEmployeeId: uuid,
    employeeId: uuid,
    callerSessionId: uuid,
    sessionId: uuid,
    sessionGeneration: z.number().int().positive().safe(),
    operationId: uuid,
    containerId: z.string().regex(/^[a-f0-9]{64}$/),
    callerNative: nativeReceipt,
    targetNative: nativeReceipt,
    oldWebsite: websiteReceipt,
    beforeReconnect: ownerObservation,
    automaticWebsite: websiteReceipt.nullable(),
    newWebsite: websiteReceipt,
    afterRevokeWebsite: websiteReceipt,
    commands: z.tuple([
      PlanOfficeViewerCommandReceipt,
      PlanOfficeViewerCommandReceipt,
      PlanOfficeViewerCommandReceipt,
      PlanOfficeViewerCommandReceipt,
    ]),
    draft: z
      .object({
        sha256: hash,
        occurrences: z.literal(1),
        targetTurnFilesSha256: hash,
        consumingHistoryBarriersSha256: hash,
      })
      .strict(),
    paidJournalSha256: hash,
    kernelPolicySha256: hash,
    canonicalScopeSha256: hash,
    inputFences: z
      .object({
        publicTerminal: flagPresence,
        savedTerminal: flagPresence,
        publicProvider: flagPresence,
        savedProvider: flagPresence,
      })
      .strict(),
    activeUnknownInputExercised: z.boolean(),
    unknownPipelineHistoryNativeQualified: z.literal(false),
    sdkInheritedMinusOnlyMux: z.literal(true),
    realPackagedCliAndHttp: z.literal(true),
    oneWebsiteClientOnly: z.literal(true),
    originalPaidProviderAndDraftRetained: z.literal(true),
    grantRevokedAndReadBack: z.literal(true),
    currentAfterCallerGrantRevoked: z.literal(true),
    productViewCurrentAfterRepair: z.literal(true),
    productViewCurrentAfterCallerRevoke: z.literal(true),
    limitation: z.literal('External fake provider; no paid vendor/chat/self/website-restart recovery proof.'),
  })
  .strict();
const websiteControlCommand = z.tuple([
  z.string().regex(/^\/nix\/store\/[a-z0-9]{32}-[^/]+\/bin\/node$/),
  z.string().regex(/^\/nix\/store\/[a-z0-9]{32}-[^/]+\/lib\/reverie\/dist\/index\.js$/),
  z.literal('web'),
  z.literal('--host'),
  z.literal('0.0.0.0'),
  z.literal('--port'),
  z.literal('3000'),
]);
export const PlanOfficeWebsiteClientInput = z
  .object({
    operation: z.enum(['observe', 'detach']),
    sessionId: uuid,
    pid: positivePid,
    outerPid: positivePid,
    containerId: z.string().regex(/^[a-f0-9]{64}$/),
    operationId: uuid,
    controlCommand: websiteControlCommand,
    transport: viewerTransport,
    expected: targetClient.optional(),
  })
  .strict()
  .refine((value) => value.pid !== value.outerPid)
  .refine((value) => value.operation === 'observe'
    ? value.expected === undefined
    : value.transport.kind === 'paid-launch' && value.expected !== undefined);
export type PlanOfficeWebsiteClientInput = z.infer<typeof PlanOfficeWebsiteClientInput>;
function nativeStat(text: string, pid: number) {
  assert.ok(Buffer.byteLength(text) <= 8192 && text.startsWith(pid + ' ('));
  const fields = text
    .slice(text.lastIndexOf(')') + 2)
    .trim()
    .split(/\s+/);
  assert.ok(/^[A-Za-z]$/.test(fields[0]!) && !/[ZXTtx]/.test(fields[0]!));
  return { parent: z.coerce.number().int().min(0).parse(fields[1]), birth: birth.parse(fields[19]) };
}
function nativeArgs(bytes: Buffer) {
  assert.ok(bytes.length > 0 && bytes.length <= 262144 && bytes.at(-1) === 0);
  const text = new TextDecoder('utf8', { fatal: true }).decode(bytes);
  const args = text.slice(0, -1).split('\0');
  assert.ok(args.length <= 2048 && args[0]);
  return args;
}
function fixedFile(value: DockerViewerExecutableObservation) {
  assert.ok(value.path.startsWith('/nix/store/') && path.normalize(value.path) === value.path);
  assert.equal(value.stat.uid, 0);
  assert.equal(value.stat.mode & 0o170000, 0o100000);
  assert.equal(value.stat.mode & 0o222, 0);
  assert.ok(value.parents.length > 0 && value.parents.at(-1)!.path === '/');
  for (const parent of value.parents) {
    assert.equal(parent.uid, 0);
    assert.equal(parent.mode & 0o170000, 0o040000);
    assert.ok((parent.mode & 0o022) === 0 || (parent.mode & 0o1000) !== 0);
  }
}
/** Pure checked parser of the same actual readonly /proc port used below.
 * Its output is fixture observation DATA, never a product/native capability. */
export function parsePlanOfficeViewerProcess(
  raw: DockerViewerProcessObservation,
  pid: number,
  executable: '/bin/docker' | '/bin/tmux'
) {
  positivePid.parse(pid);
  assert.equal(raw.procfs, 0x9fa0);
  assert.equal(raw.directoryUid, process.getuid!());
  nativeStat(raw.selfStat, process.pid);
  assert.match(raw.selfNamespace, /^pid:\[[1-9][0-9]*\]$/);
  assert.equal(raw.namespace, raw.selfNamespace);
  assert.equal(raw.namespaceAfter, raw.namespace);
  const before = nativeStat(raw.stat, pid),
    after = nativeStat(raw.statAfter, pid);
  assert.deepEqual(after, before);
  assert.ok(before.parent > 0);
  for (const status of [raw.status, raw.statusAfter]) {
    const rows = [...status.matchAll(/^Uid:[ \t]+([0-9]+)[ \t]+([0-9]+)[ \t]+([0-9]+)[ \t]+([0-9]+)[ \t]*$/gm)];
    assert.equal(rows.length, 1);
    assert.ok(rows[0]!.slice(1).every((uid) => Number(uid) === process.getuid!()));
  }
  fixedFile(raw.manifest);
  const pin = raw.executables[executable];
  fixedFile(pin);
  fixedFile(pin.entry);
  assert.equal(raw.exe, pin.path);
  assert.deepEqual(raw.exeStat, pin.stat);
  const args = nativeArgs(raw.cmdline);
  if (executable === '/bin/docker') assert.equal(args[0], pin.argv0);
  return { ...before, args, manifestDigest: planOfficeViewerDigest(JSON.stringify(raw.manifest)) };
}
function privateProc(pid: number, leaf: 'stat' | 'cmdline') {
  const fd = fs.openSync(
    '/proc/' + pid + '/' + leaf,
    fs.constants.O_RDONLY | fs.constants.O_NOFOLLOW | fs.constants.O_NONBLOCK
  );
  try {
    const st = fs.fstatSync(fd);
    assert.ok(st.isFile() && st.uid === process.getuid!());
    const bytes = Buffer.alloc(65537),
      length = fs.readSync(fd, bytes, 0, bytes.length, null);
    assert.ok(length > 0 && length <= 65536);
    return bytes.subarray(0, length);
  } finally {
    fs.closeSync(fd);
  }
}
/** The image starts Node once. Its exec replaces PID 1 with the Rust front,
 * which owns the website's tmux client directly. */
export function planOfficeViewerParentCommand(
  command: PlanOfficeWebsiteClientInput['controlCommand'],
  front: string | undefined,
  node: string
): [string, ...string[]] {
  const binary = z.string().regex(/^\/nix\/store\/[a-z0-9]{32}-[^/]+\/bin\/reverie-front$/).parse(front);
  const launch = frontLaunch(
    { REVERIE_NATIVE_FRONT_BIN: binary, REVERIE_DATA_DIR: '/fixture/data' },
    command,
    node,
    null
  );
  assert.ok(launch);
  return [launch.command, ...launch.args];
}

export function requirePlanOfficeViewerAttachment(website: { parent: number; args: string[] }, muxName: string) {
  assert.equal(website.parent, 1);
  // The native front configures line scrolling for this exact session before
  // attaching. Accept that fixed command, not arbitrary tmux command prefixes.
  assert.deepEqual(website.args, [
    'tmux', '-N', '-L', 'reverie',
    'if-shell', '-F', '-t', '=' + muxName + ':',
    '#{&&:#{==:#{session_name},' + muxName + '},#{!=:#{m:* xterm-256color:indn@ *, #{terminal-overrides} },1}}',
    'set-option -as terminal-overrides ,xterm-256color:indn@', ';',
    'attach-session', '-t', '=' + muxName,
  ]);
}
/** The control restart reattaches to the caller. Only the replacement starts a new provider. */
export function requirePlanOfficeViewerTransport(
  outer: { parent: number; args: readonly string[] },
  serverPid: number,
  input: Pick<PlanOfficeWebsiteClientInput, 'containerId' | 'sessionId' | 'operationId' | 'transport'>
) {
  assert.equal(outer.parent, serverPid);
  assert.deepEqual(outer.args.slice(1, 7), [
    '--host',
    'unix:///run/reverie-engine/docker.sock',
    'exec',
    '-it',
    '--workdir',
    boxedCanary.workdir,
  ]);
  const container = outer.args.indexOf(input.containerId);
  assert.ok(container > 7 && outer.args.lastIndexOf(input.containerId) === container);
  const command = outer.args.slice(container + 1);
  if (input.transport.kind === 'paid-launch') {
    assert.deepEqual(command.slice(0, 2), ['sh', '-lc']);
    assert.ok(command.length === 3 && command[2]);
  } else {
    const { pane } = input.transport;
    assert.deepEqual(command, [
      ...dockerProviderProbeArguments('attach', input.sessionId, input.operationId, pane.hooks.kind, undefined, true),
      pane.paneId, String(pane.panePid), pane.paneStartTicks, pane.hooks.generation,
    ]);
  }
  for (const expected of [
    'REVERIE_SESSION_ID=' + input.sessionId,
    'REVERIE_DOCKER_OPERATION_ID=' + input.operationId,
  ])
    assert.equal(outer.args.filter((value) => value === expected).length, 1);
}
function controlParent(command: PlanOfficeWebsiteClientInput['controlCommand']) {
  const before = nativeStat(privateProc(1, 'stat').toString('utf8'), 1);
  assert.equal(before.parent, 0);
  const exe = fs.readlinkSync('/proc/1/exe'),
    args = privateProc(1, 'cmdline');
  const expected = planOfficeViewerParentCommand(command, process.env.REVERIE_NATIVE_FRONT_BIN, fs.realpathSync(command[0]));
  assert.deepEqual(nativeArgs(args), expected);
  assert.equal(exe, fs.realpathSync(expected[0]));
  const st = fs.statSync(exe);
  assert.ok(st.isFile() && st.uid === 0 && (st.mode & 0o222) === 0);
  assert.equal(fs.readlinkSync('/proc/1/exe'), exe);
  assert.ok(privateProc(1, 'cmdline').equals(args));
  assert.deepEqual(nativeStat(privateProc(1, 'stat').toString('utf8'), 1), before);
  return { parentBirth: before.birth, parentCommandDigest: planOfficeViewerDigest(args) };
}
function websiteTmux(args: string[]) {
  return execFileSync('/bin/tmux', ['-N', '-f', '/dev/null', '-L', 'reverie', ...args], {
    encoding: 'utf8',
    timeout: 1000,
    maxBuffer: 65536,
    env: { PATH: '/bin', HOME: '/fixture/home', TERM: 'xterm-256color', LC_ALL: 'C.UTF-8' },
  });
}
function socketIdentity(socketPath: string) {
  const value = readDockerViewerSocket(socketPath),
    s = value.stat;
  assert.equal(value.path, socketPath);
  assert.equal(path.basename(socketPath), 'reverie');
  assert.equal(s.uid, process.getuid!());
  assert.equal(s.mode & 0o170000, 0o140000);
  const execute = s.mode & 0o111,
    attached = (s.mode & 0o444) >> 2;
  assert.ok(execute === 0 || execute === attached);
  assert.ok(value.parents[0]?.uid === process.getuid!() && (value.parents[0]!.mode & 0o077) === 0);
  return [s.dev, s.ino, s.rdev, s.uid, s.gid, s.mode & ~0o111].join(':');
}
function ttyIdentity(st: fs.BigIntStats) {
  assert.ok(st.isCharacterDevice() && st.uid === BigInt(process.getuid!()));
  return [st.dev, st.ino, st.rdev, st.uid, st.gid, st.mode].join(':');
}
export interface PlanOfficeWebsiteClientPorts {
  open(input: PlanOfficeWebsiteClientInput): { value: PlanOfficeWebsiteClient; close(): void };
  detach(tty: string): void;
}
function openWebsiteClient(input: PlanOfficeWebsiteClientInput, entered: PlanOfficeStartupCheckpoint) {
  const muxName = 'reverie-' + input.sessionId.slice(0, 8);
  entered('team-viewer-client-server');
  const [server, socketPath, ...extra] = websiteTmux(['display-message', '-p', '#{pid}|#{socket_path}'])
    .trim()
    .split('|');
  assert.equal(extra.length, 0);
  assert.ok(socketPath && path.isAbsolute(socketPath));
  const serverPid = positivePid.parse(Number(server));
  entered('team-viewer-client-open-tty');
  const tty = fs.readlinkSync('/proc/' + input.pid + '/fd/0');
  assert.match(tty, /^\/dev\/pts\/[0-9]+$/);
  const fd = fs.openSync(
    tty,
    fs.constants.O_RDONLY | fs.constants.O_NOFOLLOW | fs.constants.O_NONBLOCK | fs.constants.O_NOCTTY
  );
  try {
    const capture = () => {
      entered('team-viewer-client-process');
      const website = parsePlanOfficeViewerProcess(readDockerViewerProcess(input.pid), input.pid, '/bin/tmux');
      entered('team-viewer-client-attachment');
      requirePlanOfficeViewerAttachment(website, muxName);
      entered('team-viewer-client-tty');
      assert.equal(fs.readlinkSync('/proc/' + input.pid + '/fd/0'), tty);
      const ttyStamp = ttyIdentity(fs.fstatSync(fd, { bigint: true }));
      assert.equal(ttyIdentity(fs.statSync('/proc/' + input.pid + '/fd/0', { bigint: true })), ttyStamp);
      entered('team-viewer-client-manager');
      const manager = parsePlanOfficeViewerProcess(readDockerViewerProcess(serverPid), serverPid, '/bin/tmux');
      entered('team-viewer-client-outer');
      const outer = parsePlanOfficeViewerProcess(
        readDockerViewerProcess(input.outerPid),
        input.outerPid,
        '/bin/docker'
      );
      entered('team-viewer-client-transport');
      requirePlanOfficeViewerTransport(outer, serverPid, input);
      entered('team-viewer-client-pane');
      const pane = websiteTmux([
        'list-panes',
        '-t',
        '=' + muxName + ':0',
        '-F',
        '#{session_name}|#{pane_pid}|#{pane_dead}',
      ]).trim();
      assert.equal(pane, muxName + '|' + input.outerPid + '|0');
      entered('team-viewer-client-census');
      const clients = websiteTmux([
        'list-clients',
        '-F',
        '#{client_pid}|#{client_tty}|#{session_name}|#{pid}|#{socket_path}',
      ])
        .trimEnd()
        .split('\n')
        .filter(Boolean)
        .map((line) => line.split('|'));
      assert.ok(clients.length <= 128 && clients.every((fields) => fields.length === 5));
      const own = clients.filter((fields) => fields[2] === muxName);
      assert.deepEqual(own, [[String(input.pid), tty, muxName, String(serverPid), socketPath]]);
      entered('team-viewer-client-manifests');
      assert.equal(website.manifestDigest, manager.manifestDigest);
      assert.equal(outer.manifestDigest, manager.manifestDigest);
      entered('team-viewer-client-parent');
      const parent = controlParent(input.controlCommand);
      entered('team-viewer-client-socket');
      const socketStamp = socketIdentity(socketPath);
      return PlanOfficeWebsiteClient.parse({
        sessionId: input.sessionId,
        muxName,
        pid: input.pid,
        birth: website.birth,
        tty,
        ttyStamp,
        ...parent,
        serverPid,
        serverBirth: manager.birth,
        socketPath,
        socketStamp,
        outerPid: input.outerPid,
        outerBirth: outer.birth,
        outerCommandDigest: planOfficeViewerDigest(JSON.stringify(outer.args)),
        outerForm: input.transport.kind,
        manifestDigest: outer.manifestDigest,
      });
    };
    const value = capture();
    const repeated = capture();
    entered('team-viewer-client-repeat');
    assert.deepEqual(repeated, value, 'Website client native tuple changed during observation');
    return { value, close: () => fs.closeSync(fd) };
  } catch (error) {
    fs.closeSync(fd);
    throw error;
  }
}
/** Runs inside ONLY the actual owned fixture control. Retained readonly TTY
 * descriptors and two complete observations precede one exact detach. */
export function planOfficeWebsiteClientOperation(
  unchecked: unknown,
  ports?: PlanOfficeWebsiteClientPorts,
  entered: PlanOfficeStartupCheckpoint = () => {}
) {
  const io = ports ?? {
    open: (input: PlanOfficeWebsiteClientInput) => openWebsiteClient(input, entered),
    detach: (tty: string) => {
      websiteTmux(['detach-client', '-t', tty]);
    },
  };
  entered('team-viewer-client-input');
  const input = PlanOfficeWebsiteClientInput.parse(unchecked);
  const opened: Array<{ value: PlanOfficeWebsiteClient; close(): void }> = [];
  let value: PlanOfficeWebsiteClient | undefined,
    cause: unknown,
    failed = false;
  try {
    entered('team-viewer-client-first-open');
    const first = io.open(input);
    opened.push(first);
    entered('team-viewer-client-second-open');
    const second = io.open(input);
    opened.push(second);
    entered('team-viewer-client-compare');
    value = PlanOfficeWebsiteClient.parse(second.value);
    assert.deepEqual(value, PlanOfficeWebsiteClient.parse(first.value));
    assert.equal(value.pid, input.pid);
    assert.equal(value.outerPid, input.outerPid);
    assert.equal(value.sessionId, input.sessionId);
    assert.equal(value.outerForm, input.transport.kind);
    if (input.operation === 'detach') {
      assert.deepEqual(value, input.expected, 'The original captured website client changed before detach');
      entered('team-viewer-client-detach');
      io.detach(value.tty); // No await, signal, pane command or retry between final native read and this effect.
    }
  } catch (error) {
    cause = error;
    failed = true;
  }
  const errors: unknown[] = [];
  for (const record of opened.reverse())
    try {
      if (!failed && !errors.length) entered('team-viewer-client-close');
      record.close();
    } catch (error) {
      errors.push(error);
    }
  if (failed || errors.length)
    throw new AggregateError(
      [...(failed ? [cause] : []), ...errors],
      'Website observation/detach outcome unconfirmed; never repeat the effect'
    );
  return value!;
}
/** A child failure exposes only its last entered closed stage. The original
 * exception and uncertain effect stay failures; neither this frame nor its
 * absence grants a retry. Raw process, terminal and assertion data stay private. */
export function planOfficeWebsiteClientCommand(
  unchecked: unknown,
  instance: string,
  ports?: PlanOfficeWebsiteClientPorts,
  report: (frame: string) => void = (frame) => {
    process.stderr.write(frame);
  }
) {
  assert.match(instance, /^[a-f0-9]{32}$/);
  let stage: (typeof PLAN_OFFICE_WEBSITE_CLIENT_STAGES)[number] = 'team-viewer-client-input';
  try {
    return planOfficeWebsiteClientOperation(unchecked, ports, (value) => {
      // Only this command's closed observations may be projected by its parent.
      if ((PLAN_OFFICE_WEBSITE_CLIENT_STAGES as readonly string[]).includes(value)) stage = value as typeof stage;
    });
  } catch (error) {
    report(PLAN_OFFICE_STARTUP_PREFIX + JSON.stringify(planOfficeStartupDiagnostic(stage, instance, error)) + '\n');
    throw error;
  }
}
export function planOfficeWebsiteClientFailureStage(stderr: unknown, instance: string) {
  const diagnostic = readPlanOfficeStartupDiagnostic(stderr, instance);
  return diagnostic && (PLAN_OFFICE_WEBSITE_CLIENT_STAGES as readonly string[]).includes(diagnostic.stage)
    ? diagnostic.stage
    : undefined;
}
export const PLAN_OFFICE_WEBSITE_CLIENT_PROGRAM =
  'const m=await import(process.argv[1]);process.stdout.write(JSON.stringify(m.planOfficeWebsiteClientCommand(JSON.parse(process.argv[2]),process.argv[3])));';
/** Read-only completion of the one detach. A missing old process and census
 * membership are joined to the still-original server/socket/paid outer pane. */
export function planOfficeWebsiteClientGone(unchecked: unknown) {
  const input = z
    .object({ value: targetClient, controlCommand: websiteControlCommand })
    .strict()
    .parse(unchecked);
  const expected = input.value;
  assert.deepEqual(controlParent(input.controlCommand), {
    parentBirth: expected.parentBirth,
    parentCommandDigest: expected.parentCommandDigest,
  });
  const manager = parsePlanOfficeViewerProcess(
    readDockerViewerProcess(expected.serverPid),
    expected.serverPid,
    '/bin/tmux'
  );
  const outer = parsePlanOfficeViewerProcess(
    readDockerViewerProcess(expected.outerPid),
    expected.outerPid,
    '/bin/docker'
  );
  assert.equal(manager.birth, expected.serverBirth);
  assert.equal(outer.birth, expected.outerBirth);
  assert.equal(outer.parent, expected.serverPid);
  assert.equal(planOfficeViewerDigest(JSON.stringify(outer.args)), expected.outerCommandDigest);
  assert.equal(outer.manifestDigest, expected.manifestDigest);
  assert.equal(manager.manifestDigest, expected.manifestDigest);
  assert.equal(socketIdentity(expected.socketPath), expected.socketStamp);
  const clients = websiteTmux(['list-clients', '-F', '#{client_pid}|#{client_tty}'])
    .trimEnd()
    .split('\n')
    .filter(Boolean);
  assert.ok(clients.length <= 128 && clients.every((line) => line.split('|').length === 2));
  if (
    clients.some((line) => {
      const fields = line.split('|');
      return fields[0] === String(expected.pid) || fields[1] === expected.tty;
    })
  )
    return false;
  try {
    fs.lstatSync('/proc/' + expected.pid);
    return false;
  } catch (error) {
    if ((error as NodeJS.ErrnoException).code === 'ENOENT') return true;
    throw error;
  }
}
export const PLAN_OFFICE_WEBSITE_GONE_PROGRAM =
  'const m=await import(process.argv[1]);process.stdout.write(JSON.stringify(m.planOfficeWebsiteClientGone(JSON.parse(process.argv[2]))));';
