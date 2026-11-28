/**
 * @fileoverview Who needs the office's local model server, and when it is loaded or unloaded.
 *
 * Pure DATA in, DATA out. The one definition of demand for the model server the GPU container
 * runtime loads on demand (local-model-server.ts, local-model-on-demand.ts):
 *
 * - every employee in the office (not out of the office, not stopped) whose recipe, or saved
 *   session where the recipe names none, selects an endpoint served by the office model;
 * - every running session that belongs to no employee and runs on such an endpoint;
 * - memory search, when the office's embedding URL is the office model;
 * - every request open at the model socket, whoever sent it.
 *
 * The server is loaded as soon as anyone needs it and unloaded once nobody has needed it for
 * {@link LOCAL_MODEL_UNLOAD_GRACE_MS}. A request needs no plan: the runtime loads the server for
 * a request that waits for it, and refuses a `stop` while one is open.
 */
import type { CompanyEmployee } from './company-types.js';
import type { CustomModelHost } from './custom-model-hosts.js';
import { boxedLocalModelSelection, servedByOfficeModel } from './docker-employee-local-model.js';
import type { LocalModelOrder, LocalModelServerStatus } from './local-model-server.js';
import type { SessionState } from './types.js';

/**
 * How long the server stays loaded after the last need for it ends. Loading the model reads about
 * 17 GB into GPU memory and takes up to a minute, during which every request waits. Five minutes
 * covers an owner who puts someone out of the office and back, an employee's laptop being rebuilt
 * and continued, and the pauses between an agent's requests, while the memory still comes back
 * soon after the last user has gone.
 */
export const LOCAL_MODEL_UNLOAD_GRACE_MS = 5 * 60_000;

export type LocalModelUser =
  | { readonly kind: 'employee'; readonly id: string; readonly name: string }
  | { readonly kind: 'session'; readonly id: string; readonly name: string }
  | { readonly kind: 'embeddings' }
  | { readonly kind: 'requests'; readonly count: number };

export interface LocalModelSessionLike {
  readonly id: string;
  readonly name: string;
  readonly pid: number | null;
  readonly status: SessionState['status'];
  readonly customModel?: SessionState['customModel'];
}

export interface LocalModelDemandInput {
  readonly employees: readonly Pick<
    CompanyEmployee,
    'id' | 'name' | 'sessionId' | 'onVacation' | 'desiredRunning' | 'runtimeRecipe'
  >[];
  /** The office's live sessions. */
  readonly sessions: readonly LocalModelSessionLike[];
  /** An employee's saved session record, which an older recipe's model selection lives in. */
  readonly saved: (sessionId: string) => Pick<SessionState, 'customModel'> | undefined;
  readonly hosts: readonly Pick<CustomModelHost, 'id' | 'baseUrl'>[];
  /** The office's memory embedding URL (`REVERIE_EMBED_URL`), when one is set. */
  readonly embedUrl?: string;
  readonly server?: Pick<LocalModelServerStatus, 'connections'>;
}

/** In the office: the owner has not put them out of it and nothing has stopped them on purpose. */
export function inOffice(employee: Pick<CompanyEmployee, 'onVacation' | 'desiredRunning'>): boolean {
  return employee.onVacation !== true && employee.desiredRunning !== false;
}

export function localModelUsers(input: LocalModelDemandInput): LocalModelUser[] {
  const served = new Set(input.hosts.filter(servedByOfficeModel).map((host) => host.id));
  const users: LocalModelUser[] = [];
  for (const employee of input.employees) {
    const selection = boxedLocalModelSelection(employee, input.saved(employee.sessionId));
    if (inOffice(employee) && selection && served.has(selection.endpointId))
      users.push({ kind: 'employee', id: employee.id, name: employee.name });
  }
  const employed = new Set(input.employees.map((employee) => employee.sessionId));
  for (const session of input.sessions) {
    const running = session.pid !== null && session.status !== 'stopped';
    if (running && !employed.has(session.id) && served.has(session.customModel?.endpointId ?? ''))
      users.push({ kind: 'session', id: session.id, name: session.name });
  }
  if (input.embedUrl && servedByOfficeModel({ baseUrl: input.embedUrl })) users.push({ kind: 'embeddings' });
  const open = input.server?.connections ?? 0;
  if (open > 0) users.push({ kind: 'requests', count: open });
  return users;
}

export interface LocalModelPlan {
  /** The order to send now, if any. */
  readonly order?: Exclude<LocalModelOrder, 'status'>;
  /** Since when nobody has needed the server; absent while someone does. */
  readonly idleSince?: number;
  /** When a loaded server will be unloaded if nobody needs it before then. */
  readonly unloadAt?: number;
}

/**
 * The next step for the server. `idleSince` is the previous plan's. A server that became ready
 * after nobody needed it any more (loaded for a request) stays for the grace period from then.
 */
export function planLocalModel(
  users: readonly LocalModelUser[],
  server: Pick<LocalModelServerStatus, 'state' | 'wanted' | 'since'>,
  idleSince: number | undefined,
  now: number
): LocalModelPlan {
  if (users.length > 0) return server.wanted ? {} : { order: 'start' };
  const idle = idleSince ?? now;
  if (server.state === 'stopped' || server.state === 'restarting')
    return server.wanted ? { order: 'stop', idleSince: idle } : { idleSince: idle };
  if (server.state === 'stopping') return { idleSince: idle };
  const unloadAt = Math.max(idle, server.since) + LOCAL_MODEL_UNLOAD_GRACE_MS;
  return now >= unloadAt ? { order: 'stop', idleSince: idle } : { idleSince: idle, unloadAt };
}

/** Who needs the server, in words for the owner. */
export function describeLocalModelUser(user: LocalModelUser): string {
  switch (user.kind) {
    case 'employee':
    case 'session':
      return user.name;
    case 'embeddings':
      return 'memory search';
    case 'requests':
      return user.count === 1 ? 'one open request' : `${user.count} open requests`;
  }
}
