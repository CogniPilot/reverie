/**
 * Read saved session records and workspace observations for the native reboot
 * offer. Rust keeps the selected record intact until the owner spends the plan.
 */

import type { SessionState } from './types.js';
import { nativeThreadProfile, observedStockThreadProtocol } from './utils/native-thread-profile.js';
import { nativeOffice } from './owner-auth/native-module.js';

/** The native snapshot checks these observations against the same saved records it offers. */
interface RebootEvidence {
  livePaneCount: number;
  deadSessionCount: number;
  uptimeSeconds: number;
}

/**
 * Pick the conversation the rebuilt pane should resume.
 *
 * The chain's tail is the newest conversation the session was holding, which is
 * what a compact or a clear leaves behind; `resumeSessionId` covers a session
 * that was itself started as a resume, and the session id is the original
 * conversation for everything else.
 */
export {conversationChainTarget as resolveResumeConversationId} from './native-thread-policy.js';

/**
 * Why one session was passed over. Reported for logging and shown to the user.
 *
 * All but the last two are decided before anything is built. `capacity-reached` and
 * `rebuild-failed` can only happen once a click is spending the plan, and they
 * are the two the banner must not confuse with a missing workspace: one means
 * "try again after closing something", the other means the CLI would not start.
 */
export interface RebootRestoreRejection {
  sessionId: string;
  reason:
    | 'no-persisted-record'
    | 'intentionally-ended'
    | 'not-running'
    | 'agent-exited'
    | 'respawn-blocked'
    | 'remote-or-docker'
    | 'unsupported-mode'
    | 'no-working-dir'
    | 'workspace-missing'
    | 'workspace-forbidden'
    | 'operation-unconfirmed'
    | 'already-live'
    | 'capacity-reached'
    | 'rebuild-failed';
}

export type RebootAdmission =
  | 'ready'
  | Extract<
    RebootRestoreRejection['reason'],
    'rebuild-failed' | 'operation-unconfirmed' | 'already-live' | 'capacity-reached' | 'workspace-missing'
  >;

export interface RebootObservations {
  ownerCurrent: boolean;
  live?: { sessions: string[]; conversations: string[] };
}

/** One restorable session, as the banner shows it and the rebuild replays it. */
export interface RebootRestoreEntry {
  sessionId: string;
  name?: string;
  workingDir: string;
  owner?: string;
  mode: string;
  /** The conversation the rebuilt pane resumes. */
  resumeConversationId: string;
  /**
   * The persisted record, kept whole so the rebuild can replay what it held.
   * Read at boot, before pruning deletes it, and held in memory until the click.
   */
  state: SessionState;
}

export interface RebootRestorePlan {
  restore: RebootRestoreEntry[];
  skipped: RebootRestoreRejection[];
}

type NativeRestorePlan = { restore: string[]; skipped: RebootRestoreRejection[] };

export interface NativeSavedBootOffer {
  plan(observed: RebootEvidence, protocol: (mode: string) => string): NativeRestorePlan | null | undefined;
}

function decodePlan(plan: NativeRestorePlan): RebootRestorePlan {
  return { restore: plan.restore.map(wire => JSON.parse(wire) as RebootRestoreEntry), skipped: plan.skipped };
}

function stockProtocolWire(mode: string): string {
  return JSON.stringify(observedStockThreadProtocol(mode));
}

export function planSavedRebootOffer(
  snapshot: NativeSavedBootOffer, observed: RebootEvidence
): RebootRestorePlan | undefined {
  const plan = snapshot.plan(observed, stockProtocolWire);
  return plan ? decodePlan(plan) : undefined;
}

/**
 * Split the sessions reconciliation just killed into the ones a reboot restore
 * may offer and the ones it must leave alone.
 *
 * @param deadSessionIds Session ids `reconcileSessions()` reported as dead.
 * @param persisted The `state.json` session records, which `cleanupStaleSessions()`
 *   has not pruned yet at the point this runs.
 * @param workspaceExists Whether a working directory is still on disk. A tmux
 *   session can outlive its deleted repo, and rebuilding one there would scaffold
 *   an empty tree. The caller owns the disk access; the click re-checks, because
 *   a repo can be deleted between the boot and the click.
 */
export function planRebootRestore(
  deadSessionIds: readonly string[],
  persisted: Readonly<Record<string, SessionState>>,
  workspaceExists: (workingDir: string) => boolean,
  options?: { allowMissingPid?: boolean }
): RebootRestorePlan {
  const plan = nativeOffice().officePlanRebootRestore(deadSessionIds, options?.allowMissingPid === true, (sessionId) => {
    const state = persisted[sessionId];
    if (!state) return undefined;
    return {
      record: JSON.stringify(state),
      protocol: stockProtocolWire(state.mode ?? 'claude'),
    };
  }, workspaceExists);
  return decodePlan(plan);
}

/**
 * The OpenCode thread a record resumes, when it is an OpenCode session that names one.
 * Only the launch thread is known: `openCodeConfig` is creation-time config, so a thread
 * switched inside the TUI is not tracked. A forking launch (`forkSession`) is refused,
 * because every restore would start yet another fork instead of the session's thread.
 */
export function nativeOpenCodeThread(state: Pick<SessionState, 'mode' | 'openCodeConfig'>): string | undefined {
  const profile = nativeThreadProfile(state.mode);
  return profile?.kind === 'forkable-continue' ? profile.read(state) : undefined;
}

/**
 * Drop the entries whose conversation is already on screen.
 *
 * Hours can pass between the boot that built the plan and the click that spends
 * it, and the Resume list can reach the same conversation in the meantime. Two
 * panes running `claude --resume` on one conversation is the failure this
 * prevents, so a match on either the session id or the conversation id is enough
 * to skip the entry.
 */
export function rejectAlreadyLive(
  entries: readonly RebootRestoreEntry[],
  liveSessionIds: Iterable<string>,
  liveConversationIds: Iterable<string>
): RebootRestorePlan {
  const restore: RebootRestoreEntry[] = [];
  const skipped: RebootRestoreRejection[] = [];
  const conflicts = nativeOffice().officeRebootRestoreConflicts(entries, [...liveSessionIds], [...liveConversationIds]);
  entries.forEach((entry, index) => {
    if (conflicts[index]) {
      skipped.push({ sessionId: entry.sessionId, reason: 'already-live' });
    } else {
      restore.push(entry);
    }
  });
  return { restore, skipped };
}

/** A registered launch and a saved record must identify the same native thread. */
export function nativeResumeThread(
  state: Pick<SessionState, 'id' | 'mode' | 'openCodeConfig' | 'codexConfig' | 'resumeSessionId'>
): string | undefined {
  return nativeCodexThread(state) ?? nativeOpenCodeThread(state);
}

/** Codex owns its rollout UUID; a Reverie session id is never a Codex resume target. */
export function nativeCodexThread(state: Pick<SessionState, 'id' | 'mode' | 'codexConfig' | 'resumeSessionId'>): string | undefined {
  const profile = nativeThreadProfile(state.mode);
  return profile?.kind === 'nested-resume' ? profile.read(state) : undefined;
}
