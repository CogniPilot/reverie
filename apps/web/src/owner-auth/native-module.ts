import { realpathSync } from 'node:fs';
import { createRequire } from 'node:module';
import { delimiter, dirname, join, resolve } from 'node:path';
import { isExecutableRegularFile } from '../utils/cli-executable-resolver.js';
import { ownerNativeBinary } from './native-store.js';
import type { BoardPermissionFlags, EffectiveBoardPermissions } from '../board-permissions.js';

export interface OfficeRoute {
  method: string;
  matched?: string;
  path?: string;
  acceptsHtml: boolean;
}

export interface OfficeRequest {
  route: OfficeRoute;
  caller: string;
  capability: boolean;
  sameOrigin: boolean;
  upgrade: boolean;
  adminGrant: boolean;
  delegatedHire: boolean;
}

export interface OfficeRoomObservation {
  members: { sessionId: string; role: string; agentAdded: boolean }[];
  archived: boolean;
}

export type SessionObservation = 'known' | 'related' | 'coordinated' | 'keeper' | 'upward';

export type CredentialSource = 'worker' | 'browser' | 'service' | 'parent';

export type CredentialEvidence =
  | { kind: 'absent' | 'refused' }
  | { kind: 'session' | 'service'; subject: string }
  | { kind: 'browser'; limited: boolean; restricted: boolean };

type ReadSessionId = (id: string) => string | undefined;

interface OfficeModule {
  OwnerSessions: new () => { dispatch(request: string): string };
  OfficeWorkerCredentials: new (instanceId: string, key: Uint8Array) => {
    issue(binding: string): string;
    decode(token: string): string | null | undefined;
    close(): void;
  };
  officeWorkerBindingsMatch(left: string, right: string): boolean;
  officeWorkerDigestMatches(token: string, observed: string): boolean;
  admitOfficeRequest(input: OfficeRequest): unknown;
  admitLimitedRequest(route: OfficeRoute, restricted: boolean, mixedIdentity: boolean, sameOrigin: boolean, upgrade: boolean): unknown;
  classifyOfficeRoute(route: OfficeRoute): unknown;
  isOfficeAppPage(route: OfficeRoute): boolean;
  officeRouteMatches(group: string, method: string, route?: string): boolean;
  officeAdminRoutes(): string[];
  officeStatusPage(): string;
  officeCaller(read: (source: CredentialSource) => CredentialEvidence): unknown;
  officeRelated(caller: string, target: string, recorded: ReadSessionId): boolean;
  officeCoordinated(caller: string, target: string, rooms: OfficeRoomObservation[]): boolean;
  officeUpward(caller: string, target: string, recorded: ReadSessionId, predecessor: ReadSessionId,
    rooms: () => OfficeRoomObservation[]): boolean;
  officeEmployeeListed(employee: string | undefined, eligible: readonly string[]): boolean;
  officeSessionAccess(caller: string, target: string | undefined, input: boolean,
    observe: (observation: SessionObservation, id: string) => boolean): unknown;
  officeBoardCoordinator(session: string, rooms: OfficeRoomObservation[]): boolean;
  officeBoardPermissions(flags: BoardPermissionFlags | undefined, coordinator: boolean): EffectiveBoardPermissions;
}

const requireAddon = createRequire(import.meta.url);
let binding: OfficeModule | undefined;

export function nativeOffice(): OfficeModule {
  if (binding) return binding;
  const backend = ownerNativeBinary();
  const executable = backend.includes('/') ? resolve(backend) : (process.env.PATH ?? '').split(delimiter)
    .map(directory => resolve(directory, backend)).find(isExecutableRegularFile);
  if (!executable) throw new Error('The installed Office authority module is unavailable');
  const root = dirname(dirname(realpathSync(executable)));
  const candidate = requireAddon(join(root, 'lib', 'owner-sessions.node')) as Partial<OfficeModule>;
  for (const name of [
    'OwnerSessions', 'admitOfficeRequest', 'admitLimitedRequest', 'classifyOfficeRoute',
    'isOfficeAppPage', 'officeRouteMatches', 'officeAdminRoutes', 'officeStatusPage', 'officeCaller',
    'officeRelated', 'officeCoordinated', 'officeUpward', 'officeEmployeeListed', 'officeSessionAccess',
    'officeBoardCoordinator', 'officeBoardPermissions',
    'OfficeWorkerCredentials', 'officeWorkerBindingsMatch', 'officeWorkerDigestMatches',
  ] as const) {
    if (typeof candidate[name] !== 'function') throw new Error('Invalid native Office authority module');
  }
  binding = candidate as OfficeModule;
  return binding;
}
