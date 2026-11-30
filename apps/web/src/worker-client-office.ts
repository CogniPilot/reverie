/**
 * @fileoverview The office's own worker client, handed to the laptops so that the `reverie` command an agent runs
 * there is the office's, whatever image the laptop was built from.
 *
 * A laptop keeps the client capsule of the image it was built from (`/opt/reverie-worker-client`, bound by its
 * manifest digest), and a laptop that outlives an office update keeps an older one. The office image carries the
 * capsule of its own source at the same path (nix/boxed-website-image.nix), with the digest its configuration
 * names. This module reads that capsule once, checked file by file against that digest
 * (`inspectWorkerClientFiles`), and serves two things to a laptop's agent:
 *
 * - `GET /api/worker-client`: which client the office runs (its manifest digest, the bundle's digest and size, the
 *   Node major version it is built for);
 * - `GET /api/worker-client/bundle`: the bundled client script itself, the exact bytes the manifest lists.
 *
 * worker-client-follow.ts in the laptop asks the first, and runs the second in place of its own script when the
 * two clients differ. Nothing here is a secret or an authority: the bundle is the office's public source, the
 * native roles of the capsule (credential install, plan protocol, hook callbacks) never follow it, and every route
 * the bundle calls keeps its own checks. Only a laptop's agent, by its machine identity, is answered.
 *
 * @module worker-client-office
 */
import * as fs from 'node:fs';
import { join } from 'node:path';
import { createHash } from 'node:crypto';
import type { FastifyInstance, FastifyRequest } from 'fastify';
import { z } from 'zod';
import { inspectWorkerClientFiles, WORKER_CLIENT_PREFIX } from './worker-client-manifest.js';
import { OfficeWorkerClientDescriptor, WORKER_CLIENT_BUNDLE } from './worker-client-descriptor.js';

const digest = z.string().regex(/^[0-9a-f]{64}$/);
const ManifestFiles = z.object({
  files: z.array(z.object({ path: z.string(), sha256: digest, bytes: z.number().int().nonnegative() })),
});

export interface OfficeWorkerClientDeps {
  /** The capsule root; the office image's own by default. */
  readonly root?: string;
  /** Checks every file of the capsule against the digest; throws when one differs. */
  readonly inspect?: (root: string, manifestDigest: string) => { readonly nodeMajor: number };
  readonly now?: () => number;
}

/** How long a failed read of the office's capsule stands before a request reads it again. */
const RETRY_MS = 60_000;

/** The office's own capsule, read and checked once. */
export class OfficeWorkerClient {
  readonly #root: string;
  readonly #inspect: NonNullable<OfficeWorkerClientDeps['inspect']>;
  readonly #now: () => number;
  #read?: { readonly descriptor: OfficeWorkerClientDescriptor; readonly bytes: Buffer };
  #failedAt?: number;
  #failure = '';

  constructor(
    readonly manifestDigest: string,
    deps: OfficeWorkerClientDeps = {}
  ) {
    digest.parse(manifestDigest);
    this.#root = deps.root ?? WORKER_CLIENT_PREFIX;
    this.#inspect = deps.inspect ?? inspectWorkerClientFiles;
    this.#now = deps.now ?? Date.now;
  }

  /** The descriptor and the bundle's bytes. Throws, with the reason, when the capsule cannot be served. */
  read(): { readonly descriptor: OfficeWorkerClientDescriptor; readonly bytes: Buffer } {
    if (this.#read) return this.#read;
    if (this.#failedAt !== undefined && this.#now() - this.#failedAt < RETRY_MS) throw Error(this.#failure);
    try {
      this.#read = this.#load();
      return this.#read;
    } catch (error) {
      this.#failedAt = this.#now();
      this.#failure = `the office's own worker client could not be read: ${error instanceof Error ? error.message : String(error)}`;
      throw Error(this.#failure);
    }
  }

  #load() {
    // Every file, the bundle among them, against the digest the office's configuration names.
    const status = this.#inspect(this.#root, this.manifestDigest);
    const manifest = fs.readFileSync(join(this.#root, 'manifest.json'));
    if (hash(manifest) !== this.manifestDigest) throw Error('the manifest differs');
    const entry = ManifestFiles.parse(JSON.parse(manifest.toString('utf8'))).files.find(
      (file) => file.path === WORKER_CLIENT_BUNDLE
    );
    if (!entry) throw Error('the manifest lists no bundle');
    const bytes = fs.readFileSync(join(this.#root, WORKER_CLIENT_BUNDLE));
    if (bytes.length !== entry.bytes || hash(bytes) !== entry.sha256) throw Error('the bundle differs');
    return {
      descriptor: OfficeWorkerClientDescriptor.parse({
        version: 1,
        purpose: 'reverie-office-worker-client-v1',
        manifestDigest: this.manifestDigest,
        bundle: { sha256: entry.sha256, bytes: entry.bytes },
        nodeMajor: status.nodeMajor,
      }),
      bytes,
    };
  }
}

function hash(bytes: Uint8Array): string {
  return createHash('sha256').update(bytes).digest('hex');
}

/** A laptop's agent by its machine identity; nobody else needs the client. */
export type WorkerClientCaller = (request: FastifyRequest) => unknown;

/** The two routes. `client` is undefined in an office that runs no laptops. */
export function registerWorkerClientRoutes(
  app: FastifyInstance,
  client: () => OfficeWorkerClient | undefined,
  worker: WorkerClientCaller
): void {
  const serve = (request: FastifyRequest) => {
    if (!worker(request))
      return { status: 403, error: "Only an agent in its laptop is given the office's reverie client" } as const;
    const office = client();
    if (!office) return { status: 404, error: 'This office runs no laptops' } as const;
    try {
      return { status: 200, read: office.read() } as const;
    } catch (error) {
      return { status: 503, error: error instanceof Error ? error.message : String(error) } as const;
    }
  };
  app.get('/api/worker-client', async (request, reply) => {
    const served = serve(request);
    if (served.status !== 200) return reply.code(served.status).send({ success: false, error: served.error });
    return reply.header('Cache-Control', 'no-store').send({ success: true, data: served.read.descriptor });
  });
  app.get('/api/worker-client/bundle', async (request, reply) => {
    const served = serve(request);
    if (served.status !== 200) return reply.code(served.status).send({ success: false, error: served.error });
    reply.header('Cache-Control', 'no-store');
    reply.header('Content-Length', String(served.read.bytes.length));
    return reply.type('application/octet-stream').send(served.read.bytes);
  });
}
