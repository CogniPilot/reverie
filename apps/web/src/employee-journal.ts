/**
 * @fileoverview Per-employee journal: bounded, source-linked entries keyed to the employee id, not
 * the session or runtime, so a backend change keeps them. The server checks the words an entry cites
 * (each quote is an exact substring of a message the employee can read); the entry's interpretation
 * stays the agent's own account and is never reported as verified. Entries are data, never
 * instructions or grants. Nothing is edited in place: a correction supersedes earlier entries.
 */
import {
  nativeOffice,
  type NativeEmployeeCaller,
  type NativeEmployeeJournal,
  type NativeJournalReply,
  type NativeJournalRequest,
} from './owner-auth/native-module.js';

export const JOURNAL_TEXT_BYTES = 1024;
/** Accepted saves per employee per rolling hour, and recorded attempts (accepted or refused). */
export const JOURNAL_SAVES_PER_HOUR = 30;
export const JOURNAL_ATTEMPTS_PER_HOUR = 120;
export const JOURNAL_INTERPRETATION = "the agent's own account, not verified";
/** Project entries reach every employee, so each employee's project writes are capped per day. */
export const JOURNAL_PROJECT_SAVES_PER_DAY = 20;
/**
 * Importing the old per-instance memory store: at most this many imported entries per employee from before their first
 * import, and this many per call. Anything older stores hold written after that first import counts like a save.
 */
export const JOURNAL_IMPORT_MAX = 2000;
export const JOURNAL_IMPORT_BATCH = 50;
/** The old store's kinds and the journal tag each becomes; dreams are hypotheses and are never imported. */
export const JOURNAL_IMPORT_KINDS = { reflection: 'lesson', episode: 'personal-reflection', belief: 'identity' } as const;
/** One recall returns at most this many entries and, past the first, this many bytes of entry JSON. */
export const RECALL_MAX_ENTRIES = 2;
export const RECALL_MAX_BYTES = 8 * 1024;
/** Outcomes listed on one entry view; `outcomesTotal` counts the rest. */
export const JOURNAL_OUTCOMES_SHOWN = 3;

export class EmployeeJournalError extends Error {
  constructor(readonly status: 400 | 403 | 404 | 409 | 429 | 503, message: string, readonly code = 'JOURNAL_REFUSED', readonly gates?: JournalGate[]) {
    super(message);
  }
}

/** A chat message and words quoted from it: the server checks the quote. */
export interface JournalChatSource { roomId: string; id: string; quote: string }
/** Anything else (a commit, a report, a URL): kept as given and always shown as unverified, never as a checked quote. */
export interface JournalRefSource { ref: string }
export type JournalSource = JournalChatSource | JournalRefSource;
export interface JournalAnnotations {
  topics?: string[]; importance?: string; provenance?: string; supersedes?: number[]; related?: number[]; reason?: string;
  /** On a promise: when it is due, canonical UTC. A past time is allowed (a promise remembered after its deadline). */
  due?: string;
  /** This entry records how an earlier promise or decision turned out (see JOURNAL_OUTCOME_STATUSES). */
  outcomeOf?: { entry: number; status: JournalOutcomeStatus };
}
/** `done` and `dropped` close a promise; `result` only records how a decision or promise turned out. */
export const JOURNAL_OUTCOME_STATUSES = ['done', 'dropped', 'result'] as const;
export type JournalOutcomeStatus = (typeof JOURNAL_OUTCOME_STATUSES)[number];
export interface JournalOutcomeRef { entryId: number; status: JournalOutcomeStatus; committedAt: string }
/**
 * A promise's or decision's outcomes as one view sees them. `stateScope` says whether that is the whole journal or only
 * the entries of a room-filtered view. At most JOURNAL_OUTCOMES_SHOWN outcomes, the effective close first.
 */
export interface JournalOutcomeState {
  state?: 'open' | 'done' | 'dropped'; overdue?: true; stateScope: 'journal' | 'room';
  outcomes: JournalOutcomeRef[]; outcomesTotal: number; outcomesTruncated: boolean;
}
/** An open promise for the brief, soonest due first. */
export interface JournalOpenPromise { entryId: number; committedAt: string; text: string; due?: string; overdue: boolean }
export interface JournalDraft { text: string; tags: string[]; sources: JournalSource[]; annotations?: JournalAnnotations }
/** The part of a chat message the gates read; `fromSelf` is true when this employee wrote it. */
export interface JournalMessage { id: string; roomId: string; at: number; text: string; fromSelf: boolean }
/** Current visibility for the calling session; undefined when the message is missing, deleted or not readable. */
export type ReadVisibleMessage = (roomId: string, messageId: string) => JournalMessage | undefined;
export type JournalGateName = 'fields' | 'turn_readable' | 'read_only' | 'reason' | 'source_window' | 'source_quote' | 'links' | 'commit';
export interface JournalGate { gate: JournalGateName; outcome: 'pass' | 'fail' | 'not_evaluated'; detail?: string }
export type JournalSourceCheck = JournalSource & { status: 'checked' | 'unverified'; detail: string; quoteWithheld?: true };
export interface JournalEntryView {
  entryId: number; turnId: string; roomId: string; committedAt: string; text: string; tags: string[];
  annotations?: JournalAnnotations; supersededBy: number[]; sources: JournalSourceCheck[]; interpretation: string;
  /** Set on a project entry, with the employee who wrote it. */
  project?: string; authorEmployeeId?: string;
  /** Set on an entry imported from the old memory store: where it lived and when it was written there. */
  imported?: { scope: string; legacyId: number; createdAt: string; kind: string };
  /** Set on a private promise or decision: its derived state and outcomes. */
  outcome?: JournalOutcomeState;
}
/** One old-store memory as the caller's own CLI read it: where it lived, its id and time there, and its (bounded) text. */
export interface JournalImportItem { scope: string; legacyId: number; createdAt: number; kind: keyof typeof JOURNAL_IMPORT_KINDS; importance: 'important' | 'keystone'; text: string }
export interface JournalImportOutcome { legacyId: number; scope: string; status: 'imported' | 'duplicate' | 'refused'; entryId?: number; reason?: string }
export interface JournalBriefEntry { entryId: number; committedAt: string; tags: string[]; text: string; importance?: string; open?: true }
export interface JournalHeader { entryId: number; committedAt: string; roomId: string; tags: string[]; topics: string[]; importance?: string; superseded: boolean; project?: string; authorEmployeeId?: string;
  /** A promise's state as this page sees it; `stateScope` "room" when the page is room-filtered. */
  state?: 'open' | 'done' | 'dropped'; stateScope?: 'journal' | 'room'; overdue?: true }

const ID = /^[A-Za-z0-9][A-Za-z0-9_-]{0,99}$/;
export const journalId = (value: unknown): value is string => typeof value === 'string' && ID.test(value);
/** The same project ids reverie-memory and the Board's project tags use. */
const PROJECT = /^[a-z0-9][a-z0-9_-]{0,63}$/;
export const journalProject = (value: unknown): value is string => typeof value === 'string' && PROJECT.test(value);
const invalid = (message: string) => new EmployeeJournalError(400, message, 'JOURNAL_INVALID');
/**
 * A promise's due time as stored: exactly what Date#toISOString prints, so offsets, a missing Z and impossible dates
 * (Feb 30) are refused, within the product range of years 2000 to 2100. A past time is allowed.
 */
export const isJournalDue = (value: unknown): value is string => typeof value === 'string' && value.length === 24 &&
  !Number.isNaN(Date.parse(value)) && new Date(value).toISOString() === value && value >= '2000-' && value < '2101-';
/** What the CLI sends for a typed due time: an explicit Z or offset is required, and the result must pass isJournalDue. */
export function normalizeJournalDue(input: string): string | undefined {
  const match = /^(\d{4})-(\d{2})-(\d{2})T(\d{2}):(\d{2})(?::(\d{2})(?:\.\d{1,3})?)?(Z|[+-]\d{2}:\d{2})$/.exec(input.trim());
  if (!match) return undefined;
  const date = new Date(input.trim());
  if (Number.isNaN(date.getTime())) return undefined;
  // The calendar fields must survive the parse in their own offset, so 2026-02-30 is not silently March 2.
  const offset = match[7] === 'Z' ? 0 : (match[7]!.startsWith('-') ? -1 : 1) * (Number(match[7]!.slice(1, 3)) * 60 + Number(match[7]!.slice(4, 6)));
  const local = new Date(date.getTime() + offset * 60_000);
  if (local.getUTCFullYear() !== Number(match[1]) || local.getUTCMonth() + 1 !== Number(match[2]) || local.getUTCDate() !== Number(match[3])
      || local.getUTCHours() !== Number(match[4]) || local.getUTCMinutes() !== Number(match[5])) return undefined;
  const due = date.toISOString();
  return isJournalDue(due) ? due : undefined;
}

export function validateDraft(value: unknown): JournalDraft {
  const wire = JSON.stringify(value) ?? 'null';
  const error = nativeOffice().officeJournalDraft(wire);
  if (error) throw invalid(error);
  return JSON.parse(wire) as JournalDraft;
}
/** Private (the saver's own) unless it names a project; a project entry is readable by every employee of the owner. */
export interface JournalSaveInput { roomId: string; turnId: string; draft: unknown; project?: string }
/** One current (not superseded) entry chosen for an employee's brief: its own account, never re-checked here. */
export interface JournalHighlight { entryId: number; committedAt: string; importance?: string; text: string }
export interface JournalSaveResult { status: 'committed'; entryId: number; turnId: string; replayed: boolean; payloadSha256: string; gates: JournalGate[]; sources: JournalSourceCheck[] }

interface Scope { owner: string; employeeId: string; roomId?: string; project?: string }
type ReadQuery =
  | { kind: 'recall'; query: string }
  | { kind: 'map'; query?: string; before?: number }
  | { kind: 'ownerPage'; before?: number }
  | { kind: 'receipt'; turnId: string }
  | { kind: 'brief' | 'highlights'; limit: number };
interface JournalReceipt {
  turnId: string;
  status: 'committed' | 'not_found';
  entry?: { entryId: number; turnId: string; roomId: string; committedAt: string; payloadSha256: string;
    payload: { draft: JournalDraft; imported?: JournalEntryView['imported'] } };
  attempts: { at: string; outcome: string; gates: JournalGate[]; entryId?: number }[];
  previous?: { entryId: number; payloadSha256: string }[];
  evidence: string;
}
interface JournalBrief { total: number; entries: JournalBriefEntry[]; open: JournalOpenPromise[]; openTotal: number }
type Refusal = { status: EmployeeJournalError['status']; message: string; code: string; gates?: JournalGate[] };

function decodeResult<T>(encoded: string): T {
  const result = JSON.parse(encoded) as T | Refusal;
  const refusal = result as Refusal;
  if (typeof refusal.status === 'number') {
    throw new EmployeeJournalError(refusal.status, refusal.message, refusal.code, refusal.gates);
  }
  return result as T;
}

function observation(read?: ReadVisibleMessage) {
  return (target: string): string | undefined => {
    if (!read) return undefined;
    const [room, id] = JSON.parse(target) as [string, string];
    const message = read(room, id);
    return message === undefined ? undefined : JSON.stringify(message);
  };
}

export class EmployeeJournalStore {
  private constructor(private readonly db: NativeEmployeeJournal, private readonly now: () => number) {}

  static open(file: string, now: () => number = Date.now): EmployeeJournalStore {
    return new EmployeeJournalStore(nativeOffice().OfficeEmployeeJournal.open(file), now);
  }

  close(): void { this.db.close(); }

  agent(caller: NativeEmployeeCaller, request: NativeJournalRequest, read: (room: string, id: string) => unknown): NativeJournalReply {
    return this.db.agent(caller, request, this.now(), target => {
      const [room, id] = JSON.parse(target) as [string, string];
      return JSON.stringify(read(room, id));
    });
  }

  agentBrief(caller: NativeEmployeeCaller, request: NativeJournalRequest, name: string, resume: () => unknown): NativeJournalReply {
    return this.db.agentBrief(caller, request, name, this.now(), Date.now(), () => JSON.stringify(resume()));
  }

  private read<T>(scope: Scope, query: ReadQuery, read?: ReadVisibleMessage): T {
    return decodeResult(this.db.read(JSON.stringify({ scope, now: this.now(), ...query }), observation(read)));
  }

  importLegacy(owner: string, employeeId: string, items: unknown): { results: JournalImportOutcome[] } {
    return decodeResult(this.db.importLegacy(JSON.stringify({ owner, employeeId, now: this.now(), items: items ?? null })));
  }

  save(owner: string, employeeId: string, input: JournalSaveInput, read: ReadVisibleMessage): JournalSaveResult {
    const { roomId, turnId, project, draft } = input;
    const encoded = JSON.stringify({ owner, employeeId, roomId, turnId, project, now: this.now(), draft: draft ?? null });
    return decodeResult(this.db.save(encoded, observation(read)));
  }

  recall(owner: string, employeeId: string, query: string, read: ReadVisibleMessage, roomId?: string, project?: string): JournalEntryView[] {
    return this.read({ owner, employeeId, roomId, project }, { kind: 'recall', query }, read);
  }

  highlights(owner: string, employeeId: string, limit = 5): JournalHighlight[] {
    return this.read({ owner, employeeId }, { kind: 'highlights', limit });
  }

  map(owner: string, employeeId: string, { query, before, roomId, project }: { query?: string; before?: number; roomId?: string; project?: string } = {}):
    { entries: JournalHeader[]; more: boolean } {
    return this.read({ owner, employeeId, roomId, project }, { kind: 'map', query, before });
  }

  receipt(owner: string, employeeId: string, turnId: string): JournalReceipt {
    return this.read({ owner, employeeId }, { kind: 'receipt', turnId });
  }

  brief(owner: string, employeeId: string, limit = 8): JournalBrief {
    return this.read({ owner, employeeId }, { kind: 'brief', limit });
  }

  ownerPage(owner: string, employeeId: string, before?: number): { entries: JournalEntryView[]; more: boolean } {
    return this.read({ owner, employeeId }, { kind: 'ownerPage', before });
  }
}
