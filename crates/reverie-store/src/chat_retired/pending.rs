//! The retirement intent and its installed ledger share one directory lock.
use super::{RETIRED, require_ledger, retirement_document, wire_from};
use crate::{
    chat_history::Source,
    error::{Result, StoreError, StoreFault, need},
    private_document::{Document, Snapshot},
    private_fs::{Directory, random_uuid},
    uuid_wire::canonical_lower,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{fs::File, io, path::Path, time::Duration};

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Receipt {
    version: u8,
    database: String,
    device: u64,
    inode: u64,
    txn: String,
    previous: Option<[u8; 32]>,
    wire: String,
}

pub(crate) struct Draft {
    snapshot: Snapshot,
    receipt: Receipt,
}

impl Draft {
    pub(crate) fn txn(&self) -> &str {
        &self.receipt.txn
    }

    pub(crate) fn original_database(&self, source: &Source) -> bool {
        (source.device, source.inode) == (self.receipt.device, self.receipt.inode)
    }
}

pub(crate) struct Ledger<'a> {
    live: Document<'a>,
    pending: &'a Document<'a>,
    directory: &'a Directory,
    lock: &'a File,
    attempted: &'a mut bool,
}

pub(crate) fn with_lock<T>(path: &Path, apply: impl FnOnce(Ledger<'_>) -> Result<T>) -> Result<T> {
    let (root, live) = retirement_document(path)?;
    let name = format!("{}.pending", live.name);
    let pending = Document {
        name: &name,
        bound: RETIRED.bound * 2 + 16 * 1024,
        ..RETIRED
    };
    pending.transact(
        Directory::open_owner_writable(root)?,
        Duration::ZERO,
        |directory, lock, attempted| {
            apply(Ledger {
                live,
                pending: &pending,
                directory,
                lock,
                attempted,
            })
        },
    )
}

impl Ledger<'_> {
    pub(crate) fn current(&self) -> Result<Option<String>> {
        wire_from(self.live.load(self.directory)?)
    }

    pub(super) fn publish(&mut self, expected: Option<&str>, wire: &str) -> Result<()> {
        self.require_no_pending()?;
        validate(wire)?;
        self.publish_live(expected.map(|value| digest(value.as_bytes())), wire)
    }

    pub(crate) fn stage(
        &mut self,
        source: &Source,
        expected: Option<&str>,
        wire: &str,
    ) -> Result<Draft> {
        validate(wire)?;
        let before = self.require_no_pending()?;
        let database = self.database_name(source)?.to_owned();
        let current = self.live.load(self.directory)?;
        need(
            current.existing() == expected.map(str::as_bytes),
            StoreFault::Changed,
        )?;
        let receipt = Receipt {
            version: 1,
            database,
            device: source.device,
            inode: source.inode,
            txn: random_uuid()
                .map_err(io::Error::other)
                .map_err(StoreError::io)?,
            previous: current.existing().map(digest),
            wire: wire.to_owned(),
        };
        let bytes = json(serde_json::to_vec(&receipt))?;
        let snapshot =
            self.pending
                .publish(self.directory, self.lock, &before, &bytes, self.attempted)?;
        Ok(Draft { snapshot, receipt })
    }

    pub(crate) fn load(&self, source: &Source) -> Result<Option<Draft>> {
        let snapshot = self.pending.load(self.directory)?;
        let Some(bytes) = snapshot.existing() else {
            return Ok(None);
        };
        let receipt: Receipt = json(serde_json::from_slice(bytes))?;
        need(
            receipt.version == 1
                && receipt.database == self.database_name(source)?
                && canonical_lower(&receipt.txn),
            StoreFault::Changed,
        )?;
        validate(&receipt.wire)?;
        Ok(Some(Draft { snapshot, receipt }))
    }

    pub(crate) fn finish(&mut self, draft: Draft) -> Result<String> {
        self.publish_live(draft.receipt.previous, &draft.receipt.wire)?;
        self.discard(&draft)?;
        Ok(draft.receipt.wire)
    }

    pub(crate) fn discard(&mut self, draft: &Draft) -> Result<()> {
        self.pending
            .remove(self.directory, self.lock, &draft.snapshot, self.attempted)
    }

    fn publish_live(&mut self, expected: Option<[u8; 32]>, wire: &str) -> Result<()> {
        let before = self.live.load(self.directory)?;
        let current = before.existing();
        if current == Some(wire.as_bytes()) {
            return self.live.confirm(self.directory, &before);
        }
        need(current.map(digest) == expected, StoreFault::Changed)?;
        self.live.replace(
            self.directory,
            self.lock,
            &before,
            wire.as_bytes(),
            self.attempted,
        )
    }

    fn require_no_pending(&self) -> Result<Snapshot> {
        let snapshot = self.pending.load(self.directory)?;
        need(snapshot.existing().is_none(), StoreFault::Changed)?;
        Ok(snapshot)
    }

    fn database_name<'a>(&self, source: &'a Source) -> Result<&'a str> {
        let root = self
            .directory
            .path()
            .canonicalize()
            .map_err(StoreError::io)?;
        need(source.path.parent() == Some(&root), StoreFault::InvalidPath)?;
        source
            .path
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or(StoreError::Refused(StoreFault::InvalidPath))
    }
}

fn validate(wire: &str) -> Result<()> {
    need(wire.len() <= RETIRED.bound, StoreFault::StoreBound)?;
    require_ledger(wire)
}

fn digest(bytes: &[u8]) -> [u8; 32] {
    Sha256::digest(bytes).into()
}

fn json<T>(result: std::result::Result<T, serde_json::Error>) -> Result<T> {
    result.map_err(|_| StoreError::Refused(StoreFault::PrivateFile))
}
