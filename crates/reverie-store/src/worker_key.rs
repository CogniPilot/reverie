//! Custody of the installed Docker worker credential issuer's private record.
mod record;
#[cfg(test)]
mod tests;

use crate::error::{Result, StoreError, StoreFault, finalized, need};
use crate::private_fs::{self, CloseRole, Directory, Stamp};
use crate::transaction::{self, Temporary};
use record::Identity;
use std::{
    cell::Cell,
    fs::{File, Metadata, canonicalize, symlink_metadata},
    io::{ErrorKind, Seek, SeekFrom},
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf, absolute},
};
use subtle::ConstantTimeEq;
use zeroize::{Zeroize, Zeroizing};

const KEY_FILE: &str = "worker-identity.json";
const MAX_RECORD: usize = 1024;

pub struct WorkerKey {
    root: PathBuf,
    identity: Identity,
    custody: Option<Custody>,
    revoked: Cell<bool>,
    failed_close: Option<StoreError>,
}

struct Custody {
    file: File,
    dir: Directory,
    generation: Generation,
}

#[derive(PartialEq, Eq)]
struct Generation {
    file: FileStamp,
    directory: FileStamp,
}

#[derive(PartialEq, Eq)]
struct FileStamp {
    store: Stamp,
    group: u32,
}

impl FileStamp {
    fn from(metadata: &Metadata) -> Self {
        Self {
            store: Stamp::from_metadata(metadata),
            group: metadata.gid(),
        }
    }

    fn named(path: &Path) -> Result<Self> {
        symlink_metadata(path)
            .map(|stat| Self::from(&stat))
            .map_err(StoreError::io)
    }
}

impl WorkerKey {
    pub fn open(root: &Path) -> Result<Self> {
        Self::acquire(root, open_or_create, open_key)
    }

    /// Open an issued identity without provisioning either the key or its directory.
    pub fn open_existing(root: &Path) -> Result<Self> {
        Self::acquire(root, Directory::open_owner_only, existing_key)
    }

    fn acquire(
        root: &Path,
        directory: impl FnOnce(&Path) -> Result<Directory>,
        key: impl FnOnce(&Directory) -> Result<File>,
    ) -> Result<Self> {
        let root = absolute(root).map_err(StoreError::io)?;
        let dir = directory(&storage_root(&root)?)?;
        let opened = matching_directory(&root, &dir).and_then(|()| key(&dir));
        let file = match opened {
            Ok(file) => file,
            Err(error) => return finalized(Err(error), dir.close()),
        };
        let (custody, identity) = Custody::acquire(&root, dir, file)?;
        Ok(Self {
            root,
            identity,
            custody: Some(custody),
            revoked: Cell::new(false),
            failed_close: None,
        })
    }

    pub fn instance_id(&self) -> &str {
        &self.identity.instance
    }

    pub fn current(&self) -> bool {
        if self.revoked.get() {
            return false;
        }
        let valid = self
            .custody
            .as_ref()
            .is_some_and(|custody| custody.current(&self.root));
        if !valid {
            self.revoked.set(true);
        }
        valid
    }

    /// Access for the owning credential issuer and the existing scoped recovery handoff.
    pub fn key(&self) -> Option<&[u8; 32]> {
        self.current().then_some(&self.identity.key)
    }

    pub fn recovery_key(&self) -> Option<String> {
        self.current().then(|| self.identity.key_hex())
    }

    /// Read the currently installed record for restart diagnostics.
    pub fn same_on_disk(&self) -> bool {
        self.custody.is_some()
            && inspect(&self.root).is_ok_and(|attempt| {
                attempt.instance == self.identity.instance
                    && bool::from(attempt.key.as_ref().ct_eq(self.identity.key.as_ref()))
            })
    }

    pub fn stamp(&self) -> String {
        format!("{}|{}", label(&self.root), label(&self.root.join(KEY_FILE)))
    }

    /// Both original descriptors are consumed exactly once, including on an unconfirmed close.
    pub fn close(&mut self) -> std::result::Result<(), &StoreError> {
        if let Some(custody) = self.custody.take() {
            self.revoked.set(true);
            self.identity.key.zeroize();
            self.failed_close = custody.close().err();
        }
        self.failed_close.as_ref().map_or(Ok(()), Err)
    }
}

impl Custody {
    fn acquire(root: &Path, dir: Directory, mut file: File) -> Result<(Self, Identity)> {
        match snapshot(root, &dir, &mut file) {
            Ok((generation, identity)) => Ok((
                Self {
                    file,
                    dir,
                    generation,
                },
                identity,
            )),
            Err(error) => finalized(Err(error), close(dir, file)),
        }
    }

    fn current(&self, root: &Path) -> bool {
        Generation::observe(root, &self.dir, &self.file).is_ok_and(|seen| seen == self.generation)
    }

    fn close(self) -> Result<()> {
        close(self.dir, self.file)
    }
}

impl Generation {
    fn observe(root: &Path, dir: &Directory, file: &File) -> Result<Self> {
        let held = file.metadata().map_err(StoreError::io)?;
        let pinned = FileStamp::from(&held);
        need(
            pinned.store.owned_regular() && held.mode() & 0o077 == 0,
            StoreFault::PrivateFile,
        )?;
        let parent = FileStamp::from(&dir.metadata()?);
        let named = FileStamp::named(&root.join(KEY_FILE))?;
        need(
            named == pinned && FileStamp::named(root)? == parent,
            StoreFault::Changed,
        )?;
        Ok(Self {
            file: pinned,
            directory: parent,
        })
    }
}

fn snapshot(root: &Path, dir: &Directory, file: &mut File) -> Result<(Generation, Identity)> {
    let before = Generation::observe(root, dir, file)?;
    need(
        before.file.store.size <= MAX_RECORD as u64,
        StoreFault::StoreBound,
    )?;
    file.seek(SeekFrom::Start(0)).map_err(StoreError::io)?;
    let bytes = Zeroizing::new(private_fs::read_bounded(file, MAX_RECORD)?);
    let identity = Identity::decode(&bytes)?;
    need(
        bytes.len() as u64 == before.file.store.size
            && Generation::observe(root, dir, file)? == before,
        StoreFault::Changed,
    )?;
    Ok((before, identity))
}

fn storage_root(root: &Path) -> Result<PathBuf> {
    let parent = root
        .parent()
        .ok_or(StoreError::Refused(StoreFault::InvalidPath))?;
    let leaf = root
        .file_name()
        .ok_or(StoreError::Refused(StoreFault::InvalidPath))?;
    // The configured data directory may be an alias. The key directory and file still use
    // anchored no-follow opens, and the configured name is checked against the captured inode.
    Ok(canonicalize(parent).map_err(StoreError::io)?.join(leaf))
}

fn matching_directory(root: &Path, dir: &Directory) -> Result<()> {
    need(
        FileStamp::named(root)? == FileStamp::from(&dir.metadata()?),
        StoreFault::DirectoryRebound,
    )
}

fn open_or_create(root: &Path) -> Result<Directory> {
    match Directory::open_owner_only(root) {
        Err(StoreError::Io { source, .. }) if source.kind() == ErrorKind::NotFound => (),
        other => return other,
    }
    let parent = root
        .parent()
        .ok_or(StoreError::Refused(StoreFault::InvalidPath))?;
    let leaf = root
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or(StoreError::Refused(StoreFault::InvalidPath))?;
    let dir = Directory::open_owner_writable(parent)?;
    finalized(dir.prepare_named_child(leaf, true), dir.close())?;
    Directory::open_owner_only(root)
}

fn open_key(dir: &Directory) -> Result<File> {
    dir.check()?;
    if let Some(file) = dir.read_file(KEY_FILE)? {
        return Ok(file);
    }
    let bytes = Identity::generate()?.encode()?;
    let candidate = transaction::prepare(dir, &bytes, MAX_RECORD, ".worker-key-")?;
    let result = publish_key(dir, &candidate);
    match (result, candidate.cleanup(dir)) {
        (Ok(file), Ok(())) => Ok(file),
        (Ok(file), Err(error)) => finalized(
            Err(error.uncertain()),
            private_fs::close(file, CloseRole::Data, dir.path()),
        ),
        (Err(error), cleanup) => finalized(Err(error), cleanup),
    }
}

fn publish_key(dir: &Directory, candidate: &Temporary) -> Result<File> {
    dir.check()?;
    candidate.check(dir)?;
    match dir.publish_named(&candidate.name, KEY_FILE, true) {
        Err(StoreError::Io { source, .. }) if source.kind() == ErrorKind::AlreadyExists => {
            return existing_key(dir);
        }
        result => result.map_err(StoreError::uncertain)?,
    }
    dir.sync().map_err(StoreError::uncertain)?;
    let file = existing_key(dir).map_err(StoreError::uncertain)?;
    let check = candidate.stamp().and_then(|stamp| {
        need(
            private_fs::private_stamp(&file)? == stamp,
            StoreFault::Changed,
        )
    });
    match check {
        Ok(()) => Ok(file),
        Err(error) => finalized(
            Err(error.uncertain()),
            private_fs::close(file, CloseRole::Data, dir.path()),
        ),
    }
}

fn existing_key(dir: &Directory) -> Result<File> {
    dir.read_file(KEY_FILE)?
        .ok_or(StoreError::Refused(StoreFault::Changed))
}

fn inspect(root: &Path) -> Result<Identity> {
    let dir = Directory::open_owner_only(&storage_root(root)?)?;
    match existing_key(&dir) {
        Ok(mut file) => finalized(
            snapshot(root, &dir, &mut file).map(|(_, identity)| identity),
            close(dir, file),
        ),
        Err(error) => finalized(Err(error), dir.close()),
    }
}

fn close(dir: Directory, file: File) -> Result<()> {
    finalized(
        private_fs::close(file, CloseRole::Data, dir.path()),
        dir.close(),
    )
}

fn label(path: &Path) -> String {
    let Ok(stat) = symlink_metadata(path) else {
        return "unreadable".into();
    };
    let generation = Stamp::from_metadata(&stat).generation_fields();
    format!(
        "{}:{}:{}:{}:{}",
        generation.join(":"),
        stat.uid(),
        stat.gid(),
        stat.mode(),
        stat.nlink()
    )
}
