//! An `index.json` list as the console writes it, kept entry by entry.
//!
//! Each entry keeps its stored text, so rewriting the list changes only what was added or removed, and an
//! entry this reader cannot use is carried along untouched instead of being dropped.
use super::folder::Folder;
use serde::{Serialize, de::DeserializeOwned};
use serde_json::value::RawValue;
use std::io;

pub(super) const NAME: &str = "index.json";
/// Far above any list the room and emote limits allow.
const MAX_BYTES: usize = 64 * 1024 * 1024;

pub(super) struct Index<T> {
    entries: Vec<(Box<RawValue>, Option<T>)>,
}

impl<T> Default for Index<T> {
    fn default() -> Self {
        Self {
            entries: Vec::new(),
        }
    }
}

/// What a folder holds under the index name.
enum Stored<T> {
    Absent,
    /// Something that is not a list this reader can extend.
    Unreadable,
    List(Index<T>),
}

fn stored<T: DeserializeOwned>(folder: &Folder) -> io::Result<Stored<T>> {
    let bytes = match folder.read(NAME, MAX_BYTES) {
        Ok(Some(bytes)) => bytes,
        Ok(None) => return Ok(Stored::Absent),
        // A link, a directory or an oversized file under the index name.
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::InvalidInput | io::ErrorKind::InvalidData
            ) || error.raw_os_error() == Some(libc::ELOOP) =>
        {
            return Ok(Stored::Unreadable);
        }
        Err(error) => return Err(error),
    };
    let Ok(raw) = serde_json::from_slice::<Vec<Box<RawValue>>>(&bytes) else {
        return Ok(Stored::Unreadable);
    };
    let entries = raw
        .into_iter()
        .map(|entry| {
            let view = serde_json::from_str(entry.get()).ok();
            (entry, view)
        })
        .collect();
    Ok(Stored::List(Index { entries }))
}

impl<T: DeserializeOwned> Index<T> {
    /// The list for a reader. An absent or unreadable index has no entries, as in the console.
    pub(super) fn view(folder: Option<&Folder>) -> Self {
        match folder.map(stored) {
            Some(Ok(Stored::List(index))) => index,
            _ => Self::default(),
        }
    }

    /// The list for a writer. An unreadable index is set aside under a new name, never overwritten, and a
    /// read that failed stops the write.
    pub(super) fn for_update(folder: &Folder) -> io::Result<Self> {
        match stored(folder)? {
            Stored::List(index) => Ok(index),
            Stored::Absent => Ok(Self::default()),
            Stored::Unreadable => {
                let id = crate::private_fs::random_uuid().map_err(io::Error::other)?;
                folder.rename(NAME, &format!("{NAME}.unreadable-{id}"))?;
                Ok(Self::default())
            }
        }
    }
}

impl<T> Index<T> {
    /// The entries this reader understands, in stored order.
    pub(super) fn entries(&self) -> impl Iterator<Item = &T> {
        self.entries.iter().filter_map(|(_, view)| view.as_ref())
    }

    pub(super) fn into_entries(self) -> impl Iterator<Item = T> {
        self.entries.into_iter().filter_map(|(_, view)| view)
    }

    /// Keep the entries `keep` accepts. An entry this reader does not understand always stays.
    pub(super) fn retain(&mut self, mut keep: impl FnMut(&T) -> bool) {
        self.entries
            .retain(|(_, view)| view.as_ref().is_none_or(&mut keep));
    }

    pub(super) fn push(&mut self, stored: &impl Serialize, view: T) -> io::Result<()> {
        let raw = serde_json::value::to_raw_value(stored)?;
        self.entries.push((raw, Some(view)));
        Ok(())
    }

    /// Publish the list in one rename, private to the owner.
    pub(super) fn publish(&self, folder: &Folder) -> io::Result<()> {
        let raw = self.entries.iter().map(|(raw, _)| raw).collect::<Vec<_>>();
        folder.publish(NAME, &serde_json::to_vec(&raw)?, 0o600)
    }
}
