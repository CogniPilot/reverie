//! Recent chat policies over a projection of the Office's live room window.
use super::main_state::OfficeMainStateProblem;
use napi::bindgen_prelude::{Function, Utf16String};
use napi_derive::napi;
use reverie_contracts::{chat_message, chat_post, chat_room, js_json};
use reverie_core::chat_interaction::{ordered_pins, poll_open};
use reverie_core::chat_room::{avatar_url, normalize_icon};
use reverie_core::chat_window::{
    Cursor, MAX_MESSAGES_PER_ROOM, Message, OwnerHistory, RoomAccess, Sender, crossing,
    owner_history_after, recent_indices, room_access, unread_page,
};
use reverie_core::ids::NativeOperationId;
use reverie_store::chat_retired;
use std::path::Path;

#[napi(object)]
pub struct OfficePreparedPost {
    pub envelope: String,
    pub text: Option<Utf16String>,
}

#[napi]
pub fn office_chat_room_command(request: String) -> napi::Result<String> {
    chat_room::execute(&request).map_err(|error| napi::Error::from_reason(error.to_string()))
}

#[napi]
pub fn office_read_chat_retirement(path: String) -> napi::Result<Option<String>> {
    chat_retired::read_wire(Path::new(&path))
        .map_err(|error| napi::Error::from_reason(error.code()))
}

#[napi]
pub fn office_publish_chat_retirement(
    path: String,
    wire: String,
    expected: Option<String>,
) -> Option<OfficeMainStateProblem> {
    chat_retired::publish(Path::new(&path), expected.as_deref(), &wire)
        .err()
        .map(Into::into)
}

#[napi]
pub fn office_chat_interaction(request: String) -> napi::Result<String> {
    chat_message::interaction_command(&request)
        .map_err(|error| napi::Error::from_reason(error.to_string()))
}

#[napi]
pub fn office_chat_poll_open(closed: bool, expires: Option<f64>, now: f64) -> bool {
    poll_open(closed, expires, now)
}

#[napi]
pub fn office_chat_window_size() -> u32 {
    MAX_MESSAGES_PER_ROOM
}

#[napi]
pub fn office_chat_pinned_indices(times: Vec<Option<f64>>) -> napi::Result<Vec<u32>> {
    positions(ordered_pins(&times))
}

#[napi]
pub fn office_chat_normalize_icon(raw: Utf16String) -> Option<Utf16String> {
    normalize_icon(&raw).map(|icon| Utf16String::from(icon.to_vec()))
}

#[napi]
pub fn office_agent_avatar_url(raw: Utf16String) -> bool {
    avatar_url(&raw)
}

pub(super) fn new_chat_id() -> Result<String, String> {
    crate::random::<16>()
        .map(|bytes| {
            NativeOperationId::from_random_bytes(bytes)
                .as_str()
                .to_owned()
        })
        .map_err(|error| error.to_string())
}

#[napi]
pub fn office_chat_prepare_post(
    request: String,
    text: Utf16String,
    observe: Function<'_, String, Option<String>>,
) -> napi::Result<OfficePreparedPost> {
    chat_post::compose(
        &request,
        &text,
        |target| {
            let mut encoded = String::new();
            js_json::quote(&mut encoded, target);
            observe
                .call(encoded)?
                .map(|raw| {
                    chat_post::reply_evidence(&raw)
                        .map_err(|error| napi::Error::from_reason(error.to_string()))
                })
                .transpose()
        },
        || new_chat_id().map_err(napi::Error::from_reason),
    )
    .map(|post| match post {
        chat_post::PreparedPost::Message { envelope, text } => OfficePreparedPost {
            envelope,
            text: Some(Utf16String::from(text)),
        },
        chat_post::PreparedPost::Refused(envelope) => OfficePreparedPost {
            envelope,
            text: None,
        },
    })
    .map_err(|error| match error {
        chat_post::Error::Wire(error) => napi::Error::from_reason(error.to_string()),
        chat_post::Error::Effect(error) => error,
    })
}

#[napi]
pub fn office_chat_room_access(
    can_see_company: bool,
    agent: bool,
    joined: bool,
    public: bool,
) -> String {
    match room_access(can_see_company, agent, joined, public) {
        RoomAccess::Read => "read",
        RoomAccess::Hidden => "hidden",
        RoomAccess::JoinFirst => "join-first",
    }
    .to_owned()
}

#[napi(object)]
pub struct OfficeHistoryFacts {
    pub verified: bool,
    pub agent: bool,
    pub parent_header: bool,
    pub service_header: bool,
    pub own_room: bool,
    pub personal_dm: bool,
}

#[napi]
pub fn office_chat_owner_history(facts: OfficeHistoryFacts) -> bool {
    OwnerHistory {
        verified: facts.verified,
        agent: facts.agent,
        parent_header: facts.parent_header,
        service_header: facts.service_header,
        own_room: facts.own_room,
        personal_dm: facts.personal_dm,
    }
    .enabled()
}

#[napi]
pub fn office_chat_history_after(previous: Option<f64>, latest: Option<f64>) -> napi::Result<f64> {
    owner_history_after(previous, latest)
        .ok_or_else(|| napi::Error::from_reason("Invalid committed chat timestamp"))
}

fn positions(indices: Vec<usize>) -> napi::Result<Vec<u32>> {
    indices
        .into_iter()
        .map(|index| {
            u32::try_from(index)
                .map_err(|_| napi::Error::from_reason("Chat message position out of range"))
        })
        .collect()
}

#[napi]
pub fn office_chat_recent(
    times: Vec<f64>,
    since: Option<f64>,
    limit: Option<f64>,
) -> napi::Result<Vec<u32>> {
    positions(recent_indices(&times, since, limit))
}

#[napi(object)]
pub struct OfficeChatSender {
    pub kind: String,
    pub id: Option<String>,
}

impl OfficeChatSender {
    fn sender(&self) -> Sender<'_> {
        match self.kind.as_str() {
            "agent" => self.id.as_deref().map_or(Sender::Other, Sender::Agent),
            "user" | "human" => Sender::Person(self.id.as_deref().unwrap_or("owner")),
            "system" => Sender::System,
            _ => Sender::Other,
        }
    }
}

#[napi(object)]
pub struct OfficeChatMessage {
    pub id: String,
    pub at: f64,
    pub from: OfficeChatSender,
    pub deleted: bool,
}

impl OfficeChatMessage {
    pub(super) fn row(&self) -> Message<'_> {
        Message {
            id: &self.id,
            at: self.at,
            sender: self.from.sender(),
            deleted: self.deleted,
        }
    }
}

#[napi(object)]
pub struct OfficeChatCursor {
    pub message_id: String,
    pub at: f64,
}

#[napi(object)]
pub struct OfficeUnreadPage {
    pub indices: Vec<u32>,
    pub more: bool,
}

#[napi]
pub fn office_chat_unread(
    messages: Vec<OfficeChatMessage>,
    session: String,
    seen: Option<OfficeChatCursor>,
    limit: Option<u32>,
) -> napi::Result<OfficeUnreadPage> {
    let rows: Vec<_> = messages.iter().map(OfficeChatMessage::row).collect();
    let cursor = seen.as_ref().map(|seen| Cursor {
        id: &seen.message_id,
        at: seen.at,
    });
    let page = unread_page(
        &rows,
        &session,
        cursor,
        limit.map_or(usize::MAX, |limit| limit as usize),
    );
    Ok(OfficeUnreadPage {
        indices: positions(page.indices)?,
        more: page.more,
    })
}

#[napi(object)]
pub struct OfficeChatCrossing {
    pub count: u32,
    pub latest: Vec<u32>,
}

#[napi]
pub fn office_chat_crossing(
    messages: Vec<OfficeChatMessage>,
    cursor: String,
    from: OfficeChatSender,
    after: Option<f64>,
) -> napi::Result<Option<OfficeChatCrossing>> {
    let rows: Vec<_> = messages.iter().map(OfficeChatMessage::row).collect();
    crossing(&rows, &cursor, from.sender(), after)
        .map(|found| {
            let count = u32::try_from(found.count)
                .map_err(|_| napi::Error::from_reason("Chat crossing count out of range"))?;
            Ok(OfficeChatCrossing {
                count,
                latest: positions(found.latest)?,
            })
        })
        .transpose()
}
