use super::Week;
use std::{
    fs::{self, DirBuilder, File, Metadata, OpenOptions},
    io,
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Identity(u64, u64);

impl Identity {
    pub(super) fn from(metadata: &Metadata) -> Self {
        Self(metadata.dev(), metadata.ino())
    }
}

pub(super) struct Directory {
    root: PathBuf,
    handle: File,
    identity: Identity,
}

#[derive(Eq, PartialEq, Ord, PartialOrd)]
pub(super) struct Entry {
    pub(super) week: Week,
    pub(super) compressed: bool,
}

impl Entry {
    fn parse(name: &str) -> Option<Self> {
        if let Some(week) = name.strip_suffix(".jsonl") {
            Week::parse(week).ok().map(|week| Self {
                week,
                compressed: false,
            })
        } else {
            let week = Week::parse(name.strip_suffix(".jsonl.gz")?).ok()?;
            Some(Self {
                week,
                compressed: true,
            })
        }
    }

    pub(super) fn name(&self) -> String {
        let mut name = self.week.plain();
        if self.compressed {
            name.push_str(".gz");
        }
        name
    }
}

impl Directory {
    pub(super) fn create_and_lock(root: &Path) -> io::Result<Self> {
        let existed = root.is_dir();
        DirBuilder::new().mode(0o700).recursive(true).create(root)?;
        let dir = Self::open_exclusive(root)?;
        if !existed && let Some(parent) = root.parent().filter(|path| !path.as_os_str().is_empty())
        {
            File::open(parent)?.sync_all()?;
        }
        Ok(dir)
    }

    pub(super) fn open_exclusive(root: &Path) -> io::Result<Self> {
        Self::lock(root, true)
    }

    pub(super) fn open_shared(root: &Path) -> io::Result<Option<Self>> {
        match Self::lock(root, false) {
            Ok(dir) => Ok(Some(dir)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }

    fn lock(root: &Path, exclusive: bool) -> io::Result<Self> {
        let handle = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY)
            .open(root)?;
        let metadata = handle.metadata()?;
        if !metadata.is_dir() {
            return Err(io::Error::new(
                io::ErrorKind::NotADirectory,
                "Chat archive is not a directory",
            ));
        }
        if exclusive {
            handle.lock()?;
        } else {
            handle.lock_shared()?;
        }
        let dir = Self {
            root: root.to_owned(),
            handle,
            identity: Identity::from(&metadata),
        };
        dir.check_current()?;
        Ok(dir)
    }

    pub(super) fn identity(&self) -> Identity {
        self.identity
    }

    pub(super) fn check_current(&self) -> io::Result<()> {
        if Identity::from(&fs::metadata(&self.root)?) != self.identity {
            return Err(io::Error::other(
                "Chat archive directory changed during access",
            ));
        }
        Ok(())
    }

    pub(super) fn sync(&self) -> io::Result<()> {
        self.handle.sync_all()
    }

    pub(super) fn entries(&self, plain_only: bool) -> io::Result<Vec<Entry>> {
        let mut entries = Vec::new();
        for entry in fs::read_dir(&self.root)? {
            let name = entry?.file_name();
            if let Some(entry) = name.to_str().and_then(Entry::parse)
                && (!plain_only || !entry.compressed)
            {
                entries.push(entry);
            }
        }
        entries.sort_unstable();
        Ok(entries)
    }

    pub(super) fn open_entry(&self, entry: &Entry) -> io::Result<(File, u64)> {
        let file = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NONBLOCK)
            .open(self.root.join(entry.name()))?;
        let metadata = file.metadata()?;
        if !metadata.is_file() {
            return Err(io::Error::other("Chat archive entry is not a regular file"));
        }
        Ok((file, metadata.len()))
    }
}
