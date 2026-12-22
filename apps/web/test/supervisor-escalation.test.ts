/**
 * The office supervisor's last rung: when its fixed rules have not settled a problem within a bound, the office asks
 * another agent to fix it, under a grant scoped to that one employee and revoked when the escalation closes.
 */
import { mkdtemp, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import Fastify from 'fastify';
import { afterEach, describe, expect, it } from 'vitest';
import { CompanyStore } from '../src/company-store.js';
import { ChatroomStore } from '../src/chatroom-store.js';
import { escalationNotifier } from '../src/supervisor-escalation-office.js';
import { CompanyService, type CompanyServiceDeps } from '../src/company-service.js';
import { EmployeeSchema } from '../src/company-types.js';
import type { SupervisorActionResult, SupervisorAuditEntry, SupervisorReport } from '../src/employee-supervisor.js';
import { OWNER_DECISION_SCREEN } from '../src/employee-supervisor-policy.js';
import type { NativeCrossAccountCopyStep } from '../src/owner-auth/native-module.js';
import {
  SupervisorEscalations,
  typeEscalationKey,
  type EscalationEmployee,
  type EscalationPlanRow,
  type EscalationTerminal,
  type SupervisorEscalationPorts,
} from '../src/supervisor-escalation.js';
import {
  ESCALATION_POLICY,
  EMPTY_ESCALATION_STATE,
  checkPlanChoice,
  chooseFixer,
  escalationBrief,
  escalationPermits,
  escalationRefusal,
  escalationTrigger,
  nextStreak,
  officeSettles,
  redact,
  type EscalationState,
  type FixerCandidate,
  type SupervisorEscalation,
} from '../src/supervisor-escalation-policy.js';
import { SupervisorEscalationStore } from '../src/supervisor-escalation-store.js';
import { MOVE_IN_FLIGHT } from '../src/plan-fallback-policy.js';
import { dockerRecoveryGuidance } from '../src/docker-recovery-guidance.js';
import { registerSupervisorEscalationRoutes } from '../src/web/routes/supervisor-escalation-routes.js';
import { DRAFT, IDLE, MENU, glyph } from './fixtures/claude-model-frames.js';

const MINUTE = 60_000;
const HOUR = 60 * MINUTE;
const T0 = Date.parse('2026-11-27T08:00:00Z');
const STUCK = 'b0000000-0000-4000-8000-00000000000b';
const FIXER = 'a0000000-0000-4000-8000-00000000000a';
const OTHER = 'c0000000-0000-4000-8000-00000000000c';

const cleanups: Array<() => Promise<unknown>> = [];
afterEach(async () => {
  for (const close of cleanups.splice(0).reverse()) await close();
});

function report(employeeId: string, patch: Partial<SupervisorReport> = {}): SupervisorReport {
  return {
    employeeId,
    sessionId: 'session-' + employeeId,
    sessionGeneration: 1,
    condition: 'held-needs-rebuild',
    sentence: `${employeeId} is stuck.`,
    code: 'DOCKER_CONTINUATION_HELD',
    since: T0,
    checkedAt: T0,
    ...patch,
  };
}
const healthy = (employeeId: string, at = T0): SupervisorReport => ({
  employeeId,
  sessionId: 'session-' + employeeId,
  sessionGeneration: 1,
  condition: 'healthy',
  sentence: `${employeeId} is running.`,
  checkedAt: at,
});
function employee(employeeId: string, name: string, patch: Partial<EscalationEmployee> = {}): EscalationEmployee {
  return {
    employeeId,
    sessionId: 'session-' + employeeId,
    sessionGeneration: 1,
    name,
    desiredRunning: true,
    onVacation: false,
    bindingMigration: false,
    model: 'claude-opus-5-5',
    subscription: true,
    planAccountId: 'plan-max',
    harness: 'claude',
    ...patch,
  };
}
const plan = (row: Partial<EscalationPlanRow> & Pick<EscalationPlanRow, 'id' | 'label'>): EscalationPlanRow => ({
  provider: 'anthropic',
  signedIn: true,
  status: 'usable',
  payPerUse: false,
  extraUsage: false,
  ...row,
});
const PLANS: EscalationPlanRow[] = [
  plan({ id: 'plan-max', label: 'Claude Max', usage: 'weekly 100%', notTarget: 'it is near its limit' }),
  plan({ id: 'plan-pro', label: 'Claude Pro', usage: 'weekly 20%' }),
  plan({ id: 'plan-codex', label: 'ChatGPT Pro', provider: 'openai', signedIn: false, status: 'usable' }),
  plan({ id: 'plan-api', label: 'API key', payPerUse: true }),
  plan({ id: 'plan-extra', label: 'Claude Team', extraUsage: true }),
];

/** An office of three: a stuck employee, a healthy idle colleague, and another one. */
function office(options: { state?: EscalationState; idle?: Set<string> } = {}) {
  let ids = 0;
  const w = {
    now: T0,
    ready: true,
    settings: { enabled: true } as { enabled: boolean; employeeId?: string; model?: string },
    employees: [employee(STUCK, 'Burt'), employee(FIXER, 'Ada'), employee(OTHER, 'Cy', { model: 'claude-sonnet-4' })],
    reports: new Map<string, SupervisorReport>([
      [STUCK, report(STUCK)],
      [FIXER, healthy(FIXER)],
      [OTHER, healthy(OTHER)],
    ]),
    idle: options.idle ?? new Set(['session-' + FIXER, 'session-' + OTHER]),
    plans: PLANS,
    chat: new ChatroomStore(),
    notices: [] as Array<{ roomId: string; sessionId: string; text: string }>,
    owner: [] as string[],
    ownerFrom: [] as string[],
    rebuilds: [] as string[],
    rebuildResult: { outcome: 'done', detail: 'rebuilt op-1' } as SupervisorActionResult,
    inputs: [] as string[],
    moves: [] as Array<{ employeeId: string; toAccount: string; reason: string; actor: string; during: boolean }>,
    moveInFlight: undefined as string | undefined,
    moveRefusal: undefined as Error | undefined,
    audits: [] as SupervisorAuditEntry[],
    logs: [] as string[],
    stored: options.state ?? EMPTY_ESCALATION_STATE,
  };
  const ports: SupervisorEscalationPorts = {
    now: () => w.now,
    ready: () => w.ready,
    settings: () => w.settings,
    employees: () => w.employees,
    reports: () => [...w.reports.values()],
    idle: (sessionId) => w.idle.has(sessionId),
    plans: async () => w.plans,
    notice: escalationNotifier({
      openDm: (sessionId, owner) => w.chat.openDm(['user', sessionId], owner).room,
      noticeMember: (roomId, sessionId, text) => w.notices.push({ roomId, sessionId, text }),
    }),
    tellOwner: (_owner, text, from) => {
      w.owner.push(text);
      w.ownerFrom.push(from?.name ?? 'Office supervisor');
    },
    rebuild: async (id) => {
      w.rebuilds.push(id);
      return w.rebuildResult;
    },
    input: async (sessionId, key, current) => {
      if (!current()) return { outcome: 'refused' };
      w.inputs.push(`${sessionId}:${key}`);
      return { outcome: 'done' };
    },
    movePlan: async (input, actor) => {
      if (w.moveRefusal) throw w.moveRefusal;
      // The grant is asked by the move service during the request, as the requester capture does.
      const during = escalations.permitsPlanMove(
        { employeeId: FIXER, sessionId: 'session-' + FIXER, sessionGeneration: 1 },
        input.employeeId,
        input.toAccount
      );
      w.moves.push({ ...input, actor: actor.name, during });
      w.moveInFlight = 'move-1';
      return { id: 'move-1', phase: 'checking' };
    },
    moveInFlight: () => w.moveInFlight,
    newId: () => `e${String(++ids).padStart(7, '0')}-0000-4000-8000-000000000000`,
    load: () => w.stored,
    save: async (state) => {
      w.stored = JSON.parse(JSON.stringify(state)) as EscalationState;
    },
    audit: (entry) => void w.audits.push(entry),
    log: (line) => void w.logs.push(line),
  };
  const escalations = new SupervisorEscalations(ports);
  const tick = async (minutes = 0) => {
    w.now += minutes * MINUTE;
    for (const [id, row] of w.reports) w.reports.set(id, { ...row, checkedAt: w.now });
    await escalations.tick();
  };
  const fixer = { employeeId: FIXER, sessionId: 'session-' + FIXER, sessionGeneration: 1 };
  const agent = { kind: 'agent' as const, binding: fixer };
  const open = () => w.stored.escalations.find((row) => row.closedAt === undefined);
  return { w, ports, escalations, tick, fixer, agent, open };
}

describe('when an escalation opens', () => {
  it('never escalates a healthy, owner-stopped or in-progress employee, or one whose step is running', () => {
    for (const condition of ['healthy', 'owner-stopped', 'starting', 'move-in-progress'] as const)
      expect(
        escalationTrigger(report(STUCK, { condition, needsHuman: 'x' }), undefined, T0 + 10 * HOUR)
      ).toBeUndefined();
    const running = report(STUCK, { last: { action: 'rebuild-laptop', at: T0, outcome: 'issued' } });
    expect(escalationTrigger(running, undefined, T0 + 10 * HOUR)).toBeUndefined();
  });

  it('asks once a report that needs a person has stood five minutes', () => {
    const needs = report(STUCK, { needsHuman: 'Sign in the plan.' });
    expect(escalationTrigger(needs, undefined, T0 + 4 * MINUTE)).toBeUndefined();
    expect(escalationTrigger(needs, undefined, T0 + 5 * MINUTE)).toBe('needs-human');
  });

  it('asks after thirty minutes with no step left in this round, and after two hours otherwise', () => {
    const idle = report(STUCK);
    expect(escalationTrigger(idle, undefined, T0 + 29 * MINUTE)).toBeUndefined();
    expect(escalationTrigger(idle, undefined, T0 + 30 * MINUTE)).toBe('stood');
    const stepping = report(STUCK, { next: { action: 'rebuild-laptop', at: T0 + HOUR } });
    expect(escalationTrigger(stepping, undefined, T0 + 119 * MINUTE)).toBeUndefined();
    expect(escalationTrigger(stepping, undefined, T0 + 2 * HOUR)).toBe('stood');
  });

  it('asks after three steps in a row that were refused or failed, counting each step once', () => {
    let streak: ReturnType<typeof nextStreak>;
    const step = (at: number, outcome: 'refused' | 'failed' | 'done' | 'busy') =>
      report(STUCK, { last: { action: 'resend-continuation', at, outcome, detail: 'DOCKER_X' } });
    streak = nextStreak(undefined, step(T0, 'refused'));
    streak = nextStreak(streak, step(T0, 'refused')); // the same step read again
    streak = nextStreak(streak, step(T0 + 1, 'busy')); // tried nothing
    streak = nextStreak(streak, step(T0 + 2, 'failed'));
    expect(streak?.count).toBe(2);
    expect(
      escalationTrigger(report(STUCK, { next: { action: 'resend-continuation', at: T0 } }), streak, T0 + MINUTE)
    ).toBeUndefined();
    streak = nextStreak(streak, step(T0 + 3, 'refused'));
    expect(
      escalationTrigger(report(STUCK, { next: { action: 'resend-continuation', at: T0 } }), streak, T0 + MINUTE)
    ).toBe('failed-steps');
    expect(nextStreak(streak, step(T0 + 4, 'done'))?.count).toBe(0);
  });

  it('keeps one open escalation per employee, two across the office, and a cooldown for the same problem', () => {
    const open = (employeeId: string) => ({ employeeId, closedAt: undefined }) as unknown as SupervisorEscalation;
    const base = { ...EMPTY_ESCALATION_STATE };
    expect(escalationRefusal({ ...base, escalations: [open(STUCK)] }, STUCK, 'f', T0)).toBe('open');
    expect(escalationRefusal({ ...base, escalations: [open(FIXER), open(OTHER)] }, STUCK, 'f', T0)).toBe(
      'office-limit'
    );
    const cooled = { ...base, cooldowns: [{ employeeId: STUCK, fingerprint: 'f', until: T0 + HOUR }] };
    expect(escalationRefusal(cooled, STUCK, 'f', T0)).toBe('cooldown');
    expect(escalationRefusal(cooled, STUCK, 'g', T0)).toBeUndefined();
    expect(escalationRefusal(cooled, STUCK, 'f', T0 + HOUR)).toBeUndefined();
  });
});

describe('who is asked', () => {
  const candidate = (employeeId: string, patch: Partial<FixerCandidate> = {}): FixerCandidate => ({
    employeeId,
    sessionId: 's-' + employeeId,
    sessionGeneration: 1,
    name: employeeId,
    inOffice: true,
    condition: 'healthy',
    healthySince: T0,
    idle: true,
    model: 'claude-sonnet-4',
    subscription: true,
    engaged: false,
    ...patch,
  });
  const target = { employeeId: 'stuck' };

  it('asks the designated employee when it is healthy and idle, and otherwise the best one', () => {
    const rows = [candidate('a'), candidate('b', { model: 'claude-opus-5-5' }), candidate('c')];
    expect(chooseFixer(rows, target, { employeeId: 'c' })?.employeeId).toBe('c');
    expect(
      chooseFixer([...rows.slice(0, 2), candidate('c', { idle: false })], target, { employeeId: 'c' })?.employeeId
    ).toBe('b');
    expect(chooseFixer(rows, target, {})?.employeeId).toBe('b');
    expect(chooseFixer(rows, target, { model: 'claude-sonnet-4' })?.employeeId).toBe('a');
  });

  it('never asks the employee itself, an unhealthy, busy, engaged or paid-endpoint agent, or one out of the office', () => {
    const rows = [
      candidate('stuck'),
      candidate('a', { condition: 'viewer-lost' }),
      candidate('b', { idle: false }),
      candidate('c', { engaged: true }),
      candidate('d', { subscription: false }),
      candidate('e', { inOffice: false }),
      candidate('f', { owner: 'someone-else' }),
    ];
    expect(chooseFixer(rows, target, {})).toBeUndefined();
  });
});

describe('the grant', () => {
  const escalation = (patch: Partial<SupervisorEscalation> = {}): SupervisorEscalation => ({
    id: 'e1',
    employeeId: STUCK,
    employeeName: 'Burt',
    sessionId: 'session-' + STUCK,
    sessionGeneration: 1,
    fingerprint: 'f',
    condition: 'held-needs-rebuild',
    sentence: 'Burt is stuck.',
    trigger: 'stood',
    openedAt: T0,
    deadlineAt: T0 + 2 * HOUR,
    fixer: { employeeId: FIXER, sessionId: 'session-' + FIXER, sessionGeneration: 1, name: 'Ada' },
    grant: { id: 'g1', permissions: ['recoverEmployees', 'manageModels', 'movePlan', 'input', 'rebuild'] },
    before: [],
    steps: [],
    ...patch,
  });
  const fixer = { employeeId: FIXER, sessionId: 'session-' + FIXER, sessionGeneration: 1 };

  it('lets exactly the agent it was granted to act on exactly the one employee', () => {
    for (const permission of ['recoverEmployees', 'manageModels', 'input', 'rebuild'] as const)
      expect(escalationPermits(escalation(), fixer, STUCK, permission)).toBe(true);
    expect(escalationPermits(escalation(), fixer, OTHER, 'recoverEmployees')).toBe(false);
    expect(escalationPermits(escalation(), { ...fixer, sessionGeneration: 2 }, STUCK, 'recoverEmployees')).toBe(false);
    expect(escalationPermits(escalation(), { ...fixer, sessionId: 'other' }, STUCK, 'recoverEmployees')).toBe(false);
    expect(escalationPermits(escalation({ closedAt: T0 }), fixer, STUCK, 'recoverEmployees')).toBe(false);
    expect(
      escalationPermits(escalation({ grant: { id: 'g', permissions: [], revokedAt: T0 } }), fixer, STUCK, 'input')
    ).toBe(false);
  });

  it('moves the employee only to the plan recorded as the choice, while signed in, and only as its own request', () => {
    const signedIn = (id: string) => id === 'plan-pro';
    const moving = true;
    expect(escalationPermits(escalation(), fixer, STUCK, 'movePlan', { toAccount: 'plan-pro', signedIn, moving })).toBe(
      false
    );
    const chosen = escalation({
      planChoice: { at: T0, accountId: 'plan-pro', label: 'Claude Pro', reason: 'room left' },
    });
    expect(escalationPermits(chosen, fixer, STUCK, 'movePlan', { toAccount: 'plan-pro', signedIn, moving })).toBe(true);
    // A move the agent forces past the escalation's own request (and so past the plan fallback) is refused.
    expect(escalationPermits(chosen, fixer, STUCK, 'movePlan', { toAccount: 'plan-pro', signedIn })).toBe(false);
    expect(escalationPermits(chosen, fixer, STUCK, 'movePlan', { toAccount: 'plan-max', signedIn, moving })).toBe(
      false
    );
    expect(
      escalationPermits(chosen, fixer, STUCK, 'movePlan', { toAccount: 'plan-pro', signedIn: () => false, moving })
    ).toBe(false);
  });

  it("stands in for the recovery and model permissions in the company's own checks, for that employee only", async () => {
    const directory = await mkdtemp(join(tmpdir(), 'escalation-company-'));
    cleanups.push(() => rm(directory, { recursive: true, force: true }));
    const store = new CompanyStore(join(directory, 'company.json'));
    await store.init();
    const f = office();
    const sessions = new Map(
      [STUCK, FIXER, OTHER].map((id) => [`session-${id}`, { id: `session-${id}`, name: id, owner: undefined }])
    );
    const company = new CompanyService(store, {
      getSession: (id: string) => sessions.get(id),
      chatrooms: { rooms: () => [] },
      research: {},
      escalationGrant: (actor, target, permission) => f.escalations.permits(actor, target, permission),
      escalationScope: (actor) => f.escalations.grantScope(actor),
      escalationPlanMove: (actor, target, to) => f.escalations.permitsPlanMove(actor, target, to),
    } as unknown as CompanyServiceDeps);
    await store.update((state) => {
      for (const [id, name] of [
        [STUCK, 'Burt'],
        [FIXER, 'Ada'],
        [OTHER, 'Cy'],
      ] as const)
        state.employees.push(
          EmployeeSchema.parse({
            id,
            name,
            icon: 'X',
            position: 'Engineer',
            expertise: ['systems'],
            sessionId: 'session-' + id,
            createdAt: 1,
            desiredRunning: true,
          })
        );
    });
    const refuse = (work: () => unknown) => {
      try {
        work();
      } catch (error) {
        return (error as Error).message;
      }
      return 'allowed';
    };
    // Without an escalation the colleague holds no permission at all.
    expect(refuse(() => company.recoveryAction(STUCK, undefined, 'session-' + FIXER))).toBe(
      'Employee recovery permission is required'
    );
    await f.tick(31);
    expect(f.open()?.fixer.employeeId).toBe(FIXER);
    expect(refuse(() => company.recoveryAction(STUCK, undefined, 'session-' + FIXER).require())).toBe('allowed');
    expect(refuse(() => company.modelAction(STUCK, undefined, 'session-' + FIXER).require())).toBe('allowed');
    // The pool every laptop shares is never reached through it: the supervisor repairs that by itself.
    expect(refuse(() => company.sharedPoolRecoveryAction(STUCK, undefined, 'session-' + FIXER))).toBe(
      'Employee recovery permission is required (SUPERVISOR_ESCALATION_SCOPE: your escalation grant covers only Burt)'
    );
    // Attendance is never granted, and nobody else is reachable through it.
    expect(refuse(() => company.officeAction(STUCK, undefined, 'session-' + FIXER))).toBe(
      'Office management permission is required (SUPERVISOR_ESCALATION_SCOPE: your escalation grant covers only Burt)'
    );
    expect(refuse(() => company.recoveryAction(OTHER, undefined, 'session-' + FIXER))).toContain(
      'SUPERVISOR_ESCALATION_SCOPE: your escalation grant covers only Burt'
    );
    expect(refuse(() => company.recoveryAction(STUCK, undefined, 'session-' + OTHER))).toBe(
      'Employee recovery permission is required'
    );
    // No plan move before a choice is recorded.
    expect(company.escalationPlanMove('session-' + FIXER, STUCK, 'plan-pro')).toBe(false);
    // The grant is revoked when the escalation closes: the action captured before refuses its next effect.
    const action = company.recoveryAction(STUCK, undefined, 'session-' + FIXER);
    await f.escalations.close(f.open()!.id, f.agent, 'fixed', 'woke the laptop');
    expect(refuse(() => action.require())).toBe('Recovery permission or employee binding changed');
    expect(refuse(() => company.recoveryAction(STUCK, undefined, 'session-' + FIXER))).toBe(
      'Employee recovery permission is required'
    );
  });
});

describe('an escalation, start to finish', () => {
  it('sends one private pointer for the longest-standing problem without creating a channel', async () => {
    const f = office();
    const dm = f.w.chat.openDm(['user', f.fixer.sessionId], undefined).room;
    await f.tick(29);
    expect(f.open()).toBeUndefined();
    await f.tick(1);
    const opened = f.open()!;
    expect(opened).toMatchObject({ employeeId: STUCK, trigger: 'stood', fixer: { employeeId: FIXER, name: 'Ada' } });
    expect(f.w.chat.list()).toEqual([dm]);
    expect(opened).not.toHaveProperty('roomId');
    expect(f.w.notices).toHaveLength(1);
    expect(f.w.notices[0]).toMatchObject({ roomId: dm.id, sessionId: f.fixer.sessionId });
    expect(f.w.notices[0]!.text).toContain(`reverie agent escalation show ${opened.id}`);
    expect(f.w.notices[0]!.text).toContain(`reverie agent api GET /api/company/escalations/${opened.id}`);
    expect(f.w.notices[0]!.text).not.toContain('plan-pro');
    expect(f.escalations.read(opened.id, f.agent).brief).toContain(`POST /api/company/escalations/${opened.id}/close`);
    expect(f.w.audits.map((row) => row.action)).toEqual(['supervisor_escalation_open', 'supervisor_escalation_grant']);
    expect(f.w.audits.every((row) => row.admin === 'office supervisor')).toBe(true);
    expect(f.escalations.forEmployee(STUCK)).toMatchObject({ state: 'open', fixer: { name: 'Ada' } });
    // Still one, however long it stands.
    await f.tick(5);
    expect(f.w.stored.escalations).toHaveLength(1);
    expect(f.w.notices).toHaveLength(1);
  });

  it('waits when nobody healthy and idle can be asked, and says so in the log once an hour', async () => {
    const f = office({ idle: new Set() });
    await f.tick(31);
    await f.tick(1);
    expect(f.open()).toBeUndefined();
    expect(f.w.logs.filter((line) => line.includes('no colleague is healthy, idle and on a plan'))).toHaveLength(1);
    f.w.idle.add('session-' + OTHER);
    await f.tick(1);
    expect(f.open()?.fixer.name).toBe('Cy');
  });

  it('revokes the grant after ten healthy minutes and reuses the same DM across incidents', async () => {
    const f = office();
    await f.tick(30);
    const id = f.open()!.id;
    f.w.reports.set(STUCK, healthy(STUCK, f.w.now));
    await f.tick(5);
    expect(f.open()).toBeDefined();
    f.w.reports.set(STUCK, report(STUCK)); // a relapse starts the ten minutes again
    await f.tick(1);
    f.w.reports.set(STUCK, healthy(STUCK, f.w.now));
    await f.tick(1);
    await f.tick(9);
    expect(f.open()).toBeDefined();
    await f.tick(1);
    const closed = f.w.stored.escalations.find((row) => row.id === id)!;
    expect(closed).toMatchObject({ outcome: 'recovered', grant: { revokedAt: f.w.now } });
    expect(f.escalations.permits(f.fixer, STUCK, 'recoverEmployees')).toBe(false);
    expect(f.w.notices.at(-1)?.text).toContain('grant for Burt has ended');
    expect(f.w.audits.map((row) => row.action)).toContain('supervisor_escalation_grant_revoked');
    // The same problem is not escalated again for six hours.
    f.w.reports.set(STUCK, report(STUCK, { since: f.w.now }));
    await f.tick(31);
    expect(f.open()).toBeUndefined();
    await f.tick(6 * 60);
    expect(f.open()).toBeDefined();
    expect(f.w.chat.list()).toHaveLength(1);
    expect(f.w.chat.list()[0]).toMatchObject({ kind: 'dm' });
    expect(f.w.chat.list()[0]!.archivedAt).toBeUndefined();
    expect(new Set(f.w.notices.map((notice) => notice.roomId)).size).toBe(1);
  });

  it('closes on the agent report; needs-owner tells the owner once and waits a day', async () => {
    const f = office();
    await f.tick(30);
    const id = f.open()!.id;
    await expect(
      f.escalations.close(id, { kind: 'agent', binding: { ...f.fixer, sessionGeneration: 9 } }, 'fixed', 'x')
    ).rejects.toMatchObject({
      code: 'ESCALATION_NOT_GRANTED',
    });
    await f.escalations.close(id, f.agent, 'needs-owner', 'the plan needs a new sign-in on the provider page');
    expect(f.w.owner).toEqual([expect.stringContaining('the plan needs a new sign-in on the provider page')]);
    expect(f.w.ownerFrom).toEqual(['Ada']);
    await expect(f.escalations.close(id, f.agent, 'fixed', 'again')).rejects.toMatchObject({
      code: 'ESCALATION_CLOSED',
    });
    await f.tick(6 * 60 + 1);
    expect(f.open()).toBeUndefined();
    await f.tick(18 * 60);
    expect(f.open()).toBeDefined();
    expect(f.w.owner).toHaveLength(1);
  });

  it('does not escalate the same employee again soon after a timeout, though the problem’s code drifted', async () => {
    const f = office();
    await f.tick(30);
    // The same employee, still not healthy, under another code: a new problem by its fingerprint. The escalation
    // changed something, so it is not one that did nothing (see `an escalation that changed nothing`).
    f.w.reports.set(STUCK, report(STUCK, { code: 'DOCKER_CONTINUATION_OTHER', since: f.w.now }));
    await f.tick(120);
    expect(f.w.stored.escalations[0]).toMatchObject({ outcome: 'timed-out' });
    await f.tick(31);
    expect(f.open()).toBeUndefined();
    await f.tick(88);
    expect(f.open()).toBeUndefined();
    // Two hours after it closed, the floor is over.
    await f.tick(2);
    expect(f.open()).toBeDefined();
    expect(f.w.stored.escalations).toHaveLength(2);
  });

  it('keeps a day’s floor for the employee after the agent said only the owner can settle it', async () => {
    const f = office();
    await f.tick(30);
    await f.escalations.close(f.open()!.id, f.agent, 'needs-owner', 'only the owner can renew the plan');
    f.w.reports.set(STUCK, report(STUCK, { code: 'DOCKER_CONTINUATION_OTHER', since: f.w.now }));
    await f.tick(23 * 60);
    expect(f.open()).toBeUndefined();
    await f.tick(61);
    expect(f.open()).toBeDefined();
  });

  it('closes after two hours, when the agent goes away, and when the owner stops the employee', async () => {
    const timed = office();
    await timed.tick(30);
    await timed.tick(119);
    expect(timed.open()).toBeDefined();
    await timed.tick(1);
    expect(timed.w.stored.escalations[0]).toMatchObject({ outcome: 'timed-out' });

    const lost = office();
    await lost.tick(30);
    lost.w.employees = lost.w.employees.map((row) =>
      row.employeeId === FIXER ? { ...row, sessionGeneration: 2 } : row
    );
    await lost.tick(1);
    expect(lost.w.stored.escalations[0]).toMatchObject({ outcome: 'fixer-lost' });
    expect(lost.w.notices).toHaveLength(1); // No closure message to the replacement session.
    // Another colleague is asked after a short wait.
    await lost.tick(31);
    expect(lost.open()?.fixer.name).toBe('Cy');

    const stopped = office();
    await stopped.tick(30);
    stopped.w.employees = stopped.w.employees.map((row) =>
      row.employeeId === STUCK ? { ...row, desiredRunning: false } : row
    );
    await stopped.tick(1);
    expect(stopped.w.stored.escalations[0]).toMatchObject({ outcome: 'withdrawn' });

    const off = office();
    await off.tick(30);
    off.w.settings = { enabled: false };
    await off.tick(1);
    expect(off.w.stored.escalations[0]).toMatchObject({ outcome: 'switched-off' });
    expect(off.escalations.permits(off.fixer, STUCK, 'input')).toBe(false);
  });

  it('keeps an open escalation and its grant across an office restart, briefing an agent that was not yet briefed', async () => {
    const before = office();
    await before.tick(30);
    const saved = before.w.stored;
    const after = office({ state: saved });
    after.w.now = before.w.now + MINUTE;
    expect(after.escalations.permits(after.fixer, STUCK, 'rebuild')).toBe(true);
    await after.tick(0);
    expect(after.w.notices).toHaveLength(0);
    // The binding the grant names is checked against the live employee, not renewed by the restart.
    after.w.employees = after.w.employees.map((row) => (row.employeeId === FIXER ? { ...row, sessionId: 'new' } : row));
    expect(after.escalations.permits(after.fixer, STUCK, 'rebuild')).toBe(false);

    const unbriefed: EscalationState = {
      ...saved,
      escalations: saved.escalations.map(({ briefedAt: _b, ...row }) => row),
    };
    const resumed = office({ state: unbriefed });
    resumed.w.now = before.w.now + MINUTE;
    await resumed.tick(0);
    expect(resumed.w.notices).toHaveLength(1);
    expect(resumed.w.chat.list().map((room) => room.kind)).toEqual(['dm']);
  });

  it('refuses a DM owned by another office and retries the private brief when the route is available', async () => {
    const f = office();
    const foreign = f.w.chat.openDm(['user', f.fixer.sessionId], 'another-owner').room;
    await f.tick(30);
    expect(f.open()?.briefedAt).toBeUndefined();
    expect(f.w.notices).toEqual([]);
    expect(f.w.chat.list()).toEqual([foreign]);
    f.w.chat.delete(foreign.id);
    await f.tick(1);
    await f.tick(1);
    expect(f.w.notices).toHaveLength(1);
    expect(f.w.chat.list().map((room) => room.kind)).toEqual(['dm']);
  });

  it('discards channel references without losing the grant or case history', async () => {
    const directory = await mkdtemp(join(tmpdir(), 'escalation-store-'));
    cleanups.push(() => rm(directory, { recursive: true, force: true }));
    const f = office();
    await f.tick(30);
    const store = new SupervisorEscalationStore(join(directory, 'escalations.json'));
    await store.save(f.w.stored);
    expect(store.load()).toEqual(f.w.stored);
    await store.save({
      ...f.w.stored,
      escalations: f.w.stored.escalations.map((row) => ({ ...row, roomId: 'deleted' })),
    });
    expect(store.load()).toEqual(f.w.stored);
    expect(new SupervisorEscalationStore(join(directory, 'missing.json')).load()).toEqual(EMPTY_ESCALATION_STATE);
  });
});

describe('what the agent may do', () => {
  it('grants one step for the observed Copy selection on the original employee binding', async () => {
    const f = office();
    f.w.reports.set(STUCK, report(STUCK, {
      code: OWNER_DECISION_SCREEN, condition: 'needs-owner', needsHuman: 'A provider decision is waiting.',
    }));
    let step: NativeCrossAccountCopyStep = {
      screen: 'claude-cross-account-resume', label: 'Copy the conversation', selection: 'exitclaudecode', key: '\x1b[B',
    };
    const writes: string[] = [];
    f.ports.captureCopyDecision = sessionId => {
      expect(sessionId).toBe('session-' + STUCK);
      return {
        read: () => step,
        press: async (accepted, current) => {
          if (!current()) return 'refused';
          writes.push(accepted.selection);
          return 'written';
        },
      };
    };
    await f.tick(5);
    const id = f.open()!.id;
    const first = f.escalations.read(id, f.agent).decision!;
    expect(first).toMatchObject({ prompt: 'Copy the conversation', choice: 'copy' });
    expect(f.escalations.read(id, { kind: 'owner' }).decision).toBeUndefined();
    const restarted = new SupervisorEscalations(f.ports);
    expect(restarted.read(id, f.agent).decision).toBeUndefined();
    expect(await restarted.copyDecision(id, f.agent, first.decisionId)).toMatchObject({ outcome: 'refused' });

    step = { ...step, selection: 'changelogin' };
    expect(await f.escalations.copyDecision(id, f.agent, first.decisionId)).toMatchObject({ outcome: 'refused' });
    expect(writes).toEqual([]);
    const second = f.escalations.read(id, f.agent).decision!;
    expect(second.decisionId).not.toBe(first.decisionId);
    expect(await f.escalations.copyDecision(id, f.agent, second.decisionId)).toMatchObject({ outcome: 'done' });
    expect(await f.escalations.copyDecision(id, f.agent, second.decisionId)).toMatchObject({ outcome: 'refused' });
    expect(f.escalations.read(id, f.agent).decision).toBeUndefined();

    step = { ...step, selection: 'copyto', key: '\r' };
    const confirm = f.escalations.read(id, f.agent).decision!;
    const target = f.w.employees[0]!;
    f.w.employees[0] = { ...target, sessionGeneration: target.sessionGeneration + 1 };
    expect(await f.escalations.copyDecision(id, f.agent, confirm.decisionId)).toMatchObject({ outcome: 'refused' });
    expect(writes).toEqual(['changelogin']);
    expect(f.w.audits.map(row => row.action)).toContain('supervisor_escalation_decision_copy');
  });

  it('rechecks the decision grant after the write has been queued', async () => {
    const f = office();
    f.w.reports.set(STUCK, report(STUCK, {
      code: OWNER_DECISION_SCREEN, condition: 'needs-owner', needsHuman: 'A provider decision is waiting.',
    }));
    let release = () => {};
    const queued = new Promise<void>(resolve => { release = resolve; });
    let actions = 0;
    f.ports.captureCopyDecision = () => ({
      read: () => ({
        screen: 'claude-cross-account-resume', label: 'Copy the conversation', selection: 'copyto', key: '\r',
      }),
      press: async (_step, current) => {
        await queued;
        if (!current()) return 'refused';
        actions++;
        return 'written';
      },
    });
    await f.tick(5);
    const id = f.open()!.id;
    const decision = f.escalations.read(id, f.agent).decision!;
    const issued = f.escalations.copyDecision(id, f.agent, decision.decisionId);
    expect((await f.escalations.copyDecision(id, f.agent, decision.decisionId)).outcome).toBe('refused');
    await f.escalations.close(id, { kind: 'owner' }, 'fixed', 'Resolved at the console');
    release();
    expect((await issued).outcome).toBe('refused');
    expect(actions).toBe(0);
  });

  it('has compact or escape typed, and asks for the supervisor rebuild, recording each', async () => {
    const f = office();
    await f.tick(30);
    const id = f.open()!.id;
    expect(f.escalations.typing()).toBeUndefined();
    const input = f.ports.input;
    f.ports.input = async (sessionId, key, current) => {
      // An office restart now would cut the key off.
      expect(f.escalations.typing()).toBe('a key an escalation asked for that is being typed');
      return input(sessionId, key, current);
    };
    expect(await f.escalations.input(id, f.agent, 'compact')).toEqual({ outcome: 'done' });
    expect(f.escalations.typing()).toBeUndefined();
    expect(await f.escalations.rebuild(id, f.agent)).toEqual({ outcome: 'done', detail: 'rebuilt op-1' });
    expect(f.w.inputs).toEqual(['session-' + STUCK + ':compact']);
    expect(f.w.rebuilds).toEqual([STUCK]);
    const kinds = f.w.stored.escalations[0]!.steps.map((step) => step.kind);
    expect(kinds).toEqual(expect.arrayContaining(['input-compact', 'rebuild', 'grant-used']));
    expect(f.w.audits.map((row) => row.action)).toEqual(
      expect.arrayContaining([
        'supervisor_escalation_input_compact',
        'supervisor_escalation_rebuild',
        'supervisor_escalation_grant_used',
      ])
    );
    // Nobody else acts on it, and the owner only reads and closes.
    const other = {
      kind: 'agent' as const,
      binding: { employeeId: OTHER, sessionId: 'session-' + OTHER, sessionGeneration: 1 },
    };
    await expect(f.escalations.input(id, other, 'compact')).rejects.toMatchObject({ code: 'ESCALATION_NOT_GRANTED' });
    await expect(f.escalations.rebuild(id, { kind: 'owner' })).rejects.toMatchObject({ code: 'ESCALATION_AGENT_ONLY' });
    expect(f.escalations.read(id, { kind: 'owner' }).brief).toContain('Burt');
  });

  it.each(['expired', 'successor'])('refuses a key when the prepared grant becomes %s', async (change) => {
    const f = office();
    await f.tick(30);
    const escalation = f.open()!;
    const input = f.ports.input;
    f.ports.input = async (sessionId, key, current) => {
      await Promise.resolve();
      if (change === 'expired') f.w.now = escalation.deadlineAt;
      else f.w.employees[0] = { ...f.w.employees[0]!, sessionGeneration: 2 };
      return input(sessionId, key, current);
    };
    expect(await f.escalations.input(escalation.id, f.agent, 'compact')).toEqual({ outcome: 'refused' });
    expect(f.w.inputs).toEqual([]);
  });

  it('acts on nobody who is healthy again: no key, no rebuild and no plan move while the escalation waits', async () => {
    const f = office();
    await f.tick(30);
    const id = f.open()!.id;
    await f.escalations.choosePlan(id, f.agent, { accountId: 'plan-pro', reason: 'Pro has room' });
    const actor = (name: string) => ({ name, executor: () => ({}) as never });
    const refusedAll = async () => {
      await expect(f.escalations.input(id, f.agent, 'compact')).rejects.toMatchObject({
        code: 'ESCALATION_EMPLOYEE_HEALTHY',
      });
      await expect(f.escalations.rebuild(id, f.agent)).rejects.toMatchObject({ code: 'ESCALATION_EMPLOYEE_HEALTHY' });
      await expect(
        f.escalations.movePlan(id, f.agent, { accountId: 'plan-pro', reason: 'room' }, actor)
      ).rejects.toMatchObject({ code: 'ESCALATION_EMPLOYEE_HEALTHY' });
    };
    // The report says healthy now, before the escalation's own pass has seen it.
    f.w.reports.set(STUCK, healthy(STUCK, f.w.now));
    await refusedAll();
    // The escalation's healthy clock runs: it stays open to see that it holds, and still nothing is done.
    await f.tick(1);
    expect(f.open()?.healthySince).toBeDefined();
    await refusedAll();
    expect([f.w.inputs, f.w.rebuilds, f.w.moves]).toEqual([[], [], []]);
    // The agent may still read and report back.
    expect(f.escalations.read(id, f.agent).brief).toContain('Burt');
    await f.escalations.close(id, f.agent, 'fixed', 'healthy again');
  });

  it('chooses among the plans the office has: never one that is not signed in, and tells the owner once of a better one', async () => {
    expect(
      checkPlanChoice(
        PLANS.map((p) => ({ ...p, current: false })),
        { accountId: 'plan-codex', reason: 'x' }
      )
    ).toMatchObject({
      ok: false,
      code: 'ESCALATION_PLAN_NOT_SIGNED_IN',
    });
    expect(checkPlanChoice([], { accountId: 'plan-pro', reason: 'x' })).toMatchObject({
      code: 'ESCALATION_PLAN_UNKNOWN',
    });
    expect(
      checkPlanChoice(
        PLANS.map((p) => ({ ...p, current: false })),
        {
          accountId: 'plan-pro',
          reason: 'x',
          better: { label: 'Max 20x', url: 'http://example.com', reason: 'y' },
        }
      )
    ).toMatchObject({ code: 'ESCALATION_PLAN_LINK' });

    const f = office();
    await f.tick(30);
    const id = f.open()!.id;
    await expect(
      f.escalations.choosePlan(id, f.agent, { accountId: 'plan-codex', reason: 'best for code' })
    ).rejects.toMatchObject({
      code: 'ESCALATION_PLAN_NOT_SIGNED_IN',
    });
    const better = {
      label: 'Claude Max 20x',
      url: 'https://www.anthropic.com/pricing',
      reason: 'four times the weekly room',
    };
    const choice = await f.escalations.choosePlan(id, f.agent, {
      accountId: 'plan-pro',
      reason: 'Max is at its weekly limit; Pro has room',
      better,
    });
    expect(choice).toMatchObject({ accountId: 'plan-pro', label: 'Claude Pro', better, ownerTold: true });
    expect(f.w.owner).toEqual([expect.stringContaining('https://www.anthropic.com/pricing')]);
    expect(f.w.owner[0]).toContain('Meanwhile Burt uses Claude Pro');
    // The agent's words and link are shown as the agent's message, never the office supervisor's.
    expect(f.w.ownerFrom).toEqual(['Ada']);
    // Choosing again with the same advice tells nobody twice.
    await f.escalations.choosePlan(id, f.agent, { accountId: 'plan-pro', reason: 'still', better });
    expect(f.w.owner).toHaveLength(1);
    // A recorded choice alone opens no move: only the escalation's own request through the plan fallback does.
    expect(f.escalations.permitsPlanMove(f.fixer, STUCK, 'plan-pro')).toBe(false);
    expect(f.escalations.forEmployee(STUCK)?.planChoice).toMatchObject({ accountId: 'plan-pro' });
  });

  it('takes a better-plan link only to a provider’s own domain', () => {
    const plans = PLANS.map((p) => ({ ...p, current: false }));
    const link = (url: string) =>
      checkPlanChoice(plans, { accountId: 'plan-pro', reason: 'x', better: { label: 'Max', url, reason: 'y' } });
    for (const url of [
      'https://www.anthropic.com/pricing',
      'https://claude.com/pricing',
      'https://openai.com/chatgpt/pricing',
      'https://chatgpt.com/pricing',
      'https://gemini.google.com/subscriptions',
    ])
      expect(link(url)).toMatchObject({ ok: true });
    for (const url of [
      'https://example.com/pricing',
      'https://anthropic.com.example.net/pricing',
      'https://notanthropic.com/pricing',
      'https://www.anthropic.com:8443/pricing',
      'https://user@anthropic.com/pricing',
      'http://www.anthropic.com/pricing',
      'https://claude.ai.example.com/upgrade',
    ])
      expect(link(url)).toMatchObject({ ok: false, code: 'ESCALATION_PLAN_LINK' });
  });

  it('never chooses a plan billed per use or one where extra usage was seen', async () => {
    const f = office();
    await f.tick(30);
    const id = f.open()!.id;
    for (const accountId of ['plan-api', 'plan-extra'])
      await expect(f.escalations.choosePlan(id, f.agent, { accountId, reason: 'x' })).rejects.toMatchObject({
        code: 'ESCALATION_PLAN_SPENDS_MONEY',
      });
  });

  it('moves the employee through the plan fallback to the recorded plan, and keeps the grant while the move runs', async () => {
    const f = office();
    await f.tick(30);
    const id = f.open()!.id;
    const actor = (name: string, current: () => boolean) => ({
      name,
      executor: () => {
        if (!current()) throw new Error('grant gone');
        return {} as never;
      },
    });
    await expect(
      f.escalations.movePlan(id, f.agent, { accountId: 'plan-pro', reason: 'room' }, actor)
    ).rejects.toMatchObject({
      code: 'ESCALATION_PLAN_NOT_CHOSEN',
    });
    await f.escalations.choosePlan(id, f.agent, { accountId: 'plan-pro', reason: 'Pro has room' });
    await expect(
      f.escalations.movePlan(id, { kind: 'owner' }, { accountId: 'plan-pro', reason: 'x' }, actor)
    ).rejects.toMatchObject({
      code: 'ESCALATION_AGENT_ONLY',
    });
    expect(await f.escalations.movePlan(id, f.agent, { accountId: 'plan-pro', reason: 'Pro has room' }, actor)).toEqual(
      {
        moveId: 'move-1',
        phase: 'checking',
      }
    );
    expect(f.w.moves).toEqual([
      { employeeId: STUCK, toAccount: 'plan-pro', reason: 'Pro has room', actor: 'Ada', during: true },
    ]);
    // While the move is the plan fallback's move in flight, the grant holds and the escalation stays open.
    expect(f.escalations.permitsPlanMove(f.fixer, STUCK, 'plan-pro')).toBe(true);
    expect(f.escalations.permitsPlanMove(f.fixer, STUCK, 'plan-max')).toBe(false);
    await expect(f.escalations.close(id, f.agent, 'fixed', 'moved')).rejects.toMatchObject({
      code: 'ESCALATION_MOVE_IN_FLIGHT',
    });
    await f.tick(120);
    expect(f.open()?.id).toBe(id);
    // Once the move has ended, the grant no longer opens a move, and the escalation closes as usual.
    f.w.moveInFlight = undefined;
    expect(f.escalations.permitsPlanMove(f.fixer, STUCK, 'plan-pro')).toBe(false);
    await f.tick(1);
    expect(f.w.stored.escalations[0]).toMatchObject({
      outcome: 'timed-out',
      planMove: { accountId: 'plan-pro', moveId: 'move-1' },
    });
    expect(f.w.audits.map((row) => row.action)).toContain('supervisor_escalation_plan_move');
  });

  it('says why the plan fallback refused the move, and opens no move after it', async () => {
    const f = office();
    await f.tick(30);
    const id = f.open()!.id;
    await f.escalations.choosePlan(id, f.agent, { accountId: 'plan-pro', reason: 'room' });
    f.w.moveRefusal = Object.assign(new Error('The employee changed or is working; nothing was moved'), {
      status: 409,
    });
    await expect(
      f.escalations.movePlan(id, f.agent, { accountId: 'plan-pro', reason: 'room' }, (name) => ({
        name,
        executor: () => ({}) as never,
      }))
    ).rejects.toMatchObject({
      code: 'ESCALATION_PLAN_MOVE_REFUSED',
      status: 409,
      message: expect.stringContaining('nothing was moved'),
    });
    expect(f.open()?.planMove).toBeUndefined();
    expect(f.escalations.permitsPlanMove(f.fixer, STUCK, 'plan-pro')).toBe(false);
  });
});

/**
 * 2026-12-06: an agent asked about Stan's held plan move, and then about Burt, whose move was refused because
 * Stan's was still in flight, reported both times that only the owner could settle it. The office settles both.
 */
describe('what the office settles itself is never handed to the owner', () => {
  const actor = (name: string) => ({ name, executor: () => ({}) as never });
  const heldMove = (): SupervisorReport =>
    report(STUCK, {
      condition: 'move-held-retryable',
      code: 'move-wait',
      sentence: "Burt's plan move stopped part-way: Burt's new session is up and working on a turn",
    });

  it('counts an open plan move and a queued one as the office’s own, and nothing else', () => {
    const subject = { employeeName: 'Burt' };
    expect(officeSettles(subject, heldMove())).toContain("the office's own to finish");
    expect(
      officeSettles(subject, report(STUCK, { condition: 'move-held-dead-end', code: 'move-sign-in' }))
    ).toBeDefined();
    expect(officeSettles(subject, { condition: 'move-in-progress' })).toBeDefined();
    // The plan fallback's report of an employee left on a plan at its limit borrows the condition; there only the
    // owner may be able to add room.
    expect(officeSettles(subject, { condition: 'move-in-progress', code: 'PLAN_LIMIT_NO_MOVE' })).toBeUndefined();
    expect(officeSettles(subject, report(STUCK, { condition: 'needs-sign-in' }))).toBeUndefined();
    expect(officeSettles(subject, report(STUCK))).toBeUndefined();
    expect(officeSettles(subject, undefined)).toBeUndefined();
    expect(
      officeSettles({ ...subject, planMove: { at: T0, accountId: 'plan-pro', queuedBehind: 'move-9' } }, report(STUCK))
    ).toContain('waits behind another plan move');
  });

  it('refuses needs-owner for a held plan move: the owner is told nothing and no day of silence starts', async () => {
    const f = office();
    f.w.reports.set(STUCK, heldMove());
    await f.tick(30);
    const id = f.open()!.id;
    const { brief } = f.escalations.read(id, f.agent);
    expect(brief).toContain('DOCKER_PLAN_REPLACEMENT_PRIVATE_OWNER_REQUIRED');
    expect(brief).toContain('never that the owner is needed');
    await expect(
      f.escalations.close(id, f.agent, 'needs-owner', 'James needs to review the existing move')
    ).rejects.toMatchObject({
      code: 'ESCALATION_OFFICE_SETTLES',
      status: 409,
      message: expect.stringContaining("Nothing here is the owner's"),
    });
    expect(f.w.owner).toEqual([]);
    expect(f.open()?.id).toBe(id);
    expect(f.w.stored.cooldowns ?? []).toEqual([]);
    expect(f.open()!.steps.at(-1)).toMatchObject({ kind: 'needs-owner', outcome: 'refused' });
    // The move ended and something else holds the employee: what only the owner can do may be said again.
    f.w.reports.set(STUCK, report(STUCK, { condition: 'needs-sign-in', code: 'sign-in', since: f.w.now }));
    await f.escalations.close(id, f.agent, 'needs-owner', 'the plan needs a new sign-in on the provider page');
    expect(f.w.owner).toHaveLength(1);
  });

  it('still takes the owner’s own close and the agent’s "fixed" while a move is open', async () => {
    const f = office();
    f.w.reports.set(STUCK, heldMove());
    await f.tick(30);
    await f.escalations.close(f.open()!.id, f.agent, 'fixed', 'the move finished');
    expect(f.w.stored.escalations[0]).toMatchObject({ outcome: 'fixed' });
    const g = office();
    g.w.reports.set(STUCK, heldMove());
    await g.tick(30);
    await g.escalations.close(g.open()!.id, { kind: 'owner' }, 'needs-owner', 'mine');
    expect(g.w.stored.escalations[0]).toMatchObject({ outcome: 'needs-owner' });
  });

  it('queues a plan move behind another move in flight, and tells the agent when that one has ended', async () => {
    const f = office();
    await f.tick(30);
    const id = f.open()!.id;
    await f.escalations.choosePlan(id, f.agent, { accountId: 'plan-pro', reason: 'Pro has room' });
    f.w.moveInFlight = 'move-of-someone-else';
    const queued = await f.escalations.movePlan(id, f.agent, { accountId: 'plan-pro', reason: 'room' }, actor);
    expect(queued).toMatchObject({ queued: true, phase: 'queued' });
    expect(queued.detail).toContain('waits behind it');
    expect(queued.detail).toContain('do not report needs-owner');
    // Nothing was asked of the move service, and the wait is on the record, across an office restart too.
    expect(f.w.moves).toEqual([]);
    expect(f.open()?.planMove).toMatchObject({ accountId: 'plan-pro', queuedBehind: 'move-of-someone-else' });
    expect(f.escalations.permitsPlanMove(f.fixer, STUCK, 'plan-pro')).toBe(false);
    await expect(
      f.escalations.close(id, f.agent, 'needs-owner', 'please review the outstanding move in the Plans view')
    ).rejects.toMatchObject({ code: 'ESCALATION_OFFICE_SETTLES' });
    expect(f.w.owner).toEqual([]);
    const before = f.w.notices.length;
    await f.tick(5);
    expect(f.w.notices).toHaveLength(before);
    const restarted = new SupervisorEscalations(f.ports);
    f.w.moveInFlight = undefined;
    const send = f.ports.notice;
    f.ports.notice = () => {
      throw new Error('unavailable');
    };
    await restarted.tick();
    expect(f.open()?.planMove?.queuedBehind).toBe('move-of-someone-else');
    f.ports.notice = send;
    f.w.now += MINUTE;
    await restarted.tick();
    expect(f.w.notices).toHaveLength(before + 1);
    expect(f.w.notices.at(-1)).toMatchObject({ sessionId: 'session-' + FIXER, roomId: f.w.notices[0]!.roomId });
    expect(f.w.notices.at(-1)!.text).toContain(`/api/company/escalations/${id}/plan-move`);
    expect(f.w.notices.at(-1)!.text).toContain('plan-pro');
    expect(f.open()?.planMove).toBeUndefined();
    // Told once; the agent's next request is an ordinary move.
    f.w.now += MINUTE;
    await restarted.tick();
    expect(f.w.notices).toHaveLength(before + 1);
    expect(await restarted.movePlan(id, f.agent, { accountId: 'plan-pro', reason: 'room' }, actor)).toEqual({
      moveId: 'move-1',
      phase: 'checking',
    });
    // Its own move in flight is not one to wait behind: the record that keeps its grant stays as it is.
    await expect(
      restarted.movePlan(id, f.agent, { accountId: 'plan-pro', reason: 'room' }, actor)
    ).rejects.toMatchObject({ code: 'ESCALATION_MOVE_IN_FLIGHT' });
    expect(f.open()?.planMove).toMatchObject({ moveId: 'move-1' });
    expect(f.open()?.planMove?.queuedBehind).toBeUndefined();
  });

  it('queues too when another request takes the office’s one move during its own', async () => {
    const f = office();
    await f.tick(30);
    const id = f.open()!.id;
    await f.escalations.choosePlan(id, f.agent, { accountId: 'plan-pro', reason: 'room' });
    f.w.moveRefusal = Object.assign(new Error(MOVE_IN_FLIGHT), { status: 409 });
    expect(await f.escalations.movePlan(id, f.agent, { accountId: 'plan-pro', reason: 'room' }, actor)).toMatchObject({
      queued: true,
    });
    expect(f.open()?.planMove).toMatchObject({ queuedBehind: '' });
  });

  it('explains the code a laptop route answers for a laptop that a plan move made', () => {
    const guidance = dockerRecoveryGuidance('DOCKER_PLAN_REPLACEMENT_PRIVATE_OWNER_REQUIRED')!;
    expect(guidance.message).toContain('nothing is asked of the owner');
    expect(guidance.allowedActions).toEqual(['observe']);
  });
});

describe('the brief', () => {
  it('names the problem, what was tried, the plans, the calls and the limits, and carries no secret', async () => {
    const f = office();
    const leaky = 'token=sk-ant-oat01-AAAAAAAAAAAAAAAAAAAAAAAA at /home/agent/.claude/.credentials.json Bearer abc.def';
    f.w.reports.set(
      STUCK,
      report(STUCK, {
        sentence: `Burt's laptop is held. ${leaky}`,
        last: { action: 'rebuild-laptop', at: T0, outcome: 'refused', detail: `refused ${'f'.repeat(64)}` },
        needsHuman: 'Call POST /api/company/employees/x/docker-rebuild/apply',
      })
    );
    await f.tick(30);
    const text = f.escalations.read(f.open()!.id, f.agent).brief;
    for (const secret of ['sk-ant-oat01', '/home/agent', '.credentials.json', 'abc.def', 'f'.repeat(64)])
      expect(text).not.toContain(secret);
    for (const part of [
      'Burt',
      'held-needs-rebuild',
      'rebuild-laptop -> refused',
      'plan-pro "Claude Pro" anthropic signed in',
      'plan-codex "ChatGPT Pro" openai NOT signed in',
      "look the latest plans up on the providers' own pricing pages",
      `PUT /api/company/employees/${STUCK}/model`,
      '/input {key: "compact" | "escape"}',
      '/rebuild',
      'ends the live terminal',
      'requires a saved transcript',
      '/plan-choice',
      '/plan-move {accountId, reason}',
      'BILLED PER USE',
      '/clear',
      'never',
    ])
      expect(text.toLowerCase()).toContain(part.toLowerCase());
    expect(redact('password: hunter2 ok')).toBe('password: [redacted] ok');
    expect(escalationBrief({ escalation: f.open()!, plans: [] })).toContain('none could be read just now');
  });
});

describe('typing a key', () => {
  const granted = () => true;
  const terminal = (screen: string, patch: Partial<EscalationTerminal> = {}) => {
    const written: Array<[string, unknown]> = [];
    const value: EscalationTerminal = {
      pid: 1,
      isWorking: false,
      providerInputHeld: false,
      terminalInputHeld: false,
      startupScreen: () => undefined,
      readScreen: () => screen,
      writeViaMux: async (data, options) => {
        written.push([data, options]);
        return true;
      },
      ...patch,
    };
    return { value, written };
  };

  it('types /compact only at an idle, empty composer, with the write itself gated', async () => {
    const idle = terminal(IDLE);
    expect(await typeEscalationKey(idle.value, 'compact', glyph, granted)).toEqual({ outcome: 'done' });
    expect(idle.written).toEqual([['/compact\r', { requireIdle: true, requireEmptyComposer: true, admitted: granted }]]);
    const draft = terminal(DRAFT);
    expect(await typeEscalationKey(draft.value, 'compact', glyph, granted)).toMatchObject({ outcome: 'busy' });
    const working = terminal(IDLE, { isWorking: true });
    expect(await typeEscalationKey(working.value, 'compact', glyph, granted)).toMatchObject({ outcome: 'busy' });
    const held = terminal(IDLE, { terminalInputHeld: true });
    expect(await typeEscalationKey(held.value, 'compact', glyph, granted)).toMatchObject({ outcome: 'refused' });
    expect(await typeEscalationKey(undefined, 'compact', glyph, granted)).toMatchObject({ outcome: 'refused' });
    expect([...draft.written, ...working.written, ...held.written]).toEqual([]);
  });

  it('types on an attached laptop whose new launch is fenced, and never while input to its agent is held', async () => {
    // An attached laptop keeps its launch fence (`providerDispatchHeld`) once the office verified its agent in place.
    const attached = terminal(IDLE, { providerDispatchHeld: true } as Partial<EscalationTerminal>);
    expect(await typeEscalationKey(attached.value, 'compact', glyph, granted)).toEqual({ outcome: 'done' });
    const menu = terminal(MENU, { providerDispatchHeld: true } as Partial<EscalationTerminal>);
    expect(await typeEscalationKey(menu.value, 'escape', glyph, granted)).toEqual({ outcome: 'done' });
    const held = terminal(IDLE, { providerInputHeld: true });
    expect(await typeEscalationKey(held.value, 'compact', glyph, granted)).toMatchObject({ outcome: 'refused' });
    expect(held.written).toEqual([]);
  });

  it('sends Escape only while a menu or limit prompt is up and no turn runs', async () => {
    const plain = terminal(IDLE);
    expect(await typeEscalationKey(plain.value, 'escape', glyph, granted)).toMatchObject({ outcome: 'refused' });
    expect(plain.written).toEqual([]);
    const menu = terminal(MENU);
    expect(await typeEscalationKey(menu.value, 'escape', glyph, granted)).toEqual({ outcome: 'done' });
    expect(menu.written).toEqual([['\x1b', { admitted: expect.any(Function) }]]);
    const turn = terminal(MENU, { isWorking: true });
    expect(await typeEscalationKey(turn.value, 'escape', glyph, granted)).toMatchObject({ outcome: 'busy' });
    expect(turn.written).toEqual([]);
  });

  it('refuses Escape at a cross-account decision, including one shown after the first read', async () => {
    const decision = [
      'This session belongs to another account.',
      ' ❯ 1. Exit Claude Code',
      '   2. Change login',
      '   3. Copy to new account and continue',
    ].join('\n');
    const parked = terminal(decision);
    expect(await typeEscalationKey(parked.value, 'escape', glyph, granted)).toMatchObject({ outcome: 'refused' });
    expect(parked.written).toEqual([]);
    let reads = 0;
    const changed = terminal(MENU, {
      readScreen: () => reads++ === 0 ? MENU : decision,
      writeViaMux: async (_data, options) => options?.admitted?.() === true,
    });
    expect(await typeEscalationKey(changed.value, 'escape', glyph, granted)).toMatchObject({ outcome: 'busy' });
  });
});

describe('the routes', () => {
  async function app() {
    const f = office();
    await f.tick(30);
    const server = Fastify();
    cleanups.push(() => server.close());
    let owner = true;
    registerSupervisorEscalationRoutes(server, () => f.escalations, {
      verifiedOwner: () => owner,
      owner: () => undefined,
    });
    await server.ready();
    return { f, server, setOwner: (value: boolean) => (owner = value) };
  }

  it('lets the owner read and refuses anyone without a machine identity, with a clear code', async () => {
    const { f, server, setOwner } = await app();
    const id = f.open()!.id;
    const read = await server.inject({ method: 'GET', url: `/api/company/escalations/${id}` });
    expect(read.statusCode).toBe(200);
    expect(read.json().data.brief).toContain('Burt');
    const hinted = await server.inject({
      method: 'POST',
      url: `/api/company/escalations/${id}/input`,
      headers: { 'x-reverie-parent-session': 'session-' + FIXER },
      payload: { key: 'compact' },
    });
    expect(hinted.statusCode).toBe(403);
    expect(hinted.json().error.code).toBe('ESCALATION_NOT_GRANTED');
    setOwner(false);
    const anonymous = await server.inject({ method: 'GET', url: `/api/company/escalations/${id}` });
    expect(anonymous.json().error.code).toBe('ESCALATION_NOT_GRANTED');
  });

  it('cannot express /clear or any key but compact and escape', async () => {
    const { f, server } = await app();
    const id = f.open()!.id;
    for (const key of ['clear', '/clear', 'enter', '1'])
      expect(
        (
          await server.inject({
            method: 'POST',
            url: `/api/company/escalations/${id}/input`,
            headers: { origin: 'http://localhost', host: 'localhost' },
            payload: { key },
          })
        ).statusCode
      ).toBe(400);
    expect(f.w.inputs).toEqual([]);
  });
});

it('keeps its bounds in one place', () => {
  expect(ESCALATION_POLICY).toMatchObject({
    needsHumanDwellMs: 5 * MINUTE,
    stuckIdleMs: 30 * MINUTE,
    stuckMs: 2 * HOUR,
    failedSteps: 3,
    maxOpen: 2,
    cooldownMs: 6 * HOUR,
    needsOwnerCooldownMs: 24 * HOUR,
    employeeFloorMs: 2 * HOUR,
    needsOwnerEmployeeFloorMs: 24 * HOUR,
    healthyCloseMs: 10 * MINUTE,
    deadlineMs: 2 * HOUR,
  });
});

describe('a laptop that runs without the GPU and waits to be given it back', () => {
  it('is no fault, so no agent is asked however long it waits', () => {
    const waiting = report(STUCK, { condition: 'held-needs-rebuild', code: 'gpu-returned' });
    expect(escalationTrigger(waiting, undefined, T0 + 10 * HOUR)).toBeUndefined();
    // A laptop the engine refused the GPU is a fault like any other.
    const refused = report(STUCK, { condition: 'held-needs-rebuild', code: 'DOCKER_CONTINUATION_GPU_UNAVAILABLE' });
    expect(escalationTrigger(refused, undefined, T0 + 10 * HOUR)).toBe('stood');
  });
});

describe('an escalation that changed nothing', () => {
  // Ada on 2026-11-28: Stan was asked at 14:43, woke her once, and the escalation ran out at 16:43 with Ada on the
  // same screen. Nobody else was asked, and nothing was said.
  it('asks another colleague soon, the same one only hours later, and says so once in the office room', async () => {
    const f = office();
    await f.tick(30);
    const first = f.open()!;
    expect(first.fixer.name).toBe('Ada');
    // The agent acts through a permission of its own: the escalation records it all the same.
    f.escalations.noteAction(f.fixer, STUCK, 'recoverEmployees');
    await f.tick(120);
    const closed = f.w.stored.escalations[0]!;
    expect(closed).toMatchObject({ outcome: 'timed-out' });
    expect(closed.steps.at(-1)?.detail).toMatch(/Ada did: used recoverEmployees$/);
    expect(f.w.owner).toEqual([
      expect.stringMatching(
        /^Burt is still not working: \S+ is stuck\. Ada was asked to look into it at 2026-11-27 08:30 UTC and did: used recoverEmployees\. That did not change it\. The office asks another colleague from 2026-11-27 10:45 UTC, or Ada again from 2026-11-27 16:30 UTC/
      ),
    ]);
    expect(f.w.audits.find((row) => row.action === 'supervisor_escalation_close')?.detail).toMatchObject({
      did: 'used recoverEmployees',
      noEffect: true,
    });
    // Within the short wait nobody is asked; then another colleague is, with the first one's work in the brief.
    await f.tick(14);
    expect(f.open()).toBeUndefined();
    await f.tick(1);
    const second = f.open()!;
    expect(second.fixer.name).toBe('Cy');
    expect(second.before.at(-1)).toMatchObject({ kind: 'escalation', outcome: 'no change' });
    expect(f.escalations.read(second.id, { kind: 'owner' }).brief).toContain(
      'escalation -> no change: Ada was asked; did: used recoverEmployees'
    );
    expect(f.w.owner).toHaveLength(1);
  });

  it('asks the same colleague again after the long wait when nobody else can be asked', async () => {
    const f = office();
    f.w.employees = f.w.employees.filter((row) => row.employeeId !== OTHER);
    await f.tick(30);
    await f.tick(120);
    expect(f.w.stored.escalations[0]).toMatchObject({ outcome: 'timed-out' });
    await f.tick(60);
    expect(f.open()).toBeUndefined();
    await f.tick(5 * 60);
    expect(f.open()?.fixer.name).toBe('Ada');
    expect(f.w.stored.escalations).toHaveLength(2);
  });

  it('keeps the usual waits when the problem changed or the employee recovered', async () => {
    const f = office();
    await f.tick(30);
    f.w.reports.set(STUCK, healthy(STUCK, f.w.now));
    await f.tick();
    await f.tick(10);
    expect(f.w.stored.escalations[0]).toMatchObject({ outcome: 'recovered' });
    expect(f.w.owner).toEqual([]);
    // A record that only bars one agent never bars the problem itself.
    const barred = {
      ...EMPTY_ESCALATION_STATE,
      cooldowns: [{ employeeId: STUCK, fingerprint: '*', until: T0 + HOUR, fixerId: FIXER }],
    };
    expect(escalationRefusal(barred, STUCK, 'f', T0)).toBeUndefined();
  });

  it('tells an agent asked about a parked start-up screen that a plan move is what helps', () => {
    const brief = escalationBrief({
      escalation: {
        ...({} as SupervisorEscalation),
        id: 'e1',
        employeeId: STUCK,
        employeeName: 'Ada',
        fixer: { employeeId: FIXER, sessionId: 's', sessionGeneration: 1, name: 'Stan' },
        condition: 'stuck-first-run-screen',
        code: 'first-run-screen',
        sentence: 'Ada is stuck at a start-up screen the office does not know, which the office could not answer.',
        trigger: 'stood',
        openedAt: T0,
        deadlineAt: T0 + 2 * HOUR,
        before: [],
        steps: [],
      },
      plans: [],
    });
    expect(brief).toContain('a move to another signed-in plan with room starts the agent afresh there');
  });

  it('keeps an agent-scoped wait across an office restart', async () => {
    const dir = await mkdtemp(join(tmpdir(), 'reverie-escalation-barred-'));
    cleanups.push(() => rm(dir, { recursive: true, force: true }));
    const store = new SupervisorEscalationStore(join(dir, 'supervisor-escalations.json'));
    const state = {
      ...EMPTY_ESCALATION_STATE,
      cooldowns: [{ employeeId: STUCK, fingerprint: '*', until: T0 + HOUR, fixerId: FIXER }],
    };
    await store.save(state);
    expect(store.load().cooldowns).toEqual(state.cooldowns);
  });
});

describe('what an asked agent did through permissions of its own', () => {
  it('is recorded on the escalation by the company service, and grants nothing', async () => {
    const directory = await mkdtemp(join(tmpdir(), 'escalation-acted-'));
    cleanups.push(() => rm(directory, { recursive: true, force: true }));
    const store = new CompanyStore(join(directory, 'company.json'));
    await store.init();
    const f = office();
    const sessions = new Map(
      [STUCK, FIXER, OTHER].map((id) => [`session-${id}`, { id: `session-${id}`, name: id, owner: undefined }])
    );
    const company = new CompanyService(store, {
      getSession: (id: string) => sessions.get(id),
      chatrooms: { rooms: () => [] },
      research: {},
      escalationGrant: (actor, target, permission) => f.escalations.permits(actor, target, permission),
      escalationActed: (actor, target, permission) => f.escalations.noteAction(actor, target, permission),
    } as unknown as CompanyServiceDeps);
    await store.update((state) => {
      for (const [id, name, own] of [
        [STUCK, 'Burt', false],
        [FIXER, 'Ada', true],
        [OTHER, 'Cy', true],
      ] as const)
        state.employees.push(
          EmployeeSchema.parse({
            id,
            name,
            icon: 'X',
            position: 'Engineer',
            expertise: ['systems'],
            sessionId: 'session-' + id,
            createdAt: 1,
            desiredRunning: true,
            ...(own ? { permissions: { recoverEmployees: true } } : {}),
          })
        );
    });
    await f.tick(31);
    expect(f.open()?.fixer.employeeId).toBe(FIXER);
    company.recoveryAction(STUCK, undefined, 'session-' + FIXER).require();
    // Another agent's action on the same employee is not the asked agent's.
    company.recoveryAction(STUCK, undefined, 'session-' + OTHER).require();
    expect(f.open()!.steps.filter((step) => step.kind === 'acted')).toEqual([
      { at: f.w.now, kind: 'acted', detail: 'recoverEmployees' },
    ]);
    expect(f.w.audits.map((row) => row.action)).toContain('supervisor_escalation_acted');
  });
});
