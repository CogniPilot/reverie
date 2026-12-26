#!/opt/reverie-ci-plan-provider/interpreter/claude
/** Build-only external SDK fake. The image, not a production override, selects this executable. */
import process from 'node:process';
import { realpathSync } from 'node:fs';
import { spawn } from 'node:child_process';
import { createHash } from 'node:crypto';
import { pathToFileURL } from 'node:url';
import { z } from 'zod';
import { BoxedPlanProviderFixture, requirePlanFixtureHooks, type PlanProviderFixtureContract } from '../helpers/boxed-plan-provider.js';
import {
  planFixtureAccountStatus,
  PlanProviderFixtureFiles,
  type PlanFixtureDiagnosticStage,
  type PlanFixtureRecoveryLaunch,
} from '../helpers/boxed-plan-provider-files.js';
import { WORKER_CLIENT_ENTRY } from '../../src/worker-client-manifest.js';
import { observePlanOfficeForceChild, type PlanOfficeForceChild } from '../helpers/plan-office-force-child.js';
import { runPlanOfficePermissionProbe } from '../helpers/plan-office-permission-probe.js';
import { runPlanOfficeViewerCommand } from '../helpers/plan-office-viewer-repair.js';
import {
  planOfficeForceEnvironment,
  preparePlanOfficeAgentForce,
  executePlanOfficeAgentForce,
} from '../helpers/plan-office-agent-force.js';

export function planProviderLaunch(args: readonly string[], env: NodeJS.ProcessEnv) {
  if (env.HOME !== '/home/agent') throw Error('Fixed synthetic HOME required');
  const one = (flag: string) => {
    const values = args.flatMap((arg, i) => (arg === flag ? [args[i + 1]] : []));
    if (values.length !== 1 || typeof values[0] !== 'string' || values[0].length > 65536)
      throw Error('Canonical synthetic launch refused');
    return values[0];
  };
  const resumes = args.filter((a) => a === '--resume' || a === '--session-id');
  if (resumes.length !== 1) throw Error('Exactly one original provider thread required');
  const resume = resumes[0] === '--resume';
  const providerThread = z.string().uuid().parse(one(resumes[0]!));
  const settings: unknown = JSON.parse(one('--settings'));
  requirePlanFixtureHooks(settings);
  const sessionId = z.string().uuid().parse(env.REVERIE_SESSION_ID);
  const hookGeneration = env.REVERIE_HOOK_GENERATION;
  if (!hookGeneration || !/^[A-Za-z0-9_.:-]{1,256}$/.test(hookGeneration)) throw Error('Managed generation required');
  return { settings, sessionId, providerThread, hookGeneration, resume };
}

/** Only a destination resuming the exact original thread exhibits this startup decision. */
export function planProviderRecoveryLaunch(
  launch: ReturnType<typeof planProviderLaunch>,
  scope: PlanProviderFixtureContract['resumeDecision']
): PlanFixtureRecoveryLaunch | undefined {
  if (!scope || launch.sessionId === scope.originalSession) return undefined;
  if (launch.resume) return launch.providerThread === scope.conversation ? 'resume-decision' : 'other-resume';
  return launch.providerThread === launch.sessionId || launch.providerThread === scope.conversation
    ? 'fresh-session' : 'fresh-recovery';
}

export function planProviderResumeDecision(
  launch: ReturnType<typeof planProviderLaunch>,
  scope: PlanProviderFixtureContract['resumeDecision']
): string | undefined {
  if (planProviderRecoveryLaunch(launch, scope) !== 'resume-decision') return undefined;
  return [
    'This session belongs to another account.',
    '',
    ' ❯ 1. Exit Claude Code',
    '   2. Change login',
    '   3. Copy to new account and continue',
    '',
  ].join('\n');
}

function waitAtResumeDecision(screen: string): void {
  if (!process.stdin.isTTY) throw Error('Synthetic resume decision requires a real terminal');
  process.stdin.setRawMode(true);
  process.stdin.once('data', () => {
    process.stderr.write('The Office sent unexpected input at the synthetic resume decision\n');
    process.exitCode = 1;
    process.stdin.destroy();
  });
  process.stdout.write(screen);
  process.stdin.resume();
}
/** Fixed argv transport only: no shell, provider/backend emulation, caller token or command from stdin. */
export async function planFixtureCli(
  args: readonly string[],
  input?: string,
  context?: 'sdk-without-mux',
  observed?: (child: PlanOfficeForceChild) => void,
  signal?: AbortSignal
) {
  if (context !== undefined && context !== 'sdk-without-mux') throw Error('Fixed SDK child context refused');
  if (observed && context !== 'sdk-without-mux') throw Error('Actual SDK child observation context refused');
  if (signal && args.join(' ') !== 'worker-callback chat-wake') throw Error('Only the background wake is cancellable');
  return new Promise<{
    exitCode: number | null;
    signal: string | null;
    stdout: string;
    stderr: string;
    stdoutSha256: string;
    stderrSha256: string;
  }>((resolve, reject) => {
    const child = spawn(WORKER_CLIENT_ENTRY, [...args], {
      stdio: ['pipe', 'pipe', 'pipe'],
      shell: false,
      signal,
      ...(context === 'sdk-without-mux' ? { env: planOfficeForceEnvironment(process.env) } : {}),
    });
    const chunks: Buffer[][] = [[], []];
    let length = 0,
      failed = false,
      closed = false;
    let observation: Promise<void> | undefined;
    const fail = (error: Error, kill = true) => {
      if (failed) return;
      failed = true;
      if (kill) child.kill('SIGKILL');
      reject(error);
    };
    // The managed wake callback has its own bounded polling window. Its
    // generation closes on a newer turn, or the fixture aborts it on input.
    const timer = signal ? undefined : setTimeout(() => fail(Error('Fixed fixture CLI deadline')), 20000);
    for (const [index, stream] of [child.stdout, child.stderr].entries())
      stream.on('data', (chunk: Buffer) => {
        length += chunk.length;
        if (length > 65536) fail(Error('Fixed fixture CLI output bound'));
        else chunks[index]!.push(chunk);
      });
    child.once('error', fail);
    child.once('spawn', () => {
      if (!observed) return;
      observation = observePlanOfficeForceChild(child.pid!, args, process.env, () => closed)
        .then((proof) => {
          observed(proof);
        })
        .catch(() => {
          fail(Error('Actual SDK CLI child context unconfirmed; no retry'), false);
        });
    });
    child.stdin.once('error', () => fail(Error('Fixed fixture CLI stdin unconfirmed')));
    child.once('close', async (exitCode, signal) => {
      closed = true;
      clearTimeout(timer);
      if (observed) {
        if (!observation) {
          fail(Error('Actual SDK child spawn unconfirmed'), false);
          return;
        }
        await observation;
      }
      if (failed) return;
      resolve({
        exitCode,
        signal,
        stdout: Buffer.concat(chunks[0]!).toString('utf8'),
        stderr: Buffer.concat(chunks[1]!).toString('utf8'),
        stdoutSha256: createHash('sha256').update(Buffer.concat(chunks[0]!)).digest('hex'),
        stderrSha256: createHash('sha256').update(Buffer.concat(chunks[1]!)).digest('hex'),
      });
    });
    child.stdin.end(input ?? '');
  });
}
export async function planFixtureStage<T>(
  files: Pick<PlanProviderFixtureFiles, 'diagnostic'>,
  stage: PlanFixtureDiagnosticStage,
  run: () => T | Promise<T>
): Promise<T> {
  files.diagnostic(stage, 'issued');
  let value: T;
  try {
    value = await run();
  } catch (error) {
    files.diagnostic(stage, 'failed');
    throw error;
  }
  files.diagnostic(stage, 'returned');
  return value;
}
function probeStage(args: readonly string[]): PlanFixtureDiagnosticStage {
  const command = args.join(' ');
  if (command === 'agent capabilities --json') return 'capabilities';
  if (command === 'worker-callback hook-event --event stop') return 'hook-stop';
  if (command === 'worker-callback hook-event --event prompt_submitted') return 'hook-prompt';
  if (command === 'worker-callback chat-wake') return 'hook-wake';
  if (command === 'worker-callback chat-context UserPromptSubmit') return 'hook-context';
  if (command === 'plans --json') return 'plans';
  if (command === 'agent plan-move list --json') return 'move-list';
  if (args[0] === 'agent' && args[1] === 'plan-move' && /^[a-zA-Z0-9][a-zA-Z0-9_-]{0,99}$/.test(args[3] ?? '')) {
    if (args.length === 5 && args[2] === 'status' && args[4] === '--json') return 'move-status';
    if (
      args.length === 7 &&
      args[2] === 'approve' &&
      args[4] === '--handoff-file' &&
      args[5] === '/home/agent/.fixture/plan-handoff-' + args[3] + '.txt' &&
      args[6] === '--json'
    )
      return 'move-approve';
  }
  throw Error('Fixed fixture diagnostic stage refused');
}
export function observedPlanFixtureCli(
  files: Pick<PlanProviderFixtureFiles, 'diagnostic'>,
  run = planFixtureCli
): typeof planFixtureCli {
  return async (args, input, context, observed, signal) => {
    const stage = probeStage(args);
    files.diagnostic(stage, 'issued');
    let reply: Awaited<ReturnType<typeof planFixtureCli>>;
    try {
      reply = await run(args, input, context, observed, signal);
    } catch (error) {
      files.diagnostic(stage, 'failed');
      throw error;
    }
    const returned = reply.signal === null && (reply.exitCode === 0 || (stage === 'hook-wake' && reply.exitCode === 2));
    files.diagnostic(stage, returned ? 'returned' : 'failed', {
      exitCode: reply.exitCode,
      signal: reply.signal,
      stdoutSha256: reply.stdoutSha256,
      stderrSha256: reply.stderrSha256,
    });
    return reply;
  };
}
export async function planProviderMain(args = process.argv.slice(2)) {
  if (args.length === 1 && (args[0] === '--version' || args[0] === '-v')) {
    process.stdout.write('2.1.251 (Claude Code; synthetic plan fixture)\n');
    return;
  }
  if (args.length === 1 && (args[0] === '--help' || args[0] === '-h')) {
    process.stdout.write('Synthetic external plan provider; ordinary managed launch only.\n');
    return;
  }
  if (args.length === 3 && args[0] === 'auth' && args[1] === 'status' && args[2] === '--json') {
    const status =
      process.env.HOME === '/home/agent'
        ? new PlanProviderFixtureFiles('/home/agent', process.env.CLAUDE_CONFIG_DIR).authStatus()
        : planFixtureAccountStatus(process.env.CLAUDE_CONFIG_DIR);
    process.stdout.write(JSON.stringify(status) + '\n');
    return;
  }
  const files = new PlanProviderFixtureFiles('/home/agent', process.env.CLAUDE_CONFIG_DIR);
  const launch = await planFixtureStage(files, 'launch-parse', () => planProviderLaunch(args, process.env));
  const contract = await planFixtureStage(files, 'contract-read', () => files.contract());
  const recoveryLaunch = planProviderRecoveryLaunch(launch, contract.resumeDecision);
  if (recoveryLaunch) files.recoveryLaunch(launch.sessionId, recoveryLaunch);
  if (recoveryLaunch === 'fresh-session' || recoveryLaunch === 'other-resume')
    throw Error('The synthetic recovery scenario launched the wrong conversation');
  const decision = planProviderResumeDecision(launch, contract.resumeDecision);
  if (decision !== undefined) {
    waitAtResumeDecision(decision);
    return;
  }
  // Simulate SDK startup refresh BEFORE the measured request captures source material.
  if (
    contract.refreshAccountId !== null &&
    process.env.CLAUDE_CONFIG_DIR !== undefined &&
    process.env.CLAUDE_CONFIG_DIR !== '/home/agent/.claude'
  )
    await planFixtureStage(files, 'startup-refresh', () => files.refreshAuthOnce(contract.refreshAccountId!));
  let release: { id: string; resolve: () => void } | undefined;
  const cli = observedPlanFixtureCli(files);
  const fake = new BoxedPlanProviderFixture(
    contract,
    { ...launch, namespacePid: process.pid },
    {
      cli: (args, input, signal) => cli(args, input, undefined, undefined, signal),
      prepareApproval: async (id, handoff) => files.prepareApproval(id, handoff),
      allowApproval: async (id) => files.allowApproval(id),
      refreshAuthOnce: async (id) => {
        // Legacy source auth is NOT installed-generation lineage and never counts as a refresh.
        if (process.env.CLAUDE_CONFIG_DIR === undefined || process.env.CLAUDE_CONFIG_DIR === '/home/agent/.claude')
          return;
        files.refreshAuthOnce(id);
      },
      beforeApproval: async (id) => {
        await new Promise<void>((resolve, reject) => {
          const timer = setTimeout(() => {
            release = undefined;
            reject(Error('Synthetic approval pause deadline'));
          }, 30000);
          release = {
            id,
            resolve: () => {
              clearTimeout(timer);
              release = undefined;
              resolve();
            },
          };
          process.stdout.write('BCPLAN_APPROVAL_PAUSED_' + id + '\n');
        });
      },
      record: async (report) => files.record(report),
      output: (text) => process.stdout.write(text),
    },
    launch.settings
  );
  await planFixtureStage(files, 'startup-sequence', () => fake.start(recoveryLaunch === 'fresh-recovery'));
  let stopped = false;
  let buffer = '',
    serial = Promise.resolve();
  let turn = 0;
  let wake: AbortController | undefined;
  const refuse = (message: string) => {
    if (stopped) return;
    stopped = true;
    wake?.abort();
    process.stderr.write(message + '\n');
    process.exitCode = 1;
    process.stdin.destroy();
  };
  const armWake = () => {
    const pending = new AbortController();
    wake = pending;
    void fake.waitForChatWake(pending.signal).then((offered) => {
      if (wake !== pending || pending.signal.aborted || stopped) return;
      wake = undefined;
      if (offered) enqueue(async () => !!(await fake.turn(undefined, true)));
    }).catch(() => {
      if (!pending.signal.aborted) refuse('Synthetic plan wake unconfirmed');
    });
  };
  const enqueue = (work: () => Promise<boolean>) => {
    wake?.abort();
    wake = undefined;
    const sequence = ++turn;
    serial = serial.then(async () => {
      if (stopped) return;
      const idle = await work();
      if (idle && !stopped && sequence === turn) armWake();
    }).catch(() => {
      // No retry or fabricated idle after an unknown physical callback.
      refuse('Synthetic plan turn unconfirmed');
    });
  };
  process.stdin.setEncoding('utf8');
  process.stdin.on('data', (chunk: string) => {
    buffer += chunk;
    if (Buffer.byteLength(buffer) > 65536) {
      refuse('Synthetic input bound refused');
      return;
    }
    const lines = buffer.split(/[\r\n]/);
    buffer = lines.pop()!;
    for (const line of lines) {
      if (!line) continue;
      if (release && line === 'BOXED_PLAN_APPROVAL_RELEASE_' + release.id) {
        release.resolve();
        continue;
      }
      enqueue(async () => {
        const viewer = /^BOXED_VIEWER_COMMAND_([a-f0-9]{8}(?:-[a-f0-9]{4}){3}-[a-f0-9]{12})$/.exec(line);
        if (viewer) {
          const input = files.viewerCommand(viewer[1]!);
          await runPlanOfficeViewerCommand(input, contract.employeeId, files, planFixtureCli);
          process.stdout.write('BCVIEW_RETURNED_' + input.id + '\n');
          return !!(await fake.turn()); // real Stop and consuming-close barrier; never caller-supplied CLI arguments
        }
        const force = /^BOXED_PLAN_FORCE_(PREPARE|EXECUTE)_([a-f0-9]{8}(?:-[a-f0-9]{4}){3}-[a-f0-9]{12})$/.exec(line);
        if (force) {
          if (contract.sdkForceEnabled !== true) throw Error('SDK force cooperation was not selected');
          const input = files.forceInput(force[2]!);
          if (force[1] === 'PREPARE') {
            await preparePlanOfficeAgentForce(input, contract.employeeId, files, planFixtureCli);
            process.stdout.write('BCPLAN_FORCE_PREPARED_' + input.id + '\n');
            return !!(await fake.turn());
          }
          // Real prompt callback marks the SDK active; force skips idle/approval.
          const prompt = await planFixtureCli(
            ['worker-callback', 'hook-event', '--event', 'prompt_submitted'],
            JSON.stringify({ session_id: launch.providerThread, source: 'synthetic-plan-provider' })
          );
          if (prompt.exitCode !== 0 || prompt.signal !== null || prompt.stdout !== '')
            throw Error('Actual force prompt callback unconfirmed');
          await executePlanOfficeAgentForce(input, contract.employeeId, files, planFixtureCli);
          return false;
        }
        const probe = /^BOXED_PLAN_PERMISSION_PROBE_([a-f0-9]{8}(?:-[a-f0-9]{4}){3}-[a-f0-9]{12})$/.exec(line);
        if (probe) {
          const input = files.permissionProbe(probe[1]!);
          await runPlanOfficePermissionProbe(input, contract.employeeId, (kind, value) =>
            files.permissionProbeRecord(kind, value)
          );
          process.stdout.write('BCPLAN_PERMISSION_RETURNED_' + input.id + '\n');
          return !!(await fake.turn()); // real Stop/consuming-close barrier restores the final empty composer
        }
        return !!(await fake.turn(line));
      });
    }
  });
  process.stdin.once('end', () => {
    stopped = true;
    wake?.abort();
  });
  process.stdin.resume();
  armWake();
}
export function planProviderIsMain(file: string | undefined) {
  if (!file) return false;
  try {
    return import.meta.url === pathToFileURL(realpathSync(file)).href;
  } catch (error) {
    if (['ENOENT', 'ENOTDIR'].includes((error as NodeJS.ErrnoException).code ?? '')) return false;
    throw error;
  }
}
if (planProviderIsMain(process.argv[1]))
  await planProviderMain().catch(() => {
    process.stderr.write('Synthetic plan provider refused\n');
    process.exitCode = 1;
  });
