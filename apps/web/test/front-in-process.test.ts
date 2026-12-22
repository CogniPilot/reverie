/**
 * A server in the test's own process, behind the real front (test/helpers/front.ts): the front answers the routes
 * Rust has taken over, the server here answers the rest, and the next server gets a front of its own.
 */
import { afterEach, expect, it } from 'vitest';
import { readFileSync } from 'node:fs';
import { request } from 'node:https';
import { X509Certificate } from 'node:crypto';
import { dataPath } from '../src/config/instance.js';
import { WebServer } from '../src/web/server.js';
import { startBehindFront } from './helpers/front.js';

const servers: WebServer[] = [];
afterEach(async () => {
  for (const server of servers.splice(0)) await server.stop().catch(() => undefined);
});

async function served(): Promise<WebServer> {
  const server = new WebServer(0, false, true);
  servers.push(server);
  await startBehindFront(server);
  return server;
}

it('serves the console routes from this process and the claimed routes from Rust', async () => {
  const server = await served();
  const origin = `http://127.0.0.1:${server.boundPort}`;
  expect(server.boundPort).toBeGreaterThan(0);
  const status = await fetch(`${origin}/api/status`);
  expect(status.status).toBe(200);
  // The console has no handler left for this route: any answer but 404 is the front's own.
  const experts = await fetch(`${origin}/api/experts`);
  expect(experts.status).not.toBe(404);
  expect(experts.headers.get('content-type')).toBe('application/json');
});

it('gives the next server a front of its own once the last has stopped, and refuses two at once', async () => {
  const first = await served();
  const second = new WebServer(0, false, true);
  servers.push(second);
  await expect(startBehindFront(second)).rejects.toThrow(/still behind its front/);
  const port = first.boundPort;
  await first.stop();
  servers.splice(servers.indexOf(first), 1);
  await expect(fetch(`http://127.0.0.1:${port}/api/status`)).rejects.toThrow();
  const third = await served();
  expect((await fetch(`http://127.0.0.1:${third.boundPort}/api/status`)).status).toBe(200);
});

it('serves --https with the certificate the console wrote in its data directory', async () => {
  const server = new WebServer(0, true, true);
  servers.push(server);
  await startBehindFront(server);
  const written = new X509Certificate(readFileSync(dataPath('certs', 'server.crt')));
  const answer = await new Promise<{ status: number; fingerprint: string }>((resolve, reject) => {
    // The certificate is self-signed, so the test compares it with the file instead of trusting a chain.
    const call = request(
      { host: '127.0.0.1', port: server.boundPort, path: '/api/status', rejectUnauthorized: false, agent: false },
      (response) => {
        const peer = (response.socket as import('node:tls').TLSSocket).getPeerX509Certificate();
        response.resume();
        response.on('end', () => resolve({ status: response.statusCode ?? 0, fingerprint: peer?.fingerprint256 ?? '' }));
      }
    );
    call.on('error', reject);
    call.end();
  });
  expect(answer).toEqual({ status: 200, fingerprint: written.fingerprint256 });
  // The TLS is the front's: this process holds no listening socket.
  expect((server as unknown as { app: { server: { listening: boolean } } }).app.server.listening).toBe(false);
});
