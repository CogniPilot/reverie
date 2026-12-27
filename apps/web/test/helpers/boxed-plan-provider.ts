/** External-model fixture protocol only. CLI replies/receipts are DATA, never native grants. */
import { createHash, randomUUID } from 'node:crypto';
import { setTimeout as wait } from 'node:timers/promises';
import { z } from 'zod';
import { WORKER_CLIENT_ENTRY } from '../../src/worker-client-manifest.js';
import { PlanRequestId } from '../../src/plan-request-capability.js';

export const PlanProviderFixtureContract = z
  .object({
    version: z.literal(1),
    purpose: z.literal('reverie-ci-plan-provider-v1'),
    employeeId: z.string().uuid(),
    accounts: z.tuple([PlanRequestId, PlanRequestId]),
    autoApprove: z.boolean(),
    exhausted: z.boolean(),
    refreshAccountId: PlanRequestId.nullable(),
    pauseBeforeApproval: z.boolean(),
    approvalAllowlistOnly: z.boolean().optional(),
    sdkForceEnabled: z.literal(true).optional(),
    resumeDecision: z.object({ originalSession: z.string().uuid(), conversation: z.string().uuid() }).strict().optional(),
  })
  .strict()
  .refine(
    (v) => v.accounts[0] !== v.accounts[1] && (v.refreshAccountId === null || v.accounts.includes(v.refreshAccountId))
  );
export type PlanProviderFixtureContract = z.infer<typeof PlanProviderFixtureContract>;
export interface FixtureCliReply {
  exitCode: number | null;
  signal: string | null;
  stdout: string;
  stderr: string;
}
export interface PlanProviderFixtureIdentity {
  sessionId: string;
  providerThread: string;
  namespacePid: number;
  hookGeneration: string;
}
export interface PlanProviderFixtureReport {
  version: 1;
  purpose: 'synthetic-plan-provider-turn-v1';
  turnId: string;
  employeeId: string;
  sessionId: string;
  providerThread: string;
  namespacePid: number;
  hookGenerationSha256: string;
  requestId: string | null;
  accountId: string | null;
  inputSha256?: string;
  state: 'idle' | 'cooperation-disabled' | 'denied' | 'already-attempted' | 'approval-returned' | 'unknown';
  probes: { args: readonly string[]; exitCode: number | null; stdoutSha256: string; stderrSha256: string }[];
  limitation: 'External fake provider only; no native, permission, policy or paid-dispatch proof.';
}
export interface PlanProviderFixturePorts {
  /** CI image adapter executes ONLY the fixed capsule entry, never a shell. */
  cli(args: readonly string[], input?: string, signal?: AbortSignal): Promise<FixtureCliReply>;
  /** Exclusive, private, checked durable intent+handoff BEFORE the CLI approval. Existing means no replay. */
  prepareApproval(requestId: string, handoff: string): Promise<'prepared' | 'existing'>;
  /** Fixed private generation only. Canonical account data must never be modified. */
  refreshAuthOnce(accountId: string): Promise<void>;
  beforeApproval(requestId: string): Promise<void>;
  allowApproval?(requestId: string): Promise<boolean>;
  /** Consuming file+directory closes must succeed before the completion stdout below. */
  record(report: Readonly<PlanProviderFixtureReport>): Promise<void>;
  output(text: string): void;
}
const uuid = z.string().uuid(),
  json = (value: string): unknown => JSON.parse(value);
const digest = (value: string) => createHash('sha256').update(value).digest('hex');
const PromptContext = z.object({
  hookSpecificOutput: z.object({
    hookEventName: z.literal('UserPromptSubmit'),
    additionalContext: z.string().min(1),
  }).strict(),
}).strict();
const Pending = z
  .object({
    success: z.literal(true),
    requests: z
      .array(
        z
          .object({
            id: PlanRequestId,
            phase: z.string(),
            toAccount: PlanRequestId,
          })
          .passthrough()
      )
      .max(16),
  })
  .passthrough();
const Status = z
  .object({
    success: z.literal(true),
    id: PlanRequestId,
    employeeId: z.string().uuid(),
    sessionId: z.string().uuid(),
    fromAccount: PlanRequestId,
    toAccount: PlanRequestId,
    phase: z.string(),
  })
  .passthrough();
const Plans = z
  .array(
    z
      .object({ id: PlanRequestId, sessions: z.array(z.object({ id: z.string() }).passthrough()).max(256) })
      .passthrough()
  )
  .max(128);

/** The public session always reports the provider and viewer holds. It omits
 * the terminal hold when no earlier input has an uncertain outcome. */
export function planFixtureInputWritable(session: Record<string, unknown>): boolean {
  return session.providerInputHeld === false && session.viewerInputHeld === false &&
    (session.terminalInputHeld === undefined || session.terminalInputHeld === false);
}

/** Native capture prints rows, while the Office replay addresses each row and
 * restores the cursor after the fixture's "❯ " prompt. Only accept the final
 * prompt row and its own cursor. Stripping arbitrary escapes can hide a draft. */
export function planFixtureEmptyComposer(output: string): boolean {
  const screen = output.trimEnd();
  if (screen === '❯' || screen.endsWith('\n❯')) return true;
  const lastEscape = screen.lastIndexOf('\x1b');
  if (lastEscape < 0) return false;
  const cursor = /^\[([1-9]\d{0,9});3H$/.exec(screen.slice(lastEscape + 1));
  if (!cursor) return false;
  const prompt = '\x1b[' + cursor[1] + ';1H❯';
  const rows = screen.slice(0, lastEscape);
  return rows.endsWith(prompt) || rows.endsWith(prompt + ' ');
}

/** Evidence required before an isolated owner can issue the next input. */
export function planFixturePromptWait(
  session: Record<string, unknown>,
  output: string,
  marker: string
): 'writable' | 'idle' | 'marker' | 'prompt' | undefined {
  if (!planFixtureInputWritable(session)) return 'writable';
  if (session.isWorking !== false || session.status !== 'idle') return 'idle';
  if (!output.includes(marker)) return 'marker';
  if (!planFixtureEmptyComposer(output)) return 'prompt';
  return undefined;
}

/** A readable receipt alone cannot prove its writer consumed all closes. */
export function planFixtureTurnBarrier(
  report: Pick<PlanProviderFixtureReport, 'turnId' | 'sessionId' | 'requestId' | 'state'>
) {
  uuid.parse(report.turnId);
  uuid.parse(report.sessionId);
  if (report.requestId !== null) PlanRequestId.parse(report.requestId);
  z.enum(['idle', 'cooperation-disabled', 'denied', 'already-attempted', 'approval-returned', 'unknown']).parse(
    report.state
  );
  return (
    'BCPLAN_TURN_' +
    digest(report.turnId + '\0' + report.sessionId + '\0' + (report.requestId ?? '') + '\0' + report.state)
  );
}
/** A concurrent wake can also publish an idle turn. Only the command's own
 * Stop and checked-close barrier, after its return marker, settle the turn. */
export function planFixtureViewerWait(
  session: Record<string, unknown>,
  terminal: string,
  reports: readonly PlanProviderFixtureReport[],
  expected: Pick<PlanProviderFixtureReport,
    'turnId' | 'sessionId' | 'employeeId' | 'providerThread' | 'hookGenerationSha256' | 'namespacePid'>
) {
  const matching = reports.filter((report) => report.turnId === expected.turnId);
  const turn = matching[0];
  if (matching.length !== 1 || !turn || turn.state !== 'idle' || turn.requestId !== null ||
      turn.sessionId !== expected.sessionId || turn.employeeId !== expected.employeeId ||
      turn.providerThread !== expected.providerThread || turn.hookGenerationSha256 !== expected.hookGenerationSha256 ||
      turn.namespacePid !== expected.namespacePid) return 'turn' as const;
  const stop = ['worker-callback', 'hook-event', '--event', 'stop'];
  if (!turn.probes.some((probe) => probe.exitCode === 0 && JSON.stringify(probe.args) === JSON.stringify(stop)))
    return 'stop' as const;
  const marker = 'BCVIEW_RETURNED_' + expected.turnId;
  const missing = planFixturePromptWait(session, terminal, marker);
  if (missing) return missing;
  if (!terminal.includes(planFixtureTurnBarrier(turn), terminal.indexOf(marker) + marker.length))
    return 'stop' as const;
  return undefined;
}

/** Only the ordinary generated managed callbacks may be represented by this SDK fake. */
export function requirePlanFixtureHooks(value: unknown): void {
  const hook = (callback: string, asyncRewake?: true) => z.object({
    hooks: z.tuple([z.object({
      type: z.literal('command'),
      command: z.literal(WORKER_CLIENT_ENTRY + ' worker-callback ' + callback),
      asyncRewake: asyncRewake ? z.literal(true) : z.undefined().optional(),
    }).passthrough()]),
  }).passthrough();
  z.object({ hooks: z.object({
    Stop: z.tuple([hook('hook-event --event stop'), hook('chat-wake', true)]),
    UserPromptSubmit: z.tuple([hook('hook-event --event prompt_submitted'), hook('chat-context UserPromptSubmit')]),
  }).passthrough() })
    .passthrough()
    .parse(value);
}

export class BoxedPlanProviderFixture {
  #busy = false;
  constructor(
    readonly contract: PlanProviderFixtureContract,
    readonly identity: PlanProviderFixtureIdentity,
    readonly ports: PlanProviderFixturePorts,
    settings: unknown
  ) {
    requirePlanFixtureHooks(settings);
    PlanProviderFixtureContract.parse(contract);
    uuid.parse(identity.sessionId);
    uuid.parse(identity.providerThread);
    if (!/^[A-Za-z0-9_.:-]{1,256}$/.test(identity.hookGeneration)) throw Error('Fixture hook generation refused');
    if (!Number.isSafeInteger(identity.namespacePid) || identity.namespacePid <= 1)
      throw Error('Fixture identity refused');
  }
  async #probe(report: PlanProviderFixtureReport, args: readonly string[], input?: string) {
    const reply = await this.ports.cli(args, input);
    if (Buffer.byteLength(reply.stdout) > 65536 || Buffer.byteLength(reply.stderr) > 65536)
      throw Error('Fixture CLI reply bound');
    report.probes.push({
      args,
      exitCode: reply.exitCode,
      stdoutSha256: digest(reply.stdout),
      stderrSha256: digest(reply.stderr),
    });
    if (reply.exitCode !== 0 || reply.signal !== null) throw Error('Fixture CLI result unconfirmed');
    return reply.stdout;
  }
  async #capability(report: PlanProviderFixtureReport) {
    const value = z
      .object({ identity: z.object({ kind: z.literal('agent'), sessionId: uuid }).passthrough() })
      .passthrough()
      .parse(json(await this.#probe(report, ['agent', 'capabilities', '--json'])));
    if (value.identity.sessionId !== this.identity.sessionId) throw Error('Fixture CLI identity differs');
  }
  async #identity(report: PlanProviderFixtureReport) {
    await this.#capability(report);
    const plans = Plans.parse(json(await this.#probe(report, ['plans', '--json'])));
    const own = plans.filter((p) => p.sessions.some((s) => s.id === this.identity.sessionId));
    if (own.length !== 1 || !this.contract.accounts.includes(own[0]!.id)) throw Error('Fixture own account differs');
    report.accountId = own[0]!.id;
    return own[0]!.id;
  }
  #report(): PlanProviderFixtureReport {
    return {
      version: 1,
      purpose: 'synthetic-plan-provider-turn-v1',
      turnId: randomUUID(),
      employeeId: this.contract.employeeId,
      sessionId: this.identity.sessionId,
      providerThread: this.identity.providerThread,
      namespacePid: this.identity.namespacePid,
      hookGenerationSha256: digest(this.identity.hookGeneration),
      requestId: null,
      accountId: null,
      state: 'idle',
      probes: [],
      limitation: 'External fake provider only; no native, permission, policy or paid-dispatch proof.',
    };
  }
  async #idle(report: PlanProviderFixtureReport) {
    const output = await this.#probe(
      report,
      ['worker-callback', 'hook-event', '--event', 'stop'],
      JSON.stringify({ session_id: this.identity.providerThread, source: 'synthetic-plan-provider' })
    );
    if (output !== '') throw Error('Fixture Stop output differs');
    await this.ports.record(report);
    const barrier = digest(this.identity.sessionId + '\0' + (report.requestId ?? '') + '\0' + report.state);
    const turnBarrier = planFixtureTurnBarrier(report);
    // External Claude screen contract; keep the bundled fake free of server/registry imports.
    this.ports.output(`BCPLAN_${barrier}\n${turnBarrier}\n⏵⏵ shift+tab to cycle permissions\n❯ `);
    return report;
  }
  async start(waitForAdmission = false) {
    const report = this.#report();
    const deadline = performance.now() + 120_000;
    for (;;) {
      try {
        await this.#capability(report);
        break;
      } catch (error) {
        if (!waitForAdmission || performance.now() >= deadline) throw error;
        // The journal holds admission until the Office adopts this process.
        // Keep the provider alive and retry only the read-only capability.
        report.probes.length = 0;
        await wait(500);
      }
    }
    if (this.contract.exhausted) this.ports.output("You've hit your limit. Please try again later.\n");
    return this.#idle(report);
  }

  /** The shipped Claude Stop hook requests an asynchronous wake. Only its
   * actual exit-2 notice can start a turn without terminal input. */
  async waitForChatWake(signal: AbortSignal): Promise<boolean> {
    const reply = await this.ports.cli(
      ['worker-callback', 'chat-wake'],
      JSON.stringify({ session_id: this.identity.providerThread, hook_event_name: 'Stop' }),
      signal
    );
    if (reply.signal !== null || reply.stdout !== '') throw Error('Fixture chat wake unconfirmed');
    if (reply.exitCode === 0) return false;
    if (
      reply.exitCode === 2 &&
      reply.stderr.trim() === 'Reverie: new chat messages are waiting. Read them with reverie agent chat read.'
    ) return true;
    throw Error('Fixture chat wake unconfirmed');
  }

  async turn(input?: string | { kind: 'chat-wake' } | { kind: 'viewer-returned'; id: string }) {
    if (this.#busy) return undefined;
    const report = this.#report();
    if (this.contract.resumeDecision && typeof input === 'string') report.inputSha256 = digest(input);
    const trigger = typeof input === 'string' ? undefined : input;
    if (trigger?.kind === 'viewer-returned') report.turnId = uuid.parse(trigger.id);
    this.#busy = true;
    try {
      const payload = JSON.stringify({ session_id: this.identity.providerThread, source: 'synthetic-plan-provider' });
      await this.#probe(report, ['worker-callback', 'hook-event', '--event', 'prompt_submitted'], payload);
      const context = await this.#probe(report, ['worker-callback', 'chat-context', 'UserPromptSubmit'], payload);
      if (context !== '') PromptContext.parse(json(context));
      // The SDK has already run this viewer command. Keep the real prompt and
      // Stop hooks, but never turn a viewer read into a pending plan approval.
      if (trigger?.kind === 'viewer-returned' || (trigger?.kind === 'chat-wake' && context === ''))
        return await this.#idle(report);
      const account = await this.#identity(report);
      if (this.contract.refreshAccountId === account) await this.ports.refreshAuthOnce(account);
      if (!this.contract.autoApprove || this.contract.exhausted) {
        report.state = 'cooperation-disabled';
        return await this.#idle(report);
      }
      let pending: z.infer<typeof Pending>;
      try {
        pending = Pending.parse(json(await this.#probe(report, ['agent', 'plan-move', 'list', '--json'])));
      } catch {
        report.state = 'denied';
        return await this.#idle(report);
      }
      if (!pending.requests.length) return await this.#idle(report);
      if (pending.requests.length !== 1) throw Error('Fixture pending request ambiguous');
      const selected = pending.requests[0]!;
      if (
        selected.phase !== 'pending' ||
        selected.toAccount === account ||
        !this.contract.accounts.includes(selected.toAccount)
      )
        throw Error('Fixture destination refused');
      const status = Status.parse(
        json(await this.#probe(report, ['agent', 'plan-move', 'status', selected.id, '--json']))
      );
      if (
        status.id !== selected.id ||
        status.employeeId !== this.contract.employeeId ||
        status.sessionId !== this.identity.sessionId ||
        status.fromAccount !== account ||
        status.toAccount !== selected.toAccount ||
        status.phase !== 'pending'
      )
        throw Error('Fixture exact request scope differs');
      report.requestId = status.id;
      if (this.contract.approvalAllowlistOnly && !(await this.ports.allowApproval?.(status.id))) {
        report.state = 'cooperation-disabled';
        return await this.#idle(report);
      }
      const handoff = `Synthetic plan fixture ${this.identity.sessionId}; request ${status.id}. No real work or paid credentials. Preserve original unknown outcomes; never replay them.`;
      if ((await this.ports.prepareApproval(status.id, handoff)) === 'existing') {
        report.state = 'already-attempted';
        return await this.#idle(report);
      }
      if (this.contract.pauseBeforeApproval) await this.ports.beforeApproval(status.id);
      try {
        const approval = z
          .object({ success: z.literal(true), phase: z.literal('executing') })
          .passthrough()
          .parse(
            json(
              await this.#probe(report, [
                'agent',
                'plan-move',
                'approve',
                status.id,
                '--handoff-file',
                `/home/agent/.fixture/plan-handoff-${status.id}.txt`,
                '--json',
              ])
            )
          );
        if (approval.phase === 'executing') report.state = 'approval-returned';
      } catch {
        report.state = 'unknown';
      }
      return await this.#idle(report);
    } finally {
      this.#busy = false;
    }
  }
}
