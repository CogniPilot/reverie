//! The primary owner changes one committed message at `/api/chatrooms/:id/messages/:messageId`: `PUT` edits
//! their own text, `DELETE` soft-deletes any message, `POST .../restore` brings a deleted one back, and
//! `POST` or `DELETE .../pin` pins or unpins it, `POST .../poll/close` closes its poll and
//! `POST .../reactions` sets, clears or toggles the owner's reaction and `POST .../poll/vote` votes.
//! `POST .../report` reports an agent's message (see the report module), and `POST .../playback` tells an
//! agent what car mode did with its message (see the playback module).
use super::{
    CurrentStatus, NOT_FOUND, Office, Problem, Reply, Role, RoomId, UNAVAILABLE, Write,
    WritingAuthority, read_bounded_body, read_json_body, serialize_success,
};
use hyper::{Method, Request, body::Incoming, header};
use reverie_store::chat_database::office_rooms::{Change, Edit, EditRequest, LiveChat};
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;

/// The console's edit limit, counted in UTF-16 code units as the browser counts them.
const MAX_EDIT_UNITS: usize = 20_000;
/// The console's longest reaction, in UTF-16 code units.
const MAX_REACTION_UNITS: usize = 40;
/// The rank the console records for the owner's own deletions.
const OWNER_RANK: f64 = 100.;
pub(super) const UNCONFIRMED: Problem = Problem::new(
    503,
    "The message change is unconfirmed. Read the message before trying again",
);

/// Which change a request asks for, before its body is read.
#[derive(Clone, Copy)]
pub(in crate::office_http) enum Kind {
    Edit,
    Delete,
    Restore,
    Pin(bool),
    ClosePoll,
    React,
    Vote,
    Report,
    Playback,
}

impl Kind {
    fn forbidden(self) -> Problem {
        match self {
            Self::Edit => Problem::new(403, "Only the user edits messages"),
            Self::Delete => Problem::new(
                403,
                "You cannot delete messages here (messages.delete_others)",
            ),
            Self::Restore => {
                Problem::new(403, "You cannot restore messages here (messages.restore)")
            }
            Self::Pin(_) => Problem::new(403, "You cannot pin messages here (pins.manage)"),
            Self::ClosePoll => Problem::new(403, "Join the room before closing a poll"),
            Self::React => Problem::new(403, "You cannot react here (messages.react)"),
            Self::Vote => Problem::new(403, "You cannot vote here (messages.react)"),
            Self::Report => Problem::new(403, "You cannot report messages in this room"),
            Self::Playback => Problem::new(403, "Only the user's page reports playback"),
        }
    }
}

/// A change with its input, as the writer applies it.
pub(super) enum Owned {
    Edit(String),
    Delete,
    Restore,
    Pin(bool),
    ClosePoll,
    React(Reaction),
    Vote(Vec<String>),
}

/// The options the owner votes for, by id, label or number; none withdraws the vote.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Ballot {
    options: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EditDraft {
    text: String,
}

/// One emoji, or a room emote as `:name:`; `on` sets or clears it, and leaving it out toggles it.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Reaction {
    emoji: String,
    on: Option<bool>,
}

/// The message routes: the room, the message and the change, with nothing else in the path.
pub(in crate::office_http) fn message_path<'a>(
    method: &Method,
    path: &'a str,
) -> Option<(&'a str, &'a str, Kind)> {
    let (room, tail) = path.strip_prefix("/api/chatrooms/")?.split_once('/')?;
    let tail = tail.strip_prefix("messages/")?;
    let (message, kind) = if let Some(message) = tail.strip_suffix("/report") {
        (*method == Method::POST).then_some((message, Kind::Report))?
    } else if let Some(message) = tail.strip_suffix("/playback") {
        (*method == Method::POST).then_some((message, Kind::Playback))?
    } else if let Some(message) = tail.strip_suffix("/poll/vote") {
        (*method == Method::POST).then_some((message, Kind::Vote))?
    } else if let Some(message) = tail.strip_suffix("/reactions") {
        (*method == Method::POST).then_some((message, Kind::React))?
    } else if let Some(message) = tail.strip_suffix("/poll/close") {
        (*method == Method::POST).then_some((message, Kind::ClosePoll))?
    } else if let Some(message) = tail.strip_suffix("/restore") {
        (*method == Method::POST).then_some((message, Kind::Restore))?
    } else if let Some(message) = tail.strip_suffix("/pin") {
        match *method {
            Method::POST => (message, Kind::Pin(true)),
            Method::DELETE => (message, Kind::Pin(false)),
            _ => return None,
        }
    } else {
        match *method {
            Method::PUT => (tail, Kind::Edit),
            Method::DELETE => (tail, Kind::Delete),
            _ => return None,
        }
    };
    (!message.is_empty() && !message.contains('/')).then_some((room, message, kind))
}

impl Office {
    pub(in crate::office_http::rooms) async fn change_message(
        &self,
        target: (Option<RoomId>, Option<RoomId>, Kind),
        browser: CurrentStatus,
        request: Request<Incoming>,
    ) -> Result<Reply, Problem> {
        let (room, message, kind) = target;
        if browser.scope != "owner" || browser.account.identity.role != Role::Owner {
            return Err(kind.forbidden());
        }
        let (room, message) = (room.ok_or(NOT_FOUND)?.0, message.ok_or(NOT_FOUND)?.0);
        let change = match kind {
            Kind::Report => {
                let reason = super::report::read_reason(request).await?;
                return self
                    .execute_chat_write(room, browser, Write::Report { message, reason })
                    .await;
            }
            Kind::Playback => {
                let report = super::playback::read_report(request).await?;
                return self
                    .execute_chat_write(room, browser, Write::Playback { message, report })
                    .await;
            }
            Kind::Edit => Owned::Edit(read_edit(request).await?),
            Kind::Delete => {
                read_empty(request).await?;
                Owned::Delete
            }
            Kind::Restore => {
                read_empty(request).await?;
                Owned::Restore
            }
            Kind::Pin(on) => {
                read_empty(request).await?;
                Owned::Pin(on)
            }
            Kind::ClosePoll => {
                read_empty(request).await?;
                Owned::ClosePoll
            }
            Kind::React => Owned::React(read_reaction(request).await?),
            Kind::Vote => Owned::Vote(read_ballot(request).await?),
        };
        self.execute_chat_write(room, browser, Write::Change { message, change })
            .await
    }
}

async fn read_edit(request: Request<Incoming>) -> Result<String, Problem> {
    let body = read_json_body(request, 4 * MAX_EDIT_UNITS + 64).await?;
    let draft: EditDraft = serde_json::from_slice(&body)
        .map_err(|_| Problem::new(400, "Send the new text of the message"))?;
    if !(1..=MAX_EDIT_UNITS).contains(&draft.text.encode_utf16().count()) {
        return Err(Problem::new(
            400,
            "A message edit is between 1 and 20000 characters",
        ));
    }
    Ok(draft.text)
}

async fn read_reaction(request: Request<Incoming>) -> Result<Reaction, Problem> {
    let body = read_json_body(request, 4 * MAX_REACTION_UNITS + 64).await?;
    let mut reaction: Reaction = serde_json::from_slice(&body)
        .map_err(|_| Problem::new(400, "Send one emoji, and optionally on"))?;
    let units = reaction.emoji.encode_utf16().collect::<Vec<_>>();
    if !(1..=MAX_REACTION_UNITS).contains(&units.len()) {
        return Err(Problem::new(
            400,
            "A reaction is between 1 and 40 characters",
        ));
    }
    if emote_name(&reaction.emoji).is_none() {
        if reverie_core::chat_room::normalize_icon(&units).is_none()
            || !reverie_core::chat_room::reaction_emoji(&units)
        {
            return Err(Problem::new(
                400,
                "A reaction is one emoji or a :custom_emote:",
            ));
        }
        reaction.emoji = String::from_utf16_lossy(reverie_core::chat_message::trim(&units));
    }
    Ok(reaction)
}

async fn read_ballot(request: Request<Incoming>) -> Result<Vec<String>, Problem> {
    let body = read_json_body(request, 4 * 1024 + 64).await?;
    let ballot: Ballot = serde_json::from_slice(&body)
        .map_err(|_| Problem::new(400, "Send the options to vote for"))?;
    if ballot.options.len() > 10 {
        return Err(Problem::new(400, "A vote names at most 10 options"));
    }
    ballot
        .options
        .iter()
        .map(|option| {
            let trimmed = option.trim();
            if (1..=100).contains(&trimmed.encode_utf16().count()) {
                Ok(trimmed.to_owned())
            } else {
                Err(Problem::new(
                    400,
                    "An option is between 1 and 100 characters",
                ))
            }
        })
        .collect()
}

/// The name in `:name:`, when it is one an emote can have.
fn emote_name(text: &str) -> Option<&str> {
    let name = text.strip_prefix(':')?.strip_suffix(':')?;
    reverie_store::chat_files::is_emote_name(name).then_some(name)
}

/// No body, or an empty JSON object, as the console accepts for these routes.
async fn read_empty(request: Request<Incoming>) -> Result<(), Problem> {
    let body = if request.headers().contains_key(header::CONTENT_TYPE) {
        read_json_body(request, 64).await?
    } else {
        read_bounded_body(request, 64).await?
    };
    let empty = body.is_empty()
        || serde_json::from_slice::<serde_json::Value>(&body).is_ok_and(|value| {
            value.is_null() || value.as_object().is_some_and(serde_json::Map::is_empty)
        });
    if empty {
        Ok(())
    } else {
        Err(Problem::new(400, "Expected an empty JSON object"))
    }
}

impl WritingAuthority<'_> {
    pub(super) fn change(
        &self,
        writer: &mut LiveChat,
        message: &str,
        owned: &Owned,
    ) -> Result<Reply, Problem> {
        if let Owned::React(Reaction { emoji, .. }) = owned
            && let Some(name) = emote_name(emoji)
            && !self
                .chat_files
                .emotes_for(self.target)
                .iter()
                .any(|emote| emote.name == name)
        {
            return Ok(rejected(
                "INVALID_INPUT",
                &format!("No emote :{name}: in this room"),
            ));
        }
        let by = String::from_utf16_lossy(&self.author_name(writer)?);
        let change = match owned {
            Owned::Edit(text) => Change::Edit { text },
            Owned::Delete => Change::Delete { rank: OWNER_RANK },
            Owned::Restore => Change::Restore,
            Owned::Pin(on) => Change::Pin { on: *on },
            Owned::ClosePoll => Change::ClosePoll,
            Owned::React(Reaction { emoji, on }) => Change::React { emoji, on: *on },
            Owned::Vote(options) => Change::Vote { options },
        };
        let request = EditRequest {
            room: self.target,
            message,
            change,
            by: &by,
            at: super::now_ms() as i64,
        };
        let outcome = writer
            .change_message(
                &request,
                |root| self.admit(root),
                |root, guard| self.current(root, guard),
            )
            .map_err(|_| UNAVAILABLE)?;
        change_reply(message, owned, outcome)
    }
}

fn change_reply(id: &str, owned: &Owned, outcome: Edit) -> Result<Reply, Problem> {
    let message = match outcome {
        Edit::Saved(message) | Edit::Unchanged(message) => message,
        Edit::Missing => return Err(NOT_FOUND),
        Edit::Rejected { code, error } => return Ok(rejected(&code, &error)),
        Edit::Refused => {
            return Err(Problem::new(
                409,
                "The message changed. Read it before trying again",
            ));
        }
        Edit::Held => return Err(UNCONFIRMED),
    };
    match owned {
        Owned::Edit(_) => edited_reply(id, &message),
        Owned::Delete => deleted_reply(id, true),
        Owned::Restore => deleted_reply(id, false),
        Owned::Pin(_) => pinned_reply(id, &message),
        Owned::ClosePoll | Owned::Vote(_) => poll_reply(&message),
        Owned::React(_) => reactions_reply(&message),
    }
}

fn reactions_reply(message: &RawValue) -> Result<Reply, Problem> {
    #[derive(Deserialize)]
    struct Shown {
        reactions: Option<Box<RawValue>>,
    }
    #[derive(Serialize)]
    struct Reactions {
        reactions: Box<RawValue>,
    }
    let shown: Shown = serde_json::from_str(message.get()).map_err(|_| UNAVAILABLE)?;
    let reactions = match shown.reactions {
        Some(reactions) => reactions,
        None => RawValue::from_string("{}".to_owned()).map_err(|_| UNAVAILABLE)?,
    };
    serialize_success(Reactions { reactions })
}

fn poll_reply(message: &RawValue) -> Result<Reply, Problem> {
    #[derive(Deserialize, Serialize)]
    struct Poll {
        poll: Box<RawValue>,
    }
    let shown: Poll = serde_json::from_str(message.get()).map_err(|_| UNAVAILABLE)?;
    serialize_success(shown)
}

fn pinned_reply(id: &str, message: &RawValue) -> Result<Reply, Problem> {
    #[derive(Deserialize)]
    struct Shown {
        pinned: Option<Box<RawValue>>,
    }
    #[derive(Serialize)]
    struct Pinned<'a> {
        id: &'a str,
        pinned: Option<Box<RawValue>>,
    }
    let shown: Shown = serde_json::from_str(message.get()).map_err(|_| UNAVAILABLE)?;
    serialize_success(Pinned {
        id,
        pinned: shown.pinned,
    })
}

fn edited_reply(id: &str, message: &RawValue) -> Result<Reply, Problem> {
    #[derive(Deserialize)]
    struct Shown {
        text: Box<RawValue>,
        edited: Option<Box<RawValue>>,
    }
    #[derive(Serialize)]
    struct Edited<'a> {
        id: &'a str,
        text: Box<RawValue>,
        edited: Option<Box<RawValue>>,
    }
    let shown: Shown = serde_json::from_str(message.get()).map_err(|_| UNAVAILABLE)?;
    serialize_success(Edited {
        id,
        text: shown.text,
        edited: shown.edited,
    })
}

fn deleted_reply(id: &str, deleted: bool) -> Result<Reply, Problem> {
    #[derive(Serialize)]
    struct Deleted<'a> {
        id: &'a str,
        deleted: bool,
    }
    serialize_success(Deleted { id, deleted })
}

/// The console's refusal: its error code, and the status the console's chat routes give that code.
pub(super) fn rejected(code: &str, error: &str) -> Reply {
    let (status, code) = match code {
        "NOT_FOUND" => (404, code),
        "CONFLICT" => (409, code),
        "UNAVAILABLE" => (503, "OPERATION_FAILED"),
        _ => (400, code),
    };
    super::super::refusal(status, code, error)
}
