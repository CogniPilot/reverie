//! Compute Board attention from the listener's current room observations.
mod view;

use crate::board_issues::BoardError;
use reverie_core::chat_interaction::poll_open;
use reverie_core::office_access::relations::{Seat, board_coordinator};
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;
use std::collections::BTreeMap;

const OWNER_VOTE: &str = "user";
pub const WAITING_PATH: &str = "/api/board/waiting";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RoomObservation {
    id: String,
    name: Box<RawValue>,
    archived_at: Option<f64>,
    #[serde(default)]
    members: Vec<Member>,
    #[serde(default)]
    messages: Vec<Message>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Member {
    session_id: String,
    role: Option<String>,
    #[serde(default, deserialize_with = "flag")]
    added_by: bool,
}

#[derive(Deserialize)]
struct Message {
    id: String,
    at: f64,
    text: Option<Box<RawValue>>,
    #[serde(default, deserialize_with = "flag")]
    deleted: bool,
    poll: Option<Poll>,
    pinned: Option<Pin>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Poll {
    question: Box<RawValue>,
    options: Vec<Choice>,
    #[serde(default)]
    multi: bool,
    closes_at: Option<f64>,
    recommended: Option<String>,
    #[serde(default, deserialize_with = "flag")]
    closed: bool,
    votes: BTreeMap<String, Vec<String>>,
}

#[derive(Deserialize)]
struct Choice {
    id: String,
    label: Box<RawValue>,
}

#[derive(Deserialize)]
struct Pin {
    at: f64,
    by: Box<RawValue>,
    kind: Option<String>,
}

impl RoomObservation {
    /// Decode a chat room and verify its identity against the committed row key.
    pub fn from_committed(id: &str, metadata: &str) -> Result<Self, BoardError> {
        let room: Self = parse(metadata)?;
        if room.id != id {
            return Err(BoardError::unavailable());
        }
        Ok(room)
    }

    pub fn active(&self) -> bool {
        self.archived_at.unwrap_or_default() == 0.0
    }

    /// Whether the owner made `session` a coordinator of this live room.
    pub fn coordinates(&self, session: &str) -> bool {
        board_coordinator(
            session,
            !self.active(),
            self.members.iter().map(|member| Seat {
                session_id: &member.session_id,
                role: member.role.as_deref().unwrap_or_default(),
                agent_added: member.added_by,
            }),
        )
    }

    /// The sessions seated in this room.
    pub fn member_sessions(&self) -> Vec<String> {
        self.members
            .iter()
            .map(|member| member.session_id.clone())
            .collect()
    }

    /// Attach the relevant rows from this room's recent window.
    pub fn observe_committed_messages(&mut self, messages: &[String]) -> Result<(), BoardError> {
        self.messages = messages
            .iter()
            .map(|message| parse(message))
            .collect::<Result<_, _>>()?;
        Ok(())
    }

    fn visible_to(&self, session: Option<&str>) -> bool {
        self.active()
            && session.is_none_or(|session| {
                self.members
                    .iter()
                    .any(|member| member.session_id == session)
            })
    }
}

fn flag<'de, D: serde::Deserializer<'de>>(de: D) -> Result<bool, D::Error> {
    let value = <&RawValue>::deserialize(de)?;
    crate::js_json::parse(value.get(), 128)
        .map(|value| crate::js_json::truthy(&value))
        .map_err(|_| serde::de::Error::custom("invalid chat status"))
}

impl Message {
    fn open_poll(&self, now: f64) -> Option<&Poll> {
        self.poll
            .as_ref()
            .filter(|poll| !self.deleted && poll_open(poll.closed, poll.closes_at, now))
    }
}

impl Poll {
    fn owner_votes(&self) -> &[String] {
        self.votes.get(OWNER_VOTE).map_or(&[], Vec::as_slice)
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Decision {
    id: String,
    text: Box<RawValue>,
    at: f64,
    cleared_at: Option<f64>,
}

#[derive(Serialize)]
struct Waiting<'a> {
    count: usize,
    decisions: usize,
    polls: usize,
    items: Vec<WaitingItem<'a>>,
}

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
enum WaitingItem<'a> {
    Decision {
        key: &'a str,
        text: &'a RawValue,
        at: f64,
    },
    Poll {
        key: String,
        text: &'a RawValue,
        at: f64,
        #[serde(rename = "roomId")]
        room_id: &'a str,
        #[serde(rename = "messageId")]
        message_id: &'a str,
    },
}

impl WaitingItem<'_> {
    fn at(&self) -> f64 {
        match self {
            Self::Decision { at, .. } | Self::Poll { at, .. } => *at,
        }
    }
}

/// Read visible open decisions and polls that still need the owner's vote.
pub fn waiting(
    rooms: &str,
    decisions: &str,
    session: Option<&str>,
    now: f64,
    observe: impl FnMut(usize) -> Result<String, BoardError>,
) -> Result<String, BoardError> {
    check_time(now)?;
    waiting_from_rooms(
        &visible_rooms(parse(rooms)?, session, observe)?,
        decisions,
        session,
        now,
    )
}

/// Share the committed projection with a transport that already decoded the rooms.
pub fn waiting_from_rooms(
    rooms: &[RoomObservation],
    decisions: &str,
    session: Option<&str>,
    now: f64,
) -> Result<String, BoardError> {
    check_time(now)?;
    let decisions: Vec<Decision> = parse(decisions)?;
    let mut items: Vec<_> = decisions
        .iter()
        .filter(|decision| decision.cleared_at.unwrap_or_default() == 0.0)
        .map(|decision| WaitingItem::Decision {
            key: &decision.id,
            text: &decision.text,
            at: decision.at,
        })
        .collect();
    let decisions = items.len();
    for room in rooms.iter().filter(|room| room.visible_to(session)) {
        items.extend(room.messages.iter().filter_map(|message| {
            let poll = message.open_poll(now)?;
            poll.owner_votes().is_empty().then(|| WaitingItem::Poll {
                key: format!("{}:{}", room.id, message.id),
                text: &poll.question,
                at: message.at,
                room_id: &room.id,
                message_id: &message.id,
            })
        }));
    }
    items.sort_by(|a, b| newest_first(a.at(), b.at()));
    encode(&Waiting {
        count: items.len(),
        decisions,
        polls: items.len() - decisions,
        items,
    })
}

pub(crate) fn room_projection_from_rooms(
    rooms: &[RoomObservation],
    notes: &str,
    session: Option<&str>,
    now: f64,
) -> Result<String, BoardError> {
    check_time(now)?;
    let notes = parse(notes)?;
    encode(&view::project(rooms, &notes, session, now)?)
}

pub(crate) fn visible_rooms(
    rooms: Vec<RoomObservation>,
    session: Option<&str>,
    mut observe: impl FnMut(usize) -> Result<String, BoardError>,
) -> Result<Vec<RoomObservation>, BoardError> {
    rooms
        .into_iter()
        .enumerate()
        .filter(|(_, room)| room.visible_to(session))
        .map(|(index, mut room)| {
            room.messages = parse(&observe(index)?)?;
            Ok(room)
        })
        .collect()
}

fn check_time(now: f64) -> Result<(), BoardError> {
    if !now.is_finite() {
        return Err(BoardError::unavailable());
    }
    Ok(())
}

fn parse<T: serde::de::DeserializeOwned>(wire: &str) -> Result<T, BoardError> {
    serde_json::from_str(wire).map_err(|_| BoardError::unavailable())
}

fn encode<T: Serialize>(value: &T) -> Result<String, BoardError> {
    serde_json::to_string(value).map_err(|_| BoardError::unavailable())
}

fn newest_first(first: f64, second: f64) -> std::cmp::Ordering {
    second
        .partial_cmp(&first)
        .unwrap_or(std::cmp::Ordering::Equal)
}
