//! The committed Board, for the owner and for agents as the console's handlers served them.
//!
//! The owner reads and changes everything. An agent reads the cards and its own notes, files a
//! card, and changes what its employee's Board grants allow: the store reads those grants again
//! while it holds the Board lock, so a change is saved only for a caller who could still make it.
mod caller;
mod notes;
use self::caller::{Agent, Caller, Seat};
use super::{
    BrowserHeaders, Office, Problem, Reply,
    headers::{form_arguments, path_component},
    json_reply, read_bounded_body, read_json_body, run_account_with_timeout, serialize_success,
};
use crate::{
    owner_identity::{self, CurrentStatus, now_ms},
    owner_sessions::SESSION_LOCK_WAIT,
};
use hyper::{HeaderMap, Method, Request as HttpRequest, Uri, body::Incoming, header};
use notes::NotePath;
use reverie_contracts::{
    board_attention::WAITING_PATH,
    board_decisions::{Command as DecisionCommand, Kind as DecisionKind},
    board_issues::BoardError,
    board_state::{
        Author,
        cards::{Command, Kind},
        entries::{Collection, Command as EntryCommand, Kind as EntryKind},
        import::{MAX_BYTES as MAX_BOARD_BODY, PATH as IMPORT, Request as ImportRequest},
        notes::{Command as NoteCommand, Target as NoteTarget},
    },
    board_view,
};
use reverie_core::office_access as access;
use reverie_store::{
    StoreError,
    board::{self, Change},
    owner_account::office_identity::{
        Role, primary_employee_names, primary_issue_context, primary_profile,
    },
};
use serde_json::{Value, json, value::RawValue};
use std::path::Path;
use tokio::time::timeout;

const ISSUES: &str = "/api/board/issues";
const DECISIONS: &str = "/api/board/decisions";
const IDENTITY: &str = "/api/board/identity";
const UNAVAILABLE: Problem = Problem::new(503, "The committed Board is unavailable");
pub(super) const UNCONFIRMED: Problem = Problem::new(
    503,
    "The Board save could not be confirmed. Reload the Board before trying again.",
);
const INVALID_ID: Problem = Problem::new(400, "id: An id is 1-64 letters, digits or _ . : -");
const INVALID_QUERY: Problem = Problem::new(400, "Invalid Board query");

/// A store answer: the reply's data, or the refusal the console's handler gave.
type Output = Result<Result<String, BoardError>, StoreError>;

/// The route as the shared access rules name it.
const fn rule(method: &'static str, matched: &'static str) -> access::Route<'static> {
    access::Route {
        method,
        matched: Some(matched),
        path: None,
        accepts_html: false,
    }
}

pub(super) struct WriteRoute {
    /// The console's pattern for the route, which the access rules are written in.
    pattern: (&'static str, &'static str),
    kind: Result<WriteKind, Problem>,
    id: Option<String>,
}

enum WriteKind {
    Card(Kind),
    Decision(DecisionKind),
    Entry(EntryKind),
    Note(NoteTarget),
    Import,
}

impl WriteRoute {
    pub(super) fn at(method: &Method, uri: &Uri) -> Option<Self> {
        let path = uri.path();
        let route = |pattern, kind, id| Some(Self { pattern, kind, id });
        if *method == Method::PUT && path == "/api/board/marks" {
            let kind = WriteKind::Entry(EntryKind::SetMarks);
            return route(("PUT", "/api/board/marks"), Ok(kind), None);
        }
        if *method == Method::PUT
            && let Some(note) = NotePath::at(path)
        {
            let pattern = match note {
                NotePath::Focus(_) => "/api/board/agents/:memberId",
                NotePath::Poll { .. } => "/api/board/polls/:roomId/:messageId/note",
            };
            return route(("PUT", pattern), note.decode().map(WriteKind::Note), None);
        }
        if *method == Method::POST {
            let kind = match path {
                ISSUES => Some((ISSUES, WriteKind::Card(Kind::Create))),
                DECISIONS => Some((DECISIONS, WriteKind::Decision(DecisionKind::Add))),
                IMPORT => Some((IMPORT, WriteKind::Import)),
                "/api/board/milestones" => Some((
                    "/api/board/milestones",
                    WriteKind::Entry(EntryKind::AddMilestone),
                )),
                "/api/board/wins" => {
                    Some(("/api/board/wins", WriteKind::Entry(EntryKind::RecordWin)))
                }
                "/api/board/blockers" => Some((
                    "/api/board/blockers",
                    WriteKind::Entry(EntryKind::AddBlocker),
                )),
                _ => None,
            };
            if let Some((pattern, kind)) = kind {
                return route(("POST", pattern), Ok(kind), None);
            }
        }
        let (pattern, kind, id) = write_target(method, path)?;
        if id.is_empty() || id.contains('/') {
            return None;
        }
        match path_component(id, 64 * 3) {
            Some(id) => route(pattern, Ok(kind), Some(id)),
            None => route(pattern, Err(INVALID_ID), None),
        }
    }

    fn rule(&self) -> access::Route<'static> {
        rule(self.pattern.0, self.pattern.1)
    }
}

type Target<'a> = ((&'static str, &'static str), WriteKind, &'a str);

fn write_target<'a>(method: &Method, path: &'a str) -> Option<Target<'a>> {
    if *method == Method::PATCH
        && let Some(tail) = path.strip_prefix("/api/board/milestones/")
    {
        let kind = WriteKind::Entry(EntryKind::EditMilestone);
        return Some((("PATCH", "/api/board/milestones/:id"), kind, tail));
    }
    if *method == Method::POST
        && let Some(tail) = path.strip_prefix("/api/board/blockers/")
    {
        return Some((
            ("POST", "/api/board/blockers/:id/clear"),
            WriteKind::Entry(EntryKind::ClearBlocker),
            tail.strip_suffix("/clear")?,
        ));
    }
    if let Some(tail) = path.strip_prefix("/api/board/issues/") {
        return match *method {
            Method::PATCH => Some((
                ("PATCH", "/api/board/issues/:id"),
                WriteKind::Card(Kind::Edit),
                tail,
            )),
            Method::POST => Some((
                ("POST", "/api/board/issues/:id/track"),
                WriteKind::Card(Kind::Track),
                tail.strip_suffix("/track")?,
            )),
            _ => None,
        };
    }
    let tail = path.strip_prefix("/api/board/decisions/")?;
    let (pattern, kind, id) = match *method {
        Method::PATCH => (
            ("PATCH", "/api/board/decisions/:id"),
            DecisionKind::Note,
            tail,
        ),
        Method::POST if tail.ends_with("/choose") => (
            ("POST", "/api/board/decisions/:id/choose"),
            DecisionKind::Choose,
            tail.strip_suffix("/choose")?,
        ),
        Method::POST => (
            ("POST", "/api/board/decisions/:id/clear"),
            DecisionKind::Clear,
            tail.strip_suffix("/clear")?,
        ),
        _ => return None,
    };
    Some((pattern, WriteKind::Decision(kind), id))
}

impl WriteKind {
    /// What the console's handler asked of the caller before it read the request body.
    fn gate(&self, author: &Author) -> Result<(), BoardError> {
        match self {
            Self::Entry(kind) => kind.planning().map_or(Ok(()), |what| author.planning(what)),
            Self::Decision(DecisionKind::Add) => author.deciding("add a decision"),
            Self::Decision(DecisionKind::Note) => author.deciding("annotate a decision"),
            Self::Decision(DecisionKind::Choose) => author.choosing(),
            Self::Decision(DecisionKind::Clear) => author.deciding("clear decisions"),
            Self::Card(_) | Self::Note(_) | Self::Import => Ok(()),
        }
    }
}

pub(super) enum Route<'a> {
    View(Option<&'a str>),
    Exact(&'a str),
    Decision(&'a str),
    List(Option<&'a str>),
    Context,
    Identity,
    Capabilities,
    Waiting,
    Entries(Collection),
    Note(NotePath<'a>),
}

impl<'a> Route<'a> {
    pub(super) fn at(method: &Method, uri: &'a Uri) -> Option<Self> {
        if *method != Method::GET {
            return None;
        }
        if uri.path() == board_view::PATH {
            return Some(Self::View(uri.query()));
        }
        if uri.path() == ISSUES {
            return Some(Self::List(uri.query()));
        }
        if let Some(collection) = Collection::at_path(uri.path()) {
            return Some(Self::Entries(collection));
        }
        if let Some(note) = NotePath::at(uri.path()) {
            return Some(Self::Note(note));
        }
        if uri.path() == "/api/board/issue-context" {
            return Some(Self::Context);
        }
        if uri.path() == IDENTITY {
            return Some(Self::Identity);
        }
        if uri.path() == board_view::CAPABILITIES_PATH {
            return Some(Self::Capabilities);
        }
        if uri.path() == WAITING_PATH {
            return Some(Self::Waiting);
        }
        if let Some(tail) = uri.path().strip_prefix("/api/board/decisions/") {
            return (!tail.is_empty() && !tail.contains('/')).then_some(Self::Decision(tail));
        }
        let tail = uri.path().strip_prefix("/api/board/issues/")?;
        (!tail.is_empty() && !tail.contains('/')).then_some(Self::Exact(tail))
    }

    /// The two reads this Office serves to the owner alone. An agent's Board view needs the
    /// live terminals and the laptop CLI's command list, which only the console holds.
    pub(super) fn owner_view(&self) -> bool {
        matches!(self, Self::View(_) | Self::Capabilities)
    }

    fn rule(&self) -> access::Route<'static> {
        let matched = match self {
            Self::View(_) => board_view::PATH,
            Self::Exact(_) => "/api/board/issues/:id",
            Self::Decision(_) => "/api/board/decisions/:id",
            Self::List(_) => ISSUES,
            Self::Context => "/api/board/issue-context",
            Self::Identity => IDENTITY,
            Self::Capabilities => board_view::CAPABILITIES_PATH,
            Self::Waiting => WAITING_PATH,
            Self::Entries(collection) => collection.path(),
            Self::Note(NotePath::Focus(_)) => "/api/board/agents/:memberId",
            Self::Note(NotePath::Poll { .. }) => "/api/board/polls/:roomId/:messageId/note",
        };
        rule("GET", matched)
    }

    fn decode(self) -> Result<Request, Problem> {
        match self {
            Self::View(query) => board_view::Known::query(&query_document(query)?)
                .map(Request::View)
                .map_err(|_| Problem::new(400, board_view::INVALID_KNOWN)),
            Self::Exact(id) => path_component(id, 64 * 3)
                .map(Request::Exact)
                .ok_or(INVALID_ID),
            Self::Decision(id) => path_component(id, 64 * 3)
                .map(Request::Decision)
                .ok_or(INVALID_ID),
            Self::List(query) => query_document(query).map(Request::List),
            Self::Context => Ok(Request::Context),
            Self::Identity => Ok(Request::Identity),
            Self::Capabilities => Ok(Request::Capabilities),
            Self::Waiting => Ok(Request::Waiting),
            Self::Entries(collection) => Ok(Request::Entries(collection)),
            Self::Note(note) => note.decode().map(Request::Note),
        }
    }
}

enum Request {
    View(board_view::Known),
    Exact(String),
    Decision(String),
    List(String),
    Context,
    Identity,
    Capabilities,
    Waiting,
    Entries(Collection),
    Note(NoteTarget),
}

impl Request {
    fn read(self, root: &Path, structured: bool, author: &Author) -> Output {
        Ok(match self {
            Self::Exact(id) => board::read_issues(root)?.exact(&id),
            Self::Decision(id) => return board::read_decision(root, &id, author.owner),
            Self::List(query) => {
                let board = board::read_issues(root)?;
                let roster = primary_employee_names(root)?;
                let member: Option<Vec<u16>> = author
                    .member
                    .as_deref()
                    .map(|member| member.encode_utf16().collect());
                board.list(&query, &roster, member.as_deref())
            }
            Self::Context => return primary_issue_context(root).map(Ok),
            Self::Identity if author.owner => {
                return primary_profile(root)
                    .map(|profile| Ok(board_view::primary_identity(profile.name)));
            }
            Self::Identity => board_view::agent_identity(author),
            Self::Note(target) => return board::read_note(root, &target, author),
            _ if !author.owner => Err(BoardError::new(403, "Only the owner may do this")),
            Self::View(known) => {
                return board::read_view(root, &known, now_ms() as f64, structured);
            }
            Self::Capabilities => {
                let profile = primary_profile(root)?;
                board_view::primary_capabilities(profile.name, now_ms() as f64, structured)
            }
            Self::Waiting => return board::read_waiting(root, now_ms() as f64),
            Self::Entries(collection) => return board::read_entries(root, collection),
        })
    }
}

impl Office {
    pub(super) async fn office_board(
        &self,
        route: Route<'_>,
        headers: &HeaderMap,
    ) -> Result<Reply, Problem> {
        if route.owner_view() {
            let browser = self.board_owner(self.site.admit(headers)?).await?;
            return self.owner_read(route.decode()?, browser).await;
        }
        match self.board_caller(route.rule(), headers).await {
            Ok(Caller::Owner(browser)) => self.owner_read(route.decode()?, *browser).await,
            Ok(Caller::Agent(agent)) => self.agent_read(route.decode()?, agent).await,
            Err(refused) => Ok(refused),
        }
    }

    async fn owner_read(&self, request: Request, browser: CurrentStatus) -> Result<Reply, Problem> {
        let structured = self.structured_decision_writes;
        let owner = Author::owner(Vec::new());
        let output = self
            .reader
            .read_from(move |root| request.read(root, structured, &owner).map_err(|_| ()))
            .await
            .map_err(|_| UNAVAILABLE)?;
        let sessions = timeout(SESSION_LOCK_WAIT, self.sessions.lock())
            .await
            .map_err(|_| UNAVAILABLE)?;
        if !sessions.browser_is_live(&browser.ticket, now_ms()) {
            return Err(owner_identity::ReadRefusal::SignIn.into());
        }
        drop(sessions);
        board_reply(output)
    }

    /// An agent's read, kept only when its session was live before and after.
    async fn agent_read(&self, request: Request, agent: Agent) -> Result<Reply, Problem> {
        let structured = self.structured_decision_writes;
        let read = move |seat: Seat<'_>| -> Output {
            let author = seat.author()?;
            let output = request.read(seat.root, structured, &author)?;
            Ok(if seat.live() {
                output
            } else {
                Err(caller::lost())
            })
        };
        match self.agent_board(agent, read).await {
            Ok(output) => board_reply(output.map_err(board_error)?),
            Err(refused) => Ok(refused),
        }
    }

    async fn board_owner(&self, proof: BrowserHeaders<'_>) -> Result<CurrentStatus, Problem> {
        let browser =
            owner_identity::mutation_status(&self.reader, &self.sessions, proof.token, &[]).await?;
        if browser.restricted {
            return Err(owner_identity::ReadRefusal::Restricted.into());
        }
        if browser.scope != "owner" || browser.account.identity.role != Role::Owner {
            return Err(Problem::new(
                403,
                "Verified owner or agent session required",
            ));
        }
        if super::admission::separate_workspaces() {
            return Err(caller::SEPARATE);
        }
        Ok(browser)
    }

    pub(super) async fn write_board(
        &self,
        route: WriteRoute,
        request: HttpRequest<Incoming>,
    ) -> Result<Reply, Problem> {
        let headers = caller::board_write_headers(request.headers(), self.site.scheme());
        let caller = match self.board_caller(route.rule(), &headers).await {
            Ok(caller) => caller,
            Err(refused) => return Ok(refused),
        };
        let (kind, id) = (route.kind?, route.id);
        let wire = board_body(request, matches!(kind, WriteKind::Entry(_))).await?;
        let structured = self.structured_decision_writes;
        let output = match caller {
            Caller::Owner(browser) => {
                let command = match OwnedChange::parse(kind, &wire, true, structured) {
                    Ok(command) => command,
                    Err(error) => return board_reply(Err(error)),
                };
                run_account_with_timeout(&self.auth, UNCONFIRMED, move |auth| {
                    auth.write_board_change(*browser, command.borrow(), id.as_deref())
                })
                .await?
            }
            Caller::Agent(agent) => {
                let write = move |seat: Seat<'_>| {
                    agent_change(&seat, kind, id.as_deref(), &wire, structured)
                };
                match self.agent_board(agent, write).await {
                    Ok(output) => output.map_err(board_error)?,
                    Err(refused) => return Ok(refused),
                }
            }
        };
        board_reply(output)
    }
}

/// An agent's change: the handler's own gate, the body as the agent's grants read it, and
/// the write, which asks for the grants again under the Board lock.
fn agent_change(
    seat: &Seat<'_>,
    kind: WriteKind,
    id: Option<&str>,
    wire: &str,
    structured: bool,
) -> Output {
    let author = seat.author()?;
    if let Err(error) = kind.gate(&author) {
        return Ok(Err(error));
    }
    let command = match OwnedChange::parse(kind, wire, author.may_plan, structured) {
        Ok(command) => command,
        Err(error) => return Ok(Err(error)),
    };
    board::write_change(seat.root, command.borrow(), id, now_ms(), seat)
}

/// The request body as the console's handlers took it: JSON, or nothing at all, which they
/// read as no fields.
async fn board_body(request: HttpRequest<Incoming>, entry: bool) -> Result<String, Problem> {
    let body = if request.headers().contains_key(header::CONTENT_TYPE) {
        read_json_body(request, MAX_BOARD_BODY).await?
    } else {
        let body = read_bounded_body(request, MAX_BOARD_BODY).await?;
        if !body.is_empty() {
            return Err(Problem::new(415, "Send an application/json request"));
        }
        return Ok(if entry { "{}" } else { "null" }.into());
    };
    String::from_utf8(body.into()).map_err(|_| Problem::new(400, "Invalid Office JSON request"))
}

pub(super) fn board_error(error: StoreError) -> Problem {
    if error.is_uncertain() {
        UNCONFIRMED
    } else {
        UNAVAILABLE
    }
}

enum OwnedChange {
    Card(Command),
    Decision(DecisionCommand),
    Entry(EntryCommand),
    Note(NoteCommand),
    Import {
        request: ImportRequest,
        structured: bool,
    },
}

impl OwnedChange {
    /// `lead` says the caller may plan: a card it files keeps the status it asks for.
    fn parse(kind: WriteKind, wire: &str, lead: bool, enabled: bool) -> Result<Self, BoardError> {
        match kind {
            WriteKind::Card(kind) => Command::parse(kind, wire, lead).map(Self::Card),
            WriteKind::Decision(kind) => Self::decision(kind, wire, enabled).map(Self::Decision),
            WriteKind::Entry(kind) => EntryCommand::parse(kind, wire).map(Self::Entry),
            WriteKind::Note(target) => NoteCommand::parse(target, wire).map(Self::Note),
            WriteKind::Import => ImportRequest::parse(wire).map(|request| Self::Import {
                request,
                structured: enabled,
            }),
        }
    }

    fn decision(
        kind: DecisionKind,
        wire: &str,
        enabled: bool,
    ) -> Result<DecisionCommand, BoardError> {
        if !enabled && matches!(kind, DecisionKind::Add | DecisionKind::Choose) {
            return Err(decisions_disabled());
        }
        let command = DecisionCommand::for_kind(kind, wire)
            .map_err(|error| BoardError::new(error.status, error.message))?;
        if !enabled && command.requires_structured_writes() {
            return Err(decisions_disabled());
        }
        Ok(command)
    }

    fn borrow(&self) -> Change<'_> {
        match self {
            Self::Card(command) => Change::Card(command),
            Self::Decision(command) => Change::Decision(command),
            Self::Entry(command) => Change::Entry(command),
            Self::Note(command) => Change::Note(command),
            Self::Import {
                request,
                structured,
            } => Change::Import {
                request,
                structured: *structured,
            },
        }
    }
}

fn decisions_disabled() -> BoardError {
    BoardError::new(
        503,
        "Structured decision writes are disabled; saved answers are preserved",
    )
}

fn board_reply(output: Result<String, BoardError>) -> Result<Reply, Problem> {
    match output {
        Ok(value) => serialize_success(RawValue::from_string(value).map_err(|_| UNAVAILABLE)?),
        Err(error) => Ok(json_reply(
            error.status,
            &json!({"success":false, "error":error.message}),
        )),
    }
}

fn query_document(raw: Option<&str>) -> Result<String, Problem> {
    form_arguments(raw)
        .map(Value::Object)
        .map(|query| query.to_string())
        .ok_or(INVALID_QUERY)
}
