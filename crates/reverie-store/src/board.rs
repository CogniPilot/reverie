//! Descriptor-anchored publication of the Office Board's existing JSON document.
use crate::{
    error::{Result, StoreError, StoreFault, finalized, need},
    private_document::{Document, Snapshot},
    private_fs::{self, Directory},
};
use serde::Deserialize;
use std::{
    ffi::OsStr,
    fs::{self, DirBuilder},
    io::ErrorKind,
    os::unix::fs::DirBuilderExt,
    path::{Path, PathBuf},
    time::Duration,
};

// The Board previously read through Node's UTF-8 string boundary. Keep room
// for three UTF-8 bytes per code unit, including existing dense Board files.
const MAX_BYTES: usize = 3 * 0x1fff_ffe8;
const MAX_REVISION: u64 = (1 << 53) - 1;
const WAIT: Duration = Duration::from_millis(750);
const FILE: &str = "board.json";
const DOCUMENT: Document<'static> = Document {
    name: FILE,
    lock: ".board.json.lock",
    temporary: "board.json",
    bound: MAX_BYTES,
    stamp: private_fs::owned_stamp,
};

/// One observation from the current Board writer. The installing application
/// still validates the full Board schema and authorizes/audits each change.
pub struct Revision {
    requested_root: PathBuf,
    actual_root: PathBuf,
    root_identity: [u64; 2],
    previous: Snapshot,
    rev: u64,
}

#[derive(Deserialize)]
struct Header {
    version: f64,
    rev: f64,
}

fn revision(raw: &[u8]) -> Result<u64> {
    let raw = std::str::from_utf8(raw).map_err(|_| StoreError::Refused(StoreFault::PrivateFile))?;
    let header: Header =
        serde_json::from_str(raw).map_err(|_| StoreError::Refused(StoreFault::PrivateFile))?;
    need(
        header.version == 1.0
            && (0.0..=MAX_REVISION as f64).contains(&header.rev)
            && header.rev.fract() == 0.0,
        StoreFault::PrivateFile,
    )?;
    Ok(header.rev as u64)
}

#[derive(Debug, PartialEq, Eq)]
pub enum RevisionRefusal {
    Conflict { current: u64, sent: u64 },
    Exhausted,
}

impl Revision {
    pub fn load(file: &Path) -> Result<Self> {
        need(
            file.is_absolute() && file.file_name() == Some(OsStr::new(FILE)),
            StoreFault::InvalidPath,
        )?;
        let root = file
            .parent()
            .ok_or(StoreError::Refused(StoreFault::InvalidPath))?;
        let actual_root = prepare_root(root)?;
        let dir = Directory::open_owner_writable(&actual_root)?;
        let result = (|| {
            let previous = DOCUMENT.load(&dir)?;
            let rev = previous.existing().map(revision).transpose()?.unwrap_or(0);
            check_requested_root(root, &actual_root)?;
            Ok(Self {
                requested_root: root.to_owned(),
                actual_root,
                root_identity: dir.identity(),
                previous,
                rev,
            })
        })();
        let result = finalized(result, dir.check());
        finalized(result, dir.close())
    }

    pub fn contents(&self) -> Option<&str> {
        self.previous
            .existing()
            .and_then(|raw| std::str::from_utf8(raw).ok())
    }

    pub fn rev(&self) -> u64 {
        self.rev
    }

    pub fn next(&self, expected: Option<u64>) -> std::result::Result<u64, RevisionRefusal> {
        if let Some(sent) = expected
            && sent != self.rev
        {
            return Err(RevisionRefusal::Conflict {
                current: self.rev,
                sent,
            });
        }
        (self.rev < MAX_REVISION)
            .then_some(self.rev + 1)
            .ok_or(RevisionRefusal::Exhausted)
    }

    /// Publish the audited, schema-checked draft only over the observed file.
    /// A post-publication error is uncertain and requires a fresh observation.
    pub fn publish(&self, draft: &str) -> Result<Self> {
        let rev = self
            .next(None)
            .map_err(|_| StoreError::Refused(StoreFault::StoreBound))?;
        let bytes = draft.as_bytes();
        need(bytes.len() <= MAX_BYTES, StoreFault::StoreBound)?;
        need(revision(bytes)? == rev, StoreFault::Changed)?;
        let dir = Directory::open_owner_writable(&self.actual_root)?;
        DOCUMENT.transact(dir, WAIT, |dir, lock, attempted| {
            need(
                dir.identity() == self.root_identity,
                StoreFault::DirectoryRebound,
            )?;
            check_requested_root(&self.requested_root, &self.actual_root)?;
            let current = DOCUMENT.load(dir)?;
            need(
                current.stamp() == self.previous.stamp() && current.bytes == self.previous.bytes,
                StoreFault::Changed,
            )?;
            let previous = DOCUMENT.publish(dir, lock, &current, bytes, attempted)?;
            check_requested_root(&self.requested_root, &self.actual_root)?;
            Ok(Self {
                requested_root: self.requested_root.clone(),
                actual_root: self.actual_root.clone(),
                root_identity: self.root_identity,
                previous,
                rev,
            })
        })
    }
}

fn prepare_root(path: &Path) -> Result<PathBuf> {
    match fs::canonicalize(path) {
        Ok(root) => Ok(root),
        Err(error) if error.kind() == ErrorKind::NotFound => {
            DirBuilder::new()
                .mode(0o700)
                .recursive(true)
                .create(path)
                .map_err(StoreError::io)?;
            fs::canonicalize(path).map_err(StoreError::io)
        }
        Err(error) => Err(StoreError::io(error)),
    }
}

fn check_requested_root(path: &Path, actual: &Path) -> Result<()> {
    let root =
        fs::canonicalize(path).map_err(|_| StoreError::Refused(StoreFault::DirectoryRebound))?;
    need(root == actual, StoreFault::DirectoryRebound)
}

#[cfg(test)]
mod tests;
