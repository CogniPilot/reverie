/** Read-only evidence for the synthetic provider recovery. */
import assert from 'node:assert/strict';
import { z } from 'zod';
import type { PlanOfficeRecoveredProvider } from './plan-office-move-verifier.js';

const uuid = z.string().uuid();
const pane = z.object({
  paneId: z.string().regex(/^%[0-9]{1,10}$/),
  panePid: z.number().int().min(2),
  paneStartTicks: z.string().regex(/^[1-9][0-9]{0,19}$/),
});
const decisionPane = pane.extend({
  hooks: z.object({ kind: z.literal('generation'), generation: z.string().min(1).max(256) }),
});
const journal = z.object({
  version: z.literal(1),
  session: uuid,
  continuation: uuid,
  originalConversation: uuid,
  originalDecision: z.object({ pane: z.string().max(4096), selection: z.literal('exit') }),
  freshConversation: uuid,
  phase: z.enum(['reserved', 'stopIssued', 'stopped', 'startIssued', 'freshObserved', 'adopted', 'finished', 'abandoned']),
  start: z.object({ generation: uuid, replacement: pane.optional() }).optional(),
});
export type PlanOfficeRecoveryJournal = z.infer<typeof journal>;

export function planOfficeRecoveryJournal(value: unknown, scope: { session: string; continuation: string; conversation: string }) {
  const row = journal.parse(value);
  assert.equal(row.session, scope.session);
  assert.equal(row.continuation, scope.continuation);
  assert.equal(row.originalConversation, scope.conversation);
  assert.notEqual(row.freshConversation, row.originalConversation);
  assert.notEqual(row.freshConversation, row.session);
  assert.notEqual(row.freshConversation, row.continuation);
  return row;
}

export function recoveryInFlight(row: PlanOfficeRecoveryJournal): boolean {
  return ['stopIssued', 'stopped', 'startIssued', 'freshObserved', 'adopted'].includes(row.phase);
}

export function verifyRecoveredProvider(
  stopped: PlanOfficeRecoveryJournal,
  finished: PlanOfficeRecoveryJournal
): PlanOfficeRecoveredProvider {
  assert.ok(recoveryInFlight(stopped), 'The Office must stop while this recovery is still in flight');
  assert.equal(finished.phase, 'finished');
  for (const key of ['session', 'continuation', 'originalConversation', 'freshConversation'] as const)
    assert.equal(finished[key], stopped[key]);
  assert.deepEqual(finished.originalDecision, stopped.originalDecision);
  const original = decisionPane.parse(JSON.parse(finished.originalDecision.pane));
  const replacement = finished.start?.replacement;
  assert.ok(replacement && finished.start);
  if (stopped.start) assert.equal(finished.start.generation, stopped.start.generation);
  if (stopped.start?.replacement) assert.deepEqual(replacement, stopped.start.replacement);
  assert.equal(replacement.paneId, original.paneId);
  assert.notDeepEqual([replacement.panePid, replacement.paneStartTicks], [original.panePid, original.paneStartTicks]);
  assert.notEqual(finished.start.generation, original.hooks.generation);
  return {
    conversation: finished.freshConversation,
    provider: { ...replacement, hooks: { kind: 'generation', generation: finished.start.generation } },
  };
}
