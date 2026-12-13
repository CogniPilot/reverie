//! Read receipts and digest positions share the existing ordered JSON format.
//! Retain exact bytes because map iteration order determines eviction.
use crate::error::{Result, StoreError, StoreFault, finalized, need};
use crate::private_fs::{self, CloseRole, Directory, Stamp};
use crate::transaction;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, fs::File, path::Path};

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
    stamp: Option<Stamp>,
}

impl Snapshot {
    pub fn revision(&self) -> String {
        if self.stamp.is_none() {
            return "missing".to_owned();
        }
        format!("{:x}", Sha256::digest(&self.bytes))
    }
}

impl CursorFile {
    fn name(self) -> &'static str {
        match self {
            Self::Seen => "chat-last-seen.json",
            Self::Digest => "chat-digest-cursor.json",
        }
    }

    fn lock_name(self) -> &'static str {
        match self {
            Self::Seen => "chat-last-seen.lock",
            Self::Digest => "chat-digest-cursor.lock",
        }
    }

    fn load(self, dir: &Directory) -> Result<Snapshot> {
        let Some(mut file) = dir.read_file(self.name())? else {
            need(dir.stamp(self.name())?.is_none(), StoreFault::Changed)?;
            return Ok(Snapshot {
                bytes: b"{}".to_vec(),
                stamp: None,
            });
        };
        let result = (|| {
            let stamp = private_fs::private_stamp(&file)?;
            let bytes = private_fs::read_bounded(&mut file, MAX_BYTES)?;
            validate(&bytes)?;
            need(
                private_fs::private_stamp(&file)? == stamp
                    && dir.stamp(self.name())?.as_ref() == Some(&stamp),
                StoreFault::Changed,
            )?;
            Ok(Snapshot {
                bytes,
                stamp: Some(stamp),
            })
        })();
        finalized(result, private_fs::close(file, CloseRole::Data, dir.path()))
    }

    pub fn read(self, root: &Path) -> Result<Snapshot> {
        let dir = Directory::open(root)?;
        let result = finalized(self.load(&dir), dir.check());
        finalized(result, dir.close())
    }

    /// A repeated save with a lost response can confirm identical bytes. Never
    /// replace another writer's generation with a stale in-memory snapshot.
    pub fn save(self, root: &Path, expected: &str, bytes: &[u8]) -> Result<String> {
        validate(bytes)?;
        let dir = Directory::open(root)?;
        let mut attempted = false;
        let result = dir.lock_named(self.lock_name()).and_then(|lock| {
            let saved = self.commit(&dir, &lock, expected, bytes, &mut attempted);
            let checked = finalized(saved, dir.check_lock_named(&lock, self.lock_name()));
            finalized(
                checked,
                private_fs::close(lock, CloseRole::Lock, dir.path()),
            )
        });
        let result = finalized(finalized(result, dir.check()), dir.close());
        if attempted {
            result.map_err(StoreError::uncertain)
        } else {
            result
        }
    }

    fn commit(
        self,
        dir: &Directory,
        lock: &File,
        expected: &str,
        bytes: &[u8],
        attempted: &mut bool,
    ) -> Result<String> {
        let current = self.load(dir)?;
        if current.stamp.is_some() && current.bytes == bytes {
            dir.sync()?;
            need(
                dir.stamp(self.name())? == current.stamp,
                StoreFault::Changed,
            )?;
            return Ok(current.revision());
        }
        need(current.revision() == expected, StoreFault::Changed)?;
        let temp = transaction::prepare(dir, bytes, MAX_BYTES, ".chat-cursors-")?;
        let result = (|| {
            dir.check()?;
            dir.check_lock_named(lock, self.lock_name())?;
            need(
                dir.stamp(self.name())? == current.stamp,
                StoreFault::Changed,
            )?;
            temp.check(dir)?;
            *attempted = true;
            dir.publish_named(&temp.name, self.name(), current.stamp.is_none())?;
            dir.sync()?;
            let actual = self.load(dir)?;
            need(
                actual.bytes == bytes && actual.stamp == Some(temp.stamp()?),
                StoreFault::Changed,
            )?;
            Ok(actual.revision())
        })();
        finalized(result, temp.cleanup(dir))
    }
}
