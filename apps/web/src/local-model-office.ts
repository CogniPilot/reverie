/**
 * @fileoverview Wires the local model's demand to this office: its company store, sessions, saved
 * model endpoints and memory settings, the runtime's control socket, the model container where the
 * server runs in one, and the audit trail.
 */
import type { CompanyEmployee } from './company-types.js';
import { envValue } from './config/reverie-env.js';
import { getDataDir } from './config/instance.js';
import { readCustomModelHosts } from './custom-model-hosts.js';
import { localModelUsers, type LocalModelDemandInput, type LocalModelSessionLike } from './local-model-demand.js';
import { LocalModelOnDemand } from './local-model-on-demand.js';
import { localModelControlSocket, orderLocalModel } from './local-model-server.js';
import type { OfficeModelContainer } from './office-model-container.js';
import { readRuntimeParts } from './runtime-parts.js';
import type { SessionState } from './types.js';
import { appendAdminAudit } from './web/admin-audit.js';

export interface LocalModelOfficeSources {
  employees(): readonly CompanyEmployee[];
  sessions(): Iterable<LocalModelSessionLike>;
  saved(sessionId: string): Pick<SessionState, 'customModel'> | undefined;
}

/**
 * The office's model server on demand, or nothing when this office manages no local model. `container` is the model
 * container (docker-office-model-container.ts) where the server runs in one.
 */
export function officeLocalModel(
  sources: LocalModelOfficeSources,
  env: NodeJS.ProcessEnv = process.env,
  container?: OfficeModelContainer
): LocalModelOnDemand | undefined {
  const socket = localModelControlSocket(env);
  if (!socket) return undefined;
  return new LocalModelOnDemand({
    order: (order) => orderLocalModel(socket, order),
    users: async (server) => {
      const input: LocalModelDemandInput = {
        employees: sources.employees(),
        sessions: [...sources.sessions()],
        saved: (id) => sources.saved(id),
        hosts: await readCustomModelHosts(getDataDir()),
        embedUrl: envValue(env, 'EMBED_URL'),
        ...(server ? { server } : {}),
      };
      return localModelUsers(input);
    },
    ...(container ? { container: () => container.ensure() } : {}),
    // The runtime's own word on the model: the model container's board where the server runs there.
    part: async () =>
      (
        await readRuntimeParts(
          env,
          Date.now(),
          env.REVERIE_MODEL_RUNTIME_STATUS_FILE?.trim() ? 'REVERIE_MODEL_RUNTIME_STATUS_FILE' : undefined
        )
      )?.model,
    now: () => Date.now(),
    log: (line) => console.log(line),
    audit: (entry) => void appendAdminAudit(entry),
  });
}
