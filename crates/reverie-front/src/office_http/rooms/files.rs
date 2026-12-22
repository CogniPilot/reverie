//! Chat attachments and custom emotes for the primary owner, with the installed console's replies.
//!
//! The files stay where the console keeps them (`reverie_store::chat_files`), so the paired console and
//! this Office read the same rooms. Invited humans and employees still reach these routes through the
//! paired console.
mod download;
mod range;

use super::{NOT_FOUND, Office, Problem, Reply, RoomId, UNAVAILABLE, decode_id, live_session};
use crate::{
    office_http::{headers::path_component, response_with_body, serialize_success},
    owner_identity::CurrentStatus,
};
use http_body_util::{BodyExt, Full};
use hyper::{
    Method, Request,
    body::{Bytes, Incoming},
    header,
};
use reverie_store::{
    chat_database::office_rooms::{self, Audience},
    chat_files::{ChatFiles, Places},
    owner_account::office_identity::Role,
};
use serde::Serialize;
use std::{path::PathBuf, time::Duration};
use tokio::sync::mpsc;

/// Nothing a file or an emote image carries may run or load anything.
const SANDBOX: header::HeaderValue =
    header::HeaderValue::from_static("default-src 'none'; sandbox");
/// How long a file may take to arrive or leave. The connection closes with the transfer.
pub(super) const TRANSFER_LIFETIME: Duration = Duration::from_secs(600);
const READERS: Problem = Problem::new(
    403,
    "This Office serves attachments and emotes to the primary owner only",
);

/// What a request asks of a room's files.
pub(in crate::office_http) enum Target {
    Upload,
    Link,
    /// The file to send, when its id is one this Office can name.
    Download(Option<String>),
    Emotes,
    AddEmote,
    EmoteImage(Option<String>),
    RemoveEmote(Option<String>),
}

pub(in crate::office_http) struct Route {
    room: Option<RoomId>,
    target: Target,
}

fn name(raw: &str) -> Option<String> {
    path_component(raw, 1200).filter(|name| !name.is_empty())
}

impl Route {
    pub(super) fn at(method: &Method, path: &str) -> Option<Self> {
        let (room, tail) = path.strip_prefix("/api/chatrooms/")?.split_once('/')?;
        let parts = tail.split('/').collect::<Vec<_>>();
        let target = match (method, parts.as_slice()) {
            (&Method::POST, ["files"]) => Target::Upload,
            (&Method::POST, ["links"]) => Target::Link,
            (&Method::GET, ["files", file]) => Target::Download(name(file)),
            (&Method::GET, ["emotes"]) => Target::Emotes,
            (&Method::POST, ["emotes"]) => Target::AddEmote,
            (&Method::GET, ["emotes", emote, "image"]) => Target::EmoteImage(name(emote)),
            (&Method::DELETE, ["emotes", emote]) => Target::RemoveEmote(name(emote)),
            _ => return None,
        };
        Some(Self {
            room: decode_id(room),
            target,
        })
    }

    pub(super) fn writes(&self) -> bool {
        !matches!(
            self.target,
            Target::Download(_) | Target::Emotes | Target::EmoteImage(_)
        )
    }
}

/// The store over this Office's data, with the shared places the installing service selected.
pub(in crate::office_http) fn chat_files(root: PathBuf) -> ChatFiles {
    let place = |name: &str| {
        std::env::var_os(name)
            .filter(|path| !path.is_empty())
            .map(PathBuf::from)
    };
    ChatFiles::new(
        root,
        Places {
            attachments: place("REVERIE_SHARED_ATTACHMENTS_PATH"),
            workspace: place("REVERIE_SHARED_WORKSPACE_PATH"),
            home: place("HOME"),
        },
    )
}

pub(super) fn primary_owner(browser: &CurrentStatus) -> bool {
    browser.scope == "owner" && browser.account.identity.role == Role::Owner
}

#[derive(Serialize)]
struct Listed {
    name: String,
    scope: &'static str,
}

impl Office {
    pub(super) async fn room_files(
        &self,
        route: Route,
        browser: CurrentStatus,
        request: Request<Incoming>,
        long_response: &mpsc::Sender<Duration>,
    ) -> Result<Reply, Problem> {
        let Route { room, target } = route;
        match target {
            Target::Download(file) => {
                self.download(room, file, browser, request.headers(), long_response)
                    .await
            }
            Target::Emotes => self.list_emotes(room, browser).await,
            Target::EmoteImage(emote) => self.emote_image(room, emote, browser).await,
            target => {
                self.write_files(room, target, browser, request, long_response)
                    .await
            }
        }
    }

    /// Read from the store for a room this owner can see, then confirm the browser is still signed in.
    async fn read_room_files<T: Send + 'static>(
        &self,
        room: Option<RoomId>,
        browser: &CurrentStatus,
        read: impl FnOnce(&ChatFiles, &str) -> Result<T, ()> + Send + 'static,
    ) -> Result<T, Problem> {
        if !primary_owner(browser) {
            return Err(READERS);
        }
        let room = room.ok_or(NOT_FOUND)?.0;
        let files = self.chat_files.clone();
        let found = self
            .reader
            .read_from(move |root| {
                if !office_rooms::room_present(root, &room, Audience::PrimaryOwner)
                    .map_err(|_| ())?
                {
                    return Ok(None);
                }
                read(&files, &room).map(Some)
            })
            .await
            .map_err(|_| UNAVAILABLE)?
            .ok_or(NOT_FOUND)?;
        drop(live_session(&self.sessions, browser).await?);
        Ok(found)
    }

    async fn list_emotes(
        &self,
        room: Option<RoomId>,
        browser: CurrentStatus,
    ) -> Result<Reply, Problem> {
        #[derive(Serialize)]
        struct Emotes {
            emotes: Vec<Listed>,
        }
        let emotes = self
            .read_room_files(room, &browser, |files, room| {
                Ok(files
                    .emotes_for(room)
                    .into_iter()
                    .map(|emote| Listed {
                        scope: if emote.global() { "global" } else { "room" },
                        name: emote.name,
                    })
                    .collect())
            })
            .await?;
        serialize_success(Emotes { emotes })
    }

    async fn emote_image(
        &self,
        room: Option<RoomId>,
        emote: Option<String>,
        browser: CurrentStatus,
    ) -> Result<Reply, Problem> {
        let image = self
            .read_room_files(room, &browser, move |files, room| match emote {
                Some(emote) => files.emote_image(room, &emote).map_err(|_| ()),
                None => Ok(None),
            })
            .await?;
        let Some(image) = image else {
            return Ok(super::refusal(404, "NOT_FOUND", "No such emote"));
        };
        let body = Full::new(Bytes::from(image.bytes)).boxed_unsync();
        let mut reply = response_with_body(200, image.kind, body);
        let headers = reply.headers_mut();
        headers.insert(header::CONTENT_SECURITY_POLICY, SANDBOX);
        headers.insert(
            header::CACHE_CONTROL,
            header::HeaderValue::from_static("private, max-age=3600"),
        );
        Ok(reply)
    }
}
