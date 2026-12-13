import { describe, expect, it } from 'vitest';
import { agentPlans, agentPlansShow, type AgentDeps, type RequestOptions } from '../src/cli-agent.js';

function fixture(json: boolean) {
  const row = { id: 'acct-1', label: 'Codex Gmail', bankedResets: { availableCount: 2, earliestExpiresAt: null } };
  const requests: RequestOptions[] = [];
  const out: string[] = [];
  const deps: AgentDeps = {
    ctx: { apiUrl: 'http://office.invalid', selfId: 'self' },
    json,
    io: { out: (line) => out.push(line), err: (line) => out.push(line) },
    request: async (_, request) => {
      requests.push(request);
      return {
        status: 200, text: '',
        json: { success: true, data: {
          result: request.query?.name === undefined ? [row] : row,
          text: "  banked resets: 2\n  apply it from the provider's own account page",
        } },
      };
    },
  };
  return { row, out, deps, requests };
}

describe('Plans terminal client', () => {
  it('prints the server report for the requested account', async () => {
    const { out, deps, requests } = fixture(false);
    expect(await agentPlansShow(deps, { name: 'codex gmail' })).toBe(0);
    expect(requests).toEqual([{ method: 'GET', path: '/api/v1/plans', query: { view: 'terminal', name: 'codex gmail' } }]);
    expect(out).toEqual(["  banked resets: 2\n  apply it from the provider's own account page"]);
  });

  it('preserves the unwrapped list and account JSON shapes', async () => {
    const { row, out, deps } = fixture(true);
    expect(await agentPlans(deps)).toBe(0);
    expect(await agentPlansShow(deps, { name: 'acct-1' })).toBe(0);
    expect(out.map((value) => JSON.parse(value))).toEqual([[row], row]);
  });
});
