import {afterEach, beforeEach, expect, it, vi} from 'vitest';
import {mkdtemp, mkdir, readFile, rm, writeFile} from 'node:fs/promises';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import Fastify from 'fastify';
import cookie from '@fastify/cookie';
import {Session, ProviderDispatchUnconfirmedError, NativeProviderRetirementRequiredError} from '../src/session.js';
import {StateStore} from '../src/state-store.js';
import {spawn as spawnPty} from 'node-pty';
import {sessionProviderLeaseCurrent} from '../src/session-provider-lease.js';
import {prepareWorkspaceHooks, consumeWorkspaceHookPreparation, type WorkspaceHookPreparation} from '../src/workspace-hook-policy.js';
import {resolveWaitSignals, sessionHookOptions, sessionWaits} from '../src/web/session-wait-registry.js';
import {registerHookEventRoutes} from '../src/web/routes/hook-event-routes.js';
import {registerApprovalRoutes} from '../src/web/routes/approval-routes.js';
import {approvalInbox} from '../src/web/approval-inbox.js';
import {registerSessionRoutes} from '../src/web/routes/session-routes.js';
import {installResponseEnvelope} from '../src/web/response-envelope.js';
import {installRouteErrorHandler} from '../src/web/route-error-handler.js';
import {createMockRouteContext} from './mocks/index.js';
import {trustedFixtureOwner} from './helpers/trusted-owner-fixture.js';
import {WebServer} from '../src/web/server.js';
import {CASES_DIR} from '../src/web/route-helpers.js';
import {CompanyStore} from '../src/company-store.js';
import {CompanyService} from '../src/company-service.js';
import {TmuxManager} from '../src/tmux-manager.js';
import { ProviderLaunchPublication } from '../src/provider-launch-publication.js';
import {ChatroomStore} from '../src/chatroom-store.js';
import type {AuthUser} from '../src/types.js';
import type {SseStreamManager} from '../src/web/sse-stream-manager.js';
import type {CleanupManager} from '../src/utils/index.js';
import type {MuxSession, CreateSessionOptions, RespawnPaneOptions} from '../src/mux-interface.js';
import {acknowledgeMuxFixture, prepareMuxFixture} from './helpers/acknowledged-mux-fixture.js';
import {TerminalLaneFault} from '../src/rust-front/terminal-lane-fault.js';
import {generateHooksConfig} from '../src/hooks-config.js';
import {nativeOffice} from '../src/owner-auth/native-module.js';

// Only process transport is fake: actual start owner, filesystem executor,
// single-use receipt, HTTP routes and wait registry remain real.
const transport = vi.hoisted(() => ({envs: [] as Array<Record<string, string | undefined>>, writes: [] as string[]}));
vi.mock('../src/rust-front/direct-pty.js', async (importOriginal) => {
  const native = await importOriginal<typeof import('../src/rust-front/direct-pty.js')>();
  const { spawn } = await import('node-pty');
  const { directPtySpawnFixture } = await import('./helpers/direct-pty-fixture.js');
  return { ...native, spawnDirectPty: directPtySpawnFixture(spawn) };
});
vi.mock('node-pty', () => ({spawn: vi.fn((_file, _args, options) => {
  transport.envs.push(options.env);
  return {pid: 999_999_997, onData: vi.fn(), onExit: vi.fn(), kill: vi.fn(), write: vi.fn((data: string) => transport.writes.push(data)), resize: vi.fn()};
})}));
vi.mock('../src/utils/claude-cli-resolver.js', async original => ({
  ...await original<typeof import('../src/utils/claude-cli-resolver.js')>(),
  getClaudeBinaryPath: () => process.execPath,
  getClaudeCliVersion: () => 'synthetic',
}));
let workspace: string;
const sessions: Session[] = [];
beforeEach(async () => {
  workspace = await mkdtemp(join(tmpdir(), 'hook-preparation-'));
  vi.mocked(spawnPty).mockReset();
  transport.envs.length = 0;
  transport.writes.length = 0;
});
afterEach(async () => {
  for (const session of sessions.splice(0)) {sessionWaits.cancelAll(session.id); approvalInbox.resolveForSession(session.id, 'session_ended'); await session.stop(false);}
  await rm(workspace, {recursive: true, force: true}); vi.restoreAllMocks(); vi.unstubAllEnvs();
});

it.each([0, 1])('settles a prompt when the recording closes before PTY exit %s', async exitCode => {
  const session = new Session({workingDir: workspace, mode: 'claude'});
  sessions.push(session);
  const recording = (session as unknown as {_textOutput: {readonly value: string}})._textOutput;
  const closed = new TerminalLaneFault(503, 'Terminal recording is unavailable');
  vi.spyOn(recording, 'value', 'get').mockImplementation(() => { throw closed; });
  const exited = vi.fn();
  session.on('exit', exited);
  vi.mocked(spawnPty).mockClear();
  const pending = session.runPrompt('read the terminal result');
  const rejected = expect(pending).rejects.toBe(closed);
  await vi.waitFor(() => expect(spawnPty).toHaveBeenCalledOnce());
  const client = vi.mocked(spawnPty).mock.results[0]!.value;
  const onExit = vi.mocked(client.onExit).mock.calls[0]![0];
  expect(() => onExit({exitCode})).not.toThrow();
  await rejected;
  expect(exited).toHaveBeenCalledExactlyOnceWith(exitCode);
  expect(session.pid).toBeNull();
});

it('publishes prompt observations and completes from the first structured result', async () => {
  const session = new Session({ workingDir: workspace, mode: 'claude' });
  sessions.push(session);
  const message = vi.fn(), completion = vi.fn();
  session.on('message', message);
  session.on('completion', completion);
  const pending = session.runPrompt('read text and usage');
  await vi.waitFor(() => expect(spawnPty).toHaveBeenCalledOnce());
  const client = vi.mocked(spawnPty).mock.results[0]!.value;
  const data = vi.mocked(client.onData).mock.calls[0]![0];
  const exit = vi.mocked(client.onExit).mock.calls[0]![0];
  const assistant = {
    type: 'assistant', session_id: 'observed-thread',
    message: { content: [{ type: 'text', text: 'text \uD800' }], usage: { input_tokens: 6, output_tokens: 4 } },
  };
  const first = { type: 'result', result: 'first \uD800', total_cost_usd: 0.25 };
  const later = { type: 'result', result: 'later', is_error: true };
  data([assistant, first, later].map(value => JSON.stringify(value) + '\n').join(''));
  exit({ exitCode: 1 });
  const result = { result: first.result, cost: 0.25 };
  await expect(pending).resolves.toEqual(result);
  expect(session.messages).toEqual([assistant, first, later]);
  expect(message.mock.calls).toEqual([[assistant], [first], [later]]);
  expect(completion).toHaveBeenCalledExactlyOnceWith(result.result, result.cost);
  expect(session.claudeSessionId).toBe('observed-thread');
  expect(session.getOutput()).toContain(assistant.message.content[0]!.text);
  expect([session.inputTokens, session.outputTokens]).toEqual([6, 4]);
});

it('publishes native background tasks from the active direct prompt and clears them with the session buffers', async () => {
  const session = new Session({ workingDir: workspace, mode: 'claude' });
  sessions.push(session);
  const events: string[] = [];
  const failed = vi.fn();
  session.on('message', () => events.push('message'));
  session.on('taskCreated', () => events.push('taskCreated'));
  session.on('taskFailed', (task, error) => { events.push('taskFailed'); failed(task, error); });
  const pending = session.runPrompt('read task status');
  await vi.waitFor(() => expect(spawnPty).toHaveBeenCalledOnce());
  const client = vi.mocked(spawnPty).mock.results[0]!.value;
  const data = vi.mocked(client.onData).mock.calls[0]![0];
  const exit = vi.mocked(client.onExit).mock.calls[0]![0];
  const start = { type: 'assistant', message: { content: [{ type: 'tool_use', name: 'Task', id: 'read' }] } };
  const done = {
    type: 'user',
    message: { content: [{ type: 'tool_result', tool_use_id: 'read', content: { cause: 'fixture' }, is_error: true }] },
  };
  data(JSON.stringify(start) + '\n');
  expect(session.runningTaskCount).toBe(1);
  data(JSON.stringify(done) + '\n');
  expect(events).toEqual(['message', 'taskCreated', 'message', 'taskFailed']);
  expect(failed).toHaveBeenCalledExactlyOnceWith(
    expect.objectContaining({ id: 'read', output: '{"cause":"fixture"}' }), '{"cause":"fixture"}',
  );
  expect(session.runningTaskCount).toBe(0);
  expect(session.lightReadSnapshot().observation.taskTree[0]).not.toHaveProperty('output');

  exit({ exitCode: 0 });
  await pending;
  session.clearBuffers();
  expect(session.taskTree).toEqual([]);
  data(JSON.stringify(start) + '\n');
  expect(session.taskTree).toEqual([]);
});

async function start(extra: Partial<ConstructorParameters<typeof Session>[0]> = {}) {
  const proof = await prepareWorkspaceHooks(workspace, 'install', {scaffold: false, enabled: async () => true});
  const session = new Session({workingDir: workspace, workspaceHookPreparation: proof,
    envOverrides: {REVERIE_HOOK_GENERATION: 'caller-forged'}, ...extra});
  sessions.push(session); await session.startInteractive(); return session;
}

/** Only the physical create and raw tmux I/O are synthetic. The actual manager
 * registry, readPaneLiveness decoder and Session settlement owner remain real. */
function workerLaunchTransport() {
  const mux = new TmuxManager();
  vi.spyOn(mux,'isAvailable').mockReturnValue(true);
  vi.spyOn(mux,'muxSessionExists').mockImplementation(name => name === 'reverie-abcdef');
  const reader = vi.spyOn(mux as unknown as {listPanesAsync(): Promise<string | null>}, 'listPanesAsync');
  let record: MuxSession;
  const create = vi.spyOn(mux,'createSession').mockImplementation(async options => {
    await acknowledgeMuxFixture(options);
    record = {sessionId:options.sessionId,muxName:'reverie-abcdef',pid:999_999_991,
      owner:options.owner,mode:options.mode ?? 'claude',createdAt:0,workingDir:workspace,attached:false};
    mux.registerSession(record);
    return record;
  });
  reader.mockResolvedValue('0 999999991 reverie-abcdef\n');
  return {mux,reader,create,get subject() {return record!;}};
}

it.each(['dead','missing','unreadable','ambiguous','pid-changed','read-failed'] as const)(
  'ordinary worker launch retains its exact candidate when the original pane is %s at settlement', async state => {
    vi.stubEnv('REVERIE_WORKER_SOCKET','/synthetic/worker.sock');
    const transport = workerLaunchTransport(), {mux,reader,create} = transport;
    reader.mockImplementation(async () => {
      if (state === 'read-failed') throw new Error('synthetic original reader failed');
      return state === 'unreadable' ? null : state === 'missing' ? '' : state === 'dead'
        ? '1 999999991 reverie-abcdef\n' : state === 'pid-changed'
          ? '0 999999992 reverie-abcdef\n'
          : '0 999999991 reverie-abcdef\n0 999999992 reverie-abcdef\n';
    });
    const session = new Session({workingDir:workspace,mode:'claude',useMux:true,mux});sessions.push(session);
    try {
      await expect(session.startInteractive()).rejects.toBeInstanceOf(ProviderDispatchUnconfirmedError);
      expect(session.providerDispatchHeld).toBe(true);
      expect(mux.getSession(session.id)).toBe(transport.subject);
      expect((session as unknown as {_muxSession: MuxSession})._muxSession).toBe(transport.subject);
      expect(session.toState().providerDispatchHeld).toBe(true);
      await expect(session.startInteractive()).rejects.toBeInstanceOf(ProviderDispatchUnconfirmedError);
      expect(create).toHaveBeenCalledOnce();
    } finally {mux.destroy();}
  }
);

it.each(['interactive','shell'] as const)('a live original worker %s pane permits launch return without claiming provider readiness', async kind => {
  vi.stubEnv('REVERIE_WORKER_SOCKET','/synthetic/worker.sock');
  const {mux,reader} = workerLaunchTransport();
  const session = new Session({workingDir:workspace,mode:kind === 'shell'?'shell':'claude',useMux:true,mux});sessions.push(session);
  try {
    await (kind === 'shell' ? session.startShell() : session.startInteractive());
    expect(reader).toHaveBeenCalledOnce();expect(session.providerDispatchHeld).toBe(false);
    expect(session.pid).toBe(999_999_997);
  } finally {mux.destroy();}
});

it.each(['epoch','mode-aba','owner','registry','broker endpoint','initial launch policy'] as const)('worker launch cannot settle an awaited original observation after %s changes', async change => {
  vi.stubEnv('REVERIE_WORKER_SOCKET','/synthetic/worker.sock');
  const transport = workerLaunchTransport(), {mux,reader} = transport;
  const entered = deferred<void>(), release = deferred<void>();
  reader.mockImplementation(async () => {entered.resolve();await release.promise;return '0 999999991 reverie-abcdef\n';});
  const session = new Session({workingDir:workspace,useMux:true,mux});sessions.push(session);
  let initialAllowed = true;
  if (change === 'initial launch policy') session.bindInitialLaunchAdmission(() => initialAllowed);
  let successor: MuxSession | undefined;
  const pending = session.startInteractive();void pending.catch(() => {});
  try {
    await entered.promise;
    if (change === 'epoch') (session as unknown as {_invalidateWorkspaceHooks():void})._invalidateWorkspaceHooks();
    if (change === 'mode-aba') {session.setMode('shell');session.setMode('claude');}
    if (change === 'owner') transport.subject.owner = 'different-owner';
    if (change === 'registry') {successor = {...transport.subject};mux.registerSession(successor);}
    if (change === 'broker endpoint') vi.stubEnv('REVERIE_WORKER_SOCKET', '/synthetic/replacement.sock');
    if (change === 'initial launch policy') initialAllowed = false;
    release.resolve();await expect(pending).rejects.toBeInstanceOf(ProviderDispatchUnconfirmedError);
    expect(session.providerDispatchHeld).toBe(true);
    expect(session.workspaceHookConfiguration).toBe('unknown');
    expect((session as unknown as {_muxSession:MuxSession})._muxSession).toBe(transport.subject);
    if (successor) expect(mux.getSession(session.id)).toBe(successor);
  } finally {release.resolve();mux.destroy();}
});

it.each(['dead','live','different-dispatch-pid'] as const)('worker restart uses the same strict post-dispatch %s observation', async state => {
  vi.stubEnv('REVERIE_WORKER_SOCKET','/synthetic/worker.sock');
  const transport = workerLaunchTransport(), {mux,reader} = transport;
  const record: MuxSession = {sessionId:`synthetic-existing-worker-${state}`,muxName:'reverie-abcdef',pid:999_999_991,
    mode:'claude',createdAt:0,workingDir:workspace,attached:false};
  mux.registerSession(record);
  const session = new Session({id:record.sessionId,workingDir:workspace,useMux:true,mux,muxSession:record});sessions.push(session);
  try {
    vi.spyOn(mux, 'observeStartupPane').mockResolvedValue('live');
    const respawn = vi.spyOn(mux,'respawnPane').mockImplementation(async options => {
      await acknowledgeMuxFixture(options);
      record.pid = 999_999_990;
      return state === 'different-dispatch-pid' ? record.pid + 1 : record.pid;
    });
    reader.mockResolvedValue(`${state === 'dead'?'1':'0'} 999999990 reverie-abcdef\n`);
    if (state === 'live') {expect(await session.restartCli()).toBe(true);expect(session.providerDispatchHeld).toBe(false);}
    else {
      const originalError = await session.restartCli().catch((error: unknown) => error);
      expect(originalError).toBeInstanceOf(ProviderDispatchUnconfirmedError);
      await expect(session.restartCli()).rejects.toBe(originalError);
      expect(session.providerDispatchHeld).toBe(true);
    }
    expect(respawn).toHaveBeenCalledOnce();expect(record.pid).toBe(999_999_990);
    if (state === 'different-dispatch-pid') expect(reader).not.toHaveBeenCalled();
  } finally {mux.destroy();}
});

it('viewer-only attachment does not acquire a provider-launch hold from this settlement guard', async () => {
  vi.stubEnv('REVERIE_WORKER_SOCKET','/synthetic/worker.sock');
  const {mux,reader} = workerLaunchTransport();
  reader.mockResolvedValue(null);
  const session = new Session({workingDir:workspace,useMux:true,mux,workerAttachOnly:true});sessions.push(session);
  try {await session.startInteractive();expect(reader).not.toHaveBeenCalled();expect(session.providerDispatchHeld).toBe(false);}
  finally {mux.destroy();}
});

it('observes native resume targets before persistence and ignores unrelated or forking configurations', () => {
  const openCodeConfig = { continueSession: 'ses_target' };
  const codexConfig = { resumeSessionId: 'rollout' };
  const selected = (mode: 'claude' | 'opencode' | 'codex', forkSession = false) => {
    const session = new Session({ workingDir: workspace, mode, openCodeConfig: { ...openCodeConfig, forkSession }, codexConfig });
    sessions.push(session);
    return session.nativeResumeThread;
  };
  expect(selected('opencode')).toBe('ses_target');
  expect(selected('codex')).toBe('rollout');
  expect(selected('claude')).toBeUndefined();
  expect(selected('opencode', true)).toBeUndefined();
});

it('checks availability at the writer and dispatch and never during settlement', async () => {
  vi.stubEnv('REVERIE_WORKER_SOCKET', '/synthetic/worker.sock');
  const { mux, reader, create } = workerLaunchTransport();
  const session = new Session({ workingDir: workspace, useMux: true, mux });
  sessions.push(session);
  const beforeDispatch = vi.fn().mockReturnValueOnce(false)
    .mockReturnValueOnce(true).mockReturnValueOnce(true).mockReturnValue(false);
  try {
    await expect(session.startInteractive(() => true, beforeDispatch)).rejects.toThrow();
    expect(beforeDispatch).toHaveBeenCalledOnce();
    expect(reader).not.toHaveBeenCalled();
    expect(session.providerDispatchHeld).toBe(false);
    expect(spawnPty).not.toHaveBeenCalled();
    await session.startInteractive(() => true, beforeDispatch);
    expect(create).toHaveBeenCalledTimes(2);
    expect(beforeDispatch).toHaveBeenCalledTimes(3);
    expect(reader).toHaveBeenCalledOnce();
    expect(session.providerDispatchHeld).toBe(false);
  } finally {
    mux.destroy();
  }
});

it('retains the durable intent when availability changes between writing and dispatch', async () => {
  vi.stubEnv('REVERIE_WORKER_SOCKET', '/synthetic/worker.sock');
  const { mux, reader, create } = workerLaunchTransport();
  const session = new Session({ workingDir: workspace, useMux: true, mux });
  sessions.push(session);
  const beforeDispatch = vi.fn().mockReturnValueOnce(true).mockReturnValue(false);
  try {
    await expect(session.startInteractive(() => true, beforeDispatch)).rejects.toBeInstanceOf(ProviderDispatchUnconfirmedError);
    expect(beforeDispatch).toHaveBeenCalledTimes(2);
    expect(reader).not.toHaveBeenCalled();
    expect(session.providerDispatchHeld).toBe(true);
    expect(spawnPty).not.toHaveBeenCalled();
    await expect(session.startInteractive()).rejects.toThrow();
    expect(create).toHaveBeenCalledOnce();
  } finally {
    mux.destroy();
  }
});

it('releases the workspace start after a worker refusal before dispatch', async () => {
  vi.stubEnv('REVERIE_WORKER_SOCKET','/synthetic/worker.sock');
  const {mux,reader,create} = workerLaunchTransport();
  let allowed = true;
  create.mockImplementationOnce(async () => {allowed = false;throw new Error('synthetic pre-dispatch refusal');});
  const session = new Session({workingDir:workspace,useMux:true,mux});sessions.push(session);
  try {
    await expect(session.startInteractive(() => allowed)).rejects.toThrow();
    expect(reader).not.toHaveBeenCalled();
    expect(session.providerDispatchHeld).toBe(false);
    expect(spawnPty).not.toHaveBeenCalled();
    allowed = true;
    await session.startInteractive(() => allowed);
    expect(create).toHaveBeenCalledTimes(2);
    expect(reader).toHaveBeenCalledOnce();
    expect(session.providerDispatchHeld).toBe(false);
  } finally {mux.destroy();}
});

it.each(['owner','self'] as const)('HTTP quick-start keeps unapproved self requests effect-free and preserves the owner’s unconfirmed candidate (%s)', async actor => {
  vi.stubEnv('REVERIE_WORKER_SOCKET','/synthetic/worker.sock');
  const app = Fastify();await app.register(cookie);
  const ctx = createMockRouteContext({agentSkillEnabled:false});
  const store = new CompanyStore(join(workspace,'launch-settlement-company.json'));await store.init();
  const rooms = new ChatroomStore();
  const company = new CompanyService(store,{getSession:id=>ctx.sessions.get(id),chatrooms:{
    rooms:()=>rooms.list(),room:id=>rooms.get(id),addMember:(id,sid,options)=>rooms.addMember(id,sid,options).member},
    research:{start:vi.fn(),inspect:vi.fn(),stop:vi.fn()}} as never);
  const employee = await company.hire({name:'Synthetic Launch Owner',icon:'🔬',position:'Engineer',expertise:['testing'],
    sessionId:'test-session-1',researchEnabled:false} as never);
  await company.setDesiredRunning('test-session-1',true);
  const before = structuredClone(store.snapshot().employees.find(row=>row.id===employee.id));
  const source = ctx.sessions.get('test-session-1');
  const complete = vi.spyOn(company,'completeSpawn');
  const transport = workerLaunchTransport(),{mux,reader,create} = transport;
  reader.mockResolvedValue('1 999999991 reverie-abcdef\n');
  Object.assign(ctx,{mux});const created:Session[]=[];
  ctx.setupSessionListeners.mockImplementation(async value=>{const session=value as unknown as Session;created.push(session);sessions.push(session);});
  registerSessionRoutes(app,ctx as never,{company,verifiedOwner:trustedFixtureOwner});
  installResponseEnvelope(app);installRouteErrorHandler(app);await app.ready();
  const caseName='worker-launch-settlement-'+actor;
  const request=()=>app.inject({method:'POST',url:'/api/quick-start',
    ...(actor==='self'?{headers:{'x-reverie-parent-session':'test-session-1'}}:{}),
    payload:{employeeId:employee.id,caseName,mode:'claude'}});
  try {
    const originalSessions = [...ctx.sessions];
    const response=await request();
    if (actor === 'self') {
      expect(response.statusCode, response.body).toBe(403);
      expect(response.json()).toMatchObject({error: expect.any(String)});
      expect(created).toEqual([]);
      expect([...ctx.sessions]).toEqual(originalSessions);
      expect(ctx.sessions.get('test-session-1')).toBe(source);
      expect(ctx.addSession).not.toHaveBeenCalled();
      expect(ctx.setupSessionListeners).not.toHaveBeenCalled();
      expect(ctx.store.incrementSessionsCreated).not.toHaveBeenCalled();
      expect(ctx.persistSessionState).not.toHaveBeenCalled();
      expect(create).not.toHaveBeenCalled();
      expect(reader).not.toHaveBeenCalled();
      expect(complete).not.toHaveBeenCalled();
      expect(ctx.cleanupSession).not.toHaveBeenCalled();
      expect(ctx.discardPartiallyBuiltSession).not.toHaveBeenCalled();
      expect(ctx.broadcast).not.toHaveBeenCalled();
      expect(store.snapshot().employees.find(row=>row.id===employee.id)).toEqual(before);
      await expect(readFile(join(CASES_DIR,caseName))).rejects.toMatchObject({code:'ENOENT'});
      return;
    }
    expect(response.statusCode,response.body).toBe(409);
    const candidate=created[0];expect(candidate).toBeInstanceOf(Session);
    expect(response.json()).toMatchObject({recoveryRequired:true,sessionId:candidate.id,employeeId:employee.id,
      replacesSessionId:'test-session-1',replacementClaim:'held'});
    expect(candidate.providerDispatchHeld).toBe(true);expect(ctx.sessions.get(candidate.id)).toBe(candidate);
    expect(mux.getSession(candidate.id)).toBe(transport.subject);
    expect(ctx.sessions.get('test-session-1')).toBe(source);
    expect(store.snapshot().employees.find(row=>row.id===employee.id)).toEqual(before);
    expect(complete).not.toHaveBeenCalled();expect(ctx.cleanupSession).not.toHaveBeenCalled();
    expect(ctx.broadcast.mock.calls.some(([event])=>event==='session:interactive')).toBe(false);
    const repeated=await request();expect(repeated.statusCode).toBe(409);
    expect(repeated.json().error).toContain('already being replaced');expect(create).toHaveBeenCalledOnce();
    expect(store.snapshot().employees.find(row=>row.id===employee.id)).toEqual(before);
  } finally {await app.close();mux.destroy();await rm(join(CASES_DIR,caseName),{recursive:true,force:true});}
});
it.each(['interactive-mux','interactive-direct','shell-mux','shell-direct'] as const)(
  'an attach-only Session %s cannot fall through to a provider when worker configuration is absent', async kind => {
    vi.stubEnv('REVERIE_WORKER_SOCKET',''); vi.stubEnv('REVERIE_WORKER_VIEWER_SOCKET','');
    const mux = new TmuxManager();
    const create = vi.spyOn(mux,'createSession');
    const session = new Session({workingDir:workspace,mode:kind.startsWith('shell')?'shell':'claude',
      useMux:kind.endsWith('mux'),mux,workerAttachOnly:true});sessions.push(session);
    const provider = vi.spyOn(ProviderLaunchPublication.prototype, 'directPtyExecution');
    vi.mocked(spawnPty).mockClear();
    try {
      await expect(kind.startsWith('shell') ? session.startShell() : session.startInteractive()).rejects.toThrow();
      expect(spawnPty).not.toHaveBeenCalled(); expect(provider).not.toHaveBeenCalled();
      if (kind.endsWith('mux')) expect(create).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({workerAttachOnly:true}));
      else expect(create).not.toHaveBeenCalled();
      expect(session.pid).toBeNull(); expect(session.providerDispatchHeld).toBe(false);
    } finally {mux.destroy();}
  });

it.each(['interactive', 'shell', 'prompt'] as const)(
  'an intervening terminal client invalidates a prepared direct %s launch even after exit', async kind => {
    vi.stubEnv('REVERIE_WORKER_SOCKET', '');
    vi.stubEnv('REVERIE_WORKER_VIEWER_SOCKET', '');
    const session = new Session({ workingDir: workspace, mode: kind === 'shell' ? 'shell' : 'claude', useMux: false });
    sessions.push(session);
    session.on('error', vi.fn());
    const { terminalState } = session as unknown as {
      terminalState: import('../src/owner-auth/native-module.js').NativeSessionTerminal;
    };
    const prepare = ProviderLaunchPublication.prototype.prepare;
    const intervened = vi.fn();
    vi.spyOn(ProviderLaunchPublication.prototype, 'prepare').mockImplementationOnce(
      async function (this: ProviderLaunchPublication, subject, execution) {
        await prepare.call(this, subject, execution);
        terminalState.bindClient('shell');
        terminalState.clearClient();
        intervened();
      },
    );
    vi.mocked(spawnPty).mockImplementationOnce(() => { throw new Error('stale launch reached the physical PTY'); });
    const start = kind === 'prompt' ? session.runPrompt('do not launch')
      : kind === 'interactive' ? session.startInteractive() : session.startShell();
    await expect(start).rejects.toThrow();
    expect(intervened).toHaveBeenCalledOnce();
    expect(spawnPty).not.toHaveBeenCalled();
    expect(session.pid).toBeNull();
  },
);

it.each(['interactive','shell'] as const)('ordinary local %s startup still dispatches its provider without worker configuration', async kind => {
  vi.stubEnv('REVERIE_WORKER_SOCKET',''); vi.stubEnv('REVERIE_WORKER_VIEWER_SOCKET','');
  const session = new Session({workingDir:workspace,mode:kind === 'shell'?'shell':'claude',useMux:false});sessions.push(session);
  vi.mocked(spawnPty).mockClear();
  await (kind === 'shell' ? session.startShell() : session.startInteractive());
  expect(spawnPty).toHaveBeenCalledOnce(); expect(session.pid).toBe(999_999_997);
});

it.each(['interactive','shell'] as const)('a dead attach-only %s pane uses atomic viewer respawn and refuses null-result recreation', async kind => {
  vi.stubEnv('REVERIE_WORKER_SOCKET','/synthetic/worker.sock');
  const id = '33333333-3333-4333-8333-333333333333';
  const record = {sessionId:id,muxName:'reverie-33333333',pid:999_999_995,workingDir:workspace} as MuxSession;
  const mux = {isAvailable:()=>true,muxSessionExists:()=>true,isPaneDead:()=>true,getSession:()=>record,
    respawnPane:vi.fn(async()=>null),createSession:vi.fn(),clearPaneExit:vi.fn()};
  const session = new Session({id,workingDir:workspace,mode:kind === 'shell'?'shell':'claude',
    useMux:true,mux:mux as never,muxSession:record,workerAttachOnly:true});sessions.push(session);
  vi.mocked(spawnPty).mockClear();
  await expect(kind === 'shell' ? session.startShell() : session.startInteractive()).rejects.toThrow('original viewer endpoint');
  expect(mux.respawnPane).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({workerAttachOnly:true,onlyIfDead:true}));
  expect(mux.createSession).not.toHaveBeenCalled(); expect(spawnPty).not.toHaveBeenCalled();
  expect((session as unknown as {_muxSession:MuxSession})._muxSession).toBe(record);
});

it.each((['shell', 'interactive'] as const).flatMap(kind =>
  (['lost', 'replaced', 'reregistered', 'unchanged'] as const).map(change => ({ kind, change }))
))('rechecks the $kind viewer after mux attachment ($change)', async ({ kind, change }) => {
  const id = '44444444-4444-4444-8444-444444444444';
  const record = { sessionId: id, muxName: 'reverie-44444444', pid: 999_999_995, workingDir: workspace } as MuxSession;
  let registered = true;
  const mux = {
    isAvailable: () => true, backend: 'tmux', getSession: () => record,
    capturePaneRegistration: () => () => registered,
    observeStartupPane: async () => 'live', setAttached: vi.fn(), clearPaneExit: vi.fn(),
    respawnPane: vi.fn(), createSession: vi.fn(),
  };
  const session = new Session({
    id, workingDir: workspace, mode: kind === 'shell' ? 'shell' : 'claude',
    useMux: true, mux: mux as never, muxSession: record,
    publicationStore: new StateStore(join(workspace, 'state.json')),
  });
  sessions.push(session);
  const other = { pid: 999_999_991, onData: vi.fn(), onExit: vi.fn(), kill: vi.fn(), write: vi.fn(), resize: vi.fn() };
  const target = session as unknown as { ptyProcess: unknown; _refreshConfigModel(): void };
  const prepare = vi.spyOn(ProviderLaunchPublication.prototype, 'directPtyExecution');
  // The pane permit has been released. Model refresh is the last hook
  // before the workspace launch receives the completed attachment.
  const refresh = vi.spyOn(target, '_refreshConfigModel').mockImplementationOnce(() => {
    if (change === 'lost') target.ptyProcess = null;
    if (change === 'replaced') target.ptyProcess = other;
    if (change === 'reregistered') registered = false;
  });
  vi.mocked(spawnPty).mockClear();
  const start = kind === 'shell' ? session.startShell() : session.startInteractive();
  const result = await start.then(() => 'started', () => 'refused');
  expect(refresh).toHaveBeenCalledOnce();
  expect(prepare).not.toHaveBeenCalled();
  expect(spawnPty).toHaveBeenCalledOnce();
  expect(mux.createSession).not.toHaveBeenCalled();
  expect(mux.respawnPane).not.toHaveBeenCalled();
  expect(other.onData).not.toHaveBeenCalled();
  expect(other.onExit).not.toHaveBeenCalled();
  expect(other.kill).not.toHaveBeenCalled();
  expect(result).toBe(change === 'unchanged' ? 'started' : 'refused');
  if (change === 'replaced') expect(target.ptyProcess).toBe(other);
});

it('preserves the original mux record and refuses direct fallback after an unreadable startup observation', async () => {
  const id = '33333333-3333-4333-8333-333333333333';
  const record = {sessionId:id,muxName:'reverie-33333333',pid:999_999_995,workingDir:workspace} as MuxSession;
  const mux = { isAvailable: () => true, muxSessionExists: () => false, isPaneDead: () => false,
    getSession: () => record, observeStartupPane: vi.fn(async () => 'unknown'),
    respawnPane: vi.fn(), createSession: vi.fn() };
  const session = new Session({id, workingDir: workspace, mode: 'shell',
    useMux: true, mux: mux as never, muxSession: record});
  sessions.push(session);
  vi.mocked(spawnPty).mockClear();
  await expect(session.startShell()).rejects.toThrow('current terminal pane could not be confirmed');
  expect(mux.respawnPane).not.toHaveBeenCalled();
  expect(mux.createSession).not.toHaveBeenCalled();
  expect(spawnPty).not.toHaveBeenCalled();
  expect((session as unknown as {_muxSession:MuxSession})._muxSession).toBe(record);
});

it.each(['interactive', 'shell'] as const)(
  '%s startup falls back only when the attempted creation target is confirmed missing', async kind => {
    vi.stubEnv('REVERIE_WORKER_SOCKET', '');
    const id = '33333333-3333-4333-8333-333333333333';
    const createError = new Error('synthetic failure before provider dispatch');
    const observe = vi.fn<() => Promise<'missing' | 'live' | 'unknown'>>()
      .mockResolvedValueOnce('unknown').mockResolvedValueOnce('live').mockResolvedValueOnce('missing');
    const mux = {
      backend: 'tmux', isAvailable: () => true, getSession: () => undefined,
      capturePaneRegistration: vi.fn(), observeStartupPane: observe,
      muxSessionExists: vi.fn(() => false), isPaneDead: vi.fn(() => false),
      createSession: vi.fn(async () => { throw createError; }),
    };
    const session = new Session({id, workingDir: workspace, mode: kind === 'shell' ? 'shell' : 'claude',
      useMux: true, mux: mux as never, publicationStore: new StateStore(join(workspace, 'state.json'))});
    sessions.push(session);
    const start = () => kind === 'shell' ? session.startShell() : session.startInteractive();
    vi.mocked(spawnPty).mockClear();
    await expect(start()).rejects.toThrow('current terminal pane could not be confirmed');
    await expect(start()).rejects.toBe(createError);
    expect(spawnPty).not.toHaveBeenCalled();
    await start();
    expect(spawnPty).toHaveBeenCalledOnce();
    expect(mux.createSession).toHaveBeenCalledTimes(3);
    expect(observe.mock.calls).toEqual([['reverie-33333333'], ['reverie-33333333'], ['reverie-33333333']]);
    expect(mux.muxSessionExists).not.toHaveBeenCalled();
    expect(mux.isPaneDead).not.toHaveBeenCalled();
  }
);

it('preserves the saved pane when its registration changes during the fallback probe', async () => {
  const id = '33333333-3333-4333-8333-333333333333';
  const record = {sessionId:id, muxName:'reverie-aaaaaaaa', pid:999_999_995, workingDir:workspace} as MuxSession;
  let current = true;
  const observe = vi.fn(async (name: string) => {
    if (name === 'reverie-33333333') current = false;
    return 'missing' as const;
  });
  const mux = {
    backend: 'tmux', isAvailable: () => true, getSession: () => record, capturePaneRegistration: () => () => current,
    observeStartupPane: observe, createSession: vi.fn(async () => { throw new Error('synthetic pre-dispatch failure'); }),
  };
  const session = new Session({id, workingDir:workspace, mode:'shell', useMux:true, mux:mux as never, muxSession:record,
    publicationStore: new StateStore(join(workspace, 'state.json'))});
  sessions.push(session);
  vi.mocked(spawnPty).mockClear();
  await expect(session.startShell()).rejects.toThrow('original terminal changed');
  expect(observe.mock.calls).toEqual([[record.muxName], [record.muxName], ['reverie-33333333'], [record.muxName]]);
  expect((session as unknown as {_muxSession:MuxSession})._muxSession).toBe(record);
  expect(spawnPty).not.toHaveBeenCalled();
});

it('rechecks a refused dead-pane respawn before replacing its mux session', async () => {
  const id = '33333333-3333-4333-8333-333333333333';
  const record = {sessionId:id,muxName:'reverie-33333333',pid:999_999_995,workingDir:workspace} as MuxSession;
  const observe = vi.fn<() => Promise<'dead' | 'live'>>().mockResolvedValueOnce('dead').mockResolvedValue('live');
  const mux = { isAvailable: () => true, muxSessionExists: () => true, isPaneDead: () => true,
    getSession: () => record, observeStartupPane: observe,
    respawnPane: vi.fn(async () => null), createSession: vi.fn() };
  const session = new Session({id, workingDir: workspace, mode: 'shell',
    useMux: true, mux: mux as never, muxSession: record, publicationStore: new StateStore(join(workspace, 'state.json'))});
  sessions.push(session);
  vi.mocked(spawnPty).mockClear();
  await expect(session.startShell()).rejects.toThrow('current terminal pane could not be confirmed');
  expect(mux.respawnPane).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({onlyIfDead: true}));
  expect(observe).toHaveBeenCalledTimes(2);
  expect(mux.createSession).not.toHaveBeenCalled();
  expect(spawnPty).not.toHaveBeenCalled();
  expect((session as unknown as {_muxSession:MuxSession})._muxSession).toBe(record);
});

it('an attach-only Session cannot turn explicit restart, runPrompt or an archived remote start into provider control', async () => {
  vi.stubEnv('REVERIE_WORKER_SOCKET','/synthetic/worker.sock');
  const mux = {isAvailable:()=>true,muxSessionExists:()=>true,isPaneDead:()=>true,respawnPane:vi.fn()};
  const session = new Session({workingDir:workspace,useMux:true,mux:mux as never,workerAttachOnly:true,
    remote:{host:'synthetic',user:'synthetic'} as never});sessions.push(session);
  const provider = vi.spyOn(ProviderLaunchPublication.prototype, 'directPtyExecution');vi.mocked(spawnPty).mockClear();
  await expect(session.restartCli()).rejects.toThrow('Attach-only worker sessions');
  await expect(session.runPrompt('never execute')).rejects.toThrow('Attach-only worker sessions');
  await expect(session.startInteractive()).rejects.toThrow('Remote SSH sessions are retired');
  expect(mux.respawnPane).not.toHaveBeenCalled();expect(provider).not.toHaveBeenCalled();expect(spawnPty).not.toHaveBeenCalled();
});

it.each(['vanished','live-client-dead'] as const)('an attach-only %s mux preserves original metadata and refuses provider fallback', async kind => {
  vi.stubEnv('REVERIE_WORKER_SOCKET','/synthetic/worker.sock');
  const id = '33333333-3333-4333-8333-333333333333';
  const record = {sessionId:id,muxName:'reverie-33333333',pid:999_999_995,workingDir:workspace} as MuxSession;
  const mux = {isAvailable:()=>true,muxSessionExists:()=>kind !== 'vanished',isPaneDead:()=>true,getSession:()=>record,
    respawnPane:vi.fn(),createSession:vi.fn(),clearPaneExit:vi.fn()};
  const session = new Session({id,workingDir:workspace,useMux:true,mux:mux as never,muxSession:record,workerAttachOnly:true});sessions.push(session);
  const client = {pid:999_999_997,kill:vi.fn()};
  if (kind === 'live-client-dead') Object.assign(session,{ptyProcess:client,_pid:client.pid});
  vi.mocked(spawnPty).mockClear();
  await expect(session.startInteractive()).rejects.toThrow();
  expect(mux.respawnPane).not.toHaveBeenCalled();expect(mux.createSession).not.toHaveBeenCalled();expect(spawnPty).not.toHaveBeenCalled();
  expect((session as unknown as {_muxSession:MuxSession})._muxSession).toBe(record);expect(client.kill).not.toHaveBeenCalled();
});

it.each([true, false])('shell startup leaves terminal input untouched (attach only %s)', async workerAttachOnly => {
  vi.stubEnv('REVERIE_WORKER_SOCKET','/synthetic/worker.sock');
  const id = '33333333-3333-4333-8333-333333333333';
  const record: MuxSession = {sessionId:id,muxName:'reverie-33333333',pid:999_999_995,workingDir:workspace,
    mode:'shell',createdAt:Date.now(),attached:false};
  const mux = {isAvailable:()=>true,muxSessionExists:()=>true,isPaneDead:()=>false,getSession:()=>record,setAttached:vi.fn(),
    readPaneLiveness: async () => ({state: 'live' as const, pid: record.pid}),
    createSession:vi.fn(async options=>{await acknowledgeMuxFixture(options);return record;}),clearPaneExit:vi.fn()};
  const session = new Session({id,workingDir:workspace,mode:'shell',useMux:true,mux:mux as never,workerAttachOnly,
    publicationStore: new StateStore(join(workspace, 'state.json'))});sessions.push(session);
  vi.mocked(spawnPty).mockClear();
  const ready = new Promise<void>(resolve => session.once('idle', () => resolve()));
  await session.startShell();
  await ready;
  expect(mux.createSession).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({workerAttachOnly}));
  expect(spawnPty).toHaveBeenCalledOnce();expect(transport.writes).toEqual([]);
});

it.each([true,false])('the run HTTP route preflights actual Session attach-only=%s before running/broadcasting', async attachOnly => {
  vi.stubEnv('REVERIE_WORKER_SOCKET','');vi.stubEnv('REVERIE_WORKER_VIEWER_SOCKET','');
  const session = new Session({workingDir:workspace,useMux:false,workerAttachOnly:attachOnly});sessions.push(session);
  const {app,ctx} = await hookHarness(session);
  const run = vi.spyOn(session,'runPrompt'), provider = vi.spyOn(ProviderLaunchPublication.prototype, 'directPtyExecution');
  vi.mocked(spawnPty).mockClear();ctx.broadcast.mockClear();
  try {
    const response = await app.inject({method:'POST',url:`/api/sessions/${session.id}/run`,payload:{prompt:'synthetic prompt'}});
    expect(response.statusCode,response.body).toBe(attachOnly?409:200);
    if (attachOnly) {
      expect(response.json()).toMatchObject({success:false,errorCode:'CONFLICT'});
      expect(response.json().error).toContain('Attach-only worker sessions');
      expect(run).not.toHaveBeenCalled();expect(provider).not.toHaveBeenCalled();expect(spawnPty).not.toHaveBeenCalled();
      expect(ctx.broadcast.mock.calls.some(([event])=>event === 'session:running')).toBe(false);
    } else {
      expect(run).toHaveBeenCalledOnce();expect(provider).toHaveBeenCalledOnce();expect(spawnPty).toHaveBeenCalledOnce();
      expect(ctx.broadcast.mock.calls.filter(([event])=>event === 'session:running')).toHaveLength(1);
    }
  } finally {await app.close();}
});

it('an unexpected run preflight error retains no running claim and returns a sanitized failure', async () => {
  const session = new Session({workingDir:workspace,useMux:false});sessions.push(session);
  const {app,ctx} = await hookHarness(session), run = vi.spyOn(session,'runPrompt');
  vi.spyOn(session,'assertProviderLaunchAdmission').mockImplementationOnce(()=>{throw new Error('synthetic-private-preflight-detail');});
  vi.mocked(spawnPty).mockClear();ctx.broadcast.mockClear();
  try {
    const response = await app.inject({method:'POST',url:`/api/sessions/${session.id}/run`,payload:{prompt:'never execute'}});
    expect(response.statusCode).toBe(500);expect(response.json()).toMatchObject({success:false,errorCode:'OPERATION_FAILED'});
    expect(response.body).not.toContain('synthetic-private-preflight-detail');
    expect(run).not.toHaveBeenCalled();expect(spawnPty).not.toHaveBeenCalled();
    expect(ctx.broadcast.mock.calls.some(([event])=>event === 'session:running')).toBe(false);
  } finally {await app.close();}
});
it('prepares configuration without completing waits or serializing private generation', async () => {
  const log = vi.spyOn(console, 'log').mockImplementation(() => {});
  const session = await start();
  const token = transport.envs.at(-1)!.REVERIE_HOOK_GENERATION!;
  expect(token).toBeTruthy(); expect(token).not.toBe('caller-forged');
  expect(session.workspaceHookConfiguration).toBe('prepared');
  expect(session.admitHookReport(token)).toBe('current');
  expect(session.admitHookReport('caller-forged')).toBe('refused');
  expect(session.admitHookReport(undefined)).toBe('refused');
  for (const value of [session.toState(), session.getEnvOverridesForPersist(), log.mock.calls])
    expect((JSON.stringify(value) ?? '')).not.toContain(token);
  expect(resolveWaitSignals('stop', {mode: session.mode, ...sessionHookOptions(session)}).error).toBeNull();
  const wait = sessionWaits.waitForSignal(session.id, {until: ['stop'], timeoutMs: 1000});
  let completed = false; void wait.then(() => {completed = true;});
  await new Promise(resolve => setTimeout(resolve, 5)); expect(completed).toBe(false);
  sessionWaits.cancelAll(session.id); await wait;
});
it('issues a private epoch for a freshly prepared worker start without trusting restored state', async () => {
  vi.stubEnv('REVERIE_WORKER_SOCKET', '/synthetic-owned-fixture/worker.sock');
  const pending = await controlledMuxStart(); pending.succeed(); await pending.starting;
  const prepared = pending.session, generation = pending.token;
  expect(typeof generation === 'string' && generation.length > 0).toBe(true);
  expect(prepared.runtimeHealthScope).toBe('terminal');
  expect(prepared.admitHookReport(generation)).toBe('current');
  for (const options of [{prepared:false, expected:'refused'}, {viewer:true, expected:'legacy-attachment'}]) {
    const restored = await controlledMuxStart(options); restored.succeed(); await restored.starting;
    expect(restored.session.workspaceHookConfiguration).toBe('unknown');
    expect(restored.session.admitHookReport(generation)).toBe(options.expected);
    expect(restored.token).toBe('');
    expect(resolveWaitSignals('stop', {mode:'claude',...sessionHookOptions(restored.session)}).error).toContain('unknown');
  }
});
it('requires native retirement before parsing damaged restart settings or changing the current provider epoch', async () => {
  vi.stubEnv('REVERIE_WORKER_SOCKET', '/synthetic-owned-fixture/worker.sock');
  const active = await controlledMuxStart(); active.succeed(); await active.starting;
  await writeFile(join(workspace,'.claude/settings.local.json'), '{ damaged fixture settings');
  await expect(active.session.restartCli()).rejects.toBeInstanceOf(NativeProviderRetirementRequiredError);
  expect(active.mux.respawnPane).not.toHaveBeenCalled();
  expect(active.session.admitHookReport(active.token)).toBe('current');
  expect(active.session.providerDispatchHeld).toBe(false);
});
it('issues launch evidence only through the native Claude workspace recipe', async () => {
  const settings = await nativeOffice().officeEditWorkspaceSettings(workspace, JSON.stringify({
    kind: 'hooks',
    provider: 'claude',
    install: true,
    generated: JSON.stringify(generateHooksConfig().hooks),
  }));
  expect(settings.state).toBe('completed');
  expect(settings.preparation).toBeUndefined();

  const proof = await prepareWorkspaceHooks(workspace, 'install', {scaffold: false, enabled: async () => true});
  const session = new Session({workingDir: workspace, mode: 'claude', workspaceHookPreparation: proof});
  sessions.push(session);
  await session.startInteractive();
  expect(transport.envs.at(-1)?.REVERIE_HOOK_GENERATION).toBeTruthy();
  expect(consumeWorkspaceHookPreparation(proof, workspace)).toBe('unknown');
});

it('consumes proof once and refuses serialized lookalikes', async () => {
  const proof = await prepareWorkspaceHooks(workspace, 'install', {scaffold: false, enabled: async () => true});
  expect(Object.isFrozen(proof)).toBe(true);
  expect(Reflect.set(proof, 'workspace', workspace + '-other')).toBe(false);
  expect(Reflect.set(proof, 'configuration', 'prepared')).toBe(false);
  expect(consumeWorkspaceHookPreparation(proof, workspace)).toBe('prepared');
  expect(consumeWorkspaceHookPreparation(proof, workspace)).toBe('unknown');
  expect(consumeWorkspaceHookPreparation(JSON.parse(JSON.stringify(proof)) as WorkspaceHookPreparation, workspace)).toBe('unknown');
  const session = new Session({workingDir: workspace, workspaceHookPreparation: proof}); sessions.push(session);
  await session.startInteractive(); expect(session.workspaceHookConfiguration).toBe('unknown');
});
it('refuses unknown restored and opted-out hook waits but preserves ordinary waits', async () => {
  const restored = new Session({workingDir: workspace}); sessions.push(restored);
  expect(resolveWaitSignals('stop', {mode: 'claude', ...sessionHookOptions(restored)}).error).toContain('unknown');
  expect(resolveWaitSignals('idle,exit', {mode: 'claude', ...sessionHookOptions(restored)}).error).toBeNull();
  const proof = await prepareWorkspaceHooks(workspace, 'install', {scaffold: false, enabled: async () => false});
  const session = new Session({workingDir: workspace, workspaceHookPreparation: proof}); sessions.push(session);
  await session.startInteractive(); expect(session.workspaceHookConfiguration).toBe('opted-out');
  expect(resolveWaitSignals('blocked', {mode: 'claude', ...sessionHookOptions(session)}).error).toContain('opted-out');
});
it('invalidates proof and generation on CLI change, failed restart and stop', async () => {
  const session = await start(); const token = transport.envs.at(-1)!.REVERIE_HOOK_GENERATION;
  session.setMode('shell'); session.setMode('claude');
  expect(session.workspaceHookConfiguration).toBe('unknown'); expect(session.admitHookReport(token)).toBe('refused');
  await expect(session.startInteractive()).rejects.toThrow('already has a running process');
  expect(session.workspaceHookConfiguration).toBe('unknown'); await session.stop(false);
  expect(session.admitHookReport(token)).toBe('refused');
});
it.each(['{ incomplete', 'null', '[]'])('preserves damaged settings and refuses before start: %s', async bytes => {
  await mkdir(join(workspace, '.claude')); const path = join(workspace, '.claude/settings.local.json');
  await writeFile(path, bytes);
  await expect(prepareWorkspaceHooks(workspace, 'install', {scaffold: false, enabled: async () => true}))
    .rejects.toMatchObject({name: 'WorkspaceHookPreparationError', outcome: {state: 'unconfirmed'}});
  expect(await readFile(path, 'utf8')).toBe(bytes); expect(transport.envs).toHaveLength(0);
});
it('releases obsolete parked wait and ignores delayed old events after an original local restart over real HTTP routes', async () => {
  const first = await start({id: 'synthetic-hook-session'}); const oldToken = transport.envs.at(-1)!.REVERIE_HOOK_GENERATION!;
  const app = Fastify(); await app.register(cookie); const ctx = createMockRouteContext();
  ctx.sessions.set(first.id, first as never);
  registerSessionRoutes(app, ctx as never, {verifiedOwner: trustedFixtureOwner}); registerHookEventRoutes(app, ctx as never);
  installResponseEnvelope(app); installRouteErrorHandler(app); await app.ready();
  const waitUrl = `/api/sessions/${first.id}/wait?until=stop&fresh=1&timeout=2000`;
  try {
    const obsolete = app.inject({method: 'GET', url: waitUrl});
    await new Promise(resolve => setTimeout(resolve, 10)); first.setMode('shell');
    expect((await obsolete).json().data.wait).toMatchObject({ended: true, aborted: false, signal: null});
    first.setMode('claude'); const respawn = restartTransport(first);
    expect(await first.restartCli()).toBe(true); const next = first;
    const token = respawn.mock.calls[0][0].envOverrides!.REVERIE_HOOK_GENERATION; expect(token).not.toBe(oldToken);
    const pending = app.inject({method: 'GET', url: waitUrl}); let answered = false;
    void pending.then(() => {answered = true;}); await new Promise(resolve => setTimeout(resolve, 10));
    for (const bad of [undefined, 'wrong', oldToken]) {
      await app.inject({method: 'POST', url: '/api/hook-event', headers: bad ? {'x-reverie-hook-generation': bad} : {},
        payload: {event: 'stop', sessionId: next.id}});
      expect(answered).toBe(false);
    }
    await app.inject({method: 'POST', url: '/api/hook-event', headers: {'x-reverie-hook-generation': token},
      payload: {event: 'stop', sessionId: next.id}});
    expect((await pending).json().data.wait).toMatchObject({signal: 'stop', timedOut: false});
  } finally {await app.close();}
});

function restartTransport(session: Session) {
  const respawn = vi.fn(async (options: RespawnPaneOptions) => {await acknowledgeMuxFixture(options); return 999_999_996;});
  const subject: MuxSession = {sessionId: session.id, muxName: 'synthetic-pane', pid: 999_999_997,
    owner: session.owner, createdAt: Date.now(), workingDir: workspace, mode: session.mode, attached: true};
  // This fixture owns the original registry record. Never derive a successor
  // from the live Session during admission or silently mirror owner changes.
  const registered = new Map([[session.id, subject]]);
  Object.assign(session, {_useMux: true, _muxSession: subject,
    _mux: {getSession: (id: string) => registered.get(id), observeStartupPane: async () => 'live',
      respawnPane: respawn, clearPaneExit: vi.fn()}});
  return respawn;
}
it('validates again before an actual restart and exports a fresh generation only after dispatch', async () => {
  const session = await start(); const old = transport.envs.at(-1)!.REVERIE_HOOK_GENERATION;
  const respawn = restartTransport(session);
  expect(await session.restartCli()).toBe(true);
  expect(respawn).toHaveBeenCalledOnce();
  const options = respawn.mock.calls[0][0] as {envOverrides: Record<string, string>};
  const next = options.envOverrides.REVERIE_HOOK_GENERATION;
  expect(next).toBeTruthy(); expect(next).not.toBe(old);
  expect(session.admitHookReport(old)).toBe('refused');
  expect(session.admitHookReport(next)).toBe('current');
  expect(JSON.stringify(session.toState())).not.toContain(next);
});
it('preparation failure leaves the existing provider and its configuration generation untouched', async () => {
  const session = await start(); const token = transport.envs.at(-1)!.REVERIE_HOOK_GENERATION;
  const respawn = restartTransport(session);
  const settings = join(workspace, '.claude/settings.local.json');
  await writeFile(settings, '{ damaged before restart');
  await expect(session.restartCli()).rejects.toMatchObject({name: 'WorkspaceHookPreparationError'});
  expect(respawn).not.toHaveBeenCalled(); expect(session.admitHookReport(token)).toBe('current');
  expect(await readFile(settings, 'utf8')).toBe('{ damaged before restart');
});
it('refuses restart when original authority changes during awaited preparation', async () => {
  const session = await start(); const respawn = restartTransport(session);
  let checks = 0;
  expect(await session.restartCli(() => ++checks < 2)).toBe(false);
  expect(checks).toBeGreaterThanOrEqual(2); expect(respawn).not.toHaveBeenCalled();
});

it('HTTP refuses restored hook-only waits and releases only hook-dependent input waits on generation change', async () => {
  const active = await start();
  const restored = new Session({workingDir: workspace, id: 'restored-hook-session'}); sessions.push(restored);
  const app = Fastify(); await app.register(cookie); const ctx = createMockRouteContext();
  ctx.sessions.set(active.id, active as never); ctx.sessions.set(restored.id, restored as never);
  registerSessionRoutes(app, ctx as never, {verifiedOwner: trustedFixtureOwner});
  installResponseEnvelope(app); installRouteErrorHandler(app); await app.ready();
  try {
    const refused = await app.inject({method: 'GET', url: `/api/sessions/${restored.id}/wait?until=stop`});
    expect(refused.statusCode).toBe(400); expect(refused.json().error).toContain('unknown');
    expect((await app.inject({method: 'GET', url: `/api/sessions/${restored.id}/wait?until=exit`})).statusCode).toBe(200);
    const ordinary = app.inject({method: 'GET', url: `/api/sessions/${active.id}/wait?until=idle&fresh=1&timeout=2000`});
    const input = app.inject({method: 'POST', url: `/api/sessions/${active.id}/input`,
      payload: {input: 'synthetic input', wait: 'stop', waitTimeout: 2000}});
    await new Promise(resolve => setTimeout(resolve, 15));
    active.setMode('shell');
    expect((await input).json().data.wait).toMatchObject({ended: true, aborted: false, signal: null});
    expect(sessionWaits.signalWaiterCount(active.id)).toBe(1);
    sessionWaits.notifySignal(active.id, 'idle');
    expect((await ordinary).json().data.wait.signal).toBe('idle');
    expect(active.listenerCount('workspaceHookGenerationChanged')).toBe(0);
  } finally {await app.close();}
});

function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (cause: unknown) => void;
  const promise = new Promise<T>((yes, no) => {resolve = yes; reject = no;});
  return {promise, resolve, reject};
}
async function controlledMuxStart(options: {prepared?: boolean; viewer?: boolean} = {}) {
  const dispatched = deferred<{envOverrides: Record<string, string>}>();
  const settlement = deferred<MuxSession>();
  const registered = new Map<string,MuxSession>();
  const mux = {isAvailable: () => true, backend: 'tmux', muxSessionExists: () => true, isPaneDead: () => false,
    getSession: (id:string) => registered.get(id),
    readPaneLiveness: async () => ({state:'live' as const,pid:999_999_997}),
    setAttached: vi.fn(), createSession: vi.fn(async (options) => {await acknowledgeMuxFixture(options); dispatched.resolve(options); return settlement.promise;}),
    respawnPane: vi.fn(async (options) => {await acknowledgeMuxFixture(options); return 999_999_995;})};
  const proof = await prepareWorkspaceHooks(workspace, 'install', {scaffold: false, enabled: async () => true});
  const session = new Session({workingDir: workspace, workspaceHookPreparation: options.prepared === false ? undefined : proof,
    workerAttachOnly: options.viewer === true, useMux: true, mux: mux as never});
  sessions.push(session);
  let allowed = true;
  const starting = session.startInteractive(() => allowed);
  const dispatch = await dispatched.promise;
  return {session, mux, starting, token: dispatch.envOverrides.REVERIE_HOOK_GENERATION,
    succeed: () => {const subject:MuxSession = {muxName:'synthetic-current-pane',sessionId:session.id,pid:999_999_997,
      owner:session.owner,mode:session.mode,createdAt:0,workingDir:workspace,attached:false};
      registered.set(session.id,subject);settlement.resolve(subject);},
    fail: () => {allowed = false; settlement.reject(new Error('synthetic launch outcome unconfirmed'));}};
}
async function hookHarness(session: Session, principal?: () => AuthUser) {
  const app = Fastify(); await app.register(cookie);
  if (principal) app.addHook('onRequest', async req => {Object.assign(req, {authUser: principal()});});
  const ctx = createMockRouteContext(); ctx.sessions.set(session.id, session as never);
  registerSessionRoutes(app, ctx as never, {verifiedOwner: trustedFixtureOwner});
  registerHookEventRoutes(app, ctx as never); registerApprovalRoutes(app, ctx as never); installResponseEnvelope(app); installRouteErrorHandler(app); await app.ready();
  return {app, ctx, post: (token: string | undefined, event = 'stop') => app.inject({method: 'POST', url: '/api/hook-event',
    headers: token ? {'x-reverie-hook-generation': token} : {},
    payload: {event, sessionId: session.id, data: {session_id: 'untrusted-predecessor', transcript_path: '/tmp/synthetic-transcript'}}})};
}
it('keeps supervised retries with their original live session even when a replacement reuses the ID', async () => {
  const original = new Session({workingDir: workspace, mode: 'deepseek'});
  const replacement = new Session({workingDir: workspace, mode: 'deepseek', id: original.id});
  sessions.push(original, replacement);
  const {app, ctx} = await hookHarness(original);
  const report = (seq: number) => app.inject({method: 'POST', url: '/api/hook-event',
    payload: {event: 'stop', sessionId: original.id, data: {source: 'dsh-status-shim', seq}}});
  try {
    for (const seq of [8, 8, 7]) expect((await report(seq)).statusCode).toBe(200);
    expect(ctx.broadcast).toHaveBeenCalledTimes(1);
    ctx.sessions.set(original.id, replacement as never);
    for (const seq of [1, 1, 2]) expect((await report(seq)).statusCode).toBe(200);
    expect(ctx.broadcast).toHaveBeenCalledTimes(3);
  } finally {await app.close();}
});

it('drops a disabled supervised report before any callback effects', async () => {
  const session = new Session({workingDir: workspace, mode: 'deepseek', deepSeekConfig: {statusReporting: false}});
  sessions.push(session);
  const {app, ctx, post} = await hookHarness(session);
  const observe = vi.spyOn(session, 'observeProviderHookConversation');
  try {
    expect((await post(undefined)).statusCode).toBe(200);
    for (const effect of [observe, ctx.startTranscriptWatcher, ctx.broadcast, ctx.sendPushNotifications])
      expect(effect).not.toHaveBeenCalled();
  } finally {await app.close();}
});

it('withholds a compacting update when persistence loses the original session', async () => {
  const session = new Session({workingDir: workspace, mode: 'deepseek'});
  sessions.push(session);
  const {app, ctx, post} = await hookHarness(session);
  ctx.persistSessionState.mockImplementationOnce(() => {ctx.sessions.delete(session.id);});
  try {
    expect((await post(undefined, 'compact_started')).statusCode).toBe(200);
    expect(ctx.persistSessionState).toHaveBeenCalledTimes(1);
    expect(ctx.broadcast).not.toHaveBeenCalled();
    expect(ctx.startTranscriptWatcher).not.toHaveBeenCalled();
  } finally {await app.close();}
});

it('stops publishing when a hook broadcast loses the original session', async () => {
  const session = new Session({workingDir: workspace, mode: 'deepseek'});
  sessions.push(session);
  const {app, ctx, post} = await hookHarness(session);
  ctx.broadcast.mockImplementationOnce(() => {ctx.sessions.delete(session.id);});
  try {
    expect((await post(undefined)).statusCode).toBe(200);
    expect(ctx.broadcast).toHaveBeenCalledTimes(1);
    expect(ctx.broadcastSessionStateDebounced).not.toHaveBeenCalled();
    expect(ctx.sendPushNotifications).not.toHaveBeenCalled();
  } finally {await app.close();}
});

it.each(['success', 'failure', 'stop'] as const)('rejects all predecessor mutations during controlled start and after %s', async outcome => {
  const start = await controlledMuxStart();
  const {app, ctx, post} = await hookHarness(start.session);
  const observe = vi.spyOn(start.session, 'observeProviderHookConversation');
  const compaction = vi.spyOn(start.session, 'noteCompaction');
  try {
    expect(start.token).toBeTruthy(); expect(start.session.workspaceHookConfiguration).toBe('unknown');
    expect(start.session.admitHookReport(start.token)).toBe('preparing');
    for (const token of [undefined, 'old-generation', start.token])
      for (const event of ['stop', 'prompt_submitted', 'compact_started', 'permission_prompt']) await post(token, event);
    for (const effect of [observe, compaction, ctx.persistSessionState, ctx.startTranscriptWatcher, ctx.broadcast])
      expect(effect).not.toHaveBeenCalled();
    if (outcome === 'failure') {
      start.fail(); await expect(start.starting).rejects.toBeInstanceOf(ProviderDispatchUnconfirmedError);
    } else {
      if (outcome === 'stop') {
        await start.session.stop(false);
        expect(compaction).toHaveBeenCalledExactlyOnceWith('interrupted');
        compaction.mockClear();
      }
      start.succeed();
      if (outcome === 'stop') await expect(start.starting).rejects.toBeInstanceOf(ProviderDispatchUnconfirmedError);
      else await start.starting;
    }
    if (outcome !== 'success') {
      expect(start.session.admitHookReport(start.token)).toBe('refused');
      for (const event of ['stop', 'prompt_submitted', 'compact_started', 'permission_prompt']) await post(start.token, event);
      for (const effect of [observe, compaction, ctx.persistSessionState, ctx.startTranscriptWatcher, ctx.broadcast])
        expect(effect).not.toHaveBeenCalled();
    } else {
      expect(start.session.admitHookReport(start.token)).toBe('current');
      expect((await post(start.token, 'prompt_submitted')).statusCode).toBe(200);
      expect(observe).toHaveBeenCalledExactlyOnceWith('prompt_submitted', 'untrusted-predecessor');
      expect(start.session.claudeSessionId).toBe('untrusted-predecessor');
      expect(start.session.claudeSessionIdIsFirstHand).toBe(true);
    }
  } finally {await app.close();}
});
it('unchanged same-provider mux reattachment preserves its prepared token and parked wait', async () => {
  const start = await controlledMuxStart(); start.succeed(); await start.starting;
  const originalLease = start.session.captureApprovalProviderLease();
  const wait = sessionWaits.waitForSignal(start.session.id, {until: ['stop'], timeoutMs: 2000});
  let ended = false; void wait.then(() => {ended = true;});
  Object.assign(start.session, {ptyProcess: null, _pid: null}); // Disconnect only the inert client.
  await start.session.startInteractive();
  expect(start.mux.createSession).toHaveBeenCalledOnce(); expect(start.mux.respawnPane).not.toHaveBeenCalled();
  expect(start.session.admitHookReport(start.token)).toBe('current'); expect(ended).toBe(false);
  expect(sessionProviderLeaseCurrent(originalLease, start.session)).toBe(true);
  const {app, post} = await hookHarness(start.session);
  try {await post(start.token); expect((await wait).signal).toBe('stop');} finally {await app.close();}
});
it('explicit restored attachment retains legacy non-wait reports until invalidated, never definitive wait proof', async () => {
  const session = new Session({workingDir: workspace, muxSession: {muxName: 'synthetic-legacy', sessionId: 'synthetic-legacy'} as never});
  sessions.push(session);
  const {app, post} = await hookHarness(session);
  const observe = vi.spyOn(session, 'observeProviderHookConversation');
  try {
    expect(session.admitHookReport(undefined)).toBe('legacy-attachment');
    expect(resolveWaitSignals('stop', {mode: 'claude', ...sessionHookOptions(session)}).error).toContain('unknown');
    expect((await post(undefined, 'prompt_submitted')).statusCode).toBe(200);
    expect(observe).toHaveBeenCalledExactlyOnceWith('prompt_submitted', 'untrusted-predecessor');
    expect(session.claudeSessionId).toBe('untrusted-predecessor');
    session.setMode('shell'); session.setMode('claude');
    await post(undefined, 'prompt_submitted'); expect(observe).toHaveBeenCalledOnce();
    expect(session.admitHookReport(undefined)).toBe('refused');
  } finally {await app.close();}
});
it.each([true, false])('controlled respawn success=%s cannot admit old or unsettled reports', async success => {
  const session = await start(); const old = transport.envs.at(-1)!.REVERIE_HOOK_GENERATION;
  const reached = deferred<{envOverrides: Record<string, string>}>();
  const settlement = deferred<number | null>();
  const respawn = restartTransport(session);
  respawn.mockImplementation(async options => {await acknowledgeMuxFixture(options); reached.resolve(options as never); return settlement.promise as never;});
  const {app, ctx, post} = await hookHarness(session);
  const wait = app.inject({method: 'GET', url: `/api/sessions/${session.id}/wait?until=stop&fresh=1&timeout=2000`});
  await vi.waitFor(() => expect(sessionWaits.signalWaiterCount(session.id)).toBe(1));
  const restarting = session.restartCli(); const options = await reached.promise;
  const token = options.envOverrides.REVERIE_HOOK_GENERATION; expect(token).not.toBe(old);
  expect((await wait).json().data.wait.ended).toBe(true);
  const observe = vi.spyOn(session, 'observeProviderHookConversation'); const compaction = vi.spyOn(session, 'noteCompaction');
  try {
    for (const value of [old, token]) for (const event of ['stop', 'prompt_submitted', 'compact_started']) await post(value, event);
    for (const effect of [observe, compaction, ctx.broadcast]) expect(effect).not.toHaveBeenCalled();
    settlement.resolve(success ? 999_999_994 : null);
    if (success) expect(await restarting).toBe(true);
    else await expect(restarting).rejects.toBeInstanceOf(ProviderDispatchUnconfirmedError);
    expect(session.admitHookReport(old)).toBe('refused');
    expect(session.admitHookReport(token)).toBe(success ? 'current' : 'refused');
    if (!success) {
      await post(token, 'prompt_submitted'); expect(observe).not.toHaveBeenCalled();
    }
  } finally {await app.close();}
});

it('an owned preparing/fenced provider cannot answer a legacy inbox item through unknown configuration', async () => {
  const start = await controlledMuxStart();
  const {app} = await hookHarness(start.session);
  const write = vi.spyOn(start.session, 'write');
  const item = approvalInbox.notePrompt({sessionId: start.session.id, sessionName: 'Synthetic', kind: 'permission',
    capture: () => 'Claude needs your permission\n1. Yes\n2. No'});
  try {
    const answer = () => app.inject({method: 'POST', url: `/api/approvals/${encodeURIComponent(item.id)}/answer`, payload: {action: 'approve'}});
    expect((await answer()).statusCode).toBe(409); expect(write).not.toHaveBeenCalled();
    start.fail(); await expect(start.starting).rejects.toBeInstanceOf(ProviderDispatchUnconfirmedError);
    expect((await answer()).statusCode).toBe(409); expect(write).not.toHaveBeenCalled();
  } finally {await app.close();}
});

it.each(['mode', 'restart', 'stop', 'replacement', 'copied'] as const)('approval lease stays held after %s, without rebinding or typing', async change => {
  const session = await start(); const token = transport.envs.at(-1)!.REVERIE_HOOK_GENERATION;
  const {app, ctx, post} = await hookHarness(session);
  try {
    await post(token, 'permission_prompt'); const item = approvalInbox.getForSession(session.id)!;
    expect(approvalInbox.providerCurrent(item, session)).toBe(true);
    expect(JSON.stringify(item)).not.toContain(token); expect(item).not.toHaveProperty('providerLease');
    if (change === 'mode') {session.setMode('shell'); session.setMode('claude');}
    if (change === 'restart') {restartTransport(session); expect(await session.restartCli()).toBe(true);}
    if (change === 'stop') await session.stop(false);
    if (change === 'replacement') {
      const next = new Session({id: session.id, workingDir: workspace, muxSession: {sessionId: session.id, muxName: 'replacement'} as never});
      sessions.push(next); ctx.sessions.set(session.id, next as never);
    }
    if (change === 'copied') {approvalInbox.take(item.id); approvalInbox.restore(JSON.parse(JSON.stringify(item)));}
    const listed = (await app.inject({method: 'GET', url: '/api/approvals'})).json().data.approvals;
    expect(listed).toHaveLength(1); expect(listed[0]).toMatchObject({id: item.id, answerState: 'held'});
    expect(listed[0].heldReason).toContain('current provider');
    const answer = await app.inject({method: 'POST', url: `/api/approvals/${encodeURIComponent(item.id)}/answer`, payload: {action: 'approve'}});
    expect(answer.statusCode).toBe(409); expect(answer.json().error).toContain('not bound');
    expect(transport.writes).toHaveLength(0); expect(approvalInbox.getForSession(session.id)).toBeDefined();
  } finally {await app.close();}
});
it('a current approval reaches exactly one physical key under its original private lease', async () => {
  const session = await start(); const token = transport.envs.at(-1)!.REVERIE_HOOK_GENERATION;
  const {app, post} = await hookHarness(session);
  try {
    await post(token, 'permission_prompt'); const item = approvalInbox.getForSession(session.id)!;
    const answer = await app.inject({method: 'POST', url: `/api/approvals/${encodeURIComponent(item.id)}/answer`, payload: {action: 'approve'}});
    expect(answer.statusCode).toBe(200); expect(transport.writes).toEqual(['1']);
  } finally {await app.close();}
});
it('revocation during actual capture cannot bind predecessor consent to a successor epoch', async () => {
  const session = await start(); const originalLease = session.captureApprovalProviderLease();
  const previous = approvalInbox.notePrompt({sessionId: session.id, sessionName: 'Synthetic', kind: 'permission', providerLease: originalLease});
  const refused = approvalInbox.notePrompt({sessionId: session.id, sessionName: 'Synthetic', kind: 'permission', providerLease: originalLease,
    capture: () => {session.setMode('shell'); session.setMode('claude'); return '1. Yes\n2. No';}});
  expect(refused).toBeUndefined(); expect(approvalInbox.getForSession(session.id)).toBe(previous);
  expect(approvalInbox.providerCurrent(previous!, session)).toBe(false);
});
it('revocation while a mux write awaits I/O blocks the physical key and reports no-replay uncertainty', async () => {
  const session = await start(); const token = transport.envs.at(-1)!.REVERIE_HOOK_GENERATION;
  restartTransport(session);
  const ready = deferred<void>(), resume = deferred<void>();
  const admissions: boolean[] = [];
  const sendInput = vi.fn(async (_id: string, data: string, options: {admitted: () => boolean}) => {
    admissions.push(options.admitted());
    ready.resolve(); await resume.promise;
    const admitted = options.admitted(); admissions.push(admitted);
    if (!admitted) return false; transport.writes.push(data); return true;
  });
  Object.assign((session as unknown as {_mux: object})._mux, {sendInput});
  const {app, post} = await hookHarness(session);
  try {
    await post(token, 'permission_prompt'); const item = approvalInbox.getForSession(session.id)!;
    const answering = app.inject({method: 'POST', url: `/api/approvals/${encodeURIComponent(item.id)}/answer`, payload: {action: 'approve'}});
    await expect.poll(() => sendInput.mock.calls.length).toBe(1);
    await ready.promise; session.setMode('shell'); resume.resolve();
    const answer = await answering; expect(answer.statusCode).toBe(409);
    expect(answer.json().error).toContain('unconfirmed'); expect(answer.json().error.toLowerCase()).toContain('do not replay');
    expect(admissions).toEqual([true, false]);
    expect(transport.writes).toHaveLength(0); expect(approvalInbox.getForSession(session.id)).toBeDefined();
  } finally {resume.resolve(); await app.close();}
});
it('a physical key followed by invalidation is unconfirmed, held, and never replayed', async () => {
  const session = await start(); const token = transport.envs.at(-1)!.REVERIE_HOOK_GENERATION;
  const client = (session as unknown as {ptyProcess: {write(data: string): void}}).ptyProcess;
  vi.spyOn(client, 'write').mockImplementation(data => {transport.writes.push(data); session.setMode('shell');});
  const {app, post} = await hookHarness(session);
  try {
    await post(token, 'permission_prompt'); const item = approvalInbox.getForSession(session.id)!;
    const answer = await app.inject({method: 'POST', url: `/api/approvals/${encodeURIComponent(item.id)}/answer`, payload: {action: 'approve'}});
    expect(answer.statusCode).toBe(409); expect(answer.json().error).toContain('unconfirmed');
    expect(answer.json().error).not.toContain('nothing was typed'); expect(answer.json().error.toLowerCase()).toContain('do not replay');
    expect(transport.writes).toEqual(['1']);
    const retry = await app.inject({method: 'POST', url: `/api/approvals/${encodeURIComponent(item.id)}/answer`, payload: {action: 'approve'}});
    expect(retry.statusCode).toBe(409); expect(transport.writes).toEqual(['1']);
  } finally {await app.close();}
});
it('a newly started provider becoming busy does not revoke its settled original restart authority', async () => {
  const session = await start(); Object.assign(session, {_status: 'idle'}); const respawn = restartTransport(session);
  respawn.mockImplementation(async options => {
    expect((options as {admitted: () => boolean}).admitted()).toBe(true);
    await acknowledgeMuxFixture(options);
    Object.assign(session, {_status: 'busy'}); return 999_999_991;
  });
  expect(await session.restartCli(() => true, () => !session.isBusy())).toBe(true);
  const options = respawn.mock.calls[0][0] as {envOverrides: Record<string, string>};
  expect(session.admitHookReport(options.envOverrides.REVERIE_HOOK_GENERATION)).toBe('current');
});
it('work starting during restart preparation refuses dispatch without changing the working provider proof', async () => {
  const session = await start(); const token = transport.envs.at(-1)!.REVERIE_HOOK_GENERATION;
  const respawn = restartTransport(session); let checks = 0;
  expect(await session.restartCli(() => true, () => ++checks < 2)).toBe(false);
  expect(respawn).not.toHaveBeenCalled(); expect(session.admitHookReport(token)).toBe('current');
});

it('same-SID cross-owner and missing-proof approval APIs never expose predecessor prompts to the successor', async () => {
  const previousMulti = process.env.REVERIE_MULTIUSER; process.env.REVERIE_MULTIUSER = '1';
  const session = await start({owner: 'alice'}); const token = transport.envs.at(-1)!.REVERIE_HOOK_GENERATION;
  let actor: AuthUser = {username: 'alice', role: 'user'};
  const {app, ctx, post} = await hookHarness(session, () => actor);
  try {
    await post(token, 'permission_prompt'); const item = approvalInbox.getForSession(session.id)!;
    const next = new Session({id: session.id, owner: 'bob', workingDir: workspace, muxSession: {sessionId: session.id, muxName: 'successor'} as never});
    sessions.push(next); ctx.sessions.set(session.id, next as never);
    for (const username of ['alice', 'bob']) {
      actor = {username, role: 'user'};
      expect((await app.inject({method: 'GET', url: '/api/approvals'})).json().data.approvals).toEqual([]);
      expect((await app.inject({method: 'POST', url: `/api/approvals/${encodeURIComponent(item.id)}/answer`, payload: {action: 'approve'}})).statusCode).toBe(404);
    }
    actor = {username: 'root', role: 'admin'};
    const held = (await app.inject({method: 'GET', url: '/api/approvals'})).json().data.approvals;
    expect(held).toHaveLength(1); expect(held[0].answerState).toBe('held'); expect(held[0]).not.toHaveProperty('providerLease');
    approvalInbox.take(item.id); approvalInbox.restore(JSON.parse(JSON.stringify(item)));
    actor = {username: 'bob', role: 'user'};
    expect((await app.inject({method: 'GET', url: '/api/approvals'})).json().data.approvals).toEqual([]);
    actor = {username: 'root', role: 'admin'};
    expect((await app.inject({method: 'GET', url: '/api/approvals'})).json().data.approvals[0]).toMatchObject({answerState: 'held'});
    expect(transport.writes).toHaveLength(0);
  } finally {await app.close(); if (previousMulti === undefined) delete process.env.REVERIE_MULTIUSER; else process.env.REVERIE_MULTIUSER = previousMulti;}
});
it('actual server SSE callbacks keep predecessor and missing-proof prompt bodies admin-held after SID reuse', async () => {
  const previousMulti = process.env.REVERIE_MULTIUSER; process.env.REVERIE_MULTIUSER = '1';
  const callbacks = {pending: approvalInbox.onPending, updated: approvalInbox.onUpdated, resolved: approvalInbox.onResolved};
  const server = new WebServer(0, false, true) as unknown as {sessions: Map<string, Session>; sse: SseStreamManager; cleanup: CleanupManager; mux: {destroy(): void}};
  const original = new Session({id: 'synthetic-sse-provider', workingDir: workspace, owner: 'alice',
    muxSession: {sessionId: 'synthetic-sse-provider', muxName: 'original'} as never}); sessions.push(original);
  server.sessions.set(original.id, original);
  const client = (username: string, role: 'admin' | 'user') => {
    const frames: string[] = []; const reply = {raw: {write: (frame: string) => {frames.push(frame); return true;}}};
    server.sse.addClient(reply as never, null, false, undefined, {username, role}); return frames;
  };
  const alice = client('alice', 'user'), bob = client('bob', 'user'), admin = client('root', 'admin');
  try {
    const item = approvalInbox.notePrompt({sessionId: original.id, sessionName: 'Synthetic', kind: 'permission',
      message: 'synthetic predecessor private prompt', providerLease: original.captureApprovalProviderLease()})!;
    expect(alice.join('')).toContain('synthetic predecessor private prompt'); expect(bob).toHaveLength(0);
    alice.length = bob.length = admin.length = 0;
    const next = new Session({id: original.id, owner: 'bob', workingDir: workspace}); sessions.push(next); server.sessions.set(next.id, next);
    approvalInbox.onUpdated?.(item);
    expect(alice).toHaveLength(0); expect(bob).toHaveLength(0);
    expect(admin.join('')).toContain('"answerState":"held"'); expect(admin.join('')).not.toContain('providerLease');
    alice.length = bob.length = admin.length = 0;
    approvalInbox.take(item.id); const copied = JSON.parse(JSON.stringify(item)); approvalInbox.restore(copied);
    const prompts = (frames: string[]) => frames.filter(frame => /event: approval:(pending|updated)/.test(frame));
    expect(prompts(alice)).toHaveLength(0); expect(prompts(bob)).toHaveLength(0);
    expect(prompts(admin).join('')).toContain('"answerState":"held"');
  } finally {
    server.cleanup.dispose(); server.mux.destroy();
    approvalInbox.onPending = callbacks.pending; approvalInbox.onUpdated = callbacks.updated; approvalInbox.onResolved = callbacks.resolved;
    if (previousMulti === undefined) delete process.env.REVERIE_MULTIUSER; else process.env.REVERIE_MULTIUSER = previousMulti;
  }
});
it.each(['false', 'throw'] as const)('same-epoch partial %s becomes sticky unconfirmed consent rather than retry authority', async failure => {
  const session = await start(); const token = transport.envs.at(-1)!.REVERIE_HOOK_GENERATION;
  const {app, post} = await hookHarness(session);
  try {
    await post(token, 'permission_prompt'); const item = approvalInbox.getForSession(session.id)!;
    const original = JSON.stringify(item);
    const writer = vi.spyOn(session, 'writeViaMux').mockImplementation(async data => {
      transport.writes.push(data);
      if (failure === 'throw') throw new Error('synthetic partial I/O failure');
      return false;
    });
    const answer = () => app.inject({method: 'POST', url: `/api/approvals/${encodeURIComponent(item.id)}/answer`, payload: {action: 'approve'}});
    const first = await answer(); expect(first.statusCode).toBe(422); expect(first.json().error).toContain('unconfirmed');
    expect(first.json().error).not.toContain('no answer was sent'); expect(first.json().error).toContain('Do not replay');
    expect(session.admitHookReport(token)).toBe('current'); expect(approvalInbox.providerCurrent(item, session)).toBe(true);
    expect(approvalInbox.getForSession(session.id)).toBe(item); expect(JSON.stringify(item)).toBe(original);
    const held = (await app.inject({method: 'GET', url: '/api/approvals'})).json().data.approvals[0];
    expect(held).toMatchObject({id: item.id, answerState: 'held'}); expect(held.heldReason).toContain('unconfirmed');
    expect((await answer()).statusCode).toBe(409); expect(writer).toHaveBeenCalledOnce(); expect(transport.writes).toEqual(['1']);
    await post(token, 'permission_prompt');
    expect(approvalInbox.getForSession(session.id)).toBe(item);
    expect(approvalInbox.answerStatus(item, session).answerState).toBe('held');
    expect((await answer()).statusCode).toBe(409); expect(writer).toHaveBeenCalledOnce();
    await post(token, 'stop'); await post(token, 'permission_prompt');
    const fresh = approvalInbox.getForSession(session.id)!;
    expect(fresh.id).not.toBe(item.id); expect(approvalInbox.answerStatus(fresh, session).answerState).toBe('current');
  } finally {await app.close();}
});
it('an admin cannot reuse predecessor consent after the same Session object changes owner', async () => {
  const session = await start({owner: 'alice'}); const token = transport.envs.at(-1)!.REVERIE_HOOK_GENERATION;
  const {app, post} = await hookHarness(session, () => ({username: 'root', role: 'admin'}));
  try {
    await post(token, 'permission_prompt'); const item = approvalInbox.getForSession(session.id)!;
    session.owner = 'bob';
    expect(approvalInbox.providerCurrent(item, session)).toBe(false);
    expect(approvalInbox.originalOwner(item)).toEqual({owner: 'alice'});
    const response = await app.inject({method: 'POST', url: `/api/approvals/${encodeURIComponent(item.id)}/answer`, payload: {action: 'approve'}});
    expect(response.statusCode).toBe(409); expect(transport.writes).toHaveLength(0);
    expect((await app.inject({method: 'GET', url: '/api/approvals'})).json().data.approvals[0].answerState).toBe('held');
  } finally {await app.close();}
});

it('failed owned dispatch followed by same-pane attachment stays fenced instead of becoming legacy', async () => {
  const start = await controlledMuxStart();
  vi.mocked(spawnPty).mockImplementationOnce(() => {throw new Error('synthetic viewer attach failed');});
  start.succeed(); await expect(start.starting).rejects.toMatchObject({name: 'ProviderDispatchUnconfirmedError', cause: {message: 'synthetic viewer attach failed'}});
  expect(start.session.admitHookReport(undefined)).toBe('refused'); expect(start.session.admitHookReport(start.token)).toBe('refused');
  await start.session.startInteractive();
  expect(start.mux.createSession).toHaveBeenCalledOnce(); expect(start.mux.respawnPane).not.toHaveBeenCalled();
  expect(start.session.admitHookReport(undefined)).toBe('refused'); expect(start.session.admitHookReport(start.token)).toBe('refused');
  const {app, post} = await hookHarness(start.session); const observe = vi.spyOn(start.session, 'observeProviderHookConversation');
  try {await post(undefined, 'prompt_submitted'); await post(start.token, 'prompt_submitted'); expect(observe).not.toHaveBeenCalled();}
  finally {await app.close();}
});
it.each(['busy', 'authority'] as const)('known pre-effect %s refusal preserves working provider epoch, conversation and parked wait', async reason => {
  const session = await start(); Object.assign(session, {_status: 'idle'});
  const token = transport.envs.at(-1)!.REVERIE_HOOK_GENERATION; const conversation = session.claudeSessionId;
  const respawn = restartTransport(session); const reached = deferred<{envOverrides: Record<string, string>; admitted(): boolean; onProviderDispatch(): void}>();
  const release = deferred<void>(); let authority = true;
  respawn.mockImplementation(async options => {
    reached.resolve(options as never); await release.promise;
    if (!(options as {admitted(): boolean}).admitted()) return null as never;
    await acknowledgeMuxFixture(options); return 999_999_989;
  });
  const {app, post} = await hookHarness(session);
  try {
    const waiting = app.inject({method: 'GET', url: `/api/sessions/${session.id}/wait?until=stop&fresh=1&timeout=2000`});
    await vi.waitFor(() => expect(sessionWaits.signalWaiterCount(session.id)).toBe(1));
    const restarting = session.restartCli(() => authority, () => !session.isBusy()); const options = await reached.promise;
    expect(options.envOverrides.REVERIE_HOOK_GENERATION).not.toBe(token);
    expect(session.admitHookReport(token)).toBe('current'); expect(sessionWaits.signalWaiterCount(session.id)).toBe(1);
    if (reason === 'busy') Object.assign(session, {_status: 'busy'}); else authority = false;
    release.resolve(); expect(await restarting).toBe(false);
    expect(session.admitHookReport(token)).toBe('current'); expect(session.claudeSessionId).toBe(conversation);
    expect(() => options.onProviderDispatch()).toThrow('already settled');
    expect(session.admitHookReport(token)).toBe('current');
    await post(token); expect((await waiting).json().data.wait.signal).toBe('stop');
  } finally {await app.close();}
});

it('keeps the mux permit unavailable until hook listeners return', async () => {
  const session = await start();
  const respawn = restartTransport(session);
  const duringNotification = vi.fn();
  respawn.mockImplementation(async options => {
    const issue = await prepareMuxFixture(options);
    session.once('workspaceHookGenerationChanged', () => {
      duringNotification();
      expect(issue).toThrow('Original provider dispatch receipt was not consumed');
    });
    options.onProviderDispatch?.();
    expect(duringNotification).toHaveBeenCalledOnce();
    issue();
    expect(issue).toThrow('Original mux provider launch was already issued');
    return 999_999_996;
  });
  expect(await session.restartCli()).toBe(true);
  expect(session.providerDispatchHeld).toBe(false);
  expect(respawn).toHaveBeenCalledOnce();
});

it('rejects a successful respawn reply without the original execution receipt', async () => {
  const session = await start();
  const originalPid = session.pid;
  const respawn = restartTransport(session);
  let issue!: () => void;
  respawn.mockImplementation(async options => {
    issue = await prepareMuxFixture(options);
    options.onProviderDispatch?.();
    return 999_999_996;
  });
  await expect(session.restartCli()).rejects.toBeInstanceOf(ProviderDispatchUnconfirmedError);
  expect(session.providerDispatchHeld).toBe(true);
  expect(session.pid).toBe(originalPid);
  expect(issue).toThrow();
  await expect(session.restartCli()).rejects.toBeInstanceOf(ProviderDispatchUnconfirmedError);
  expect(respawn).toHaveBeenCalledOnce();
});

it.each(['null', 'throw'] as const)('holds uncertain dispatched provider without a second launch (%s)', async outcome => {
  const session = await start(); const originalPid = session.pid;
  const respawn = restartTransport(session);
  respawn.mockImplementation(async options => {
    await acknowledgeMuxFixture(options);
    if (outcome === 'throw') throw new Error('synthetic partial command');
    return null as never;
  });
  await expect(session.restartCli()).rejects.toBeInstanceOf(ProviderDispatchUnconfirmedError);
  expect(session.providerDispatchHeld).toBe(true); expect(session.pid).toBe(originalPid);
  const saved = JSON.parse(JSON.stringify(session.toState())); expect(saved.providerDispatchHeld).toBe(true);
  expect(await session.writeViaMux('do not send\r')).toBe(false);
  await expect(session.restartCli()).rejects.toBeInstanceOf(ProviderDispatchUnconfirmedError);
  expect(respawn).toHaveBeenCalledOnce();
  const mode = session.mode;
  expect(() => session.configureRuntime({mode: 'shell', sourceKey: 'local', env: {}})).toThrow(ProviderDispatchUnconfirmedError);
  expect(session.mode).toBe(mode);
  // Public DTO values are deny-only and cannot clear an existing private hold.
  Object.assign(saved, {providerDispatchHeld: false});
  const restore = WebServer.prototype.preparePersistedSessionRestore.call({} as WebServer, session, saved);
  await restore.beforeSpawn();
  expect(session.providerDispatchHeld).toBe(true);
  const restored = new Session({workingDir: workspace, providerDispatchHeld: true}); sessions.push(restored);
  expect(restored.providerDispatchHeld).toBe(true);
  expect(await restored.writeViaMux('do not send\r')).toBe(false);
});

it('concurrent duplicate hook cannot recreate consent while the first physical answer awaits', async () => {
  const session = await start(); const token = transport.envs.at(-1)!.REVERIE_HOOK_GENERATION;
  const {app, post} = await hookHarness(session);
  const attempted = deferred<void>(), complete = deferred<boolean>();
  try {
    await post(token, 'permission_prompt'); const item = approvalInbox.getForSession(session.id)!;
    const writer = vi.spyOn(session, 'writeViaMux').mockImplementation(async data => {
      transport.writes.push(data); attempted.resolve(); return complete.promise;
    });
    const answer = () => app.inject({method: 'POST', url: `/api/approvals/${encodeURIComponent(item.id)}/answer`, payload: {action: 'approve'}});
    const first = answer(); void first.then(() => {}); await attempted.promise;
    expect(approvalInbox.getForSession(session.id)).toBeUndefined();
    await post(token, 'permission_prompt'); expect(approvalInbox.getForSession(session.id)).toBeUndefined();
    expect((await answer()).statusCode).toBe(404);
    complete.resolve(false); expect((await first).statusCode).toBe(422);
    expect(approvalInbox.getForSession(session.id)).toBe(item);
    await post(token, 'permission_prompt'); expect(approvalInbox.getForSession(session.id)).toBe(item);
    expect((await answer()).statusCode).toBe(409); expect(writer).toHaveBeenCalledOnce();
    vi.spyOn(Date, 'now').mockReturnValue(item.createdAt + 24 * 60 * 60 * 1000);
    expect(approvalInbox.listPending()).toContain(item);
  } finally {complete.resolve(false); await app.close();}
});

it.each(['create', 'quick-start'] as const)('HTTP %s retains the exact uncertain Session without cleanup or another launch', async route => {
  const app = Fastify(); await app.register(cookie); const ctx = createMockRouteContext({agentSkillEnabled: false});
  const created: Session[] = [];
  const registered = new Map<string,MuxSession>();
  const mux = {isAvailable: () => true, backend: 'tmux', muxSessionExists: () => true, isPaneDead: () => false,
    getSession: (id:string)=>registered.get(id),
    setAttached: vi.fn(), clearPaneExit: vi.fn(), setHistoryLimit: vi.fn(),
    createSession: vi.fn(async (options: CreateSessionOptions) => {
      await acknowledgeMuxFixture(options);
      const subject: MuxSession = {sessionId:options.sessionId,owner:options.owner,muxName:'synthetic-retained-pane',
        pid:999_999_993,mode:options.mode,workingDir:options.workingDir,createdAt:Date.now(),attached:false,
        remote:options.remote,docker:options.docker};
      registered.set(subject.sessionId,subject);return subject;
    })};
  Object.assign(ctx, {mux});
  ctx.setupSessionListeners.mockImplementation(async value => {
    const session = value as unknown as Session; created.push(session); sessions.push(session);
    session.on('error', () => {});
    // Ordinary create does not launch itself. Its listener boundary is forced
    // through the same real owned start solely to exercise its error catch.
    if (route === 'create') await session.startInteractive();
  });
  vi.mocked(spawnPty).mockImplementationOnce(() => {throw new Error('synthetic attachment failure after provider dispatch');});
  registerSessionRoutes(app, ctx as never, {verifiedOwner: trustedFixtureOwner});
  installResponseEnvelope(app); installRouteErrorHandler(app); await app.ready();
  const caseName = 'synthetic-held-' + route;
  try {
    const response = await app.inject({method: 'POST', url: route === 'create' ? '/api/sessions' : '/api/quick-start',
      payload: route === 'create' ? {workingDir: workspace, mode: 'claude'} : {caseName, mode: 'claude'}});
    expect(response.statusCode, response.body).toBe(409);
    const held = created[0]; expect(held).toBeInstanceOf(Session);
    expect(response.json()).toMatchObject({recoveryRequired: true, sessionId: held.id, replacementClaim: 'not-applicable'});
    expect(response.json().reconciliation).toContain('not implemented');
    expect(ctx.sessions.get(held.id)).toBe(held); expect(held.providerDispatchHeld).toBe(true);
    expect((held as unknown as {_muxSession: {pid: number}})._muxSession).toMatchObject({pid: 999_999_993});
    expect(ctx.cleanupSession).not.toHaveBeenCalled(); expect(mux.createSession).toHaveBeenCalledOnce();
    expect(ctx.persistSessionStateNow).toHaveBeenCalledWith(held);
    const input = await app.inject({method: 'POST', url: `/api/sessions/${held.id}/input`, payload: {input: 'do not send'}});
    expect(input.statusCode).toBe(409); expect(input.json().error).toContain('unconfirmed');
    const spawns = vi.mocked(spawnPty).mock.calls.length;
    const run = await app.inject({method: 'POST', url: `/api/sessions/${held.id}/run`, payload: {prompt: 'do not launch'}});
    expect(run.statusCode).toBe(409); expect(run.json().error).toContain('unconfirmed');
    await expect(held.runPrompt('do not launch')).rejects.toBeInstanceOf(ProviderDispatchUnconfirmedError);
    expect(vi.mocked(spawnPty)).toHaveBeenCalledTimes(spawns);
    expect(ctx.broadcast.mock.calls.some(([event]) => event === 'session:running')).toBe(false);
    await expect(held.restartCli()).rejects.toBeInstanceOf(ProviderDispatchUnconfirmedError);
    expect(mux.createSession).toHaveBeenCalledOnce();
  } finally {await app.close(); if (route === 'quick-start') await rm(join(CASES_DIR, caseName), {recursive: true, force: true});}
});

it('restored uncertain legacy metadata cannot admit reports or consent but still permits read-only attachment', async () => {
  const mux = {isAvailable: () => true, backend: 'tmux', muxSessionExists: () => true, isPaneDead: () => false,
    setAttached: vi.fn(), createSession: vi.fn(), respawnPane: vi.fn()};
  const session = new Session({workingDir: workspace, providerDispatchHeld: true, useMux: true, mux: mux as never,
    muxSession: {sessionId: 'synthetic-held-restore', muxName: 'synthetic-existing-pane', pid: 999_999_990} as never});
  sessions.push(session);
  expect(session.admitHookReport(undefined)).toBe('refused'); expect(session.captureApprovalProviderLease()).toBeUndefined();
  const {app, ctx, post} = await hookHarness(session);
  const observe = vi.spyOn(session, 'observeProviderHookConversation');
  try {
    await post(undefined, 'permission_prompt'); await post(undefined, 'prompt_submitted');
    expect(approvalInbox.getForSession(session.id)).toBeUndefined(); expect(observe).not.toHaveBeenCalled();
    expect(ctx.broadcast).not.toHaveBeenCalled();
    await session.startInteractive();
    expect(session.providerDispatchHeld).toBe(true); expect(session.pid).toBe(999_999_997);
    expect(mux.createSession).not.toHaveBeenCalled(); expect(mux.respawnPane).not.toHaveBeenCalled();
    expect(session.admitHookReport(undefined)).toBe('refused'); expect(session.captureApprovalProviderLease()).toBeUndefined();
  } finally {await app.close();}
});
it.each(['create', 'quick-start'] as const)('EID-bound HTTP %s retains the original replacement claim after unknown launch', async route => {
  const app = Fastify(); await app.register(cookie); const ctx = createMockRouteContext({agentSkillEnabled: false});
  const store = new CompanyStore(join(workspace, 'synthetic-company.json')); await store.init();
  const rooms = new ChatroomStore();
  const company = new CompanyService(store, {getSession: id => ctx.sessions.get(id), chatrooms: {
    rooms: () => rooms.list(), room: id => rooms.get(id),
    addMember: (id, sid, options) => rooms.addMember(id, sid, options).member},
    research: {start: vi.fn(), inspect: vi.fn(), stop: vi.fn()}} as never);
  const employee = await company.hire({name: 'Synthetic Engineer', icon: '🔬', position: 'Engineer', expertise: ['testing'],
    sessionId: 'test-session-1', researchEnabled: false} as never);
  await company.setDesiredRunning('test-session-1', false);
  const complete = vi.spyOn(company, 'completeSpawn');
  const reached = deferred<void>(), finish = deferred<void>();
  const mux = {isAvailable: () => true, backend: 'tmux', muxSessionExists: () => true, isPaneDead: () => false,
    setAttached: vi.fn(), clearPaneExit: vi.fn(), setHistoryLimit: vi.fn(),
    createSession: vi.fn(async (options: CreateSessionOptions) => {
      await acknowledgeMuxFixture(options); reached.resolve(); await finish.promise;
      return {sessionId: options.sessionId, muxName: 'synthetic-employee-pane', pid: 999_999_989};})};
  Object.assign(ctx, {mux});
  const created: Session[] = [];
  ctx.setupSessionListeners.mockImplementation(async value => {
    const session = value as unknown as Session; created.push(session); sessions.push(session);
    if (route === 'create') await session.startInteractive();
  });
  vi.mocked(spawnPty).mockImplementationOnce(() => {throw new Error('synthetic attach failure after launch');});
  registerSessionRoutes(app, ctx as never, {company, verifiedOwner: trustedFixtureOwner});
  installResponseEnvelope(app); installRouteErrorHandler(app); await app.ready();
  const caseName = 'synthetic-employee-held-' + route;
  const request = () => app.inject({method: 'POST', url: route === 'create' ? '/api/sessions' : '/api/quick-start',
    payload: {employeeId: employee.id, mode: 'claude', ...(route === 'create' ? {workingDir: workspace} : {caseName})}});
  try {
    const pending = request(); void pending.then(() => {}); await reached.promise;
    vi.spyOn(Date, 'now').mockReturnValue(Date.now() + 121_000);
    const during = await request(); expect(during.statusCode).toBe(409);
    expect(during.json().error).toContain('already being replaced');
    expect(mux.createSession).toHaveBeenCalledOnce(); expect(ctx.cleanupSession).not.toHaveBeenCalled();
    finish.resolve(); const first = await pending; expect(first.statusCode, first.body).toBe(409);
    const held = created[0]; expect(first.json()).toMatchObject({recoveryRequired: true, replacementClaim: 'held', employeeId: employee.id,
      sessionId: held.id, replacesSessionId: 'test-session-1'});
    const binding = store.snapshot().employees.find(row => row.id === employee.id)!;
    expect(binding.sessionId).toBe('test-session-1'); expect(held.providerDispatchHeld).toBe(true);
    const second = await request(); expect(second.statusCode).toBe(409); expect(second.json().error).toContain('already being replaced');
    expect(store.snapshot().employees.find(row => row.id === employee.id)).toEqual(binding);
    expect(complete).not.toHaveBeenCalled(); expect(ctx.cleanupSession).not.toHaveBeenCalled();
    expect(ctx.sessions.get(held.id)).toBe(held); expect(mux.createSession).toHaveBeenCalledOnce(); expect(created).toHaveLength(1);
  } finally {finish.resolve(); await app.close(); if (route === 'quick-start') await rm(join(CASES_DIR, caseName), {recursive: true, force: true});}
});

it('positive initial adapter result without physical dispatch proof is held and never treated as prepared', async () => {
  const mux = {isAvailable: () => true, backend: 'tmux', muxSessionExists: () => true, isPaneDead: () => false,
    setAttached: vi.fn(), createSession: vi.fn(async (options: {sessionId: string}) =>
      ({sessionId: options.sessionId, muxName: 'synthetic-unproved-pane', pid: 999_999_988})), respawnPane: vi.fn()};
  const proof = await prepareWorkspaceHooks(workspace, 'install', {scaffold: false, enabled: async () => true});
  const session = new Session({workingDir: workspace, workspaceHookPreparation: proof, useMux: true, mux: mux as never});
  sessions.push(session);
  await expect(session.startInteractive()).rejects.toBeInstanceOf(ProviderDispatchUnconfirmedError);
  expect(session.providerDispatchHeld).toBe(true); expect(session.workspaceHookConfiguration).toBe('unknown');
  expect(session.admitHookReport(undefined)).toBe('refused'); expect(session.captureApprovalProviderLease()).toBeUndefined();
  expect(await session.writeViaMux('do not send\r')).toBe(false);
  expect(mux.createSession).toHaveBeenCalledOnce(); expect(mux.respawnPane).not.toHaveBeenCalled();
});

it('owner-held archived remote recovery does not invoke a multiplexer', async () => {
  const respawn = vi.fn();
  const mux = {isAvailable: () => true, backend: 'tmux', muxSessionExists: () => true, getSession: () => undefined, respawnPane: respawn};
  const session = new Session({workingDir: workspace, providerDispatchHeld: true, useMux: true, mux: mux as never,
    remote: {hostId: 'synthetic-remote', label: 'Synthetic remote', host: '192.0.2.1', owned: true},
    muxSession: {sessionId: 'synthetic-remote-session', muxName: 'synthetic-remote-pane', pid: 999_999_987} as never});
  sessions.push(session);
  await expect(session.restartCli()).rejects.toBeInstanceOf(ProviderDispatchUnconfirmedError);
  await expect(session.startInteractive()).rejects.toThrow('Remote SSH sessions are retired');
  expect(respawn).not.toHaveBeenCalled();
  expect(session.providerDispatchHeld).toBe(true); expect(session.captureApprovalProviderLease()).toBeUndefined();
});

it.each((['interactive', 'shell', 'restart', 'run'] as const).flatMap(action => [true, false].map(exists => ({action, exists}))))('restored held $action entry preserves original metadata (mux exists=$exists)', async ({action, exists}) => {
  const mux = {isAvailable: () => true, backend: 'tmux', muxSessionExists: () => exists, isPaneDead: () => true,
    setAttached: vi.fn(), createSession: vi.fn(), respawnPane: vi.fn()};
  const session = new Session({workingDir: workspace, providerDispatchHeld: true, useMux: true, mux: mux as never,
    muxSession: {sessionId: 'synthetic-denied-' + action, muxName: 'synthetic-denied-pane', pid: 999_999_986} as never});
  sessions.push(session); const count = vi.mocked(spawnPty).mock.calls.length;
  const result = action === 'interactive' ? session.startInteractive() : action === 'shell' ? session.startShell()
    : action === 'restart' ? session.restartCli() : session.runPrompt('do not launch');
  await expect(result).rejects.toBeInstanceOf(ProviderDispatchUnconfirmedError);
  expect(mux.createSession).not.toHaveBeenCalled(); expect(mux.respawnPane).not.toHaveBeenCalled();
  expect(vi.mocked(spawnPty)).toHaveBeenCalledTimes(count); expect(session.providerDispatchHeld).toBe(true);
  expect((session as unknown as {_muxSession: {pid: number}})._muxSession).toMatchObject({pid: 999_999_986});
});

it('held attachment preserves the original subject when consecutive mux observations disagree', async () => {
  let observations = 0;
  const original = {sessionId: 'synthetic-changing-observation', muxName: 'synthetic-original-pane', pid: 999_999_984};
  const mux = {isAvailable: () => true, backend: 'tmux', muxSessionExists: vi.fn(() => ++observations === 1),
    getSession: () => original, isPaneDead: () => false, setAttached: vi.fn(), createSession: vi.fn(), respawnPane: vi.fn()};
  const session = new Session({id: original.sessionId, workingDir: workspace, providerDispatchHeld: true, useMux: true,
    mux: mux as never, muxSession: original as never, publicationStore: new StateStore(join(workspace, 'state.json'))});
  sessions.push(session);
  await expect(session.startInteractive()).rejects.toBeInstanceOf(ProviderDispatchUnconfirmedError);
  expect(mux.muxSessionExists).toHaveBeenCalledTimes(2);
  expect((session as unknown as {_muxSession: object})._muxSession).toBe(original);
  expect(mux.createSession).not.toHaveBeenCalled(); expect(mux.respawnPane).not.toHaveBeenCalled();
  expect(spawnPty).not.toHaveBeenCalled();
});
