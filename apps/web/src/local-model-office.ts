/**
 * @fileoverview Wires the local model's demand to this office: its company store, sessions, saved
 * model endpoints and memory settings, the runtime's control socket and the audit trail.
 */
import type { CompanyEmployee } from './company-types.js';
import { envValue } from './config/reverie-env.js';
import { getDataDir } from './config/instance.js';
import { readCustomModelHosts } from './custom-model-hosts.js';
import { localModelUsers, type LocalModelDemandInput, type LocalModelSessionLike } from './local-model-demand.js';
import { LocalModelOnDemand } from './local-model-on-demand.js';
import { localModelControlSocket, orderLocalModel } from './local-model-server.js';
import type { SessionState } from './types.js';
import { appendAdminAudit } from './web/admin-audit.js';

export interface LocalModelOfficeSources {
  employees(): readonly CompanyEmployee[];
  sessions(): Iterable<LocalModelSessionLike>;
  saved(sessionId: string): Pick<SessionState, 'customModel'> | undefined;
}

/** The office's model server on demand, or nothing when this office manages no local model. */
export function officeLocalModel(
  sources: LocalModelOfficeSources,
  env: NodeJS.ProcessEnv = process.env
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
        server,
      };
      return localModelUsers(input);
    },
    now: () => Date.now(),
    log: (line) => console.log(line),
    audit: (entry) => void appendAdminAudit(entry),
  });
}
