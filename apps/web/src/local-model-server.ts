/**
 * @fileoverview The office's client of the container runtime's local model control socket.
 *
 * The GPU container runtime (`crates/reverie-container-runtime/src/model`) owns the llama.cpp server
 * process and loads it only on demand. It passes this process the path of a private control socket
 * as `REVERIE_MODEL_CONTROL_SOCKET`: one command line in (`start`, `stop` or `status`), one JSON
 * status line out. Without that variable this office manages no local model server.
 */
import { createConnection } from 'node:net';
import { z } from 'zod';

export type LocalModelOrder = 'start' | 'stop' | 'status';

export const LocalModelServerStatusSchema = z.object({
  state: z.enum(['stopped', 'loading', 'ready', 'stopping', 'restarting']),
  /** The office's last word: `start` makes this true, an accepted `stop` false. */
  wanted: z.boolean(),
  /** Requests open at the model socket, waiting for the server or relayed to it. */
  connections: z.number().int().nonnegative(),
  /** Of those, the requests still waiting for the server. */
  waiting: z.number().int().nonnegative(),
  /** Failures since the server last stayed up for ten minutes or was stopped on request. */
  restarts: z.number().int().nonnegative(),
  nextStartAt: z.number().int().nonnegative().nullable(),
  lastExit: z.string().max(500).nullable(),
  /** When the state last changed (ms since the epoch). */
  since: z.number().int().nonnegative(),
  /** False only for a `stop` the runtime refused because requests were open. */
  accepted: z.boolean(),
});
export type LocalModelServerStatus = z.infer<typeof LocalModelServerStatusSchema>;

/** The control socket this office was given, when it manages a local model server. */
export function localModelControlSocket(env: NodeJS.ProcessEnv = process.env): string | undefined {
  const path = env.REVERIE_MODEL_CONTROL_SOCKET?.trim();
  return path && path.startsWith('/') ? path : undefined;
}

const ANSWER_LIMIT = 4096;
/** A stop waits for the server to exit gracefully, which the runtime bounds at 25 seconds. */
const ORDER_TIMEOUT_MS: Readonly<Record<LocalModelOrder, number>> = { status: 5_000, start: 10_000, stop: 40_000 };

/** Sends one order and returns the runtime's answer. Rejects on any transport or format failure. */
export function orderLocalModel(socket: string, order: LocalModelOrder): Promise<LocalModelServerStatus> {
  return new Promise((resolve, reject) => {
    const connection = createConnection(socket);
    let answer = '';
    const fail = (error: Error): void => {
      connection.destroy();
      reject(error);
    };
    connection.setTimeout(ORDER_TIMEOUT_MS[order], () => fail(new Error(`local model ${order} timed out`)));
    connection.setEncoding('utf8');
    connection.on('connect', () => connection.write(order + '\n'));
    connection.on('data', (chunk: string) => {
      answer += chunk;
      if (answer.length > ANSWER_LIMIT) fail(new Error('local model answer is too large'));
    });
    connection.on('error', fail);
    connection.on('end', () => {
      try {
        resolve(LocalModelServerStatusSchema.parse(JSON.parse(answer)));
      } catch {
        reject(new Error(`local model ${order} answer was not understood`));
      }
    });
  });
}
