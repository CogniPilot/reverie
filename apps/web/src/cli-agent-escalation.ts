/**
 * @fileoverview `reverie agent escalation …`: what an agent asked by the office supervisor uses to read its brief,
 * act within its escalation and report back. A client of `/api/company/escalations/:id/…`; the server owns every
 * check: only the agent the escalation was granted to, from its own laptop, is admitted, and only for the one
 * employee the escalation is about.
 *
 * @module cli-agent-escalation
 */
import type { Command } from 'commander';
import type { AgentDeps } from './cli-agent.js';
import { AGENT_EXIT as EXIT } from './agent-exit-codes.js';

const UUID = /^[a-f0-9]{8}(?:-[a-f0-9]{4}){3}-[a-f0-9]{12}$/;
type Run = (json: boolean, work: (deps: AgentDeps) => Promise<number>) => Promise<void>;

const fail = (deps: AgentDeps, message: string, code: number = EXIT.error): number => {
  deps.io.err(message);
  return code;
};

/** The refusal's code and sentence, whichever shape the server sent. */
function refusal(json: { error?: unknown } | undefined): string {
  const error = json?.error as { code?: unknown; message?: unknown } | string | undefined;
  if (typeof error === 'string') return error;
  if (error && typeof error === 'object')
    return [error.code, error.message].filter((part) => typeof part === 'string').join(': ') || 'Refused.';
  return 'Refused.';
}

async function call(
  deps: AgentDeps,
  method: 'GET' | 'POST',
  id: string,
  action: string,
  body?: Record<string, unknown>,
  timeoutMs?: number
): Promise<number> {
  if (!UUID.test(id)) return fail(deps, 'Use the full escalation id from your brief.', EXIT.refused);
  const path = `/api/company/escalations/${id}${action ? '/' + action : ''}`;
  let response;
  try {
    response = await deps.request(deps.ctx, {
      method,
      path,
      ...(body ? { body } : {}),
      ...(timeoutMs ? { timeoutMs } : {}),
    });
  } catch {
    return fail(
      deps,
      method === 'GET'
        ? 'The escalation could not be read.'
        : 'The outcome is unconfirmed. It was not retried; read the escalation before asking again.'
    );
  }
  if (!response.json?.success || response.status < 200 || response.status >= 300)
    return fail(
      deps,
      refusal(response.json),
      [400, 401, 403, 404, 409].includes(response.status) ? EXIT.refused : EXIT.error
    );
  const data = response.json.data as { brief?: unknown; outcome?: unknown; detail?: unknown };
  if (deps.json) deps.io.out(JSON.stringify(data));
  else if (typeof data?.brief === 'string') deps.io.out(data.brief);
  else if (typeof data?.outcome === 'string')
    deps.io.out(`${data.outcome}${typeof data.detail === 'string' ? `: ${data.detail}` : ''}`);
  else deps.io.out(JSON.stringify(data));
  if (data?.outcome === 'unconfirmed') return EXIT.error;
  return data?.outcome === 'refused' || data?.outcome === 'failed' ? EXIT.refused : EXIT.ok;
}

export function registerEscalationCommands(agent: Command, run: Run): void {
  const escalation = agent
    .command('escalation')
    .description('Work on an office supervisor escalation you were asked to fix; only for its one employee');
  escalation
    .command('show <id>')
    .description('Read the brief, the plans the office has and what was done so far; writes nothing')
    .option('--json', 'Machine-readable escalation, brief and plans')
    .action((id: string, options: { json?: boolean }) =>
      run(Boolean(options.json), (deps) => call(deps, 'GET', id, ''))
    );
  escalation
    .command('input <id> <key>')
    .description(
      'Have the office type compact (/compact at an idle, empty composer) or escape (closes a menu or limit prompt)'
    )
    .option('--json', 'Machine-readable outcome')
    .action((id: string, key: string, options: { json?: boolean }) =>
      run(Boolean(options.json), (deps) =>
        key === 'compact' || key === 'escape'
          ? call(deps, 'POST', id, 'input', { key })
          : Promise.resolve(fail(deps, 'The key is compact or escape.', EXIT.refused))
      )
    );
  escalation
    .command('copy-decision <id> <decision-id>')
    .description('Apply the Copy step shown by the current escalation')
    .option('--json', 'Machine-readable outcome')
    .action((id: string, decisionId: string, options: { json?: boolean }) =>
      run(Boolean(options.json), (deps) =>
        UUID.test(decisionId)
          ? call(deps, 'POST', id, 'decision', { decisionId, choice: 'copy' })
          : Promise.resolve(fail(deps, 'Use the current decision id from the escalation.', EXIT.refused))
      )
    );
  escalation
    .command('rebuild <id>')
    .description("Ask for the office's own rebuild of the employee's laptop, between turns and under its limits")
    .option('--json', 'Machine-readable outcome')
    .action((id: string, options: { json?: boolean }) =>
      run(Boolean(options.json), (deps) => call(deps, 'POST', id, 'rebuild', {}, 90_000))
    );
  escalation
    .command('plan-choice <id> <account-id>')
    .description('Record which signed-in plan is best for the owner and why; a plan move may then go to it only')
    .requiredOption('--reason <text>', 'One line: why this plan')
    .option('--better-label <label>', 'A better plan the office does not have')
    .option('--better-url <url>', "That plan's page at its provider (https)")
    .option('--better-reason <text>', 'One line: why it would be better')
    .option('--json', 'Machine-readable recorded choice')
    .action(
      (
        id: string,
        accountId: string,
        options: { reason: string; betterLabel?: string; betterUrl?: string; betterReason?: string; json?: boolean }
      ) =>
        run(Boolean(options.json), (deps) => {
          const better = options.betterLabel || options.betterUrl || options.betterReason;
          if (better && !(options.betterLabel && options.betterUrl && options.betterReason))
            return Promise.resolve(
              fail(deps, 'Give --better-label, --better-url and --better-reason together.', EXIT.refused)
            );
          return call(deps, 'POST', id, 'plan-choice', {
            accountId,
            reason: options.reason,
            ...(better
              ? { better: { label: options.betterLabel, url: options.betterUrl, reason: options.betterReason } }
              : {}),
          });
        })
    );
  escalation
    .command('plan-move <id> <account-id>')
    .description('Move the employee to the plan you recorded, through the office plan fallback, between turns')
    .requiredOption('--reason <text>', 'One line for the handoff and the audit')
    .option('--json', 'Machine-readable move id and phase')
    .action((id: string, accountId: string, options: { reason: string; json?: boolean }) =>
      run(Boolean(options.json), (deps) =>
        call(deps, 'POST', id, 'plan-move', { accountId, reason: options.reason }, 90_000)
      )
    );
  escalation
    .command('close <id>')
    .description('Report back: fixed, or needs-owner with a one-line reason (the owner is told once)')
    .requiredOption('--outcome <outcome>', 'fixed or needs-owner')
    .requiredOption('--reason <text>', 'One line: what you did, or what only the owner can do')
    .option('--json', 'Machine-readable closed escalation')
    .action((id: string, options: { outcome: string; reason: string; json?: boolean }) =>
      run(Boolean(options.json), (deps) =>
        options.outcome === 'fixed' || options.outcome === 'needs-owner'
          ? call(deps, 'POST', id, 'close', { outcome: options.outcome, reason: options.reason })
          : Promise.resolve(fail(deps, 'The outcome is fixed or needs-owner.', EXIT.refused))
      )
    );
}
