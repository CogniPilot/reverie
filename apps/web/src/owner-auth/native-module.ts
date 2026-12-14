import { realpathSync } from 'node:fs';
import { createRequire } from 'node:module';
import { delimiter, dirname, join, resolve } from 'node:path';
import { isExecutableRegularFile } from '../utils/cli-executable-resolver.js';
import { ownerNativeBinary } from './native-store.js';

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

interface OfficeModule {
  OwnerSessions: new () => { dispatch(request: string): string };
  admitOfficeRequest(input: OfficeRequest): unknown;
  admitLimitedRequest(route: OfficeRoute, restricted: boolean, mixedIdentity: boolean, sameOrigin: boolean, upgrade: boolean): unknown;
  classifyOfficeRoute(route: OfficeRoute): unknown;
  isOfficeAppPage(route: OfficeRoute): boolean;
  officeRouteMatches(group: string, method: string, route?: string): boolean;
  officeAdminRoutes(): string[];
  officeStatusPage(): string;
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
    'isOfficeAppPage', 'officeRouteMatches', 'officeAdminRoutes', 'officeStatusPage',
  ] as const) {
    if (typeof candidate[name] !== 'function') throw new Error('Invalid native Office authority module');
  }
  binding = candidate as OfficeModule;
  return binding;
}
