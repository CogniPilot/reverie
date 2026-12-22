//! Admit the current Office seat before granting it a personal conversation.
use super::{
    CurrentStatus, LiveChat, Office, Problem, Reply, Role, UNAVAILABLE, Write, WritingAuthority,
    read_json_body, serialize_success,
};
use hyper::{Request, body::Incoming};
use reverie_application::office_sessions::{Seat, observe_seat};
use reverie_core::chat_message::trim;
use reverie_store::chat_database::office_rooms::DirectOpened;
use serde::{Deserialize, Serialize};
use std::path::Path;

const NOT_FOUND: Problem = Problem::new(404, "Session not found");
pub(super) const UNCONFIRMED: Problem = Problem::new(
    503,
    "The conversation is unconfirmed. Check your direct messages before trying again",
);

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct OpenDraft {
    session_id: String,
}

impl Office {
    pub(in crate::office_http::rooms) async fn open_direct(
        &self,
        browser: CurrentStatus,
        request: Request<Incoming>,
    ) -> Result<Reply, Problem> {
        if browser.scope != "owner" || browser.account.identity.role != Role::Owner {
            return Err(Problem::new(
                403,
                "Only the primary owner starts a direct conversation",
            ));
        }
        let body = read_json_body(request, 1024).await?;
        let draft: OpenDraft =
            serde_json::from_slice(&body).map_err(|_| Problem::new(400, "Send a session ID"))?;
        let units = draft.session_id.encode_utf16().collect::<Vec<_>>();
        let id = trim(&units);
        if !(1..=100).contains(&id.len()) {
            return Err(Problem::new(400, "Invalid session ID"));
        }
        let id = String::from_utf16(id).map_err(|_| Problem::new(400, "Invalid session ID"))?;
        if id == "user" || id.contains(['/', '\\', '\0']) {
            return Err(Problem::new(400, "Invalid session ID"));
        }
        self.execute_chat_write(id, browser, Write::OpenDirect)
            .await
    }
}

/// The open session a primary-Office conversation may be started with, by the name the
/// console knows it by. A session of another Office's owner is not one of them.
fn open_peer(root: &Path, session: &str) -> Result<Option<Seat>, Problem> {
    let seat = observe_seat(root, session).map_err(|_| UNAVAILABLE)?;
    Ok(seat.filter(|seat| seat.saved.binding.owner().is_none()))
}

impl WritingAuthority<'_> {
    pub(super) fn open_direct(&self, writer: &mut LiveChat) -> Result<Reply, Problem> {
        let peer = open_peer(writer.root(), self.target)?.ok_or(NOT_FOUND)?;
        let name = peer.name().encode_utf16().collect::<Vec<_>>();
        let name = trim(&name).iter().copied().take(80).collect::<Vec<_>>();
        let result = writer
            .open_primary_direct(
                self.target,
                &name,
                super::now_ms() as i64,
                |root| {
                    let guard = self.sessions.blocking_lock();
                    self.browser_current(root, &guard).then_some(guard)
                },
                |root, guard| {
                    self.browser_current(root, guard)
                        && open_peer(root, self.target)
                            .is_ok_and(|fresh| fresh.as_ref() == Some(&peer))
                },
            )
            .map_err(|_| UNAVAILABLE)?;
        open_reply(self.target, result)
    }
}

fn open_reply(session: &str, outcome: DirectOpened) -> Result<Reply, Problem> {
    let (id, created) = match outcome {
        DirectOpened::Existing(id) => (id, false),
        DirectOpened::Created(id) => (id, true),
        DirectOpened::Refused(reason) => {
            return Ok(super::json_reply(
                409,
                &serde_json::json!({
                    "success":false, "errorCode":"CONFLICT", "error":reason
                }),
            ));
        }
        DirectOpened::Changed => {
            return Err(Problem::new(
                409,
                "The session or conversation changed. Check the Office before trying again",
            ));
        }
        DirectOpened::Held => return Err(UNCONFIRMED),
    };
    #[derive(Serialize)]
    #[serde(rename_all = "camelCase")]
    struct Opened<'a> {
        id: String,
        dm: [&'a str; 2],
        created: bool,
    }
    serialize_success(Opened {
        id,
        dm: ["user", session],
        created,
    })
}
