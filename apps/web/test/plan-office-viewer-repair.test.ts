/** Source contracts over controlled ports only. Actual SDK/native acceptance
 * requires the mandatory hosted team Driver; these DTOs grant no authority. */
import { afterEach, expect, it, vi } from 'vitest';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { createHash, randomUUID } from 'node:crypto';
import { spawnSync } from 'node:child_process';
import { DockerWorkerIdentityAuthentication } from '../src/docker-worker-identity.js';
import type { MuxSession } from '../src/mux-interface.js';
import { LEGACY as boxedCanary } from './fixtures/boxed-canary-fixture-contract.mjs';
import { installRecordedDockerViewer, recordedDockerViewerStat } from './helpers/recorded-docker-viewer.js';
import { planOfficeForceChildArgs } from './helpers/plan-office-force-child.js';
import {
  PlanOfficeViewerCommandInput,
  PlanOfficeViewerCommandReceipt,
  planOfficeViewerArgs,
  planOfficeViewerParentCommand,
  requirePlanOfficeViewerAttachment,
  requirePlanOfficeViewerTransport,
  planOfficeViewerPrompt,
  runPlanOfficeViewerCommand,
  planOfficeViewerDigest,
  lastMissingViewerCheck,
  runPlanOfficeViewerRepair,
  planOfficeWebsiteClientOperation,
  planOfficeWebsiteClientCommand,
  planOfficeWebsiteClientFailureStage,
  parsePlanOfficeViewerProcess,
  type PlanOfficeWebsiteClientInput,
} from './helpers/plan-office-viewer-repair.js';
import {
  PLAN_OFFICE_STARTUP_PREFIX,
  PLAN_OFFICE_WEBSITE_CLIENT_STAGES,
  planOfficeStartupDiagnostic,
} from './helpers/plan-office-startup-diagnostic.js';
const cleanups: Array<() => void> = [];
afterEach(() => {
  vi.restoreAllMocks();
  for (const close of cleanups.splice(0).reverse()) close();
});
const callerId = '11111111-1111-4111-8111-111111111111',
  callerSid = '22222222-2222-4222-8222-222222222222',
  targetId = '33333333-3333-4333-8333-333333333333',
  targetSid = '44444444-4444-4444-8444-444444444444';

it('keeps only a closed missing-client observation from the original viewer and its last attempt', () => {
  const line = (id: string, tag: string) =>
    'REVERIE-VIEWER 71: ' + createHash('sha256').update(id).digest('hex') + ' ' + tag;
  const original = line(targetSid, 'pane-issuance');
  const output = [
    line(targetSid, 'begin'), original, line(callerSid, 'client-attach'), 'unrelated private text',
  ].join('\n');
  expect(lastMissingViewerCheck(output, targetSid)).toBe('team-viewer-no-client-pane-issuance');
  expect(lastMissingViewerCheck(output, randomUUID())).toBeUndefined();
  expect(lastMissingViewerCheck(output + '\n' + line(targetSid, 'begin'), targetSid)).toBe('team-viewer-no-client-begin');
  for (const value of [line(targetSid, 'unexpected'), original + ' private text', 'prefix ' + original, '']) {
    expect(lastMissingViewerCheck(value, targetSid)).toBeUndefined();
  }
});

it('keeps viewer tracing opt-in and emits no raw session identifier or terminal data', () => {
  const module = new URL('../src/docker-viewer-diagnostic.ts', import.meta.url);
  const program = `import { traceViewerCheck } from ${JSON.stringify(module.href)};
    traceViewerCheck(process.argv[1], 'client-attach');`;
  const run = (setting: string) => {
    const child = spawnSync(process.execPath, ['--no-warnings', '--experimental-strip-types', '--input-type=module',
      '-e', program, targetSid], { encoding: 'utf8', env: { NODE_DEBUG: setting }, timeout: 10000 });
    expect(child.status).toBe(0);
    expect(child.stdout).toBe('');
    return child.stderr;
  };
  expect(run('')).toBe('');
  const trace = run('reverie-viewer');
  expect(trace).not.toContain(targetSid);
  expect(lastMissingViewerCheck(trace, targetSid)).toBe('team-viewer-no-client-client-attach');
});

function input(
  command: 'viewer-status' | 'reconnect-viewer' = 'viewer-status',
  expected: PlanOfficeViewerCommandInput['expected'] = 'allowed'
) {
  return PlanOfficeViewerCommandInput.parse({
    version: 1,
    purpose: 'reverie-ci-sdk-viewer-command-v1',
    id: randomUUID(),
    command,
    expected,
    callerEmployeeId: callerId,
    callerSessionId: callerSid,
    employeeId: targetId,
    sessionId: targetSid,
    sessionGeneration: 2,
  });
}
function credential() {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), 'viewer-sdk-'));
  fs.chmodSync(root, 0o700);
  cleanups.push(() => fs.rmSync(root, { recursive: true, force: true }));
  const binding = {
    employeeId: callerId,
    sessionId: callerSid,
    sessionGeneration: 1,
    owner: undefined,
    containerId: 'a'.repeat(64),
    credentialId: randomUUID(),
  };
  const auth = new DockerWorkerIdentityAuthentication(randomUUID(), Buffer.alloc(32, 78), {
    binding: () => binding,
    keyCurrent: () => true,
  });
  cleanups.push(() => auth.close());
  const file = path.join(root, 'identity');
  fs.writeFileSync(file, auth.issue(binding, () => true) + '\n', { mode: 0o600 });
  return {
    HOME: '/home/agent',
    REVERIE_SESSION_ID: callerSid,
    REVERIE_API_URL: 'http://synthetic.invalid:3000',
    REVERIE_WORKER_IDENTITY_FILE: file,
    REVERIE_MUX: '1',
  };
}
function child(args: readonly string[], identity: string) {
  return {
    childPid: process.pid + 1,
    parentPid: process.pid,
    childBirthTicks: '123',
    nodeStage: '/opt/reverie-worker-client/bin/node' as const,
    argsDigest: planOfficeViewerDigest(JSON.stringify(planOfficeForceChildArgs(args))),
    sessionId: callerSid,
    identityFileDigest: planOfficeViewerDigest(identity),
    childMuxAbsent: true as const,
    requiredEnvironmentMatched: true as const,
  };
}
it.each(['viewer-status', 'reconnect-viewer'] as const)(
  'uses only exact %s packaged child arguments, protected context and closed receipts',
  async (command) => {
    const value = input(command),
      env = credential(),
      records: Array<{ kind: string; value: unknown }> = [];
    const files = {
      viewerCommandRecord: vi.fn((kind, payload) => {
        records.push({ kind, value: payload });
      }),
    };
    const cli = vi.fn(async (args, _stdin, context, observed) => {
      expect(records.map((record) => record.kind)).toEqual(['issued']);
      expect(args).toEqual(['agent', command, targetId, '--json']);
      expect(context).toBe('sdk-without-mux');
      observed(child(args, env.REVERIE_WORKER_IDENTITY_FILE));
      return {
        exitCode: 0,
        signal: null,
        stdout: JSON.stringify({
          ...(command === 'reconnect-viewer' ? { state: 'viewer-connected' } : {}),
          reconnect: { state: 'connected', reason: 'connected', attempts: 0, retryAfterMs: 0 },
        }),
        stderr: '',
      };
    });
    const returned = await runPlanOfficeViewerCommand(value, callerId, files, cli, env);
    expect(records.map((record) => record.kind)).toEqual(['issued', 'returned']);
    expect(PlanOfficeViewerCommandReceipt.parse(returned).id).toBe(value.id);
    expect(JSON.stringify(records)).not.toContain(env.REVERIE_WORKER_IDENTITY_FILE);
    expect(env.REVERIE_MUX).toBe('1'); // helper never mutates the actual SDK environment
  }
);
it.each(['connected', 'missing', 'busy', 'success'] as const)(
  'accepts only a connected refusal for a late viewer request (%s)', async (outcome) => {
    const value = input('reconnect-viewer', 'already-connected');
    const env = credential();
    const record = vi.fn();
    const attempt = runPlanOfficeViewerCommand(value, callerId, { viewerCommandRecord: record },
      async (args, _stdin, _ctx, observed) => {
        observed(child(args, env.REVERIE_WORKER_IDENTITY_FILE));
        const status = outcome === 'busy' ? { state: 'connecting', reason: 'in-progress' } :
          { state: 'connected', reason: 'connected' };
        return {
          exitCode: outcome === 'success' ? 0 : 4,
          signal: null,
          stdout: outcome === 'missing' ? '' : JSON.stringify({ reconnect: { ...status, attempts: 0, retryAfterMs: 0 } }),
          stderr: '',
        };
      }, env);
    if (outcome === 'connected') {
      await expect(attempt).resolves.toMatchObject({ exitCode: 4, reconnect: { state: 'connected' } });
      expect(record).toHaveBeenCalledTimes(2);
    } else {
      await expect(attempt).rejects.toThrow();
      expect(record).toHaveBeenCalledOnce();
    }
  }
);
it('records a revoked-grant CLI refusal without inventing an HTTP status or publishing hostile output', async () => {
  const value = input('viewer-status', 'denied'),
    env = credential(),
    record = vi.fn();
  const hostile = 'HOSTILE_CREDENTIAL_OUTPUT_DO_NOT_PUBLISH';
  const returned = await runPlanOfficeViewerCommand(
    value,
    callerId,
    { viewerCommandRecord: record },
    async (args, _stdin, _ctx, observed) => {
      observed(child(args, env.REVERIE_WORKER_IDENTITY_FILE));
      return { exitCode: 4, signal: null, stdout: hostile, stderr: hostile };
    },
    env
  );
  expect(returned.exitCode).toBe(4);
  expect(returned.reconnect).toBeNull();
  expect(JSON.stringify(record.mock.calls)).not.toContain(hostile);
  expect(returned).not.toHaveProperty('httpStatus');
});
it('an unexpectedly allowed post-revoke status cannot become a denial receipt', async () => {
  const env = credential(),
    value = input('viewer-status', 'denied'),
    record = vi.fn();
  await expect(
    runPlanOfficeViewerCommand(
      value,
      callerId,
      { viewerCommandRecord: record },
      async (args, _stdin, _ctx, observed) => {
        observed(child(args, env.REVERIE_WORKER_IDENTITY_FILE));
        return { exitCode: 0, signal: null, stdout: '{}', stderr: '' };
      },
      env
    )
  ).rejects.toThrow();
  expect(record.mock.calls.map((call) => call[0])).toEqual(['issued']);
});
it('refuses an absent worker context before publishing intent or invoking any child', async () => {
  const record = vi.fn(),
    cli = vi.fn();
  await expect(
    runPlanOfficeViewerCommand(input(), callerId, { viewerCommandRecord: record }, cli, {
      HOME: '/home/agent',
      REVERIE_SESSION_ID: callerSid,
      REVERIE_MUX: '1',
    })
  ).rejects.toThrow('protected credential');
  expect(record).not.toHaveBeenCalled();
  expect(cli).not.toHaveBeenCalled();
});
it('an exclusive issued-write refusal prevents even the child binding GET and never retries', async () => {
  const env = credential(),
    cli = vi.fn(),
    record = vi.fn(() => {
      throw Error('existing intent');
    });
  await expect(
    runPlanOfficeViewerCommand(input(), callerId, { viewerCommandRecord: record }, cli, env)
  ).rejects.toThrow('existing intent');
  expect(record).toHaveBeenCalledOnce();
  expect(cli).not.toHaveBeenCalled();
});
it.each([
  'unobservable',
  'wrong-parent',
  'wrong-session',
  'wrong-args',
  'wrong-credential',
  'unknown-reply',
  'hostile-projection',
])('does not publish a successful SDK receipt for %s', async (fault) => {
  const env = credential(),
    value = input('reconnect-viewer'),
    record = vi.fn();
  const cli = vi.fn(async (args, _stdin, _ctx, observed) => {
    const proof = child(args, env.REVERIE_WORKER_IDENTITY_FILE);
    if (fault === 'wrong-parent') proof.parentPid++;
    if (fault === 'wrong-session') proof.sessionId = targetSid;
    if (fault === 'wrong-args') proof.argsDigest = '0'.repeat(64);
    if (fault === 'wrong-credential') proof.identityFileDigest = '0'.repeat(64);
    if (fault !== 'unobservable') observed(proof);
    return {
      exitCode: fault === 'unknown-reply' ? null : 0,
      signal: null,
      stdout: JSON.stringify({
        state: 'viewer-connected',
        reconnect: { state: 'connected', reason: 'connected', attempts: 0, retryAfterMs: 0 },
        ...(fault === 'hostile-projection' ? { token: 'HOSTILE' } : {}),
      }),
      stderr: '',
    };
  });
  await expect(
    runPlanOfficeViewerCommand(value, callerId, { viewerCommandRecord: record }, cli, env)
  ).rejects.toThrow();
  expect(cli).toHaveBeenCalledOnce();
  expect(record.mock.calls.map((call) => call[0])).toEqual(['issued']);
});
it.each([
  { command: 'restart-employee' },
  { command: 'reconnect-viewer', expected: 'denied' },
  { command: 'viewer-status', expected: 'already-connected' },
  { employeeId: callerId },
  { sessionId: callerSid },
  { args: ['--force'] },
  { ownerCookie: 'HOSTILE' },
  { sessionGeneration: 0 },
])('closes SDK viewer requests before transport: %j', (change) => {
  expect(() => PlanOfficeViewerCommandInput.parse({ ...input(), ...change })).toThrow();
});
it('publishes only one canonical CR trigger and the fixed command vector', () => {
  const value = input();
  expect(planOfficeViewerArgs(value)).toEqual(['agent', 'viewer-status', targetId, '--json']);
  expect(planOfficeViewerPrompt(value.id)).toEqual({ input: 'BOXED_VIEWER_COMMAND_' + value.id + '\r', useMux: true });
  expect(() => planOfficeViewerPrompt(value.id + ';danger')).toThrow();
});

const prefix = '/nix/store/' + 'a'.repeat(32);
function website(): NonNullable<PlanOfficeWebsiteClientInput['expected']> {
  return {
    sessionId: targetSid,
    muxName: 'reverie-' + targetSid.slice(0, 8),
    pid: 31,
    birth: '40',
    tty: '/dev/pts/2',
    ttyStamp: '3:4:5:1000:100:8592',
    parentBirth: '11',
    parentCommandDigest: '1'.repeat(64),
    serverPid: 21,
    serverBirth: '20',
    socketPath: '/tmp/tmux-1000/reverie',
    socketStamp: '1:2:0:1000:100:49536',
    outerPid: 22,
    outerBirth: '30',
    outerCommandDigest: '2'.repeat(64),
    outerForm: 'paid-launch',
    manifestDigest: '3'.repeat(64),
  };
}
function websiteInput(): PlanOfficeWebsiteClientInput {
  return {
    operation: 'detach',
    transport: { kind: 'paid-launch' },
    sessionId: targetSid,
    pid: 31,
    outerPid: 22,
    containerId: 'b'.repeat(64),
    operationId: randomUUID(),
    controlCommand: [
      prefix + '-node/bin/node',
      prefix + '-runtime/lib/reverie/dist/index.js',
      'web',
      '--host',
      '0.0.0.0',
      '--port',
      '3000',
    ],
    expected: website(),
  };
}
it('verifies the command running as PID 1 after the control entrypoint execs the installed front', () => {
  const { controlCommand } = websiteInput();
  const front = prefix + '-front/bin/reverie-front';
  const node = prefix + '-resolved-node/bin/node';
  const expected = [
    front, '--node', node, '--entrypoint', controlCommand[1],
    '--data-dir', '/fixture/data',
    '--tls-cert', '/fixture/data/certs/server.crt', '--tls-key', '/fixture/data/certs/server.key',
    '--', 'web', '--host', '0.0.0.0', '--port', '3000',
  ];
  expect(planOfficeViewerParentCommand(controlCommand, front, node)).toEqual(expected);
  expect(() => planOfficeViewerParentCommand(controlCommand, undefined, node)).toThrow();
  expect(() => planOfficeViewerParentCommand(controlCommand, controlCommand[0], node)).toThrow();
});

it('accepts only the native front’s exact attach-only tmux client for the selected session', () => {
  const { muxName } = website();
  const args = [
    'tmux', '-N', '-L', 'reverie',
    'if-shell', '-F', '-t', '=' + muxName + ':',
    '#{&&:#{==:#{session_name},' + muxName + '},#{!=:#{m:* xterm-256color:indn@ *, #{terminal-overrides} },1}}',
    'set-option -as terminal-overrides ,xterm-256color:indn@', ';',
    'attach-session', '-t', '=' + muxName,
  ];
  requirePlanOfficeViewerAttachment({ parent: 1, args }, muxName);
  expect(() => requirePlanOfficeViewerAttachment({ parent: 7, args }, muxName)).toThrow();
  for (const changed of [
    args.filter(arg => arg !== '-N'),
    [...args.slice(0, -1), muxName],
    [...args.slice(0, -1), '=' + muxName + '0'],
    args.map(arg => arg === 'reverie' ? 'other' : arg),
    [...args.slice(0, 4), ...args.slice(-3)],
    args.map(arg => arg === '=' + muxName + ':' ? '=other:' : arg),
    args.map(arg => arg.replace('session_name},' + muxName, 'session_name},other')),
    args.map(arg => arg.replace('indn@ *,', 'indn@*,')),
    args.map(arg => arg.startsWith('set-option ') ? arg + ',other' : arg),
    [...args, '-d'],
  ]) expect(() => requirePlanOfficeViewerAttachment({ parent: 1, args: changed }, muxName)).toThrow();
});

it('requires the original native pane and hook generation for the caller restored across the restart', () => {
  const { sessionId, operationId, containerId } = websiteInput();
  const pane = { paneId: '%4', panePid: 812, paneStartTicks: '952', hooks: { kind: 'generation', generation: 'a'.repeat(64) } } as const;
  const caller = { sessionId, operationId, containerId, transport: { kind: 'restored-attachment', pane } } as const;
  const prefix = [
    '/bin/docker', '--host', 'unix:///run/reverie-engine/docker.sock', 'exec', '-it', '--workdir', boxedCanary.workdir,
    '--env', 'REVERIE_SESSION_ID=' + sessionId, '--env', 'REVERIE_DOCKER_OPERATION_ID=' + operationId, containerId,
  ];
  const attach = [
    ...prefix, '/opt/reverie-worker-tools/reverie-docker-resources', 'provider-view', 'attach', sessionId, operationId,
    'generation', pane.paneId, String(pane.panePid), pane.paneStartTicks, pane.hooks.generation,
  ];
  const check = (args: string[]) => requirePlanOfficeViewerTransport({ parent: 71, args }, 71, caller);
  check(attach);
  for (const value of attach.slice(prefix.length))
    expect(() => check(attach.map(arg => arg === value ? value + '0' : arg))).toThrow();
  expect(() => check([...prefix, 'sh', '-lc', 'launch'])).toThrow();
  expect(() => check([...attach, 'extra'])).toThrow();
  expect(() => requirePlanOfficeViewerTransport({ parent: 71, args: attach }, 71, websiteInput())).toThrow();

  const detach = vi.fn(), open = vi.fn();
  expect(() => planOfficeWebsiteClientOperation({ ...websiteInput(), ...caller }, { open, detach })).toThrow();
  expect(open).not.toHaveBeenCalled();
  expect(detach).not.toHaveBeenCalled();
});

it('rechecks the complete original tuple with both readonly TTY descriptors held before one exact detach', () => {
  const events: string[] = [],
    close = [
      vi.fn(() => {
        events.push('close1');
      }),
      vi.fn(() => {
        events.push('close2');
      }),
    ];
  const open = vi.fn(() => {
    events.push('open');
    return { value: website(), close: close[open.mock.calls.length - 1]! };
  });
  const detach = vi.fn((tty) => {
    expect(tty).toBe('/dev/pts/2');
    expect(close.every((fn) => fn.mock.calls.length === 0)).toBe(true);
    events.push('detach');
  });
  expect(planOfficeWebsiteClientOperation(websiteInput(), { open, detach })).toEqual(website());
  expect(events).toEqual(['open', 'open', 'detach', 'close2', 'close1']);
  expect(detach).toHaveBeenCalledOnce();
});
it.each([
  'pid',
  'birth',
  'tty',
  'ttyStamp',
  'serverPid',
  'serverBirth',
  'socketPath',
  'socketStamp',
  'outerPid',
  'outerBirth',
  'outerCommandDigest',
  'manifestDigest',
] as const)('changed %s refuses before detaching any client and closes both observations once', (field) => {
  const first = website(),
    second = structuredClone(first);
  Reflect.set(
    second,
    field,
    typeof second[field] === 'number' ? Number(second[field]) + 1 : String(second[field]) + '9'
  );
  const close1 = vi.fn(),
    close2 = vi.fn(),
    detach = vi.fn();
  const open = vi
    .fn()
    .mockReturnValueOnce({ value: first, close: close1 })
    .mockReturnValueOnce({ value: second, close: close2 });
  expect(() => planOfficeWebsiteClientOperation(websiteInput(), { open, detach })).toThrow('unconfirmed');
  expect(detach).not.toHaveBeenCalled();
  expect(close1).toHaveBeenCalledOnce();
  expect(close2).toHaveBeenCalledOnce();
});
it('a detach response or consuming-close failure is unknown, without retry or success', () => {
  for (const where of ['detach', 'close']) {
    const close = vi.fn(() => {
      if (where === 'close') throw Error('close unknown');
    });
    const open = vi.fn(() => ({ value: website(), close }));
    const detach = vi.fn(() => {
      if (where === 'detach') throw Error('response lost');
    });
    expect(() => planOfficeWebsiteClientOperation(websiteInput(), { open, detach })).toThrow('never repeat');
    expect(detach).toHaveBeenCalledOnce();
    expect(close).toHaveBeenCalledTimes(2);
  }
});
it.each([undefined, null, false, 0, ''])('even a falsy thrown detach result stays unknown: %j', (cause) => {
  const close = vi.fn(),
    detach = vi.fn(() => {
      throw cause;
    });
  expect(() =>
    planOfficeWebsiteClientOperation(websiteInput(), { open: () => ({ value: website(), close }), detach })
  ).toThrow('never repeat');
  expect(detach).toHaveBeenCalledOnce();
  expect(close).toHaveBeenCalledTimes(2);
});

it.each([
  ['first-open', 1, 0, 0],
  ['second-open', 2, 0, 1],
  ['compare', 2, 0, 2],
  ['detach', 2, 1, 2],
  ['close', 2, 1, 2],
] as const)(
  'projects only the entered %s stage without retrying or losing cleanup',
  (where, opens, detaches, closes) => {
    const instance = 'a'.repeat(32),
      secret = 'synthetic-private-error-contents';
    const report = vi.fn(),
      close = vi.fn(() => {
        if (where === 'close') throw Error(secret);
      });
    const open = vi.fn(() => {
      if (
        (where === 'first-open' && open.mock.calls.length === 1) ||
        (where === 'second-open' && open.mock.calls.length === 2)
      )
        throw Error(secret);
      const value = website();
      if (where === 'compare' && open.mock.calls.length === 2) value.pid++;
      return { value, close };
    });
    const detach = vi.fn(() => {
      if (where === 'detach') throw Error(secret);
    });
    expect(() => planOfficeWebsiteClientCommand(websiteInput(), instance, { open, detach }, report)).toThrow(
      'never repeat'
    );
    expect(open).toHaveBeenCalledTimes(opens);
    expect(detach).toHaveBeenCalledTimes(detaches);
    expect(close).toHaveBeenCalledTimes(closes);
    expect(report).toHaveBeenCalledOnce();
    const frame = report.mock.calls[0]![0] as string;
    expect(frame).not.toContain(secret);
    expect(planOfficeWebsiteClientFailureStage(frame, instance)).toBe('team-viewer-client-' + where);
    expect(planOfficeWebsiteClientFailureStage(frame, 'b'.repeat(32))).toBeUndefined();
  }
);

it('does not publish a successful observation as failure evidence or authorize a detach', () => {
  const report = vi.fn(),
    close = vi.fn(),
    detach = vi.fn();
  const input = { ...websiteInput(), operation: 'observe' };
  Reflect.deleteProperty(input, 'expected');
  expect(
    planOfficeWebsiteClientCommand(
      input,
      'a'.repeat(32),
      {
        open: () => ({ value: website(), close }),
        detach,
      },
      report
    )
  ).toEqual(website());
  expect(report).not.toHaveBeenCalled();
  expect(detach).not.toHaveBeenCalled();
  expect(close).toHaveBeenCalledTimes(2);
});

it('rejects invalid command correlation and inputs before opening or detaching', () => {
  const instance = 'a'.repeat(32),
    open = vi.fn(),
    detach = vi.fn(),
    report = vi.fn();
  for (const bad of ['', 'private', instance + '0']) {
    expect(() => planOfficeWebsiteClientCommand(websiteInput(), bad, { open, detach }, report)).toThrow();
  }
  expect(report).not.toHaveBeenCalled();
  expect(() => planOfficeWebsiteClientCommand({}, instance, { open, detach }, report)).toThrow();
  expect(open).not.toHaveBeenCalled();
  expect(detach).not.toHaveBeenCalled();
  expect(planOfficeWebsiteClientFailureStage(report.mock.calls[0]![0], instance)).toBe('team-viewer-client-input');
});

it('accepts only one canonical run-correlated website failure frame and never raw child text', () => {
  const instance = 'a'.repeat(32);
  const frame = (stage: Parameters<typeof planOfficeStartupDiagnostic>[0]) =>
    PLAN_OFFICE_STARTUP_PREFIX + JSON.stringify(planOfficeStartupDiagnostic(stage, instance, Error('private'))) + '\n';
  for (const stage of PLAN_OFFICE_WEBSITE_CLIENT_STAGES)
    expect(planOfficeWebsiteClientFailureStage(frame(stage), instance)).toBe(stage);
  const valid = frame('team-viewer-client-transport');
  expect(planOfficeWebsiteClientFailureStage('private stderr\n' + valid, instance)).toBe(
    'team-viewer-client-transport'
  );
  for (const invalid of [
    frame('driver-contract'),
    valid + valid,
    valid.trimEnd(),
    valid.replace('"version":1', '"version":1,"private":"contents"'),
    valid.replace('"version":1', '"version":1,"version":1'),
    'x'.repeat(65536) + valid,
  ])
    expect(planOfficeWebsiteClientFailureStage(invalid, instance)).toBeUndefined();
});

function rawProcess() {
  const recorder = installRecordedDockerViewer();
  const row: MuxSession = {
    sessionId: targetSid,
    muxName: 'reverie-' + targetSid.slice(0, 8),
    pid: 72,
    createdAt: 1,
    workingDir: boxedCanary.workdir,
    mode: 'claude',
    attached: true,
  };
  recorder.seed(
    row,
    {
      argv: [
        '/bin/docker',
        '--host',
        'unix:///run/reverie-engine/docker.sock',
        'exec',
        '-it',
        '--workdir',
        boxedCanary.workdir,
      ],
      shellCommand: 'fixed fixture command',
    },
    71
  );
  return recorder.data(72);
}
it('the hosted observer parser independently pins the actual post-wrapper Docker leaf argv0 and process incarnation', () => {
  const raw = rawProcess(),
    observed = parsePlanOfficeViewerProcess(raw, 72, '/bin/docker');
  expect(observed.args[0]).toBe(raw.executables['/bin/docker'].argv0);
  expect(observed.args[0]).not.toBe('/bin/docker');
  expect(observed.birth).toBeTruthy();
  expect(observed.parent).toBe(71);
});
it.each([
  'birth',
  'uid',
  'namespace',
  'self',
  'exe',
  'exe-inode',
  'manifest-owner',
  'manifest-write',
  'entry-write',
  'leaf-write',
  'argv0',
])('the actual hosted process parser refuses mismatched %s before any detach is possible', (fault) => {
  const raw = rawProcess();
  if (fault === 'birth') raw.statAfter = recordedDockerViewerStat(72, 71, '99999');
  if (fault === 'uid') raw.statusAfter = 'Uid:\t99999\t99999\t99999\t99999\n';
  if (fault === 'namespace') raw.namespaceAfter = 'pid:[99999]';
  if (fault === 'self') raw.selfStat = recordedDockerViewerStat(process.pid + 1, 1, '111');
  if (fault === 'exe') raw.exe += '-foreign';
  if (fault === 'exe-inode') raw.exeStat.ino = '99999';
  if (fault === 'manifest-owner') raw.manifest.stat.uid = process.getuid!();
  if (fault === 'manifest-write') raw.manifest.stat.mode |= 0o200;
  if (fault === 'entry-write') raw.executables['/bin/docker'].entry.stat.mode |= 0o200;
  if (fault === 'leaf-write') raw.executables['/bin/docker'].stat.mode |= 0o200;
  if (fault === 'argv0')
    raw.cmdline = Buffer.from(
      ['/bin/docker', ...raw.cmdline.toString('utf8').slice(0, -1).split('\0').slice(1)].join('\0') + '\0'
    );
  expect(() => parsePlanOfficeViewerProcess(raw, 72, '/bin/docker')).toThrow();
});

function receipt(
  command: 'viewer-status' | 'reconnect-viewer',
  expected: PlanOfficeViewerCommandInput['expected'],
  id: string,
  connected: boolean
) {
  const value = { ...input(command, expected), id };
  return PlanOfficeViewerCommandReceipt.parse({
    ...value,
    purpose: 'reverie-ci-sdk-viewer-command-returned-v1',
    namespacePid: process.pid,
    child: child(planOfficeViewerArgs(value), '/synthetic/identity'),
    exitCode: expected === 'allowed' ? 0 : 4,
    reconnect:
      expected === 'denied'
        ? null
        : {
            state: connected ? 'connected' : 'blocked',
            reason: connected ? 'connected' : 'not-attempted',
            attempts: 0,
            retryAfterMs: 0,
          },
    stdoutSha256: 'a'.repeat(64),
    stderrSha256: 'b'.repeat(64),
  });
}
const readyToRepair = {
  state: 'blocked', reason: 'not-attempted', attempts: 0, retryAfterMs: 0, observation: 'outer-pane-responsive',
};
const restored = { ...readyToRepair, state: 'connected', reason: 'connected' };
it.each(['connecting', 'connected', 'blocked'] as const)(
  'observes automatic recovery from %s before testing that a late manual request cannot replace the viewer',
  async (first) => {
    const sequence: string[] = [];
    const initial = first === 'connecting' ? { state: first, reason: 'in-progress' } :
      first === 'connected' ? restored : readyToRepair;
    let count = 0;
    const observe = vi.fn().mockResolvedValue(restored);
    if (first === 'blocked') observe.mockResolvedValueOnce(readyToRepair);
    if (first !== 'connected')
      observe.mockResolvedValueOnce({ ...readyToRepair, state: 'connecting', reason: 'in-progress' });
    const result = await runPlanOfficeViewerRepair({
      current: () => {},
      grant: async () => {},
      draft: async () => {},
      snapshot: async () => ++count,
      detach: async () => { sequence.push('detach'); },
      observe,
      command: async (cmd, expected, id) => {
        sequence.push(cmd + '/' + expected);
        const value = receipt(cmd, expected, id, true);
        if (sequence.length === 2) return { ...value, reconnect: { ...value.reconnect!, state: first, reason: initial.reason } };
        return value;
      },
      verify: (a, b, mode) => { sequence.push([a, b, mode].join('/')); },
      record: () => {},
    });
    expect(sequence).toEqual([
      'detach', 'viewer-status/allowed', '1/2/replaced', 'reconnect-viewer/already-connected',
      'viewer-status/allowed', '2/3/same', 'viewer-status/denied', '3/4/same',
    ]);
    expect(result.automatic).toBe(2);
    expect(result.beforeReconnect).toEqual(restored);
    expect(result.repaired.exitCode).toBe(4);
  }
);
it('requires the actual one-detach/status/repair/status/revoke/refusal sequence and post-revoke equality before completion', async () => {
  const events: string[] = [],
    ids: string[] = [];
  let snapshots = 0,
    connected = false;
  const value = await runPlanOfficeViewerRepair({
    current: () => {},
    grant: async (enabled) => {
      events.push('grant:' + enabled);
    },
    draft: async () => {
      events.push('draft');
    },
    snapshot: async () => ++snapshots,
    observe: async () => readyToRepair,
    detach: async () => {
      events.push('detach');
    },
    command: async (cmd, expected, id) => {
      ids.push(id);
      events.push(cmd + ':' + expected);
      if (cmd === 'reconnect-viewer') connected = true;
      return receipt(cmd, expected, id, connected);
    },
    verify: (a, b, state) => {
      events.push('verify:' + state);
      expect(b).toBe(Number(a) + 1);
    },
    record: (name) => {
      events.push(name.endsWith('-completed') ? 'completed' : 'intent');
    },
  });
  expect(events).toEqual([
    'grant:true',
    'draft',
    'intent',
    'detach',
    'viewer-status:allowed',
    'reconnect-viewer:allowed',
    'viewer-status:allowed',
    'verify:replaced',
    'grant:false',
    'viewer-status:denied',
    'verify:same',
    'completed',
  ]);
  expect(new Set(ids).size).toBe(4);
  expect(ids).not.toContain(value.id);
  expect(value.beforeReconnect).toEqual(readyToRepair);
  expect(value.automatic).toBeNull();
});
const inProgress = { ...readyToRepair, state: 'connecting', reason: 'in-progress' };
const waiting = { ...readyToRepair, reason: 'readiness-unconfirmed', attempts: 1, retryAfterMs: 75 };
it.each([readyToRepair, { ...inProgress, attempts: 1 }])(
  'never crosses from watcher backoff to a lower attempt count (%j)',
  async (regressed) => {
    const stages: string[] = [];
    const observe = vi.fn().mockResolvedValueOnce(regressed).mockResolvedValue(restored);
    const command = vi.fn(async (cmd, expected, id) => ({
      ...receipt(cmd, expected, id, false),
      reconnect: { state: 'blocked' as const, reason: waiting.reason, attempts: 2, retryAfterMs: 1 },
    }));
    await expect(runPlanOfficeViewerRepair({
      entered: stage => stages.push(stage),
      current: () => {},
      grant: async () => {},
      draft: async () => {},
      snapshot: async () => ({}),
      observe,
      detach: async () => {},
      command, verify: () => {},
      record: () => {},
    })).rejects.toThrow('went backwards');
    expect(stages.at(-1)).toBe('team-viewer-status-regressed');
    expect(observe).toHaveBeenCalledOnce();
    expect(command).toHaveBeenCalledExactlyOnceWith('viewer-status', 'allowed', expect.any(String));
  }
);
it.each(['readiness-unconfirmed', 'native-health-unavailable', 'lifecycle-in-progress'] as const)(
  'observes the watcher through %s without issuing a second repair',
  async (reason) => {
    const stages: string[] = [];
    const observe = vi.fn()
      .mockResolvedValueOnce({ ...waiting, reason })
      .mockResolvedValueOnce({ ...inProgress, attempts: 2 })
      .mockResolvedValue(restored);
    const command = vi.fn(async (cmd, expected, id) => receipt(cmd, expected, id, true));
    command.mockImplementationOnce(async (cmd, expected, id) => ({
      ...receipt(cmd, expected, id, false),
      reconnect: { state: 'connecting', reason: 'in-progress', attempts: 1, retryAfterMs: 0 },
    }));
    const verify = vi.fn();
    let snapshot = 0;
    const result = await runPlanOfficeViewerRepair({
      entered: stage => stages.push(stage),
      current: () => {},
      grant: async () => {},
      draft: async () => {},
      snapshot: async () => ++snapshot,
      observe,
      detach: async () => {},
      command, verify,
      record: () => {},
    });
    expect(stages).toContain('team-viewer-watcher-' + reason);
    expect(observe).toHaveBeenCalledTimes(3);
    expect(result.beforeReconnect).toEqual(restored);
    expect(verify.mock.calls).toEqual([[1, 2, 'replaced'], [2, 3, 'same'], [3, 4, 'same']]);
    expect(command.mock.calls.map(([name, expected]) => [name, expected])).toEqual([
      ['viewer-status', 'allowed'], ['reconnect-viewer', 'already-connected'],
      ['viewer-status', 'allowed'], ['viewer-status', 'denied'],
    ]);
  }
);
it.each([
  ['connected', { ...restored, observation: 'viewer-subject-changed' }],
  ['connected', { ...restored, observation: undefined }],
  ['connected', { ...restored, retryAfterMs: 1 }],
  ['connected', { ...restored, reason: 'stale-binding' }],
  ['connected', readyToRepair],
  ['connecting', { ...inProgress, observation: 'viewer-subject-changed' }],
  ['connecting', { ...inProgress, observation: undefined }],
  ['connecting', { ...inProgress, observation: 'pane-observation-unconfirmed' }],
  ['connected', waiting],
  ['connecting', { ...waiting, attempts: 0 }],
  ['connecting', { ...waiting, reason: 'binding-or-authority-changed' }],
  ['connecting', { ...waiting, reason: 'viewer-subject-changed' }],
  ['connecting', { ...waiting, reason: 'viewer-endpoint-custody-unavailable' }],
  ['connecting', { ...waiting, reason: 'untrusted-status' }],
  ['connecting', { ...waiting, state: 'connected' }],
] as const)(
  'stops at contradictory evidence after %s even if a later read would appear healthy (%j)',
  async (state, observation) => {
    const observe = vi.fn().mockResolvedValueOnce(observation).mockResolvedValue(restored);
    const command = vi.fn(async (cmd, expected, id) => {
      const value = receipt(cmd, expected, id, true);
      const reason = state === 'connecting' ? 'in-progress' : 'connected';
      return { ...value, reconnect: { ...value.reconnect!, state, reason } };
    });
    await expect(runPlanOfficeViewerRepair({
      current: () => {},
      grant: async () => {},
      draft: async () => {},
      snapshot: async () => ({}),
      observe,
      detach: async () => {},
      command,
      verify: () => {},
      record: () => {},
    })).rejects.toThrow();
    expect(observe).toHaveBeenCalledOnce();
    expect(command).toHaveBeenCalledExactlyOnceWith('viewer-status', 'allowed', expect.any(String));
  }
);
it.each([
  ['connecting', 'in-progress', 'team-viewer-already-connecting'],
  ['connected', 'connected', 'team-viewer-already-connected'],
  ['blocked', 'native-health-unavailable', 'team-viewer-await-health'],
  ['blocked', 'pane-observation-unconfirmed', 'team-viewer-observation-unconfirmed'],
] as const)('never races an unqualified initial viewer status %s/%s with another repair', async (state, reason, stage) => {
  const stages: string[] = [];
  const command = vi.fn(async (cmd, expected, id) => {
    const value = receipt(cmd, expected, id, false);
    return { ...value, reconnect: { state, reason, attempts: 0, retryAfterMs: 0 } };
  });
  const detach = vi.fn(async () => {});
  const record = vi.fn();
  await expect(runPlanOfficeViewerRepair({
    entered: (stage) => stages.push(stage),
    current: () => {},
    grant: async () => {},
    draft: async () => {},
    snapshot: async () => ({}),
    observe: async () => { throw Error('No independent proof'); },
    detach,
    command,
    verify: () => {},
    record,
  })).rejects.toThrow();
  expect(stages.at(-1)).toBe(stage);
  expect(detach).toHaveBeenCalledOnce();
  expect(command).toHaveBeenCalledExactlyOnceWith('viewer-status', 'allowed', expect.any(String));
  expect(record).toHaveBeenCalledOnce();
});
it.each(['detach', 'repair', 'verify', 'revoke-verification'] as const)(
  'unknown %s never relaunches or claims completion',
  async (fault) => {
    const events: string[] = [];
    let connected = false,
      verifies = 0;
    const command = vi.fn(async (cmd, expected, id) => {
      if (fault === 'repair' && cmd === 'reconnect-viewer') throw Error('unknown repair');
      if (cmd === 'reconnect-viewer') connected = true;
      return receipt(cmd, expected, id, connected);
    });
    await expect(
      runPlanOfficeViewerRepair({
        current: () => {},
        grant: async () => {},
        draft: async () => {},
        snapshot: async () => ({}),
        observe: async () => readyToRepair,
        detach: async () => {
          events.push('detach');
          if (fault === 'detach') throw Error('unknown detach');
        },
        command,
        verify: () => {
          if (++verifies === (fault === 'verify' ? 1 : fault === 'revoke-verification' ? 2 : -1))
            throw Error('unknown proof');
        },
        record: (name) => {
          if (name.endsWith('-completed')) events.push('completed');
        },
      })
    ).rejects.toThrow('unknown');
    expect(events).not.toContain('completed');
    expect(events.filter((event) => event === 'detach')).toHaveLength(1);
    expect(command.mock.calls.filter((call) => call[0] === 'reconnect-viewer').length).toBeLessThanOrEqual(1);
  }
);
