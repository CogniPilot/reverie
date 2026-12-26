//! Reverie's own notes to the agent that wrote a message, about what the owner did with it: the owner's
//! settled vote on its poll, the results when the owner closes it, and what car mode did with a message
//! it addressed to the owner. They are worded as the console words them and wait in the member's hook
//! queue. Nothing here is typed into a pane, and none of it reads or acknowledges the message.
use super::{Error, agent_messages::AgentRoom};
use crate::{
    chat_hook_queue::{self as hook_queue, Note, OwnerVote},
    chat_journal::{truthy, units},
};
use reverie_contracts::{
    js_json::{self, Object, Value},
    pane_text::quote_javascript,
};
use std::{io, path::Path};

const USER: &str = "user";

fn string(value: Option<&Value>) -> Option<String> {
    units(value).map(String::from_utf16_lossy)
}

fn quoted(text: &[u16], max: f64) -> String {
    quote_javascript(text, max)
}

/// What a room is called in a line to an agent: a direct message has no name of its own.
pub(super) fn room_label(room: &AgentRoom) -> String {
    if room.participants().is_some() {
        return format!("DM:{}", room.id);
    }
    let name = room
        .name
        .as_deref()
        .and_then(|raw| js_json::parse(raw.get(), 1).ok());
    string(name.as_ref()).unwrap_or_default()
}

/// A member that reads the room. One that only posts is never told anything.
pub(super) fn hears(room: &AgentRoom, session: &str) -> bool {
    room.members
        .iter()
        .any(|member| member.session_id == session && member.post_only != Some(true))
}

/// A poll an agent asked, from its stored message.
pub(super) struct Poll {
    pub(super) id: String,
    /// The session that asked it, which is told what the owner did.
    pub(super) author: String,
    poll: Object,
}

impl Poll {
    /// `None` for a message that is deleted, is no poll or was not asked by an agent.
    pub(super) fn read(message: &Value) -> Option<Self> {
        let Value::Object(message) = message else {
            return None;
        };
        if truthy(message.get("deleted")) {
            return None;
        }
        let Some(Value::Object(from)) = message.get("from") else {
            return None;
        };
        if string(from.get("kind")).as_deref() != Some("agent") {
            return None;
        }
        let Some(Value::Object(poll)) = message.get("poll") else {
            return None;
        };
        Some(Self {
            id: string(message.get("id"))?,
            author: string(from.get("sessionId"))?,
            poll: poll.clone(),
        })
    }

    /// The options the owner has chosen, by id.
    pub(super) fn owner_choice(&self) -> Vec<String> {
        let Some(Value::Object(votes)) = self.poll.get("votes") else {
            return Vec::new();
        };
        let Some(Value::Array(chosen)) = votes.get(USER) else {
            return Vec::new();
        };
        chosen.iter().filter_map(|id| string(Some(id))).collect()
    }

    fn question(&self) -> String {
        quoted(units(self.poll.get("question")).unwrap_or_default(), 200.)
    }

    fn options(&self) -> impl Iterator<Item = (&[u16], &[u16])> {
        let options = match self.poll.get("options") {
            Some(Value::Array(options)) => options.as_slice(),
            _ => &[],
        };
        options.iter().filter_map(|option| {
            let Value::Object(option) = option else {
                return None;
            };
            Some((units(option.get("id"))?, units(option.get("label"))?))
        })
    }

    /// Where the owner's vote ended up, or `None` when it ended where it began.
    pub(super) fn vote_note(&self, initial: &[String]) -> Option<String> {
        let now = self.owner_choice();
        if now.len() == initial.len() && now.iter().all(|id| initial.contains(id)) {
            return None;
        }
        let labels: Vec<String> = now
            .iter()
            .map(|id| {
                let id: Vec<u16> = id.encode_utf16().collect();
                let label = self.options().find(|(option, _)| *option == id.as_slice());
                quoted(label.map_or(id.as_slice(), |(_, label)| label), 100.)
            })
            .collect();
        Some(if labels.is_empty() {
            format!("USER withdrew the vote on poll {}", self.question())
        } else {
            format!(
                "USER voted {} on poll {}",
                labels.join(", "),
                self.question()
            )
        })
    }

    /// The results the author reads when the owner closes the poll.
    pub(super) fn close_note(&self) -> Result<String, Error> {
        let mut request = Object::default();
        request.set("op", Value::String("totals".encode_utf16().collect()));
        request.set("poll", Value::Object(self.poll.clone()));
        let mut wire = String::new();
        js_json::stringify(&Value::Object(request), &mut wire);
        let response = reverie_contracts::chat_message::interaction_command(&wire)
            .map_err(|error| Error::Refused(error.to_string()))?;
        let counts = match js_json::parse(&response, 8) {
            Ok(Value::Object(outcome)) => match outcome.get("value") {
                Some(Value::Array(counts)) => counts.clone(),
                _ => return Err(Error::Refused("Invalid chat poll totals".into())),
            },
            _ => return Err(Error::Refused("Invalid chat poll totals".into())),
        };
        let totals: Vec<String> = self
            .options()
            .zip(&counts)
            .map(|((_, label), count)| {
                let count = match count {
                    Value::Number(count) => *count,
                    _ => 0.,
                };
                format!("{}: {count}", quoted(label, 100.))
            })
            .collect();
        Ok(format!(
            "USER closed poll {} (results: {})",
            self.question(),
            totals.join(", ")
        ))
    }
}

fn parse(raw: &str) -> Result<Value, Error> {
    js_json::parse(raw, 32).map_err(|_| Error::Refused("Invalid Office chat JSON".into()))
}

fn stored(error: crate::error::StoreError) -> Error {
    io::Error::other(error).into()
}

/// One note to the poll's author, in its room, about its poll.
fn poll_note<'a>(poll: &'a Poll, room: &'a AgentRoom, label: &'a str, text: &'a str) -> Note<'a> {
    Note {
        session: &poll.author,
        room_id: &room.id,
        room_name: label,
        text,
        message_id: Some(&poll.id),
        at: 0.,
    }
}

/// The owner voted, changed or withdrew on an agent's poll. `before` is the message as it was. The
/// author hears nothing yet: the vote waits to settle. A vote from an earlier burst that had settled
/// where `before` shows is told now.
pub(super) fn owner_voted(root: &Path, room: &str, before: &str, at: f64) -> Result<(), Error> {
    let Some(poll) = Poll::read(&parse(before)?) else {
        return Ok(());
    };
    let room: AgentRoom = serde_json::from_str(room)?;
    let label = room_label(&room);
    let vote = OwnerVote {
        room_id: room.id.clone(),
        author: poll.author.clone(),
        initial: poll.owner_choice(),
        due: at,
    };
    hook_queue::update(root, |state| {
        let Some(settled) = state.owner_voted(&poll.id, vote, at) else {
            return Ok(());
        };
        if hears(&room, &poll.author)
            && let Some(text) = poll.vote_note(&settled.initial)
        {
            state.push(&Note {
                at: settled.due,
                ..poll_note(&poll, &room, &label, &text)
            })?;
        }
        Ok(())
    })
    .map_err(stored)
}

/// The owner closed an agent's poll. `after` is the closed message. A vote still settling is told first,
/// then the results.
pub(super) fn poll_closed(root: &Path, room: &str, after: &Value, at: f64) -> Result<(), Error> {
    let Some(poll) = Poll::read(after) else {
        return Ok(());
    };
    let room: AgentRoom = serde_json::from_str(room)?;
    let label = room_label(&room);
    let closed = poll.close_note()?;
    hook_queue::update(root, |state| {
        let vote = state.take_vote(&poll.id);
        if !hears(&room, &poll.author) {
            return Ok(());
        }
        if let Some(text) = vote.and_then(|vote| poll.vote_note(&vote.initial)) {
            state.push(&Note {
                at,
                ..poll_note(&poll, &room, &label, &text)
            })?;
        }
        state.push(&Note {
            at,
            ..poll_note(&poll, &room, &label, &closed)
        })?;
        Ok(())
    })
    .map_err(stored)
}

/// A deleted message's notices are withdrawn from every member, as its pending deliveries are.
pub(super) fn message_deleted(root: &Path, room: &str, message: &str) -> Result<(), Error> {
    hook_queue::drop_message(root, room, message).map_err(stored)
}

/// What car mode did with a message addressed to the owner.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlaybackOutcome {
    NotPlayed,
    Interrupted,
}

/// Why, in the app's words: what it did, not what the owner heard.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlaybackReason {
    OtherRoom,
    ReadAloudOff,
    AudioFailed,
    Stopped,
    TimedOut,
}

impl PlaybackOutcome {
    pub fn parse(wire: &str) -> Option<Self> {
        match wire {
            "not-played" => Some(Self::NotPlayed),
            "interrupted" => Some(Self::Interrupted),
            _ => None,
        }
    }
}

impl PlaybackReason {
    pub fn parse(wire: &str) -> Option<Self> {
        match wire {
            "other-room" => Some(Self::OtherRoom),
            "read-aloud-off" => Some(Self::ReadAloudOff),
            "audio-failed" => Some(Self::AudioFailed),
            "stopped" => Some(Self::Stopped),
            "timed-out" => Some(Self::TimedOut),
            _ => None,
        }
    }

    fn words(self) -> &'static str {
        match self {
            Self::OtherRoom => "another room was open",
            Self::ReadAloudOff => "read aloud is off in this room",
            Self::AudioFailed => "the audio failed",
            Self::Stopped => "read aloud was stopped",
            Self::TimedOut => "the audio did not report its end in time",
        }
    }
}

/// The agent's message car mode reports on, and the room it is told in.
#[derive(Debug, PartialEq)]
pub struct PlaybackFacts {
    /// The session that wrote the message.
    pub author: String,
    room_id: String,
    room_name: String,
    message_id: String,
    text: Vec<u16>,
}

impl PlaybackFacts {
    /// `None` when nobody is told: the message is deleted or not an agent's, or its author left the room
    /// or only posts there.
    pub(super) fn read(room: &str, message: &str) -> Result<Option<Self>, Error> {
        let Value::Object(message) = parse(message)? else {
            return Err(Error::Refused("Invalid Office chat JSON".into()));
        };
        let Some(Value::Object(from)) = message.get("from") else {
            return Ok(None);
        };
        if truthy(message.get("deleted")) || string(from.get("kind")).as_deref() != Some("agent") {
            return Ok(None);
        }
        let (Some(author), Some(id)) = (string(from.get("sessionId")), string(message.get("id")))
        else {
            return Ok(None);
        };
        let room: AgentRoom = serde_json::from_str(room)?;
        if !hears(&room, &author) {
            return Ok(None);
        }
        Ok(Some(Self {
            author,
            room_name: room_label(&room),
            room_id: room.id,
            message_id: id,
            text: units(message.get("text")).unwrap_or_default().to_vec(),
        }))
    }

    fn line(&self, outcome: PlaybackOutcome, reason: PlaybackReason) -> String {
        let what = match outcome {
            PlaybackOutcome::NotPlayed => "Not played aloud",
            PlaybackOutcome::Interrupted => "Playback interrupted",
        };
        format!(
            "SYSTEM -> you: car mode on the user's page: {what} ({}): your message {}. Its text is in the room.",
            reason.words(),
            quoted(&self.text, 80.)
        )
    }

    /// Queue the one private line the author gets about this message. False when it was already told.
    pub fn tell(
        &self,
        root: &Path,
        outcome: PlaybackOutcome,
        reason: PlaybackReason,
        at: f64,
    ) -> Result<bool, Error> {
        let text = self.line(outcome, reason);
        hook_queue::update(root, |state| {
            if !state.tell_playback(&self.message_id) {
                return Ok(false);
            }
            state.push(&Note {
                session: &self.author,
                room_id: &self.room_id,
                room_name: &self.room_name,
                text: &text,
                message_id: Some(&self.message_id),
                at,
            })?;
            Ok(true)
        })
        .map_err(stored)
    }
}
