import type { TerminalInputService } from '../terminal-input-service.js';
/**
 * @fileoverview Session port — capabilities for session lifecycle management.
 * Route modules that manage sessions depend on this port.
 */

import type { Session } from '../../session.js';
import type { SessionState } from '../../types.js';
import type { TabLayout } from '../../tab-layout.js';
import type { SessionPlacementHint } from '../../tab-layout-service.js';
import type { DeletionEndpoint, DeletionInput, DetachedSessionRetirement, LiveSessionMap, LiveSessionVacancy, NativeDeletionTicket, NativeSavedDeletion } from '../../rust-front/live-session-map.js';
import type { SessionCapacityScope } from '../../session-capacity.js';
import type { NativeRestoreTarget } from '../../owner-auth/native-module.js';

export interface PersistedSessionRestore {
  beforeSpawn(): Promise<void>;
  afterSpawn(): void;
}

export interface SessionRestoreOptions {
  /** Throw if the original session or its authority changed. */
  assertCurrent?: () => void;
  /** A surviving pane already owns its saved history and pending resume. */
  target?: NativeRestoreTarget;
}

export interface PublishedSession {
  layout: TabLayout;
  /** Rust's proof of the registration that this publication installed. */
  current(): boolean;
}

export type LiveSessionDeletion = (admitted?: () => boolean) => Promise<boolean>;

export interface SessionPort {
  readonly sessionReads: import('../../rust-front/session-reads.js').SessionReads;
  readonly selectSessionSetting: LiveSessionMap['selectSetting'];
  readonly terminalInput: TerminalInputService;
  readonly sessions: ReadonlyMap<string, Session>;
  captureSessionRegistration(session: Session): () => boolean;
  claimSessionVacancy(sessionId: string): LiveSessionVacancy | undefined;
  /**
   * Register a created session with the owner's tab layout. `placement.tabGroupId`
   * puts it at the end of that group in the same layout write (ignored when the
   * group is not in the owner's layout). Returns the committed layout and
   * the original registration's proof.
   */
  addSession(
    session: Session, placement?: SessionPlacementHint, admitted?: () => boolean, vacancy?: LiveSessionVacancy,
    capacity?: SessionCapacityScope,
  ): Promise<PublishedSession>;
  /** Expected candidate is process-local identity, never a wire cleanup grant. */
  cleanupSession(
    sessionId: string,
    killMux?: boolean,
    reason?: string,
    expected?: { session: Session; owner: string | undefined }
  ): Promise<void>;
  reviewSessionDeletion(endpoint: DeletionEndpoint, input: DeletionInput): ReturnType<LiveSessionMap['reviewDeletion']>;
  captureSessionDeletion(session: Session, intent: NativeDeletionTicket | 'replace-employee'): LiveSessionDeletion;
  retireDetachedSession(ticket: NativeSavedDeletion): DetachedSessionRetirement;
  setupSessionListeners(session: Session): Promise<void>;
  persistSessionState(session: Session): void;
  persistSessionStateNow(session: Session): void;
  /**
   * Apply one saved snapshot. Prepare process settings before listener setup
   * and apply saved history after startup succeeds.
   */
  preparePersistedSessionRestore(
    session: Session,
    saved: SessionState,
    options?: SessionRestoreOptions
  ): PersistedSessionRestore;
  /**
   * Undo a session that was registered but never got a working pane: the map
   * entry, its tab-layout slot, and any pane the launch created before throwing.
   * By default it keeps the saved record for retry. A requested snapshot is
   * stored under the original cleanup claim. Lifetime token totals and
   * workspace files stay intact.
   */
  discardPartiallyBuiltSession(sessionId: string, snapshot?: 'current' | 'stopped'): Promise<void>;
  /**
   * Forget the office-side viewer of a boxed laptop whose own container the
   * Engine positively reports absent (the owner's laptop rebuild). Tears down
   * only this office's terminal client and local pane; like
   * {@link discardPartiallyBuiltSession} it keeps the persisted record.
   */
  discardAbsentLaptopView?(
    sessionId: string,
    containerAbsent: (containerId: string) => Promise<boolean>
  ): Promise<void>;
  /** Genuine native stopped-source/current-target proof only. Retires an
   * already exited viewer, preserving saved history and the running target. */
  retireDockerPlanSource?(proof: unknown): Promise<void>;
  getSessionStateWithRespawn(session: Session): unknown;
}
