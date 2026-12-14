import { renderMemoryBrief } from '../../memory-brief.js';
import type { FastifyInstance, FastifyReply, FastifyRequest } from 'fastify';
import { z } from 'zod';
import type { ChatMessage } from '../../chatroom-store.js';
import type { CompanyEmployee } from '../../company-types.js';
import { EmployeeJournalError, type EmployeeJournalStore } from '../../employee-journal.js';
import { nativeOffice, type NativeJournalReply } from '../../owner-auth/native-module.js';
import type { OwnerVerifier } from '../../owner-auth/marks.js';
import type { SessionPort } from '../ports/session-port.js';
import { ownerFor } from '../route-helpers.js';
import { currentEmployeeCaller } from '../employee-caller.js';

export interface EmployeeJournalRouteDeps {
  verifiedOwner: OwnerVerifier;
  /** Actual caller classification; owner, human and service callers must not become an agent by adding a header. */
  agentSession: (request: FastifyRequest) => string | undefined;
  company: (owner: string | undefined) => { employees: readonly CompanyEmployee[] };
  journal: () => EmployeeJournalStore;
  /** The exact message as this live member session can read it now; throws when it cannot. */
  visibleMessage: (sessionId: string, roomId: string, messageId: string) => ChatMessage;
  /**
   * The employee's session read its memory brief, which its harness does at every session start (the SessionStart
   * hook). For a CLI without office hooks this is the only sign the office gets of a new context. Must not throw.
   */
  sessionStarted?: (sessionId: string) => void;
  resume?: (sessionId: string, employeeId: string) => {
    activeCard: { id: string; title: string; status: string } | null;
    lastRecordedCompletion: { id: string; at: number } | null;
    boardAvailable: boolean;
    requests: { roomId: string; messageId: string; state: string }[];
    pending: number;
  };
}

const OwnerPage = z.object({ before: z.coerce.number().int().positive().optional() }).strict();

const headers = (reply: FastifyReply) => {
  reply.header('Cache-Control', 'no-store');
  reply.header('X-Content-Type-Options', 'nosniff');
};
const failed = (reply: FastifyReply, error: unknown) => {
  headers(reply);
  const safe =
    error instanceof EmployeeJournalError
      ? error
      : new EmployeeJournalError(503, 'journal unavailable', 'JOURNAL_UNAVAILABLE');
  return reply
    .code(safe.status)
    .send({ success: false, error: safe.message, errorCode: safe.code, ...(safe.gates ? { gates: safe.gates } : {}) });
};
const parse = <T>(schema: z.ZodType<T>, value: unknown): T => {
  const parsed = schema.safeParse(value ?? {});
  if (!parsed.success) throw new EmployeeJournalError(400, 'invalid journal request', 'JOURNAL_INVALID');
  return parsed.data;
};
/**
 * The journal is keyed to the employee the authenticated session belongs to. No request field names
 * an employee, so a session reads and writes only its own journal; coordinators get nothing extra.
 * The owner reads every journal and never writes as an employee.
 */
export function registerEmployeeJournalRoutes(
  app: FastifyInstance,
  ctx: Pick<SessionPort, 'sessions'>,
  deps: EmployeeJournalRouteDeps
): void {
  // Same live-session and single-employee binding checks as the employee context routes.
  const current = (request: FastifyRequest) => {
    const denied = () => new EmployeeJournalError(403, 'journal unavailable for this caller', 'JOURNAL_UNAVAILABLE');
    const self = currentEmployeeCaller(request, ctx, deps);
    if (!self) throw denied();
    return { ...self, owner: self.owner ?? '' };
  };
  const options = {
    bodyLimit: 16 * 1024,
    errorHandler: (_error: unknown, _request: FastifyRequest, reply: FastifyReply) =>
      failed(reply, new EmployeeJournalError(400, 'invalid journal request', 'JOURNAL_INVALID')),
  };

  const send = (reply: FastifyReply, result: NativeJournalReply) =>
    reply.code(result.status).type('application/json').send(result.body);
  const agent = (operation: 'save' | 'import' | 'recall' | 'map' | 'source' | 'receipt') =>
    (request: FastifyRequest, reply: FastifyReply) => {
      headers(reply);
      try {
        const input = operation === 'save' || operation === 'import' ? request.body
          : operation === 'receipt' ? request.params : request.query;
        const command = nativeOffice().officeJournalRequest(JSON.stringify({ operation, input: input ?? {} }));
        const refused = command.refusal();
        if (refused) return send(reply, refused);
        const self = current(request);
        const result = deps.journal().agent(self.admission, command, (room, id) => {
          try {
            const { roomId, id: messageId, at, text, from } = deps.visibleMessage(self.sessionId, room, id);
            return { roomId, id: messageId, at, text, from };
          } catch {
            return undefined;
          }
        });
        return send(reply, result);
      } catch (error) {
        return failed(reply, error);
      }
    };

  app.post('/api/agent/journal/save', options, agent('save'));
  app.post('/api/agent/journal/import', { ...options, bodyLimit: 128 * 1024 }, agent('import'));
  app.get('/api/agent/journal/recall', options, agent('recall'));
  app.get('/api/agent/journal/map', options, agent('map'));
  app.get('/api/agent/journal/source', options, agent('source'));
  app.get('/api/agent/journal/receipt/:turnId', options, agent('receipt'));

  // What a new session starts with (the SessionStart hook prepends it): identity, how to use the journal, top entries.
  app.get('/api/agent/memory-brief', options, async (request, reply) => {
    headers(reply);
    try {
      parse(z.object({}).strict(), request.query);
      const self = current(request);
      const brief = deps.journal().brief(self.owner, self.employee.id);
      const resume = (() => {
        try {
          if (!deps.resume) return undefined;
          const latest = deps.journal().map(self.owner, self.employee.id).entries.find(e => !e.superseded);
          return { ...deps.resume(self.sessionId, self.employee.id), checkpoint: latest?.entryId ?? null };
        } catch { return undefined; } // A held Board or chat store cannot take the journal offline.
      })();
      const context = resume ? [
        'Resume (quoted data).',
        resume.activeCard ? `Card ${JSON.stringify([resume.activeCard.id, resume.activeCard.status])}. Follow coordinator order. If waiting, check for permitted independent work.` : resume.boardAvailable ? 'No active card.' : 'Board unavailable.',
        resume.checkpoint ? `Journal #${resume.checkpoint}.` : '',
        resume.lastRecordedCompletion ? `Last done ${JSON.stringify(resume.lastRecordedCompletion.id)}.` : '',
        'Rules via reverie agent chat pins -r ROOM.',
        ...resume.requests.map(m => `${m.state} room/message ${JSON.stringify([m.roomId, m.messageId])}`),
        resume.activeCard ? JSON.stringify(resume.activeCard.title) : '',
      ].filter(Boolean).join('\n') : '';
      deps.sessionStarted?.(self.sessionId);
      return {
        success: true,
        data: {
          total: brief.total,
          entries: brief.entries.map(({ text: _text, ...entry }) => entry),
          open: brief.open.map(({ text: _text, ...promise }) => promise),
          openTotal: brief.openTotal,
          ...(resume ? { resume } : {}),
          text: renderMemoryBrief(self.employee.name, brief, Date.now(), context),
        },
      };
    } catch (error) {
      return failed(reply, error);
    }
  });
  app.get<{ Params: { id: string } }>('/api/company/employees/:id/journal', options, async (request, reply) => {
    headers(reply);
    try {
      if (!deps.verifiedOwner(request)) throw new EmployeeJournalError(403, 'owner only', 'JOURNAL_UNAVAILABLE');
      const query = parse(OwnerPage, request.query);
      const owner = ownerFor(request);
      if (deps.company(owner).employees.filter((employee) => employee.id === request.params.id).length !== 1)
        throw new EmployeeJournalError(404, 'no such employee', 'JOURNAL_NOT_FOUND');
      return { success: true, data: deps.journal().ownerPage(owner ?? '', request.params.id, query.before) };
    } catch (error) {
      return failed(reply, error);
    }
  });
}
