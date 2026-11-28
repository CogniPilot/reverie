/** A laptop's reverie runs the office's own client: the office serves it, the laptop fetches, checks and runs it. */
import { afterAll, describe, expect, it, vi } from 'vitest';
import * as fs from 'node:fs';
import { join } from 'node:path';
import { tmpdir } from 'node:os';
import { createHash } from 'node:crypto';
import Fastify from 'fastify';
import { OfficeWorkerClient, registerWorkerClientRoutes } from '../src/worker-client-office.js';
import {
  FOLLOWING_ENV,
  INSTALLED_SCRIPT,
  followOfficeClient,
  followsOffice,
  runScript,
  type FollowDeps,
} from '../src/worker-client-follow.js';
import type { ApiResponse, RequestOptions } from '../src/cli-agent.js';

const sha = (bytes: Uint8Array | string) => createHash('sha256').update(bytes).digest('hex');
const roots: string[] = [];
function folder(prefix: string): string {
  const root = fs.mkdtempSync(join(tmpdir(), prefix));
  roots.push(root);
  return root;
}
afterAll(() => {
  for (const root of roots) fs.rmSync(root, { recursive: true, force: true });
});

/** A capsule laid out as the office image carries it; the file custody check is the manifest module's own. */
function capsule(bundle: string) {
  const root = folder('office-client-');
  fs.mkdirSync(join(root, 'bin'));
  fs.writeFileSync(join(root, 'bin/reverie.mjs'), bundle);
  const manifest = JSON.stringify({
    version: 1,
    purpose: 'reverie-worker-client-v1',
    files: [{ path: 'bin/reverie.mjs', sha256: sha(bundle), bytes: Buffer.byteLength(bundle), mode: 0o444 }],
  });
  fs.writeFileSync(join(root, 'manifest.json'), manifest);
  return { root, digest: sha(manifest) };
}

describe('the office serves its own worker client', () => {
  const bundle = 'console.log("office client");\n';
  const inspect = vi.fn(() => ({ nodeMajor: 22 }));

  it('describes the client its configuration names and serves the exact bundle to a laptop agent only', async () => {
    const { root, digest } = capsule(bundle);
    const client = new OfficeWorkerClient(digest, { root, inspect });
    const app = Fastify();
    registerWorkerClientRoutes(
      app,
      () => client,
      (request) => request.headers['x-test-worker'] === '1'
    );
    const refused = await app.inject({ method: 'GET', url: '/api/worker-client' });
    expect(refused.statusCode).toBe(403);
    expect((await app.inject({ method: 'GET', url: '/api/worker-client/bundle' })).statusCode).toBe(403);

    const described = await app.inject({ method: 'GET', url: '/api/worker-client', headers: { 'x-test-worker': '1' } });
    expect(described.statusCode).toBe(200);
    expect(described.json()).toEqual({
      success: true,
      data: {
        version: 1,
        purpose: 'reverie-office-worker-client-v1',
        manifestDigest: digest,
        bundle: { sha256: sha(bundle), bytes: Buffer.byteLength(bundle) },
        nodeMajor: 22,
      },
    });
    const served = await app.inject({
      method: 'GET',
      url: '/api/worker-client/bundle',
      headers: { 'x-test-worker': '1' },
    });
    expect(served.statusCode).toBe(200);
    expect(served.headers['content-length']).toBe(String(Buffer.byteLength(bundle)));
    expect(served.rawPayload.toString()).toBe(bundle);
    // Every file was checked against the configured digest, once.
    expect(inspect).toHaveBeenCalledWith(root, digest);
    expect(inspect).toHaveBeenCalledTimes(1);
    await app.close();
  });

  it('serves nothing when the capsule is not the one the configuration names', async () => {
    const { root, digest } = capsule(bundle);
    fs.chmodSync(join(root, 'bin/reverie.mjs'), 0o644);
    fs.writeFileSync(join(root, 'bin/reverie.mjs'), 'console.log("changed");\n');
    const client = new OfficeWorkerClient(digest, { root, inspect: () => ({ nodeMajor: 22 }) });
    expect(() => client.read()).toThrow(/the bundle differs/);
    const app = Fastify();
    registerWorkerClientRoutes(
      app,
      () => client,
      () => true
    );
    const answered = await app.inject({ method: 'GET', url: '/api/worker-client' });
    expect(answered.statusCode).toBe(503);
    expect(answered.json().error).toMatch(/could not be read/);
    expect(() => new OfficeWorkerClient('a'.repeat(64), { root, inspect: () => ({ nodeMajor: 22 }) }).read()).toThrow(
      /manifest differs/
    );
    await app.close();
  });
});

describe("a laptop's reverie follows the office's client", () => {
  const ownManifest = Buffer.from('{"own":true}');
  const officeBundle = 'console.log("office");\n';
  const office = {
    version: 1,
    purpose: 'reverie-office-worker-client-v1',
    manifestDigest: 'b'.repeat(64),
    bundle: { sha256: sha(officeBundle), bytes: Buffer.byteLength(officeBundle) },
    nodeMajor: 22,
  };
  const env = {
    REVERIE_API_URL: 'http://office.test:3000',
    REVERIE_SESSION_ID: '33333333-3333-4333-8333-333333333333',
    REVERIE_WORKER_IDENTITY_FILE: '/home/agent/.reverie/worker-identity',
  };

  function fixture(overrides: Partial<FollowDeps> = {}, answers: Partial<Record<string, ApiResponse>> = {}) {
    const calls: RequestOptions[] = [];
    const runs: { script: string; args: readonly string[]; env: NodeJS.ProcessEnv }[] = [];
    const notes: string[] = [];
    const cacheDir = join(folder('follow-'), 'cache');
    const deps: FollowDeps = {
      argv: ['/opt/reverie-worker-client/bin/node', INSTALLED_SCRIPT, 'agent', 'escalation', 'show', 'x'],
      env,
      uid: process.getuid!(),
      nodeMajor: 22,
      ownManifest: () => ownManifest,
      context: () => ({ apiUrl: env.REVERIE_API_URL, selfId: env.REVERIE_SESSION_ID, workerIdentity: 'token' }),
      request: async (_ctx, options) => {
        calls.push(options);
        const answer = answers[options.path];
        if (answer) return answer;
        if (options.path === '/api/worker-client')
          return { status: 200, text: '', json: { success: true, data: office } };
        if (options.path === '/api/worker-client/bundle')
          return { status: 200, text: '', bytes: Buffer.from(officeBundle) };
        return { status: 404, text: '' };
      },
      cacheDir,
      run: async (script, args, childEnv) => {
        runs.push({ script, args, env: childEnv });
        return 7;
      },
      note: (line) => notes.push(line),
      ...overrides,
    };
    return { deps, calls, runs, notes, cacheDir };
  }

  it('runs the office client in place of its own when the two differ, and keeps it for the next command', async () => {
    const f = fixture();
    expect(await followOfficeClient(f.deps)).toBe(7);
    expect(f.calls.map((call) => call.path)).toEqual(['/api/worker-client', '/api/worker-client/bundle']);
    expect(f.calls[1]!.binary).toEqual({ maxBytes: office.bundle.bytes, deadlineMs: expect.any(Number) });
    const script = join(f.cacheDir, office.bundle.sha256 + '.mjs');
    expect(f.runs).toEqual([
      { script, args: ['agent', 'escalation', 'show', 'x'], env: { ...env, [FOLLOWING_ENV]: office.manifestDigest } },
    ]);
    expect(fs.readFileSync(script, 'utf8')).toBe(officeBundle);
    expect(fs.statSync(f.cacheDir).mode & 0o777).toBe(0o700);
    expect(f.notes).toEqual([]);
    // The kept copy is checked and used; only the description is asked for again.
    f.calls.length = 0;
    expect(await followOfficeClient(f.deps)).toBe(7);
    expect(f.calls.map((call) => call.path)).toEqual(['/api/worker-client']);
  });

  it('runs its own client when it is the office client', async () => {
    const f = fixture({ ownManifest: () => Buffer.from('{"office":true}') });
    const same = { ...office, manifestDigest: sha('{"office":true}') };
    f.deps.request = async (_ctx, options) => {
      f.calls.push(options);
      return { status: 200, text: '', json: { success: true, data: same } };
    };
    expect(await followOfficeClient(f.deps)).toBeUndefined();
    expect(f.calls.map((call) => call.path)).toEqual(['/api/worker-client']);
    expect(f.runs).toEqual([]);
  });

  it('never follows for the capsule roles, as root, inside the office client, or outside the installed capsule', () => {
    const base = fixture().deps;
    expect(followsOffice(base)).toBe(true);
    for (const role of ['worker-client', 'worker-callback', '--help'])
      expect(followsOffice({ ...base, argv: [base.argv[0]!, INSTALLED_SCRIPT, role] })).toBe(false);
    expect(followsOffice({ ...base, argv: [base.argv[0]!, INSTALLED_SCRIPT] })).toBe(false);
    expect(followsOffice({ ...base, uid: 0 })).toBe(false);
    expect(followsOffice({ ...base, env: { ...env, [FOLLOWING_ENV]: 'b'.repeat(64) } })).toBe(false);
    expect(followsOffice({ ...base, argv: [base.argv[0]!, '/tmp/reverie.mjs', 'agent'] })).toBe(false);
    expect(followsOffice({ ...base, env: { ...env, REVERIE_WORKER_IDENTITY_FILE: '' } })).toBe(false);
  });

  it('runs its own client, silently, when the office has no such route or does not answer', async () => {
    const older = fixture({}, { '/api/worker-client': { status: 404, text: 'Not Found' } });
    expect(await followOfficeClient(older.deps)).toBeUndefined();
    const down = fixture();
    down.deps.request = () => Promise.reject(new Error('connect ECONNREFUSED'));
    expect(await followOfficeClient(down.deps)).toBeUndefined();
    expect([...older.notes, ...down.notes, ...older.runs, ...down.runs]).toEqual([]);
  });

  it('refuses a client that is not the one the office described, and says why', async () => {
    const f = fixture({}, { '/api/worker-client/bundle': { status: 200, text: '', bytes: Buffer.from('evil();\n') } });
    // The same length, other bytes.
    const g = fixture(
      {},
      {
        '/api/worker-client/bundle': { status: 200, text: '', bytes: Buffer.from('x'.repeat(office.bundle.bytes)) },
      }
    );
    expect(await followOfficeClient(f.deps)).toBeUndefined();
    expect(await followOfficeClient(g.deps)).toBeUndefined();
    expect([...f.runs, ...g.runs]).toEqual([]);
    expect(g.notes).toEqual([expect.stringMatching(/not the one it described.*this laptop's own client runs instead/)]);
    expect(fs.readdirSync(g.cacheDir)).toEqual([]);
  });

  it('refuses a folder that is not private and a client built for another Node', async () => {
    const shared = fixture();
    fs.mkdirSync(shared.cacheDir, { mode: 0o755 });
    fs.chmodSync(shared.cacheDir, 0o755);
    expect(await followOfficeClient(shared.deps)).toBeUndefined();
    expect(shared.notes).toEqual([expect.stringMatching(/not private to this user/)]);
    const node = fixture({ nodeMajor: 20 });
    expect(await followOfficeClient(node.deps)).toBeUndefined();
    expect(node.notes).toEqual([expect.stringMatching(/built for Node 22 and this laptop has Node 20/)]);
    expect([...shared.runs, ...node.runs]).toEqual([]);
  });

  it('runs its own client when the office client cannot be started', async () => {
    const f = fixture({ run: async () => undefined });
    expect(await followOfficeClient(f.deps)).toBeUndefined();
    expect(f.notes).toEqual([expect.stringMatching(/could not be started/)]);
  });

  it('runs the script with the same arguments and environment and returns its exit status', async () => {
    const root = folder('follow-run-');
    const script = join(root, 'client.mjs'),
      out = join(root, 'out.json');
    fs.writeFileSync(
      script,
      "import fs from 'node:fs';" +
        'fs.writeFileSync(process.env.OUT, JSON.stringify([process.argv.slice(2), process.env.MARK]));process.exit(5);\n'
    );
    expect(await runScript(script, ['agent', 'say', 'hi there'], { ...process.env, MARK: 'office', OUT: out })).toBe(5);
    expect(JSON.parse(fs.readFileSync(out, 'utf8'))).toEqual([['agent', 'say', 'hi there'], 'office']);
  });
});
