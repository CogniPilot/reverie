import type { FastifyInstance, FastifyRequest } from 'fastify';
import { isMultiUserMode } from './config/multiuser.js';
/** Docker callback identity only. Company permissions and native effect custody remain independent. */
import { nativeOffice, type NativeWorkerCredentials, type NativeWorkerKey } from './owner-auth/native-module.js';

export const DOCKER_WORKER_IDENTITY_HEADER = 'x-reverie-worker-identity';
const PARENT_HEADER = 'x-reverie-parent-session';
/** What a laptop is answered, with 503, while the office that just started has not attached its terminal of that
 * laptop yet. The worker client waits on exactly this text (cli-agent.ts), so it names the cause and what to do. */
export const DOCKER_WORKER_IDENTITY_RECONNECTING =
  'Docker worker identity not ready: the office restarted and is still reconnecting to this laptop. ' +
  'Nothing is wrong with the sign-in; try again in a minute.';
/** The `Retry-After` of that answer, in seconds. */
export const DOCKER_WORKER_IDENTITY_RETRY_SECONDS = 5;

export interface DockerWorkerIdentityBinding {
  readonly employeeId: string;
  readonly sessionId: string;
  readonly sessionGeneration: number;
  readonly owner: string | undefined;
  readonly containerId: string;
  readonly credentialId: string;
}
export interface DockerWorkerIdentityRequest {
  readonly headers: Record<string, string | string[] | undefined>;
  readonly cookies?: Record<string, string | undefined>;
}
export interface DockerWorkerIdentityPorts {
  /** From the canonical selected Docker binding, never a request/body argument.
   * Return undefined for stopped, retired, migrated or otherwise ineligible callers. */
  binding(employeeId: string): DockerWorkerIdentityBinding | undefined;
  /** Actual fixed instance-key custody/epoch observation, supplied by its owner. */
  keyCurrent(): boolean;
  /** The selected binding on record of a laptop whose terminal the office is still attaching after its own start;
   * undefined at any other time and for a caller the record does not select. It only says why `binding` has
   * nothing yet, so the caller is told to try again: it is never an identity and admits no request. */
  reconnecting?(employeeId: string): DockerWorkerIdentityBinding | undefined;
}

const issuedIdentity = Symbol('issued Docker worker identity');
/** Only this module's real verifier can construct this process-local continuation. */
export class DockerWorkerRequestIdentity {
  readonly employeeId: string;
  readonly sessionId: string;
  readonly sessionGeneration: number;
  readonly owner: string | undefined;
  readonly containerId: string;
  readonly #check: () => boolean;
  readonly #issuerCurrent?: () => boolean;
  constructor(
    origin: typeof issuedIdentity,
    binding: DockerWorkerIdentityBinding,
    check: () => boolean,
    issuerCurrent?: () => boolean
  ) {
    if (origin !== issuedIdentity) throw Error('Docker worker identity unavailable');
    this.employeeId = binding.employeeId;
    this.sessionId = binding.sessionId;
    this.sessionGeneration = binding.sessionGeneration;
    this.owner = binding.owner;
    this.containerId = binding.containerId;
    this.#check = check;
    this.#issuerCurrent = issuerCurrent;
    Object.freeze(this);
  }
  current(): boolean {
    return this.#check();
  }
  require(): void {
    if (!this.current()) throw Error('Docker worker identity changed');
  }
  /** Retain issuer/request custody only. A plan journal must separately authorize
   * its exact old binding or committed target; this never authenticates an API. */
  planRequestContinuation(): DockerWorkerPlanRequestContinuation {
    this.require();
    if (!this.#issuerCurrent) throw Error('Docker plan request issuer unavailable');
    return new DockerWorkerPlanRequestContinuation(issuedIdentity, this.#issuerCurrent);
  }
}

Object.freeze(DockerWorkerRequestIdentity.prototype);
export class DockerWorkerPlanRequestContinuation {
  readonly #current: () => boolean;
  constructor(origin: typeof issuedIdentity, current: () => boolean) {
    if (origin !== issuedIdentity) throw Error('Docker plan request issuer unavailable');
    this.#current = current;
    Object.freeze(this);
  }
  require(): void {
    if (!this.#current()) throw Error('Docker plan request issuer changed');
  }
}
Object.freeze(DockerWorkerPlanRequestContinuation.prototype);
export function captureDockerWorkerPlanRequestContinuation(
  identity: DockerWorkerRequestIdentity
): DockerWorkerPlanRequestContinuation {
  return DockerWorkerRequestIdentity.prototype.planRequestContinuation.call(identity);
}
export function requireDockerWorkerPlanRequestContinuation(proof: unknown): void {
  if (!(proof instanceof DockerWorkerPlanRequestContinuation)) throw Error('Docker plan request issuer unavailable');
  DockerWorkerPlanRequestContinuation.prototype.require.call(proof);
}

function bindingWire(binding: DockerWorkerIdentityBinding): string {
  const { employeeId, sessionId, sessionGeneration, owner, containerId, credentialId } = binding;
  if ([employeeId, sessionId, containerId, credentialId].some(value => typeof value !== 'string') ||
    typeof sessionGeneration !== 'number' || (owner !== undefined && typeof owner !== 'string'))
    throw Error('Invalid Docker worker binding');
  return JSON.stringify({ employeeId, sessionId, sessionGeneration, owner, containerId, credentialId });
}

function requestWire(request: DockerWorkerIdentityRequest, keyCurrent: boolean): string {
  const headers = Object.keys(request.headers).map((name) => {
    const lower = name.toLowerCase();
    const value = lower === DOCKER_WORKER_IDENTITY_HEADER || lower === PARENT_HEADER ? request.headers[name] : undefined;
    return [name, typeof value === 'string' ? value : null];
  });
  return JSON.stringify({
    headers,
    browser: request.cookies?.reverie_owner !== undefined || request.cookies?.reverie_session !== undefined,
    keyCurrent,
  });
}

/** The application supplies an actually provisioned private instance key. There
 * is no request or environment key selector. The Rust codec uses this key in process.
 * Tokens may be delivered only through the owning private worker-home adapter. */
export class DockerWorkerIdentityAuthentication {
  readonly #credentials: NativeWorkerCredentials;
  #closed = false;
  constructor(
    readonly instanceId: string,
    key: Uint8Array | NativeWorkerKey,
    private readonly ports: DockerWorkerIdentityPorts
  ) {
    this.#credentials = key instanceof Uint8Array
      ? new (nativeOffice().OfficeWorkerCredentials)(instanceId, key)
      : nativeOffice().OfficeWorkerKey.prototype.credentials.call(key);
  }

  /** Internal provisioning under an already captured real action. A token has no
   * usable identity until the canonical live binding selects this credentialId. */
  issue(binding: DockerWorkerIdentityBinding, stillCurrent: () => boolean): string {
    return this.provision(stillCurrent, () => this.#credentials.issue(bindingWire(binding)));
  }

  private provision<T>(stillCurrent: () => boolean, operation: () => T): T {
    const current = () => !this.#closed && this.ports.keyCurrent() && stillCurrent();
    if (!current()) throw Error('Docker worker provisioning refused');
    let result: T;
    try {
      result = operation();
    } catch {
      throw Error('Docker worker provisioning refused');
    }
    if (!current()) throw Error('Docker worker provisioning changed');
    return result;
  }

  /** Read-only verification of the original installed credential. Reproducing
   * its deterministic digest neither installs a token nor authenticates a request.
   * The caller must independently retain the exact published canonical binding. */
  matchesIssuedDigest(binding: DockerWorkerIdentityBinding, digest: string, stillCurrent: () => boolean): boolean {
    if (!/^[a-f0-9]{64}$/.test(digest)) return false;
    const matches = this.provision(stillCurrent, () => this.#credentials.matchesDigest(bindingWire(binding), digest));
    if (this.#closed || !this.ports.keyCurrent() || !stillCurrent())
      throw Error('Original worker credential verification changed');
    return matches;
  }

  /** Possession authenticates this one current worker, never an employee grant. */
  capture(request: DockerWorkerIdentityRequest): DockerWorkerRequestIdentity | undefined {
    try {
      const proof = this.requestProof(request);
      if (!proof) return undefined;
      const claims = JSON.parse(proof.binding()) as Omit<DockerWorkerIdentityBinding, 'owner'> & { owner: string | null };
      const binding = { ...claims, owner: claims.owner ?? undefined };
      const observe = () => this.observe(request);
      const issuerCurrent = () => proof.currentIssuer(observe);
      const check = () => proof.current(() => this.selected(binding.employeeId), observe);
      return check() ? new DockerWorkerRequestIdentity(issuedIdentity, binding, check, issuerCurrent) : undefined;
    } catch {
      return undefined;
    }
  }

  /** Whether `capture` refused this request only because the office, just started, has not attached its terminal
   * of the caller's laptop yet: the credential is this instance's own and the one the record selects. The caller is
   * told to try again shortly; nothing is admitted on it. */
  reconnecting(request: DockerWorkerIdentityRequest): boolean {
    try {
      const proof = this.requestProof(request);
      if (!proof) return false;
      const { employeeId } = JSON.parse(proof.binding()) as DockerWorkerIdentityBinding;
      const selected = this.ports.reconnecting?.(employeeId);
      return !!selected && proof.matches(bindingWire(selected));
    } catch {
      return false;
    }
  }

  close(): void {
    this.#closed = true;
    this.#credentials.close();
  }

  private requestProof(request: DockerWorkerIdentityRequest) {
    const facts = this.observe(request);
    return facts === undefined ? undefined : this.#credentials.present(facts);
  }

  private observe(request: DockerWorkerIdentityRequest): string | undefined {
    try {
      return requestWire(request, !this.#closed && this.ports.keyCurrent());
    } catch {
      return undefined;
    }
  }

  private selected(employeeId: string): string | undefined {
    try {
      const current = this.ports.binding(employeeId);
      return current === undefined ? undefined : bindingWire(current);
    } catch {
      // Invalid JSON records an unavailable selection without presenting a binding.
      return '';
    }
  }
}

const verifiedRequests = new WeakMap<object, DockerWorkerRequestIdentity>();
const presentedRequests = new WeakSet<object>();
/** A presented-but-invalidated credential must never fall back to a human/parent hint. */
export function dockerWorkerIdentityPresented(request: DockerWorkerIdentityRequest): boolean {
  return (
    presentedRequests.has(request) ||
    Object.keys(request.headers).some((key) => key.toLowerCase() === DOCKER_WORKER_IDENTITY_HEADER)
  );
}
/** Only the actual registration hook records request authority. */
export function dockerWorkerIdentityOf(request: DockerWorkerIdentityRequest): DockerWorkerRequestIdentity | undefined {
  const identity = verifiedRequests.get(request);
  return identity !== undefined && !isMultiUserMode() && identity.owner === undefined && identity.current()
    ? identity
    : undefined;
}
/** The actual boxed runtime opts into mandatory proof for agent hints and callbacks.
 * Unboxed callers retain their existing human/legacy transport.
 * Initial maintained adapter is boxed single-user only. Multi-user account
 * disable/current-role proofs require their own supported adapter, never a synthetic admin. */
export function registerDockerWorkerIdentity(
  app: FastifyInstance,
  authentication: DockerWorkerIdentityAuthentication,
  basePath = '',
  options: { requireMachineProof?: boolean } = {}
): void {
  const apiPath = (path: string | undefined): string | undefined => {
    const pathname = path?.split('?')[0];
    return basePath && pathname?.startsWith(basePath + '/') ? pathname.slice(basePath.length) : pathname;
  };
  const callbackPath = (path: string | undefined): boolean =>
    /^\/api(?:\/v1)?\/(?:hook-event|status-telemetry)$/.test(apiPath(path) ?? '');
  const requiresProof = (request: FastifyRequest, path: string | undefined): boolean =>
    options.requireMachineProof === true &&
    ((request.headers['x-reverie-parent-session'] !== undefined && apiPath(path)?.startsWith('/api/') === true) ||
      (request.method === 'POST' && callbackPath(path)));
  app.addHook('onRequest', (request, reply, done) => {
    if (!dockerWorkerIdentityPresented(request)) {
      if (requiresProof(request, request.url)) {
        reply.code(403).send('Docker worker identity required');
        return;
      }
      done();
      return;
    }
    presentedRequests.add(request);
    const identity = !isMultiUserMode() ? authentication.capture(request) : undefined;
    if (!identity || identity.owner !== undefined) {
      // An office that just started attaches its terminals one laptop after the other. Until this laptop's turn its
      // own, still selected credential is not refused: it is told to come back, and its client waits.
      if (!identity && !isMultiUserMode() && authentication.reconnecting(request)) {
        reply
          .code(503)
          .header('Retry-After', String(DOCKER_WORKER_IDENTITY_RETRY_SECONDS))
          .send(DOCKER_WORKER_IDENTITY_RECONNECTING);
        return;
      }
      reply.code(403).send('Docker worker identity refused');
      return;
    }
    verifiedRequests.set(request, identity);
    done();
  });
  app.addHook('preHandler', (request, reply, done) => {
    if (!dockerWorkerIdentityPresented(request)) {
      if (requiresProof(request, request.routeOptions.url)) {
        reply.code(403).send('Docker worker identity required');
        return;
      }
      done();
      return;
    }
    const identity = dockerWorkerIdentityOf(request);
    const callback = request.method === 'POST' && callbackPath(request.routeOptions.url);
    const body = request.body;
    if (
      !identity ||
      (callback &&
        (!body ||
          typeof body !== 'object' ||
          Array.isArray(body) ||
          (body as { sessionId?: unknown }).sessionId !== identity.sessionId))
    ) {
      reply.code(403).send('Docker worker callback scope refused');
      return;
    }
    done();
  });
}
