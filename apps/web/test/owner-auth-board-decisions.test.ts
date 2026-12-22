/**
 * @fileoverview Exact board decision access through real owner middleware and board handlers.
 * Synthetic sessions, owner account, service token and board only; app.inject never binds a port.
 */
import { afterEach, beforeEach, describe, expect, it } from 'vitest';
import Fastify, { type FastifyInstance } from 'fastify';
import fastifyCookie from '@fastify/cookie';
import { mkdtemp, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { OwnerAuthStore } from '../src/owner-auth/store.js';
import { OwnerAuthService } from '../src/owner-auth/service.js';
import { bootstrap, issueServiceToken, setPolicy } from '../src/owner-auth/admin.js';
import { classify, OWNER_COOKIE, registerOwnerPolicy, SERVICE_HEADER } from '../src/owner-auth/policy.js';
import { ownerVerifier } from '../src/owner-auth/marks.js';
import { registerOwnerRoutes } from '../src/owner-auth/routes.js';
import { registerConsoleSignIn } from './helpers/console-sign-in.js';
import { registerBoardRoutes } from '../src/web/routes/board-routes.js';
import { BoardStore } from '../src/board-store.js';
import type { ChatRoom } from '../src/chatroom-store.js';
import type { SessionPort } from '../src/web/ports/session-port.js';
import type { BoardPermissionFlags } from '../src/board-permissions.js';
import type { BoardState } from '../src/board-types.js';

const COORD = '0000002d-0035-4000-8000-000000000047';
const ORDINARY = '00000038-0043-4000-8000-000000000060';
const FORGED = '0000003e-004c-4000-8000-00000000006f';
const PASSWORD = 'synthetic-Quasar!8-lantern';

describe('owner middleware: exact board decision add and clear', () => {
  let dir: string;
  let app: FastifyInstance;
  let board: BoardStore;
  let rooms: ChatRoom[];
  let serviceToken: string;
  let ownerToken: string;
  let sessions: Map<string, { id: string; owner: undefined }>;
  let ownPlanPermissions: { moveOwnPlan: boolean; managePlans: boolean };
  let audit: Record<string, unknown>[];
  let boardPermissions: Record<string, BoardPermissionFlags>;
  let afterAudit: (() => void | Promise<void>) | undefined;
  let ordinaryBinding: string;
  let ordinaryPresent: boolean;

  it('reports current effective decision access through the same caller and coordinator gate, without a write', async () => {
    const read = async (session: string) => (await app.inject({ url: '/api/board', headers: { 'x-reverie-parent-session': session } })).json().data.capabilities;
    expect(await read(COORD)).toMatchObject({ identity: { sessionId: COORD, employeeId: 'e-coord' }, board: { createDecision: true } });
    expect(await read(ORDINARY)).toMatchObject({ board: { createDecision: false } });
    expect(await read(FORGED)).toMatchObject({ board: { createDecision: false } });
    rooms[0]!.members.find(member => member.sessionId === COORD)!.role = 'agent';
    expect(await read(COORD)).toMatchObject({ board: { createDecision: false } });
    expect(audit).toEqual([]);expect(board.snapshot().decisions).toEqual([]);
  });

  it('reports manager-only own-plan admission through real gates', async () => {
    ownPlanPermissions.managePlans=true;
    const response=await app.inject({url:'/api/board',headers:{'x-reverie-parent-session':COORD}});
    expect(response.json().data.capabilities).toMatchObject({board:{read:true,fileIssue:true,createDecision:true,clearDecision:true,manageBoard:true},
      company:{moveOwnPlan:true,managePlans:true,planPreconditions:expect.stringContaining('Grant admission only')}});
    ownPlanPermissions.managePlans=false;
    expect((await app.inject({url:'/api/board',headers:{'x-reverie-parent-session':COORD}})).json().data.capabilities.company.moveOwnPlan).toBe(false);
  });

  beforeEach(async () => {
    boardPermissions = {};
    ordinaryBinding = ORDINARY;
    ordinaryPresent = true;
    afterAudit = undefined;
    ownPlanPermissions = { moveOwnPlan: false, managePlans: false };
    dir = await mkdtemp(join(tmpdir(), 'board-decision-access-'));
    const store = new OwnerAuthStore(join(dir, 'owner-auth.json'));
    const { oneTimePassword } = await bootstrap(store, 'synthetic-owner');
    await setPolicy(store, 'enforce', { forceLockoutRisk: true });
    serviceToken = await issueServiceToken(store, 'synthetic-board-service');
    const service = new OwnerAuthService({ store, auditFile: join(dir, 'owner-auth-audit.jsonl') });
    sessions = new Map([COORD, ORDINARY, FORGED].map((id) => [id, { id, owner: undefined }]));
    rooms = [
      {
        id: 'synthetic-room',
        name: 'synthetic-boardroom',
        createdAt: 0,
        messages: [],
        members: [
          { sessionId: COORD, role: 'coordinator', goal: '' },
          { sessionId: ORDINARY, role: 'member', goal: '' },
          { sessionId: FORGED, role: 'coordinator', goal: '', addedBy: ORDINARY },
        ],
      },
    ] as unknown as ChatRoom[];
    board = new BoardStore(join(dir, 'board.json'));
    await board.init();
    audit = [];
    app = Fastify();
    await app.register(fastifyCookie);
    registerOwnerPolicy(app, {
      service,
      ctx: { sessions } as unknown as SessionPort,
      isCapabilityRequest: () => false,
      relations: {
        known: (id) => sessions.has(id),
        related: (a, b) => a === b,
        upward: () => false,
        keeper: () => false,
        admin: () => false,
      },
    });
    registerOwnerRoutes(app, service);
    registerConsoleSignIn(app, service, false);
    registerBoardRoutes(app, { sessions } as unknown as SessionPort, {
      structuredDecisionWrites: true,
      verifiedOwner: ownerVerifier({ service, ctx: { sessions } as unknown as SessionPort }),
      store: board,
      rooms: () => rooms,
      company: () => ({
        settings: { ownerName: 'Synthetic Owner', timeZone: 'UTC' },
        employees: [
          { id: 'e-coord', name: 'Coordinator', sessionId: COORD, permissions: { ...ownPlanPermissions, ...boardPermissions[COORD] } },
          { id: 'e-ordinary', name: 'Ordinary CTO', position: 'CTO', sessionId: ordinaryBinding, permissions: boardPermissions[ORDINARY] },
          { id: 'e-forged', name: 'Forged coordinator', sessionId: FORGED, permissions: boardPermissions[FORGED] },
        ].filter(employee => employee.id !== 'e-ordinary' || ordinaryPresent),
      }),
      audit: async (entry) => {
        audit.push(entry);
        await afterAudit?.();
      },
    });
    await app.ready();
    const first = await app.inject({
      method: 'POST',
      url: '/api/owner/login',
      payload: { username: 'synthetic-owner', password: oneTimePassword },
    });
    const changed = await app.inject({
      method: 'POST',
      url: '/api/owner/password',
      headers: { origin: 'http://localhost' },
      cookies: { [OWNER_COOKIE]: first.cookies.find((c) => c.name === OWNER_COOKIE)!.value },
      payload: { current: oneTimePassword, next: PASSWORD },
    });
    expect(changed.statusCode).toBe(200);
    ownerToken = changed.cookies.find((c) => c.name === OWNER_COOKIE)!.value;
  });

  afterEach(async () => {
    await app?.close();
    await rm(dir, { recursive: true, force: true });
  });

  const asAgent = (session: string) => ({ 'x-reverie-parent-session': session });
  const post = (url: string, headers: Record<string, string>, payload: object = {}) =>
    app.inject({ method: 'POST', url, headers, payload });

  it('opens decision creation, annotation and dismissal while keeping choice and execution owner-only', () => {
    for (const route of ['/api/board/decisions', '/api/board/decisions/:id/clear'])
      expect(classify('POST', route, route)).toBe('agent');
    expect(classify('PATCH', '/api/board/decisions/:id', '/api/board/decisions/:id')).toBe('agent');
    for (const [method, route] of [
      ['POST', '/api/board/decisions/:id/choose'],
      ['DELETE', '/api/board/decisions/:id'],
      ['POST', '/api/board/decisions/:id/execute'],
      ['POST', '/api/board/decisions/:id/delegate'],
    ])
      expect(classify(method, route, route)).toBe('owner');
    for (const route of ['/api/board/blockers', '/api/board/import', '/api/board/milestones'])
      expect(classify('POST', route, route)).toBe('agent');
  });

  it('explicit false is reported for every coordinator Board grant', async () => {
    boardPermissions[COORD] = { editBoardIssues: false, manageBoard: false, manageDecisions: false };
    const headers = asAgent(COORD);
    const cap = (await app.inject({ url: '/api/board', headers })).json().data.capabilities.board;
    expect(cap).toMatchObject({ fileIssue: false, editBoardIssues: false, manageBoard: false, createDecision: false, clearDecision: false });
    expect(board.snapshot().rev).toBe(0);
    expect(audit).toEqual([]);
  });

});
