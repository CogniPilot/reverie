import { trustedFixtureOwner } from '../helpers/trusted-owner-fixture.js';
/**
 * The two Board reads the console still answers: the capabilities, and the derived parts of GET /api/board (roster,
 * polls, pins, pace, plans). The Rust Office answers every other Board route; its tests are in
 * crates/reverie-front/tests/office_http/board. Cards are saved here through the store both share.
 */
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import Fastify, { type FastifyInstance } from 'fastify';
import { mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { registerBoardRoutes } from '../../src/web/routes/board-routes.js';
import { BoardStore } from '../../src/board-store.js';
import { nativeOffice } from '../../src/owner-auth/native-module.js';
import type { ChatRoom } from '../../src/chatroom-store.js';
import type { BoardView, Issue } from '../../src/board-types.js';

const NOW = Date.UTC(2026, 9, 17, 18, 0, 0); // 14:00 ET
const COORD = '0000002d-0035-4000-8000-000000000047';
const BUILDER = '00000038-0043-4000-8000-000000000060';
const STRANGER = '0000003e-004c-4000-8000-00000000006f';

function room(over: Partial<ChatRoom> = {}): ChatRoom {
  return {
    id: 'r1',
    name: 'reverie',
    createdAt: 0,
    members: [
      { sessionId: COORD, role: 'coordinator', goal: '' },
      { sessionId: BUILDER, role: 'member', goal: '' },
    ],
    messages: [],
    ...over,
  } as unknown as ChatRoom;
}

describe('board routes', () => {
  let app: FastifyInstance;
  let dir: string;
  let store: BoardStore;
  let rooms: ChatRoom[];

  beforeEach(async () => {
    dir = mkdtempSync(join(tmpdir(), 'board-'));
    store = new BoardStore(join(dir, 'board.json'));
    await store.init();
    rooms = [room()];
    const sessions = new Map(
      [COORD, BUILDER, STRANGER].map((id) => [id, { id, owner: undefined, pid: 1, isWorking: id === BUILDER }] as const)
    );
    app = Fastify();
    registerBoardRoutes(app, { sessions } as never, { ...({
      structuredDecisionWrites: true,
      store,
      company: () => ({
        employees: [
          { id: 'e-reviewer', name: 'Reviewer', sessionId: COORD },
          { id: 'e-builder', name: 'Builder', sessionId: BUILDER },
        ],
        settings: { timeZone: 'America/New_York', ownerName: 'Owner' },
      }),
      rooms: () => rooms,
      now: () => NOW,
    }), verifiedOwner: trustedFixtureOwner });
    await app.ready();
  });
  afterEach(async () => {
    await app.close();
    rmSync(dir, { recursive: true, force: true });
  });

  const as = (session?: string) => (session ? { 'x-reverie-parent-session': session } : {});
  let cards = 0;
  /** Save one card as a Board write would have. */
  const add = async (title: string, fields: Partial<Issue> = {}) => {
    const id = `i-fixture-${cards++}`;
    await store.update({}, (state) => {
      state.issues.push({ id, title, status: 'todo', tags: [], links: [], scale: 'day', createdAt: NOW, updatedAt: NOW, ...fields });
    });
    return id;
  };

  it('shows review waits, deferred backlog and next due work separately without moving cards', async () => {
    await add('queued', { owner: 'e-builder', status: 'todo', tags: ['wait:queue'] });
    await add('review', { owner: 'e-builder', status: 'doing', tags: ['wait:review'] });
    await add('blocked', { owner: 'e-builder', status: 'blocked', reason: 'external dependency' });
    await add('later', { owner: 'e-builder', status: 'todo', end: NOW + 100 });
    const next = await add('earlier', { owner: 'e-builder', status: 'todo', end: NOW });
    const board = (await app.inject({ method: 'GET', url: '/api/board', headers: as(COORD) })).json().data;
    expect(board.roster.find((r: { id: string }) => r.id === 'e-builder')).toMatchObject({
      activeCards: [], assignmentSummary: { waiting: 2, deferred: 1, next },
    });
    expect(board.issues.find((i: Issue) => i.title === 'review').status).toBe('doing');
  });

  it.each([undefined, BUILDER, STRANGER])('reports the same capabilities without loading Board state or growing with it (%s)', async (session) => {
    for (let n = 0; n < 40; n++) await add('Filler card ' + n, { reason: 'x'.repeat(400) });
    const board = await app.inject({ method: 'GET', url: '/api/board', headers: as(session) });
    const { checkedAt: _at, ...full } = board.json().data.capabilities;
    const snapshot = vi.spyOn(store, 'snapshot').mockImplementation(() => { throw new Error('Board must not be read'); });
    for (const r of rooms) Object.defineProperty(r, 'messages', { get: () => { throw new Error('Messages must not be read'); } });
    try {
      const result = await app.inject({ method: 'GET', url: '/api/board/capabilities', headers: as(session) });
      expect(result.statusCode).toBe(200);
      const { checkedAt, ...rest } = result.json().data.capabilities;
      expect(rest).toEqual(full);
      expect(checkedAt).toBe(NOW);
      expect(Object.keys(result.json().data)).toEqual(['capabilities']);
      expect(result.body.length).toBeLessThan(board.body.length / 4);
      expect(snapshot).not.toHaveBeenCalled();
    } finally { snapshot.mockRestore(); }
  });

  it('refuses unknown, partial and service callers on the capability-only route', async () => {
    for (const headers of [as(BUILDER.slice(0, 8)), as('00000043-0053-4000-8000-00000000007b'),
      { ...as(BUILDER), 'x-reverie-service-token': 'fixture-service-token' }]) {
      const result = await app.inject({ method: 'GET', url: '/api/board/capabilities', headers });
      expect(result.statusCode).toBe(403);
      expect(result.json().data).toBeUndefined();
    }
  });

  it('GET derives roster, open polls, pins and pace (planBurn null without a plan source)', async () => {
    rooms = [
      room({
        messages: [
          { id: 'm1', roomId: 'r1', at: 1, from: { kind: 'user', name: 'Owner' }, to: 'all', text: 'pick', poll: { question: 'pick', options: [{ id: 'a', label: 'A' }, { id: 'b', label: 'B' }], votes: { user: ['a'] } } },
          { id: 'm2', roomId: 'r1', at: 2, from: { kind: 'user', name: 'Owner' }, to: 'all', text: 'old', poll: { question: 'old', options: [], votes: {}, closed: { at: 3, by: 'user' } } },
          { id: 'm3', roomId: 'r1', at: 4, from: { kind: 'user', name: 'Owner' }, to: 'all', text: 'rule', pinned: { at: 5, by: 'Reviewer', kind: 'agent' } },
        ],
      } as Partial<ChatRoom>),
      room({ id: 'r2', name: 'old', archivedAt: 1, messages: [{ id: 'm9', roomId: 'r2', at: 1, from: { kind: 'user', name: 'J' }, to: 'all', text: 'gone', pinned: { at: 9, by: 'x', kind: 'user' } }] } as Partial<ChatRoom>),
    ];
    await add('late', { owner: 'e-builder', start: NOW - 7200_000, end: NOW - 3600_000 });
    const view = (await app.inject({ method: 'GET', url: '/api/board' })).json().data;
    expect(view.roster).toEqual([
      expect.objectContaining({ id: 'e-reviewer', state: 'idle', coordinator: true }),
      expect.objectContaining({ id: 'e-builder', state: 'running', coordinator: false }),
    ]);
    expect(view.polls).toEqual([expect.objectContaining({ messageId: 'm1', createdAt: 1, options: [{ id: 'a', label: 'A', votes: 1 }, { id: 'b', label: 'B', votes: 0 }] })]);
    expect(view.pins).toEqual([expect.objectContaining({ messageId: 'm3', by: 'Reviewer' })]);
    expect(view.pace.owners['e-builder']).toMatchObject({ plannedToDate: 1, overdue: 1, overdueHours: 1, verdict: 'behind' });
    expect(view.planBurn).toBeNull();
    expect(view.timeZone).toBe('America/New_York');
  });

  describe('room authorization', () => {
    beforeEach(async () => {
      rooms = [
        room({ id: 'r1', members: [{ sessionId: BUILDER, role: 'member', goal: '' }] }),
        room({ id: 'r2', members: [{ sessionId: COORD, role: 'coordinator', goal: '' }] }),
        room({ id: 'r3', archivedAt: 1 }),
      ];
      for (const r of rooms) {
        r.messages = [{
          id: 'm1', roomId: r.id, at: 1, from: { kind: 'user', name: 'Owner' }, to: 'all',
          text: `Pin in ${r.id}`, pinned: { at: 1, by: 'Owner', kind: 'user' },
          poll: { question: `Poll in ${r.id}`, options: [{ id: 'a', label: 'A' }], votes: { [BUILDER]: ['a'] } },
        }];
      }
      await store.update({}, (s) => {
        for (const id of ['r1', 'r2', 'r3', 'missing-room']) {
          s.pollNotes[`${id}:m1`] = { summary: `Note in ${id}`, updatedAt: 1, updatedBy: 'owner' };
        }
      });
      await store.update({}, (s) => { s.decisions.push({ id: 'd-shared', text: 'Shared decision', at: NOW }); });
    });

    it.each([
      { kind: 'owner', session: undefined, ids: ['r1', 'r2'] },
      { kind: 'member', session: BUILDER, ids: ['r1'] },
      { kind: 'owner-made coordinator', session: COORD, ids: ['r2'] },
      { kind: 'non-member', session: STRANGER, ids: [] },
    ])('$kind sees only permitted pins, polls and notes', async ({ session, ids }) => {
      const res = await app.inject({ method: 'GET', url: '/api/board', headers: as(session) });
      expect(res.statusCode).toBe(200);
      const view = res.json().data as BoardView;
      expect(view.pins.map((p) => p.roomId).sort()).toEqual(ids);
      expect(view.polls.map((p) => p.roomId).sort()).toEqual(ids);
      expect(view.polls.every((p) => p.options[0].votes === 1)).toBe(true);
      expect(Object.keys(view.pollNotes).sort()).toEqual(
        session ? ids.map((id) => `${id}:m1`) : ['missing-room:m1', 'r1:m1', 'r2:m1', 'r3:m1']
      );
    });

    it('a removed employee member immediately loses pins, polls and notes', async () => {
      expect((await app.inject({ method: 'GET', url: '/api/board', headers: as(BUILDER) })).json().data.pins).toHaveLength(1);
      rooms[0].members = [];
      const view = (await app.inject({ method: 'GET', url: '/api/board', headers: as(BUILDER) })).json().data;
      expect(view).toMatchObject({ pins: [], polls: [], pollNotes: {} });
    });

    it('keeps the owner ballot private and preserves the poll text and note', async () => {
      const poll = rooms[0].messages[0].poll!;
      poll.votes.user = ['a'];
      poll.question = 'Preserve \ud800 from stored JS text';
      const view = async (session?: string) =>
        (await app.inject({ method: 'GET', url: '/api/board', headers: as(session) })).json().data as BoardView;
      const member = (await view(BUILDER)).polls[0];
      const owner = (await view()).polls[0];
      expect(owner).toMatchObject({
        ownerVote: ['a'], question: poll.question, summary: 'Note in r1', options: [{ id: 'a', label: 'A', votes: 2 }],
      });
      expect(member).toEqual({ ...owner, ownerVote: [] });
    });

    it('keeps stored pins that predate the pin kind field', async () => {
      const pin = rooms[0].messages[0].pinned!;
      delete (pin as Partial<typeof pin>).kind;
      const result = await app.inject({ method: 'GET', url: '/api/board' });
      expect(result.statusCode).toBe(200);
      const pins = (result.json().data as BoardView).pins;
      expect(pins[0]).toMatchObject({ roomId: 'r1', messageId: 'm1', by: 'Owner' });
      expect(pins[0]).not.toHaveProperty('kind');
    });

    it('filters non-member and archived rooms before accessing their messages', async () => {
      for (const r of rooms.slice(1)) {
        Object.defineProperty(r, 'messages', { get: () => { throw new Error('Excluded room content accessed'); } });
      }
      const res = await app.inject({ method: 'GET', url: '/api/board', headers: as(BUILDER) });
      expect(res.statusCode).toBe(200);
    });
  });

  it('resolves legacy owner names for display and pace without rewriting ownership', async () => {
    const issue = (id: string, fields: Partial<Issue>): Issue => ({id, title:id, status:'todo', tags:[], links:[], start:NOW-7200000, end:NOW-3600000, createdAt:1, updatedAt:1, ...fields});
    const issues = [
      issue('stable', {owner:'e-builder', status:'done', doneAt:NOW-3600000}),
      issue('label', {ownerLabel:'  Builder  '}),
      issue('literal', {owner:'BUILDER'}),
      issue('explicit', {owner:'e-reviewer', ownerLabel:'Builder'}),
      issue('owner-label', {ownerLabel:'Owner'}),
      issue('sleep-label', {ownerLabel:'Sleep'}),
    ];
    await store.update({}, state => {state.issues=issues;});
    const before=JSON.stringify(store.snapshot());
    const view=(await app.inject({method:'GET',url:'/api/board'})).json().data;
    expect(view.ownerIds).toEqual({stable:'e-builder',label:'e-builder',literal:'e-builder',explicit:'e-reviewer'});
    expect(view.issues).toEqual(issues);
    expect(view.pace.owners['e-builder']).toMatchObject({plannedToDate:3,doneOfPlanned:1,overdue:2});
    expect(view.pace.owners.BUILDER).toBeUndefined();
    expect(view.pace.owners['  Builder  ']).toBeUndefined();
    expect(view.pace.owners.Owner.overdue).toBe(1);
    expect(view.pace.owners.Sleep.overdue).toBe(1);
    expect(JSON.stringify(store.snapshot())).toBe(before);
  });

  it('pace: early finishes are ahead, overdue is behind, otherwise on track', () => {
    const base = { title: 't', tags: [], links: [], scale: 'day' as const, createdAt: 0, updatedAt: 0, owner: 'builder' };
    const early: Issue = { ...base, id: 'a', status: 'done', end: 100, doneAt: 50 };
    const late: Issue = { ...base, id: 'b', status: 'doing', end: 100 };
    const future: Issue = { ...base, id: 'c', status: 'todo', end: 500 };
    const pace = (issues: Issue[]) => {
      const snapshot = nativeOffice().OfficeBoardIssues.open(JSON.stringify({ rev: 0, issues }));
      return JSON.parse(snapshot.projection('[]', 200)).pace.owners.builder;
    };
    expect(pace([early, future]).verdict).toBe('ahead');
    expect(pace([early, late])).toMatchObject({ plannedToDate: 2, doneOfPlanned: 1, overdue: 1, verdict: 'behind' });
    expect(pace([future]).verdict).toBe('on-track');
  });

  it('names each plan by its account label, never by a board note name, and carries the account ids', async () => {
    const dir = mkdtempSync(join(tmpdir(), 'board-plans-'));
    const store = new BoardStore(join(dir, 'board.json'));
    await store.init();
    await store.update({}, (st) => {
      st.plans = { Work: { name: 'Old note name', who: 'Builder' } };
    });
    const pace = { fiveHour: 25, fiveHourReset: NOW + 7200000, weekly: 40, burnPerHour: 1, projected: 80, weekStart: NOW - 86400_000, weekReset: NOW + 86400_000, runsOutAt: null, burnBasis: 'average', remainingPct: 60, hoursToReset: 24, sustainablePctPerHour: 2.5 };
    const rows = [
      { id: 'p-1', label: 'Work', provider: 'anthropic', profileId: 'p-1', acctName: null, isDefault: false, signedIn: true, updatedAt: NOW, usageAsOf: NOW - 60000, usageStale: false, pace },
      { id: 'acct-openai-spare', label: 'spare', provider: 'openai', profileId: null, acctName: 'spare', isDefault: false, signedIn: false, updatedAt: NOW, pace: { ...pace, fiveHour: null, fiveHourReset: null }, bankedResets: { availableCount: 2, earliestExpiresAt: NOW + 5 } },
    ];
    const own = Fastify();
    registerBoardRoutes(own, { sessions: new Map() } as never, { ...({
      store,
      company: () => ({ employees: [], settings: { timeZone: 'America/New_York', ownerName: 'Owner' } }),
      rooms: () => [],
      plans: async () => ({
        accounts: rows as never,
        points: {
          'p-1': [{ t: NOW, used: 40, rate: null, proj: null }],
        },
      }),
      now: () => NOW,
    }), verifiedOwner: trustedFixtureOwner });
    await own.ready();
    try {
      const burn = (await own.inject({ method: 'GET', url: '/api/board' })).json().data.planBurn;
      expect(burn.map((b: { name: string }) => b.name)).toEqual(['Work', 'spare']);
      expect(burn[0]).toMatchObject({ id: 'p-1', profileId: 'p-1', provider: 'anthropic', isDefault: false, label: 'Work', who: 'Builder', used: 40 });
      expect(burn[1]).toMatchObject({ id: 'acct-openai-spare', profileId: null, who: '', banked: { count: 2, expiresAt: NOW + 5 } });
      expect(burn[0].fiveHour).toEqual({ used: 25, reset: NOW + 7200000, asOf: NOW - 60000, stale: false });
      expect(burn[1].fiveHour).toEqual({ used: null, reset: null, asOf: null, stale: false });
      expect(burn[0].points).toMatchObject([{ t: NOW, used: 40 }]);
      expect(burn[1].points).toEqual([]);
      expect(burn[0].banked).toBeNull();
      expect(JSON.stringify(burn)).not.toContain('Old note name');
    } finally {
      await own.close();
      rmSync(dir, { recursive: true, force: true });
    }
  });

  it.each([undefined, false])('reports structured decision writes as off unless they were enabled at startup (%s)', async (mode) => {
    const dir = mkdtempSync(join(tmpdir(), 'board-decisions-off-'));
    const store = new BoardStore(join(dir, 'board.json'));
    await store.init();
    const deps = {
      structuredDecisionWrites: mode as boolean | undefined,
      store,
      company: () => ({ employees: [], settings: { timeZone: 'UTC', ownerName: 'Owner' } }),
      rooms: () => [],
      now: () => NOW,
      verifiedOwner: trustedFixtureOwner,
    };
    const own = Fastify();
    registerBoardRoutes(own, { sessions: new Map() } as never, deps);
    await own.ready();
    try {
      // The value is captured once: a later edit of the dependency enables nothing.
      deps.structuredDecisionWrites = true;
      for (const url of ['/api/board', '/api/board/capabilities']) {
        const reply = await own.inject({ method: 'GET', url });
        expect(reply.statusCode).toBe(200);
        expect(reply.json().data.capabilities.board).toMatchObject({ createDecision: false, clearDecision: true });
      }
      expect((await own.inject({ method: 'GET', url: '/api/board' })).json().data.structuredDecisionWrites).toBe(false);
    } finally {
      await own.close();
      rmSync(dir, { recursive: true, force: true });
    }
  });
});
