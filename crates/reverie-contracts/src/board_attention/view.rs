use super::{BoardError, Choice, Message, Poll, RoomObservation, newest_first};
use reverie_core::chat_interaction::tally_votes;
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;
use std::collections::BTreeMap;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct View<'a> {
    polls: Vec<PollRow<'a>>,
    pins: Vec<PinRow<'a>>,
    poll_notes: BTreeMap<&'a str, &'a RawValue>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PollRow<'a> {
    room_id: &'a str,
    room: &'a RawValue,
    message_id: &'a str,
    created_at: f64,
    question: &'a RawValue,
    options: Vec<VoteCount<'a>>,
    multi: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    closes_at: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    recommended: Option<&'a str>,
    #[serde(flatten)]
    note: Note<'a>,
    owner_vote: &'a [String],
}

#[derive(Default, Deserialize, Serialize)]
struct Note<'a> {
    #[serde(borrow, default, skip_serializing_if = "empty_note")]
    summary: Option<&'a RawValue>,
    #[serde(borrow, default, skip_serializing_if = "Option::is_none")]
    recommendation: Option<&'a RawValue>,
    #[serde(borrow, default, skip_serializing_if = "empty_note")]
    tradeoff: Option<&'a RawValue>,
}

fn empty_note(text: &Option<&RawValue>) -> bool {
    text.is_none_or(|text| text.get() == r#""""#)
}

#[derive(Serialize)]
struct VoteCount<'a> {
    id: &'a str,
    label: &'a RawValue,
    votes: usize,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PinRow<'a> {
    room_id: &'a str,
    room: &'a RawValue,
    message_id: &'a str,
    text: &'a RawValue,
    by: &'a RawValue,
    at: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    kind: Option<&'a str>,
}

pub(super) fn project<'a>(
    rooms: &'a [RoomObservation],
    notes: &'a BTreeMap<String, Box<RawValue>>,
    session: Option<&str>,
    now: f64,
) -> Result<View<'a>, BoardError> {
    let owner = session.is_none();
    let mut view = View {
        polls: Vec::new(),
        pins: Vec::new(),
        poll_notes: BTreeMap::new(),
    };
    if owner {
        view.poll_notes
            .extend(notes.iter().map(|(key, value)| (key.as_str(), &**value)));
    }
    for room in rooms.iter().filter(|room| room.visible_to(session)) {
        for message in &room.messages {
            view.observe(room, message, notes, owner, now)?;
        }
    }
    view.pins.sort_by(|a, b| newest_first(a.at, b.at));
    Ok(view)
}

impl<'a> View<'a> {
    fn observe(
        &mut self,
        room: &'a RoomObservation,
        message: &'a Message,
        notes: &'a BTreeMap<String, Box<RawValue>>,
        owner: bool,
        now: f64,
    ) -> Result<(), BoardError> {
        let note = notes.get_key_value(&format!("{}:{}", room.id, message.id));
        if let Some((key, value)) = note.filter(|_| !owner) {
            self.poll_notes.insert(key, value);
        }
        if let Some(poll) = message.open_poll(now) {
            let note = note
                .map(|(_, value)| serde_json::from_str(value.get()))
                .transpose()
                .map_err(|_| BoardError::unavailable())?;
            self.polls.push(poll_row(
                room,
                message,
                poll,
                note.unwrap_or_default(),
                owner,
            ));
        }
        if let Some(pin) = message.pinned.as_ref().filter(|_| !message.deleted) {
            self.pins.push(PinRow {
                room_id: &room.id,
                room: &room.name,
                message_id: &message.id,
                text: message
                    .text
                    .as_deref()
                    .ok_or_else(BoardError::unavailable)?,
                by: &pin.by,
                at: pin.at,
                kind: pin.kind.as_deref(),
            });
        }
        Ok(())
    }
}

fn poll_row<'a>(
    room: &'a RoomObservation,
    message: &'a Message,
    poll: &'a Poll,
    note: Note<'a>,
    owner: bool,
) -> PollRow<'a> {
    let counts = tally_votes(poll.votes.values().flatten().map(String::as_str));
    let options = poll
        .options
        .iter()
        .map(|Choice { id, label }| VoteCount {
            id,
            label,
            votes: counts.get(id.as_str()).copied().unwrap_or_default(),
        })
        .collect();
    PollRow {
        room_id: &room.id,
        room: &room.name,
        message_id: &message.id,
        created_at: message.at,
        question: &poll.question,
        options,
        multi: poll.multi,
        closes_at: poll.closes_at,
        recommended: poll.recommended.as_deref(),
        note,
        owner_vote: if owner { poll.owner_votes() } else { &[] },
    }
}
