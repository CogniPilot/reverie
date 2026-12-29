//! Bounded reads and single-record appends on existing regular transcript files.
mod discovery;
mod records;
mod views;

pub use discovery::{DiscoveryView, FileObservation, inspect};
pub use records::Records;
pub use views::ParentDescription;

use std::{
    fs::{File, Metadata, OpenOptions},
    io::{self, Read, Seek, SeekFrom, Write},
    path::Path,
};

#[cfg(unix)]
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Identity {
    #[cfg(unix)]
    device: u64,
    #[cfg(unix)]
    inode: u64,
    #[cfg(not(unix))]
    created: Option<std::time::SystemTime>,
}

impl Identity {
    pub fn of(metadata: &Metadata) -> Self {
        Self {
            #[cfg(unix)]
            device: metadata.dev(),
            #[cfg(unix)]
            inode: metadata.ino(),
            #[cfg(not(unix))]
            created: metadata.created().ok(),
        }
    }
}

pub struct TranscriptFile {
    file: File,
    pub identity: Identity,
    pub length: u64,
}

impl TranscriptFile {
    pub fn open(path: &Path) -> io::Result<Self> {
        Self::open_existing(path, OpenOptions::new().read(true), true)
    }

    /// Receipt evidence must come from a regular file at the marked name.
    pub fn open_no_follow(path: &Path) -> io::Result<Self> {
        Self::open_existing(path, OpenOptions::new().read(true), false)
    }

    /// Never create a conversation. Check the original regular file and
    /// admission immediately before one append. A short write is not replayed.
    pub fn append_existing(
        path: &Path,
        record: &[u8],
        current: impl FnOnce() -> bool,
    ) -> io::Result<bool> {
        let original = std::fs::symlink_metadata(path)?;
        if !original.is_file() {
            return Ok(false);
        }
        let mut target = Self::open_existing(path, OpenOptions::new().append(true), false)?;
        if target.identity != Identity::of(&original) || !current() {
            return Ok(false);
        }
        if target.file.write(record)? != record.len() {
            return Err(io::Error::new(
                io::ErrorKind::WriteZero,
                "Incomplete transcript append",
            ));
        }
        Ok(true)
    }

    fn open_existing(path: &Path, options: &mut OpenOptions, follow: bool) -> io::Result<Self> {
        #[cfg(unix)]
        options.custom_flags(libc::O_NONBLOCK | if follow { 0 } else { libc::O_NOFOLLOW });
        #[cfg(not(unix))]
        let original = if follow {
            None
        } else {
            let metadata = std::fs::symlink_metadata(path)?;
            if !metadata.is_file() {
                return Err(not_regular());
            }
            Some(Identity::of(&metadata))
        };
        let file = options.open(path)?;
        let metadata = file.metadata()?;
        if !metadata.is_file() {
            return Err(not_regular());
        }
        let identity = Identity::of(&metadata);
        #[cfg(not(unix))]
        if original.is_some_and(|expected| identity != expected) {
            return Err(not_regular());
        }
        Ok(Self {
            file,
            identity,
            length: metadata.len(),
        })
    }

    pub fn read_at(&mut self, offset: u64, limit: u64) -> io::Result<Vec<u8>> {
        self.file.seek(SeekFrom::Start(offset))?;
        let mut bytes = Vec::new();
        (&mut self.file).take(limit).read_to_end(&mut bytes)?;
        Ok(bytes)
    }

    /// Read at most the length observed when the original file was opened.
    pub fn snapshot(&mut self) -> io::Result<impl Read + '_> {
        self.file.rewind()?;
        Ok((&mut self.file).take(self.length))
    }
}

fn not_regular() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidInput,
        "Expected a regular transcript file",
    )
}
