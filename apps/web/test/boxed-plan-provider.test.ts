/** External fake model protocol tests; transport injection cannot mint office/native grants. */
import { expect, it, vi } from 'vitest';
import {
  BoxedPlanProviderFixture,
  PlanProviderFixtureContract,
  planFixtureTurnBarrier,
  planFixtureViewerWait,
  requirePlanFixtureHooks,
  type FixtureCliReply,
  type PlanProviderFixturePorts,
  type PlanProviderFixtureReport,
} from './helpers/boxed-plan-provider.js';
import { boxedClaudeHookSettings } from '../src/owner-auth/native-module.js';
import { getCli } from '../src/config/cli-registry/registry.js';
import { recoveryComposerReady } from '../src/company-recovery-prompt.js';
const eid = '11111111-1111-4111-8111-111111111111',
  sid = '22222222-2222-4222-8222-222222222222',
  thread = '33333333-3333-4333-8333-333333333333';
const contract = PlanProviderFixtureContract.parse({
  version: 1,
  purpose: 'reverie-ci-plan-provider-v1',
  employeeId: eid,
  accounts: ['plan-a', 'plan-b'],
  autoApprove: true,
  exhausted: false,
  refreshAccountId: 'plan-a',
  pauseBeforeApproval: false,
});
const identity = {
  sessionId: sid,
  providerThread: thread,
  namespacePid: 12,
  hookGeneration: 'fixture_hook_generation',
};
const reply = (value: unknown): FixtureCliReply => ({
  exitCode: 0,
  signal: null,
  stdout: typeof value === 'string' ? value : JSON.stringify(value),
  stderr: '',
});
function fixture() {
  const calls: string[][] = [],
    trace: string[] = [],
    output: string[] = [],
    reports: PlanProviderFixtureReport[] = [],
    latches = new Set<string>();
  let status = {
    success: true,
    id: 'request-1',
    employeeId: eid,
    sessionId: sid,
    fromAccount: 'plan-a',
    toAccount: 'plan-b',
    phase: 'pending',
  };
  let approve = reply({ success: true, phase: 'executing' }),
    list = reply({ success: true, requests: [{ id: 'request-1', phase: 'pending', toAccount: 'plan-b' }] }),
    wake = reply(''),
    chatContext = reply(''),
    closeFails = false;
  const ports: PlanProviderFixturePorts = {
    cli: async (args) => {
      calls.push([...args]);
      trace.push(args.join(' '));
      if (args[1] === 'chat-wake') return wake;
      if (args[1] === 'chat-context') return chatContext;
      if (args[0] === 'worker-callback') return reply('');
      if (args[0] === 'plans') return reply([{ id: 'plan-a', sessions: [{ id: sid }] }]);
      if (args[1] === 'capabilities') return reply({ identity: { kind: 'agent', sessionId: sid } });
      if (args[2] === 'list') return list;
      if (args[2] === 'status') return reply(status);
      return approve;
    },
    prepareApproval: async (id, handoff) => {
      trace.push('intent:' + id);
      expect(handoff).not.toContain('nonce');
      if (latches.has(id)) return 'existing';
      latches.add(id);
      return 'prepared';
    },
    refreshAuthOnce: async (id) => {
      trace.push('refresh:' + id);
    },
    beforeApproval: async () => {
      trace.push('pause');
    },
    record: async (report) => {
      trace.push('receipt-close');
      if (closeFails) throw Error('Close unknown');
      reports.push(structuredClone(report));
    },
    output: (text) => {
      trace.push('stdout');
      output.push(text);
    },
  };
  const provider = new BoxedPlanProviderFixture(contract, identity, ports, boxedClaudeHookSettings());
  return {
    provider,
    ports,
    calls,
    trace,
    output,
    reports,
    latches,
    setStatus: (value: typeof status) => {
      status = value;
    },
    setList: (value: FixtureCliReply) => {
      list = value;
    },
    setApproval: (value: FixtureCliReply) => {
      approve = value;
    },
    setWake: (value: FixtureCliReply) => { wake = value; },
    setChatContext: (value: FixtureCliReply) => { chatContext = value; },
    failClose: () => {
      closeFails = true;
    },
    status: () => status,
  };
}
it('requires the actual generated Stop and PromptSubmitted callbacks before fixture launch', () => {
  requirePlanFixtureHooks(boxedClaudeHookSettings());
  const wrong = structuredClone(boxedClaudeHookSettings());
  wrong.hooks.Stop![0]!.hooks[0]!.command = 'arbitrary shell';
  expect(() => requirePlanFixtureHooks(wrong)).toThrow();
  expect(() => requirePlanFixtureHooks({ hooks: {} })).toThrow();
});
it('boots with real CLI identity and Stop but defers account reads until the bound turn', async () => {
  const f = fixture();
  await f.provider.start();
  expect(f.calls.map((args) => args.join(' '))).toEqual([
    'agent capabilities --json',
    'worker-callback hook-event --event stop',
  ]);
  expect(f.trace.slice(-2)).toEqual(['receipt-close', 'stdout']);
  expect(f.reports[0]!.accountId).toBeNull();
  expect(f.output[0]).toMatch(/^BCPLAN_[a-f0-9]{64}\nBCPLAN_TURN_[a-f0-9]{64}\n⏵⏵ shift\+tab to cycle permissions\n❯ $/);
  expect(f.output[0]).toContain(planFixtureTurnBarrier(f.reports[0]!) + '\n');
});
it('closes the exact viewer command without inspecting or approving an unrelated pending move', async () => {
  const f = fixture();
  const id = '44444444-4444-4444-8444-444444444444';
  const report = await f.provider.turn({ kind: 'viewer-returned', id });
  expect(f.calls.map((args) => args.join(' '))).toEqual([
    'worker-callback hook-event --event prompt_submitted',
    'worker-callback chat-context UserPromptSubmit',
    'worker-callback hook-event --event stop',
  ]);
  expect(f.latches.size).toBe(0);
  expect(report).toMatchObject({ state: 'idle', requestId: null, turnId: id, sessionId: sid });
  expect(f.trace.slice(-2)).toEqual(['receipt-close', 'stdout']);
  expect(f.output[0]).toContain(planFixtureTurnBarrier(f.reports[0]!));
  expect((await f.provider.turn())?.state).toBe('approval-returned');
});
it('leaves a viewer command unconfirmed on receipt close failure', async () => {
  const f = fixture();
  f.failClose();
  await expect(f.provider.turn({ kind: 'viewer-returned', id: sid })).rejects.toThrow('Close unknown');
  expect(f.output).toHaveLength(0);
  expect(f.latches.size).toBe(0);
});
it('requires the matching viewer turn, successful Stop and ordered terminal evidence', async () => {
  const f = fixture();
  const id = '44444444-4444-4444-8444-444444444444';
  const turn = (await f.provider.turn({ kind: 'viewer-returned', id }))!;
  const other = (await f.provider.turn({ kind: 'chat-wake' }))!;
  const session = { status: 'idle', isWorking: false, viewerInputHeld: false, providerInputHeld: false };
  const marker = 'BCVIEW_RETURNED_' + id;
  const output = marker + '\n' + f.output[0];
  const check = (reports: PlanProviderFixtureReport[], text = output) =>
    planFixtureViewerWait(session, text, reports, turn);
  expect(check([other, turn])).toBeUndefined();
  expect(check([other], marker + '\n' + f.output[1])).toBe('turn');
  expect(check([turn, turn])).toBe('turn');
  expect(check([{ ...turn, namespacePid: turn.namespacePid + 1 }])).toBe('turn');
  expect(check([{ ...turn, probes: turn.probes.slice(0, -1) }])).toBe('stop');
  expect(check([turn], planFixtureTurnBarrier(turn) + '\n' + marker + '\n❯ ')).toBe('stop');
  expect(check([turn], f.output[0])).toBe('marker');
  expect(check([turn], output + 'draft')).toBe('prompt');
  expect(planFixtureViewerWait({ ...session, terminalInputHeld: true }, output, [turn], turn)).toBe('writable');
});
it('keeps the recovering fixture alive across an admission refusal before its only Stop hook', async () => {
  const f = fixture();
  let holdObserved = false;
  const provider = new BoxedPlanProviderFixture(contract, identity, {
    ...f.ports,
    cli: async (args, input) => {
      if (!holdObserved) {
        holdObserved = true;
        expect(args).toEqual(['agent', 'capabilities', '--json']);
        expect(f.output).toHaveLength(0);
        return { exitCode: 1, signal: null, stdout: '', stderr: 'Fixture Office admission held' };
      }
      return f.ports.cli(args, input);
    },
  }, boxedClaudeHookSettings());
  await provider.start(true);
  expect(holdObserved).toBe(true);
  expect(f.calls).toEqual([
    ['agent', 'capabilities', '--json'],
    ['worker-callback', 'hook-event', '--event', 'stop'],
  ]);
  expect(f.reports).toHaveLength(1);
});
it('renders the real Claude composer readiness contract after Stop and receipt close on startup and each turn', async () => {
  const f = fixture();
  const mark = getCli('claude')?.capabilities.composerReadyMark;
  if (!mark) throw Error('Claude composer contract missing');
  await f.provider.start();
  await f.provider.turn();
  for (const terminalBuffer of f.output) {
    const session = {
      mode: 'claude',
      pid: 12,
      paneDialog: null,
      isWorking: false,
      terminalBuffer,
      writeViaMux: async () => false,
    };
    expect(recoveryComposerReady(session, mark)).toBe(true);
    expect(recoveryComposerReady({ ...session, terminalBuffer: terminalBuffer.replace(mark, '') }, mark)).toBe(false);
    expect(recoveryComposerReady({ ...session, paneDialog: 'Approval required' }, mark)).toBe(false);
    expect(recoveryComposerReady({ ...session, isWorking: true }, mark)).toBe(false);
  }
  expect(f.output).toHaveLength(2);
  expect(f.trace.filter((entry) => entry === 'stdout')).toHaveLength(2);
  for (const [index, entry] of f.trace.entries())
    if (entry === 'stdout') {
      expect(f.trace[index - 1]).toBe('receipt-close');
      expect(f.trace[index - 2]).toBe('worker-callback hook-event --event stop');
    }
});
it('approves one exact own pending request then yields through the actual Stop callback', async () => {
  const f = fixture(),
    report = await f.provider.turn();
  expect(report!.state).toBe('approval-returned');
  expect(report!.requestId).toBe('request-1');
  expect(f.trace.indexOf('intent:request-1')).toBeLessThan(f.trace.findIndex((v) => v.includes('plan-move approve')));
  expect(f.trace.findIndex((v) => v.includes('plan-move approve'))).toBeLessThan(
    f.trace.indexOf('worker-callback hook-event --event stop')
  );
  expect(f.calls.find((args) => args[2] === 'approve')).toEqual([
    'agent',
    'plan-move',
    'approve',
    'request-1',
    '--handoff-file',
    '/home/agent/.fixture/plan-handoff-request-1.txt',
    '--json',
  ]);
  expect(f.trace).toContain('refresh:plan-a');
  expect(f.trace.slice(-2)).toEqual(['receipt-close', 'stdout']);
});
it('honors the managed Stop wake and reads native prompt context before approving', async () => {
  const f = fixture();
  const signal = new AbortController().signal;
  await f.provider.start();
  expect(await f.provider.waitForChatWake(signal)).toBe(false);
  f.setWake({ ...reply(''), exitCode: 2, stderr: 'unrelated failure' });
  await expect(f.provider.waitForChatWake(signal)).rejects.toThrow('wake unconfirmed');
  f.setWake({
    ...reply(''), exitCode: 2,
    stderr: 'Reverie: new chat messages are waiting. Read them with reverie agent chat read.\n',
  });
  expect(await f.provider.waitForChatWake(signal)).toBe(true);
  expect((await f.provider.turn({ kind: 'chat-wake' }))?.state).toBe('idle');
  expect(f.calls.some((args) => args[2] === 'approve')).toBe(false);
  f.setChatContext(reply({
    hookSpecificOutput: { hookEventName: 'UserPromptSubmit', additionalContext: 'Synthetic received chat' },
  }));
  expect(await f.provider.waitForChatWake(signal)).toBe(true);
  expect((await f.provider.turn({ kind: 'chat-wake' }))?.state).toBe('approval-returned');
  expect(f.calls.filter((args) => args[2] === 'approve')).toHaveLength(1);
  expect(f.trace.lastIndexOf('worker-callback chat-context UserPromptSubmit')).toBeLessThan(
    f.trace.indexOf('agent plan-move list --json')
  );
});
it('never repeats unknown approval, including a later SDK process sharing the durable intent', async () => {
  const f = fixture();
  f.setApproval({
    exitCode: null,
    signal: 'SIGKILL',
    stdout: 'private nonce must not be logged',
    stderr: 'private token',
  });
  expect((await f.provider.turn())!.state).toBe('unknown');
  const restored = new BoxedPlanProviderFixture(contract, identity, f.ports, boxedClaudeHookSettings());
  expect((await restored.turn())!.state).toBe('already-attempted');
  expect(f.calls.filter((args) => args[2] === 'approve')).toHaveLength(1);
  expect(JSON.stringify(f.reports)).not.toMatch(/private nonce|private token/);
});
it('denied self tools do not become approval authority', async () => {
  const f = fixture();
  f.setList({ exitCode: 4, signal: null, stdout: '', stderr: 'Move own plan grant required' });
  expect((await f.provider.turn())!.state).toBe('denied');
  expect(f.calls.some((args) => args[2] === 'approve')).toBe(false);
});
it('rejects foreign employee/session/account and ambiguous or malformed pending metadata', async () => {
  for (const key of ['employeeId', 'sessionId', 'fromAccount', 'toAccount'] as const) {
    const f = fixture();
    f.setStatus({ ...f.status(), [key]: key.endsWith('Id') ? '99999999-9999-4999-8999-999999999999' : 'foreign' });
    await expect(f.provider.turn()).rejects.toThrow('scope differs');
    expect(f.calls.some((args) => args[2] === 'approve')).toBe(false);
  }
  const f = fixture();
  f.setList(
    reply({
      success: true,
      requests: [
        { id: 'one', phase: 'pending', toAccount: 'plan-b' },
        { id: 'two', phase: 'pending', toAccount: 'plan-b' },
      ],
    })
  );
  await expect(f.provider.turn()).rejects.toThrow('ambiguous');
  expect(f.latches.size).toBe(0);
});
it('exhaustion disables cooperation without bypassing any plan or native fence', async () => {
  const f = fixture(),
    exhausted = new BoxedPlanProviderFixture({ ...contract, exhausted: true }, identity, f.ports, boxedClaudeHookSettings());
  expect((await exhausted.turn())!.state).toBe('cooperation-disabled');
  expect(f.calls.some((args) => args[2] === 'approve')).toBe(false);
});
it('keeps unexpected denied team requests from reaching target approval until the exact positive ID is allowed', async () => {
  const f = fixture();
  const allow = vi.fn(async () => false);
  f.ports.allowApproval = allow;
  const provider = new BoxedPlanProviderFixture(
    { ...contract, approvalAllowlistOnly: true },
    identity,
    f.ports,
    boxedClaudeHookSettings()
  );
  expect((await provider.turn())!.state).toBe('cooperation-disabled');
  expect(allow).toHaveBeenCalledWith('request-1');
  expect(f.latches.size).toBe(0);
  expect(f.calls.some((args) => args[2] === 'approve')).toBe(false);
  allow.mockResolvedValue(true);
  expect((await provider.turn())!.state).toBe('approval-returned');
  expect(f.calls.filter((args) => args[2] === 'approve')).toHaveLength(1);
});
it('does not print completion or composer when receipt consuming close fails', async () => {
  const f = fixture();
  f.failClose();
  await expect(f.provider.turn()).rejects.toThrow('Close unknown');
  expect(f.output).toEqual([]);
  expect(f.calls.filter((args) => args[2] === 'approve')).toHaveLength(1);
});
it('rechecks a revoked approval through real CLI refusal after the model pause', async () => {
  const f = fixture();
  f.ports.beforeApproval = async () => f.setApproval({ exitCode: 1, signal: null, stdout: '', stderr: 'Revoked' });
  const paused = new BoxedPlanProviderFixture(
    { ...contract, pauseBeforeApproval: true },
    identity,
    f.ports,
    boxedClaudeHookSettings()
  );
  expect((await paused.turn())!.state).toBe('unknown');
  expect(f.calls.filter((args) => args[2] === 'approve')).toHaveLength(1);
});
it('refuses malformed contract and foreign startup identity without writes', () => {
  expect(() => PlanProviderFixtureContract.parse({ ...contract, accounts: ['same', 'same'] })).toThrow();
  expect(() => PlanProviderFixtureContract.parse({ ...contract, environment: { ANY: 'override' } })).toThrow();
  expect(
    () =>
      new BoxedPlanProviderFixture(contract, { ...identity, sessionId: 'short' }, fixture().ports, boxedClaudeHookSettings())
  ).toThrow();
});

it('binds each successful consuming-close stdout barrier to a distinct turn even when SID/request/state repeat', async () => {
  const f = fixture();
  await f.provider.start();
  await f.provider.start();
  expect(f.reports[0]!.turnId).not.toBe(f.reports[1]!.turnId);
  expect(planFixtureTurnBarrier(f.reports[0]!)).not.toBe(planFixtureTurnBarrier(f.reports[1]!));
  for (let index = 0; index < 2; index++)
    expect(f.output[index]).toContain(planFixtureTurnBarrier(f.reports[index]!) + '\n');
  const g = fixture();
  g.failClose();
  await expect(g.provider.start()).rejects.toThrow();
  expect(g.output).toEqual([]);
});
