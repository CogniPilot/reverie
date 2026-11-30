/**
 * @fileoverview Which laptop clients follow the office's own (worker-client-follow.ts), by their manifest digest.
 *
 * Every office from the one that serves its client onwards carries a client that follows the office, and each
 * records its own client's digest here when it starts. A laptop whose bound client has one of these digests runs
 * the office's client whenever the two differ. A laptop whose digest is not here has a client from before: only a
 * rebuild onto the office's laptop image gives it one that follows, and the supervisor makes that rebuild between
 * the agent's turns (`EmployeeSupervisor`, "a laptop whose client cannot follow the office").
 *
 * DATA for that one choice, never an authority. A lost or unreadable file holds only the running office's digest,
 * so the worst it does is rebuild a laptop that did not need it, under every limit a rebuild has.
 *
 * @module worker-client-followers
 */
import fs from 'node:fs';
import { dirname } from 'node:path';
import { z } from 'zod';

/** Enough for years of office updates; the oldest digest goes first. */
const MAX_DIGESTS = 256;
const digest = z.string().regex(/^[0-9a-f]{64}$/);
const File = z
  .object({
    version: z.literal(1),
    purpose: z.literal('reverie-worker-client-followers-v1'),
    digests: z.array(digest).max(MAX_DIGESTS),
  })
  .strict();

export class WorkerClientFollowers {
  readonly #digests: Set<string>;

  private constructor(digests: readonly string[]) {
    this.#digests = new Set(digests);
  }

  /** Read the file and add the running office's own client to it. A failed write keeps the digest in memory. */
  static open(file: string, own: string, log: (line: string) => void = () => {}): WorkerClientFollowers {
    digest.parse(own);
    let known: string[] = [];
    try {
      known = File.parse(JSON.parse(fs.readFileSync(file, 'utf8'))).digests;
    } catch (error) {
      if ((error as NodeJS.ErrnoException).code !== 'ENOENT')
        log(`[worker client] ${file} could not be read; only this office's own client is known to follow it`);
    }
    if (known.includes(own)) return new WorkerClientFollowers(known);
    const digests = [...known, own].slice(-MAX_DIGESTS);
    try {
      fs.mkdirSync(dirname(file), { recursive: true });
      const temporary = `${file}.${process.pid}.tmp`;
      fs.writeFileSync(
        temporary,
        JSON.stringify({ version: 1, purpose: 'reverie-worker-client-followers-v1', digests }),
        { mode: 0o600 }
      );
      fs.renameSync(temporary, file);
    } catch {
      log(`[worker client] ${file} could not be written; this office's own client is known to follow it until restart`);
    }
    return new WorkerClientFollowers(digests);
  }

  /** A laptop client with this manifest digest runs the office's own client whenever the two differ. */
  follows(manifestDigest: string): boolean {
    return this.#digests.has(manifestDigest);
  }
}
