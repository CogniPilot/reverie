/** Read-only capabilities and local credential references. Never reads token bytes. */
import { credentialReferences } from './credential-references.js';
import { homedir } from 'node:os';
import { join } from 'node:path';
import type { AgentDeps } from './cli-agent.js';
import { AGENT_EXIT as EXIT } from './agent-exit-codes.js';
import type { AgentCapabilities } from './agent-capabilities.js';
import { fetchGrantedCredentials, type GrantedCredentialMetadata } from './cli-agent-credentials.js';
import { agentCommandPaths, missingCommands } from './cli-command-list.js';

export const GITHUB_CREDENTIAL_DIRECTORY = '.config/reverie/credentials/github';

export async function githubCredentialReferences(home = process.env.REVERIE_AGENT_HOME || homedir()): Promise<{
  directory: string;
  bindings: { name: string; path: string; declaredRepositories?: string[] }[];
  note: string;
}> {
  const directory = join(home, GITHUB_CREDENTIAL_DIRECTORY);
  const bindings: { name: string; path: string; declaredRepositories?: string[] }[] = [];
  try {
    bindings.push(...(await credentialReferences(directory)));
  } catch {
    /* Unavailable/unsafe directory: no search, token read or raw filesystem error. */
  }

  return {
    directory,
    bindings,
    note: 'File presence is not proof of GitHub repository scope. Use only owner-provided bindings; never print tokens. Ask the owner/operator to install a missing named binding.',
  };
}

export async function agentCapabilities(deps: AgentDeps, references = githubCredentialReferences): Promise<number> {
  // The capability report alone, not the whole Board, which grows with every card. A server that
  // predates the route answers 404 and is asked for the Board as before.
  let response = await deps.request(deps.ctx, {
    method: 'GET',
    path: '/api/board/capabilities',
    bounds: { maxBytes: 64 * 1024, deadlineMs: 10000 },
  });
  if (response.status === 404)
    response = await deps.request(deps.ctx, { method: 'GET', path: '/api/board', timeoutMs: 10000 });
  if (!response.json?.success) {
    // Error bodies can contain secret-adjacent paths; report only the transport status.
    const status = Number.isInteger(response.status) ? response.status : 'unknown';
    const error = `Capabilities could not be verified: HTTP ${status}. Do not guess grants from a title or old chat.`;
    if (deps.json) deps.io.out(JSON.stringify({ success: false, error }));
    else deps.io.err(error);
    return response.status === 401 || response.status === 403 ? EXIT.refused : EXIT.error;
  }
  const capabilities = (response.json.data as { capabilities?: AgentCapabilities } | undefined)?.capabilities;
  if (
    !capabilities ||
    !['owner', 'agent'].includes(capabilities.identity?.kind) ||
    typeof capabilities.board?.createDecision !== 'boolean' ||
    typeof capabilities.board?.clearDecision !== 'boolean' ||
    typeof capabilities.board?.manageBoard !== 'boolean' ||
    typeof capabilities.company?.planPreconditions !== 'string'
  ) {
    deps.io.err(
      'This server predates the capabilities report. Read /handbook/permissions and ask the operator to update it; no permissions were inferred.'
    );
    return EXIT.error;
  }
  if (capabilities.identity.kind !== 'agent' || capabilities.identity.sessionId !== deps.ctx.selfId) {
    deps.io.err(
      'Authenticated caller differs from this agent session. Check your office phone/session binding; do not reuse another identity.'
    );
    return EXIT.refused;
  }
  const local = await references();
  // Preserve the internal locator API for installation, but summary/capability output carries names only.
  const github = {
    bindings: local.bindings.filter(binding => /^[a-z][a-z0-9-]{0,47}$/.test(binding.name))
      .map(binding => ({ name: binding.name })),
    note: 'Local reference names only; paths are omitted. Other locations are not searched. Presence does not prove a current grant or repository access.',
  };
  let publication: { status: 'verified' | 'unavailable'; credentials: GrantedCredentialMetadata[]; note: string };
  try {
    const granted = await fetchGrantedCredentials(deps, capabilities.identity);
    publication = { status: 'verified', credentials: granted.credentials.map(({ id, name, repositories, createdAt, updatedAt }) => ({ id, name, repositories, createdAt, updatedAt })),
      note: 'These named PAT grants permit retrieval only. Repository descriptions are owner-declared; GitHub enforces the actual token permissions. Revoking a grant prevents new retrieval, not use of a previously copied token.' };
  } catch {
    publication = { status: 'unavailable', credentials: [],
      note: 'Current named PAT grants could not be verified. Local credential files do not establish a current grant.' };
  }
  // A seat CLI older than the server lacks commands the server's own CLI has; say which, since the version string cannot.
  const missing = missingCommands(capabilities.cli?.commands, await agentCommandPaths());
  const cliCompatibility = {
    missing,
    note: missing.length
      ? "This CLI is older than the server: it lacks the commands listed. In a laptop, reverie runs the office's own client whenever the office can hand it over, and the office rebuilds a laptop whose client cannot follow it between turns; meanwhile reverie agent api <METHOD> <route> calls the route a missing command would."
      : 'This CLI has every command the server CLI has (or the server predates this check).',
  };
  const report = {
    ...capabilities,
    cliCompatibility,
    website: {
      restart: {
        status: 'unknown',
        reason: 'Separate host maintenance-session grant; company and Board permissions do not grant it.',
        endpoint: 'POST /api/system/restart-website',
        body: { confirmed: true },
      },
      redeploy: capabilities.officeUpdate === 'prepared-v1' ? {
        status: 'unknown',
        reason: 'Requires a current boxed laptop and a one-use owner grant for the exact prepared release.',
        endpoint: 'POST /api/company/office-update',
        body: { operation: '<operation-id>', image: 'sha256:<image-id>', confirmed: true },
        next: 'Check the host deployment receipt for completion. See /handbook/operations.',
      } : {
        status: 'unavailable',
        reason:
          'The isolated-laptop updater is not yet connected to a reviewed host image-swap executor. A restart does not install source.',
        next: 'Prepare the exact source/image acceptance handoff for the owner-appointed host operator. See /handbook/operations.',
      },
    },
    github,
    publication,
    commands: {
      fileDecision: 'reverie board decision add "<request>" --id <stable-id> --where "<source room>" --option "<choice 1>" --option "<choice 2>" --recommend "<choice 1>" --json',
      inspectBoard: 'reverie board show --json',
      plans: 'reverie plans --json',
      blockedMoves: 'reverie agent plan-move blocked --json',
      inspectMoveRecovery: 'reverie agent plan-move recovery-status <move-id> --json',
      recoverExistingMove: 'reverie agent plan-move recover-existing <move-id> --json',
      refreshRuntime: 'reverie agent plan-move request "<current-account-id>" --restart --id "<stable-id>" --json',
      officeEnter: 'reverie agent office "<employee-id>" --in --json',
      officeLeave: 'reverie agent office "<employee-id>" --out --json',
      restartEmployee: 'reverie agent restart-employee "<employee-id>" --json',
      employeeModel: 'reverie agent model "<employee-id>" ["<model-id>"] --json',
      wakeEmployee: 'reverie agent wake-employee "<employee-id>" --json',
      reconnectViewer: 'reverie agent reconnect-viewer "<employee-id>" --json',
      viewerStatus: 'reverie agent viewer-status "<employee-id>" --json',
      forcePlanMove: 'reverie agent plan-move force "<account-id>" --employee "<employee-id>" --id "<stable-operation-id>" --handoff-file "<durable-handoff-path>" --json',
      inspectTeamMoveRecovery: 'reverie agent plan-move recovery-status "<move-id>" --employee "<employee-id>" --json',
      recoverTeamMove: 'reverie agent plan-move recover-existing "<move-id>" --employee "<employee-id>" --json',
      cancelWaitingMove: 'reverie agent plan-move cancel-recovery "<move-id>" --employee "<employee-id>" --json',
      channels: 'reverie agent chat rooms --json',
      readChannel: 'reverie agent chat read --room "<name or ID>" -n 20 --json',
      publicationCredentials: 'reverie agent credentials list --json',
      publicationCredentialStatus: 'reverie agent credentials status --json',
      installPublicationCredential: 'reverie agent credentials install "<name>" --json',
    },
    context:
      'A decision request is not approval to execute its proposed action. Check current grants again after role/session changes or an actual refusal. Documentation and job titles grant no authority.',
    handbook: '/handbook/operations',
    memoryGuide: '/handbook/memory',
  };
  if (deps.json) deps.io.out(JSON.stringify(report, null, 2));
  else {
    deps.io.out(`${capabilities.identity.name} · current session ${capabilities.identity.sessionId}`);
    if (capabilities.build) deps.io.out(`Office ${capabilities.build.version} · ${capabilities.build.revision ?? 'revision unavailable'}`);
    if (missing.length)
      deps.io.out(`! This CLI is older than the server and lacks ${missing.length} command${missing.length === 1 ? '' : 's'}: ${missing.slice(0, 12).join(', ')}${missing.length > 12 ? ', ...' : ''}. reverie agent api <METHOD> <route> calls the route a missing command would.`);
    deps.io.out(
      `Board decision cards: ${capabilities.board.createDecision ? 'allowed' : 'denied'}; clear: ${capabilities.board.clearDecision ? 'allowed' : 'denied'} — ${capabilities.board.reason}`
    );
    deps.io.out(
      `File an issue: ${capabilities.board.fileIssue ? 'allowed' : 'denied'}; manage board tasks and schedule: ${capabilities.board.manageBoard ? 'allowed' : 'denied'}`
    );
    if (typeof capabilities.board.editBoardIssues === 'boolean')
      deps.io.out(`Update own board work: ${capabilities.board.editBoardIssues ? 'allowed' : 'denied'}. Only the verified owner answers decision requests.`);
    deps.io.out(
      `Office attendance/restarts: ${capabilities.company.manageOffice === true ? 'allowed' : capabilities.company.manageOffice === false ? 'denied' : 'unknown (server does not report this grant)'}; recover colleagues: ${capabilities.company.recoverEmployees ? 'allowed' : 'denied'}; move own plan: ${capabilities.company.moveOwnPlan ? 'allowed' : 'denied'}; manage team plans: ${capabilities.company.managePlans ? 'allowed' : 'denied'}`
    );
    deps.io.out(`Viewer-only recovery: ${capabilities.company.recoverEmployees ? 'allowed' : 'denied'} through the explicit recoverEmployees grant; current same-owner SID/generation, native health and asynchronous revocation checks still apply. Use viewer-status to inspect refusals/backoff.`);
    deps.io.out('Forced plan/provider transfer requires the applicable explicit Move own plan or Manage plans grant, fresh native office proof, a stable operation ID and a truthful durable operator handoff. Unknown delivery/stop outcomes remain fenced; no owner identity or agent approval is synthesized.');
    deps.io.out(`Plan preconditions: ${capabilities.company.planPreconditions}`);
    deps.io.out(`Canonical team Goal management: ${capabilities.company.manageGoals === true ? 'allowed' : capabilities.company.manageGoals === false ? 'denied' : 'unknown (server does not report this grant)'}`);
    deps.io.out(`Goal preconditions: ${capabilities.company.goalPreconditions ?? 'Requires verified Goal identity, private company storage and current grants. Provider-native goals use their own controls.'}`);
    deps.io.out(`Set employee models: ${capabilities.company.manageModels === true ? 'allowed' : capabilities.company.manageModels === false ? 'denied' : 'unknown (server does not report this grant)'}; read or set with ${report.commands.employeeModel}`);
    deps.io.out(
      `Website restart: host grant must be checked. Redeploy: host operator required; restart does not install new code.`
    );
    deps.io.out(
      `GitHub credential reference names: ${github.bindings.length ? github.bindings.map(b => b.name).join(', ') : 'none in the supported location'}. ${github.note}`
    );
    deps.io.out(`Named PAT grants: ${publication.status === 'verified' ? publication.credentials.map(item => item.name).join(', ') || 'none' : 'unavailable'}. ${publication.note}`);
    deps.io.out(`PATs: ${report.commands.publicationCredentials}; availability: ${report.commands.publicationCredentialStatus}; install privately: ${report.commands.installPublicationCredential}`);
    deps.io.out(`Decision command: ${report.commands.fileDecision}`);
    deps.io.out(
      `Channels: ${report.commands.channels}; read: ${report.commands.readChannel}. Memory: ${report.memoryGuide}`
    );
    deps.io.out(`${report.context} Handbook: ${report.handbook}`);
  }
  return EXIT.ok;
}
