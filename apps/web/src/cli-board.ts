/**
 * @fileoverview `reverie board …` — the server board from inside a session: show it, file and move issues, add
 * milestones, wins, blockers and decisions, and import a schedule-data.json.
 *
 * A thin client over /api/board with the same transport, guard and exit codes as `agent` (cli-agent.ts). Every write is
 * checked, audited and refused on the server. Rust translates card commands into API requests.
 *
 * @module cli-board
 */
import { readFile } from 'node:fs/promises';
import type { Command } from 'commander';
import { EXIT, describeFailure, runAgentVerb, type AgentDeps, type RequestOptions } from './cli-agent.js';
import { GLYPH, palette } from './cli-style.js';
import { runBoardCardWrite } from './cli-board-write.js';
import { IssueSchema, ISSUE_STATUSES, ISSUE_TITLE_MAX, type BoardView, type Issue } from './board-types.js';
import { CI_CONCLUSIONS, GATE_STATES, REVIEW_KINDS, REVIEW_VERDICTS } from './board-track.js';

type Result = { ok: true; data: unknown } | { ok: false; code: number };

async function call(deps: AgentDeps, options: RequestOptions): Promise<Result> {
  const res = await deps.request(deps.ctx, options);
  if (res.json?.success) return { ok: true, data: res.json.data };
  fail(deps, describeFailure(res));
  return { ok: false, code: EXIT.error };
}

function fail(deps: AgentDeps, message: string): number {
  if (deps.json) deps.io.out(JSON.stringify({ success: false, error: message }));
  else deps.io.err(palette.err(`${GLYPH.fail} ${message}`));
  return EXIT.error;
}

/** Print a write's result: the item as JSON, or one line naming it and the new rev. */
function done(deps: AgentDeps, result: Result, what: (item: Record<string, unknown>) => string): number {
  if (!result.ok) return result.code;
  const data = result.data as { rev: number; item: Record<string, unknown> };
  if (deps.json) deps.io.out(JSON.stringify(data, null, 2));
  else deps.io.out(palette.ok(`${GLYPH.ok} ${what(data.item)} (rev ${data.rev})`));
  return EXIT.ok;
}

async function view(deps: AgentDeps): Promise<BoardView | undefined> {
  const result = await call(deps, { method: 'GET', path: '/api/board' });
  return result.ok ? (result.data as BoardView) : undefined;
}

interface CardDetails {
  description?: string;
  accept?: string[];
  link?: string[];
}

function cardFlags(options: Record<string, string | string[] | boolean | undefined>): string[] {
  return Object.entries(options).flatMap(([flag, value]) => {
    const name = flag.replace(/[A-Z]/g, letter => `-${letter.toLowerCase()}`);
    const values = typeof value === 'string' ? [value] : Array.isArray(value) ? value : [];
    return values.map(text => `--${name}=${text}`);
  });
}

export interface IssueAddOptions extends CardDetails {
  title: string;
  owner?: string;
  status?: string;
  reason?: string;
  tag?: string[];
  milestone?: string;
  start?: string;
  end?: string;
  scale?: 'hour' | 'day';
  from?: string;
  ifRev?: string;
}

export function boardIssueAdd(deps: AgentDeps, options: IssueAddOptions): Promise<number> {
  return runBoardCardWrite(deps, ['add', ...cardFlags({ ...options })]);
}

export function boardIssueMove(deps: AgentDeps, { id, status, reason, ifRev }: { id: string; status: string; reason?: string; ifRev?: string }): Promise<number> {
  return runBoardCardWrite(deps, ['move', ...cardFlags({ reason, ifRev }), '--', id, status]);
}

export interface IssueSetOptions extends CardDetails {
  id: string;
  scale?: IssueAddOptions['scale'];
  status?: string;
  reason?: string;
  title?: string;
  owner?: string;
  start?: string;
  end?: string;
  ifRev?: string;
}

export function boardIssueSet(deps: AgentDeps, { id, ...options }: IssueSetOptions): Promise<number> {
  return runBoardCardWrite(deps, ['set', ...cardFlags(options), '--', id]);
}

export function boardIssueTag(deps: AgentDeps, { id, tags, remove }: { id: string; tags: string[]; remove?: boolean }): Promise<number> {
  return runBoardCardWrite(deps, ['tag', ...(remove ? ['--remove'] : []), '--', id, ...tags]);
}

export function boardTrackShow(deps: AgentDeps, { id }: { id: string }): Promise<number> {
  return runBoardCardWrite(deps, ['show', '--', id], 'track');
}

interface TrackOptions {
  ifRev?: string;
  json?: boolean;
}

export function boardTrackIdentify(deps: AgentDeps, { id, repository, number, ...flags }: TrackOptions & { id: string; repository: string; number: string }): Promise<number> {
  return runBoardCardWrite(deps, ['identify', ...cardFlags(flags), '--', id, repository, number], 'track');
}

export function boardTrackHead(deps: AgentDeps, { id, sha, ...flags }: TrackOptions & { id: string; sha: string; branch?: string; base?: string; seal?: string }): Promise<number> {
  return runBoardCardWrite(deps, ['head', ...cardFlags(flags), '--', id, sha], 'track');
}

export interface TrackReviewOptions extends TrackOptions {
  id: string;
  head: string;
  kind?: string;
  verdict?: string;
  bodyFile?: string;
  bodySha?: string;
  from?: string;
}

export function boardTrackReview(deps: AgentDeps, { id, head, ...flags }: TrackReviewOptions): Promise<number> {
  return runBoardCardWrite(deps, ['review', ...cardFlags(flags), '--', id, head], 'track');
}

export function boardTrackApplied(deps: AgentDeps, { id, head, ...flags }: TrackOptions & { id: string; head: string; bodyFile?: string; bodySha?: string }): Promise<number> {
  return runBoardCardWrite(deps, ['applied', ...cardFlags(flags), '--', id, head], 'track');
}

export function boardTrackCi(deps: AgentDeps, { id, head, name, ...flags }: TrackOptions & { id: string; head: string; name: string; conclusion?: string; url?: string }): Promise<number> {
  return runBoardCardWrite(deps, ['ci', ...cardFlags(flags), '--', id, head, name], 'track');
}

export function boardTrackGate(deps: AgentDeps, { id, head, name, ...flags }: TrackOptions & { id: string; head: string; name: string; state?: string; note?: string }): Promise<number> {
  return runBoardCardWrite(deps, ['gate', ...cardFlags(flags), '--', id, head, name], 'track');
}

export interface BoardShowOptions {
  mine?: boolean;
  owner?: string[];
  status?: string[];
  tag?: string[];
  fields?: string;
}

// An explicitly given --fields (even empty) is a filter request: it is validated, never the whole-board path.
const filtered = (o: BoardShowOptions) => Boolean(o.mine || o.owner?.length || o.status?.length || o.tag?.length || o.fields !== undefined);

/** Filtered issues from GET /api/board/issues: the server narrows and projects, so the whole board is never fetched. */
async function boardIssues(deps: AgentDeps, o: BoardShowOptions): Promise<number> {
  // A repeated flag and a comma list are the same thing: --status doing --status todo == --status doing,todo.
  const list = (values?: string[]) => (values?.length ? values.flatMap((v) => v.split(',')).map((v) => v.trim()).filter(Boolean).join(',') : undefined);
  const status = list(o.status);
  const bad = status?.split(',').find((s) => !(ISSUE_STATUSES as readonly string[]).includes(s));
  if (bad) return fail(deps, `status is one of ${ISSUE_STATUSES.join('|')}`);
  const fields = o.fields === undefined ? undefined : list([o.fields]);
  if (o.fields !== undefined && !fields) return fail(deps, '--fields needs at least one field name, e.g. id,title,status');
  if (fields && !deps.json) return fail(deps, '--fields selects JSON fields; add --json');
  const query = { mine: o.mine ? true : undefined, owner: list(o.owner), status, tag: list(o.tag), fields };
  const result = await call(deps, { method: 'GET', path: '/api/board/issues', query });
  if (!result.ok) return result.code;
  const data = result.data as { rev: number; issues: Issue[] };
  if (deps.json) {
    deps.io.out(JSON.stringify(data, null, 2));
    return EXIT.ok;
  }
  deps.io.out(palette.emph(`Board rev ${data.rev} · ${data.issues.length} issue${data.issues.length === 1 ? '' : 's'}`));
  for (const i of data.issues) {
    deps.io.out(`  ${i.id}  ${i.status}  ${i.title}  · ${i.owner ?? i.ownerLabel ?? '-'}${i.tags.length ? `  [${i.tags.join(', ')}]` : ''}${i.reason ? `  — ${i.reason}` : ''}`);
  }
  return EXIT.ok;
}

/** Read one complete card without the roster, other cards or room contents. */
export async function boardIssueShow(deps: AgentDeps, id: string): Promise<number> {
  if (!IssueSchema.shape.id.safeParse(id).success) return fail(deps, 'Use an exact issue id (1–64 letters, digits or _ . : -).');
  const result = await call(deps, {
    method: 'GET', path: `/api/board/issues/${encodeURIComponent(id)}`,
    bounds: { maxBytes: 4 * 1024 * 1024, deadlineMs: 10000 },
  });
  if (!result.ok) return result.code;
  const data = result.data as { rev?: unknown; item?: unknown } | null;
  const rev = data?.rev;
  const item = IssueSchema.safeParse(data?.item);
  if (typeof rev !== 'number' || !Number.isSafeInteger(rev) || rev < 0 || !item.success || item.data.id !== id)
    return fail(deps, 'Issue read was not confirmed. Refresh before using this result.');
  if (deps.json) deps.io.out(JSON.stringify({ rev, item: item.data }, null, 2));
  else {
    deps.io.out(palette.emph(`Board rev ${rev} · ${id}`));
    deps.io.out(JSON.stringify(item.data, null, 2));
  }
  return EXIT.ok;
}

export async function boardShow(deps: AgentDeps, options: BoardShowOptions = {}): Promise<number> {
  if (filtered(options)) return boardIssues(deps, options);
  const board = await view(deps);
  if (!board) return EXIT.error;
  if (deps.json) {
    deps.io.out(JSON.stringify(board, null, 2));
    return EXIT.ok;
  }
  const out = deps.io.out;
  const name = (id?: string, label?: string) => board.roster.find((m) => m.id === id)?.name ?? label ?? id ?? '-';
  out(palette.emph(`Board rev ${board.rev} · ${board.timeZone}`));
  for (const status of ISSUE_STATUSES) {
    const list = board.issues.filter((i) => i.status === status);
    if (status === 'wontdo' || status === 'done') {
      out(`${status}: ${list.length}`);
      continue;
    }
    out(palette.emph(`${status} (${list.length})`));
    for (const i of list) {
      out(`  ${i.id}  ${i.title}  · ${name(i.owner, i.ownerLabel)}${i.tags.length ? `  [${i.tags.join(', ')}]` : ''}${i.reason ? `  — ${i.reason}` : ''}`);
    }
  }
  for (const m of board.milestones) {
    const p = board.pace.milestones[m.id];
    out(`milestone ${m.id}  ${m.title}  due ${m.due}  ${p ? `${p.done}/${p.total} ${p.verdict}` : ''}`);
  }
  for (const [owner, p] of Object.entries(board.pace.owners)) {
    if (p.plannedToDate || p.early) out(`pace ${name(owner)}: ${p.verdict} (${p.doneOfPlanned}/${p.plannedToDate} due done, ${p.overdueHours} h overdue, ${p.early} early)`);
  }
  for (const b of board.blockers.filter((x) => !x.clearedAt)) out(palette.err(`blocker ${b.id}  [${b.sev}] ${b.text} · ${b.owner}`));
  for (const d of board.decisions.filter((x) => !x.clearedAt)) out(`decision ${d.id}  ${d.text}${d.where ? ` · ${d.where}` : ''}`);
  return EXIT.ok;
}

/** Import schedule-data.json (and optionally content.json); `--dry-run` reports counts and unmatched names only. */
export async function boardScheduleSet(deps: AgentDeps, options: { file: string; content?: string; dryRun?: boolean }): Promise<number> {
  let schedule: unknown;
  let content: unknown;
  try {
    schedule = JSON.parse(await readFile(options.file, 'utf8'));
    if (options.content) content = JSON.parse(await readFile(options.content, 'utf8'));
  } catch (err) {
    return fail(deps, `cannot read the import file: ${(err as Error).message}`);
  }
  const body: Record<string, unknown> = { schedule };
  if (content !== undefined) body.content = content;
  if (options.dryRun) body.dryRun = true;
  const result = await call(deps, { method: 'POST', path: '/api/board/import', body, timeoutMs: 60_000 });
  return done(deps, result, (s) => `${options.dryRun ? 'would import' : 'imported'} ${JSON.stringify(s)}`);
}

const collect = (value: string, previous: string[] = []) => [...previous, value];

interface DecisionOptions {
  text?: string;
  id?: string;
  where?: string;
  option?: string[];
  recommend?: string;
  reason?: string;
  summary?: string;
  tradeoff?: string;
  ifRev?: string;
  json?: boolean;
}

export function boardDecisionWrite(deps: AgentDeps, { text, id, where, ...notes }: DecisionOptions, update = false): Promise<number> {
  const args = update
    ? ['update', ...cardFlags(notes), '--', id ?? '']
    : ['add', ...cardFlags({ id, where, ...notes }), '--', text ?? ''];
  return runBoardCardWrite(deps, args, 'decision');
}

function registerDecisionCommands(board: Command): void {
  const decisions = board.command('decision').description('Decisions and their selectable options');
  const notes = (command: Command) => command
    .option('--option <choice>', 'Selectable choice; repeat for 2–10 distinct choices', collect)
    .option('--recommend <choice>', 'Recommend a choice')
    .option('--reason <text>', 'Explain the recommendation')
    .option('--summary <text>', 'Short question or summary')
    .option('--tradeoff <text>', 'Cost of choosing differently')
    .option('--if-rev <revision>', 'Save only at this Board revision')
    .option('--json', 'Machine-readable output');
  decisions.command('show <id>').description('Show one decision and its choice key when available')
    .option('--json', 'Machine-readable output')
    .action((id: string, options: DecisionOptions) =>
      runAgentVerb(Boolean(options.json), deps => runBoardCardWrite(deps, ['show', '--', id], 'decision')));
  notes(decisions.command('add <text...>').description('Add a decision with selectable choices'))
    .option('--where <text>', 'Where the decision applies').option('--id <id>', 'A stable decision ID')
    .action((words: string[], options: DecisionOptions) =>
      runAgentVerb(Boolean(options.json), deps => boardDecisionWrite(deps, { ...options, text: words.join(' ') })));
  notes(decisions.command('update <id>').description('Update notes or choices on an existing decision'))
    .action((id: string, options: DecisionOptions) =>
      runAgentVerb(Boolean(options.json), deps => boardDecisionWrite(deps, { ...options, id }, true)));
  decisions.command('clear <id>').description('Dismiss a decision')
    .option('--if-rev <revision>', 'Save only at this Board revision')
    .option('--json', 'Machine-readable output')
    .action((id: string, options: DecisionOptions) =>
      runAgentVerb(Boolean(options.json), deps => runBoardCardWrite(deps, ['clear', ...cardFlags({ ...options }), '--', id], 'decision')));
  decisions.command('choose <id> <option>').description('Record the owner’s choice')
    .requiredOption('--if-decision <key>', 'The current key from decision show')
    .option('--if-rev <revision>', 'Save only at this Board revision')
    .option('--json', 'Machine-readable output')
    .action((id: string, choice: string, options: DecisionOptions & { ifDecision: string }) =>
      runAgentVerb(Boolean(options.json), deps => runBoardCardWrite(deps, ['choose', ...cardFlags({ ...options }), '--', id, choice], 'decision')));
}

/** Register `reverie board …` on the program. */
export function registerBoardCommands(program: Command): Command {
  const board = program.command('board').description("The server board: issues (timeline + kanban), milestones, wins, blockers, decisions");
  const json = (o: { json?: boolean }) => Boolean(o.json);
  const post = (path: string, what: (i: Record<string, unknown>) => string) => (deps: AgentDeps, body: Record<string, unknown>) =>
    call(deps, { method: 'POST', path, body }).then((r) => done(deps, r, what));

  board
    .command('show')
    .description('Print the board (issues by status, milestones, pace, open blockers and decisions); any filter prints only matching issues')
    .option('--mine', 'Only issues owned by this session\'s employee')
    .option('--owner <member>', 'Only issues owned by this member id or name (repeatable; with --mine, either)', collect)
    .option('--status <status>', `Only issues in this status (repeatable): ${ISSUE_STATUSES.join('|')}`, collect)
    .option('--tag <tag>', 'Only issues with this tag (repeatable; any of them)', collect)
    .option('--fields <list>', 'With --json: only these issue fields, comma-separated (e.g. id,title,status,end)')
    .option('--json', 'The whole GET /api/board view, or with a filter {rev, issues}')
    .addHelpText('after', `
Examples:
  reverie board show --mine --status doing,todo --json --fields id,title,status,start,end
  reverie board show --owner Reviewer --tag slam_web
  reverie board show --status blocked --json

Filters run on the server: only matching issues (and only --fields) come back. Values within one
filter are alternatives; different filters must all match.`)
    .action((o: BoardShowOptions & { json?: boolean }) => runAgentVerb(json(o), (d) => boardShow(d, o)));

  const track = board
    .command('track')
    .description("A pull request's track record on its card: heads, reviews, the applied body, and per-head gates")
    .addHelpText('after', `
Rules the server keeps: a text GO names the body sha256 it read; a new head supersedes every earlier review;
each head starts every gate named so far as open, so a pass on an earlier head is never carried forward; a gate
result or applied body names its head and is refused once a newer head has landed.

Examples:
  reverie board track identify TASK_ID OWNER/REPO PR_NUMBER
  reverie board track head TASK_ID HEAD_SHA --branch BRANCH --base BASE_SHA --seal SUMS_SHA256
  reverie board track review TASK_ID HEAD_SHA --kind text --verdict GO --body-file PR-BODY.md --from ROOM:MESSAGE_ID
  reverie board track applied TASK_ID HEAD_SHA --body-file PR-BODY.md     # exits 4 if not the approved body
  reverie board track gate TASK_ID HEAD_SHA "nix test registration" --state covered --note "partition test passes"
  reverie board track ci TASK_ID HEAD_SHA "Test" --conclusion success --url RUN_URL   # an observation, not authority`);
  track
    .command('show <id>')
    .description('Print the latest head, its current reviews, the applied body and its gates')
    .option('--json', 'The whole record')
    .action((id: string, o: { json?: boolean }) => runAgentVerb(json(o), (d) => boardTrackShow(d, { id })));
  track
    .command('identify <id> <repository> <number>')
    .description('Name the pull request this card tracks (owner/repo and number); set once (card owner or board lead)')
    .option('--json', 'Machine-readable output')
    .action((id: string, repository: string, number: string, o: TrackOptions) =>
      runAgentVerb(json(o), (d) => boardTrackIdentify(d, { id, repository, number, ...o }))
    );
  track
    .command('head <id> <sha>')
    .description('Record a new head; every earlier review becomes superseded (card owner or board lead)')
    .option('--branch <name>', 'The branch the head is on')
    .option('--base <sha>', 'The commit the head was built on')
    .option('--seal <sha256>', 'sha256 of the sealed packet SHA256SUMS for this head')
    .option('--json', 'Machine-readable output')
    .action((id: string, sha: string, o: TrackOptions & { branch?: string; base?: string; seal?: string }) =>
      runAgentVerb(json(o), (d) => boardTrackHead(d, { id, sha, ...o }))
    );
  track
    .command('ci <id> <head> <name>')
    .description('Record a CI result seen for this head, which must be the latest: an observation, not merge authority')
    .option('--conclusion <conclusion>', CI_CONCLUSIONS.join('|'))
    .option('--url <url>', 'The run it was read from')
    .option('--json', 'Machine-readable output')
    .action((id: string, head: string, name: string, o: TrackOptions & { conclusion?: string; url?: string }) =>
      runAgentVerb(json(o), (d) => boardTrackCi(d, { id, head, name, ...o }))
    );
  track
    .command('review <id> <head>')
    .description('Record your review of the latest head, in your own name')
    .option('--kind <kind>', REVIEW_KINDS.join('|'))
    .option('--verdict <verdict>', REVIEW_VERDICTS.join('|'))
    .option('--body-file <path>', 'Text review: the PR body you read (hashed here)')
    .option('--body-sha <sha256>', 'Text review: the sha256 of the PR body you read')
    .option('--from <room:msg>', 'The chat message carrying the verdict')
    .option('--json', 'Machine-readable output')
    .action((id: string, head: string, o: Omit<TrackReviewOptions, 'id' | 'head'>) =>
      runAgentVerb(json(o), (d) => boardTrackReview(d, { id, head, ...o }))
    );
  track
    .command('applied <id> <head>')
    .description('Record the PR body applied to this head; exits 4 when it is not the approved body (card owner or board lead)')
    .option('--body-file <path>', 'The body applied (hashed here)')
    .option('--body-sha <sha256>', 'The sha256 of the body applied')
    .option('--json', 'Machine-readable output')
    .action((id: string, head: string, o: TrackOptions & { bodyFile?: string; bodySha?: string }) =>
      runAgentVerb(json(o), (d) => boardTrackApplied(d, { id, head, ...o }))
    );
  track
    .command('gate <id> <head> <name>')
    .description('Set a gate on this head, which must be the latest, e.g. a check hosted CI runs differently (owner or lead)')
    .option('--state <state>', GATE_STATES.join('|'))
    .option('--note <text>', 'What showed it')
    .option('--json', 'Machine-readable output')
    .action((id: string, head: string, name: string, o: TrackOptions & { state?: string; note?: string }) =>
      runAgentVerb(json(o), (d) => boardTrackGate(d, { id, head, name, ...o }))
    );
  for (const command of track.commands) {
    if (command.name() !== 'show') command.option('--if-rev <revision>', 'Save only if the Board is at this revision');
  }

  const issue = board.command('issue').alias('card').description('Read, file, move and tag issues');
  issue
    .command('show <id>')
    .description('Read one complete issue by exact id without downloading the whole Board')
    .option('--json', 'Machine-readable output')
    .action((id: string, o: { json?: boolean }) => runAgentVerb(json(o), (d) => boardIssueShow(d, id)));
  issue
    .command('add')
    .description('File an issue (a non-coordinator always files into triage)')
    .requiredOption('--title <text>', 'Title')
    .option('--description <text>', 'Card body')
    .option('--accept <check>', 'Acceptance check (repeatable)', collect)
    .option('--owner <member>', 'Owner: member id or name')
    .option('--status <status>', ISSUE_STATUSES.join('|'))
    .option('--reason <text>', 'Required for blocked and wontdo; an empty string clears it for other statuses')
    .option('--tag <tag>', 'Tag (repeatable)', collect)
    .option('--milestone <id>', 'Milestone id')
    .option('--link <url>', 'Link (repeatable)', collect)
    .option('--start <when>', 'YYYY-MM-DD or YYYY-MM-DDTHH:MM, company time')
    .option('--end <when>', 'YYYY-MM-DD or YYYY-MM-DDTHH:MM, company time')
    .option('--scale <scale>', 'hour|day')
    .option('--from <room:msg>', 'The chat message this came from')
    .option('--if-rev <revision>', 'Save only if the Board is at this revision')
    .option('--json', 'Machine-readable output')
    .action((o: IssueAddOptions & { json?: boolean }) => runAgentVerb(json(o), (d) => boardIssueAdd(d, o)));
  issue
    .command('move <id> <status>')
    .description(`Move an issue (${ISSUE_STATUSES.join('|')}); done stamps doneAt`)
    .option('--reason <text>', 'Required for blocked and wontdo; an empty string clears it for other statuses')
    .option('--if-rev <revision>', 'Save only if the Board is at this revision')
    .option('--json', 'Machine-readable output')
    .action((id: string, status: string, o: { reason?: string; ifRev?: string; json?: boolean }) =>
      runAgentVerb(json(o), (d) => boardIssueMove(d, { id, status, reason: o.reason, ifRev: o.ifRev }))
    );
  issue
    .command('set <id>')
    .option('--scale <scale>', 'hour|day')
    .description('Change status, reason, title, owner and dates of one issue in a single update; omitted fields are kept')
    .option('--status <status>', ISSUE_STATUSES.join('|'))
    .option('--reason <text>', 'Reason (required with blocked and wontdo); an empty string clears it')
    .option('--title <text>', `Title, at most ${ISSUE_TITLE_MAX} characters`)
    .option('--description <text>', 'Replace card body')
    .option('--accept <check>', 'Replace acceptance checks (repeatable)', collect)
    .option('--link <url>', 'Replace links (repeatable)', collect)
    .option('--owner <member>', 'Owner: member id or name (coordinators)')
    .option('--start <when>', 'YYYY-MM-DD or YYYY-MM-DDTHH:MM, company time')
    .option('--end <when>', 'YYYY-MM-DD or YYYY-MM-DDTHH:MM, company time')
    .option('--if-rev <revision>', 'Save only if the Board is at this revision')
    .option('--json', 'Machine-readable output')
    .action((id: string, o: Omit<IssueSetOptions, 'id'> & { json?: boolean }) => runAgentVerb(json(o), (d) => boardIssueSet(d, { id, ...o })));
  issue
    .command('tag <id> <tags...>')
    .description('Add tags to an issue (--remove drops them)')
    .option('--remove', 'Remove these tags instead')
    .option('--json', 'Machine-readable output')
    .action((id: string, tags: string[], o: { remove?: boolean; json?: boolean }) =>
      runAgentVerb(json(o), (d) => boardIssueTag(d, { id, tags, remove: o.remove }))
    );

  board
    .command('milestone')
    .description('Milestones')
    .command('add')
    .description('Add a milestone (coordinators)')
    .requiredOption('--title <text>', 'Title')
    .requiredOption('--due <date>', 'YYYY-MM-DD, company time')
    .option('--json', 'Machine-readable output')
    .action((o: { title: string; due: string; json?: boolean }) =>
      runAgentVerb(json(o), (d) => post('/api/board/milestones', (m) => `milestone ${m.id} "${m.title}" due ${m.due}`)(d, { title: o.title, due: o.due }))
    );

  board
    .command('win')
    .description('Wins')
    .command('add <text...>')
    .description('Record a win (any member)')
    .option('--who <name>', 'Who it is credited to')
    .option('--json', 'Machine-readable output')
    .action((words: string[], o: { who?: string; json?: boolean }) =>
      runAgentVerb(json(o), (d) => post('/api/board/wins', (w) => `win ${w.id}`)(d, { text: words.join(' '), ...(o.who ? { who: o.who } : {}) }))
    );

  const blockers = board.command('blocker').description('Blockers (coordinators; cleared, never deleted)');
  blockers.command('add <text...>').description('Add a blocker')
    .requiredOption('--owner <name>', 'Who can unblock it')
    .option('--who <name>', 'Who is blocked', 'All')
    .option('--sev <sev>', 'low|med|high', 'med')
    .option('--json', 'Machine-readable output')
    .action((words: string[], { json: asJson, ...options }: { owner: string; who: string; sev: string; json?: boolean }) =>
      runAgentVerb(Boolean(asJson), d => post('/api/board/blockers', item => `blocker ${item.id}`)(d, { text: words.join(' '), ...options })));
  blockers.command('clear <id>').description('Clear a blocker')
    .option('--json', 'Machine-readable output')
    .action((id: string, o: { json?: boolean }) =>
      runAgentVerb(json(o), d => post(`/api/board/blockers/${encodeURIComponent(id)}/clear`, item => `blocker ${item.id} cleared`)(d, {})));
  registerDecisionCommands(board);

  board
    .command('schedule')
    .description('The timeline')
    .command('set <file>')
    .description('Import a schedule-data.json as issues (coordinators); re-importing updates, never duplicates')
    .option('--content <file>', 'Also import a content.json (plans, focus, wins, blockers, decisions)')
    .option('--dry-run', 'Report what would change; write nothing')
    .option('--json', 'Machine-readable output')
    .action((file: string, o: { content?: string; dryRun?: boolean; json?: boolean }) =>
      runAgentVerb(json(o), (d) => boardScheduleSet(d, { file, ...o }))
    );
  return board;
}
