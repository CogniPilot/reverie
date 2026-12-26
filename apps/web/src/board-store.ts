import { resolve } from 'node:path';
import { emptyBoard, type AssignmentCard, type BoardState, type Issue } from './board-types.js';
import { nativeOffice, type NativeBoardIssues, type NativeBoardRevision } from './owner-auth/native-module.js';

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

/** How often an update is tried again on the Board another writer published in the meantime. */
const MAX_ATTEMPTS = 8;
/** How often the store looks for another writer's Board when nothing reads it (`watch`). */
const WATCH_MS = 1000;

/**
 * The console's view of `board.json`, which the Rust Office also writes. Every writer replaces the file under the
 * native store's lock, so the parsed Board kept here is only the reading of one file: before each read and each
 * update the store asks the native revision whether that file is still the Board (one stat) and reads the new one
 * when it is not. A change found that way, like a change saved here, runs the `onChange` listeners.
 */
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
    this.refresh();
    return this.unreadable;
  }

  /** The revision of the committed board: it moves on every saved write. */
  get rev(): number {
    return this.current().rev;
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
      return this.install(await nativeOffice().officeLoadBoard(resolve(this.file)));
    } catch (error) {
      this.unreadable = true;
      this.version = undefined;
      throw error;
    }
  }

  /** Take a freshly loaded revision as the Board, and tell the listeners when it is another revision. */
  private install(version: NativeBoardRevision): NativeBoardRevision {
    const view = version.takeLoadedView();
    return this.adopt(version, view == null ? emptyBoard() : JSON.parse(view) as BoardState);
  }

  private adopt(version: NativeBoardRevision, state: BoardState): NativeBoardRevision {
    // The first load announces nothing: there was no Board before it to differ from.
    const changed = (this.version !== undefined || this.unreadable) && state.rev !== this.state.rev;
    this.state = state;
    this.version = version;
    this.unreadable = false;
    if (changed) {
      for (const listener of this.listeners) {
        try { listener(state.rev); } catch { /* saved; a listener's reader catches up on its next read */ }
      }
    }
    return version;
  }

  /**
   * Read the Board again when another writer has replaced the file since this copy was read. Returns whether it
   * was read again. A file that cannot be read holds the store, as a failed load does.
   */
  refresh(): boolean {
    if (!this.version || this.version.current()) return false;
    try {
      this.install(nativeOffice().officeLoadBoardNow(resolve(this.file)));
      return true;
    } catch {
      this.unreadable = true;
      this.version = undefined;
      this.reloadRequired?.();
      return false;
    }
  }

  /**
   * Look for another writer's Board every second, so its listeners run (and open pages are told) soon after the
   * Rust Office saves a change, even while nothing here reads the Board. Returns the function that stops it.
   */
  watch(everyMs = WATCH_MS): () => void {
    const timer = setInterval(() => this.refresh(), everyMs);
    timer.unref();
    return () => clearInterval(timer);
  }

  private current(): BoardState {
    this.refresh();
    return this.state;
  }

  snapshot(): BoardState {
    return structuredClone(this.current());
  }

  /**
   * The committed board itself, for a reader that only projects or serializes it (GET /api/board), so a read does not
   * copy every card. A write never edits it: `update` mutates a copy and then replaces it, so a reference taken here
   * stays one consistent revision. The caller must not change it; take `snapshot()` to edit.
   */
  committed(): Readonly<BoardState> {
    return this.current();
  }

  /** Read one committed issue without copying unrelated cards, decisions or history. */
  issue(id: string): Issue | undefined {
    const wire = this.committedIssues().issue(id);
    return wire == null ? undefined : JSON.parse(wire) as Issue;
  }

  committedIssues(state = this.current()): NativeBoardIssues {
    if (this.issueSnapshot?.state !== state) {
      const { rev, issues, milestones } = state;
      this.issueSnapshot = { state, issues: nativeOffice().OfficeBoardIssues.open(JSON.stringify({ rev, issues, milestones })) };
    }
    return this.issueSnapshot.issues;
  }

  openAssignments(employeeId: string): AssignmentCard[] {
    return JSON.parse(this.committedIssues().openAssignments(employeeId)) as AssignmentCard[];
  }

  resumeAssignment(employeeId: string): BoardResumeAssignment {
    return JSON.parse(this.committedIssues().resumeAssignment(employeeId)) as BoardResumeAssignment;
  }

  /**
   * Change the Board now on disk. `mutate` and `beforeSave` run on a copy of that Board; when another writer
   * publishes before this change is saved, nothing is written and both run again on the Board that writer left,
   * so neither writer undoes the other. A change that named `ifRev` is then refused as any stale revision is.
   */
  update<T>(
    options: { ifRev?: number; beforeSave?: (next: BoardState) => Promise<void> },
    mutate: (state: BoardState) => T
  ): Promise<{ rev: number; result: T }> {
    return this.serialized(async () => {
      for (let attempt = 1; ; attempt++) {
        this.refresh();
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
        let published: NativeBoardRevision;
        try {
          published = await draft.publish();
        } catch (error) {
          if (!this.replaced(error) || !await this.reloaded()) throw this.publicationError(error);
          if (attempt < MAX_ATTEMPTS) continue;
          throw new BoardError('The Board changed on disk. Reload the Board before trying again.', 409);
        }
        this.adopt(published, JSON.parse(wire) as BoardState);
        return { rev: revision, result: structuredClone(result) };
      }
    });
  }

  /** Another writer published first: this change was not written. */
  private replaced(error: unknown): boolean {
    return error instanceof Error && error.message === 'STORE_CHANGED';
  }

  private async reloaded(): Promise<boolean> {
    try {
      await this.load();
      return true;
    } catch {
      return false;
    }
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
