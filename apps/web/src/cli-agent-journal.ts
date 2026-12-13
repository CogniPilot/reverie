/**
 * @fileoverview `reverie agent journal`: the caller's own source-linked journal on the office server,
 * keyed to its employee id so it survives a backend change. The server derives the employee from the
 * session, applies the turn gates and checks every cited quote; this client only formats.
 */
import { MEMORY_BRIEF_MAX, MEMORY_BRIEF_UNREADABLE } from './memory-brief.js';
import type { Command } from 'commander';
import { resolveChatRoom, type AgentDeps, type AgentVerbOptions } from './cli-agent.js';
import { AGENT_EXIT } from './agent-exit-codes.js';
import { agentJournalImportLegacy, type ImportLegacyOptions } from './cli-agent-journal-import.js';
import { JOURNAL_INTERPRETATION, JOURNAL_OUTCOME_STATUSES, JOURNAL_PROJECT_SAVES_PER_DAY, normalizeJournalDue, type JournalEntryView, type JournalGate,
  type JournalHeader } from './employee-journal.js';

const bounds = { maxBytes: 256 * 1024, deadlineMs: 10_000 };
const repeat = (value: string, all: string[] = []) => [...all, value];
const repeatId = (value: string, all: number[] = []) => [...all, Number(value)];

/** "10 h ago": a coarse elapsed time beside the exact UTC stamp, never instead of it. */
export function elapsed(at: string, now: number): string {
  const minutes = Math.floor((now - Date.parse(at)) / 60_000);
  if (!Number.isFinite(minutes) || minutes < 0) return 'time unknown';
  if (minutes < 1) return 'just now';
  if (minutes < 60) return `${minutes} min ago`;
  if (minutes < 48 * 60) return `${Math.floor(minutes / 60)} h ago`;
  return `${Math.floor(minutes / 1440)} d ago`;
}

const ROOM_ID = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;

/**
 * The room id for `--room`, which, as in every chat verb, may be a room name or an 8+ character id prefix. The journal
 * routes take exact ids only, so a name used to be refused as an unreadable turn. A full id, or a value that matches no
 * visible room (an archived one, say), is passed through for the server to judge. Only the commands people type resolve
 * names; callers that already hold the exact room id (the MCP memory tools) call the journal functions directly.
 */
export async function journalRoom(deps: AgentDeps, room: string): Promise<string>;
export async function journalRoom(deps: AgentDeps, room: string | undefined): Promise<string | undefined>;
export async function journalRoom(deps: AgentDeps, room: string | undefined): Promise<string | undefined> {
  if (!room || ROOM_ID.test(room)) return room;
  try {
    const found = await resolveChatRoom(deps, room);
    return 'room' in found ? found.room.id : room;
  } catch {
    return room;
  }
}

function refused(deps: AgentDeps, error: string, gates?: JournalGate[]): number {
  if (deps.json) deps.io.out(JSON.stringify({ success: false, error, ...(gates ? { gates } : {}) }));
  else deps.io.err(gates ? `${error}\n${gateLines(gates)}` : error);
  return AGENT_EXIT.refused;
}
/** One actionable line per refusal code, so a refused save cannot be mistaken for a saved one. */
const SAVE_HINTS: Record<string, string> = {
  JOURNAL_NEEDS_REASON: 'add --reason "<why save now>"',
  JOURNAL_READ_ONLY: 'the turn asked for no writes, so nothing was saved',
  JOURNAL_TURN_SELF: 'cite as --turn a message from someone else, not your own',
  JOURNAL_TURN_UNREADABLE: 'check that -r is the room the --turn message is in',
  JOURNAL_SOURCE_WINDOW: 'cite only sources sent no later than the --turn message',
  JOURNAL_SOURCE_QUOTE: 'each --quote must be exact words from its --source',
  JOURNAL_RATE_LIMITED: 'too many attempts this hour; try later',
  JOURNAL_TURN_CONFLICT: 'check journal receipt <turn-id>. Retry identically or correct the current entry with --supersedes <entry-id>',
};

function saveRefused(deps: AgentDeps, error: string, code: string | undefined, gates?: JournalGate[]): number {
  const failed = gates?.find(gate => gate.outcome === 'fail')?.gate;
  const hint = code ? SAVE_HINTS[code] : undefined;
  if (deps.json) {
    deps.io.out(JSON.stringify({ success: false, saved: false, error, ...(code ? { code } : {}), ...(hint ? { hint } : {}), ...(gates ? { gates } : {}) }));
  } else {
    deps.io.err([`NOT SAVED: ${failed ?? 'refused'}: ${error}`, ...(hint ? [`hint: ${hint}`] : []), ...(gates ? [gateLines(gates)] : [])].join('\n'));
  }
  return AGENT_EXIT.refused;
}

const gateLines = (gates: JournalGate[]) => gates.map(gate => `  ${gate.gate}: ${gate.outcome}${gate.detail ? ` (${gate.detail})` : ''}`).join('\n');

async function call(deps: AgentDeps, method: 'GET' | 'POST', path: string, extra: { query?: Record<string, string | number | undefined>; body?: Record<string, unknown> }) {
  const response = await deps.request(deps.ctx, { method, path, ...extra, bounds });
  const envelope = response.json as { success?: boolean; data?: unknown; error?: string; errorCode?: string; gates?: JournalGate[] } | undefined;
  return { ok: response.status === 200 && envelope?.success === true, data: envelope?.data, error: envelope?.error ?? `journal request failed (${response.status})`,
    status: response.status, code: envelope?.errorCode, gates: envelope?.gates };
}

function entryText(entry: JournalEntryView, now: number): string {
  const meta = [entry.annotations?.topics?.length ? `topics: ${entry.annotations.topics.join(', ')}` : '',
    entry.annotations?.importance ? `importance: ${entry.annotations.importance}` : '',
    entry.annotations?.provenance ? `provenance: ${entry.annotations.provenance}` : '',
    entry.project ? `project ${entry.project}, written by ${entry.authorEmployeeId}` : ''].filter(Boolean).join(' · ');
  const lines = [`#${entry.entryId} ${entry.committedAt} (${elapsed(entry.committedAt, now)}) [${entry.tags.join(', ')}]${meta ? ` ${meta}` : ''}`,
    `  ${entry.text}`,
    ...entry.sources.map(source => 'ref' in source ? `  reference: ${source.status} (${source.detail}) ${source.ref}`
      : `  source ${source.roomId}/${source.id}: ${source.status} (${source.detail})${source.quoteWithheld ? '' : ` "${source.quote}"`}`),
    `  interpretation: ${entry.interpretation ?? JOURNAL_INTERPRETATION}`];
  if (entry.supersededBy.length) lines.push(`  superseded by ${entry.supersededBy.map(id => `#${id}`).join(', ')}`);
  const outcome = entry.outcome;
  if (outcome?.state) lines.push(`  state: ${outcome.state}${entry.annotations?.due ? `, due ${entry.annotations.due}` : ''}${outcome.overdue ? ' (overdue)' : ''}`
    + (outcome.stateScope === 'room' ? ' (from this room\'s entries only)' : ''));
  for (const ref of outcome?.outcomes ?? []) lines.push(`  outcome #${ref.entryId} ${ref.status} ${ref.committedAt}`);
  if (outcome?.outcomesTruncated) lines.push(`  +${outcome.outcomesTotal - outcome.outcomes.length} older outcomes`);
  return lines.join('\n');
}

export interface JournalSaveOptions {
  room: string; turn?: string; text: string; tag?: string[]; source?: string[]; quote?: string[];
  topic?: string[]; importance?: string; provenance?: string; supersedes?: number[]; related?: number[]; reason?: string;
  /** Save to a project every employee of the owner can read, instead of your own journal. */
  project?: string;
  /** Non-chat sources (a commit, report or URL); saved and always shown as unverified. */
  ref?: string[];
  /** On a promise: when it is due, with Z or an offset. */
  due?: string;
  /** This entry is the outcome of that earlier promise or decision, with --status. */
  outcomeOf?: string; status?: string;
}

export async function agentJournalSave(deps: AgentDeps, options: JournalSaveOptions): Promise<number> {
  const quotes = options.quote ?? []; const refs = options.ref ?? [];
  const ids = options.source ?? (options.turn && quotes.length === 1 ? [options.turn] : []);
  const turn = options.turn ?? (ids.length === 1 ? ids[0] : undefined);
  if (!turn) return refused(deps, 'Give --turn or cite a single --source as the turn.');
  if (ids.length !== quotes.length) return refused(deps, 'Each --source needs one --quote, in the same order.');
  if (!ids.length && !refs.length) return refused(deps, 'Give at least one --source with --quote, or a --ref.');
  const due = options.due === undefined ? undefined : normalizeJournalDue(options.due);
  if (options.due !== undefined && !due) return refused(deps, '--due needs a real date and time with Z or an offset, such as 2026-11-03T15:00-05:00 (years 2000-2100).');
  if ((options.outcomeOf === undefined) !== (options.status === undefined)) return refused(deps, '--outcome-of and --status go together.');
  const outcomeEntry = Number(options.outcomeOf);
  if (options.outcomeOf !== undefined && (!Number.isSafeInteger(outcomeEntry) || outcomeEntry < 1 || !(JOURNAL_OUTCOME_STATUSES as readonly string[]).includes(options.status!)))
    return refused(deps, '--outcome-of takes an entry id and --status done, dropped or result.');
  const annotations = {
    ...(options.topic?.length ? { topics: options.topic } : {}),
    ...(options.importance ? { importance: options.importance } : {}),
    ...(options.provenance ? { provenance: options.provenance } : {}),
    ...(options.supersedes?.length ? { supersedes: options.supersedes } : {}),
    ...(options.related?.length ? { related: options.related } : {}),
    ...(options.reason ? { reason: options.reason } : {}),
    ...(due ? { due } : {}),
    ...(options.outcomeOf !== undefined ? { outcomeOf: { entry: outcomeEntry, status: options.status } } : {}),
  };
  const draft = { text: options.text, tags: options.tag ?? [options.supersedes?.length ? 'correction' : 'lesson'],
    sources: [...ids.map((id, index) => ({ roomId: options.room, id, quote: quotes[index]! })), ...refs.map(ref => ({ ref }))],
    ...(Object.keys(annotations).length ? { annotations } : {}) };
  try {
    const result = await call(deps, 'POST', '/api/agent/journal/save', { body: { roomId: options.room, turnId: turn, draft,
      ...(options.project ? { project: options.project } : {}) } });
    if (!result.ok) return saveRefused(deps, result.error, result.code, result.gates);
    const data = result.data as { entryId: number; turnId: string; replayed: boolean; payloadSha256: string };
    if (deps.json) deps.io.out(JSON.stringify({ success: true, data }));
    else deps.io.out(`${data.replayed ? 'Already saved' : 'Saved'} entry #${data.entryId} for turn ${data.turnId} (sha256 ${data.payloadSha256}). Sources checked; interpretation is not verified.`);
    return AGENT_EXIT.ok;
  } catch {
    return refused(deps, `Journal save outcome unknown: it may or may not have been written, so it is unresolved. Check \`reverie agent journal receipt ${turn}\`; `
      + 'a not_found there does not prove the save failed. To retry, repeat the identical save, which replays; never a changed one.');
  }
}

export async function agentJournalRecall(deps: AgentDeps, words: string[], room?: string, project?: string): Promise<number> {
  try {
    const result = await call(deps, 'GET', '/api/agent/journal/recall', { query: { q: words.join(' '), roomId: room, project } });
    if (!result.ok) return refused(deps, result.error);
    const entries = (result.data as { entries: JournalEntryView[] }).entries;
    if (deps.json) deps.io.out(JSON.stringify({ success: true, data: { entries } }));
    else deps.io.out(entries.length ? entries.map(entry => entryText(entry, (deps.now ?? Date.now)())).join('\n') : 'No matching journal entries.');
    return AGENT_EXIT.ok;
  } catch { return refused(deps, 'Journal recall unavailable.'); }
}

export async function agentJournalMap(deps: AgentDeps, words: string[], options: { room?: string; before?: string; project?: string }): Promise<number> {
  try {
    const result = await call(deps, 'GET', '/api/agent/journal/map', { query: { q: words.length ? words.join(' ') : undefined, roomId: options.room, before: options.before, project: options.project } });
    if (!result.ok) return refused(deps, result.error);
    const data = result.data as { entries: JournalHeader[]; more: boolean };
    if (deps.json) { deps.io.out(JSON.stringify({ success: true, data })); return AGENT_EXIT.ok; }
    const now = (deps.now ?? Date.now)();
    const lines = data.entries.map(entry => `#${entry.entryId} ${entry.committedAt} (${elapsed(entry.committedAt, now)}) ${entry.tags.join(',')}` +
      `${entry.authorEmployeeId ? ` · by ${entry.authorEmployeeId}` : ''}` +
      `${entry.topics.length ? ` · ${entry.topics.join(', ')}` : ''}${entry.importance ? ` · ${entry.importance}` : ''}${entry.superseded ? ' [superseded]' : ''}`
      + `${entry.state ? ` [${entry.state}${entry.stateScope === 'room' ? ' in this room' : ''}]` : ''}${entry.overdue ? ' [overdue]' : ''}`);
    const last = data.entries.at(-1);
    if (data.more && last) lines.push(`more: older entries exist (--before ${last.entryId})`);
    deps.io.out(lines.length ? lines.join('\n') : 'No journal entries.');
    return AGENT_EXIT.ok;
  } catch { return refused(deps, 'Journal map unavailable.'); }
}

export async function agentJournalSource(deps: AgentDeps, room: string, messageId: string): Promise<number> {
  try {
    const result = await call(deps, 'GET', '/api/agent/journal/source', { query: { roomId: room, messageId } });
    if (!result.ok) return refused(deps, result.error);
    const data = result.data as { id: string; roomId: string; at: string; from: string; text: string; truncated: boolean };
    if (deps.json) deps.io.out(JSON.stringify({ success: true, data }));
    else deps.io.out(`${data.from} ${data.at} (${elapsed(data.at, (deps.now ?? Date.now)())}) ${data.roomId}/${data.id}\n${data.text}${data.truncated ? '\n[truncated]' : ''}`);
    return AGENT_EXIT.ok;
  } catch { return refused(deps, 'Source message unavailable.'); }
}

export async function agentJournalReceipt(deps: AgentDeps, turnId: string): Promise<number> {
  try {
    const result = await call(deps, 'GET', `/api/agent/journal/receipt/${encodeURIComponent(turnId)}`, {});
    if (!result.ok) return refused(deps, result.error);
    const data = result.data as { status: string; entry?: { entryId: number; committedAt: string; payloadSha256: string; payload: unknown };
      attempts: Array<{ at: string; outcome: string; gates: JournalGate[] }>; evidence: string };
    if (deps.json) { deps.io.out(JSON.stringify({ success: true, data })); return AGENT_EXIT.ok; }
    const lines = [data.entry ? `committed #${data.entry.entryId} ${data.entry.committedAt} sha256 ${data.entry.payloadSha256}\n${JSON.stringify(data.entry.payload)}` : `not_found: ${data.evidence}`];
    for (const attempt of data.attempts) lines.push(`attempt ${attempt.at} ${attempt.outcome}\n${gateLines(attempt.gates)}`);
    deps.io.out(lines.join('\n'));
    return AGENT_EXIT.ok;
  } catch { return refused(deps, 'Journal receipt unavailable.'); }
}

/**
 * The memory brief a session starts with. With --hook-event SessionStart it prints the harness hook JSON, its own entry
 * beside the chat summary so neither crowds the other out of the hook budget. A session that is no employee's prints
 * nothing there; for an employee whose brief could not be read, the hook says so, so a silent gap never reads as no memory.
 */
export async function agentJournalBrief(deps: AgentDeps, hookEvent?: string): Promise<number> {
  if (hookEvent !== undefined && hookEvent !== 'SessionStart') return refused(deps, 'The memory brief is a SessionStart hook only.');
  const hook = (text: string) => {
    deps.io.out(JSON.stringify({ hookSpecificOutput: { hookEventName: hookEvent, additionalContext: text } }));
    return AGENT_EXIT.ok;
  };
  try {
    const result = await call(deps, 'GET', '/api/agent/memory-brief', {});
    const data = result.ok ? (result.data as { text?: unknown; total?: unknown }) : undefined;
    if (!data || typeof data.text !== 'string' || data.text.length > MEMORY_BRIEF_MAX) {
      if (!hookEvent) return refused(deps, result.ok ? 'Memory brief unavailable.' : result.error);
      // The journal's own refusal of a caller that is no employee (403 JOURNAL_UNAVAILABLE) has no memory to point at.
      return result.status === 403 && result.code === 'JOURNAL_UNAVAILABLE' ? AGENT_EXIT.ok : hook(MEMORY_BRIEF_UNREADABLE);
    }
    if (hookEvent) return hook(data.text);
    if (deps.json) deps.io.out(JSON.stringify({ success: true, data }));
    else deps.io.out(data.text);
    return AGENT_EXIT.ok;
  } catch {
    return hookEvent ? hook(MEMORY_BRIEF_UNREADABLE) : refused(deps, 'Memory brief unavailable.');
  }
}

export function registerJournalCommands(
  agent: Command,
  run: (json: boolean, verb: (deps: AgentDeps) => Promise<number>, options?: AgentVerbOptions) => Promise<void>
): void {
  const journal = agent.command('journal')
    .description('Your own source-linked journal on the office server, kept across backend changes (entries are your account, not verified fact)');
  journal.command('save')
    .description('Save one bounded entry for the message you are acting on; the server checks the turn gates and every quote')
    .requiredOption('-r, --room <room>', 'Room (id or name) of the turn message and of the cited sources')
    .option('--turn <message-id>', 'The message you are acting on (defaults to the sole --source)')
    .requiredOption('--text <text>', 'Entry text, at most 1024 UTF-8 bytes')
    .option('--tag <kind>', 'decision, promise, correction, preference, identity, relationship, open-question, lesson or personal-reflection (default lesson, correction with --supersedes)', repeat)
    .option('--source <message-id>', 'A cited message (repeat, 1-4; pair each with --quote)', repeat)
    .option('--quote <text>', 'Exact words from the matching --source (defaults to --turn for one quote), at most 256 bytes', repeat)
    .option('--ref <text>', 'A non-chat source such as a commit, report or URL, at most 256 bytes; shown as unverified (repeat)', repeat)
    .option('--topic <topic>', 'Shared history, People, Work, Memory and harness, Games and play, Identity or Other (repeat)', repeat)
    .option('--importance <level>', 'notable, important or keystone')
    .option('--provenance <kind>', 'direct, relayed, reconstructed or unknown')
    .option('--supersedes <entry-id>', 'Correct an earlier entry (repeat, 1-4). To revise this turn, name just its current entry', repeatId)
    .option('--related <entry-id>', 'An earlier related entry (repeat, 1-4)', repeatId)
    .option('--reason <why>', 'Why save now; required unless the turn message asks you to remember something')
    .option('--project <id>', 'Save to this project (readable by every employee, shown with your name) instead of your own journal')
    .option('--due <time>', 'With --tag promise: when it is due, with Z or an offset (2026-11-03T15:00-05:00); a past time is fine')
    .option('--outcome-of <entry-id>', 'This entry is how an earlier promise or decision turned out (with --status)')
    .option('--status <status>', 'done or dropped (closes a promise; dropped needs --reason) or result (records how it turned out)')
    .option('--json', 'Machine-readable result and gate record')
    .action((options: JournalSaveOptions & { json?: boolean }) => run(Boolean(options.json), async deps => agentJournalSave(deps, { ...options, room: await journalRoom(deps, options.room) })));
  journal.command('recall <words...>').description('Top two matching entries, with sources re-checked now')
    .option('-r, --room <room>', 'Only entries written while acting in this room (id or name)')
    .option('--project <id>', "This project's entries, from every employee, instead of your own")
    .option('--json', 'Machine-readable entries (UTC ISO times)')
    .action((words: string[], options: { room?: string; project?: string; json?: boolean }) => run(Boolean(options.json), async deps => agentJournalRecall(deps, words, await journalRoom(deps, options.room), options.project)));
  journal.command('map [words...]').description('One page of entry headers, newest first')
    .option('-r, --room <room>', 'Only entries written while acting in this room (id or name)')
    .option('--project <id>', "This project's entries, from every employee, instead of your own")
    .option('--before <entry-id>', 'Continue below this entry id')
    .option('--json', 'Machine-readable page')
    .action((words: string[] | undefined, options: { room?: string; before?: string; json?: boolean }) =>
      run(Boolean(options.json), async deps => agentJournalMap(deps, words ?? [], { ...options, room: await journalRoom(deps, options.room) })));
  journal.command('import-legacy').description('Move your old reverie-memory store into this journal, as imported, unverified entries (run --dry-run first)')
    .option('--dry-run', 'Show what would be imported; write nothing')
    .option('--write', 'Import (safe to repeat: memories already imported are skipped)')
    .option('--include-projects', `Also import project stores, which every employee can then read; they use your own ${JOURNAL_PROJECT_SAVES_PER_DAY} project saves a day`)
    .option('--instance <path>', 'Your own instance config (default: REVERIE_INSTANCE_CONFIG)')
    .option('--json', 'Machine-readable result')
    .action((options: ImportLegacyOptions & { json?: boolean }) => run(Boolean(options.json), deps => agentJournalImportLegacy(deps, options)));
  journal.command('source <message-id>').description('Re-read a cited message as you can see it now')
    .requiredOption('-r, --room <room>', 'Room (id or name) of the message')
    .option('--json', 'Machine-readable message')
    .action((messageId: string, options: { room: string; json?: boolean }) => run(Boolean(options.json), async deps => agentJournalSource(deps, await journalRoom(deps, options.room), messageId)));
  journal.command('brief').description('What a new session starts with: who you are, how to use this journal, and your top entries')
    .option('--hook-event <event>', 'Hook output for SessionStart')
    .option('--json', 'Machine-readable brief')
    .action((options: { hookEvent?: string; json?: boolean }) => run(Boolean(options.json), deps => agentJournalBrief(deps, options.hookEvent), { waitForOffice: options.hookEvent === undefined }));
  journal.command('receipt <turn-id>').description('The saved payload and hash for a turn, and the gates of each recorded attempt')
    .option('--json', 'Machine-readable receipt')
    .action((turnId: string, options: { json?: boolean }) => run(Boolean(options.json), deps => agentJournalReceipt(deps, turnId)));
}
