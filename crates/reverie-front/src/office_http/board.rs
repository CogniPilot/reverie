//! Standalone Office reads over the committed Board.
use super::{
    BrowserHeaders, Office, Problem, Reply, headers::path_component, json_reply, read_json_body,
    run_account_with_timeout, serialize_success,
};
use crate::{
    owner_identity::{self, CurrentStatus, now_ms},
    owner_sessions::SESSION_LOCK_WAIT,
};
use hyper::{Method, Request as HttpRequest, Uri, body::Incoming};
use reverie_contracts::{
    board_decisions::{Command as DecisionCommand, Kind as DecisionKind},
    board_issues::BoardError,
    board_state::cards::{Command, Kind},
};
use reverie_store::{
    board::{self, OwnerChange},
    owner_account::office_identity::{Role, primary_employee_names, primary_issue_context},
};
use serde_json::{Map, Value, json, value::RawValue};
use std::path::Path;
use tokio::time::timeout;

const ISSUES: &str = "/api/board/issues";
const DECISIONS: &str = "/api/board/decisions";
const UNAVAILABLE: Problem = Problem::new(503, "The committed Board is unavailable");
pub(super) const UNCONFIRMED: Problem = Problem::new(
    503,
    "The Board save could not be confirmed. Reload the Board before trying again.",
);
const INVALID_ID: Problem = Problem::new(400, "id: An id is 1-64 letters, digits or _ . : -");
const INVALID_QUERY: Problem = Problem::new(400, "Invalid Board query");
const MAX_BOARD_BODY: usize = 1024 * 1024;

pub(super) struct WriteRoute {
    kind: WriteKind,
    id: Option<String>,
}

enum WriteKind {
    Card(Kind),
    Decision(DecisionKind),
}

impl WriteRoute {
    pub(super) fn at(method: &Method, uri: &Uri) -> Option<Result<Self, Problem>> {
        let path = uri.path();
        if *method == Method::POST {
            let kind = match path {
                ISSUES => Some(WriteKind::Card(Kind::Create)),
                DECISIONS => Some(WriteKind::Decision(DecisionKind::Add)),
                _ => None,
            };
            if let Some(kind) = kind {
                return Some(Ok(Self { kind, id: None }));
            }
        }
        let (kind, id) = write_target(method, path)?;
        if id.is_empty() || id.contains('/') {
            return None;
        }
        Some(
            path_component(id, 64 * 3)
                .map(|id| Self { kind, id: Some(id) })
                .ok_or(INVALID_ID),
        )
    }
}

fn write_target<'a>(method: &Method, path: &'a str) -> Option<(WriteKind, &'a str)> {
    if let Some(tail) = path.strip_prefix("/api/board/issues/") {
        return match *method {
            Method::PATCH => Some((WriteKind::Card(Kind::Edit), tail)),
            Method::POST => Some((WriteKind::Card(Kind::Track), tail.strip_suffix("/track")?)),
            _ => None,
        };
    }
    let tail = path.strip_prefix("/api/board/decisions/")?;
    let (kind, id) = match *method {
        Method::PATCH => (DecisionKind::Note, tail),
        Method::POST if tail.ends_with("/choose") => {
            (DecisionKind::Choose, tail.strip_suffix("/choose")?)
        }
        Method::POST => (DecisionKind::Clear, tail.strip_suffix("/clear")?),
        _ => return None,
    };
    Some((WriteKind::Decision(kind), id))
}

pub(super) enum Route<'a> {
    Exact(&'a str),
    Decision(&'a str),
    List(Option<&'a str>),
    Context,
}

impl<'a> Route<'a> {
    pub(super) fn at(method: &Method, uri: &'a Uri) -> Option<Self> {
        if *method != Method::GET {
            return None;
        }
        if uri.path() == ISSUES {
            return Some(Self::List(uri.query()));
        }
        if uri.path() == "/api/board/issue-context" {
            return Some(Self::Context);
        }
        if let Some(tail) = uri.path().strip_prefix("/api/board/decisions/") {
            return (!tail.is_empty() && !tail.contains('/')).then_some(Self::Decision(tail));
        }
        let tail = uri.path().strip_prefix("/api/board/issues/")?;
        (!tail.is_empty() && !tail.contains('/')).then_some(Self::Exact(tail))
    }

    fn decode(self) -> Result<Request, Problem> {
        match self {
            Self::Exact(id) => path_component(id, 64 * 3)
                .map(Request::Exact)
                .ok_or(INVALID_ID),
            Self::Decision(id) => path_component(id, 64 * 3)
                .map(Request::Decision)
                .ok_or(INVALID_ID),
            Self::List(query) => query_document(query).map(Request::List),
            Self::Context => Ok(Request::Context),
        }
    }
}

enum Request {
    Exact(String),
    Decision(String),
    List(String),
    Context,
}

impl Request {
    fn read(self, root: &Path) -> Result<Result<String, BoardError>, ()> {
        let load = || board::read_issues(root).map_err(|_| ());
        Ok(match self {
            Self::Exact(id) => load()?.exact(&id),
            Self::Decision(id) => return board::read_decision(root, &id, true).map_err(|_| ()),
            Self::List(query) => {
                let board = load()?;
                let roster = primary_employee_names(root).map_err(|_| ())?;
                board.list(&query, &roster, None)
            }
            Self::Context => return primary_issue_context(root).map(Ok).map_err(|_| ()),
        })
    }
}

impl Office {
    pub(super) async fn office_board(
        &self,
        route: Route<'_>,
        proof: BrowserHeaders<'_>,
    ) -> Result<Reply, Problem> {
        let browser = self.board_owner(proof).await?;
        let request = route.decode()?;
        let output = self
            .reader
            .read_from(move |root| request.read(root))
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
        if matches!(
            std::env::var("REVERIE_MULTIUSER").as_deref(),
            Ok("1" | "true")
        ) {
            return Err(Problem::new(
                409,
                "Use the company console for the Board in separate-workspace mode",
            ));
        }
        Ok(browser)
    }

    pub(super) async fn board_writer(
        &self,
        proof: BrowserHeaders<'_>,
    ) -> Result<CurrentStatus, Problem> {
        if !proof.same_origin {
            return Err(Problem::ORIGIN);
        }
        self.board_owner(proof).await
    }

    pub(super) async fn write_board(
        &self,
        route: WriteRoute,
        browser: CurrentStatus,
        request: HttpRequest<Incoming>,
    ) -> Result<Reply, Problem> {
        let body = read_json_body(request, MAX_BOARD_BODY).await?;
        let wire = std::str::from_utf8(&body)
            .map_err(|_| Problem::new(400, "Invalid Office JSON request"))?;
        let command = match OwnedChange::parse(route.kind, wire, self.structured_decision_writes) {
            Ok(command) => command,
            Err(error) => return board_reply(Err(error)),
        };
        let output = run_account_with_timeout(&self.auth, UNCONFIRMED, move |auth| {
            auth.write_board_change(browser, command.borrow(), route.id.as_deref())
        })
        .await?;
        board_reply(output)
    }
}

enum OwnedChange {
    Card(Command),
    Decision(DecisionCommand),
}

impl OwnedChange {
    fn parse(kind: WriteKind, wire: &str, enabled: bool) -> Result<Self, BoardError> {
        match kind {
            WriteKind::Card(kind) => Command::parse(kind, wire, true).map(Self::Card),
            WriteKind::Decision(kind) => Self::decision(kind, wire, enabled).map(Self::Decision),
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

    fn borrow(&self) -> OwnerChange<'_> {
        match self {
            Self::Card(command) => OwnerChange::Card(command),
            Self::Decision(command) => OwnerChange::Decision(command),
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
    let mut query = Map::new();
    for pair in raw
        .unwrap_or_default()
        .split('&')
        .filter(|pair| !pair.is_empty())
    {
        let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
        let key = query_component(key)?;
        let value = Value::String(query_component(value)?);
        match query.entry(key) {
            serde_json::map::Entry::Vacant(entry) => {
                entry.insert(value);
            }
            serde_json::map::Entry::Occupied(mut entry) => {
                let slot = entry.get_mut();
                if let Value::Array(repeated) = slot {
                    repeated.push(value);
                } else {
                    let first = std::mem::replace(slot, Value::Null);
                    *slot = Value::Array(vec![first, value]);
                }
            }
        }
    }
    Ok(Value::Object(query).to_string())
}

fn query_component(raw: &str) -> Result<String, Problem> {
    path_component(&raw.replace('+', " "), raw.len()).ok_or(INVALID_QUERY)
}
