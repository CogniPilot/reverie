//! Chat attachments and custom emotes, in the on-disk layout of the installed console.
//!
//! Attachments: `<base>/<room>/<file id>-<safe name>`, listed per room in `index.json`. The base is the
//! shared attachments folder when one is configured, else `<data>/chatroom-files`. The stored path is how an
//! attachment reaches an employee's pane, so it does not change here.
//!
//! Emotes: `<data>/chatroom-emotes/<scope>/<name>.<ext>`, scope `global` or a room id, listed in
//! `<data>/chatroom-emotes/index.json`.
//!
//! Readers take no lock: every file and every index is published by one rename. Writers go through
//! [`Writer`], which only the holder of the chat writer can obtain, so index updates never interleave.
mod emotes;
mod folder;
mod index;
mod inline;
mod linked;
mod name;
#[cfg(test)]
mod tests;

use crate::{chat_database::office_rooms::LiveChat, private_fs::random_uuid};
pub use emotes::{Emote, EmoteImage, NewEmote, Scope};
use folder::Folder;
use index::Index;
pub use inline::{VIDEO_SNIFF_BYTES, inline_image, inline_video};
pub use linked::Checked;
pub use name::{is_emote_name, safe_file_name};
use reverie_core::sensitive_path;
use serde::{Deserialize, Serialize};
use std::{
    borrow::Cow,
    collections::HashSet,
    fs::File,
    io,
    marker::PhantomData,
    os::unix::fs::FileExt,
    path::{Path, PathBuf},
};

/// The largest upload.
pub const MAX_FILE_BYTES: usize = 25 * 1024 * 1024;
/// The uploads one room may hold. Linked files do not count.
pub const MAX_ROOM_BYTES: u64 = 2 * 1024 * 1024 * 1024;
/// The largest emote image.
pub const MAX_EMOTE_BYTES: usize = 256 * 1024;
/// An upload no message names is kept this long: a message may still be on its way.
pub const ORPHAN_GRACE_MS: i64 = 60 * 60 * 1000;

/// A refusal in the console's words, with the HTTP status the console gives it.
#[derive(Debug, PartialEq)]
pub struct Refusal {
    pub status: u16,
    pub error: Cow<'static, str>,
}

impl Refusal {
    fn new(status: u16, error: impl Into<Cow<'static, str>>) -> Self {
        Self {
            status,
            error: error.into(),
        }
    }
}

#[derive(Debug)]
pub enum Error {
    Refused(Refusal),
    Io(io::Error),
}

impl From<io::Error> for Error {
    fn from(error: io::Error) -> Self {
        if error.raw_os_error() == Some(libc::ENAMETOOLONG) {
            Self::Refused(Refusal::new(400, "That file name is too long"))
        } else {
            Self::Io(error)
        }
    }
}

impl From<Refusal> for Error {
    fn from(refusal: Refusal) -> Self {
        Self::Refused(refusal)
    }
}

/// Owner-selected places outside the data directory, each an absolute path when set.
#[derive(Clone, Default)]
pub struct Places {
    /// The shared attachments folder, mounted at the same path in the Office and in laptops.
    pub attachments: Option<PathBuf>,
    /// The shared drive whose files can be linked.
    pub workspace: Option<PathBuf>,
    /// The home directory of the account that runs the Office.
    pub home: Option<PathBuf>,
}

/// What the sensitive-path guard protects for this Office.
struct Sensitive {
    data: String,
    home: Option<String>,
}

impl Sensitive {
    fn blocks(&self, path: &str) -> bool {
        sensitive_path::blocked(
            path,
            sensitive_path::Roots {
                data: &[&self.data],
                home: self.home.as_deref(),
            },
        )
    }
}

pub struct ChatFiles {
    root: PathBuf,
    attachments: Option<PathBuf>,
    workspace: Option<PathBuf>,
    sensitive: Sensitive,
    max_file: usize,
    max_room: u64,
}

/// Where a listed file's bytes are.
#[derive(Clone, Debug, PartialEq)]
enum Place {
    /// The file name inside the room folder.
    Stored(String),
    /// A shared-drive path, read live. Nothing was copied.
    Linked(String),
}

/// One listed attachment.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(try_from = "Listed")]
pub struct ChatFile {
    pub id: String,
    pub name: String,
    pub size: u64,
    pub kind: String,
    /// When it was added, in milliseconds.
    pub at: i64,
    place: Place,
}

impl ChatFile {
    /// The shared-drive path of a linked file.
    pub fn link(&self) -> Option<&str> {
        match &self.place {
            Place::Linked(path) => Some(path),
            Place::Stored(_) => None,
        }
    }
}

/// An index entry as the console wrote it.
#[derive(Deserialize)]
struct Listed {
    id: String,
    name: String,
    size: f64,
    #[serde(rename = "type")]
    kind: String,
    at: f64,
    #[serde(default)]
    stored: String,
    link: Option<String>,
}

impl TryFrom<Listed> for ChatFile {
    type Error = &'static str;

    fn try_from(listed: Listed) -> Result<Self, Self::Error> {
        const WHOLE: f64 = 9_007_199_254_740_992.0;
        let whole = |number: f64| number.fract() == 0.0 && number.abs() <= WHOLE;
        if listed.id.is_empty() || !whole(listed.size) || listed.size < 0.0 || !whole(listed.at) {
            return Err("Invalid attachment entry");
        }
        let place = match listed.link {
            Some(path) => Place::Linked(path),
            // An upload is always `<id>-<name>` in its own room folder; anything else is not ours to open.
            None if folder::is_leaf(&listed.stored)
                && listed
                    .stored
                    .strip_prefix(&listed.id)
                    .is_some_and(|rest| rest.starts_with('-')) =>
            {
                Place::Stored(listed.stored)
            }
            None => return Err("Invalid attachment entry"),
        };
        Ok(Self {
            id: listed.id,
            name: listed.name,
            size: listed.size as u64,
            kind: listed.kind,
            at: listed.at as i64,
            place,
        })
    }
}

/// A new index entry, in the console's field order.
#[derive(Serialize)]
struct Entry<'a> {
    id: &'a str,
    name: &'a str,
    size: u64,
    #[serde(rename = "type")]
    kind: &'a str,
    at: i64,
    by: &'a str,
    stored: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    link: Option<&'a str>,
}

/// Bytes to keep in a room.
pub struct Upload<'a> {
    pub name: &'a str,
    /// The content type the sender declared.
    pub kind: &'a str,
    pub data: &'a [u8],
    /// `user`, or the uploading session.
    pub by: &'a str,
}

/// A file ready to send.
pub struct Served {
    pub file: File,
    pub size: u64,
    pub name: String,
    /// The type to show it under in place; a download when there is none.
    pub inline: Option<&'static str>,
    pub linked: bool,
}

pub enum Opened {
    File(Served),
    Missing,
    /// A linked file that no longer qualifies, with the console's reason.
    Blocked(Refusal),
}

fn bad_room() -> Refusal {
    Refusal::new(400, "Bad room id")
}

impl ChatFiles {
    /// `root` is the Office data directory, already resolved.
    pub fn new(root: PathBuf, places: Places) -> Self {
        let absolute = |path: Option<PathBuf>| path.filter(|path| path.is_absolute());
        let text = |path: &Path| path.to_string_lossy().into_owned();
        Self {
            sensitive: Sensitive {
                data: text(&root),
                home: absolute(places.home).as_deref().map(text),
            },
            root,
            attachments: absolute(places.attachments),
            workspace: absolute(places.workspace),
            max_file: MAX_FILE_BYTES,
            max_room: MAX_ROOM_BYTES,
        }
    }

    /// The folder that holds one folder per room.
    fn base(&self) -> PathBuf {
        self.attachments
            .clone()
            .unwrap_or_else(|| self.root.join("chatroom-files"))
    }

    fn room(&self, room: &str) -> io::Result<Option<Folder>> {
        if !name::is_room(room) {
            return Ok(None);
        }
        match Folder::at(&self.base())? {
            Some(base) => base.child(room),
            None => Ok(None),
        }
    }

    /// The room's attachments. A room without a readable index has none, as in the console.
    pub fn list(&self, room: &str) -> Vec<ChatFile> {
        let folder = self.room(room).ok().flatten();
        Index::view(folder.as_ref()).into_entries().collect()
    }

    /// A file as a message records it: the console's attachment fields, with the absolute path of a
    /// stored file or the shared-drive path of a linked one.
    pub fn attachment(&self, room: &str, file: &ChatFile) -> reverie_contracts::js_json::Value {
        use reverie_contracts::js_json::{Object, Value};
        let text = |value: &str| Value::String(value.encode_utf16().collect());
        let path = match &file.place {
            Place::Linked(path) => path.clone(),
            Place::Stored(stored) => self
                .base()
                .join(room)
                .join(stored)
                .to_string_lossy()
                .into_owned(),
        };
        let mut entry = Object::default();
        entry.set("id", text(&file.id));
        entry.set("name", text(&file.name));
        entry.set("size", Value::Number(file.size as f64));
        entry.set("type", text(&file.kind));
        entry.set("path", text(&path));
        if file.link().is_some() {
            entry.set("linked", Value::Bool(true));
        }
        Value::Object(entry)
    }

    pub fn find(&self, room: &str, id: &str) -> Option<ChatFile> {
        self.list(room).into_iter().find(|file| file.id == id)
    }

    /// Open a listed file for sending. A linked file is checked against the shared drive again now.
    pub fn open(&self, room: &str, id: &str) -> Result<Opened, Error> {
        let Some(listed) = self.find(room, id) else {
            return Ok(Opened::Missing);
        };
        let (file, size) = match &listed.place {
            Place::Stored(leaf) => {
                let stored = match self.room(room)? {
                    Some(folder) => folder.open(leaf).ok().flatten(),
                    None => None,
                };
                let Some(stored) = stored else {
                    return Ok(Opened::Missing);
                };
                stored
            }
            Place::Linked(path) => {
                match linked::open(path, self.workspace.as_deref(), &self.sensitive) {
                    Ok(opened) => opened,
                    Err(linked::Unread::Missing) => return Ok(Opened::Missing),
                    Err(linked::Unread::Blocked(refusal)) => return Ok(Opened::Blocked(refusal)),
                }
            }
        };
        let inline = match inline_image(&listed.kind) {
            Some(kind) => Some(kind),
            None if listed.kind.starts_with("video/") => {
                let mut head = [0; VIDEO_SNIFF_BYTES];
                let read = file.read_at(&mut head, 0)?;
                inline_video(&listed.kind, &head[..read])
            }
            None => None,
        };
        Ok(Opened::File(Served {
            file,
            size,
            name: listed.name,
            inline,
            linked: matches!(listed.place, Place::Linked(_)),
        }))
    }

    /// Check a shared-drive path offered as a link.
    pub fn check_link(&self, path: &str) -> Result<Checked, Refusal> {
        linked::check(path, self.workspace.as_deref(), &self.sensitive)
    }

    /// The writer of this Office's attachments and emotes. Holding the chat writer is the proof that no
    /// other write to them is in flight.
    pub fn writer<'a>(&'a self, chat: &'a mut LiveChat) -> Result<Writer<'a>, Error> {
        if chat.root() != self.root {
            return Err(Error::Io(io::ErrorKind::InvalidInput.into()));
        }
        Ok(Writer {
            files: self,
            chat: PhantomData,
        })
    }
}

pub struct Writer<'a> {
    files: &'a ChatFiles,
    chat: PhantomData<&'a mut LiveChat>,
}

impl Writer<'_> {
    fn room_for_update(&self, room: &str) -> Result<Folder, Error> {
        if !name::is_room(room) {
            return Err(bad_room().into());
        }
        Ok(Folder::create_at(&self.files.base())?.child_or_create(room)?)
    }

    /// Keep an upload in the room.
    pub fn add(&mut self, room: &str, upload: &Upload<'_>, now: i64) -> Result<ChatFile, Error> {
        if upload.data.is_empty() {
            return Err(Refusal::new(400, "Empty file").into());
        }
        if upload.data.len() > self.files.max_file {
            let megabytes = (self.files.max_file as f64 / 1024.0 / 1024.0).round();
            return Err(Refusal::new(413, format!("A file can be at most {megabytes} MB")).into());
        }
        let folder = self.room_for_update(room)?;
        let mut index = Index::<ChatFile>::for_update(&folder)?;
        let used: u64 = index
            .entries()
            .filter(|file| file.link().is_none())
            .fold(0, |used, file| used.saturating_add(file.size));
        if used.saturating_add(upload.data.len() as u64) > self.files.max_room {
            return Err(Refusal::new(
                413,
                "This room has used its 2 GB of attachments; delete the room or older files",
            )
            .into());
        }
        let id = random_uuid().map_err(io::Error::other)?;
        let name = safe_file_name(upload.name);
        let stored = format!("{id}-{name}");
        // Laptops read the shared folder; the data directory stays private to the owner.
        let mode = if self.files.attachments.is_some() {
            0o444
        } else {
            0o600
        };
        folder.publish(&stored, upload.data, mode)?;
        let file = ChatFile {
            id,
            name,
            size: upload.data.len() as u64,
            kind: name::stored_type(upload.kind),
            at: now,
            place: Place::Stored(stored),
        };
        self.list_new(&folder, &mut index, file, upload.by)
    }

    /// Record a reference to a checked shared-drive file: no copy, and no size limit.
    pub fn add_link(
        &mut self,
        room: &str,
        checked: &Checked,
        by: &str,
        now: i64,
    ) -> Result<ChatFile, Error> {
        let folder = self.room_for_update(room)?;
        let mut index = Index::for_update(&folder)?;
        let file = ChatFile {
            id: random_uuid().map_err(io::Error::other)?,
            name: safe_file_name(&checked.name),
            size: checked.size,
            kind: name::stored_type(checked.kind),
            at: now,
            place: Place::Linked(checked.path.clone()),
        };
        self.list_new(&folder, &mut index, file, by)
    }

    fn list_new(
        &self,
        folder: &Folder,
        index: &mut Index<ChatFile>,
        file: ChatFile,
        by: &str,
    ) -> Result<ChatFile, Error> {
        let (stored, link) = match &file.place {
            Place::Stored(leaf) => (leaf.as_str(), None),
            Place::Linked(path) => ("", Some(path.as_str())),
        };
        let entry = Entry {
            id: &file.id,
            name: &file.name,
            size: file.size,
            kind: &file.kind,
            at: file.at,
            by,
            stored,
            link,
        };
        index.push(&entry, file.clone())?;
        index.publish(folder)?;
        Ok(file)
    }

    /// Drop uploads no message names once they are older than `grace` milliseconds: a paste that was
    /// cancelled or a send that failed must not hold the room's budget forever. Returns how many went.
    pub fn prune_unreferenced(
        &mut self,
        room: &str,
        referenced: &HashSet<String>,
        now: i64,
        grace: i64,
    ) -> Result<usize, Error> {
        if !name::is_room(room) {
            return Err(bad_room().into());
        }
        let Some(folder) = self.files.room(room)? else {
            return Ok(0);
        };
        let mut index = Index::<ChatFile>::for_update(&folder)?;
        let stale = index
            .entries()
            .filter(|file| !referenced.contains(&file.id) && now - file.at > grace)
            .cloned()
            .collect::<Vec<_>>();
        if stale.is_empty() {
            return Ok(0);
        }
        // A linked file is only forgotten: its target belongs to the shared drive, not to the room.
        for file in &stale {
            if let Place::Stored(leaf) = &file.place {
                folder.remove(leaf)?;
            }
        }
        let gone = stale.iter().map(|file| &file.id).collect::<HashSet<_>>();
        index.retain(|file| !gone.contains(&file.id));
        index.publish(&folder)?;
        Ok(stale.len())
    }
}

#[cfg(test)]
impl ChatFiles {
    fn with_limits(mut self, max_file: usize, max_room: u64) -> Self {
        (self.max_file, self.max_room) = (max_file, max_room);
        self
    }
}
