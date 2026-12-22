import { trustedFixtureOwner } from './helpers/trusted-owner-fixture.js';
/**
 * @fileoverview Role scoping of GET /api/plans: the owner and a coordinator see every account, any other agent only the account
 * its own session runs on; sign-in stays the owner's. The same API serves the page, `reverie plans` and the MCP tools.
 */
import { afterEach, describe, expect, it } from 'vitest';
import Fastify, { type FastifyInstance } from 'fastify';
import { registerPlansRoutes } from '../src/web/routes/plans-routes.js';
import type { PlanService } from '../src/plan-accounts.js';
import { officeRouteAdmission } from './helpers/office-route-admission.js';

const COORD = '0000003e-004c-4000-8000-00000000006e';
const WORKER = 'wwwwwwww-0000-4000-8000-000000000002';
const IDLE = 'iiiiiiii-0000-4000-8000-000000000003';

const row = (id: string, sessions: string[]) => ({
  id, label: id, provider: 'anthropic', profileId: id, acctName: null, isDefault: false, signedIn: true, status: 'ok', updatedAt: 1,
  pace: { fiveHour: 1, weekly: 2, weekStart: 0, weekReset: 9, elapsed: 3, pace: 0, burnPerHour: 0, projected: 4, runsOutAt: null, recommendation: 'steady' },
  bankedResets: null, sessions: sessions.map((s) => ({ id: s, name: s.slice(0, 4), mode: 'claude', status: 'idle' })), orchestrator: false,
});
const DATA = { generatedAt: 1, accounts: [row('work', [COORD]), row('cogni', [WORKER]), row('spare', [])], gpu: { available: false, utilization: null, memoryUsedMb: null, memoryTotalMb: null, models: [], lastHolder: null } };

let app: FastifyInstance;
afterEach(async () => app.close());

async function build() {
  app = Fastify();
  registerPlansRoutes(app, {
    plans: async () => DATA,
    suggest: async () => null,
  } as unknown as PlanService, {
    callerSession: (req) => {
      const h = req.headers['x-reverie-parent-session'];
      return [COORD, WORKER, IDLE].includes(h as string) ? (h as string) : undefined;
    },
    canViewAll: (id) => id === COORD,
  }, trustedFixtureOwner);
  await app.ready();
}
const get = (session?: string) =>
  app.inject({ method: 'GET', url: '/api/plans', headers: session ? { 'x-reverie-parent-session': session } : {} });
const ids = (r: { json(): { data: { accounts: Array<{ id: string }> } } }) => r.json().data.accounts.map((a) => a.id);

describe('GET /api/plans by role', () => {
  it('owner: every account and the GPU line', async () => {
    await build();
    const r = await get();
    expect(r.statusCode).toBe(200);
    expect(ids(r)).toEqual(['work', 'cogni', 'spare']);
    expect(r.json().data.gpu).toBeDefined();
  });

  it('coordinator: every account', async () => {
    await build();
    const r = await get(COORD);
    expect(ids(r)).toEqual(['work', 'cogni', 'spare']);
  });

  it('other agent: only the account its own session runs on, and no GPU line', async () => {
    await build();
    const r = await get(WORKER);
    expect(ids(r)).toEqual(['cogni']);
    expect(r.json().data.gpu).toBeUndefined();
  });

  it('scopes terminal reports and exact account lookups before calling the native renderer', async () => {
    await build();
    const terminal = (session: string, search = '') => app.inject({
      method: 'GET',
      url: '/api/plans?view=terminal' + search,
      headers: { 'x-reverie-parent-session': session },
    });
    const list = await terminal(WORKER);
    expect(list.statusCode).toBe(200);
    expect(list.headers['cache-control']).toBe('no-store');
    expect(list.json().data).toEqual({ result: [DATA.accounts[1]], text: expect.stringContaining('week 2%') });
    expect(list.json().data.text).not.toMatch(/work|spare/);
    const exact = await terminal(WORKER, '&name=%20COGNI%20');
    expect(exact.statusCode).toBe(200);
    expect(exact.json().data.result).toEqual(DATA.accounts[1]);
    expect((await terminal(WORKER, '&name=work')).statusCode).toBe(404);
    expect((await terminal(COORD, '&name=work')).json().data.result).toEqual(DATA.accounts[0]);
    expect((await terminal(IDLE)).json().data).toEqual({
      result: [], text: '(no account visible to this session)',
    });
    expect((await terminal('invalid', '&name=work')).statusCode).toBe(403);
    expect((await terminal(WORKER, '&name=' + 'z'.repeat(201))).statusCode).toBe(400);
  });

  it('an agent on no account sees nothing; a header that names no live session is refused', async () => {
    await build();
    expect(ids(await get(IDLE))).toEqual([]);
    expect((await get('not-a-session')).statusCode).toBe(403);
  });

  it('no token or credential field is ever in a row', async () => {
    await build();
    expect(JSON.stringify((await get()).json())).not.toMatch(/token|secret|password|credential|configDir/i);
  });
});

describe('owner-auth policy', () => {
  it('lets an agent read GET /api/plans but never start a sign-in', () => {
    expect(officeRouteAdmission('GET', '/api/plans', 'agent')).toBe('allow');
    expect(officeRouteAdmission('POST', '/api/plans/accounts/:id/login', 'agent')).toBe('owner-only');
    expect(officeRouteAdmission('POST', '/api/plans/login-all', 'agent')).toBe('owner-only');
    expect(officeRouteAdmission('GET', '/api/plans', 'anonymous')).toBe('unauthenticated');
  });
});
