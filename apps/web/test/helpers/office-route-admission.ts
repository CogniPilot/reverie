import type { CallerKind } from '../../src/owner-auth/policy.js';
import { admitOfficeRequest } from '../../src/owner-auth/route-policy.js';

/** A matched route with no transport capability or delegated grant. */
export function officeRouteAdmission(method: string, matched: string, caller: CallerKind) {
  return admitOfficeRequest({
    route: { method, matched, acceptsHtml: false },
    caller,
    capability: false,
    sameOrigin: true,
    upgrade: false,
    adminGrant: false,
    delegatedHire: false,
  }).action;
}
