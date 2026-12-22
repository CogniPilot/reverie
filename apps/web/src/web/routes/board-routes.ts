import { agentCommandPaths } from '../../cli-command-list.js';
import type { AgentCapabilities } from '../../agent-capabilities.js';
import { NO_OWNER, type OwnerVerifier } from '../../owner-auth/marks.js';
/**
 * @fileoverview The two Board reads the console still answers: GET /api/board and GET /api/board/capabilities.
 *
 * Both project what only this process holds: each employee's live terminal (working, last output, input holds),
 * the plan rows, this build and the laptop CLI's command list. Every other Board route, and every Board write, is
 * answered by the Rust Office from the same board.json (crates/reverie-front/src/office_http/board.rs), with the
 * same callers and grants. The console follows its writes through BoardStore, which looks for another writer's
 * revision before each read.
 *
 * An agent is identified by its x-reverie-parent-session header, which must resolve to exactly itself (no prefix).
 */
import type { FastifyInstance, FastifyReply, FastifyRequest } from 'fastify';
import { BoardError, type BoardStore } from '../../board-store.js';
import type { PlanBurn } from '../../board-types.js';
import type { ChatRoom } from '../../chatroom-store.js';
import { boardRoomObservation } from '../../board-attention.js';
import { effectiveBoardPermissions, isBoardCoordinator, type BoardPermissionFlags } from '../../board-permissions.js';
import type { PlanRow } from '../../plan-accounts.js';
import type { SessionPort } from '../ports/session-port.js';
import { isAdmin, ownerFor, resolveParentSessionId } from '../route-helpers.js';
import { nativeOffice, type NativeBoardRead } from '../../owner-auth/native-module.js';

interface Employee {
  onVacation?: boolean;
  id: string;
  name: string;
  icon?: string;
  avatar?: string;
  position?: string;
  sessionId?: string;
  permissions?: BoardPermissionFlags & { recoverEmployees?: boolean; manageOffice?: boolean; manageGoals?: boolean; manageModels?: boolean; moveOwnPlan?: boolean; managePlans?: boolean };
}

export interface BoardDeps {
  build?: AgentCapabilities['build'];
  verifiedOwner?: OwnerVerifier;
  /** Schema-compatible fallback: only explicit true reports new choice writes as enabled. */
  structuredDecisionWrites?: boolean;
  store: BoardStore;
  /** Company employees and settings for the caller's owner (CompanyService.view). */
  company: (owner: string | undefined) => { employees: Employee[]; settings: { timeZone: string; ownerName: string } };
  /** Chat rooms through the chat service (never chatrooms.json). */
  rooms: () => readonly ChatRoom[];
  /** Plan rows and graph points (admin-only data, like GET /api/plans). */
  plans?: () => Promise<{ accounts: PlanRow[]; points: Record<string, PlanBurn['points']> }>;
  now?: () => number;
}

type Caller =
  | { kind: 'owner'; by: string; owner: string | undefined }
  | { kind: 'agent'; by: string; sessionId: string; memberId: string | undefined; owner: string | undefined };

export function registerBoardRoutes(app: FastifyInstance, ctx: SessionPort, deps: BoardDeps): void {
  const now = () => (deps.now ?? Date.now)();
  // Captured once: later env/dependency edits and stored data cannot change what the Board reports.
  const structuredDecisionWrites = deps.structuredDecisionWrites === true;

  const caller = (req: FastifyRequest): Caller => {
    const owner = ownerFor(req);
    const header = req.headers['x-reverie-parent-session'];
    if ((deps.verifiedOwner ?? NO_OWNER)(req)) return { kind: 'owner', by: 'owner', owner };
    if (header === undefined || req.headers['x-reverie-service-token'] !== undefined) throw new BoardError('Verified owner or agent session required', 403);
    const sessionId = resolveParentSessionId(ctx, req, undefined, owner);
    // The header must name exactly this session: no prefix, no body field standing in for it.
    if (!sessionId || header !== sessionId) throw new BoardError('Unknown caller session', 403);
    const memberId = deps.company(owner).employees.find((e) => e.sessionId === sessionId)?.id;
    return { kind: 'agent', by: memberId ?? sessionId, sessionId, memberId, owner };
  };
  const currentEmployee = (c: Caller, company: ReturnType<BoardDeps['company']>) => {
    if (c.kind !== 'agent' || !c.memberId || !ctx.sessions.has(c.sessionId)) return undefined;
    const rows = company.employees;
    const matches = rows.filter(e => e.id === c.memberId && e.sessionId === c.sessionId);
    return matches.length === 1 && rows.filter(e => e.id === c.memberId).length === 1 &&
      rows.filter(e => e.sessionId === c.sessionId).length === 1 ? matches[0] : undefined;
  };
  const permissions = (c: Caller, employee: ReturnType<typeof currentEmployee>) => c.kind === 'owner'
    ? { editBoardIssues: true, manageBoard: true, manageDecisions: true }
    : effectiveBoardPermissions(employee, isBoardCoordinator(deps.rooms(), c.sessionId));
  const callerObservation = (c: Caller, company: ReturnType<BoardDeps['company']>) => ({
    kind: c.kind,
    name: c.kind === 'owner' ? company.settings.ownerName : company.employees.find((e) => e.id === c.memberId)?.name,
    by: c.by,
    ...(c.kind === 'agent' ? { sessionId: c.sessionId, employeeId: c.memberId } : {}),
  });

  const read = async (reply: FastifyReply, work: () => NativeBoardRead | Promise<NativeBoardRead>) => {
    try {
      const { status, body } = await work();
      return reply.code(status).type('application/json').send(body);
    } catch (error) {
      if (!(error instanceof BoardError)) throw error;
      reply.code(error.status);
      return { success: false, error: error.message };
    }
  };

  const accessObservation = async (c: Caller, at: number, company = deps.company(c.owner)) => {
    const employee = currentEmployee(c, company);
    return {
      structuredDecisionWrites,
      build: deps.build,
      checkedAt: at,
      caller: callerObservation(c, company),
      boardAccess: permissions(c, employee),
      grants: employee?.permissions,
      cli: { commands: await agentCommandPaths().catch(() => [] as string[]) },
    };
  };

  // Capability-only consumers (`reverie agent capabilities`) skip Board contents.
  app.get('/api/board/capabilities', async (req, reply) =>
    read(reply, async () => nativeOffice().officeBoardCapabilities(JSON.stringify(await accessObservation(caller(req), now()))))
  );
  // `?known=<stateKey>` is the Board page's refresh: the reply carries `stateKey`, and when the caller already holds that
  // key the stored cards, decisions and display owners (which only change with it) are left out (`unchanged: true`).
  // Without the parameter the reply is the whole view, as every other reader expects.
  app.get<{ Querystring: { known?: unknown } }>('/api/board', async (req, reply) =>
    read(reply, async () => {
      const c = caller(req);
      const { known } = req.query ?? {};
      const company = deps.company(c.owner);
      // Read-only: the reply only projects and serializes it, and a write replaces it rather than editing it.
      const state = deps.store.committed();
      const issues = deps.store.committedIssues(state);
      const at = now();
      const access = await accessObservation(c, at, company);
      const maySeePlans = isAdmin(req);
      const plans = maySeePlans && deps.plans ? { ...await deps.plans(), notes: state.plans } : undefined;
      const rooms = boardRoomObservation(deps.rooms(), state.pollNotes);
      const employees = company.employees.map((e) => {
        const s = e.sessionId ? ctx.sessions.get(e.sessionId) : undefined;
        return {
          id: e.id,
          name: e.name,
          icon: e.icon,
          avatar: e.avatar,
          position: e.position,
          sessionId: e.sessionId,
          onVacation: e.onVacation,
          terminal: s && { pid: s.pid, isWorking: s.isWorking, lastOutputAt: s.lastOutputAt,
            terminalInputHeld: s.terminalInputHeld, viewerInputHeld: s.viewerInputHeld, providerInputHeld: s.providerInputHeld },
        };
      });
      return issues.view(JSON.stringify({
        known,
        access,
        timeZone: company.settings.timeZone,
        ownerName: company.settings.ownerName,
        employees,
        maySeePlans,
        plans,
      }), rooms.wire, () => JSON.stringify(state), rooms.messages);
    })
  );
}
