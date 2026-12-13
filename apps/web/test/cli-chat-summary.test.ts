import { describe, expect, it } from 'vitest';
import { mkdtempSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { agentChatSummary, agentChatDigest, type AgentDeps, type RequestOptions } from '../src/cli-agent.js';
function client(data: unknown, success = true) {
  const out: string[] = [],
    err: string[] = [],
    calls: RequestOptions[] = [];
  const deps: AgentDeps = {
    ctx: { apiUrl: 'http://fixture', selfId: '11111111-1111-4111-8111-111111111111' },
    json: false,
    io: { out: (text) => out.push(text), err: (text) => err.push(text) },
    request: async (_ctx, req) => {
      calls.push(req);
      return { status: success ? 200 : 503, text: '', json: { success, data } };
    },
  };
  return { deps, out, err, calls };
}
describe('fresh read-only digest client', () => {
  const now = Date.UTC(2026, 9, 28, 4);
  const data = { version: 2, generatedAt: now, revision: 'a'.repeat(64), text: 'quoted digest' };
  it('uses one bounded GET without paging, ACKs or hook output', async () => {
    const c = client(data);
    c.deps.now = () => now;
    expect(await agentChatDigest(c.deps)).toBe(0);
    expect(c.calls).toEqual([{ method: 'GET', path: '/api/chatrooms/digest', timeoutMs: 2000 }]);
    expect(c.out).toEqual(['quoted digest']);
    c.deps.json = true;
    expect(await agentChatDigest(c.deps)).toBe(0);
    expect(JSON.parse(c.out[1])).toEqual(data);
  });
  it.each([undefined, { ...data, generatedAt: now - 30001 }, { ...data, generatedAt: now + 5001 },
    { ...data, generatedAt: null }, { ...data, text: 'x'.repeat(12001) }, { ...data, revision: 'fake' }, { ...data, version: 1 }])(
    'refuses stale or malformed context without an empty-attention claim: %s', async input => {
      const c = client(input);
      c.deps.now = () => now;
      expect(await agentChatDigest(c.deps)).not.toBe(0);
      expect(c.out).toEqual([]);
      expect(c.calls).toHaveLength(1);
    }
  );
});
describe('digest cursor options', () => {
  const now = Date.UTC(2026, 9, 28, 4);
  const data = { version: 2, generatedAt: now, revision: 'a'.repeat(64), text: 'quoted digest' };
  it('sends since=all for --all, POSTs the exact cursor for --since (also from @FILE), and refuses both together', async () => {
    const c = client(data);
    c.deps.now = () => now;
    expect(await agentChatDigest(c.deps, { all: true })).toBe(0);
    expect(await agentChatDigest(c.deps, { since: 'd1.abc' })).toBe(0);
    const file = join(mkdtempSync(join(tmpdir(), 'digest-cursor-')), 'cursor.txt');
    writeFileSync(file, 'd1.' + 'x'.repeat(200_000) + '\n');
    expect(await agentChatDigest(c.deps, { since: '@' + file })).toBe(0);
    expect(c.calls.map(({ method, query, body }) => [method, query, body && String(body.since).length])).toEqual([
      ['GET', { since: 'all' }, undefined], ['POST', undefined, 6], ['POST', undefined, 200_003],
    ]);
    expect(await agentChatDigest(c.deps, { since: '@' + file + '.missing' })).not.toBe(0);
    c.calls.splice(1);
    expect(await agentChatDigest(c.deps, { all: true, since: 'd1.abc' })).not.toBe(0);
    expect(await agentChatDigest(c.deps, { since: '' })).not.toBe(0);
    expect(c.calls).toHaveLength(1); // refused before any request
  });
});
describe('read-only summary client', () => {
  it('fetches own bounded summary and prints model context without API envelope', async () => {
    const c = client({ text: 'pending excerpt', total: 1 });
    expect(await agentChatSummary(c.deps, 'UserPromptSubmit')).toBe(0);
    expect(c.calls).toEqual([{ method: 'GET', path: '/api/chatrooms/turn-summary', timeoutMs: 2000, query: { fresh: 1 } }]);
    expect(JSON.parse(c.out[0])).toEqual({
      hookSpecificOutput: { hookEventName: 'UserPromptSubmit', additionalContext: 'pending excerpt' },
    });
  });
  it('returns empty hook context so the adapter can clear a previously shown snapshot', async () => {
    const c = client({ text: '' });
    expect(await agentChatSummary(c.deps, 'PostToolUse')).toBe(0);
    expect(JSON.parse(c.out[0]).hookSpecificOutput.additionalContext).toBe('');
  });
  it.each([undefined, { text: 'x'.repeat(3001) }, { text: 3 }])(
    'refuses malformed or over-budget data: %s',
    async (data) => {
      const c = client(data);
      expect(await agentChatSummary(c.deps, 'SessionStart')).not.toBe(0);
      expect(c.out).toEqual([]);
    }
  );
  it('does not turn an unavailable endpoint into no-pending context', async () => {
    const c = client({ text: '' }, false);
    expect(await agentChatSummary(c.deps, 'PostToolUse')).not.toBe(0);
    expect(c.out).toEqual([]);
  });
  it('rejects unsupported names before requesting and supports Admin JSON', async () => {
    const c = client({ text: 'pending', phoneMode: 'silent', total: 1 });
    expect(await agentChatSummary(c.deps, 'Stop')).not.toBe(0);
    expect(c.calls).toHaveLength(0);
    c.deps.json = true;
    expect(await agentChatSummary(c.deps)).toBe(0);
    expect(JSON.parse(c.out[0])).toEqual({ text: 'pending', phoneMode: 'silent', total: 1 });
  });
});
