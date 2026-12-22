//! Publish destination receipts under the checked source-message reservation.
mod phone;
use super::super::agent_messages::AgentRoom;
use super::{Error, JournalOutcome, Message, field};
use crate::{
    chat_pending_delivery::{NATIVE_POST, Receipt, State, Store},
    private_fs::random_uuid,
};
use reverie_contracts::js_json::{self, Value};
use reverie_core::{
    chat_delivery::{self, Message as Delivery, Seat, Sender, Wake},
    mentions::MessageText,
};
use rusqlite::Connection;
use std::{io, path::Path};

pub(super) struct Publication<'a> {
    pending: Option<Store>,
    receipts: &'a [Receipt],
    staged: bool,
}

impl<'a> Publication<'a> {
    pub(super) fn new(pending: Option<Store>, receipts: &'a [Receipt]) -> Self {
        Self {
            pending,
            receipts,
            staged: false,
        }
    }

    pub(super) fn stage(&mut self, root: &Path, db: &Connection) -> Result<(), Error> {
        if self.receipts.is_empty() {
            return Ok(());
        }
        if self.pending.is_none() {
            let (pending, _) = Store::open(&root.join("chat-pending-delivery.db"), false)
                .map_err(io::Error::other)?;
            self.pending = Some(pending);
        }
        if let Some(pending) = self.pending.as_mut() {
            self.staged = true;
            if let Err(error) = pending.stage_native(db, self.receipts) {
                self.pending = None;
                return Err(io::Error::other(error).into());
            }
        }
        Ok(())
    }

    pub(super) fn finish(mut self, outcome: &Result<JournalOutcome, Error>) -> Option<Store> {
        if self.staged
            && matches!(outcome, Ok(JournalOutcome::Rejected { .. }))
            && let Some(pending) = self.pending.as_mut()
        {
            let ids = self
                .receipts
                .iter()
                .map(|item| item.id.clone())
                .collect::<Vec<_>>();
            // Failed compensation remains invisible and is eligible for reclamation at capacity.
            let _ = pending.discard_native(&ids);
        }
        self.pending
    }
}

pub(super) fn plan(
    root: &Path,
    room: &AgentRoom,
    message: &mut Message,
    reply: Option<&str>,
) -> Result<Vec<Receipt>, Error> {
    let Some(Value::String(text)) = field(&message.value, "text") else {
        return Err(invalid());
    };
    let Some(Value::Object(from)) = field(&message.value, "from") else {
        return Err(invalid());
    };
    let agent = units(from.get("sessionId"));
    let sender = match units(from.get("kind")).as_deref() {
        Some("agent") => Sender::Agent(agent.as_deref().ok_or_else(invalid)?),
        Some("user") => Sender::User {
            verified_owner: matches!(
                units(from.get("mark")).as_deref(),
                Some("owner_typed" | "owner_spoken")
            ),
        },
        _ => Sender::Other,
    };
    let to = addresses(field(&message.value, "to"))?;
    let reply_author = reply
        .and_then(|raw| js_json::parse(raw, 32).ok())
        .and_then(|value| match field(&value, "from") {
            Some(Value::Object(from)) if units(from.get("kind")).as_deref() == Some("agent") => {
                units(from.get("sessionId"))
            }
            _ => None,
        });
    let view = Delivery {
        sender,
        to: to.as_deref(),
        text: MessageText::Utf16(text),
        reply_author: reply_author.as_deref(),
        deleted: false,
        poll: false,
    };
    let message_id = units(field(&message.value, "id")).ok_or_else(invalid)?;
    let Some(Value::Number(at)) = field(&message.value, "at") else {
        return Err(invalid());
    };
    let receipts = select(room, &view, &message_id, *at)?;
    let phones = phone::enabled(root, room, &view, &receipts, *at);
    if !phones.is_empty() {
        message.arm_phones(phones);
    }
    Ok(receipts)
}

fn select(room: &AgentRoom, view: &Delivery<'_>, id: &str, at: f64) -> Result<Vec<Receipt>, Error> {
    let members = room.pane_members().collect::<Vec<_>>();
    let names = members
        .iter()
        .map(|member| {
            let Some(raw) = &member.last_name else {
                return member.session_id.encode_utf16().take(8).collect();
            };
            match js_json::parse(raw.get(), 1) {
                Ok(Value::String(name)) => name,
                _ => member.session_id.encode_utf16().take(8).collect(),
            }
        })
        .collect::<Vec<_>>();
    let seats = members
        .iter()
        .zip(&names)
        .map(|(member, name)| Seat {
            id: &member.session_id,
            name,
            coordinator: member.role.as_deref() == Some("coordinator"),
            mentions_only: member.notify.as_deref() == Some("mentions"),
            voice: member.voice == Some(true),
            post_only: false,
            running: false,
            pane_accepts_chat: false,
            polls_chat: false,
        })
        .collect::<Vec<_>>();
    let candidates =
        chat_delivery::recipients(view.sender, view.to, seats.iter().map(|seat| seat.id));
    let eligible = seats
        .iter()
        .map(|seat| seat.id)
        .collect::<std::collections::HashSet<_>>();
    let members = candidates
        .into_iter()
        .filter(|id| eligible.contains(id))
        .collect::<indexmap::IndexSet<_>>();
    let office = match std::env::var("REVERIE_CHAT_WAKE").as_deref() {
        Ok("all") => Some(Wake::All),
        Ok("mentions") => Some(Wake::Mentions),
        _ => None,
    };
    let room_policy = room.wake.as_deref().map(|mode| {
        if mode == "mentions" {
            Wake::Mentions
        } else {
            Wake::All
        }
    });
    let awake = chat_delivery::waking(
        &seats,
        members.iter().copied(),
        view,
        room.is_dm(),
        chat_delivery::wakes_by_mention(room_policy, office),
        |_| true,
    );
    let awake = awake.into_iter().collect::<std::collections::HashSet<_>>();
    members
        .into_iter()
        .map(|session| {
            let nonce = random_uuid().map_err(io::Error::other)?;
            Ok(Receipt {
                id: format!("{NATIVE_POST}{nonce}"),
                session_id: session.to_owned(),
                room_id: room.id.clone(),
                message_id: id.to_owned(),
                passive: !awake.contains(session),
                at,
                state: State::Queued,
            })
        })
        .collect()
}

fn addresses(value: Option<&Value>) -> Result<Option<Vec<String>>, Error> {
    match value {
        Some(Value::Array(items)) => items
            .iter()
            .map(|item| units(Some(item)).ok_or_else(invalid))
            .collect::<Result<_, _>>()
            .map(Some),
        Some(Value::String(_)) if units(value).as_deref() == Some("all") => Ok(None),
        _ => Err(invalid()),
    }
}

fn units(value: Option<&Value>) -> Option<String> {
    match value {
        Some(Value::String(units)) => String::from_utf16(units).ok(),
        _ => None,
    }
}

fn invalid() -> Error {
    Error::Refused("Invalid committed chat delivery source".into())
}
