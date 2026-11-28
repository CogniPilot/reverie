/** An agent whose reverie client lacks a command is told the route form and can still call that route. */
import { describe, expect, it } from 'vitest';
import { Command } from 'commander';
import { agentApi, explainMissingCommands, ROUTE_HINT } from '../src/cli-agent-api.js';
import { registerAgentCommands, type AgentDeps, type ApiResponse, type RequestOptions } from '../src/cli-agent.js';
import { escalationBrief, type SupervisorEscalation } from '../src/supervisor-escalation-policy.js';
import { AGENT_EXIT as EXIT } from '../src/agent-exit-codes.js';

const ESCALATION = '11111111-1111-4111-8111-111111111111';

function fixture(answer: ApiResponse | Error = { status: 200, text: '', json: { success: true, data: { ok: 1 } } }) {
  const calls: RequestOptions[] = [],
    out: string[] = [],
    err: string[] = [];
  const deps: AgentDeps = {
    ctx: { apiUrl: 'http://office.test:3000', selfId: 's', workerIdentity: 'token' },
    request: async (_ctx, options) => {
      calls.push(options);
      if (answer instanceof Error) throw answer;
      return answer;
    },
    io: { out: (line) => out.push(line), err: (line) => err.push(line) },
    json: true,
  };
  return { deps, calls, out, err };
}

describe('reverie agent api', () => {
  it('calls one office route with the laptop credential and prints what it answered', async () => {
    const f = fixture();
    expect(
      await agentApi(f.deps, { method: 'post', route: `/api/company/escalations/${ESCALATION}/rebuild`, data: '{}' })
    ).toBe(EXIT.ok);
    expect(f.calls).toEqual([
      {
        method: 'POST',
        path: `/api/company/escalations/${ESCALATION}/rebuild`,
        body: {},
        timeoutMs: expect.any(Number),
      },
    ]);
    expect(f.calls[0]!.timeoutMs).toBeGreaterThanOrEqual(90_000);
    expect(JSON.parse(f.out[0]!)).toEqual({ success: true, data: { ok: 1 } });
    const g = fixture();
    expect(await agentApi(g.deps, { method: 'GET', route: '/api/company/escalations/x?view=brief' })).toBe(EXIT.ok);
    expect(g.calls[0]).toMatchObject({ method: 'GET', path: '/api/company/escalations/x', query: { view: 'brief' } });
  });

  it('is refused to an agent outside a laptop, which would send a person sign-in', async () => {
    const f = fixture();
    f.deps.ctx = { apiUrl: 'http://office.test:3000', selfId: 's', auth: { username: 'admin', password: 'p' } };
    expect(await agentApi(f.deps, { method: 'GET', route: '/api/company' })).toBe(EXIT.refused);
    expect(f.calls).toEqual([]);
    expect(f.err[0]).toMatch(/for an agent in its laptop/);
  });

  it('refuses anything but an office route, a known method and one JSON object, before any request', async () => {
    for (const [method, route, data] of [
      ['TRACE', '/api/company', undefined],
      ['GET', '/etc/passwd', undefined],
      ['GET', 'http://elsewhere.test/api/company', undefined],
      ['GET', '//elsewhere.test/api/company', undefined],
      ['GET', '/api/../settings', undefined],
      ['GET', '/api/company#x', undefined],
      ['POST', '/api/company/escalations/x/close', '[1]'],
      ['POST', '/api/company/escalations/x/close', 'not json'],
    ] as const) {
      const f = fixture();
      expect(await agentApi(f.deps, { method, route, ...(data === undefined ? {} : { data }) })).toBe(EXIT.refused);
      expect(f.calls).toEqual([]);
    }
  });

  it('exits as the other agent commands do: refused for a refusal, error for a failure or an unknown outcome', async () => {
    const refused = fixture({ status: 403, text: '', json: { success: false, error: 'not yours' } });
    expect(await agentApi(refused.deps, { method: 'GET', route: '/api/company' })).toBe(EXIT.refused);
    expect(refused.out[0]).toContain('not yours');
    const failed = fixture({ status: 503, text: 'Service Unavailable' });
    expect(await agentApi(failed.deps, { method: 'GET', route: '/api/company' })).toBe(EXIT.error);
    expect(failed.out[0]).toBe('Service Unavailable');
    const lost = fixture(new Error('socket hang up'));
    expect(await agentApi(lost.deps, { method: 'POST', route: '/api/company/x', data: '{}' })).toBe(EXIT.error);
    expect(lost.err[0]).toMatch(/unconfirmed.*not retried/);
  });

  it('is registered under reverie agent', () => {
    const program = new Command('reverie');
    registerAgentCommands(program);
    const agent = program.commands.find((command) => command.name() === 'agent')!;
    expect(agent.commands.some((command) => command.name() === 'api')).toBe(true);
  });
});

describe('a client that lacks a command', () => {
  /** A client from before the escalation commands: `agent` without `escalation`. */
  function olderClient() {
    const program = new Command('reverie').exitOverride();
    const agent = program.command('agent');
    agent.command('say <text>').action(() => {});
    const board = program.command('board');
    board.command('ls').action(() => {});
    const lines: string[] = [],
      codes: number[] = [];
    explainMissingCommands(program, { err: (line) => lines.push(line), exit: (code) => codes.push(code) });
    return { program, lines, codes };
  }

  it('names the route form and the way to call it instead of a bare unknown command', async () => {
    const f = olderClient();
    await f.program.parseAsync(['agent', 'escalation', 'rebuild', ESCALATION], { from: 'user' });
    expect(f.lines).toEqual([
      `This reverie client has no command 'agent escalation'; it may be older than the office. ${ROUTE_HINT}`,
    ]);
    expect(f.codes).toEqual([EXIT.refused]);
    expect(ROUTE_HINT).toContain('reverie agent api <METHOD> <route>');
    const g = olderClient();
    await g.program.parseAsync(['plans'], { from: 'user' });
    expect(g.lines[0]).toMatch(/^This reverie client has no command 'plans'/);
  });

  it('leaves the commands it has alone', async () => {
    const f = olderClient();
    await f.program.parseAsync(['agent', 'say', 'hello'], { from: 'user' });
    expect(f.lines).toEqual([]);
  });
});

describe('an escalation brief', () => {
  it('tells the agent how to call each route when its client lacks the command', () => {
    const brief = escalationBrief({
      escalation: {
        ...({} as SupervisorEscalation),
        id: ESCALATION,
        employeeId: '22222222-2222-4222-8222-222222222222',
        employeeName: 'Ada',
        fixer: {
          employeeId: '33333333-3333-4333-8333-333333333333',
          sessionId: 's',
          sessionGeneration: 1,
          name: 'Stan',
        },
        condition: 'stuck-first-run-screen',
        sentence: 'Ada is stuck.',
        trigger: 'stood',
        openedAt: 0,
        deadlineAt: 1,
        before: [],
        steps: [],
      },
      plans: [],
    });
    expect(brief).toContain(
      `If your reverie client has no command for one, call the route itself with your laptop's own credential: ` +
        `reverie agent api <METHOD> <route> [--data '<json>'], for example reverie agent api POST ` +
        `/api/company/escalations/${ESCALATION}/rebuild.`
    );
    // Every command the brief offers is named beside its route.
    for (const line of brief.split('\n').filter((row) => row.includes('(reverie agent ')))
      expect(line).toMatch(/(GET|POST|PUT) \/api\//);
  });
});
