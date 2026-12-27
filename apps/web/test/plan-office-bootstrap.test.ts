import Fastify from 'fastify';
import cookie from '@fastify/cookie';
import { mkdtemp, readFile, rm, stat } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { describe, expect, it } from 'vitest';
import { OwnerAuthStore } from '../src/owner-auth/store.js';
import { OwnerAuthService } from '../src/owner-auth/service.js';
import { registerOwnerRoutes } from '../src/owner-auth/routes.js';
import { registerConsoleSignIn } from './helpers/console-sign-in.js';
import { OWNER_COOKIE } from '../src/owner-auth/policy.js';
import { browserInputNeedsReload, INPUT_PROTOCOL_HEADER } from '../src/web/browser-input-protocol.js';
import { PlanOfficeBootstrap, seedPlanOffice } from './helpers/plan-office-bootstrap.js';
import {
  authenticateRestartedPlanOfficeOwner,
  enrollIsolatedPlanOfficeOwner,
  resumeIsolatedPlanOfficeOwner,
} from './helpers/docker-continuation-auth-canary.js';

const contract = {
  version: 1,
  purpose: 'reverie-ci-plan-office-bootstrap-v1',
  employees: [
    {
      employeeId: '10000000-0000-4000-8000-000000000001',
      sessionId: '20000000-0000-4000-8000-000000000002',
      nativeThreadId: '30000000-0000-4000-8000-000000000003',
      name: 'CI Worker',
      account: 'ci-plan-a',
      permissions: { moveOwnPlan: true },
    },
  ],
};
describe('isolated plan-office bootstrap boundaries', () => {
  it('authenticates the same account after a real owner service restart with one login and no setup', async () => {
    const directory = await mkdtemp(join(tmpdir(), 'plan-office-restart-'));
    const start = async () => {
      const app = Fastify();
      await app.register(cookie);
      const service = new OwnerAuthService({
        store: new OwnerAuthStore(join(directory, 'owner-auth.json')),
        auditFile: join(directory, 'audit.jsonl'),
        setupEnabled: true,
      });
      registerOwnerRoutes(app, service);
    registerConsoleSignIn(app, service, false);
      const endpoint = await app.listen({ port: 0, host: '127.0.0.1' });
      return { app, endpoint };
    };
    let control = await start();
    try {
      await enrollIsolatedPlanOfficeOwner(control.endpoint, directory);
      await control.app.close();
      control = await start();
      await expect(resumeIsolatedPlanOfficeOwner(control.endpoint, directory)).rejects.toThrow('Current actual owner login');
      const owner = await authenticateRestartedPlanOfficeOwner(control.endpoint, directory, 'a'.repeat(64));
      expect(owner.requests().map(({method, path}) => [method, path])).toEqual([
        ['GET', '/api/owner/status'], ['POST', '/api/owner/login'], ['GET', '/api/owner/status'],
      ]);
      const status = await (await owner.request('/api/owner/status')).json();
      expect(status).toMatchObject({data: {username: 'canary-owner', signedIn: true, mustChange: false, policy: 'enforce'}});
      await expect(authenticateRestartedPlanOfficeOwner(control.endpoint, directory, 'a'.repeat(64))).rejects.toThrow();
    } finally {
      await control.app.close();
      await rm(directory, {recursive: true, force: true});
    }
  });
  it('does not accept seeded native bindings, live phases or an uncontrolled account path', async () => {
    expect(PlanOfficeBootstrap.parse(contract).employees[0]!.permissions.managePlans).toBe(false);
    for (const extra of [{ dockerBinding: {} }, { phase: 'ready' }, { account: '/personal/account' }])
      expect(() =>
        PlanOfficeBootstrap.parse({ ...contract, employees: [{ ...contract.employees[0], ...extra }] })
      ).toThrow();
    await expect(seedPlanOffice(contract)).rejects.toThrow('isolated Docker control fixture');
  });
  it('obtains its owner cookie through the real enrollment/login API and never forwards it to another origin', async () => {
    const directory = await mkdtemp(join(tmpdir(), 'plan-office-owner-'));
    const app = Fastify();
    try {
      const service = new OwnerAuthService({
        store: new OwnerAuthStore(join(directory, 'owner-auth.json')),
        auditFile: join(directory, 'audit.jsonl'),
        setupEnabled: true,
      });
      await app.register(cookie);
      registerOwnerRoutes(app, service);
    registerConsoleSignIn(app, service, false);
      let calls = 0;
      app.get('/api/fixture/owner', (request, reply) => {
        calls++;
        expect(request.headers[INPUT_PROTOCOL_HEADER]).toBeUndefined();
        if (!service.session(request.cookies[OWNER_COOKIE])) return reply.code(403).send({ success: false });
        return { success: true, data: { actualOwner: true } };
      });
      const inputRoute = '/api/sessions/' + contract.employees[0]!.sessionId + '/input';
      const inputs: unknown[] = [];
      app.post(inputRoute, (request, reply) => {
        if (!service.session(request.cookies[OWNER_COOKIE])) return reply.code(403).send({ success: false });
        if (request.headers.origin !== 'http://' + request.headers.host) return reply.code(403).send({ success: false });
        if (browserInputNeedsReload(request, request.headers[INPUT_PROTOCOL_HEADER]))
          return reply.code(409).send({ success: false, reloadRequired: true });
        inputs.push(request.body);
        return { success: true, data: { pending: true } };
      });
      await app.listen({ port: 0, host: '127.0.0.1' });
      const address = app.server.address();
      if (!address || typeof address === 'string') throw Error('Actual ephemeral owner API required');
      const endpoint = 'http://127.0.0.1:' + address.port;
      const owner = await enrollIsolatedPlanOfficeOwner(endpoint, directory);
      const response = await owner.request('/api/fixture/owner');
      expect(response.status).toBe(200);
      expect(await response.json()).toEqual({ success: true, data: { actualOwner: true } });
      for (const path of [
        'https://other.invalid/api/fixture/owner',
        '//other.invalid/api/fixture/owner',
        '/api/../../owner/login',
      ])
        await expect(owner.request(path)).rejects.toThrow('Only this disposable office API');
      expect(calls).toBe(1);
      expect((await stat(owner.ownerSessionFile)).mode & 0o777).toBe(0o600);
      expect(JSON.parse(await readFile(owner.ownerSessionFile, 'utf8')).cookie).toMatch(/^reverie_owner=/);
      expect(owner.requests().map((r) => r.path)).toEqual([
        '/api/owner/status',
        '/api/owner/setup',
        '/api/owner/login',
        '/api/owner/status',
        '/api/fixture/owner',
      ]);
      const prompt = { input: 'prepare\r', useMux: true };
      const prepared = await owner.request(inputRoute, 'POST', prompt);
      expect(prepared.status).toBe(200);
      expect(await prepared.json()).toEqual({ success: true, data: { pending: true } });
      const resumed = await resumeIsolatedPlanOfficeOwner(endpoint, directory);
      expect(resumed.requests().map((r) => r.path)).toEqual(['/api/owner/status']);
      expect((await resumed.request('/api/fixture/owner')).status).toBe(200);
      await expect(resumed.request('//foreign.invalid/api/fixture/owner')).rejects.toThrow('Only this disposable');
      const draft = { input: 'draft', useMux: true };
      expect((await resumed.request(inputRoute, 'POST', draft)).status).toBe(200);
      expect(inputs).toEqual([prompt, draft]);
      await resumed.request('/api/owner/logout', 'POST', {});
      await expect(resumeIsolatedPlanOfficeOwner(endpoint, directory)).rejects.toThrow('Current actual owner login');
      await expect(enrollIsolatedPlanOfficeOwner(endpoint, directory)).rejects.toThrow('not pristine');
    } finally {
      await app.close();
      await rm(directory, { recursive: true, force: true });
    }
  });
});
