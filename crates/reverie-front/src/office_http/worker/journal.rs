//! Journal routes scoped to the proven employee seat.
mod mutation;
pub(in crate::office_http) use mutation::WriteRoute;

use super::{Reply, denied, headers, json_reply, unavailable};
use hyper::{Method, Uri};
use reverie_core::office_access::employee::Caller;
use reverie_store::employee_journal::{AgentRequest, Journal, ScopedAgentRead};
use serde_json::json;
use std::path::Path;

pub(in crate::office_http) enum Route {
    Receipt(String),
    Brief,
    Query(AgentRequest),
    Invalid,
}

pub(super) enum Read {
    Ready(Reply),
    Scoped(ScopedAgentRead),
}

impl Read {
    pub(super) fn finish(self, root: &Path) -> Reply {
        match self {
            Self::Ready(reply) => reply,
            Self::Scoped(read) if read.current(root) => {
                super::super::response(read.reply.status, read.reply.body)
            }
            Self::Scoped(_) => unavailable(),
        }
    }
}

impl Route {
    pub(in crate::office_http) fn at(method: &Method, uri: &Uri) -> Option<Self> {
        if *method != Method::GET {
            return None;
        }
        match uri.path() {
            "/api/agent/memory-brief" => return Some(Self::brief(uri.query())),
            "/api/agent/journal/map" => return Some(Self::query("map", uri.query())),
            "/api/agent/journal/recall" => return Some(Self::query("recall", uri.query())),
            "/api/agent/journal/source" => return Some(Self::query("source", uri.query())),
            _ => {}
        }
        let turn = uri.path().strip_prefix("/api/agent/journal/receipt/")?;
        (!turn.contains('/'))
            .then(|| Self::Receipt(headers::path_component(turn, 1600).unwrap_or_default()))
    }

    fn brief(query: Option<&str>) -> Self {
        if query.is_none_or(str::is_empty) {
            Self::Brief
        } else {
            Self::Invalid
        }
    }

    fn query(operation: &str, raw: Option<&str>) -> Self {
        if raw.is_some_and(|query| query.len() > 8 * 1024) {
            return Self::Invalid;
        }
        let Some(input) = headers::form_arguments(raw) else {
            return Self::Invalid;
        };
        let command = json!({ "operation": operation, "input": input }).to_string();
        AgentRequest::decode(&command).map_or(Self::Invalid, Self::Query)
    }

    pub(super) fn read(self, root: &Path, caller: &Caller) -> Read {
        let now = super::super::owner_identity::now_ms()
            .try_into()
            .unwrap_or(i64::MAX);
        Read::Ready(match self {
            Self::Receipt(turn) => {
                Journal::agent_receipt(&root.join("employee-journal.db"), caller, turn, now)
                    .map_or_else(
                        |_| unavailable(),
                        |result| super::super::response(result.status, result.body),
                    )
            }
            Self::Brief => match Journal::agent_startup_brief(root, caller, now) {
                Ok(Some(brief)) => return Read::Scoped(brief),
                Ok(None) => denied(),
                Err(_) => unavailable(),
            },
            Self::Query(request) => match Journal::agent_query(root, caller, &request, now) {
                Ok(read) => return Read::Scoped(read),
                Err(_) => unavailable(),
            },
            Self::Invalid => invalid(),
        })
    }
}

fn invalid() -> Reply {
    json_reply(
        400,
        &json!({"success":false,"error":"invalid journal request","errorCode":"JOURNAL_INVALID"}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_journal_query_uses_the_installed_request_validator() {
        let route = |path: &str| Route::at(&Method::GET, &path.parse::<Uri>().unwrap());
        for path in [
            "/api/agent/journal/map?before=50&project=build",
            "/api/agent/journal/recall?q=release+gate&roomId=engineering",
            "/api/agent/journal/source?roomId=room-1&messageId=m%2D3",
        ] {
            assert!(matches!(route(path), Some(Route::Query(_))), "{path}");
        }
        for path in [
            "/api/agent/journal/map?before=1&before=2",
            "/api/agent/journal/recall?q=find&employeeId=someone",
            "/api/agent/journal/source?roomId=room-1",
            "/api/agent/journal/source?roomId=room-1&messageId=%FF",
        ] {
            assert!(matches!(route(path), Some(Route::Invalid)), "{path}");
        }
        assert!(Route::at(&Method::POST, &Uri::from_static("/api/agent/journal/map")).is_none());
    }
}
