//! Only move a name owned by the original inspection. A later worker may
//! remove the retired object, never the public name a new session can reuse.
use nix::unistd::{mkdtemp, mkstemp};
use std::{
    fs::{self, File, Metadata, OpenOptions},
    io,
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::PathBuf,
    time::SystemTime,
};

pub(super) fn same_object(a: &Metadata, b: &Metadata) -> bool {
    a.file_type() == b.file_type() && a.dev() == b.dev() && a.ino() == b.ino()
}

/// Hold the actual object across the asynchronous part of cleanup.
pub(super) struct Selected {
    path: PathBuf,
    original: File,
    modified: SystemTime,
}

impl Selected {
    pub(super) fn directory(path: PathBuf) -> Option<Self> {
        Self::open(path, true)
    }

    pub(super) fn file(path: PathBuf) -> Option<Self> {
        Self::open(path, false)
    }

    fn open(path: PathBuf, directory: bool) -> Option<Self> {
        let info = path.symlink_metadata().ok()?;
        if (directory && !info.is_dir()) || (!directory && !info.is_file()) {
            return None;
        }
        let flags = libc::O_NOFOLLOW | libc::O_NONBLOCK;
        let original = OpenOptions::new()
            .read(true)
            .custom_flags(if directory {
                flags | libc::O_DIRECTORY
            } else {
                flags
            })
            .open(&path)
            .ok()?;
        if !same_object(&info, &original.metadata().ok()?) {
            return None;
        }
        Some(Self {
            path,
            original,
            modified: info.modified().ok()?,
        })
    }

    pub(super) fn older_than(&self, cutoff: SystemTime) -> bool {
        self.modified <= cutoff
    }

    pub(super) fn detach(self) -> Option<Retired> {
        let info = self.path.symlink_metadata().ok()?;
        if info.modified().ok()? != self.modified
            || !same_object(&info, &self.original.metadata().ok()?)
        {
            return None;
        }
        let template = self.path.parent()?.join(".reverie-retired-session-XXXXXX");
        let path = if info.is_dir() {
            mkdtemp(&template).ok()?
        } else {
            mkstemp(&template).ok()?.1
        };
        if fs::rename(&self.path, &path).is_err() {
            let _ = if info.is_dir() {
                fs::remove_dir(path)
            } else {
                fs::remove_file(path)
            };
            return None;
        }
        Some(Retired {
            path,
            original: self.original,
        })
    }
}

pub(super) struct Retired {
    pub(super) path: PathBuf,
    original: File,
}

impl Retired {
    pub(super) fn discard(self) -> io::Result<bool> {
        let current = self.path.symlink_metadata()?;
        if !same_object(&self.original.metadata()?, &current) {
            return Ok(false);
        }
        if current.is_dir() {
            fs::remove_dir_all(self.path)?;
        } else {
            fs::remove_file(self.path)?;
        }
        Ok(true)
    }
}

#[derive(Default)]
pub struct RetiredFiles(pub(super) Vec<Retired>);

impl RetiredFiles {
    pub fn discard(self) {
        for entry in self.0 {
            let _ = entry.discard();
        }
    }
}
