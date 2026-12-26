//! The primary owner's uploads, links and emote changes, made under the chat writer.
//!
//! The chat writer serialises them with every message write, so the sweep of unreferenced uploads never
//! runs beside a post, and two index updates never interleave.
use super::super::{
    files::{TRANSFER_LIFETIME, Target, primary_owner},
    refusal,
};
use super::{
    CurrentStatus, LiveChat, NOT_FOUND, Office, Problem, Reply, RoomId, UNAVAILABLE, Write,
    WritingAuthority, now_ms, read_bounded_body, read_json_body, serialize_success,
};
use crate::{
    office_http::{headers::form_arguments, read_body_within},
    owner_identity::ReadRefusal,
};
use hyper::{
    HeaderMap, Request,
    body::{Bytes, Incoming},
    header,
};
use reverie_owner_sessions::OfficeSessions;
use reverie_store::{
    chat_database::office_rooms::{self, AttachmentReferences, Audience},
    chat_files::{self, ChatFile, MAX_EMOTE_BYTES, MAX_FILE_BYTES, NewEmote, Scope, Upload},
};
use serde::{Deserialize, Serialize};
use std::{path::Path, time::Duration};
use tokio::sync::{MutexGuard, mpsc};

/// How long the bytes of an upload may take to arrive.
const UPLOAD_WINDOW: Duration = Duration::from_secs(300);
const LARGEST_FILE: &str = "A file can be at most 25 MB";
const LARGEST_EMOTE: &str = "An emote image can be at most 256 KB";
pub(super) const UNCONFIRMED: Problem = Problem::new(
    503,
    "The file change is unconfirmed. Check the channel before trying again",
);

/// A file change with its input, as the writer applies it.
pub(super) enum Change {
    Upload {
        name: String,
        kind: String,
        data: Bytes,
    },
    /// A shared-drive path to attach by reference.
    Link(String),
    AddEmote {
        name: String,
        kind: String,
        global: bool,
        data: Bytes,
    },
    RemoveEmote {
        name: String,
        global: bool,
    },
}

/// How a request ends early: a failure of this Office, or a refusal in the console's words.
enum Stop {
    Problem(Problem),
    Refused(Box<Reply>),
}

type Step<T> = Result<T, Stop>;

impl From<Problem> for Stop {
    fn from(problem: Problem) -> Self {
        Self::Problem(problem)
    }
}

impl From<chat_files::Error> for Stop {
    fn from(error: chat_files::Error) -> Self {
        match error {
            chat_files::Error::Refused(denied) => invalid(denied.status, &denied.error),
            chat_files::Error::Io(_) => Self::Problem(UNAVAILABLE),
        }
    }
}

fn refused(status: u16, code: &str, error: &str) -> Stop {
    Stop::Refused(Box::new(refusal(status, code, error)))
}

fn invalid(status: u16, error: &str) -> Stop {
    refused(status, "INVALID_INPUT", error)
}

fn settle(step: Step<Reply>) -> Result<Reply, Problem> {
    match step {
        Ok(reply) => Ok(reply),
        Err(Stop::Refused(reply)) => Ok(*reply),
        Err(Stop::Problem(problem)) => Err(problem),
    }
}

/// The console's refusal for a caller other than the owner.
fn owner_only(target: &Target) -> &'static str {
    match target {
        Target::Link => "Join the room before linking files",
        Target::AddEmote => "Only the user adds emotes",
        Target::RemoveEmote(_) => "You cannot remove emotes here (emotes.remove)",
        _ => "Join the room before attaching files",
    }
}

/// The `name`, `type` and `scope` of a request's query, each given at most once.
#[derive(Default, Deserialize)]
struct Query {
    name: Option<String>,
    #[serde(rename = "type")]
    kind: Option<String>,
    scope: Option<String>,
}

impl Query {
    fn read(raw: Option<&str>) -> Step<Self> {
        let malformed = || invalid(400, "Send each of name, type and scope once");
        let mut arguments = form_arguments(raw).ok_or_else(malformed)?;
        arguments.retain(|key, _| matches!(key.as_str(), "name" | "type" | "scope"));
        serde_json::from_value(arguments.into()).map_err(|_| malformed())
    }

    fn global(&self) -> bool {
        self.scope.as_deref() == Some("global")
    }
}

fn octet_stream(headers: &HeaderMap) -> bool {
    headers
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .and_then(|kind| kind.split(';').next())
        .is_some_and(|kind| kind.trim().eq_ignore_ascii_case("application/octet-stream"))
}

/// The raw bytes of an upload: the file's own type rides the query, so the body is never parsed.
async fn read_bytes(
    request: Request<Incoming>,
    limit: usize,
    window: Option<Duration>,
    (wrong_type, too_large): (&str, &str),
) -> Step<Bytes> {
    if !octet_stream(request.headers()) {
        return Err(invalid(400, wrong_type));
    }
    let read = match window {
        Some(window) => read_body_within(request, limit, window).await,
        None => read_bounded_body(request, limit).await,
    };
    read.map_err(|problem| match problem.status {
        413 => invalid(413, too_large),
        _ => Stop::Problem(problem),
    })
}

async fn read_link(request: Request<Incoming>) -> Step<Change> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Link {
        path: String,
    }
    let body = read_json_body(request, 8192).await?;
    match serde_json::from_slice::<Link>(&body) {
        Ok(link) if link.path.encode_utf16().count() <= 4096 => Ok(Change::Link(link.path)),
        _ => Err(invalid(
            400,
            "Send { path } with the file's absolute shared-drive path",
        )),
    }
}

async fn read_change(target: Target, request: Request<Incoming>) -> Step<Change> {
    let query = Query::read(request.uri().query())?;
    Ok(match target {
        Target::Upload => Change::Upload {
            data: read_bytes(
                request,
                MAX_FILE_BYTES,
                Some(UPLOAD_WINDOW),
                ("Send the file as application/octet-stream", LARGEST_FILE),
            )
            .await?,
            name: query.name.unwrap_or_else(|| "file".to_owned()),
            kind: query.kind.unwrap_or_default(),
        },
        Target::AddEmote => Change::AddEmote {
            data: read_bytes(
                request,
                MAX_EMOTE_BYTES,
                None,
                ("Send the image as application/octet-stream", LARGEST_EMOTE),
            )
            .await?,
            global: query.global(),
            name: query.name.unwrap_or_default(),
            kind: query.kind.unwrap_or_default(),
        },
        Target::RemoveEmote(name) => Change::RemoveEmote {
            global: query.global(),
            name: name.ok_or_else(no_such_emote)?,
        },
        Target::Link => read_link(request).await?,
        Target::Download(_) | Target::Emotes | Target::EmoteImage(_) => {
            return Err(NOT_FOUND.into());
        }
    })
}

fn no_such_emote() -> Stop {
    refused(404, "NOT_FOUND", "No such emote")
}

impl Office {
    pub(in crate::office_http::rooms) async fn write_files(
        &self,
        room: Option<RoomId>,
        target: Target,
        browser: CurrentStatus,
        request: Request<Incoming>,
        long_response: &mpsc::Sender<Duration>,
    ) -> Result<Reply, Problem> {
        if !primary_owner(&browser) {
            return Ok(refusal(403, "FORBIDDEN", owner_only(&target)));
        }
        let upload = matches!(target, Target::Upload);
        if upload {
            // A large file outlives an ordinary request, and the connection ends with it.
            let _ = long_response.try_send(TRANSFER_LIFETIME);
        }
        let written = async {
            let room = room.ok_or(NOT_FOUND)?.0;
            let change = read_change(target, request).await?;
            Ok(self
                .execute_chat_write(room, browser, Write::Files(change))
                .await?)
        };
        let written = settle(written.await);
        if !upload {
            return written;
        }
        let mut reply = written.unwrap_or_else(Problem::reply);
        reply.headers_mut().insert(
            header::CONNECTION,
            header::HeaderValue::from_static("close"),
        );
        Ok(reply)
    }
}

fn file_reply(file: &ChatFile, linked: bool) -> Step<Reply> {
    #[derive(Serialize)]
    struct Added<'a> {
        id: &'a str,
        name: &'a str,
        size: u64,
        #[serde(rename = "type")]
        kind: &'a str,
        #[serde(skip_serializing_if = "std::ops::Not::not")]
        linked: bool,
    }
    #[derive(Serialize)]
    struct Saved<'a> {
        file: Added<'a>,
    }
    Ok(serialize_success(Saved {
        file: Added {
            id: &file.id,
            name: &file.name,
            size: file.size,
            kind: &file.kind,
            linked,
        },
    })?)
}

impl WritingAuthority<'_> {
    pub(super) fn change_files(
        &self,
        writer: &mut LiveChat,
        change: Change,
    ) -> Result<Reply, Problem> {
        settle(match change {
            Change::Upload { name, kind, data } => self.upload(
                writer,
                &Upload {
                    name: &name,
                    kind: &kind,
                    data: &data,
                    by: "user",
                },
            ),
            Change::Link(path) => self.link(writer, &path),
            Change::AddEmote {
                name,
                kind,
                global,
                data,
            } => {
                let scope = if global {
                    Scope::Global
                } else {
                    Scope::Room(self.target)
                };
                self.add_emote(
                    writer,
                    &NewEmote {
                        name: &name,
                        scope,
                        kind: &kind,
                        data: &data,
                    },
                )
            }
            Change::RemoveEmote { name, global } => self.remove_emote(writer, &name, global),
        })
    }

    /// What the room's messages name, or no such channel for this owner.
    fn references(&self, root: &Path) -> Step<AttachmentReferences> {
        office_rooms::attachment_references(root, self.target, Audience::PrimaryOwner)
            .map_err(|_| UNAVAILABLE)?
            .ok_or(Stop::Problem(NOT_FOUND))
    }

    fn room_present(&self, root: &Path) -> Step<()> {
        if office_rooms::room_present(root, self.target, Audience::PrimaryOwner)
            .map_err(|_| UNAVAILABLE)?
        {
            Ok(())
        } else {
            Err(NOT_FOUND.into())
        }
    }

    /// The browser's sign-in, still current. Sessions cannot change while the guard is held.
    fn admitted(&self, root: &Path) -> Step<MutexGuard<'_, OfficeSessions>> {
        self.admit(root)
            .ok_or_else(|| Stop::Problem(ReadRefusal::SignIn.into()))
    }

    fn upload(&self, writer: &mut LiveChat, upload: &Upload<'_>) -> Step<Reply> {
        let root = writer.root().to_owned();
        let references = self.references(&root)?;
        // The bytes are written without holding the sessions: nothing names an upload until a post does.
        drop(self.admitted(&root)?);
        let mut store = self.chat_files.writer(writer)?;
        let now = now_ms() as i64;
        // Uploads nobody attached within the grace period stop counting against the room.
        store.prune_unreferenced(
            self.target,
            references.kept(),
            now,
            chat_files::ORPHAN_GRACE_MS,
        )?;
        file_reply(&store.add(self.target, upload, now)?, false)
    }

    fn link(&self, writer: &mut LiveChat, path: &str) -> Step<Reply> {
        let root = writer.root().to_owned();
        let references = self.references(&root)?;
        let checked = self.chat_files.check_link(path).map_err(|denied| {
            let code = match denied.status {
                404 => "NOT_FOUND",
                403 => "FORBIDDEN",
                _ => "INVALID_INPUT",
            };
            refused(denied.status, code, &denied.error)
        })?;
        let _sessions = self.admitted(&root)?;
        let mut store = self.chat_files.writer(writer)?;
        let now = now_ms() as i64;
        store.prune_unreferenced(
            self.target,
            references.kept(),
            now,
            chat_files::ORPHAN_GRACE_MS,
        )?;
        file_reply(&store.add_link(self.target, &checked, "user", now)?, true)
    }

    fn add_emote(&self, writer: &mut LiveChat, emote: &NewEmote<'_>) -> Step<Reply> {
        #[derive(Serialize)]
        struct Added<'a> {
            name: &'a str,
            scope: &'a str,
        }
        #[derive(Serialize)]
        struct Saved<'a> {
            emote: Added<'a>,
        }
        let root = writer.root().to_owned();
        self.room_present(&root)?;
        let _sessions = self.admitted(&root)?;
        let added = self
            .chat_files
            .writer(writer)?
            .add_emote(emote, now_ms() as i64)?;
        Ok(serialize_success(Saved {
            emote: Added {
                name: &added.name,
                scope: &added.scope,
            },
        })?)
    }

    fn remove_emote(&self, writer: &mut LiveChat, name: &str, global: bool) -> Step<Reply> {
        #[derive(Serialize)]
        struct Removed<'a> {
            name: &'a str,
        }
        let root = writer.root().to_owned();
        self.room_present(&root)?;
        let _sessions = self.admitted(&root)?;
        let scope = if global {
            Scope::Global
        } else {
            Scope::Room(self.target)
        };
        if !self.chat_files.writer(writer)?.remove_emote(name, scope)? {
            return Err(no_such_emote());
        }
        Ok(serialize_success(Removed { name })?)
    }
}
