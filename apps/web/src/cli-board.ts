/**
 * @fileoverview `reverie board …` — the server board from inside a session: show it, file and move issues, add
 * milestones, wins, blockers and decisions, and import a schedule-data.json.
 *
 * A thin client over /api/board with the same transport, guard and exit codes as `agent` (cli-agent.ts). Every write is
 * checked, audited and refused on the server. Rust translates card commands into API requests.
 *
 * @module cli-board
 */
import { createHash } from 'node:crypto';
import { readFile } from 'node:fs/promises';
import type { Command } from 'commander';
import { EXIT, describeFailure, resolveChatRoom, runAgentVerb, type AgentDeps, type RequestOptions } from './cli-agent.js';
import { GLYPH, palette } from './cli-style.js';
import { runBoardCardWrite } from './cli-board-write.js';
import { DecisionOptionsSchema, IssueSchema, ISSUE_STATUSES, ISSUE_TITLE_MAX, type BoardView, type Issue } from './board-types.js';
import { CI_CONCLUSIONS, describeTrack, GATE_STATES, REVIEW_KINDS, REVIEW_VERDICTS, type TrackRecord } from './board-track.js';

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
    const name = flag === 'ifRev' ? 'if-rev' : flag;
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

/** `--body-file` (hashed here) or `--body-sha`, exactly one; the digest is what a text GO and an applied body bind. */
async function bodyDigest(o: { bodyFile?: string; bodySha?: string }): Promise<string | { error: string }> {
  if (Boolean(o.bodyFile) === Boolean(o.bodySha)) return { error: 'give exactly one of --body-file and --body-sha' };
  if (o.bodySha) return /^[0-9a-f]{64}$/.test(o.bodySha) ? o.bodySha : { error: '--body-sha is 64 lowercase hex characters' };
  try {
    return createHash('sha256').update(await readFile(o.bodyFile!)).digest('hex');
  } catch (err) {
    return { error: `cannot read --body-file: ${(err as Error).message}` };
  }
}

async function trackWrite(deps: AgentDeps, id: string, body: Record<string, unknown>): Promise<Result> {
  return call(deps, { method: 'POST', path: `/api/board/issues/${encodeURIComponent(id)}/track`, body });
}

/** Print the record after a write, as JSON or as the `track show` lines. */
function trackDone(deps: AgentDeps, result: Result): number {
  if (!result.ok) return result.code;
  const data = result.data as { rev: number; item: Issue };
  if (deps.json) deps.io.out(JSON.stringify(data, null, 2));
  else {
    deps.io.out(palette.ok(`${GLYPH.ok} ${data.item.id} track updated (rev ${data.rev})`));
    for (const line of describeTrack(data.item.track as TrackRecord | undefined)) deps.io.out(`  ${line}`);
  }
  return EXIT.ok;
}

export async function boardTrackShow(deps: AgentDeps, options: { id: string }): Promise<number> {
  const board = await view(deps);
  if (!board) return EXIT.error;
  const issue = board.issues.find((i: Issue) => i.id === options.id);
  if (!issue) return fail(deps, `no issue ${options.id}`);
  if (deps.json) deps.io.out(JSON.stringify(issue.track ?? null, null, 2));
  else for (const line of describeTrack(issue.track)) deps.io.out(line);
  return EXIT.ok;
}

export async function boardTrackIdentify(
  deps: AgentDeps,
  options: { id: string; repository: string; number: string }
): Promise<number> {
  const number = Number(options.number.replace(/^#/, ''));
  if (!Number.isInteger(number) || number <= 0) return fail(deps, 'the pull request number is a positive integer');
  return trackDone(deps, await trackWrite(deps, options.id, { op: 'identify', repository: options.repository, number }));
}

export async function boardTrackHead(
  deps: AgentDeps,
  options: { id: string; sha: string; branch?: string; base?: string; seal?: string }
): Promise<number> {
  const body: Record<string, unknown> = { op: 'head', sha: options.sha.toLowerCase() };
  if (options.branch) body.branch = options.branch;
  if (options.base) body.base = options.base.toLowerCase();
  if (options.seal) {
    if (!/^[0-9a-f]{64}$/.test(options.seal)) return fail(deps, '--seal is the 64-hex sha256 of the packet SHA256SUMS');
    body.seal = options.seal;
  }
  return trackDone(deps, await trackWrite(deps, options.id, body));
}

export interface TrackReviewOptions {
  id: string;
  head: string;
  kind?: string;
  verdict?: string;
  bodyFile?: string;
  bodySha?: string;
  from?: string;
}

export async function boardTrackReview(deps: AgentDeps, options: TrackReviewOptions): Promise<number> {
  if (!(REVIEW_KINDS as readonly string[]).includes(options.kind ?? '')) return fail(deps, `--kind is ${REVIEW_KINDS.join('|')}`);
  const verdict = options.verdict?.toUpperCase();
  if (!(REVIEW_VERDICTS as readonly string[]).includes(verdict ?? '')) return fail(deps, `--verdict is ${REVIEW_VERDICTS.join('|')}`);
  const body: Record<string, unknown> = { op: 'review', head: options.head.toLowerCase(), kind: options.kind, verdict };
  if (options.kind === 'text') {
    const digest = await bodyDigest(options);
    if (typeof digest !== 'string') return fail(deps, `a text review binds the body it read: ${digest.error}`);
    body.bodySha256 = digest;
  } else if (options.bodyFile || options.bodySha) return fail(deps, 'a source review takes no body');
  if (options.from) {
    const at = options.from.lastIndexOf(':');
    if (at <= 0 || at === options.from.length - 1) return fail(deps, '--from takes ROOM:MESSAGE_ID');
    const room = await resolveChatRoom(deps, options.from.slice(0, at));
    if ('error' in room) return fail(deps, room.error);
    body.source = { roomId: room.room.id, messageId: options.from.slice(at + 1) };
  }
  return trackDone(deps, await trackWrite(deps, options.id, body));
}

/**
 * Record the PR body actually applied. Exits 4 (refused) when it is not the body a current text GO approved, so a
 * publish script stops there; the record keeps the mismatch either way.
 */
export async function boardTrackApplied(
  deps: AgentDeps,
  options: { id: string; head: string; bodyFile?: string; bodySha?: string }
): Promise<number> {
  const digest = await bodyDigest(options);
  if (typeof digest !== 'string') return fail(deps, digest.error);
  const result = await trackWrite(deps, options.id, { op: 'applied', head: options.head.toLowerCase(), bodySha256: digest });
  const code = trackDone(deps, result);
  if (code !== EXIT.ok || !result.ok) return code;
  const applied = (result.data as { item: Issue }).item.track?.applied.at(-1);
  if (applied && !applied.approved) {
    if (!deps.json) deps.io.err(palette.err(`${GLYPH.fail} body ${digest.slice(0, 8)} is not the body a current text GO approved`));
    return EXIT.refused;
  }
  return EXIT.ok;
}

/** Record a CI result seen for the latest head: an observation with who and when, never merge authority. */
export async function boardTrackCi(
  deps: AgentDeps,
  options: { id: string; head: string; name: string; conclusion?: string; url?: string }
): Promise<number> {
  if (!(CI_CONCLUSIONS as readonly string[]).includes(options.conclusion ?? ''))
    return fail(deps, `--conclusion is ${CI_CONCLUSIONS.join('|')}`);
  const body: Record<string, unknown> = {
    op: 'ci',
    head: options.head.toLowerCase(),
    name: options.name,
    conclusion: options.conclusion,
  };
  if (options.url) body.url = options.url;
  return trackDone(deps, await trackWrite(deps, options.id, body));
}

export async function boardTrackGate(
  deps: AgentDeps,
  options: { id: string; head: string; name: string; state?: string; note?: string }
): Promise<number> {
  if (!(GATE_STATES as readonly string[]).includes(options.state ?? '')) return fail(deps, `--state is ${GATE_STATES.join('|')}`);
  const body: Record<string, unknown> = { op: 'gate', head: options.head.toLowerCase(), name: options.name, state: options.state };
  if (options.note) body.note = options.note;
  return trackDone(deps, await trackWrite(deps, options.id, body));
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

export async function boardDecisionWrite(deps: AgentDeps, input: { text?: string; id?: string; where?: string; option?: string[]; recommend?: string; reason?: string; summary?: string; tradeoff?: string }, update = false): Promise<number> {
  const parsed = DecisionOptionsSchema.safeParse(input.option);
  if (!parsed.success) return fail(deps, 'Give 2–10 distinct choices by repeating --option "Choice". Question text does not create buttons.');
  const recommended = input.recommend && parsed.data.find(option => option.toLowerCase() === input.recommend!.trim().toLowerCase());
  if (input.recommend && !recommended) return fail(deps, '--recommend must name one of the --option choices');
  if (input.reason && !recommended) return fail(deps, '--reason needs --recommend');
  const body = { options: parsed.data,
    ...(!update ? { text: input.text, ...(input.id ? { id: input.id } : {}), ...(input.where ? { where: input.where } : {}) } : {}),
    ...(input.summary ? { summary: input.summary } : {}),
    ...(input.tradeoff ? { tradeoff: input.tradeoff } : {}),
    ...(recommended ? { recommendation: { option: recommended, reason: input.reason ?? '' } } : {}),
  };
  return done(deps, await call(deps, { method: update ? 'PATCH' : 'POST', path: '/api/board/decisions' + (update ? '/' + encodeURIComponent(input.id!) : ''), body }), item => `decision ${item.id}${update ? ' updated' : ''}`);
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
    .action((id: string, repository: string, number: string, o: { json?: boolean }) =>
      runAgentVerb(json(o), (d) => boardTrackIdentify(d, { id, repository, number }))
    );
  track
    .command('head <id> <sha>')
    .description('Record a new head; every earlier review becomes superseded (card owner or board lead)')
    .option('--branch <name>', 'The branch the head is on')
    .option('--base <sha>', 'The commit the head was built on')
    .option('--seal <sha256>', 'sha256 of the sealed packet SHA256SUMS for this head')
    .option('--json', 'Machine-readable output')
    .action((id: string, sha: string, o: { branch?: string; base?: string; seal?: string; json?: boolean }) =>
      runAgentVerb(json(o), (d) => boardTrackHead(d, { id, sha, branch: o.branch, base: o.base, seal: o.seal }))
    );
  track
    .command('ci <id> <head> <name>')
    .description('Record a CI result seen for this head, which must be the latest: an observation, not merge authority')
    .option('--conclusion <conclusion>', CI_CONCLUSIONS.join('|'))
    .option('--url <url>', 'The run it was read from')
    .option('--json', 'Machine-readable output')
    .action((id: string, head: string, name: string, o: { conclusion?: string; url?: string; json?: boolean }) =>
      runAgentVerb(json(o), (d) => boardTrackCi(d, { id, head, name, conclusion: o.conclusion, url: o.url }))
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
    .action((id: string, head: string, o: Omit<TrackReviewOptions, 'id' | 'head'> & { json?: boolean }) =>
      runAgentVerb(json(o), (d) => boardTrackReview(d, { id, head, ...o }))
    );
  track
    .command('applied <id> <head>')
    .description('Record the PR body applied to this head; exits 4 when it is not the approved body (card owner or board lead)')
    .option('--body-file <path>', 'The body applied (hashed here)')
    .option('--body-sha <sha256>', 'The sha256 of the body applied')
    .option('--json', 'Machine-readable output')
    .action((id: string, head: string, o: { bodyFile?: string; bodySha?: string; json?: boolean }) =>
      runAgentVerb(json(o), (d) => boardTrackApplied(d, { id, head, bodyFile: o.bodyFile, bodySha: o.bodySha }))
    );
  track
    .command('gate <id> <head> <name>')
    .description('Set a gate on this head, which must be the latest, e.g. a check hosted CI runs differently (owner or lead)')
    .option('--state <state>', GATE_STATES.join('|'))
    .option('--note <text>', 'What showed it')
    .option('--json', 'Machine-readable output')
    .action((id: string, head: string, name: string, o: { state?: string; note?: string; json?: boolean }) =>
      runAgentVerb(json(o), (d) => boardTrackGate(d, { id, head, name, state: o.state, note: o.note }))
    );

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

  for (const kind of ['blocker', 'decision'] as const) {
    const group = board.command(kind).description(`${kind === 'blocker' ? 'Blockers' : 'Decisions'} (coordinators; cleared, never deleted)`);
    const add = group.command('add <text...>').description(`Add a ${kind}`).option('--json', 'Machine-readable output');
    if (kind === 'blocker') {
      add
        .requiredOption('--owner <name>', 'Who can unblock it')
        .option('--who <name>', 'Who is blocked', 'All')
        .option('--sev <sev>', 'low|med|high', 'med');
    } else add.option('--where <text>', 'Where it is decided', '').option('--id <id>', 'A stable id')
      .option('--option <choice>', 'Selectable choice; repeat for 2–10 distinct choices', collect)
      .option('--recommend <choice>', 'Recommend one of those choices')
      .option('--reason <text>', 'Why you recommend it')
      .option('--summary <text>', 'Short card question')
      .option('--tradeoff <text>', 'Cost of choosing differently');
    add.action((words: string[], o: Record<string, string | boolean | string[] | undefined>) => {
      const { json: asJson, ...rest } = o;
      if (kind === 'decision') return runAgentVerb(Boolean(asJson), d => boardDecisionWrite(d, { text: words.join(' '), ...rest }));
      return runAgentVerb(Boolean(asJson), (d) => post(`/api/board/${kind}s`, (x) => `${kind} ${x.id}`)(d, { text: words.join(' '), ...rest }));
    });
    if (kind === 'decision') group.command('update <id>')
      .description('Add or repair choices on an existing open decision; keep its id')
      .option('--option <choice>', 'Selectable choice; repeat for 2–10 distinct choices', collect)
      .option('--recommend <choice>', 'Recommend one of those choices')
      .option('--reason <text>', 'Why you recommend it')
      .option('--summary <text>', 'Short card question')
      .option('--tradeoff <text>', 'Cost of choosing differently')
      .option('--json', 'Machine-readable output')
      .action((id: string, options) => runAgentVerb(Boolean(options.json), d => boardDecisionWrite(d, { id, ...options }, true)));
    group
      .command('clear <id>')
      .description(`Clear a ${kind}`)
      .option('--json', 'Machine-readable output')
      .action((id: string, o: { json?: boolean }) =>
        runAgentVerb(json(o), (d) => post(`/api/board/${kind}s/${encodeURIComponent(id)}/clear`, (x) => `${kind} ${x.id} cleared`)(d, {}))
      );
  }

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
