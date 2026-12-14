import fs from 'node:fs/promises';
import { writeCompanyStateFile } from './company-store.js';
import { BoardStateSchema, emptyBoard, type BoardState, type Issue } from './board-types.js';
import { nativeOffice, type NativeBoardIssues } from './owner-auth/native-module.js';

export class BoardError extends Error {
  constructor(
    message: string,
    readonly status: number
  ) {
    super(message);
  }
}

/**
 * The board file (one per server). Writes go through one chain: copy, mutate, validate, run `beforeSave` (the audit
 * line), then commit atomically. Anything that throws leaves the board as it was.
 */
export class BoardStore {
  private state: BoardState = emptyBoard();
  private chain: Promise<unknown> = Promise.resolve();
  private listeners: Array<(rev: number) => void> = [];
  /** Set while the board file could not be read: nothing is written over it (held-store.ts loads it again). */
  private unreadable = false;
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

  async init(): Promise<void> {
    try {
      this.state = BoardStateSchema.parse(JSON.parse(await fs.readFile(this.file, 'utf8')));
    } catch (error) {
      if ((error as NodeJS.ErrnoException).code !== 'ENOENT') {
        this.unreadable = true;
        throw error;
      }
    }
    this.unreadable = false;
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
      const { rev, issues } = state;
      this.issueSnapshot = { state, issues: nativeOffice().OfficeBoardIssues.open(JSON.stringify({ rev, issues })) };
    }
    return this.issueSnapshot.issues;
  }

  update<T>(
    options: { ifRev?: number; beforeSave?: (next: BoardState) => Promise<void> },
    mutate: (state: BoardState) => T
  ): Promise<{ rev: number; result: T }> {
    const run = this.chain.then(async () => {
      if (this.unreadable) throw new BoardError('The board file could not be read; nothing is written over it until it loads', 503);
      if (options.ifRev !== undefined && options.ifRev !== this.state.rev) {
        throw new BoardError(`The board changed (rev ${this.state.rev}, you sent ${options.ifRev}); reload and try again`, 409);
      }
      const next = structuredClone(this.state);
      const result = mutate(next);
      next.rev = this.state.rev + 1;
      const checked = BoardStateSchema.safeParse(next);
      if (!checked.success) {
        const issue = checked.error.issues[0];
        // A full list is refused, never trimmed to make room.
        const full = issue?.code === 'too_big';
        throw new BoardError(full ? `The board is full at ${issue.path.join('.')}; nothing was written` : `Invalid board change: ${issue?.path.join('.')}: ${issue?.message}`, full ? 409 : 400);
      }
      await options.beforeSave?.(next);
      await writeCompanyStateFile(this.file, JSON.stringify(next));
      this.state = next;
      for (const listener of this.listeners) {
        try { listener(next.rev); } catch { /* saved; a listener's reader catches up on its next read */ }
      }
      return { rev: next.rev, result: structuredClone(result) };
    });
    this.chain = run.catch(() => {});
    return run;
  }
}
