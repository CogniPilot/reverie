/**
 * @fileoverview What an office says of its own worker client (`GET /api/worker-client`). One schema for the office
 * that answers (worker-client-office.ts) and the laptop client that reads it (worker-client-follow.ts).
 *
 * @module worker-client-descriptor
 */
import { z } from 'zod';

/** The bundled client script inside the capsule, as the manifest names it. */
export const WORKER_CLIENT_BUNDLE = 'bin/reverie.mjs';
/** The largest bundle a laptop accepts; the manifest bounds one file at 128 MiB, the bundle is far smaller. */
export const WORKER_CLIENT_BUNDLE_LIMIT = 64 * 1024 * 1024;

const digest = z.string().regex(/^[0-9a-f]{64}$/);
export const OfficeWorkerClientDescriptor = z
  .object({
    version: z.literal(1),
    purpose: z.literal('reverie-office-worker-client-v1'),
    /** The digest of the office's capsule manifest, as the office's configuration names it. */
    manifestDigest: digest,
    /** The bundled client script: the digest and size the manifest lists for it. */
    bundle: z.object({ sha256: digest, bytes: z.number().int().positive().max(WORKER_CLIENT_BUNDLE_LIMIT) }).strict(),
    /** The Node major version the capsule carries, which the bundle is built for. */
    nodeMajor: z.number().int().positive(),
  })
  .strict();
export type OfficeWorkerClientDescriptor = z.infer<typeof OfficeWorkerClientDescriptor>;
