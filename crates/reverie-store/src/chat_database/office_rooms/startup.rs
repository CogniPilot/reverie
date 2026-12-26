//! Committed unread requests for the authenticated agent's startup context.
#[cfg(test)]
mod tests;

use super::{
    ChatProof, Error, MAX_ROW_BYTES,
    agent_messages::AgentRoom as Room,
    notice_read::{Budget, Notices},
    pages::NoticeAudience,
    phone,
    proof::revision,
    read_catalog, visit_rooms,
};
use crate::{
    chat_cursors::{CursorFile, Mark, Snapshot},
    chat_pending_delivery::{State as DeliveryState, Store as DeliveryStore},
    employee_journal::STARTUP_POINTERS,
};
use reverie_contracts::js_json::{self, Value};
use reverie_core::{
    chat_delivery::{self, AlertMode, Message as Delivery, Sender},
    chat_window::MAX_MESSAGES_PER_ROOM,
    mentions::{Matcher, MessageText},
    office_access::employee::Caller,
};
use rusqlite::{Connection, Statement, params};
use serde::Deserialize;
use serde_json::value::RawValue;
use std::{collections::HashMap, path::Path};

const MAX_ROWS: usize = 2_000;
const MAX_BYTES: usize = 8 * 1024 * 1024;

pub(crate) struct UnreadRequest {
    pub room_id: String,
    pub message_id: String,
    pub state: &'static str,
}

#[derive(Default)]
pub(crate) struct Unread {
    pub requests: Vec<UnreadRequest>,
    pub total: usize,
    pub bounded: bool,
    pub proof: ChatProof,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Message {
    id: String,
    room_id: String,
    at: f64,
    from: Author,
    to: To,
    text: Option<Box<RawValue>>,
    deleted: Option<Box<RawValue>>,
    edited: Option<Box<RawValue>>,
    reply_to: Option<String>,
    #[serde(default)]
    also_answers: Vec<String>,
    #[serde(skip)]
    revision: [u8; 32],
    #[serde(skip)]
    resolved: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Author {
    kind: String,
    session_id: Option<String>,
    employee_id: Option<String>,
    mark: Option<String>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum To {
    Channel(String),
    Members(Vec<String>),
}

impl Message {
    fn mine(&self, caller: &Caller) -> bool {
        self.from.kind == "agent"
            && (self.from.session_id.as_deref() == Some(caller.session())
                || self.from.employee_id.as_deref() == Some(caller.employee()))
    }

    fn authored_by_current_seat(&self, caller: &Caller) -> bool {
        self.from.kind == "agent"
            && self.from.session_id.as_deref() == Some(caller.session())
            && self
                .from
                .employee_id
                .as_deref()
                .is_none_or(|id| id == caller.employee())
    }

    fn delivery<'a>(&'a self, text: &'a [u16]) -> Option<Delivery<'a>> {
        let sender = match self.from.kind.as_str() {
            "user" => Sender::User {
                verified_owner: matches!(
                    self.from.mark.as_deref(),
                    Some("owner_typed" | "owner_spoken")
                ),
            },
            "agent" => Sender::Agent(self.from.session_id.as_deref()?),
            "system" => Sender::System,
            "bot" => Sender::Bot,
            _ => Sender::Other,
        };
        let to = match &self.to {
            To::Channel(name) if name == "all" => None,
            To::Members(members) => Some(members.as_slice()),
            _ => return None,
        };
        Some(Delivery {
            sender,
            to,
            text: MessageText::Utf16(text),
            reply_author: None,
            deleted: false,
            poll: false,
        })
    }
}

struct Query<'a> {
    caller: &'a Caller,
    name: &'a [u16],
    mode: AlertMode,
    cursors: Snapshot,
    notices: Notices,
    pending: Pending,
}

struct Found {
    room: String,
    id: String,
    at: f64,
    priority: u8,
    state: &'static str,
    revision: [u8; 32],
}

pub(crate) fn startup_unread(
    root: &Path,
    caller: &Caller,
    name: &[u16],
    now: i64,
) -> Result<Unread, Error> {
    let query = Query {
        caller,
        name,
        mode: phone::effective(root, caller.employee(), now).map_err(|_| unreadable())?,
        cursors: CursorFile::Seen.read(root).map_err(|_| unreadable())?,
        notices: Notices::read(root, caller.employee()).map_err(|_| unreadable())?,
        pending: pending(root, caller.session())?,
    };
    read_catalog(root, Unread::default(), |db| read(db, &query))
}

fn read(db: &Connection, query: &Query<'_>) -> Result<Unread, Error> {
    let mut statement = db.prepare(
        "SELECT id, at, CASE WHEN length(CAST(data AS BLOB)) <= ?3 THEN data END
         FROM messages WHERE room_id = ?1 ORDER BY at DESC, id DESC LIMIT ?2",
    )?;
    let mut budget = Budget {
        rows: MAX_ROWS,
        bytes: MAX_BYTES,
    };
    let mut found = Vec::new();
    let mut proof = ChatProof::default();
    let mut bounded = false;
    let audience = NoticeAudience::observed(query.caller, query.name.to_vec(), query.mode);
    let mut notices = query.notices.scan(db, audience);
    visit_rooms(db, |id, _, raw| {
        let room: Room = serde_json::from_str(raw).map_err(invalid)?;
        if !room.active() || !room.admits(query.caller, id) {
            return Ok(());
        }
        let (messages, limited) = recent(
            &mut statement,
            &room,
            &mut budget,
            |message, wire, budget| {
                notices
                    .evidence(
                        (&message.room_id, &message.id),
                        message.revision,
                        || match js_json::parse(wire, 48).ok()? {
                            Value::Object(body) => crate::chat_notice::source_digest(&body),
                            _ => None,
                        },
                        &mut proof,
                        budget,
                    )
                    .disposition
                    .is_some()
            },
        )?;
        bounded |= limited;
        let requests = query.requests(&room, &messages);
        if !requests.is_empty() || messages.iter().any(|message| message.resolved) {
            proof.room(id, raw);
        }
        found.extend(requests);
        Ok(())
    })?;
    found.sort_by(|a, b| {
        b.priority
            .cmp(&a.priority)
            .then_with(|| (b.state == "reply-pending").cmp(&(a.state == "reply-pending")))
            .then_with(|| b.at.total_cmp(&a.at))
            .then_with(|| a.id.cmp(&b.id))
    });
    let total = found.len();
    let requests = found
        .into_iter()
        .take(STARTUP_POINTERS)
        .map(|item| {
            proof.message(&item.room, &item.id, item.revision);
            UnreadRequest {
                room_id: item.room,
                message_id: item.id,
                state: item.state,
            }
        })
        .collect();
    Ok(Unread {
        requests,
        total,
        bounded: bounded || notices.limited(),
        proof,
    })
}

fn recent(
    statement: &mut Statement<'_>,
    room: &Room,
    budget: &mut Budget,
    mut resolve: impl FnMut(&Message, &str, &mut Budget) -> bool,
) -> Result<(Vec<Message>, bool), Error> {
    let mut rows = statement.query(params![room.id, MAX_MESSAGES_PER_ROOM, MAX_ROW_BYTES])?;
    let mut result = Vec::new();
    while let Some(row) = rows.next()? {
        let Some(wire): Option<String> = row.get(2)? else {
            return Ok((result, true));
        };
        if !budget.take(wire.len()) {
            return Ok((result, true));
        }
        let mut message: Message = serde_json::from_str(&wire).map_err(invalid)?;
        if message.room_id != room.id
            || message.id != row.get::<_, String>(0)?
            || message.at != row.get::<_, f64>(1)?
        {
            return Err(Error::Refused("Unread chat message changed".into()));
        }
        message.revision = revision(&wire);
        message.resolved = resolve(&message, &wire, budget);
        result.push(message);
    }
    Ok((result, false))
}

impl Query<'_> {
    fn requests(&self, room: &Room, messages: &[Message]) -> Vec<Found> {
        let mark = self.cursors.mark(self.caller.session(), &room.id);
        let seen_index = mark.and_then(|mark| {
            messages
                .iter()
                .position(|message| message.id == mark.message_id)
        });
        let unique = room.unique_name(self.caller, self.name);
        let matcher = Matcher::new(self.name, false);
        let replies = recent_replies(messages, self.caller);
        messages
            .iter()
            .enumerate()
            .filter_map(|(index, message)| {
                if message.deleted.is_some() || message.mine(self.caller) {
                    return None;
                }
                let submission = self
                    .pending
                    .get(&room.id)
                    .and_then(|entries| entries.get(&message.id))
                    .copied();
                let resolved = message.resolved
                    || (message.edited.is_none()
                        && replies
                            .get(message.id.as_str())
                            .is_some_and(|at| *at >= message.at));
                if (resolved && submission != Some(DeliveryState::Uncertain))
                    || (submission.is_none() && !above(mark, seen_index, index, message))
                {
                    return None;
                }
                self.request(room, message, &matcher, unique, submission)
            })
            .collect()
    }

    fn request(
        &self,
        room: &Room,
        message: &Message,
        matcher: &Matcher,
        unique: bool,
        submission: Option<DeliveryState>,
    ) -> Option<Found> {
        let text = units(message.text.as_deref()).unwrap_or_default();
        let view = message.delivery(&text)?;
        let session = self.caller.session();
        if !chat_delivery::attention_recipient(&view, session)
            || !chat_delivery::phone_decision(self.mode, Some(&view), session, self.name, unique)
                .allows
        {
            return None;
        }
        let owner = view.sender
            == Sender::User {
                verified_owner: true,
            };
        let direct = view.to.is_some() || (unique && matcher.mentions(view.text));
        let coordinator = matches!(view.sender, Sender::Agent(id) if room.members.iter().any(|member| member.session_id == id && member.role.as_deref() == Some("coordinator")));
        let priority = match (owner, direct, room.is_dm(), coordinator) {
            (true, true, _, _) => 6,
            (_, _, true, _) => 5,
            (_, true, _, _) => 4,
            (true, _, _, _) => 3,
            (_, _, _, true) => 2,
            _ => 1,
        };
        let state = match submission {
            Some(DeliveryState::Uncertain) => "delivery-unconfirmed",
            _ if owner => "reply-pending",
            Some(DeliveryState::Queued) => "queued",
            None => "unread",
        };
        Some(Found {
            room: room.id.clone(),
            id: message.id.clone(),
            at: message.at,
            priority,
            state,
            revision: message.revision,
        })
    }
}

fn recent_replies<'a>(messages: &'a [Message], caller: &Caller) -> HashMap<&'a str, f64> {
    let mut replies = HashMap::new();
    for message in messages.iter().filter(|message| {
        message.reply_to.is_some()
            && message.deleted.is_none()
            && message.edited.is_none()
            && message.authored_by_current_seat(caller)
    }) {
        for target in message
            .reply_to
            .as_ref()
            .into_iter()
            .chain(&message.also_answers)
        {
            replies.entry(target.as_str()).or_insert(message.at);
        }
    }
    replies
}

fn above(mark: Option<&Mark>, seen_index: Option<usize>, index: usize, message: &Message) -> bool {
    mark.is_none_or(|mark| {
        message.at > mark.at
            || (message.at == mark.at && seen_index.is_none_or(|seen| index < seen))
    })
}

fn units(value: Option<&RawValue>) -> Option<Vec<u16>> {
    match js_json::parse(value?.get(), 1).ok()? {
        Value::String(value) => Some(value),
        _ => None,
    }
}

fn invalid(_: serde_json::Error) -> Error {
    Error::Refused("Unread chat data is unavailable".into())
}

fn unreadable() -> Error {
    Error::Refused("Unread chat state is unavailable".into())
}

type Pending = HashMap<String, HashMap<String, DeliveryState>>;

fn pending(root: &Path, session: &str) -> Result<Pending, Error> {
    let mut pending = Pending::new();
    for entry in DeliveryStore::pending_for(&root.join("chat-pending-delivery.db"), session)
        .map_err(|_| unreadable())?
    {
        let state = pending
            .entry(entry.room_id)
            .or_default()
            .entry(entry.message_id)
            .or_insert(entry.state);
        if entry.state == DeliveryState::Uncertain {
            *state = entry.state;
        }
    }
    Ok(pending)
}
