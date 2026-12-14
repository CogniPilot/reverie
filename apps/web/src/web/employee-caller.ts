/** Live Office observations for the native employee admission policy. */
import type { FastifyRequest } from 'fastify';
import type { CompanyEmployee } from '../company-types.js';
import { isMultiUserMode } from '../config/multiuser.js';
import { nativeOffice, type NativeEmployeeCaller } from '../owner-auth/native-module.js';
import type { SessionPort } from './ports/session-port.js';
import { getAuthUser, ownerFor } from './route-helpers.js';

export interface EmployeeCallerSource {
  agentSession(request: FastifyRequest): string | undefined;
  company(owner: string | undefined): { employees: readonly CompanyEmployee[] };
}

export function currentEmployeeCaller(
  request: FastifyRequest,
  ctx: Pick<SessionPort, 'sessions'>,
  source: EmployeeCallerSource
): { owner: string | undefined; employee: CompanyEmployee; sessionId: string; admission: NativeEmployeeCaller } | undefined {
  const sessionId = source.agentSession(request);
  const session = sessionId ? ctx.sessions.get(sessionId) : undefined;
  if (!session || !sessionId) return undefined;
  const owner = ownerFor(request);
  const { username, role } = getAuthUser(request);
  const parent = request.headers['x-reverie-parent-session'];
  const company = source.company(owner);
  const admission = nativeOffice().officeAdmitEmployee({
    session: sessionId,
    parent: typeof parent === 'string' ? parent : undefined,
    servicePresent: request.headers['x-reverie-service-token'] !== undefined,
    owner,
    separateWorkspace: isMultiUserMode(),
    username,
    admin: role === 'admin',
  }, {
    id: session.id,
    owner: session.owner,
    pid: session.pid ?? undefined,
    exited: session.paneExit !== undefined,
  }, company.employees.map(employee => ({
    id: employee.id,
    session: employee.sessionId,
    owner: employee.owner,
    stopped: employee.desiredRunning === false,
    vacation: employee.onVacation,
    migrating: employee.bindingMigration != null,
  })));
  const employee = admission && company.employees[admission.index];
  return admission && employee ? { owner, employee, sessionId, admission } : undefined;
}
