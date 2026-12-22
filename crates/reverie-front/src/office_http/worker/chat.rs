//! Native worker views of the installed chat directory and room window.
mod exact;
mod notices;
mod phone;
mod post;
mod summary;
pub(in crate::office_http::worker) use exact::ExactReads;
pub(in crate::office_http) use exact::Route as ExactRoute;
pub(in crate::office_http) use post::Target as PostTarget;

use super::{Presented, Reply, Scope, Workers, headers, json_reply};
use crate::office_http::response;
use hyper::{HeaderMap, Method, Uri};
use reverie_core::{chat_window, ids::ChatMessageId, office_access::employee::Caller};
use reverie_host::engine_metadata::LiveBoxedProvider;
use reverie_store::chat_database::office_rooms::{
    AgentDeliveryStatus, AgentDirectory, AgentPage, PageSelection, Pins, Presentation,
    agent_delivery_status, agent_directory, agent_page, employee_pins,
};
use serde_json::{Map, Value, json, value::RawValue};
use std::path::Path;

pub(in crate::office_http) enum Route {
    Directory {
        member: Option<String>,
        reply_to: Option<String>,
    },
    Page {
        room: String,
        selection: PageSelection,
    },
    Pins(String),
    DeliveryStatus,
    PhoneStatus,
    Notices(notices::Request),
    TurnSummary(summary::Request),
    Invalid,
}

impl Route {
    pub(in crate::office_http) fn at(method: &Method, uri: &Uri) -> Option<Self> {
        if *method != Method::GET {
            return None;
        }
        let tail = chat_path(uri.path())?;
        if tail.is_empty() {
            return Some(Self::directory(uri.query()));
        }
        if tail == "/delivery-status" {
            return Some(if uri.query().is_none_or(str::is_empty) {
                Self::DeliveryStatus
            } else {
                Self::Invalid
            });
        }
        if tail == "/alert-mode" {
            return Some(if uri.query().is_none_or(str::is_empty) {
                Self::PhoneStatus
            } else {
                Self::Invalid
            });
        }
        if let Some(request) = notices::Request::at(tail, uri.query()) {
            return Some(request.map_or(Self::Invalid, Self::Notices));
        }
        if let Some(request) = summary::Request::at(tail, uri.query()) {
            return Some(Self::TurnSummary(request));
        }
        let (room, action) = tail.strip_prefix('/')?.split_once('/')?;
        if action == "pins" {
            return Some(
                match (path_id(room, 100), uri.query().is_none_or(str::is_empty)) {
                    (Some(id), true) => Self::Pins(id),
                    _ => Self::Invalid,
                },
            );
        }
        matches!(action, "messages" | "unread").then(|| Self::page(room, action, uri.query()))
    }

    fn directory(raw: Option<&str>) -> Self {
        let Some(mut query) = headers::form_arguments(raw) else {
            return Self::Invalid;
        };
        let (Ok(member), Ok(reply_to)) =
            (field(&mut query, "member"), field(&mut query, "replyTo"))
        else {
            return Self::Invalid;
        };
        if reply_to.as_ref().is_some_and(|target| {
            member.as_deref() != Some("self")
                || ChatMessageId::parse(&target.to_ascii_lowercase()).is_err()
        }) {
            return Self::Invalid;
        }
        Self::Directory { member, reply_to }
    }

    fn page(room: &str, action: &str, raw: Option<&str>) -> Self {
        let Some(room) = path_id(room, 100) else {
            return Self::Invalid;
        };
        let Some(query) = headers::form_arguments(raw) else {
            return Self::Invalid;
        };
        let limit = headers::query_number(query.get("limit"));
        let selection = match chat_window::read_plan(
            action == "unread",
            true,
            query.contains_key("since"),
            limit,
        ) {
            chat_window::ReadPlan::Recent { limit } => PageSelection::Recent {
                since: headers::query_number(query.get("since")),
                limit,
            },
            chat_window::ReadPlan::Unread { limit } => PageSelection::Unread { limit },
            _ => return Self::Invalid,
        };
        Self::Page { room, selection }
    }

    fn read(self, root: &Path, actor: Caller) -> Observation {
        match self {
            Self::Directory { member, reply_to } => {
                agent_directory(root, &actor, member.as_deref(), reply_to.as_deref()).map_or_else(
                    |_| Observation::Reply(unavailable()),
                    Observation::Directory,
                )
            }
            Self::Page { room, selection } => {
                match agent_page(root, &actor, &room, selection, presentation()) {
                    Ok(Some(page)) => Observation::Page(Box::new(page), actor),
                    Ok(None) => Observation::Reply(json_reply(
                        404,
                        &json!({"success": false, "error": "No visible chatroom"}),
                    )),
                    Err(_) => Observation::Reply(unavailable()),
                }
            }
            Self::DeliveryStatus => agent_delivery_status(root, &actor)
                .map_or_else(|_| Observation::Reply(unavailable()), Observation::Delivery),
            Self::Pins(room) => {
                match employee_pins(root, &actor, &room, presentation().owner_evidence) {
                    Ok(Some(pins)) => Observation::Pins(pins),
                    Ok(None) => Observation::Reply(json_reply(
                        404,
                        &json!({"success": false, "error": "No visible chatroom"}),
                    )),
                    Err(_) => Observation::Reply(unavailable()),
                }
            }
            Self::PhoneStatus => Observation::Reply(phone::status(root, &actor)),
            Self::Notices(request) => request.read(root, actor),
            Self::TurnSummary(request) => request.read(root, actor),
            Self::Invalid => Observation::Reply(json_reply(
                400,
                &json!({"success":false, "error":"Invalid Office chat request"}),
            )),
        }
    }
}

fn chat_path(path: &str) -> Option<&str> {
    path.strip_prefix("/api/chatrooms")
        .or_else(|| path.strip_prefix("/api/v1/chatrooms"))
}

fn path_id(raw: &str, max_units: usize) -> Option<String> {
    headers::path_component(raw, max_units * 9)
        .filter(|id| (1..=max_units).contains(&id.encode_utf16().count()) && !id.contains('/'))
}

fn field(query: &mut Map<String, Value>, name: &str) -> Result<Option<String>, ()> {
    match query.remove(name) {
        Some(Value::String(value)) => Ok(Some(value)),
        None => Ok(None),
        _ => Err(()),
    }
}

fn presentation() -> Presentation {
    Presentation {
        owner_evidence: std::env::var_os("REVERIE_OWNER_CODING_EVIDENCE")
            .is_none_or(|mode| mode == "enabled"),
        phone_at: crate::office_http::admin_phone_wake().then(crate::owner_identity::now_ms),
    }
}

enum Observation {
    Directory(AgentDirectory),
    Page(Box<AgentPage>, Caller),
    Delivery(AgentDeliveryStatus),
    Pins(Pins),
    Notices(Box<reverie_store::chat_database::office_rooms::AgentNoticePage>),
    Summary(Box<reverie_store::chat_database::office_rooms::AgentHookSummary>),
    Reply(Reply),
}

impl Observation {
    fn finish(self, scope: &Scope<'_>, provider: &LiveBoxedProvider) -> Reply {
        if !scope.current() {
            return denied();
        }
        let root = &scope.runtime.root;
        match self {
            Self::Directory(directory) => chat_reply(directory.finish(root)),
            Self::Page(page, actor) => chat_reply(page.finish(root, &actor, || scope.current())),
            Self::Delivery(delivery) => chat_reply(delivery.finish(root, || scope.current())),
            Self::Pins(pins) => {
                chat_reply(pins.finish(root, || scope.same_live_provider(provider)))
            }
            Self::Notices(notices) => {
                chat_reply(notices.finish(root, crate::owner_identity::now_ms(), || {
                    scope.same_live_provider(provider)
                }))
            }
            Self::Summary(summary) => {
                chat_reply(summary.finish(root, crate::owner_identity::now_ms(), || {
                    scope.same_live_provider(provider)
                }))
            }
            Self::Reply(reply) => reply,
        }
    }
}

fn chat_reply(result: Result<Option<Box<RawValue>>, reverie_store::chat_database::Error>) -> Reply {
    match result {
        Ok(Some(payload)) => response(200, format!(r#"{{"success":true,"data":{payload}}}"#)),
        Ok(None) => json_reply(
            409,
            &json!({"success":false, "error":"Chat room changed; read again"}),
        ),
        Err(_) => unavailable(),
    }
}

impl Workers {
    pub(in crate::office_http) async fn chat(
        &self,
        route: Route,
        headers: &HeaderMap,
        scheme: &'static str,
    ) -> Reply {
        let Some(presented) = Presented::read(headers) else {
            return denied();
        };
        self.dispatch(move |runtime| {
            let Some(admission) = runtime.admit(scheme, &presented) else {
                return denied();
            };
            Scope::new(runtime, &presented, admission).chat_page(route)
        })
        .await
    }
}

impl Scope<'_> {
    fn chat_page(&self, route: Route) -> Reply {
        let observation = self.observe(|pane| {
            self.caller(pane).map_or_else(
                || Observation::Reply(denied()),
                |actor| route.read(&self.runtime.root, actor),
            )
        });
        match observation {
            Some((provider, result)) => result.finish(self, &provider),
            None if self.current() => super::reconnecting(),
            None => denied(),
        }
    }
}

fn denied() -> Reply {
    json_reply(
        403,
        &json!({"success":false,"error":"An agent session is required"}),
    )
}

fn unavailable() -> Reply {
    json_reply(
        503,
        &json!({"success":false,"error":"Office chat is unavailable"}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_uses_only_the_authenticated_worker_scope() {
        let get = |path: &str| Route::at(&Method::GET, &path.parse::<Uri>().unwrap());
        for path in [
            "/api/chatrooms/delivery-status",
            reverie_contracts::chat_delivery_status::PATH,
        ] {
            assert!(matches!(get(path), Some(Route::DeliveryStatus)));
        }
        assert!(matches!(
            get("/api/v1/chatrooms/delivery-status?sessionId=another"),
            Some(Route::Invalid)
        ));
        assert!(
            Route::at(
                &Method::POST,
                &"/api/chatrooms/delivery-status".parse().unwrap()
            )
            .is_none()
        );
    }

    #[test]
    fn worker_chat_routes_match_existing_client_paths_and_reject_invalid_cursors() {
        let get = |path: &str| Route::at(&Method::GET, &path.parse::<Uri>().unwrap());
        assert!(matches!(
            get("/api/v1/chatrooms?member=self"),
            Some(Route::Directory { .. })
        ));
        assert!(matches!(
            get("/api/chatrooms/room-1/unread?limit=10"),
            Some(Route::Page {
                selection: PageSelection::Unread { limit: 10 },
                ..
            })
        ));
        assert!(matches!(
            get("/api/chatrooms/room-1/unread?since=10"),
            Some(Route::Invalid)
        ));
        assert!(matches!(
            get("/api/chatrooms?replyTo=x&replyTo=y"),
            Some(Route::Invalid)
        ));
        assert!(matches!(
            get("/api/v1/chatrooms/room-1/pins"),
            Some(Route::Pins(id)) if id == "room-1"
        ));
        assert!(matches!(
            get("/api/chatrooms/room-1/pins?member=other"),
            Some(Route::Invalid)
        ));
        assert!(get("/api/office/rooms/room-1").is_none());
    }
}
