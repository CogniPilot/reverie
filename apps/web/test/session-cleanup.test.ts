import { prepareHttpOwner } from './helpers/real-owner-fixture.js';
import { describe, it, expect, beforeAll, afterAll, afterEach, vi } from 'vitest';
import type { WebServer } from '../src/web/server.js';
import { mkdtempSync, rmSync } from 'node:fs';
import { join } from 'node:path';
import { homedir, tmpdir } from 'node:os';
import { safeRmHomeTree } from './mocks/index.js';

import { createBehindFront } from './helpers/front.js';
import { installFixtureClaude } from './helpers/fixture-claude.js';
import { subagentWatcher, type NativeSubagentSources } from '../src/subagent-watcher.js';
const CASES_DIR = join(homedir(), 'reverie-cases');

const restoreClaude = installFixtureClaude();
afterAll(restoreClaude);

// Load the module with the fixture on PATH before timing server startup.
// The real front still installs its lanes before we construct the server.
const { WebServer: CleanupServer } = await import('../src/web/server.js');

function startCleanupServer(): Promise<WebServer> {
  return createBehindFront(() => new CleanupServer(0, false, true));
}

/**
 * Session Cleanup Tests
 *
 * Tests for automatic session cleanup and resource management
 */
describe('Session Cleanup', () => {
  let server: WebServer;
  let baseUrl: string;
  let ownerFetch: typeof fetch;
  let testWorkingDir: string;
  const createdCases: string[] = [];
  const createdSessions: string[] = [];

  beforeAll(async () => {
    const signIn = await prepareHttpOwner();
    testWorkingDir = mkdtempSync(join(tmpdir(), 'reverie-cleanup-test-'));
    server = await startCleanupServer();
    baseUrl = `http://localhost:${server.boundPort}`;
    ownerFetch = await signIn(baseUrl);
  });

  afterEach(() => {
    // Clean up cases created during this test (containment-gated).
    while (createdCases.length > 0) {
      safeRmHomeTree(join(CASES_DIR, createdCases.pop()!));
    }
  });

  afterAll(async () => {
    // Cleanup all sessions
    for (const sessionId of createdSessions) {
      try {
        await ownerFetch(`${baseUrl}/api/sessions/${sessionId}`, { method: 'DELETE' });
      } catch { /* The fixture server's stop below also tears down its sessions. */ }
    }
    await server?.stop();
    if (testWorkingDir) rmSync(testWorkingDir, { recursive: true, force: true });
  }, 60000);

  describe('Session Deletion', () => {
    it.each(['unconfirmed', 'late registration'])('retains the session for retry after a subagent stop with %s', async issue => {
      const created = await ownerFetch(`${baseUrl}/api/sessions`, {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ workingDir: testWorkingDir }),
      });
      const { data } = await created.json();
      const id = data.session.id;
      createdSessions.push(id);
      const url = `${baseUrl}/api/sessions/${id}`;
      const roster = subagentWatcher.removalRoster as NativeSubagentSources;
      const agentId = `child-${id}`;
      let generation: number | undefined;
      const stop = vi.spyOn(subagentWatcher, 'killSubagentsForSession').mockImplementationOnce(async () => {
        if (issue === 'unconfirmed') throw new Error('Original subagent exit unconfirmed');
        generation = roster.registerAgent({
          sessionId: id, agentId, projectHash: subagentWatcher.getProjectHashForDir(testWorkingDir),
          filePath: join(testWorkingDir, `agent-${agentId}.jsonl`), metadata: false, fileSize: 1,
          startedAt: new Date().toISOString(), lastActivityAt: Date.now(),
        })?.row.generation;
      });
      try {
        const first = await ownerFetch(url, { method: 'DELETE' });
        expect(stop).toHaveBeenCalledOnce();
        if (issue === 'late registration') expect(generation).toBeDefined();
        expect(first.ok).toBe(false);
        expect((await ownerFetch(url)).status).toBe(200);
        if (generation != null) roster.removeAgent(agentId, generation);
        expect((await ownerFetch(url, { method: 'DELETE' })).ok).toBe(true);
        expect(stop).toHaveBeenCalledTimes(2);
        expect((await ownerFetch(url)).status).toBe(404);
      } finally {
        if (generation != null) roster.removeAgent(agentId, generation);
        stop.mockRestore();
      }
    });

    it('rejects before stopping the session when layout deletion preparation fails', async () => {
      const createRes = await ownerFetch(`${baseUrl}/api/sessions`, {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ workingDir: testWorkingDir }),
      });
      const created = await createRes.json();
      const id = created.data.session.id;
      createdSessions.push(id);
      const internals = server as unknown as {
        tabLayouts: { runSessionDeletion: (...args: unknown[]) => Promise<unknown> };
      };
      const deletionSpy = vi
        .spyOn(internals.tabLayouts, 'runSessionDeletion')
        .mockRejectedValueOnce(new Error('layout prune unavailable'));
      try {
        const deleteRes = await ownerFetch(`${baseUrl}/api/sessions/${id}`, { method: 'DELETE' });
        const getRes = await ownerFetch(`${baseUrl}/api/sessions/${id}`);

        expect(deleteRes.status).toBe(500);
        expect(getRes.status).toBe(200);
      } finally {
        deletionSpy.mockRestore();
      }
    });

    it('should properly stop and cleanup interactive session', async () => {
      const caseName = `cleanup-test-${Date.now()}`;
      createdCases.push(caseName);

      // Create and start interactive session
      const quickStartRes = await ownerFetch(`${baseUrl}/api/quick-start`, {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ caseName }),
      });
      const quickStartData = await quickStartRes.json();
      expect(quickStartData.success).toBe(true);

      // Delete the session
      const deleteRes = await ownerFetch(`${baseUrl}/api/sessions/${quickStartData.data.sessionId}`, {
        method: 'DELETE',
      });
      const deleteData = await deleteRes.json();
      expect(deleteData.success).toBe(true);

      // Verify session is gone
      const getRes = await ownerFetch(`${baseUrl}/api/sessions/${quickStartData.data.sessionId}`);
      const getData = await getRes.json();
      expect(getData.error).toContain('not found');
    });

    it('should cleanup multiple sessions when deleted', async () => {
      const sessionIds: string[] = [];

      // Create multiple sessions
      for (let i = 0; i < 3; i++) {
        const caseName = `multi-cleanup-${Date.now()}-${i}`;
        createdCases.push(caseName);

        const res = await ownerFetch(`${baseUrl}/api/quick-start`, {
          method: 'POST',
          headers: { 'Content-Type': 'application/json' },
          body: JSON.stringify({ caseName }),
        });
        const data = await res.json();
        expect(data.success).toBe(true);
        sessionIds.push(data.data.sessionId);
      }

      // Delete all sessions
      for (const id of sessionIds) {
        const deleteRes = await ownerFetch(`${baseUrl}/api/sessions/${id}`, {
          method: 'DELETE',
        });
        const deleteData = await deleteRes.json();
        expect(deleteData.success).toBe(true);
      }

      // Verify all sessions are gone
      const listRes = await ownerFetch(`${baseUrl}/api/sessions`);
      const sessions = await listRes.json();
      for (const id of sessionIds) {
        expect(sessions.data.find((s: any) => s.id === id)).toBeUndefined();
      }
    }, 60000); // Extended timeout for multi-session test
  });

  describe('Scheduled Run Cleanup', () => {
    it('should properly stop scheduled run', async () => {
      // Create a scheduled run
      const createRes = await ownerFetch(`${baseUrl}/api/scheduled`, {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({
          prompt: 'test cleanup',
          workingDir: '/tmp',
          durationMinutes: 1,
        }),
      });
      const createData = await createRes.json();
      expect(createData.success).toBe(true);

      // Stop the scheduled run
      const stopRes = await ownerFetch(`${baseUrl}/api/scheduled/${createData.data.run.id}`, {
        method: 'DELETE',
      });
      const stopData = await stopRes.json();
      expect(stopData.success).toBe(true);

      // Verify status is stopped
      const getRes = await ownerFetch(`${baseUrl}/api/scheduled/${createData.data.run.id}`);
      const getData = await getRes.json();
      expect(getData.data.status).toBe('stopped');
    });
  });
});

describe('Resource Management', () => {
  let server: WebServer;
  let baseUrl: string;
  let ownerFetch: typeof fetch;
  const createdCases: string[] = [];

  beforeAll(async () => {
    const signIn = await prepareHttpOwner();
    server = await startCleanupServer();
    baseUrl = `http://localhost:${server.boundPort}`;
    ownerFetch = await signIn(baseUrl);
  });

  afterAll(async () => {
    for (const caseName of createdCases) {
      safeRmHomeTree(join(CASES_DIR, caseName));
    }
    await server?.stop();
  }, 60000);

  it('should handle rapid session creation and deletion', async () => {
    // Get initial session count (may have restored sessions from other tests)
    const initialRes = await ownerFetch(`${baseUrl}/api/sessions`);
    const initialSessions = await initialRes.json();
    const initialCount = initialSessions.data.length;

    const iterations = 5;
    const createdSessionIds: string[] = [];

    for (let i = 0; i < iterations; i++) {
      const caseName = `rapid-${Date.now()}-${i}`;
      createdCases.push(caseName);

      // Create
      const createRes = await ownerFetch(`${baseUrl}/api/quick-start`, {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ caseName }),
      });
      const createData = await createRes.json();
      expect(createData.success).toBe(true);
      createdSessionIds.push(createData.data.sessionId);

      // Delete immediately
      const deleteRes = await ownerFetch(`${baseUrl}/api/sessions/${createData.data.sessionId}`, {
        method: 'DELETE',
      });
      const deleteData = await deleteRes.json();
      expect(deleteData.success).toBe(true);

      // Small delay to allow async cleanup to complete
      await new Promise((resolve) => setTimeout(resolve, 100));
    }

    // Wait a bit more for all cleanup to complete
    await new Promise((resolve) => setTimeout(resolve, 500));

    // Verify created sessions were deleted (account for restored sessions from other tests)
    const listRes = await ownerFetch(`${baseUrl}/api/sessions`);
    const sessions = await listRes.json();

    // None of the sessions we created should still exist
    for (const sessionId of createdSessionIds) {
      expect(sessions.data.find((s: { id: string }) => s.id === sessionId)).toBeUndefined();
    }

    // Session count should be back to initial (or less if some restored sessions were cleaned up)
    expect(sessions.data.length).toBeLessThanOrEqual(initialCount);
  });

  it('should clear terminal buffer after session stop', async () => {
    const caseName = `buffer-clear-${Date.now()}`;
    createdCases.push(caseName);

    // Create session
    const createRes = await ownerFetch(`${baseUrl}/api/quick-start`, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ caseName }),
    });
    const createData = await createRes.json();
    expect(createData.success).toBe(true);

    // Wait for some terminal output - Claude startup time can vary
    await new Promise((resolve) => setTimeout(resolve, 2000));

    // Get terminal buffer before stop - may or may not have content depending on timing
    const terminalRes = await ownerFetch(`${baseUrl}/api/sessions/${createData.data.sessionId}/terminal`);
    const terminalData = await terminalRes.json();
    // Just verify the property exists
    expect(terminalData.data.terminalBuffer).toBeDefined();

    // Delete session
    await ownerFetch(`${baseUrl}/api/sessions/${createData.data.sessionId}`, {
      method: 'DELETE',
    });

    // Session should be gone
    const afterRes = await ownerFetch(`${baseUrl}/api/sessions/${createData.data.sessionId}/terminal`);
    const afterData = await afterRes.json();
    expect(afterData.error).toContain('not found');
  });
});
