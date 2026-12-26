import type { ProviderLaunchPublication } from './provider-launch-publication.js';
/** An unavailable worker broker must never turn into execution in the server. */
import {bindResourceWorkerCommand, type ResourceWorkerLaunch} from './resource-worker-launch.js';
import { nativeOffice } from './owner-auth/native-module.js';

export interface WorkerSettings {
  broker?: string;
  viewer?: string;
}

export interface MuxWorkerCommand {
  sessionId: string;
  cwd: string;
  command: string;
}

export interface PtyWorkerRequest {
  sessionId: string;
  cwd: string;
  binary: string;
  args: string[];
}

export interface PtyWorkerCommand {
  binary: string;
  args: string[];
  env?: Record<string, string>;
}

export interface NativeWorkerViewerEndpoint {
  assertAvailable(sessionId: string): void;
  command(command: MuxWorkerCommand): string;
}

export function workerSettings(): WorkerSettings {
  return { broker: process.env.REVERIE_WORKER_SOCKET, viewer: process.env.REVERIE_WORKER_VIEWER_SOCKET };
}

const VIEWER_ENDPOINT = Symbol('trusted-viewer-endpoint');

/** Missing original routing custody is a refusal before viewer dispatch. */
export class WorkerViewerEndpointCustodyError extends Error {
  constructor(readonly reason: 'viewer-endpoint-custody-unavailable' | 'viewer-endpoint-configuration-invalid' = 'viewer-endpoint-custody-unavailable') {
    super(reason === 'viewer-endpoint-configuration-invalid'
      ? 'The configured viewer endpoint is invalid. No viewer or provider was started.'
      : 'The original viewer endpoint is unavailable. No viewer or provider was started.');
    this.name = 'WorkerViewerEndpointCustodyError';
  }
}

/** Fixed policy refusal; no endpoint, provider state or caller-selected detail. */
export class WorkerViewerProviderLaunchError extends Error {
  constructor() {
    super('Attach-only worker sessions cannot launch or restart a provider. Use terminal viewer recovery.');
    this.name = 'WorkerViewerProviderLaunchError';
  }
}

function rethrowWorkerRefusal(error: unknown): never {
  if (error instanceof Error &&
      (error.message === 'viewer-endpoint-custody-unavailable' ||
        error.message === 'viewer-endpoint-configuration-invalid')) {
    throw new WorkerViewerEndpointCustodyError(error.message);
  }
  throw error;
}

/** Trusted service configuration selected for one product launch. This private
 * routing continuation proves neither socket liveness nor provider readiness.
 * It is intentionally absent from persisted sessions and public requests.
 */
export class WorkerViewerEndpoint {
  readonly #endpoint: NativeWorkerViewerEndpoint;

  private constructor(token: symbol, endpoint: NativeWorkerViewerEndpoint) {
    if (token !== VIEWER_ENDPOINT) throw new WorkerViewerEndpointCustodyError();
    this.#endpoint = endpoint;
    Object.freeze(this);
  }

  static capture(sessionId: string): WorkerViewerEndpoint | undefined {
    const endpoint = nativeOffice().officeCaptureWorkerViewer(workerSettings(), sessionId);
    return endpoint ? new WorkerViewerEndpoint(VIEWER_ENDPOINT, endpoint) : undefined;
  }

  assertAvailable(sessionId: string): void {
    try {
      this.#endpoint.assertAvailable(sessionId);
    } catch (error) {
      rethrowWorkerRefusal(error);
    }
  }

  command(command: string, cwd: string, sessionId: string): string {
    try {
      return this.#endpoint.command({ sessionId, cwd, command });
    } catch (error) {
      rethrowWorkerRefusal(error);
    }
  }
}

export function workerLaunchCommand(command: string, cwd: string, sessionId: string, attachOnly = false,
  resourceLaunch?: ResourceWorkerLaunch, publication?: ProviderLaunchPublication): string {
  const recorded = publication?.nativeSelection();
  try {
    return nativeOffice().officeWorkerMuxCommand(
      workerSettings(), { sessionId, cwd, command }, attachOnly, recorded,
      resourceLaunch ? () => bindResourceWorkerCommand(resourceLaunch, command, cwd, sessionId, attachOnly) : undefined
    );
  } catch (error) {
    rethrowWorkerRefusal(error);
  }
}
