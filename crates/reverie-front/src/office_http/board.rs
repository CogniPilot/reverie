//! Standalone Office reads over the committed Board.
use super::{
    BrowserHeaders, Office, Problem, Reply, headers::path_component, json_reply, serialize_success,
};
use crate::{
    owner_identity::{self, now_ms},
    owner_sessions::SESSION_LOCK_WAIT,
};
use hyper::{Method, Uri};
use reverie_contracts::board_issues::BoardError;
use reverie_store::{
    board,
    owner_account::office_identity::{Role, primary_employee_names},
};
use serde_json::{Map, Value, json, value::RawValue};
use std::path::Path;
use tokio::time::timeout;

const ISSUES: &str = "/api/board/issues";
const UNAVAILABLE: Problem = Problem::new(503, "The committed Board is unavailable");
const INVALID_ID: Problem = Problem::new(400, "id: An id is 1-64 letters, digits or _ . : -");
const INVALID_QUERY: Problem = Problem::new(400, "Invalid Board query");

pub(super) enum Route<'a> {
    Exact(&'a str),
    List(Option<&'a str>),
}

impl<'a> Route<'a> {
    pub(super) fn at(method: &Method, uri: &'a Uri) -> Option<Self> {
        if *method != Method::GET {
            return None;
        }
        if uri.path() == ISSUES {
            return Some(Self::List(uri.query()));
        }
        let tail = uri.path().strip_prefix("/api/board/issues/")?;
        (!tail.is_empty() && !tail.contains('/')).then_some(Self::Exact(tail))
    }

    fn decode(self) -> Result<Request, Problem> {
        match self {
            Self::Exact(id) => path_component(id, 64 * 3)
                .map(Request::Exact)
                .ok_or(INVALID_ID),
            Self::List(query) => query_document(query).map(Request::List),
        }
    }
}

enum Request {
    Exact(String),
    List(String),
}

impl Request {
    fn read(self, root: &Path) -> Result<Result<String, BoardError>, ()> {
        let board = board::read_issues(root).map_err(|_| ())?;
        Ok(match self {
            Self::Exact(id) => board.exact(&id),
            Self::List(query) => {
                let roster = primary_employee_names(root).map_err(|_| ())?;
                board.list(&query, &roster, None)
            }
        })
    }
}

impl Office {
    pub(super) async fn office_board(
        &self,
        route: Route<'_>,
        proof: BrowserHeaders<'_>,
    ) -> Result<Reply, Problem> {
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
        match output {
            Ok(value) => serialize_success(RawValue::from_string(value).map_err(|_| UNAVAILABLE)?),
            Err(error) => Ok(json_reply(
                error.status,
                &json!({"success":false, "error":error.message}),
            )),
        }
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
