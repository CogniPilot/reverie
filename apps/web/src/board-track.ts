// Track response types and formatting for the existing terminal client.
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

/** Two spellings of one commit (a short and a full id) are the same head. */
const sameCommit = (a: string, b: string) => a.startsWith(b) || b.startsWith(a);

export function latestHead(track: TrackRecord | undefined) {
  return track?.heads.at(-1);
}

/** Reviews of the latest head that no later head superseded. */
export function currentReviews(track: TrackRecord | undefined) {
  const head = latestHead(track);
  return head ? track!.reviews.filter((r) => !r.supersededAt && sameCommit(r.head, head.sha)) : [];
}

/** The body digest of the newest current text GO, if any. A text HOLD after it withdraws it. */
export function approvedBody(track: TrackRecord | undefined): string | undefined {
  const text = currentReviews(track).filter((r) => r.kind === 'text');
  const last = text.at(-1);
  return last?.verdict === 'GO' ? last.bodySha256 : undefined;
}

/**
 * The applied body on two lines: whether it was approved when applied (history), and whether it is approved now
 * (computed from the current reviews, so a later HOLD or a GO for another body shows).
 */
function describeApplied(track: TrackRecord, applied: TrackRecord['applied'][number]): string[] {
  const body = applied.bodySha256.slice(0, 8);
  const current = approvedBody(track);
  const now =
    current === applied.bodySha256
      ? 'approved now'
      : current
        ? `NOT approved now (the current text GO is for body ${current.slice(0, 8)})`
        : 'NOT approved now (no current text GO)';
  return [`body applied ${body}: ${applied.approved ? 'approved when applied' : 'NOT approved when applied'}`, `body ${body}: ${now}`];
}

/** Plain lines for `reverie board track show`: the latest head, its current reviews and body, and its gates. */
export function describeTrack(track: TrackRecord | undefined): string[] {
  const head = latestHead(track);
  if (!track || !head) return ['No track record yet.'];
  const lines = [
    ...(track.pr ? [`pull request ${track.pr.repository}#${track.pr.number}`] : []),
    `head ${head.sha}${track.branch ? ` (${track.branch})` : ''}, ${track.heads.length} head(s) so far`,
    ...(head.base ? [`base ${head.base}`] : []),
    ...(head.seal ? [`packet seal ${head.seal.slice(0, 8)}`] : []),
  ];
  const reviews = currentReviews(track);
  for (const kind of REVIEW_KINDS) {
    const last = reviews.filter((r) => r.kind === kind).at(-1);
    lines.push(`${kind}: ${last ? `${last.verdict} by ${last.by}${last.bodySha256 ? ` on body ${last.bodySha256.slice(0, 8)}` : ''}` : 'no current review'}`);
  }
  const superseded = track.reviews.filter((r) => r.supersededAt).length;
  if (superseded) lines.push(`${superseded} earlier review(s) superseded by a later head`);
  const applied = track.applied.filter((a) => sameCommit(a.head, head.sha)).at(-1);
  if (applied) lines.push(...describeApplied(track, applied));
  for (const gate of head.gates) lines.push(`gate ${gate.name}: ${gate.state}${gate.note ? ` (${gate.note})` : ''}`);
  // The newest observation per check, labelled as what it is.
  const latestCi = new Map((head.ci ?? []).map((c) => [c.name, c]));
  for (const c of latestCi.values()) lines.push(`CI ${c.name}: ${c.conclusion} (observed by ${c.by}; not merge authority)`);
  return lines;
}
