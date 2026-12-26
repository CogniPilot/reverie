import { nativeOffice } from '../owner-auth/native-module.js';

export type UnifiedSessionItem = {
  sessionId: string;
  name?: string;
  mode?: string;
  status?: string;
  isWorking?: boolean;
  workingDir?: string;
  createdAt?: number;
  lastActivityAt?: number;
  claudeSessionId?: string;
  claudeSessionIdPending?: boolean;
  firstPrompt?: string;
  /** Most recent user prompt from the transcript (COD-145), parallel to firstPrompt. */
  lastPrompt?: string;
  sizeBytes?: number;
  projectKey?: string;
  /** Git branch recorded in the transcript (#266). */
  gitBranch?: string;
  /** Linked-worktree name, when the session ran in one (#266). */
  worktreeName?: string;
  /** Main repo root a worktree belongs to (#266). */
  worktreeRepo?: string;
  remote?: boolean;
  /**
   * Token this row's CLI resumes by, when that is not `sessionId`. Set only from
   * a transcript scanner — see the field of the same name on `HistoryInput`.
   */
  resumeId?: string;
  /** Pinned to the top of the session manager list (COD-139). */
  pinned?: boolean;
  /** When the session was pinned (epoch ms) — orders the pinned group desc. */
  pinnedAt?: number;
  sources: string[];
  stats?: { memoryMB: number; cpuPercent: number };
};

/** Live in-memory session view (subset of `Session.toState()`). */
export type LiveSessionInput = {
  id: string;
  name?: string;
  mode?: string;
  status?: string;
  isWorking?: boolean;
  workingDir?: string;
  createdAt?: number;
  lastActivityAt?: number;
  claudeSessionId?: string;
  claudeSessionIdPending?: boolean;
  pinned?: boolean;
  pinnedAt?: number;
};

/** Persisted session view (subset of `SessionState`). */
export type PersistedSessionInput = {
  id: string;
  name?: string;
  mode?: string;
  status?: string;
  workingDir?: string;
  createdAt?: number;
  lastActivityAt?: number;
  /** Claude conversation ID this session resumes (`SessionState.resumeSessionId`). */
  claudeSessionId?: string;
  claudeSessionIdPending?: boolean;
  pinned?: boolean;
  pinnedAt?: number;
};

/** Lifecycle audit-log view. Entries are expected NEWEST-first (the order `SessionLifecycleLog.query()` returns). */
export type LifecycleInput = {
  sessionId: string;
  name?: string;
  mode?: string;
  ts: number;
  event?: string;
};

/** Transcript-history view (one `.jsonl` per session). */
export type HistoryInput = {
  sessionId: string;
  workingDir: string;
  sizeBytes: number;
  lastModified: string;
  firstPrompt?: string;
  /** Most recent user prompt from the transcript (COD-145). */
  lastPrompt?: string;
  projectKey?: string;
  gitBranch?: string;
  worktreeName?: string;
  worktreeRepo?: string;
  /**
   * Set only by a non-claude transcript source (currently omp and codex); the
   * Claude scanner never stamps this; the meaningfulness floor below still
   * counts a row with a `mode` as real, since that also signals "not claude" —
   * see where it's read below for the isReal check this touches.
   */
  mode?: string;
  /**
   * The token this CLI's own resume command expects, when it is NOT the row's
   * `sessionId`. Codex names a thread by an id of its own that lives in the
   * rollout, and a live codex session's `sessionId` is Reverie's uuid instead —
   * so a resume that reused `sessionId` would ask codex for a thread that does
   * not exist. Only a transcript scanner sets this, which is what keeps the two
   * kinds of row apart.
   */
  resumeId?: string;
};

/** Mux process-stat view. */
export type MuxStatInput = {
  sessionId: string;
  muxName?: string;
  mode?: string;
  stats?: { memoryMB: number; cpuPercent: number };
  remote?: boolean;
};

export type UnifiedSources = {
  live?: LiveSessionInput[];
  persisted?: PersistedSessionInput[];
  lifecycle?: LifecycleInput[];
  history?: HistoryInput[];
  mux?: MuxStatInput[];
};

export function mergeUnifiedSessions(sources: UnifiedSources): UnifiedSessionItem[] {
  const history = sources.history?.map(({ lastModified, ...row }) => {
    const timestamp = Date.parse(lastModified);
    return Number.isNaN(timestamp) ? row : { ...row, lastModifiedAt: timestamp };
  });
  return JSON.parse(nativeOffice().officeMergeUnifiedSessions(JSON.stringify({ ...sources, history })));
}

export function filterAndPaginate(
  items: UnifiedSessionItem[],
  opts: { q?: string; offset?: number; limit?: number }
): { sessions: UnifiedSessionItem[]; total: number } {
  return JSON.parse(nativeOffice().officeFilterUnifiedSessions(
    JSON.stringify(items), opts.q, opts.offset, opts.limit,
  ));
}
