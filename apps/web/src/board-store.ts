import { resolve } from 'node:path';
import { emptyBoard, type AssignmentCard, type BoardState, type BoardView, type Issue } from './board-types.js';
import { nativeOffice, type NativeBoardIssues, type NativeBoardRevision } from './owner-auth/native-module.js';

interface BoardProjection {
  stateKey: string;
  ownerIds: Record<string, string>;
  pace: BoardView['pace'];
  assignments: Record<string, { activeCards: string[]; waiting: number; deferred: number; next?: string }>;
}

interface BoardResumeAssignment {
  activeCard: AssignmentCard | null;
  lastRecordedCompletion: { id: string; at: number } | null;
}

export class BoardError extends Error {
  constructor(
    message: string,
    readonly status: number
  ) {
    super(message);
  }
}

/** Serializes the installed Board's authorization and audit around the native store. */
export class BoardStore {
  private state: BoardState = emptyBoard();
  private version?: NativeBoardRevision;
  private chain: Promise<unknown> = Promise.resolve();
  private listeners: Array<(rev: number) => void> = [];
  /** Set while the board file could not be read: nothing is written over it (held-store.ts loads it again). */
  private unreadable = false;
  private reloadRequired?: () => void;
  private issueSnapshot?: { state: BoardState; issues: NativeBoardIssues };
  constructor(readonly file: string) {}

  /** The board file could not be read: what `committed()` holds says nothing about what the file holds. */
  get held(): boolean {
    return this.unreadable;
  }

  /** The revision of the committed board: it moves on every saved write. */
  get rev(): number {
    return this.state.rev;
  }

  /** Call `listener` after every committed write, whoever made it. A listener that throws never undoes the write. */
  onChange(listener: (rev: number) => void): void {
    this.listeners.push(listener);
  }

  onReloadRequired(reload: () => void): void {
    this.reloadRequired = reload;
  }

  init(): Promise<void> {
    return this.serialized(async () => { await this.load(); });
  }

  private async load(): Promise<NativeBoardRevision> {
    try {
      const version = await nativeOffice().officeLoadBoard(resolve(this.file));
      const view = version.takeLoadedView();
      this.state = view == null ? emptyBoard() : JSON.parse(view) as BoardState;
      this.version = version;
      this.unreadable = false;
      return version;
    } catch (error) {
      this.unreadable = true;
      this.version = undefined;
      throw error;
    }
  }

  snapshot(): BoardState {
    return structuredClone(this.state);
  }

  /**
   * The committed board itself, for a reader that only projects or serializes it (GET /api/board), so a read does not
   * copy every card. A write never edits it: `update` mutates a copy and then replaces it, so a reference taken here
   * stays one consistent revision. The caller must not change it; take `snapshot()` to edit.
   */
  committed(): Readonly<BoardState> {
    return this.state;
  }

  /** Read one committed issue without copying unrelated cards, decisions or history. */
  issue(id: string): Issue | undefined {
    const wire = this.committedIssues().issue(id);
    return wire == null ? undefined : JSON.parse(wire) as Issue;
  }

  committedIssues(state = this.state): NativeBoardIssues {
    if (this.issueSnapshot?.state !== state) {
      const { rev, issues, milestones } = state;
      this.issueSnapshot = { state, issues: nativeOffice().OfficeBoardIssues.open(JSON.stringify({ rev, issues, milestones })) };
    }
    return this.issueSnapshot.issues;
  }

  projection(state: Readonly<BoardState>, roster: string, now: number): BoardProjection {
    return JSON.parse(this.committedIssues(state).projection(roster, now)) as BoardProjection;
  }

  openAssignments(employeeId: string): AssignmentCard[] {
    return JSON.parse(this.committedIssues().openAssignments(employeeId)) as AssignmentCard[];
  }

  resumeAssignment(employeeId: string): BoardResumeAssignment {
    return JSON.parse(this.committedIssues().resumeAssignment(employeeId)) as BoardResumeAssignment;
  }

  update<T>(
    options: { ifRev?: number; beforeSave?: (next: BoardState) => Promise<void> },
    mutate: (state: BoardState) => T
  ): Promise<{ rev: number; result: T }> {
    return this.serialized(async () => {
      if (this.unreadable) throw new BoardError('The board file could not be read; nothing is written over it until it loads', 503);
      const version = this.version ?? await this.load();
      const { revision, error } = version.next(options.ifRev);
      if (revision === undefined) throw new BoardError(error ?? 'The Board revision is unavailable', 409);
      const next = structuredClone(this.state);
      const result = mutate(next);
      next.rev = revision;
      const wire = JSON.stringify(next);
      const draft = await version.prepare(wire);
      const problem = draft.problem();
      if (problem) throw new BoardError(problem.message, problem.status);
      await options.beforeSave?.(next);
      try {
        this.version = await draft.publish();
      } catch (error) {
        throw this.publicationError(error);
      }
      this.state = JSON.parse(wire) as BoardState;
      for (const listener of this.listeners) {
        try { listener(revision); } catch { /* saved; a listener's reader catches up on its next read */ }
      }
      return { rev: revision, result: structuredClone(result) };
    });
  }

  private publicationError(error: unknown): unknown {
    const code = error instanceof Error ? error.message : undefined;
    if (code !== 'STORE_CHANGED' && code !== 'STORE_DIRECTORY_REBOUND' && code !== 'COMMIT_OUTCOME_UNCERTAIN_RETAIN_EVIDENCE')
      return error;
    this.unreadable = true;
    this.version = undefined;
    this.reloadRequired?.();
    return code === 'COMMIT_OUTCOME_UNCERTAIN_RETAIN_EVIDENCE'
      ? new BoardError('The Board save could not be confirmed. Reload the Board before trying again.', 503)
      : new BoardError('The Board changed on disk. Reload the Board before trying again.', 409);
  }

  private serialized<T>(work: () => Promise<T>): Promise<T> {
    const run = this.chain.then(work);
    this.chain = run.catch(() => {});
    return run;
  }
}
