/** One interpretation of explicit Board waits for the roster, session resume and assignment goals.
 * A review, PR link, stale timestamp or quiet terminal alone never puts work on hold.
 */
import type { Issue } from './board-types.js';

const waits = new Set(['wait:review', 'wait:merge', 'wait:ci', 'wait:owner', 'wait:capacity']);

export function assignmentQueue(issues: readonly Issue[]) {
  const available: Issue[] = [];
  let waiting = 0;
  let deferred = 0;
  for (const card of issues) {
    if (card.status === 'blocked') waiting++;
    if (card.status !== 'todo' && card.status !== 'doing') continue;
    if (card.tags.some(tag => waits.has(tag))) waiting++;
    else if (card.tags.includes('wait:queue')) deferred++;
    else available.push(card);
  }
  available.sort((a, b) =>
    Number(b.status === 'doing') - Number(a.status === 'doing') ||
    (a.end ?? Number.MAX_SAFE_INTEGER) - (b.end ?? Number.MAX_SAFE_INTEGER) ||
    a.createdAt - b.createdAt || a.id.localeCompare(b.id)
  );
  return { available, waiting, deferred };
}

export function openAssignments(issues: readonly Issue[], employeeId: string): Issue[] {
  return assignmentQueue(issues.filter(card => card.owner === employeeId)).available;
}
