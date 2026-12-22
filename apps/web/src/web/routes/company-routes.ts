import type {DockerExistingViewRestoration} from '../../docker-employee-runtime.js';
import type { SupervisorReport } from '../../employee-supervisor.js';
import type { EscalationView } from '../../supervisor-escalation.js';
import type { PlanFallbackReport } from '../../plan-fallback.js';
import { NO_OWNER, type OwnerVerifier, type ServiceVerifier } from '../../owner-auth/marks.js';
import type { FastifyInstance, FastifyRequest } from 'fastify';
import { z } from 'zod';
import { CompanyError, CompanyService } from '../../company-service.js';
import {
  CompanySettingsSchema,
  EmployeeSchema,
  EmployeePermissionsPatchSchema,
  PronounsSchema,
  SelfProfileSchema,
} from '../../company-types.js';
import type { SessionPort } from '../ports/session-port.js';
import { findSessionOrFail, ownerFor, parseBody, resolveParentSessionId } from '../route-helpers.js';
import { AvatarError, AvatarStore, MAX_AVATAR_BYTES, avatarKey, avatarUrl, checkAvatar } from '../../agent-avatars.js';
import { createHash } from 'node:crypto';
import { appendAdminAudit } from '../admin-audit.js';
import { adminGrant, adminGrantContinuation } from '../../owner-auth/policy.js';
import { humanTransportContinuation } from '../middleware/auth.js';
import { ownerAvatarKey, ownerAvatarUrl } from '../../owner-avatar.js';
import { EmployeeVoiceSchema } from '../../employee-voice.js';
import type { CompanyWakeReport } from '../../company-wake.js';
import type { AssignmentGoalView } from '../../assignment-goal-service.js';
import { effectiveBoardPermissions } from '../../board-permissions.js';
import { effectiveCoreBeliefs, type CompanyEmployee, type CompanySettingsPatch } from '../../company-types.js';

const HireSchema = EmployeeSchema.omit({
  id: true,
  owner: true,
  createdAt: true,
  avatar: true,
  desiredRunning: true,
  wakeAttempts: true,
  onVacation: true,
  runtimeRecipe: true,
  dockerResourcePolicy: true,
  dockerBinding: true,
});
const InviteSchema = z.object({ roomId: z.string().min(1).max(100) });
// Pronouns: a value sets them, null clears them (owner only, like every field here; an agent only proposes, in chat).
const UpdateSchema = EmployeeSchema.pick({ position: true, expertise: true, responsibilities: true, personality: true, coreBeliefs: true, icon: true, reportsTo: true })
  .extend({
    avatarBackground: EmployeeSchema.shape.avatarBackground.nullable(),
    pronouns: PronounsSchema.nullable(),
    sleepEnabled: EmployeeSchema.shape.sleepEnabled.removeDefault(),
    dreamEnabled: EmployeeSchema.shape.dreamEnabled.removeDefault(),
    voice: EmployeeVoiceSchema.nullable(),
    permissions: EmployeePermissionsPatchSchema,
  })
  .partial()
  .strict()
  .refine(
    (v) => Object.keys(v).length > 0,
    'Give a position, expertise, icon, avatar background, reporting parent, pronouns, voice or permissions'
  );
const RebindSchema = z.object({ sessionId: z.string().min(1).max(100) });
/** Settings a null clears. */
const NULLABLE_SETTINGS = new Set([
  'crashWakeEmployeeId',
  'modelLimitFallback',
  'supervisorEscalationEmployeeId',
  'supervisorEscalationModel',
]);
const MemorySchema = z.object({
  text: z.string().trim().min(1).max(16000),
  kind: z.enum(['note', 'imagination']).default('note'),
});

/** Company ownership is exact: even a platform admin cannot hire into another user's company. */
export function registerCompanyRoutes(
  app: FastifyInstance,
  ctx: SessionPort,
  service: CompanyService,
  avatars?: AvatarStore,
  ownerAvatars?: AvatarStore,
  wakeEmployee?: (id: string, options?: { explicitStart?: boolean; stillCurrent?: () => boolean }) => Promise<CompanyWakeReport>,
  authority: {
    verifiedOwner?: OwnerVerifier;
    serviceRebind?: ServiceVerifier;
    boardCoordinator?: (sessionId: string) => boolean;
    publicationTokens?: { assertGrantIds(owner: string | undefined, ids: string[]): Promise<void> };
    /** The protected laptop-memory replacement routes are registered (server started with --resource-replacement). */
    resourceReplacement?: boolean;
    /** Explicit configured backend capability, never readiness proof. */
    boxedRuntime?: boolean;
    boxedViewRestorations?: () => readonly DockerExistingViewRestoration[];
    /** The office supervisor's latest reading of each employee of one owner. DATA only. */
    employeeSupervisor?: (owner: string | undefined) => readonly SupervisorReport[];
    /** The office's open escalation of one employee, or its last one within a day. DATA only. */
    employeeEscalation?: (employeeId: string) => EscalationView | undefined;
    /** The goal the office set for one employee from their open Board assignments (assignment-goal-service.ts). DATA only. */
    assignmentGoal?: (employeeId: string) => AssignmentGoalView | undefined;
    /** The plan fallback's latest reading of each employee of one owner it is concerned with. DATA only. */
    planFallback?: (owner: string | undefined) => readonly PlanFallbackReport[];
    /** Something the office model's demand is made of changed (local-model-demand.ts). */
    demandChanged?: () => void;
    refreshHealth?: () => Promise<void>;
    startEmployee?: (id: string, req: FastifyRequest, reply: import('fastify').FastifyReply, current: () => boolean) => Promise<unknown>;
  } = {}
): void {
  const verifiedOwner = authority.verifiedOwner ?? NO_OWNER;
  const presentEmployee = (employee: CompanyEmployee, includeCore = true) => {
    const effective = effectiveBoardPermissions(employee, authority.boardCoordinator?.(employee.sessionId) === true);
    const source = (key: 'editBoardIssues' | 'manageBoard' | 'manageDecisions') =>
      typeof employee.permissions[key] === 'boolean' ? 'explicit' : 'legacy';
    const projected = {
      ...employee,
      effectiveBoardPermissions: effective,
      boardPermissionSources: {
        editBoardIssues: effective.manageBoard ? 'included' : source('editBoardIssues'),
        manageBoard: source('manageBoard'),
        manageDecisions: source('manageDecisions'),
      },
    };
    if (!includeCore) {
      delete projected.coreBeliefs;
      return projected;
    }
    const companyCore = service.view(employee.owner).settings.coreBeliefs;
    return { ...projected, effectiveCoreBeliefs: effectiveCoreBeliefs(companyCore, employee.coreBeliefs) };
  };
  const validatePublicationChange = async (owner: string | undefined, before: CompanyEmployee, after: CompanyEmployee) => {
    const previous = new Set(before.permissions.publicationTokenIds ?? []);
    const added = (after.permissions.publicationTokenIds ?? []).filter(id => !previous.has(id));
    if (!added.length) return; // Revocation also works while the vault is unavailable.
    if (!authority.publicationTokens) throw new CompanyError('Publication token registry is unavailable', 503);
    try { await authority.publicationTokens.assertGrantIds(owner, added); }
    catch { throw new CompanyError('Choose available PATs belonging to this company', 400); }
  };
  const caller = (req: FastifyRequest): string | undefined =>
    req.headers['x-reverie-service-token'] !== undefined ? undefined : resolveParentSessionId(ctx, req, undefined, ownerFor(req));
  const ownerOnly = (req: FastifyRequest): void => {
    if (!verifiedOwner(req))
      throw new CompanyError('Only the company owner may configure employees or research', 403);
  };
  // The owner or an agent the owner granted access to the native admin routes.
  const ownerOrAdmin = (req: FastifyRequest): string => {
    const admin = adminGrant(req);
    if (admin) return `session ${admin}`;
    ownerOnly(req);
    return 'owner';
  };
  const employeeMutationAuthority = async (req: FastifyRequest, employeeId: string, allowAdmin: boolean) => {
    const admin = allowAdmin ? adminGrant(req) : undefined;
    const currentAdmin = admin ? adminGrantContinuation(req) : undefined;
    const currentHuman = admin ? undefined : humanTransportContinuation(req);
    const requireHuman = async () => {
      ownerOnly(req);
      if (!currentHuman || !(await currentHuman()))
        throw new CompanyError(
          'Your sign-in could not be confirmed for this action. Sign in again before retrying.',
          403
        );
      ownerOnly(req);
    };
    if (!admin) await requireHuman();
    else if (!currentAdmin || !(await currentAdmin()))
      throw new CompanyError('Current administrator authority is unavailable', 403);
    const owner = ownerFor(req);
    const binding = (id: string, sessionId?: string) => {
      const state = service.store.snapshot(),
        all = [...state.employees, ...state.retired];
      const matches = all.filter((row) => row.id === id);
      const selected = matches[0];
      if (!selected || selected.owner !== owner) throw new CompanyError('Unknown employee', 404);
      if (
        matches.length !== 1 ||
        !selected ||
        selected.owner !== owner ||
        (sessionId !== undefined && selected.sessionId !== sessionId) ||
        all.filter((row) => row.sessionId === selected.sessionId).length !== 1
      )
        throw new CompanyError('Original company employee binding is unavailable', 409);
      return { id, owner: selected.owner, sessionId: selected.sessionId, generation: selected.sessionGeneration };
    };
    const target = binding(employeeId);
    const actor = admin ? service.store.snapshot().employees.filter((row) => row.sessionId === admin) : [];
    if (admin && actor.length !== 1) throw new CompanyError('Original administrator binding is unavailable', 403);
    const source = admin ? binding(actor[0].id, admin) : undefined;
    const unchanged = (before: ReturnType<typeof binding>) => {
      const now = binding(before.id);
      if (now.owner !== before.owner || now.sessionId !== before.sessionId || now.generation !== before.generation)
        throw new CompanyError('Original company employee binding changed', 409);
    };
    return {
      owner,
      by: admin ? `session ${admin}` : 'owner',
      require: async () => {
        if (ownerFor(req) !== owner) throw new CompanyError('Company requester scope changed', 403);
        if (currentAdmin) {
          if (!(await currentAdmin())) throw new CompanyError('Administrator authority changed', 403);
        } else await requireHuman();
        if (ownerFor(req) !== owner) throw new CompanyError('Company requester scope changed', 403);
        unchanged(target);
        if (source) unchanged(source);
      },
    };
  };
  // These routes return their own envelope so they also work through app.inject().
  const run = async <T>(reply: { code(code: number): unknown }, work: () => T | Promise<T>) => {
    try {
      return { success: true, data: await work() };
    } catch (error) {
      if (!(error instanceof CompanyError)) throw error;
      reply.code(error.status);
      return { success: false, error: error.message };
    }
  };

  // Clean up the org chart: temporary-worker profiles of sessions that are gone (owner only). A live agent's record is never removed.
  app.post('/api/company/temporary/prune', async (req, reply) =>
    run(reply, async () => {
      ownerOrAdmin(req);
      const removed = await service.pruneTemporaryAgents(ownerFor(req));
      for (const id of removed) await avatars?.remove(id).catch(() => undefined);
      return { removed: removed.length };
    })
  );
  app.delete('/api/company/temporary/:sessionId', async (req, reply) =>
    run(reply, async () => {
      ownerOrAdmin(req);
      const id = (req.params as { sessionId: string }).sessionId;
      await service.removeTemporaryAgent(ownerFor(req), id);
      await avatars?.remove(id).catch(() => undefined);
      return { removed: 1 };
    })
  );

  app.get('/api/company', async (req) => {
    const view = service.view(ownerFor(req));
    // What the supervisor found, did last and will do next, for the binding the employee has right now.
    const supervised = new Map((authority.employeeSupervisor?.(ownerFor(req)) ?? []).map((row) => [row.employeeId, row]));
    // What the plan fallback found of the employee's plan and did about it (plan-fallback.ts).
    const fallback = new Map((authority.planFallback?.(ownerFor(req)) ?? []).map((row) => [row.employeeId, row]));
    const withSupervisor = (row: (typeof view.employees)[number]) => {
      let employee: ReturnType<typeof presentEmployee> & {
        assignmentGoal?: AssignmentGoalView;
        planFallback?: Omit<PlanFallbackReport, 'employeeId'>;
      } = presentEmployee(row, verifiedOwner(req) || caller(req) === row.sessionId);
      const assignmentGoal = authority.assignmentGoal?.(employee.id);
      if (assignmentGoal && (assignmentGoal.state !== 'none' || assignmentGoal.waiting)) employee = { ...employee, assignmentGoal };
      const plan = fallback.get(employee.id);
      if (plan) {
        const { employeeId: _employee, ...planFallback } = plan;
        employee = { ...employee, planFallback };
      }
      const report = supervised.get(employee.id);
      if (!report || report.sessionId !== employee.sessionId || report.sessionGeneration !== employee.sessionGeneration)
        return employee;
      const { employeeId: _id, sessionId: _session, sessionGeneration: _generation, ...supervisor } = report;
      const escalation = authority.employeeEscalation?.(employee.id);
      const health = row.providerHealth;
      const providerHealth = supervisor.condition === 'needs-sign-in' && health?.state === 'healthy'
        ? { ...health, state: 'unknown' as const, reason: 'SIGN_IN_REQUIRED' }
        : health;
      return { ...employee, providerHealth, supervisor: escalation ? { ...supervisor, escalation } : supervisor };
    };
    return {
      success: true,
      data: { ...view, boxedRuntime:authority.boxedRuntime===true,
        boxedViewRestorations: (authority.boxedViewRestorations?.() ?? []).filter(result =>
          view.employees.some(employee => employee.id === result.employeeId && employee.sessionId === result.sessionId && employee.sessionGeneration === result.sessionGeneration)),
        employees: view.employees.map(withSupervisor), canManage: verifiedOwner(req),
        canManageAttendance: verifiedOwner(req) || view.employees.some(e=>e.sessionId===caller(req) && e.permissions.manageOffice===true),
        // Only the verified owner learns that laptop memory can be changed here; the routes recheck the owner themselves.
        ...(verifiedOwner(req) && authority.resourceReplacement === true ? { resourceReplacement: true } : {}) },
    };
  });
  app.post('/api/company/employees', async (req, reply) =>
    run(reply, async () => {
      ownerOnly(req);
      return { employee: await service.hire({ ...parseBody(HireSchema, req.body), owner: ownerFor(req) }) };
    })
  );
  app.put('/api/company/settings', async (req, reply) =>
    run(reply, async () => {
      ownerOnly(req);
      // Parse only supplied keys: applying schema defaults before merging would
      // reset unrelated recovery, scheduling or core settings on a partial edit.
      const patch = parseBody(z.record(z.string(), z.unknown()), req.body);
      if (Object.keys(patch).some(key => !Object.hasOwn(CompanySettingsSchema.shape, key)))
        throw new CompanyError('Unknown company setting', 400);
      if (Object.entries(patch).some(([key, value]) => value === null && !NULLABLE_SETTINGS.has(key)))
        throw new CompanyError(
          'Only the crash recovery expert, the model-limit fallback and the escalation choices can be cleared with null',
          400
        );
      return { settings: await service.configure(ownerFor(req), patch as CompanySettingsPatch) };
    })
  );
  app.post('/api/company/employees/:id/wake', async (req, reply) =>
    run(reply, async () => {
      const owner = ownerFor(req);
      const view = service.view(owner);
      const self = caller(req);
      const isOwner = verifiedOwner(req);
      if (!isOwner && !self)
        throw new CompanyError('Only the owner or an employee granted recovery permission may wake an employee', 403);
      parseBody(z.object({}).strict(), req.body ?? {});
      const { id } = req.params as { id: string };
      const employee = view.employees.find((e) => e.id === id);
      if (!employee) throw new CompanyError('Unknown company employee', 404);
      if (employee.onVacation) throw new CompanyError('Return the employee from vacation before waking them', 409);
      if (!wakeEmployee) throw new CompanyError('Recovery is not ready', 503);
      const action = service.recoveryAction(id, owner, isOwner ? undefined : self);
      const stillCurrent = () => action.current() && (self ? caller(req) === self : verifiedOwner(req));
      action.require();
      const result = await wakeEmployee(id, { stillCurrent });
      void appendAdminAudit({
        admin: self ? 'session ' + self : 'owner',
        action: 'employee_wake',
        target: employee.name,
        ip: req.ip,
        detail: { id, by: self },
      });
      // The producer may already have started before an awaited authorization
      // check changed. Preserve uncertainty instead of claiming a current start.
      return {
        recovery: stillCurrent() ? result : {
          awakened: [], skipped: [{ employeeId: id, reason: 'start-unconfirmed' }],
        },
      };
    })
  );
  app.put('/api/company/employees/:id/session', async (req, reply) =>
    run(reply, async () => {
      const { id } = req.params as { id: string };
      const { sessionId } = parseBody(RebindSchema, req.body);
      if (verifiedOwner(req) || authority.serviceRebind?.(req)) {
        await appendAdminAudit({ admin: verifiedOwner(req) ? 'owner' : 'service:watcher', action: 'employee_rebind_requested', target: id, ip: req.ip, detail: { id, sessionId } });
        return { employee: await service.rebind(id, ownerFor(req), sessionId) };
      }
      // An agent needs the owner's explicit recovery grant, checked by the service and audited.
      const self = caller(req);
      if (!self)
        throw new CompanyError(
          'Only the owner or an employee granted recovery permission may recover an employee session',
          403
        );
      const employee = await service.recover(id, ownerFor(req), self, sessionId);
      void appendAdminAudit({
        admin: `session ${self}`,
        action: 'employee_recover',
        target: employee.name,
        ip: req.ip,
        detail: { id, by: self, sessionId },
      });
      return { employee };
    })
  );
  app.get('/api/company/employees/:id/permissions', async (req, reply) =>
    run(reply, async () => {
      ownerOnly(req);
      const { id } = req.params as { id: string };
      let employee: CompanyEmployee | undefined;
      try {
        employee = await service.store.employeeAfterPublications(id, ownerFor(req));
      } catch {
        ownerOnly(req);
        throw new CompanyError('Current permissions could not be confirmed. Refresh status before changing them.', 503);
      }
      ownerOnly(req);
      if (!employee) throw new CompanyError('Unknown employee', 404);
      const current = presentEmployee(employee, false);
      return {
        employeeId: employee.id,
        permissions: current.permissions,
        effectiveBoardPermissions: current.effectiveBoardPermissions,
        boardPermissionSources: current.boardPermissionSources,
      };
    })
  );
  app.put('/api/company/employees/:id', async (req, reply) =>
    run(reply, async () => {
      const { id } = req.params as { id: string };
      const mutation = await employeeMutationAuthority(req, id, false);
      const change = parseBody(UpdateSchema, req.body);
      const employee = await service.update(id, mutation.owner, change, mutation.require, async (before, after) => {
        await validatePublicationChange(mutation.owner, before, after);
        await mutation.require();
        await appendAdminAudit({
          admin: 'owner',
          action: 'employee_update',
          target: after.name,
          ip: req.ip,
          detail: {
            id,
            fields: Object.keys(change),
            position: { from: before.position, to: after.position },
            permissions: { from: before.permissions, to: after.permissions },
            reportsTo: { from: before.reportsTo ?? null, to: after.reportsTo ?? null },
            ...(before.avatarBackground !== after.avatarBackground
              ? { avatarBackground: { from: before.avatarBackground ?? null, to: after.avatarBackground ?? null } }
              : {}),
            ...(before.pronouns !== after.pronouns
              ? { pronouns: { from: before.pronouns ?? null, to: after.pronouns ?? null } }
              : {}),
            ...(JSON.stringify(before.voice) !== JSON.stringify(after.voice)
              ? { voice: { from: before.voice ?? null, to: after.voice ?? null } }
              : {}),
          },
        });
      });
      return { employee: presentEmployee(employee) };
    })
  );
  app.put<{ Params: { id: string; tokenId: string } }>('/api/company/employees/:id/publication-tokens/:tokenId', async (req, reply) =>
    run(reply, async () => {
      const { id, tokenId } = req.params;
      const mutation = await employeeMutationAuthority(req, id, false);
      const { enabled } = parseBody(z.object({ enabled: z.boolean() }).strict(), req.body);
      if (!z.string().uuid().safeParse(tokenId).success) throw new CompanyError('Choose a valid PAT identifier', 400);
      const employee = await service.setPublicationTokenGrant(id, mutation.owner, tokenId, enabled, mutation.require, async (before, after) => {
        await validatePublicationChange(mutation.owner, before, after);
        await mutation.require();
        await appendAdminAudit({ admin: 'owner', action: 'employee_update', target: after.name, ip: req.ip,
          detail: { id, fields: ['permissions'], permissions: { from: before.permissions, to: after.permissions } } });
      });
      return { employee: presentEmployee(employee) };
    })
  );
  // Retire an employee whose session is gone, or put a retired one back (owner only; refused with any agent header).
  app.post('/api/company/employees/:id/vacation', async (req, reply) =>
    run(reply, async () => {
      const { id } = req.params as { id: string };
      const owner = ownerFor(req), self = caller(req);
      if (!(verifiedOwner(req) && req.headers['x-reverie-parent-session'] === undefined) && !self)
        throw new CompanyError('Office management permission is required',403);
      const action = service.officeAction(id, owner,
        verifiedOwner(req) && req.headers['x-reverie-parent-session'] === undefined ? undefined : self);
      const { enabled } = parseBody(z.object({ enabled: z.boolean() }).strict(), req.body);
      // A manager cannot close its own authority midway through the stop transaction.
      if (enabled && self && service.view(owner).employees.some(e=>e.id===id && e.sessionId===self))
        throw new CompanyError('Ask another office manager or the owner to put you out of office',409);
      if (!enabled && !wakeEmployee) throw new CompanyError('Employee startup is not ready', 503);
      let employee: CompanyEmployee;
      try {
        employee = await service.setVacation(id, owner, enabled, action.require);
      } catch (error) {
        authority.demandChanged?.();
        if (error instanceof CompanyError || !enabled) throw error;
        // The out-of-office intent is saved before the stop on purpose, so that nothing wakes a laptop whose stop
        // is unknown. A stop that then fails must say that the setting was kept, and what to do about the laptop.
        const saved = service.view(owner).employees.find((e) => e.id === id);
        if (!saved?.onVacation || saved.desiredRunning !== false) throw error;
        throw new CompanyError(
          `${saved.name || 'This employee'} is now marked out of the office, but their laptop could not be stopped ` +
            'from here. The out-of-office setting was kept so that nothing restarts them. Use Rebuild laptop to ' +
            'discard the laptop, or return them to the office.',
          409
        );
      }
      authority.demandChanged?.();
      const current=()=>action.current() && service.view(owner).employees.some(e=>e.id===id &&
        e.onVacation===enabled && e.desiredRunning===!enabled);
      if (!current()) throw new CompanyError('Employee office intent changed',409);
      if (enabled) return { employee };
      await authority.refreshHealth?.();
      if (!current()) throw new CompanyError('Office permission or employee binding changed',409);
      let recovery: CompanyWakeReport;
      try {
        recovery = await wakeEmployee!(id, { explicitStart: true, stillCurrent: current });
      } catch {
        return { employee, startup: { state: 'blocked' as const, reason: 'wake-failed' } };
      }
      if (!current()) throw new CompanyError('Office permission or employee binding changed',409);
      if (recovery.skipped.some(row=>row.employeeId===id && row.reason==='no-owned-session-record') && authority.startEmployee) {
        const result = await authority.startEmployee(id,req,reply,current) as {success?:boolean;error?:string};
        if (!current()) throw new CompanyError('Office permission or employee binding changed',409);
        if (result?.success !== true) return {employee,startup:{state:'blocked' as const,reason:result?.error ?? 'start-unconfirmed'}};
        return {employee,startup:{state:'started' as const}};
      }
      // Persisted intent and an actual successful start are distinct. Return a
      // launch refusal so the UI cannot claim that a disconnected expert started.
      const reason = recovery.skipped.find((entry) => entry.employeeId === id)?.reason;
      const startup = recovery.awakened.includes(id)
        ? { state: 'started' as const }
        : reason
          ? { state: 'blocked' as const, reason }
          : { state: 'already-running' as const };
      return { employee, startup };
    })
  );
  app.post('/api/company/employees/:id/retire', async (req, reply) =>
    run(reply, async () => {
      const { id } = req.params as { id: string };
      const authority = await employeeMutationAuthority(req, id, false);
      const { employee, rooms, failed } = await service.retire(id, authority.owner, authority.require);
      void appendAdminAudit({
        admin: 'owner',
        action: 'employee_retire',
        target: employee.name,
        ip: req.ip,
        detail: { id, sessionId: employee.sessionId, rooms, failed },
      });
      return { employee, rooms, failed };
    })
  );
  app.post('/api/company/employees/:id/restore', async (req, reply) =>
    run(reply, async () => {
      const { id } = req.params as { id: string };
      const authority = await employeeMutationAuthority(req, id, true);
      const by = authority.by;
      const employee = await service.restore(id, authority.owner, authority.require);
      void appendAdminAudit({
        admin: by,
        action: 'employee_restore',
        target: employee.name,
        ip: req.ip,
        detail: { id, sessionId: employee.sessionId },
      });
      return { employee };
    })
  );
  // An agent edits its OWN display name and icon; there is no target in the path, so it can name no
  // one else. "Own" is the session X-Reverie-Parent-Session resolves to within the owner's scope:
  // a hint local agent tooling sets, not authentication. No header, or one that does not resolve,
  // is refused; the owner edits employees through the routes above.
  app.post('/api/company/self', async (req, reply) =>
    run(reply, async () => {
      const self = caller(req);
      if (!self) throw new CompanyError('Only an agent session edits its own profile', 403);
      return { profile: await service.updateSelf(self, ownerFor(req), parseBody(SelfProfileSchema, req.body)) };
    })
  );
  app.post('/api/company/employees/:id/invite', async (req, reply) =>
    run(reply, () => {
      const self = caller(req);
      if (!verifiedOwner(req) && !self)
        throw new CompanyError('Unknown agent session', 403);
      const { id } = req.params as { id: string };
      return { employee: service.invite(id, parseBody(InviteSchema, req.body).roomId, ownerFor(req), self) };
    })
  );
  app.post('/api/company/employees/:id/memories', async (req, reply) =>
    run(reply, async () => {
      ownerOnly(req);
      const { id } = req.params as { id: string };
      const body = parseBody(MemorySchema, req.body);
      return { memory: await service.remember(id, ownerFor(req), body.text, body.kind) };
    })
  );

  // The owner's own picture: owner only to set or clear (a request naming an agent session is refused); the link is kept in the
  // company settings the page already loads, and the image is served with a versioned immutable cache plus an ETag.
  if (ownerAvatars) {
    const key = (req: FastifyRequest): string => ownerAvatarKey(ownerFor(req));
    const ownerImage = async <T>(reply: { code(code: number): unknown }, work: () => Promise<T>) => {
      try {
        return await run(reply, work);
      } catch (error) {
        if (!(error instanceof AvatarError)) throw error;
        reply.code(error.status);
        return { success: false, error: error.message };
      }
    };
    void app.register(async (scope) => {
      scope.addContentTypeParser(
        ['application/octet-stream', 'image/png', 'image/jpeg', 'image/gif', 'image/webp'],
        { parseAs: 'buffer', bodyLimit: MAX_AVATAR_BYTES + 1024 },
        (_req, body, done) => done(null, body)
      );
      scope.post('/api/company/owner/avatar', async (req, reply) =>
        ownerImage(reply, async () => {
          ownerOnly(req);
          checkAvatar(req.body);
          const previous = await ownerAvatars.get(key(req));
          await ownerAvatars.put(key(req), req.body as Buffer);
          try {
            return {
              settings: await service.setOwnerAvatar(
                ownerFor(req),
                ownerAvatarUrl(ownerFor(req), await service.nextOwnerAvatarVersion(ownerFor(req)))
              ),
            };
          } catch (error) {
            if (previous) await ownerAvatars.put(key(req), previous.data);
            else await ownerAvatars.remove(key(req));
            throw error;
          }
        })
      );
    });
    app.delete('/api/company/owner/avatar', async (req, reply) =>
      ownerImage(reply, async () => {
        ownerOnly(req);
        const settings = await service.setOwnerAvatar(ownerFor(req), null);
        await ownerAvatars.remove(key(req));
        return { settings };
      })
    );
    app.get('/api/owner-avatar/:key', async (req, reply) => {
      const stored = (req.params as { key: string }).key === key(req) ? await ownerAvatars.get(key(req)) : undefined;
      if (!stored) return reply.code(404).send({ success: false, error: 'No profile picture' });
      const etag = `"${createHash('sha256').update(stored.data).digest('hex').slice(0, 32)}"`;
      reply
        .header('ETag', etag)
        .header('Cache-Control', 'private, max-age=31536000, immutable')
        .header('X-Content-Type-Options', 'nosniff')
        .header('Content-Security-Policy', "default-src 'none'; sandbox");
      if (req.headers['if-none-match'] === etag) return reply.code(304).send();
      return reply.header('Content-Type', stored.type).send(stored.data);
    });
  }

  if (!avatars) return;
  // Profile images. An agent sets or clears its OWN (the caller rule of /api/company/self); the
  // verified owner
  // may set any agent's. The image is checked by its bytes before anything is recorded or stored.
  // The file is written BEFORE its URL is recorded, so a failed write never leaves a link to nothing;
  // if recording then fails (unknown session, profile cap), the previous image is put back.
  // An employee's image is stored under its employee id, so a new session (plan move, laptop
  // rebuild) never orphans it. A temporary agent has only its session id.
  const ownedEmployees = (req: FastifyRequest, match: (e: { id: string; sessionId: string; avatar?: string }) => boolean) => {
    const state = service.store.snapshot();
    return [...state.employees, ...state.retired].filter(match).map((e) => ({ ...e, mine: e.owner === ownerFor(req) }));
  };
  const imageKey = (req: FastifyRequest, sessionId: string): string =>
    ownedEmployees(req, (e) => e.sessionId === sessionId).find((e) => e.mine)?.id ?? sessionId;
  const setAvatar = async (req: FastifyRequest, sessionId: string, data: unknown) => {
    checkAvatar(data);
    const key = imageKey(req, sessionId);
    const previous = await avatars.get(key);
    await avatars.put(key, data as Buffer);
    try {
      return { profile: await service.setAvatar(sessionId, ownerFor(req), avatarUrl(key, Date.now()), verifiedOwner(req)) };
    } catch (error) {
      if (previous) await avatars.put(key, previous.data);
      else await avatars.remove(key);
      throw error;
    }
  };
  const clearAvatar = async (req: FastifyRequest, sessionId: string) => {
    const key = imageKey(req, sessionId);
    const legacy = avatarKey(ownedEmployees(req, (e) => e.sessionId === sessionId).find((e) => e.mine)?.avatar);
    const result = await service.setAvatar(sessionId, ownerFor(req), null, verifiedOwner(req));
    await avatars.remove(key);
    if (legacy && legacy !== key) await avatars.remove(legacy);
    return { profile: result };
  };
  const self = (req: FastifyRequest): string => {
    const id = caller(req);
    if (!id) throw new CompanyError('Only an agent session edits its own profile', 403);
    return id;
  };
  const avatarTarget = (req: FastifyRequest): string => {
    const { sessionId } = req.params as { sessionId: string };
    const state = service.store.snapshot();
    const employees = [...state.employees, ...state.retired].filter((e) => e.sessionId === sessionId);
    if (employees.length) {
      const owner = ownerFor(req);
      const session = ctx.sessions.get(sessionId);
      if (employees.some((e) => e.owner !== owner) || (session && session.owner !== owner))
        throw Object.assign(new CompanyError('Unknown employee', 404), { statusCode: 404 });
      return sessionId;
    }
    return findSessionOrFail(ctx, sessionId, req).id;
  };
  const agentByOwner = (req: FastifyRequest): string => {
    ownerOnly(req);
    return avatarTarget(req);
  };
  const image = async <T>(reply: { code(code: number): unknown }, work: () => Promise<T>) => {
    try {
      return await run(reply, work);
    } catch (error) {
      if (!(error instanceof AvatarError)) throw error;
      reply.code(error.status);
      return { success: false, error: error.message };
    }
  };
  void app.register(async (scope) => {
    scope.addContentTypeParser(
      ['application/octet-stream', 'image/png', 'image/jpeg', 'image/gif', 'image/webp'],
      { parseAs: 'buffer', bodyLimit: MAX_AVATAR_BYTES + 1024 },
      (_req, body, done) => done(null, body)
    );
    scope.post('/api/company/self/avatar', async (req, reply) =>
      image(reply, () => setAvatar(req, self(req), req.body))
    );
    scope.post('/api/company/agents/:sessionId/avatar', async (req, reply) =>
      image(reply, () => setAvatar(req, agentByOwner(req), req.body))
    );
  });
  app.delete('/api/company/self/avatar', async (req, reply) => image(reply, () => clearAvatar(req, self(req))));
  app.delete('/api/company/agents/:sessionId/avatar', async (req, reply) =>
    image(reply, () => clearAvatar(req, agentByOwner(req)))
  );
  // Any name an employee's image has had (its employee id, a session id it ran in, the key its
  // recorded URL names) serves the image it has now; a foreign employee's is unknown.
  const imageSource = (req: FastifyRequest): string => {
    const { sessionId: id } = req.params as { sessionId: string };
    const named = ownedEmployees(req, (e) => e.id === id || e.sessionId === id || avatarKey(e.avatar) === id);
    if (!named.length) return avatarTarget(req);
    const session = ctx.sessions.get(id);
    if (named.some((e) => !e.mine) || (session && session.owner !== ownerFor(req)))
      throw Object.assign(new CompanyError('Unknown employee', 404), { statusCode: 404 });
    const employee = named[0]!;
    return avatarKey(employee.avatar) ?? employee.id;
  };
  app.get('/api/avatars/:sessionId', async (req, reply) => {
    const stored = await avatars.get(imageSource(req));
    if (!stored) return reply.code(404).send({ success: false, error: 'No profile image' });
    return reply
      .header('Content-Type', stored.type)
      .header('X-Content-Type-Options', 'nosniff')
      .header('Content-Security-Policy', "default-src 'none'; sandbox")
      .header('Cache-Control', 'private, max-age=86400')
      .send(stored.data);
  });
}
