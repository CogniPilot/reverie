//! Read receipts and digest positions share the existing ordered JSON format.
//! Retain exact bytes because map iteration order determines eviction.
use crate::error::{Result, StoreError, StoreFault, need};
use crate::private_document::{Document, Edit, Snapshot as DocumentSnapshot};
use crate::private_fs::private_stamp;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, path::Path, time::Duration};

pub const MAX_BYTES: usize = 64 * 1024 * 1024;

#[derive(Clone, Copy)]
pub enum CursorFile {
    Seen,
    Digest,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Mark {
    #[serde(rename = "messageId")]
    _id: String,
    at: f64,
}

fn validate(bytes: &[u8]) -> Result<()> {
    need(bytes.len() <= MAX_BYTES, StoreFault::StoreBound)?;
    type Document = BTreeMap<String, BTreeMap<String, Mark>>;
    let document: Document =
        serde_json::from_slice(bytes).map_err(|_| StoreError::Refused(StoreFault::StoreBound))?;
    need(
        document.len() <= 500
            && document
                .values()
                .all(|rooms| rooms.len() <= 500 && rooms.values().all(|mark| mark.at.is_finite())),
        StoreFault::StoreBound,
    )
}

pub struct Snapshot {
    pub bytes: Vec<u8>,
    revision: String,
}

impl Snapshot {
    pub fn revision(&self) -> String {
        self.revision.clone()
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
    snapshot.existing().map_or(Ok(()), validate)
}

impl CursorFile {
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
        validate_existing(&current)?;
        let revision = revision(&current);
        let bytes = if current.existing().is_some() {
            current.bytes
        } else {
            b"{}".to_vec()
        };
        Ok(Snapshot { revision, bytes })
    }

    /// A repeated save with a lost response can confirm identical bytes. Never
    /// replace another writer's generation with a stale in-memory snapshot.
    pub fn save(self, root: &Path, expected: &str, bytes: &[u8]) -> Result<String> {
        validate(bytes)?;
        self.document().update(root, Duration::ZERO, |current| {
            validate_existing(current)?;
            if current.existing() == Some(bytes) {
                return Ok(Edit::Confirm(digest(bytes)));
            }
            need(revision(current) == expected, StoreFault::Changed)?;
            Ok(Edit::Replace(bytes.to_vec(), digest(bytes)))
        })
    }
}
