import { prepareHttpOwner } from './helpers/real-owner-fixture.js';
import { describe, it, expect, beforeAll, afterAll, vi } from 'vitest';
import { tmpdir } from 'node:os';
import { ProviderDispatchUnconfirmedError, Session } from '../src/session.js';
import { WebServer } from '../src/web/server.js';

import { startBehindFront } from './helpers/front.js';

beforeAll(() => {
  const prompt = vi.spyOn(Session.prototype, 'runPrompt').mockResolvedValue({ result: 'synthetic response', cost: 0 });
  return () => { prompt.mockRestore(); };
});

describe('Scheduled Runs API', () => {
  let server: WebServer;
  let baseUrl: string;
  let ownerFetch: typeof fetch;
  const createdRuns: string[] = [];

  beforeAll(async () => {
    const signIn = await prepareHttpOwner();
    server = new WebServer(0, false, true);
    await startBehindFront(server);
    baseUrl = `http://localhost:${server.boundPort}`;
    ownerFetch = await signIn(baseUrl);
  });

  afterAll(async () => {
    // Cancel any remaining runs
    for (const runId of createdRuns) {
      try {
        await ownerFetch(`${baseUrl}/api/scheduled/${runId}`, { method: 'DELETE' });
      } catch { /* The fixture server's stop below also tears down its runs. */ }
    }
    await server.stop();
  });

  function observeIteration() {
    const loop = server['runScheduledLoop'].bind(server);
    let pending: Promise<void> | undefined;
    let selected: string | undefined;
    server['runScheduledLoop'] = id => {
      selected = id;
      pending = loop(id);
      return pending;
    };
    return {
      async start() {
        const run = await server['startScheduledRun']('test scheduled dispatch', tmpdir(), 1);
        expect(selected).toBe(run.id);
        return run;
      },
      async stop() {
        if (!selected) throw new Error('Missing scheduled run');
        await server['stopScheduledRun'](selected);
      },
      settled() {
        if (!pending) throw new Error('Scheduled loop did not start');
        return pending;
      },
      restore() { server['runScheduledLoop'] = loop; },
    };
  }

  it.each(['registration', 'publication', 'listeners'] as const)('refuses dispatch when stopped during %s', async boundary => {
    const iteration = observeIteration();
    const register = server['registerSessionWithLayout'].bind(server);
    const listen = server['setupSessionListeners'].bind(server);
    const layouts = server['tabLayouts'];
    const publish = layouts.sessionCreated.bind(layouts);
    layouts.sessionCreated = async (...args) => {
      const layout = await publish(...args);
      if (boundary === 'publication') await cancel();
      return layout;
    };
    const cancel = vi.fn(iteration.stop);
    server['registerSessionWithLayout'] = async (...args) => {
      if (boundary === 'registration') await cancel();
      return register(...args);
    };
    server['setupSessionListeners'] = async session => {
      await listen(session);
      if (boundary === 'listeners') await cancel();
    };
    const before = [...server['sessions'].keys()];
    try {
      const run = await iteration.start();
      await iteration.settled();
      expect(cancel).toHaveBeenCalledOnce();
      expect(Session.prototype.runPrompt).not.toHaveBeenCalled();
      expect(run).toMatchObject({ status: 'stopped', completedTasks: 0, sessionId: null });
      expect([...server['sessions'].keys()]).toEqual(before);
    } finally {
      iteration.restore();
      server['registerSessionWithLayout'] = register;
      server['setupSessionListeners'] = listen;
      layouts.sessionCreated = publish;
    }
  });

  it('counts a completed task when the deadline rules out the next iteration', async () => {
    const iteration = observeIteration();
    vi.mocked(Session.prototype.runPrompt).mockImplementationOnce(async function (this: Session) {
      const active = [...server['scheduledRuns'].values()].find(run => run.sessionId === this.id);
      if (!active) throw new Error('Missing scheduled run');
      active.endAt = Date.now() - 1;
      return { result: 'completed', cost: 4 };
    });
    try {
      const run = await iteration.start();
      await iteration.settled();
      expect(run).toMatchObject({ status: 'completed', completedTasks: 1, totalCost: 4, sessionId: null });
      expect(Session.prototype.runPrompt).toHaveBeenCalledOnce();
    } finally { iteration.restore(); }
  });

  it('revokes dispatch immediately and joins one cleanup on concurrent stops', async () => {
    const iteration = observeIteration();
    const original = server['cleanupSession'].bind(server);
    const cleanup = vi.fn(original);
    server['cleanupSession'] = cleanup;
    const observed: (boolean | undefined)[] = [];
    vi.mocked(Session.prototype.runPrompt).mockImplementationOnce(async (_, options) => {
      observed.push(options?.admitted?.());
      await Promise.all([iteration.stop(), iteration.stop()]);
      observed.push(options?.admitted?.());
      return { result: 'late response', cost: 5 };
    });
    try {
      const run = await iteration.start();
      await iteration.settled();
      expect(observed).toEqual([true, false]);
      expect(cleanup).toHaveBeenCalledOnce();
      expect(run).toMatchObject({ status: 'stopped', completedTasks: 0, totalCost: 0, sessionId: null });
    } finally {
      iteration.restore();
      server['cleanupSession'] = original;
    }
  });

  it.each(['replacement', 'uncertain dispatch', 'cleanup failure'] as const)(
    'retains the session without a second attempt after %s',
    async failure => {
      const iteration = observeIteration();
      const sessions = server['sessions'];
      const original = server['cleanupSession'].bind(server);
      const cleanup = vi.fn(original);
      server['cleanupSession'] = cleanup;
      if (failure === 'cleanup failure') cleanup.mockRejectedValueOnce(new Error('Cleanup failed'));
      const prompt = vi.mocked(Session.prototype.runPrompt);
      const expected = {
        replacement: /registration changed/,
        'uncertain dispatch': /unconfirmed/,
        'cleanup failure': /Cleanup failed/,
      }[failure];
      prompt.mockImplementationOnce(async function (this: Session) {
        if (failure === 'uncertain dispatch') throw new ProviderDispatchUnconfirmedError();
        if (failure === 'replacement') {
          // Even the same JS object, removed then reinstalled, has a new native registration.
          sessions.delete(this.id);
          sessions.set(this.id, this);
        }
        return { result: 'synthetic response', cost: 0 };
      });
      try {
        const run = await iteration.start();
        await expect(iteration.settled()).rejects.toThrow(expected);
        expect(run.status).toBe('stopped');
        await expect(iteration.stop()).rejects.toThrow(expected);
        expect(prompt).toHaveBeenCalledOnce();
        expect(cleanup).toHaveBeenCalledTimes(failure === 'cleanup failure' ? 1 : 0);
        const candidate = prompt.mock.contexts[0] as Session;
        expect(run.sessionId).toBe(candidate.id);
        expect(sessions.get(candidate.id)).toBe(candidate);
      } finally {
        iteration.restore();
        server['cleanupSession'] = original;
      }
    }
  );

  describe('GET /api/scheduled', () => {
    it('should return empty list initially', async () => {
      const response = await ownerFetch(`${baseUrl}/api/scheduled`);
      const data = await response.json();

      expect(Array.isArray(data.data)).toBe(true);
    });
  });

  describe('POST /api/scheduled', () => {
    it('refuses an unverified browser before creating a run', async () => {
      const before = await (await ownerFetch(`${baseUrl}/api/scheduled`)).json();
      const response = await fetch(`${baseUrl}/api/scheduled`, {
        method: 'POST',
        headers: { 'content-type': 'application/json', origin: baseUrl },
        body: JSON.stringify({ prompt: 'must not run', durationMinutes: 1 }),
      });
      expect(response.status).toBe(401);
      expect((await response.json()).success).toBe(false);
      const after = await (await ownerFetch(`${baseUrl}/api/scheduled`)).json();
      expect(after.data).toEqual(before.data);
    });

    it('should create a scheduled run', async () => {
      const response = await ownerFetch(`${baseUrl}/api/scheduled`, {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({
          prompt: 'echo test',
          workingDir: tmpdir(),
          durationMinutes: 1,
        }),
      });
      const data = await response.json();

      expect(data.success).toBe(true);
      expect(data.data.run).toBeDefined();
      expect(data.data.run.id).toBeDefined();
      expect(data.data.run.prompt).toBe('echo test');
      expect(data.data.run.durationMinutes).toBe(1);
      expect(data.data.run.status).toBe('running');

      createdRuns.push(data.data.run.id);

      // Stop the run immediately to avoid resource usage
      await ownerFetch(`${baseUrl}/api/scheduled/${data.data.run.id}`, { method: 'DELETE' });
    });

    it('should set correct timestamps', async () => {
      const beforeCreate = Date.now();

      const response = await ownerFetch(`${baseUrl}/api/scheduled`, {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({
          prompt: 'test timestamps',
          durationMinutes: 5,
        }),
      });
      const data = await response.json();

      const afterCreate = Date.now();

      expect(data.data.run.startedAt).toBeGreaterThanOrEqual(beforeCreate);
      expect(data.data.run.startedAt).toBeLessThanOrEqual(afterCreate);
      expect(data.data.run.endAt).toBe(data.data.run.startedAt + 5 * 60 * 1000);

      createdRuns.push(data.data.run.id);
      await ownerFetch(`${baseUrl}/api/scheduled/${data.data.run.id}`, { method: 'DELETE' });
    });

    it('should initialize with zero completed tasks and cost', async () => {
      const response = await ownerFetch(`${baseUrl}/api/scheduled`, {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({
          prompt: 'test initial values',
          durationMinutes: 1,
        }),
      });
      const data = await response.json();

      expect(data.data.run.completedTasks).toBe(0);
      expect(data.data.run.totalCost).toBe(0);
      // Logs may have 1 or more entries depending on timing
      expect(data.data.run.logs.length).toBeGreaterThanOrEqual(1);

      createdRuns.push(data.data.run.id);
      await ownerFetch(`${baseUrl}/api/scheduled/${data.data.run.id}`, { method: 'DELETE' });
    });
  });

  describe('GET /api/scheduled/:id', () => {
    it('should return scheduled run details', async () => {
      // Create a run first
      const createRes = await ownerFetch(`${baseUrl}/api/scheduled`, {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({
          prompt: 'test get',
          durationMinutes: 1,
        }),
      });
      const createData = await createRes.json();
      const runId = createData.data.run.id;
      createdRuns.push(runId);

      // Get the run
      const response = await ownerFetch(`${baseUrl}/api/scheduled/${runId}`);
      const data = await response.json();

      expect(data.data.id).toBe(runId);
      expect(data.data.prompt).toBe('test get');

      await ownerFetch(`${baseUrl}/api/scheduled/${runId}`, { method: 'DELETE' });
    });

    it('should return error for non-existent run', async () => {
      const response = await ownerFetch(`${baseUrl}/api/scheduled/non-existent-id`);
      const data = await response.json();

      expect(data.error).toBe('Scheduled run not found');
    });
  });

  describe('DELETE /api/scheduled/:id', () => {
    it('should stop a scheduled run', async () => {
      // Create a run
      const createRes = await ownerFetch(`${baseUrl}/api/scheduled`, {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({
          prompt: 'test delete',
          durationMinutes: 10,
        }),
      });
      const createData = await createRes.json();
      const runId = createData.data.run.id;

      // Delete/stop the run
      const response = await ownerFetch(`${baseUrl}/api/scheduled/${runId}`, {
        method: 'DELETE',
      });
      const data = await response.json();

      expect(data.success).toBe(true);

      // Verify it's stopped
      const getRes = await ownerFetch(`${baseUrl}/api/scheduled/${runId}`);
      const runData = await getRes.json();
      expect(runData.data.status).toBe('stopped');
    });

    it('should return error for non-existent run', async () => {
      const response = await ownerFetch(`${baseUrl}/api/scheduled/non-existent-id`, {
        method: 'DELETE',
      });
      const data = await response.json();

      expect(data.success).toBe(false);
      expect(data.error).toBe('Scheduled run not found');
    });
  });
});

describe('Quick Run API', () => {
  let server: WebServer;
  let baseUrl: string;
  let ownerFetch: typeof fetch;

  beforeAll(async () => {
    const signIn = await prepareHttpOwner();
    server = new WebServer(0, false, true);
    await startBehindFront(server);
    baseUrl = `http://localhost:${server.boundPort}`;
    ownerFetch = await signIn(baseUrl);
  });

  afterAll(async () => {
    await server.stop();
  });

  describe('POST /api/run', () => {
    it.each([true, false])('runs the prompt with an explicit directory set to %s', async explicit => {
      const workingDir = explicit ? tmpdir() : process.cwd();
      const response = await ownerFetch(`${baseUrl}/api/run`, {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ prompt: 'test prompt', ...(explicit && { workingDir }) }),
      });
      const data = await response.json();
      expect(data).toMatchObject({ success: true, data: {
        sessionId: expect.any(String), result: 'synthetic response', cost: 0,
      } });
      const prompt = vi.mocked(Session.prototype.runPrompt);
      expect(prompt).toHaveBeenCalledOnce();
      expect(prompt.mock.contexts[0]).toMatchObject({ id: data.data.sessionId, workingDir });
    });
  });
});
