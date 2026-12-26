/**
 * @fileoverview `new WebServer(0, …)`: the OS picks the port and every reader of
 * `this.port` sees that number, not the 0 that was asked for (#440). The front binds
 * the socket and reports the port it got; the server itself never listens.
 *
 * Port: ephemeral.
 */
import { afterAll, beforeAll, describe, expect, it } from 'vitest';
import { WebServer } from '../src/web/server.js';

import { startBehindFront } from './helpers/front.js';
describe('WebServer on an ephemeral port', () => {
  let server: WebServer;
  /** Built BEFORE start(), as setupRoutes() builds it, so a by-value snapshot would read 0. */
  let ctx: { port: number };
  const savedApiUrl = process.env.REVERIE_API_URL;

  beforeAll(async () => {
    server = new WebServer(0, false, true);
    ctx = (server as unknown as { createRouteContext(): { port: number } }).createRouteContext();
    await startBehindFront(server);
  });

  afterAll(async () => {
    await server.stop();
    if (savedApiUrl === undefined) delete process.env.REVERIE_API_URL;
    else process.env.REVERIE_API_URL = savedApiUrl;
  });

  it('reports the port the OS assigned, and that port reaches this server', async () => {
    expect(server.boundPort).toBeGreaterThan(0);
    // The socket is the front's, so its own answer is a connection to it that this server answers.
    const res = await fetch(`http://127.0.0.1:${server.boundPort}/api/status`);
    expect(res.status).toBe(200);
    expect((server as unknown as { app: { server: { listening: boolean } } }).app.server.listening).toBe(false);
  });

  it('the route context reads it live (the tunnel start gets the real port, not 0)', () => {
    expect(ctx.port).toBe(server.boundPort);
  });

  it('exports the real port to the panes as REVERIE_API_URL', () => {
    expect(process.env.REVERIE_API_URL).toBe(`http://127.0.0.1:${server.boundPort}`);
  });
});
