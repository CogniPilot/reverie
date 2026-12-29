import { Session } from '../../src/session.js';
import { nativeOffice } from '../../src/owner-auth/native-module.js';
import { dockerPlanJournalFixture } from './docker-plan-move-fixture.js';
import { dockerPlanMaximumStates } from './docker-plan-capacity.js';
import { dockerContinuationDigest } from '../../src/docker-employee-continuation.js';

/** A real issued journal paired with the session it reserves. */
export function planTarget(name = 'replacement') {
  const fixture = dockerPlanJournalFixture();
  const cursor = dockerPlanMaximumStates(fixture.closed.seed, fixture.epoch)[1]!;
  const row = { ...cursor.work!, phase: 'provider-issued' as const };
  const native = nativeOffice();
  const binding = JSON.parse(native.officePlanMoveBinding(JSON.stringify(row))!);
  const digest = dockerContinuationDigest({ row, binding, templateDigest: cursor.seed.target.templateDigest });
  const issued = native.officePlanCompanyPublication(JSON.stringify({
    ...cursor, work: row, handoff: undefined, companyPublication: { phase: 'issued', digest },
  }));
  const target = {
    ...new Session({ workingDir: '/synthetic', name, mode: 'claude' }).toState(),
    id: row.request.sessionId, owner: row.owner,
  };
  return { target, issued };
}
