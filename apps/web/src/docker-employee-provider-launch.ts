import type { DockerCodexWorkspace } from './docker-employee-codex-workspace.js';
import { isDeepStrictEqual } from 'node:util';
/** Private one-attempt builder authority over one actual Session. Persisted
 * Docker metadata can attach a viewer, never initiate a first provider.
 */
import type { Session } from './session.js';
import type { SessionDocker } from './types.js';
import type { DockerEmployeeBinding } from './docker-employee-continuation-data.js';
import { startupAccountProfile } from './utils/startup-account-profile.js';
const issuer = Symbol('Docker employee provider launch');
export class DockerEmployeeProviderLaunch {
  readonly #session: Session;
  readonly #binding: DockerEmployeeBinding;
  readonly #current: () => void;
  readonly #freshClaudeConversation?: string;
  readonly #planReplacement:
    | Readonly<{ provider: 'anthropic' | 'openai'; projectionDigest: string; runtimeNamespace?: 'session-v1' }>
    | undefined;
  #claimed = false;
  #workspace: { kind: 'unobserved' } | { kind: 'held' } | { kind: 'observed'; value: Readonly<DockerCodexWorkspace> } =
    { kind: 'unobserved' };
  readonly #workspaceReader?: (workingDir: string) => Promise<DockerCodexWorkspace>;
  constructor(
    origin: typeof issuer,
    session: Session,
    binding: DockerEmployeeBinding,
    current: () => void,
    workspaceReader?: (workingDir: string) => Promise<DockerCodexWorkspace>,
    freshClaudeConversation?: string,
  ) {
    if (origin !== issuer) throw Error('Original Docker provider owner required');
    this.#session = session;
    this.#binding = Object.freeze(structuredClone(binding));
    this.#current = current;
    const plan = session.docker?.continuation?.planReplacement;
    this.#planReplacement = plan ? Object.freeze({ ...plan }) : undefined;
    this.#workspaceReader = workspaceReader;
    if (freshClaudeConversation !== undefined &&
        (startupAccountProfile(session.mode)?.name !== 'anthropic-local-account-v1' || plan?.provider !== 'anthropic' ||
         freshClaudeConversation !== binding.operationId || freshClaudeConversation === binding.sessionId))
      throw Error('Original fresh Claude launch required');
    this.#freshClaudeConversation = freshClaudeConversation;
    Object.freeze(this);
  }
  requireFor(session: Session): void {
    this.#current();
    if (
      this.#session !== session ||
      !isDeepStrictEqual(session.docker?.continuation?.planReplacement, this.#planReplacement)
    )
      throw Error('Original Docker Session changed');
  }
  async prepareCodexWorkspace(session: Session): Promise<Readonly<DockerCodexWorkspace>> {
    this.requireFor(session);
    if (this.#claimed || this.#workspace.kind !== 'unobserved' || !this.#workspaceReader)
      throw Error('Original unopened Docker workspace required');
    const workingDir = session.workingDir;
    this.#workspace = { kind: 'held' };
    const workspace = await this.#workspaceReader(workingDir);
    this.requireFor(session);
    if (session.workingDir !== workingDir) throw Error('Original Docker workspace changed');
    this.#workspace = { kind: 'observed', value: Object.freeze({ ...workspace }) };
    return this.#workspace.value;
  }
  #requireUnclaimedCommand(sessionId: string, docker: SessionDocker): void {
    this.requireFor(this.#session);
    if (this.#claimed) throw Error('Original Docker provider launch already held');
    // The mux snapshots launch DATA before awaits. Its equal copy is not a new owner.
    if (this.#session.id !== sessionId || !isDeepStrictEqual(docker, this.#session.docker))
      throw Error('Original unopened Docker workspace required');
  }
  freshConversationForCommand(sessionId: string, docker: SessionDocker): string | undefined {
    this.#requireUnclaimedCommand(sessionId, docker);
    return this.#freshClaudeConversation;
  }
  workspaceForCommand(sessionId: string, docker: SessionDocker): Readonly<DockerCodexWorkspace> | undefined {
    this.#requireUnclaimedCommand(sessionId, docker);
    if (this.#workspace.kind === 'held') throw Error('Original Docker workspace observation held');
    return this.#workspace.kind === 'observed' ? this.#workspace.value : undefined;
  }
  claim(sessionId: string, docker: SessionDocker): void {
    this.requireFor(this.#session);
    if (
      this.#claimed ||
      this.#session.id !== sessionId ||
      this.#binding.sessionId !== sessionId ||
      docker.containerName !== this.#binding.containerId ||
      docker.image !== this.#binding.imageId ||
      docker.continuation?.operationId !== this.#binding.operationId
    )
      throw Error('Original Docker provider launch already held');
    this.#claimed = true;
  }
  /** Whether this launch was claimed by a pane for exactly this binding, in this Session's own placement.
   * A read only: it takes no operation grant (that of a finished continuation has ended) and admits no effect. */
  issuedFor(session: Session, binding: DockerEmployeeBinding): boolean {
    const docker = session.docker;
    return (
      this.#claimed &&
      this.#session === session &&
      isDeepStrictEqual(this.#binding, binding) &&
      session.id === binding.sessionId &&
      docker?.containerName === binding.containerId &&
      docker.image === binding.imageId &&
      docker.continuation?.operationId === binding.operationId &&
      isDeepStrictEqual(docker.continuation?.planReplacement, this.#planReplacement)
    );
  }
}
export function captureDockerEmployeeProviderLaunch(
  session: Session,
  binding: DockerEmployeeBinding,
  current: () => void,
  workspaceReader?: (workingDir: string) => Promise<DockerCodexWorkspace>,
  freshClaudeConversation?: string,
): DockerEmployeeProviderLaunch {
  current();
  if (session.id !== binding.sessionId || session.docker?.containerName !== binding.containerId || session.pid !== null)
    throw Error('Original unopened Docker Session required');
  return new DockerEmployeeProviderLaunch(issuer, session, binding, current, workspaceReader, freshClaudeConversation);
}

Object.freeze(DockerEmployeeProviderLaunch.prototype);
