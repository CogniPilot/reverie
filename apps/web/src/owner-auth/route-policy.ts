/** Transport bindings for the Rust Office policy. */
import { z } from 'zod';
import { nativeOffice, type CredentialEvidence, type CredentialSource, type OfficeRequest, type OfficeRoute } from './native-module.js';

export const officeRouteActionReceipt = z.enum([
  'allow', 'cross-origin', 'account-page', 'office-page', 'sign-in-page', 'restricted',
  'mixed-identity', 'limited', 'board-service', 'routine-service', 'unauthenticated', 'owner-only',
]);
const scope = z.enum(['public', 'agent', 'service', 'owner']);
const admission = z.strictObject({
  action: officeRouteActionReceipt, admin: z.boolean(), trackOwner: z.boolean(), sessionScope: z.enum(['unscoped', 'related', 'input']),
});

export type RouteClass = z.infer<typeof scope>;
export type OfficeRouteAction = z.infer<typeof officeRouteActionReceipt>;

export interface BrowserRouteObservation {
  route: OfficeRoute;
  mixedIdentity: boolean;
  sameOrigin: boolean;
  upgrade: boolean;
}

export function admitOfficeRequest(input: OfficeRequest) {
  return admission.parse(nativeOffice().admitOfficeRequest(input));
}

export function admitLimitedRequest(route: OfficeRoute, restricted: boolean, mixedIdentity: boolean, sameOrigin: boolean, upgrade: boolean) {
  return officeRouteActionReceipt.parse(nativeOffice().admitLimitedRequest(route, restricted, mixedIdentity, sameOrigin, upgrade));
}

export function classifyOfficeRoute(route: OfficeRoute): RouteClass {
  return scope.parse(nativeOffice().classifyOfficeRoute(route));
}

export function isOfficeAppPage(route: OfficeRoute): boolean {
  return nativeOffice().isOfficeAppPage(route);
}

export function officeRouteMatches(group: 'embassy' | 'admin' | 'parentBody', method: string, route?: string): boolean {
  return nativeOffice().officeRouteMatches(group, method, route);
}

/** Embassy handlers authenticate their own protocol credentials. */
export function isEmbassyProtocolRoute(method: string, route?: string): boolean {
  return route !== undefined && officeRouteMatches('embassy', method, route);
}

export function statusPageRoute(): string {
  return nativeOffice().officeStatusPage();
}

export function officeAdminRoutes(): string[] {
  return nativeOffice().officeAdminRoutes();
}

const principal = z.union([
  z.strictObject({ kind: z.literal('agent'), subject: z.string().min(1) }),
  z.strictObject({ kind: z.literal('service'), subject: z.string().min(1) }),
  z.strictObject({ kind: z.enum(['owner', 'restricted-owner', 'limited', 'invalid', 'anonymous']), subject: z.undefined().optional() }),
]);

export function selectOfficeCaller(observe: (source: CredentialSource) => CredentialEvidence) {
  return principal.parse(nativeOffice().officeCaller(observe));
}
