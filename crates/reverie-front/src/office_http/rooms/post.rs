//! Browser chat writes backed by the native journal and database.
mod edit;
mod files;
mod manage;
mod open;
mod phone;
mod playback;
mod report;
use super::{CurrentStatus, NOT_FOUND, Office, Problem, Reply, RoomId, now_ms};
use crate::office_http::{json_reply, read_bounded_body, read_json_body, serialize_success};
pub(super) use edit::{Kind as MessageChange, message_path};
use hyper::{Request, body::Incoming, header};
pub(super) use manage::Management;
pub(super) use phone::Phone;
use reverie_owner_sessions::OfficeSessions;
use reverie_store::{
    chat_database::office_rooms::{Author, ClearHistory, Draft, LiveChat, PollInput, Post},
    chat_files::ChatFiles,
    owner_account::office_identity::{self, Role, roster, signin},
    terminal_receipts::InputOwner,
};
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;
use std::{path::Path, time::Duration};
use tokio::{
    sync::{Mutex, MutexGuard},
    task::spawn_blocking,
    time::timeout,
};

const MAX_DRAFT: usize = 64 * 1024;
const UNCONFIRMED: Problem = Problem::new(
    503,
    "The post is unconfirmed. Check the channel before sending it again",
);
const UNAVAILABLE: Problem = Problem::new(503, "The chat writer is unavailable");
const CLEAR_UNCONFIRMED: Problem = Problem::new(
    503,
    "The history change is unconfirmed. Read the direct message before trying again",
);
const CLEAR_FORBIDDEN: Problem = Problem::new(
    403,
    "Only the primary owner clears their own direct messages",
);

#[derive(Clone, Copy)]
pub(in crate::office_http) enum Kind {
    Post,
    Poll,
    Clear,
}

pub(super) fn room_path(path: &str) -> Option<(&str, Kind)> {
    let (room, action) = path.strip_prefix("/api/chatrooms/")?.split_once('/')?;
    match action {
        "messages" => Some((room, Kind::Post)),
        "polls" => Some((room, Kind::Poll)),
        "clear-history" => Some((room, Kind::Clear)),
        _ => None,
    }
}

/// A poll as the console's poll form sends it.
#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct PollForm {
    question: String,
    options: Vec<String>,
    multi: Option<bool>,
    closes_at: Option<u64>,
    recommended: Option<String>,
    to: Option<Vec<String>>,
}

/// A trimmed text of 1 to `max` UTF-16 code units, as the console's poll schema takes it.
fn bounded(text: &str, max: usize) -> Option<&str> {
    let trimmed = text.trim();
    (1..=max)
        .contains(&trimmed.encode_utf16().count())
        .then_some(trimmed)
}

async fn read_poll(request: Request<Incoming>) -> Result<Write, Problem> {
    let invalid = || {
        Problem::new(
            400,
            "Send a question, two to ten options and optional settings",
        )
    };
    let body = read_json_body(request, MAX_DRAFT).await?;
    let form: PollForm = serde_json::from_slice(&body).map_err(|_| invalid())?;
    let question = bounded(&form.question, 300).ok_or_else(invalid)?;
    if !(2..=10).contains(&form.options.len()) {
        return Err(invalid());
    }
    let options = form
        .options
        .iter()
        .map(|option| bounded(option, 100).map(str::to_owned))
        .collect::<Option<Vec<_>>>()
        .ok_or_else(invalid)?;
    let recommended = match &form.recommended {
        Some(text) => Some(bounded(text, 100).ok_or_else(invalid)?),
        None => None,
    };
    let to = match &form.to {
        Some(tokens) if tokens.len() <= 50 => {
            let tokens = tokens
                .iter()
                .map(|token| bounded(token, 100))
                .collect::<Option<Vec<_>>>()
                .ok_or_else(invalid)?;
            Some(serde_json::value::to_raw_value(&tokens).map_err(|_| invalid())?)
        }
        Some(_) => return Err(invalid()),
        None => None,
    };
    if form.closes_at == Some(0) {
        return Err(invalid());
    }
    let draft = Draft::poll(PollInput {
        question,
        options: &options,
        multi: form.multi == Some(true),
        closes_at: form.closes_at.map(|at| at as f64),
        recommended,
        to,
        now: now_ms() as i64,
    })
    .map_err(|_| UNAVAILABLE)?;
    match draft {
        Ok(draft) => Ok(Write::Post(draft)),
        Err(refusal) => Ok(Write::Refused(refusal)),
    }
}

enum Write {
    Post(Draft),
    /// A draft the shared rules refused before anything was written.
    Refused(Box<RawValue>),
    Clear,
    OpenDirect,
    Change {
        message: String,
        change: edit::Owned,
    },
    Report {
        message: String,
        reason: String,
    },
    Playback {
        message: String,
        report: playback::Report,
    },
    Manage(manage::Change),
    Files(files::Change),
}

impl Write {
    fn pending(&self) -> Problem {
        match self {
            Self::Post(_) | Self::Refused(_) => UNCONFIRMED,
            Self::Clear => CLEAR_UNCONFIRMED,
            Self::OpenDirect => open::UNCONFIRMED,
            Self::Change { .. } => edit::UNCONFIRMED,
            Self::Report { .. } => report::UNCONFIRMED,
            Self::Playback { .. } => playback::UNCONFIRMED,
            Self::Manage(_) => manage::UNCONFIRMED,
            Self::Files(_) => files::UNCONFIRMED,
        }
    }
}

async fn read_write(kind: Kind, request: Request<Incoming>) -> Result<Write, Problem> {
    match kind {
        Kind::Post => {
            let body = read_json_body(request, MAX_DRAFT).await?;
            serde_json::from_slice(&body).map(Write::Post).map_err(|_| {
                Problem::new(400, "Send text with optional recipients or a reply target")
            })
        }
        Kind::Poll => read_poll(request).await,
        Kind::Clear => {
            let body = if request.headers().contains_key(header::CONTENT_TYPE) {
                read_json_body(request, 64).await?
            } else {
                let body = read_bounded_body(request, 64).await?;
                if !body.is_empty() {
                    return Err(Problem::new(415, "Send an application/json request"));
                }
                body
            };
            if !body.is_empty()
                && !serde_json::from_slice::<serde_json::Value>(&body).is_ok_and(|value| {
                    value.is_null() || value.as_object().is_some_and(serde_json::Map::is_empty)
                })
            {
                return Err(Problem::new(400, "Expected an empty JSON object"));
            }
            Ok(Write::Clear)
        }
    }
}

impl Office {
    pub(super) async fn write_room(
        &self,
        id: Option<RoomId>,
        kind: Kind,
        browser: CurrentStatus,
        request: Request<Incoming>,
    ) -> Result<Reply, Problem> {
        let id = id.ok_or(NOT_FOUND)?.0;
        if matches!(kind, Kind::Clear)
            && (browser.scope != "owner" || browser.account.identity.role != Role::Owner)
        {
            return Err(CLEAR_FORBIDDEN);
        }
        let change = read_write(kind, request).await?;
        self.execute_chat_write(id, browser, change).await
    }

    async fn execute_chat_write(
        &self,
        id: String,
        browser: CurrentStatus,
        change: Write,
    ) -> Result<Reply, Problem> {
        let pending = change.pending();
        let mut writer = self
            .live_chat
            .clone()
            .try_lock_owned()
            .map_err(|_| Problem::retry(false, 1))?;
        let sessions = self.sessions.clone();
        let input_owner = self.input_owner.clone();
        let chat_files = self.chat_files.clone();
        let write = spawn_blocking(move || {
            WritingAuthority {
                target: &id,
                browser: &browser,
                sessions: &sessions,
                input_owner: &input_owner,
                chat_files: &chat_files,
            }
            .write(&mut writer, change)
        });
        timeout(Duration::from_secs(4), write)
            .await
            .map_err(|_| pending)?
            .map_err(|_| pending)?
    }
}

struct WritingAuthority<'a> {
    target: &'a str,
    browser: &'a CurrentStatus,
    sessions: &'a Mutex<OfficeSessions>,
    input_owner: &'a InputOwner,
    chat_files: &'a ChatFiles,
}

impl WritingAuthority<'_> {
    fn write(&self, writer: &mut LiveChat, change: Write) -> Result<Reply, Problem> {
        match change {
            Write::Post(draft) => post_reply(self.append(writer, draft)?),
            Write::Refused(refusal) => post_reply(Post::Invalid(refusal)),
            Write::Clear => {
                let updated = writer
                    .clear_primary_history(
                        self.target,
                        now_ms() as i64,
                        |root| self.admit(root),
                        |root, guard| self.current(root, guard),
                    )
                    .map_err(|_| UNAVAILABLE)?;
                clear_reply(self.target, updated)
            }
            Write::OpenDirect => self.open_direct(writer),
            Write::Change { message, change } => self.change(writer, &message, &change),
            Write::Report { message, reason } => self.report(writer, &message, &reason),
            Write::Playback { message, report } => self.playback(writer, &message, &report),
            Write::Manage(change) => self.manage(writer, change),
            Write::Files(change) => self.change_files(writer, change),
        }
    }

    /// The name a write is recorded under: the primary owner's profile name, else the account's own.
    fn author_name(&self, writer: &LiveChat) -> Result<Vec<u16>, Problem> {
        let profile_name = if self.browser.scope == "owner" {
            office_identity::primary_profile(writer.root())
                .map_err(|_| UNAVAILABLE)?
                .name
        } else {
            None
        };
        Ok(profile_name.unwrap_or_else(|| self.browser.account.identity.name.clone()))
    }

    fn append(&self, writer: &mut LiveChat, mut draft: Draft) -> Result<Post, Problem> {
        let identity = &self.browser.account.identity;
        let scope = self.browser.scope.as_str();
        if !roster::can_access_room(writer.root(), scope, self.target).map_err(|_| UNAVAILABLE)? {
            return Ok(Post::Missing);
        }
        if let Err(id) = draft.attach_files(self.chat_files, self.target) {
            let refusal =
                serde_json::json!({ "error": format!("No uploaded file {id} in this room") });
            return Ok(Post::Invalid(
                serde_json::value::to_raw_value(&refusal).map_err(|_| UNAVAILABLE)?,
            ));
        }
        let name = self.author_name(writer)?;
        let author = Author {
            id: scope,
            name: &name,
            owner: identity.role == Role::Owner,
        };
        writer
            .append(
                self.target,
                draft,
                author,
                now_ms() as i64,
                |root| self.admit(root),
                |root, guard| self.current(root, guard),
            )
            .map_err(|_| UNAVAILABLE)
    }

    fn admit(&self, root: &Path) -> Option<MutexGuard<'_, OfficeSessions>> {
        let guard = self.sessions.blocking_lock();
        self.current(root, &guard).then_some(guard)
    }

    fn current(&self, root: &Path, sessions: &OfficeSessions) -> bool {
        self.browser_current(root, sessions)
            && roster::can_access_room(root, &self.browser.scope, self.target).unwrap_or(false)
    }

    fn browser_current(&self, root: &Path, sessions: &OfficeSessions) -> bool {
        let scope = &self.browser.scope;
        self.input_owner.check(root).is_ok()
            && sessions.browser_is_live(&self.browser.ticket, now_ms())
            && signin::current(root, scope.clone()).is_ok_and(|observed| {
                observed.is_some_and(|candidate| {
                    candidate.revision == self.browser.account.revision && !candidate.must_change
                })
            })
    }
}

fn clear_reply(room: &str, outcome: ClearHistory) -> Result<Reply, Problem> {
    match outcome {
        ClearHistory::Saved(history_after) => {
            #[derive(Serialize)]
            #[serde(rename_all = "camelCase")]
            struct Cleared<'a> {
                id: &'a str,
                history_after: i64,
                history_viewer_id: &'static str,
            }
            serialize_success(Cleared {
                id: room,
                history_after,
                history_viewer_id: "owner",
            })
        }
        ClearHistory::Missing => Err(NOT_FOUND),
        ClearHistory::NotPersonal => Err(CLEAR_FORBIDDEN),
        ClearHistory::Refused => Err(Problem::new(
            409,
            "The direct message changed. Read it before trying again",
        )),
        ClearHistory::Held => Err(CLEAR_UNCONFIRMED),
    }
}

fn post_reply(post: Post) -> Result<Reply, Problem> {
    match post {
        Post::Saved(message) => {
            #[derive(Serialize)]
            struct Saved {
                message: Box<RawValue>,
            }
            serialize_success(Saved { message })
        }
        Post::Missing => Err(NOT_FOUND),
        Post::Invalid(wire) => {
            #[derive(Deserialize)]
            struct Refusal {
                error: Box<RawValue>,
            }
            let refusal: Refusal = serde_json::from_str(wire.get()).map_err(|_| UNAVAILABLE)?;
            #[derive(Serialize)]
            #[serde(rename_all = "camelCase")]
            struct InvalidReply {
                success: bool,
                error_code: &'static str,
                error: Box<RawValue>,
            }
            Ok(json_reply(
                400,
                &InvalidReply {
                    success: false,
                    error_code: "INVALID_INPUT",
                    error: refusal.error,
                },
            ))
        }
        Post::Refused => Err(Problem::new(
            409,
            "The post could not be saved. Refresh the channel and try again",
        )),
        Post::Held => Err(UNCONFIRMED),
    }
}
