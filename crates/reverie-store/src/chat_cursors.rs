//! Read receipts and digest positions share the existing ordered JSON format.
//! Retain exact bytes because map iteration order determines eviction.
mod positions;
mod runtime;

use crate::error::{Result, StoreError, StoreFault, need};
use crate::private_document::{Document, Edit, Snapshot as DocumentSnapshot};
use crate::private_fs::private_stamp;
use indexmap::IndexMap;
use reverie_contracts::js_json::array_index;
use sha2::{Digest, Sha256};
use std::{path::Path, time::Duration};

pub use positions::{BoardPosition, Mark, SeenRow};
pub use runtime::Cursors;

const MAX_BYTES: usize = 64 * 1024 * 1024;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum CursorFile {
    Seen,
    Digest,
}

const CAPACITY: usize = 500;
type Marks = IndexMap<String, IndexMap<String, Mark>>;

fn decode(bytes: &[u8]) -> Result<Marks> {
    need(bytes.len() <= MAX_BYTES, StoreFault::StoreBound)?;
    let mut document: Marks =
        serde_json::from_slice(bytes).map_err(|_| StoreError::Refused(StoreFault::StoreBound))?;
    need(
        document.len() <= CAPACITY
            && document.values().all(|rooms| {
                rooms.len() <= CAPACITY && rooms.values().all(|mark| mark.at.is_finite())
            }),
        StoreFault::StoreBound,
    )?;
    // The previous reader builds its maps using Object.entries.
    document.sort_by_cached_key(|key, _| property_order(key));
    for rooms in document.values_mut() {
        rooms.sort_by_cached_key(|key, _| property_order(key));
    }
    Ok(document)
}

fn property_order(key: &str) -> u32 {
    array_index(&key.encode_utf16().collect::<Vec<_>>()).unwrap_or(u32::MAX)
}

pub struct Snapshot {
    pub bytes: Vec<u8>,
    revision: String,
    marks: Marks,
}

impl Snapshot {
    pub fn revision(&self) -> String {
        self.revision.clone()
    }

    pub(crate) fn mark(&self, session: &str, room: &str) -> Option<&Mark> {
        self.marks.get(session)?.get(room)
    }
}

fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn revision(snapshot: &DocumentSnapshot) -> String {
    snapshot
        .existing()
        .map_or_else(|| "missing".to_owned(), digest)
}

fn validate_existing(snapshot: &DocumentSnapshot) -> Result<()> {
    snapshot
        .existing()
        .map_or(Ok(()), |bytes| decode(bytes).map(drop))
}

impl CursorFile {
    pub fn for_path(path: &Path) -> Option<Self> {
        [Self::Seen, Self::Digest].into_iter().find(|kind| {
            path.file_name()
                .is_some_and(|name| name == kind.document().name)
        })
    }

    fn document(self) -> Document<'static> {
        let (name, lock) = match self {
            Self::Seen => ("chat-last-seen.json", "chat-last-seen.lock"),
            Self::Digest => ("chat-digest-cursor.json", "chat-digest-cursor.lock"),
        };
        Document {
            name,
            lock,
            temporary: ".chat-cursors-",
            bound: MAX_BYTES,
            stamp: private_stamp,
        }
    }

    pub fn read(self, root: &Path) -> Result<Snapshot> {
        let current = self.document().read(root)?;
        let revision = revision(&current);
        let bytes = if current.existing().is_some() {
            current.bytes
        } else {
            b"{}".to_vec()
        };
        let marks = decode(&bytes)?;
        Ok(Snapshot {
            revision,
            bytes,
            marks,
        })
    }

    /// A repeated save with a lost response can confirm identical bytes. Never
    /// replace another writer's generation with a stale in-memory snapshot.
    pub fn save(self, root: &Path, expected: &str, bytes: &[u8]) -> Result<String> {
        decode(bytes)?;
        self.document().update(root, Duration::ZERO, |current| {
            validate_existing(current)?;
            if current.existing() == Some(bytes) {
                return Ok(Edit::Confirm(digest(bytes)));
            }
            need(revision(current) == expected, StoreFault::Changed)?;
            Ok(Edit::Replace(bytes.to_vec(), digest(bytes)))
        })
    }

    /// Publish only the returned identities while retaining advances in other rooms.
    pub(crate) fn publish_page(
        root: &Path,
        session: &str,
        room: &str,
        expected: Option<&Mark>,
        rows: &[SeenRow],
        received: &[String],
        current: impl FnOnce() -> bool,
    ) -> Result<Option<Mark>> {
        Self::Seen
            .document()
            .update(root, Duration::ZERO, |snapshot| {
                let mut marks = snapshot
                    .existing()
                    .map(decode)
                    .transpose()?
                    .unwrap_or_default();
                let get = |marks: &Marks| marks.get(session)?.get(room).cloned();
                need(get(&marks).as_ref() == expected, StoreFault::Changed)?;
                let advanced = positions::seen(&mut marks, session, room, rows, received);
                need(current(), StoreFault::Changed)?;
                let mark = get(&marks);
                if advanced {
                    let encoded = positions::encode(&marks);
                    need(encoded.len() <= MAX_BYTES, StoreFault::StoreBound)?;
                    Ok(Edit::Replace(encoded, mark))
                } else {
                    Ok(Edit::Keep(mark))
                }
            })
    }
}
