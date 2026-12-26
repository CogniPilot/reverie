//! Signed worker posting shares the Office chat writer and publication guard.
use super::{Scope, Workers, chat_path, denied, path_id, unavailable};
use crate::{
    office_http::{Reply, json_reply, read_json_body, response},
    owner_identity::now_ms,
};
use hyper::{HeaderMap, Method, Request, Uri, body::Incoming};
use reverie_store::chat_database::office_rooms::{EmployeeDraft, EmployeePost, LiveChat};
use serde_json::json;
use std::sync::Arc;
use tokio::sync::Mutex;

const MAX_DRAFT: usize = 64 * 1024;

pub(in crate::office_http) struct Target(Option<String>);

impl Target {
    pub(in crate::office_http) fn at(
        method: &Method,
        uri: &Uri,
        headers: &HeaderMap,
    ) -> Option<Self> {
        if *method != Method::POST {
            return None;
        }
        let path = uri.path();
        let worker_only = path.starts_with("/api/v1/chatrooms/");
        if !worker_only && !super::super::worker_headers_present(headers) {
            return None;
        }
        let room = chat_path(path)?
            .strip_prefix('/')?
            .strip_suffix("/messages")?;
        if room.contains('/') {
            return None;
        }
        Some(Self(path_id(room, 100)))
    }
}

impl Workers {
    pub(in crate::office_http) async fn post_chat(
        &self,
        target: Target,
        request: Request<Incoming>,
        scheme: &'static str,
        writer: Arc<Mutex<LiveChat>>,
    ) -> Reply {
        let (presented, admission) = match self.admit_write(request.headers(), scheme).await {
            Ok(value) => value,
            Err(reason) => return reason.reply(),
        };
        let Some(room) = target.0 else {
            return invalid();
        };
        if request.uri().query().is_some_and(|query| !query.is_empty()) {
            return invalid();
        }
        let bytes = match read_json_body(request, MAX_DRAFT).await {
            Ok(bytes) => bytes,
            Err(problem) => return problem.reply(),
        };
        let Ok(draft) = serde_json::from_slice::<EmployeeDraft>(&bytes) else {
            return invalid();
        };
        if !draft.valid() {
            return invalid();
        }
        self.dispatch(move |runtime| {
            let scope = Scope::new(runtime, &presented, admission);
            scope.post(&writer, &room, draft)
        })
        .await
    }
}

impl Scope<'_> {
    fn post(&self, writer: &Mutex<LiveChat>, room: &str, draft: EmployeeDraft) -> Reply {
        let Some((provider, Some(caller))) = self.observe(|pane| self.caller(pane)) else {
            return if self.current() {
                super::super::reconnecting()
            } else {
                denied()
            };
        };
        let Ok(mut writer) = writer.try_lock() else {
            return unavailable();
        };
        let posted = writer.append_employee(room, &caller, draft, now_ms() as i64, || {
            self.same_live_provider(&provider)
        });
        posted.map_or_else(|_| unavailable(), result)
    }
}

fn result(post: EmployeePost) -> Reply {
    match post {
        EmployeePost::Saved(payload) => {
            response(200, format!(r#"{{"success":true,"data":{payload}}}"#))
        }
        EmployeePost::Crossed(payload) => response(409, payload.get().to_owned()),
        EmployeePost::Invalid(payload) => {
            let payload: serde_json::Value =
                serde_json::from_str(payload.get()).unwrap_or_default();
            failure(
                400,
                "INVALID_INPUT",
                payload["error"]
                    .as_str()
                    .unwrap_or("Invalid chat message or recipients"),
            )
        }
        EmployeePost::Missing => failure(404, "NOT_FOUND", "No visible chatroom"),
        EmployeePost::Forbidden => failure(
            403,
            "FORBIDDEN",
            "Posting is disabled for this room membership",
        ),
        EmployeePost::Refused => failure(
            409,
            "CONFLICT",
            "The channel or posting authority changed. Read the room and try again.",
        ),
        EmployeePost::Held => failure(
            503,
            "POST_UNCONFIRMED",
            "Check the channel for the post before sending it again",
        ),
    }
}

fn invalid() -> Reply {
    failure(
        400,
        "INVALID_INPUT",
        "Send a text draft with valid room and reply references",
    )
}

fn failure(status: u16, code: &str, error: &str) -> Reply {
    json_reply(
        status,
        &json!({"success":false,"errorCode":code,"error":error}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_worker_post_keeps_the_browser_path_and_body_authority_separate() {
        let headers = HeaderMap::new();
        let path = |value: &str| value.parse::<Uri>().unwrap();
        assert!(Target::at(&Method::POST, &path("/api/chatrooms/r/messages"), &headers).is_none());
        assert!(
            Target::at(
                &Method::POST,
                &path("/api/v1/chatrooms/r/messages"),
                &headers
            )
            .is_some()
        );
        assert!(
            Target::at(
                &Method::POST,
                &path("/api/v1/chatrooms/r/messages/m/read-ack"),
                &headers
            )
            .is_none()
        );
        let mut headers = headers;
        headers.insert("x-reverie-parent-session", "worker".parse().unwrap());
        assert!(Target::at(&Method::POST, &path("/api/chatrooms/r/messages"), &headers).is_some());
        let forged = br#"{"text":"text","from":{"kind":"user","mark":"owner_typed"}}"#;
        assert!(serde_json::from_slice::<EmployeeDraft>(forged).is_err());
    }
}
