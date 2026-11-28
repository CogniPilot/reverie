/**
 * The owner can see a page in a reconnect loop: stream reopens and abandoned requests per client over ten minutes,
 * read-only on GET /api/system/stats (client-churn.ts).
 */
import Fastify from 'fastify';
import { afterEach, describe, expect, it } from 'vitest';
import { CHURN_WINDOW_MS, ClientChurnMeter, countAbandonedRequests } from '../src/web/client-churn.js';
import { registerSystemRoutes } from '../src/web/routes/system-routes.js';
import { trustedFixtureOwner } from './helpers/trusted-owner-fixture.js';
import { createRouteTestHarness, type RouteTestHarness } from './routes/_route-test-utils.js';

describe('counting a client’s churn', () => {
  it('counts reopens after the first open, and abandoned requests by route, over the last ten minutes', () => {
    let now = 1_000_000;
    const meter = new ClientChurnMeter(() => now);
    meter.streamOpened('tab-1', '100.64.0.2');
    for (let i = 0; i < 5; i++) {
      now += 2_000;
      meter.streamOpened('tab-1', '100.64.0.2');
    }
    meter.streamOpened('tab-2', '100.64.0.3');
    for (let i = 0; i < 3; i++) meter.requestAbandoned('100.64.0.2', '/api/approvals');
    meter.requestAbandoned('100.64.0.2', '/api/chatrooms');
    const snapshot = meter.snapshot();
    expect(snapshot).toMatchObject({ windowMs: CHURN_WINDOW_MS, reconnects: 5, abandonedRequests: 4 });
    expect(snapshot.streams[0]).toMatchObject({ clientId: 'tab-1', peer: '100.64.0.2', opens: 6, reconnects: 5 });
    expect(snapshot.streams[1]).toMatchObject({ clientId: 'tab-2', opens: 1, reconnects: 0 });
    expect(snapshot.requests).toEqual([
      expect.objectContaining({
        peer: '100.64.0.2',
        abandoned: 4,
        routes: [
          { route: '/api/approvals', count: 3 },
          { route: '/api/chatrooms', count: 1 },
        ],
      }),
    ]);
    // Ten minutes later only what happened since counts; a reopen of a page known from before is still a reconnect.
    now += CHURN_WINDOW_MS + 1;
    meter.streamOpened('tab-1');
    expect(meter.snapshot()).toMatchObject({
      reconnects: 1,
      abandonedRequests: 0,
      requests: [],
      streams: [expect.objectContaining({ clientId: 'tab-1', opens: 1, reconnects: 1 })],
    });
    // A page not seen for an hour is new again.
    now += 61 * 60_000;
    meter.streamOpened('tab-1');
    expect(meter.snapshot().streams).toEqual([expect.objectContaining({ clientId: 'tab-1', opens: 1, reconnects: 0 })]);
  });
});

describe('GET /api/system/stats', () => {
  let h: RouteTestHarness;
  afterEach(async () => h?.app.close());

  it('carries the churn for the verified owner only', async () => {
    const meter = new ClientChurnMeter();
    meter.streamOpened('tab-1');
    meter.streamOpened('tab-1');
    h = await createRouteTestHarness((app, ctx) =>
      registerSystemRoutes(app, ctx, trustedFixtureOwner, undefined, () => meter.snapshot())
    );
    const owner = (await h.app.inject({ method: 'GET', url: '/api/system/stats' })).json();
    expect(owner.clientChurn).toMatchObject({ reconnects: 1, streams: [{ clientId: 'tab-1', opens: 2 }] });
    const agent = (
      await h.app.inject({ method: 'GET', url: '/api/system/stats', headers: { 'x-reverie-parent-session': 's-1' } })
    ).json();
    expect(agent.clientChurn).toBeUndefined();
  });
});

describe('an abandoned request', () => {
  it('is a connection closed before its answer was written, not one that was answered', async () => {
    const meter = new ClientChurnMeter();
    const app = Fastify();
    countAbandonedRequests(app, meter);
    let release: () => void = () => {};
    app.get('/slow/:id', (_req, reply) => {
      release = () => reply.send({ ok: true });
    });
    app.get('/fast', async () => ({ ok: true }));
    await app.listen({ port: 0, host: '127.0.0.1' });
    try {
      const { port } = app.server.address() as { port: number };
      await fetch(`http://127.0.0.1:${port}/fast`);
      const controller = new AbortController();
      const pending = fetch(`http://127.0.0.1:${port}/slow/42`, { signal: controller.signal }).catch(() => undefined);
      await new Promise((resolve) => setTimeout(resolve, 50));
      controller.abort();
      await pending;
      await new Promise((resolve) => setTimeout(resolve, 50));
      release();
      expect(meter.snapshot().requests).toEqual([
        expect.objectContaining({ abandoned: 1, routes: [{ route: '/slow/:id', count: 1 }] }),
      ]);
    } finally {
      await app.close();
    }
  });
});
