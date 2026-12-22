//! Custom emotes: small images a room, or every room, can use by name.
use super::{
    ChatFiles, Error, MAX_EMOTE_BYTES, Refusal, Writer, bad_room,
    folder::{self, Folder},
    index::Index,
    inline::emote_type,
    name,
};
use serde::{Deserialize, Serialize};
use std::io;

const FOLDER: &str = "chatroom-emotes";
const GLOBAL: &str = "global";

/// One listed emote.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Emote {
    pub name: String,
    /// `global`, or the id of the room it belongs to.
    pub scope: String,
    #[serde(rename = "type", default)]
    kind: String,
    /// The image, as `<scope>/<name>.<extension>` below the emote folder.
    #[serde(default)]
    file: String,
}

impl Emote {
    pub fn global(&self) -> bool {
        self.scope == GLOBAL
    }

    /// The image's own name, when the entry keeps it where this store puts emote images.
    fn leaf(&self) -> Option<&str> {
        let (scope, leaf) = self.file.split_once('/')?;
        (scope == self.scope && folder::is_leaf(scope) && folder::is_leaf(leaf)).then_some(leaf)
    }
}

/// A new index entry, in the console's field order.
#[derive(Serialize)]
struct Entry<'a> {
    name: &'a str,
    scope: &'a str,
    #[serde(rename = "type")]
    kind: &'a str,
    file: &'a str,
    at: i64,
}

/// Who can use an emote.
#[derive(Clone, Copy)]
pub enum Scope<'a> {
    Global,
    Room(&'a str),
}

pub struct NewEmote<'a> {
    pub name: &'a str,
    pub scope: Scope<'a>,
    /// The content type the sender declared.
    pub kind: &'a str,
    pub data: &'a [u8],
}

/// An emote image ready to send.
pub struct EmoteImage {
    pub kind: &'static str,
    pub bytes: Vec<u8>,
}

fn scope_name<'a>(scope: Scope<'a>) -> &'a str {
    match scope {
        Scope::Global => GLOBAL,
        Scope::Room(room) => room,
    }
}

impl ChatFiles {
    fn emote_folder(&self) -> io::Result<Option<Folder>> {
        match Folder::at(&self.root)? {
            Some(root) => root.child(FOLDER),
            None => Ok(None),
        }
    }

    /// The emotes a room can use: its own first, then the global ones its own do not shadow. An
    /// unreadable index has no emotes, as in the console.
    pub fn emotes_for(&self, room: &str) -> Vec<Emote> {
        let folder = self.emote_folder().ok().flatten();
        let all = Index::<Emote>::view(folder.as_ref())
            .into_entries()
            .collect::<Vec<_>>();
        let (own, other): (Vec<_>, Vec<_>) = all.into_iter().partition(|emote| emote.scope == room);
        let shared = other
            .into_iter()
            .filter(|emote| emote.global() && own.iter().all(|mine| mine.name != emote.name))
            .collect::<Vec<_>>();
        own.into_iter().chain(shared).collect()
    }

    /// The image of the emote a room sees under that name.
    pub fn emote_image(&self, room: &str, name: &str) -> Result<Option<EmoteImage>, Error> {
        let Some(emote) = self
            .emotes_for(room)
            .into_iter()
            .find(|emote| emote.name == name)
        else {
            return Ok(None);
        };
        let (Some((kind, _)), Some(leaf)) = (emote_type(&emote.kind), emote.leaf()) else {
            return Ok(None);
        };
        let scope = match self.emote_folder()? {
            Some(folder) => folder.child(&emote.scope)?,
            None => None,
        };
        let bytes = match scope {
            Some(scope) => scope.read(leaf, MAX_EMOTE_BYTES)?,
            None => None,
        };
        Ok(bytes.map(|bytes| EmoteImage { kind, bytes }))
    }
}

impl Writer<'_> {
    fn emote_folder_for_update(&self) -> io::Result<Folder> {
        Folder::at(&self.files.root)?
            .ok_or(io::ErrorKind::NotFound)?
            .child_or_create(FOLDER)
    }

    /// Add an emote, replacing one of the same name in the same scope.
    pub fn add_emote(&mut self, emote: &NewEmote<'_>, now: i64) -> Result<Emote, Error> {
        if !name::is_emote_name(emote.name) {
            return Err(Refusal::new(
                400,
                "An emote name is 2-32 lowercase letters, digits or underscores",
            )
            .into());
        }
        let Some((kind, extension)) = emote_type(emote.kind) else {
            return Err(Refusal::new(415, "An emote is a PNG, GIF, WebP or JPEG image").into());
        };
        if emote.data.is_empty() || emote.data.len() > MAX_EMOTE_BYTES {
            let kilobytes = MAX_EMOTE_BYTES / 1024;
            return Err(
                Refusal::new(413, format!("An emote image can be at most {kilobytes} KB")).into(),
            );
        }
        let scope = scope_name(emote.scope);
        if matches!(emote.scope, Scope::Room(room) if !name::is_room(room)) {
            return Err(bad_room().into());
        }
        let folder = self.emote_folder_for_update()?;
        let mut index = Index::<Emote>::for_update(&folder)?;
        let images = folder.child_or_create(scope)?;
        let leaf = format!("{}.{extension}", emote.name);
        images.publish(&leaf, emote.data, 0o600)?;
        let same = |listed: &Emote| listed.name == emote.name && listed.scope == scope;
        for replaced in index.entries().filter(|listed| same(listed)) {
            if let Some(old) = replaced.leaf().filter(|old| *old != leaf) {
                images.remove(old)?;
            }
        }
        index.retain(|listed| !same(listed));
        let added = Emote {
            name: emote.name.to_owned(),
            scope: scope.to_owned(),
            kind: kind.to_owned(),
            file: format!("{scope}/{leaf}"),
        };
        let entry = Entry {
            name: &added.name,
            scope: &added.scope,
            kind: &added.kind,
            file: &added.file,
            at: now,
        };
        index.push(&entry, added.clone())?;
        index.publish(&folder)?;
        Ok(added)
    }

    /// Remove the emote of that name in that scope. Returns whether there was one.
    pub fn remove_emote(&mut self, name: &str, scope: Scope<'_>) -> Result<bool, Error> {
        let scope = scope_name(scope);
        let Some(folder) = self.files.emote_folder()? else {
            return Ok(false);
        };
        let mut index = Index::<Emote>::for_update(&folder)?;
        let Some(hit) = index
            .entries()
            .find(|listed| listed.name == name && listed.scope == scope)
            .cloned()
        else {
            return Ok(false);
        };
        if let Some(leaf) = hit.leaf()
            && let Some(images) = folder.child(scope)?
        {
            images.remove(leaf)?;
        }
        // The console removes the one entry it found, and leaves a duplicate for the next removal.
        let mut removed = false;
        index.retain(|listed| {
            let first = !removed && *listed == hit;
            removed |= first;
            !first
        });
        index.publish(&folder)?;
        Ok(true)
    }
}
