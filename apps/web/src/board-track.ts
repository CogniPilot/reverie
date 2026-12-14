// Track response types for the Board's TypeScript views.
import { z } from 'zod';

const sha = z.string().regex(/^[0-9a-f]{7,64}$/, 'A commit is 7-64 lowercase hex characters');
const sha256 = z.string().regex(/^[0-9a-f]{64}$/, 'A body digest is 64 lowercase hex characters (sha256)');
const ms = z.number().int().nonnegative();
const label = (max: number) => z.string().trim().min(1).max(max);
const ref = z.object({ roomId: label(100), messageId: label(100) }).strict();
const repository = z.string().regex(/^[A-Za-z0-9_.-]{1,100}\/[A-Za-z0-9_.-]{1,100}$/, 'A repository is owner/name');
/** Plain http(s) URLs only, as everywhere on the board. */
const httpUrl = z.string().url().max(2000).refine((u) => /^https?:\/\//i.test(u), 'A link is an http(s) URL');

/** Caps: a write past one is refused, never made room for by dropping older entries. */
export const TRACK_LIMITS = { heads: 50, reviews: 200, applied: 50, gates: 20, ci: 50 };
export const GATE_STATES = ['open', 'covered', 'n/a'] as const;
export const REVIEW_KINDS = ['source', 'text'] as const;
export const REVIEW_VERDICTS = ['GO', 'HOLD'] as const;
export const CI_CONCLUSIONS = ['success', 'failure', 'cancelled', 'pending', 'skipped'] as const;

const GateSchema = z
  .object({ name: label(80), state: z.enum(GATE_STATES), note: label(300).optional(), at: ms, by: label(100) })
  .strict();
const CiSchema = z
  .object({ name: label(80), conclusion: z.enum(CI_CONCLUSIONS), url: httpUrl.optional(), at: ms, by: label(100) })
  .strict();
const HeadSchema = z
  .object({
    sha,
    /** The commit the head was built on, when the author names it. */
    base: sha.optional(),
    /** sha256 of the sealed packet's SHA256SUMS manifest for this head. */
    seal: sha256.optional(),
    at: ms,
    by: label(100),
    gates: z.array(GateSchema).max(TRACK_LIMITS.gates),
    /** CI results as observed, appended in order; never authority to merge. */
    ci: z.array(CiSchema).max(TRACK_LIMITS.ci).default([]),
  })
  .strict();
const ReviewSchema = z
  .object({
    head: sha,
    kind: z.enum(REVIEW_KINDS),
    verdict: z.enum(REVIEW_VERDICTS),
    /** Required for a text review: the exact body it read. */
    bodySha256: sha256.optional(),
    /** The chat message carrying the verdict. */
    source: ref.optional(),
    at: ms,
    by: label(100),
    /** Stamped when a later head lands. */
    supersededAt: ms.optional(),
  })
  .strict();
const AppliedSchema = z
  .object({
    head: sha,
    bodySha256: sha256,
    /** Whether a current text GO approved this body when it was applied: history, not the current state. */
    approved: z.boolean(),
    at: ms,
    by: label(100),
  })
  .strict();

export const TrackRecordSchema = z
  .object({
    /** The pull request this card tracks; set once. */
    pr: z.object({ repository, number: z.number().int().positive() }).strict().optional(),
    branch: label(100).optional(),
    heads: z.array(HeadSchema).max(TRACK_LIMITS.heads),
    reviews: z.array(ReviewSchema).max(TRACK_LIMITS.reviews),
    applied: z.array(AppliedSchema).max(TRACK_LIMITS.applied),
  })
  .strict();
export type TrackRecord = z.infer<typeof TrackRecordSchema>;
