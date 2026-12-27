/** Real owner policy, company permissions, private migration scopes and normal session handlers. */
import { afterAll, beforeAll, describe, expect, it, vi } from 'vitest';
import { mkdtemp, mkdir, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { delimiter, join } from 'node:path';
import { execFile } from 'node:child_process';
import { promisify } from 'node:util';
import { WebServer } from '../src/web/server.js';
import { Session } from '../src/session.js';
import type { CompanyEmployee } from '../src/company-types.js';
import { dataPath } from '../src/config/instance.js';
import { OwnerAuthStore } from '../src/owner-auth/store.js';
import { OwnerAuthService } from '../src/owner-auth/service.js';
import { addSubscriptionProfile } from '../src/subscription-profiles.js';
import { PlanRequestCapabilities } from '../src/plan-request-capability.js';
import { getCli } from '../src/config/cli-registry/registry.js';
import { resolveCodexBinaryPath } from '../src/utils/codex-cli-resolver.js';
import { startBehindFront, throughFront } from './helpers/front.js';
vi.mock('../src/utils/codex-cli-resolver.js', async (importOriginal) => ({
  ...(await importOriginal<typeof import('../src/utils/codex-cli-resolver.js')>()),
  resolveCodexBinaryPath: vi.fn(),
}));
vi.mock('../src/utils/cli-launcher.js', async (importOriginal) => ({
  ...(await importOriginal<typeof import('../src/utils/cli-launcher.js')>()),
  resolveCliLaunchError: async () => undefined,
}));
vi.mock('../src/plan-move-processes.js', () => ({
  capturePlanProcesses: async () => [{ pid: 12345, start: 'fixture' }],
  survivingPlanProcesses: async () => [],
}));

async function fixtureAccount(path: string, provider: 'claude' | 'codex'): Promise<void> {
  await mkdir(path, { mode: 0o700 });
  await writeFile(join(path, provider === 'claude' ? '.credentials.json' : 'auth.json'), '{"fixture":true}', { mode: 0o600 });
}

async function fixtureProviders(root: string): Promise<void> {
  const bin = join(root, 'bin');
  await mkdir(bin, { mode: 0o700 });
  const mock = `#!${process.execPath}\n` + String.raw`
const { readFileSync } = require('node:fs');
const { basename, join } = require('node:path');
const args = process.argv.slice(2).join(' ');
if (args === '--version') {
  console.log('2.1.379');
} else {
  const claude = basename(process.argv[1]) === 'claude';
  if (args !== (claude ? 'auth status --json' : 'login status')) process.exit(2);
  const path = process.env[claude ? 'CLAUDE_CONFIG_DIR' : 'CODEX_HOME'];
  const file = claude ? '.credentials.json' : 'auth.json';
  if (!JSON.parse(readFileSync(join(path, file), 'utf8')).fixture) process.exit(1);
  console.log(claude
    ? JSON.stringify({ loggedIn: true, apiProvider: 'firstParty', authMethod: 'claude.ai' })
    : 'Logged in using ChatGPT');
}
`;
  await Promise.all(['codex', 'claude'].map((cli) => writeFile(join(bin, cli), mock, { mode: 0o700 })));
  vi.stubEnv('PATH', [bin, process.env.PATH].join(delimiter));
  vi.mocked(resolveCodexBinaryPath).mockReturnValue(join(bin, 'codex'));
}

describe('agent-requested cross-provider migration in enforce mode', () => {
  let server: any,
    app: any,
    directory: string,
    cookie: string,
    source: string,
    manager: string,
    employee: any,
    managerEmployee: any,
    destination: string,
    originAccount: string;
  let afterSourceCleanup: ((id: string) => Promise<void>) | undefined;
  const headers = { host: 'localhost', origin: 'http://localhost' },
    password = 'fixture-violet-saturn-kettle-82-Z';
  const owner = (method: string, url: string, payload?: any) =>
    app.inject({ method, url, headers: { ...headers, cookie }, payload });
  const agent = (id: string, url: string, payload?: any) =>
    app.inject({ method: 'POST', url, headers: { 'x-reverie-parent-session': id }, payload });
  beforeAll(async () => {
    directory = await mkdtemp(join(tmpdir(), 'agent-plan-server-'));
    await fixtureProviders(directory);
    const auth = new OwnerAuthService({
      store: new OwnerAuthStore(dataPath('owner-auth.json')),
      auditFile: dataPath('owner-auth-audit.jsonl'),
      setupEnabled: true,
    });
    await auth.setup('fixture-owner', password, password, '127.0.0.1');
    vi.spyOn(Session.prototype, 'pid', 'get').mockReturnValue(12345);
    vi.spyOn(Session.prototype, 'muxName', 'get').mockReturnValue('fixture-pane');
    vi.spyOn(Session.prototype, 'terminalBuffer', 'get').mockImplementation(function (this: Session) {
      return getCli(this.mode)!.capabilities.composerReadyMark!;
    });
    vi.spyOn(Session.prototype, 'isWorking', 'get').mockReturnValue(false);
    vi.spyOn(Session.prototype, 'startInteractive').mockImplementation(async function (this: Session) {
      if (this.parentSessionId === source) expect(server.sessions.has(source)).toBe(false);
    });
    vi.spyOn(Session.prototype, 'writeViaMux').mockImplementation(async (_text, options) => {
      options?.onOutcome?.('submitted');
      return true;
    });
    server = new WebServer(0, false, true, '127.0.0.1');
    await startBehindFront(server);
    app = server.app;
    server.mux.isPaneDead = () => false;
    vi.spyOn(server.mux, 'capturePaneText').mockReturnValue('? for shortcuts shift+tab');
    vi.spyOn(server, 'cleanupSession').mockImplementation(async (id: any) => {
      await server.companyService.setDesiredRunning(id, false);
      server.sessions.delete(id);
      await afterSourceCleanup?.(id);
    });
    const login = await throughFront(server, {
      method: 'POST',
      url: '/api/owner/login',
      headers,
      payload: { username: 'fixture-owner', password },
    });
    cookie = 'reverie_owner=' + login.cookies.find((item: any) => item.name === 'reverie_owner').value;
    await fixtureAccount(join(directory, 'first'), 'codex');
    await fixtureAccount(join(directory, 'second'), 'claude');
    const first = await addSubscriptionProfile({
      label: 'Fixture Codex',
      provider: 'openai',
      configDir: join(directory, 'first'),
    });
    originAccount = first.id;
    destination = (
      await addSubscriptionProfile({
        label: 'Fixture Claude',
        provider: 'anthropic',
        configDir: join(directory, 'second'),
      })
    ).id;
    // Quota projections stay deterministic while the native destination check
    // pins the synthetic account and reads the provider CLI's status.
    vi.spyOn(server.planService, 'rows').mockResolvedValue({
      accounts: [{id: first.id, signedIn: true}, {id: destination, signedIn: true}], catalogue: [],
    });
    const create = async (name: string) => {
      const response = await owner('POST', '/api/sessions', {
        workingDir: directory,
        mode: 'codex',
        name,
        subscriptionProfileId: first.id,
      });
      expect(response.statusCode, response.body).toBe(200);
      const id = response.json().data.session.id;
      const hire = await owner('POST', '/api/company/employees', {
        sessionId: id,
        name,
        position: 'CTO',
        icon: 'T',
        expertise: ['testing'],
      });
      expect(hire.statusCode).toBe(200);
      return hire.json().data.employee;
    };
    employee = await create('Fixture Expert');
    source = employee.sessionId;
    managerEmployee = await create('Fixture Manager');
    manager = managerEmployee.sessionId;
  }, 30000);
  afterAll(async () => {
    await server?.stop();
    vi.restoreAllMocks();
    vi.unstubAllEnvs();
    await rm(directory, { recursive: true, force: true });
  });

  it('requires an explicit grant, permits a CTO request over HTTP, and lets only the affected expert approve', async () => {
    const input = { id: 'fixture-agent-move', employeeId: employee.id, sessionId: source, toAccount: destination };
    expect((await agent(manager, '/api/plans/agent-requests', input)).statusCode).toBe(403);
    expect(
      (await owner('PUT', `/api/company/employees/${managerEmployee.id}`, { permissions: { managePlans: true } }))
        .statusCode
    ).toBe(200);
    expect((await agent(manager, '/api/sessions', { workingDir: directory, mode: 'claude' })).statusCode).toBe(403);
    const { stdout } = await promisify(execFile)('curl', [
      '--silent',
      '--show-error',
      '--max-time',
      '10',
      '--header',
      'Content-Type: application/json',
      '--header',
      `x-reverie-parent-session: ${manager}`,
      '--data',
      JSON.stringify(input),
      '--write-out',
      '\n%{http_code}',
      `http://127.0.0.1:${server.boundPort}/api/plans/agent-requests`,
    ]);
    const split = stdout.lastIndexOf('\n');
    expect(Number(stdout.slice(split + 1))).toBe(202);
    expect(JSON.parse(stdout.slice(0, split)).data).toMatchObject({
      phase: 'pending',
      targetMode: 'claude',
      requestedBy: manager,
    });
    expect(server.sessions.size).toBe(2);
    const { nonce } = await new PlanRequestCapabilities().read(source, input.id);
    expect((await agent(manager, `/api/plans/requests/${input.id}/credential`)).statusCode).toBe(403);
    const privateCredential = await agent(source, `/api/plans/requests/${input.id}/credential`);
    expect(privateCredential.statusCode).toBe(403);
    expect(privateCredential.body).not.toContain(nonce);
    expect(privateCredential.json().data).toBeUndefined();
    expect(
      (await agent(manager, `/api/plans/requests/${input.id}/approve`, { nonce, handoff: 'Continue fixture review.' }))
        .statusCode
    ).toBe(403);
    expect(
      (await agent(source, `/api/plans/requests/${input.id}/approve`, { nonce, handoff: 'Continue fixture review.' }))
        .statusCode
    ).toBe(202);
    let record: any;
    for (let attempt = 0; attempt < 100; attempt++) {
      record = (await owner('POST', `/api/plans/requests/${input.id}/status`)).json().data;
      if (['completed', 'failed', 'recovery-required'].includes(record.phase)) break;
      await new Promise((resolve) => setTimeout(resolve, 20));
    }
    expect(record, JSON.stringify(record)).toMatchObject({ phase: 'completed', newSession: expect.any(String) });
    expect(server.sessions.has(source)).toBe(false);
    const replacement = server.sessions.get(record.newSession);
    expect(replacement.mode).toBe('claude');
    expect(replacement.toState().subscriptionProfile.id).toBe(destination);
    expect(replacement.parentSessionId).toBe(source);
    expect(server.companyService.view().employees.find((item: any) => item.id === employee.id).sessionId).toBe(
      replacement.id
    );
    expect((await agent(manager, '/api/sessions', { workingDir: directory, mode: 'claude' })).statusCode).toBe(403);
    expect((await agent(manager, `/api/plans/agent-requests/${input.id}/status`)).json().data.phase).toBe('completed');
    // A queued self-move also loses its authority immediately when the owner revokes the grant.
    const second = { ...input, id: 'revoked-request', employeeId: managerEmployee.id, sessionId: manager };
    expect((await agent(manager, '/api/plans/agent-requests', second)).statusCode).toBe(202);
    const credential = await new PlanRequestCapabilities().read(manager, second.id);
    await owner('PUT', `/api/company/employees/${managerEmployee.id}`, { permissions: { managePlans: false } });
    expect(
      (
        await agent(manager, `/api/plans/requests/${second.id}/approve`, {
          nonce: credential.nonce,
          handoff: 'Not authorized.',
        })
      ).statusCode
    ).toBe(403);
    expect(server.sessions.size).toBe(2);
    await owner('POST', `/api/plans/requests/${second.id}/cancel`);
  });

  it('executes an approved Claude account move when optional launch policy is absent', async () => {
    await fixtureAccount(join(directory, 'third'), 'claude');
    const target = await addSubscriptionProfile({ label: 'Fixture destination Claude', provider: 'anthropic',
      configDir: join(directory, 'third') });
    vi.mocked(server.planService.rows).mockResolvedValue({ accounts: [
      { id: originAccount, signedIn: true }, { id: destination, signedIn: true }, { id: target.id, signedIn: true },
    ], catalogue: [] });
    const created = await owner('POST', '/api/sessions', {
      workingDir: directory, mode: 'claude', name: 'Optional policy fixture', subscriptionProfileId: destination,
    });
    expect(created.statusCode, created.body).toBe(200);
    const old = created.json().data.session.id;
    expect(server.sessions.get(old).toState()).toMatchObject({ model: undefined, effort: undefined, advisorModel: undefined });
    const hired = await owner('POST', '/api/company/employees', {
      sessionId: old, name: 'Optional policy fixture', position: 'Developer', icon: 'T', expertise: ['testing'],
    });
    expect(hired.statusCode, hired.body).toBe(200);
    const person = hired.json().data.employee;
    expect((await owner('PUT', `/api/company/employees/${managerEmployee.id}`, {
      permissions: { managePlans: true },
    })).statusCode).toBe(200);
    const input = { id: 'claude-account-optional-policy', employeeId: person.id, sessionId: old, toAccount: target.id };
    expect((await agent(manager, '/api/plans/agent-requests', input)).statusCode).toBe(202);
    const { nonce } = await new PlanRequestCapabilities().read(old, input.id);
    expect((await agent(old, `/api/plans/requests/${input.id}/approve`, { nonce, handoff: 'Continue the synthetic checkpoint.' })).statusCode).toBe(202);
    let record: any;
    for (let n = 0; n < 100; n++) {
      record = (await owner('POST', `/api/plans/requests/${input.id}/status`)).json().data;
      if (['completed', 'failed', 'recovery-required'].includes(record.phase)) break;
      await new Promise(resolve => setTimeout(resolve, 20));
    }
    expect(record, JSON.stringify(record)).toMatchObject({ phase: 'completed', newSession: expect.any(String) });
    expect(server.sessions.has(old)).toBe(false);
    const replacement = server.sessions.get(record.newSession);
    expect(replacement.toState()).toMatchObject({ mode: 'claude', subscriptionProfile: { id: target.id },
      model: undefined, effort: undefined, advisorModel: undefined });
    expect(replacement.parentSessionId).toBe(old);
    expect(server.companyService.view().employees.find((e: any) => e.id === person.id).sessionId).toBe(replacement.id);
    expect((await agent(manager, '/api/sessions', { workingDir: directory, mode: 'claude' })).statusCode).toBe(403);
  });

  it.each(['codex', 'claude'] as const)('executes a same-account %s self refresh through real HTTP approval and normal replacement handlers', async mode => {
    const selectedAccount = mode === 'codex' ? originAccount : destination;
    const created = await owner('POST', '/api/sessions', {
      workingDir: directory, mode, name: 'Refresh fixture ' + mode, subscriptionProfileId: selectedAccount,
      ...(mode === 'codex' ? { codexConfig: { model: 'gpt-5.4', reasoningEffort: 'xhigh', dangerouslyBypassApprovals: false } }
        : { model: 'sonnet', effort: 'high', advisorModel: 'opus' }),
    });
    expect(created.statusCode, created.body).toBe(200);
    const old = created.json().data.session.id;
    const oldPermission = server.sessions.get(old).claudeMode;
    const oldAllowedTools = server.sessions.get(old).allowedTools;
    const hired = await owner('POST', '/api/company/employees', {
      sessionId: old, name: 'Refresh fixture ' + mode, position: 'Developer', icon: 'T', expertise: ['testing'],
    });
    const person = hired.json().data.employee;
    await owner('PUT', `/api/company/employees/${person.id}`, { permissions: { moveOwnPlan: true } });
    const input = { id: 'same-account-refresh-' + mode, employeeId: person.id, sessionId: old, toAccount: selectedAccount };
    expect((await agent(old, '/api/plans/agent-requests', input)).statusCode).toBe(409);
    const request = await agent(old, '/api/plans/agent-requests', { ...input, purpose: 'runtime-refresh' });
    expect(request.statusCode, request.body).toBe(202);
    expect(request.json().data).toMatchObject({ purpose: 'runtime-refresh', fromAccount: selectedAccount, toAccount: selectedAccount });
    const { nonce } = await new PlanRequestCapabilities().read(old, input.id);
    expect((await agent(old, `/api/plans/requests/${input.id}/approve`, { nonce, handoff: 'Continue the bounded fixture with a fresh provider thread.' })).statusCode).toBe(202);
    let record: any;
    for (let n = 0; n < 100; n++) {
      record = (await owner('POST', `/api/plans/requests/${input.id}/status`)).json().data;
      if (['completed', 'failed', 'recovery-required'].includes(record.phase)) break;
      await new Promise(resolve => setTimeout(resolve, 20));
    }
    expect(record, JSON.stringify(record)).toMatchObject({ phase: 'completed', purpose: 'runtime-refresh', newSession: expect.any(String) });
    expect(record.newSession).not.toBe(old);
    expect(server.sessions.has(old)).toBe(false);
    const replacement = server.sessions.get(record.newSession);
    expect(replacement.toState()).toMatchObject({ workingDir: directory, mode, subscriptionProfile: { id: selectedAccount },
      ...(mode === 'codex' ? { codexConfig: { model: 'gpt-5.4', reasoningEffort: 'xhigh', dangerouslyBypassApprovals: false } }
        : { model: 'sonnet', effort: 'high', advisorModel: 'opus' }) });
    expect(replacement.claudeMode).toBe(oldPermission);
    expect(replacement.allowedTools).toBe(oldAllowedTools);
    expect(replacement.toState().codexConfig?.resumeSessionId).toBeUndefined();
    expect(replacement.toState().resumeSessionId).toBeUndefined();
    expect(server.companyService.view().employees.find((e: any) => e.id === person.id)).toMatchObject({
      sessionId: record.newSession, desiredRunning: true, permissions: { moveOwnPlan: true },
    });
    expect((await agent(record.newSession, '/api/sessions', { workingDir: directory, mode: 'codex' })).statusCode).toBe(403);
  });

  it.each(['grant', 'owner-stop', 'vacation', 'vacation-stop-refused'] as const)('refuses fresh %s after intentional source deletion before any target start', async change => {
    const created = await owner('POST', '/api/sessions', { workingDir: directory, mode: 'codex', name: 'Boundary ' + change, subscriptionProfileId: originAccount });
    expect(created.statusCode).toBe(200);
    const id = created.json().data.session.id;
    const hired = await owner('POST', '/api/company/employees', { sessionId: id, name: 'Boundary ' + change, position: 'Developer', icon: 'T', expertise: ['testing'] });
    expect(hired.statusCode).toBe(200);
    const subject: CompanyEmployee = hired.json().data.employee;
    const currentEmployee = (): CompanyEmployee => {
      const employees: CompanyEmployee[] = server.companyService.view().employees;
      const current = employees.find(item => item.id === subject.id);
      if (!current) throw new Error('The migrating employee disappeared');
      return current;
    };
    const input = { id: 'revoked-after-stop-' + change, employeeId: subject.id, sessionId: id, toAccount: destination };
    expect((await owner('PUT', `/api/company/employees/${subject.id}`, { permissions: { moveOwnPlan: true } })).statusCode).toBe(200);
    expect((await agent(id, '/api/plans/agent-requests', input)).statusCode).toBe(202);
    const { nonce } = await new PlanRequestCapabilities().read(id, input.id);
    const starts = vi.mocked(Session.prototype.startInteractive).mock.calls.length;
    let revoked = false;
    afterSourceCleanup = async removed => {
      if (removed !== id) return;
      expect(server.sessions.has(id)).toBe(false);
      if (change === 'owner-stop') {
        // Exercise the same durable service write used by owner cleanup/Stop All,
        // while leaving the candidate object present to isolate the intent gate.
        for (const row of server.companyService.view().employees)
          await server.companyService.setDesiredRunning(row.sessionId, false);
        // A late state-persistence observation must never undo the owner's stop.
        const candidateId = currentEmployee().sessionId;
        server._persistSessionStateNow(server.sessions.get(candidateId));
        await server.companyService.store.update(() => {});
      } else if (change === 'grant') {
        const response = await owner('PUT', `/api/company/employees/${subject.id}`, { permissions: { moveOwnPlan: false } });
        expect(response.statusCode, response.body).toBe(200);
      } else {
        const binding = currentEmployee();
        const candidate: Session = server.sessions.get(binding.sessionId);
        expect(candidate.id).not.toBe(id);
        const stop = vi.spyOn(candidate, 'captureCleanupStop');
        if (change === 'vacation-stop-refused') {
          stop.mockImplementationOnce(() => { throw new Error('Synthetic stop refusal'); });
        }
        try {
          const response = await owner('POST', `/api/company/employees/${subject.id}/vacation`, { enabled: true });
          expect(stop).toHaveBeenCalledOnce();
          if (change === 'vacation-stop-refused') {
            expect(response.statusCode, response.body).toBe(409);
            expect(response.json().error).toContain('The out-of-office setting was kept');
            expect(server.sessions.get(binding.sessionId)).toBe(candidate);
          } else {
            expect(response.statusCode, response.body).toBe(200);
            expect(response.json().data.employee).toMatchObject({ onVacation: true, desiredRunning: false });
            expect(server.sessions.has(binding.sessionId)).toBe(false);
          }
        } finally { stop.mockRestore(); }
        expect(currentEmployee()).toMatchObject({ onVacation: true, desiredRunning: false });
      }
      revoked = true;
    };
    try {
      expect((await agent(id, `/api/plans/requests/${input.id}/approve`, { nonce, handoff: 'This must not launch after revocation.' })).statusCode).toBe(202);
      let record: any;
      for (let attempt = 0; attempt < 100; attempt++) {
        record = (await owner('POST', `/api/plans/requests/${input.id}/status`)).json().data;
        if (['completed', 'failed', 'recovery-required'].includes(record.phase)) break;
        await new Promise(resolve => setTimeout(resolve, 20));
      }
      expect(revoked, JSON.stringify(record)).toBe(true);
      expect(record).toMatchObject({ phase: 'recovery-required', newSession: expect.any(String) });
      expect(server.sessions.has(id)).toBe(false);
      expect(server.sessions.has(record.newSession)).toBe(false);
      expect(vi.mocked(Session.prototype.startInteractive).mock.calls.length).toBe(starts);
      expect(currentEmployee()).toMatchObject({
        sessionId: record.newSession, desiredRunning: false,
        ...(change === 'grant' ? { permissions: { moveOwnPlan: false } } : change.startsWith('vacation') ? { onVacation: true } : {}),
      });
    } finally { afterSourceCleanup = undefined; }
  });
});
