import { WebServer } from '../../../src/web/server.js';

import { startBehindFront } from '../../helpers/front.js';
const servers = new Set<WebServer>();

/** A test server on an ephemeral port; read the port from `server.boundPort` once this resolves. */
export async function createTestServer(
  options: { titleHostname?: string; beforeStart?: (server: WebServer) => void | Promise<void> } = {}
): Promise<WebServer> {
  let server!: WebServer;
  try {
    await startBehindFront({
      start: async (front) => {
        server = new WebServer(0, false, true, '127.0.0.1', options.titleHostname);
        await options.beforeStart?.(server);
        await server.start(front);
      },
    });
    servers.add(server);
    return server;
  } catch (error) {
    try {
      await server?.stop();
    } catch (cleanup) {
      throw new AggregateError([error, cleanup], 'Owned test-server startup and cleanup failed');
    }
    throw error;
  }
}

export async function stopTestServer(server: WebServer): Promise<void> {
  await server.stop();
  servers.delete(server);
}

export async function stopAllTestServers(): Promise<void> {
  for (const server of servers) {
    await server.stop();
  }
  servers.clear();
}
