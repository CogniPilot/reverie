//! One directory held open, so every name below it is resolved against the directory itself.
//!
//! The attachment folders can sit on the shared drive, which employees write. A name here is always a
//! single leaf opened without following a symlink, so a planted link or a rewritten index cannot move a
//! read, a write or a removal outside the folder.
use crate::private_fs::{open_at, random_uuid};
use std::{
    ffi::OsStr,
    fs::{DirBuilder, File, Permissions},
    io::{self, Read, Write},
    os::{
        fd::AsRawFd,
        unix::fs::{DirBuilderExt, PermissionsExt},
    },
    path::{Path, PathBuf},
};

pub(super) struct Folder {
    file: File,
}

/// A single name with no path meaning of its own.
pub(super) fn is_leaf(name: &str) -> bool {
    !name.is_empty() && name != "." && name != ".." && !name.contains(['/', '\0'])
}

fn leaf(name: &str) -> io::Result<&OsStr> {
    if is_leaf(name) {
        Ok(OsStr::new(name))
    } else {
        Err(io::ErrorKind::InvalidInput.into())
    }
}

fn missing<T>(result: io::Result<T>) -> io::Result<Option<T>> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

impl Folder {
    /// A configured location. Its own name may not be a symlink.
    pub(super) fn at(path: &Path) -> io::Result<Option<Self>> {
        missing(open_at(
            libc::AT_FDCWD,
            path.as_os_str(),
            libc::O_RDONLY | libc::O_DIRECTORY,
            0,
        ))
        .map(|file| file.map(|file| Self { file }))
    }

    /// The configured location, made private to the owner when it does not exist yet.
    pub(super) fn create_at(path: &Path) -> io::Result<Self> {
        if let Some(folder) = Self::at(path)? {
            return Ok(folder);
        }
        DirBuilder::new().recursive(true).mode(0o700).create(path)?;
        Self::at(path)?.ok_or_else(|| io::ErrorKind::NotFound.into())
    }

    pub(super) fn child(&self, name: &str) -> io::Result<Option<Self>> {
        missing(open_at(
            self.file.as_raw_fd(),
            leaf(name)?,
            libc::O_RDONLY | libc::O_DIRECTORY,
            0,
        ))
        .map(|file| file.map(|file| Self { file }))
    }

    pub(super) fn child_or_create(&self, name: &str) -> io::Result<Self> {
        if let Some(child) = self.child(name)? {
            return Ok(child);
        }
        match DirBuilder::new().mode(0o700).create(self.named(name)?) {
            Err(error) if error.kind() != io::ErrorKind::AlreadyExists => return Err(error),
            _ => {}
        }
        self.child(name)?
            .ok_or_else(|| io::ErrorKind::NotFound.into())
    }

    /// The regular file of that name, with its size.
    pub(super) fn open(&self, name: &str) -> io::Result<Option<(File, u64)>> {
        let Some(file) = missing(open_at(
            self.file.as_raw_fd(),
            leaf(name)?,
            libc::O_RDONLY | libc::O_NONBLOCK,
            0,
        ))?
        else {
            return Ok(None);
        };
        let metadata = file.metadata()?;
        if !metadata.is_file() {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        Ok(Some((file, metadata.len())))
    }

    /// The whole file when it is at most `maximum` bytes.
    pub(super) fn read(&self, name: &str, maximum: usize) -> io::Result<Option<Vec<u8>>> {
        let Some((file, size)) = self.open(name)? else {
            return Ok(None);
        };
        if size > maximum as u64 {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let mut bytes = Vec::with_capacity(size as usize);
        file.take(maximum as u64 + 1).read_to_end(&mut bytes)?;
        if bytes.len() > maximum {
            return Err(io::ErrorKind::InvalidData.into());
        }
        Ok(Some(bytes))
    }

    /// Replace the file in one rename, as the console does: `<name>.<uuid>.tmp`, then the name.
    pub(super) fn publish(&self, name: &str, bytes: &[u8], mode: u32) -> io::Result<()> {
        leaf(name)?;
        let id = random_uuid().map_err(io::Error::other)?;
        let temporary = format!("{name}.{id}.tmp");
        let written = self.write_new(&temporary, bytes, mode);
        let published = written.and_then(|()| self.rename(&temporary, name));
        if published.is_err() {
            let _ = self.remove(&temporary);
        }
        published?;
        self.file.sync_all()
    }

    fn write_new(&self, name: &str, bytes: &[u8], mode: u32) -> io::Result<()> {
        let mut file = open_at(
            self.file.as_raw_fd(),
            leaf(name)?,
            libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL,
            0o600,
        )?;
        file.write_all(bytes)?;
        file.set_permissions(Permissions::from_mode(mode))?;
        file.sync_all()
    }

    pub(super) fn rename(&self, from: &str, to: &str) -> io::Result<()> {
        std::fs::rename(self.named(from)?, self.named(to)?)
    }

    /// Remove a file. One that is already gone is not an error.
    pub(super) fn remove(&self, name: &str) -> io::Result<()> {
        missing(std::fs::remove_file(self.named(name)?)).map(|_| ())
    }

    /// The leaf as a path through this open directory, for calls that only take a path.
    fn named(&self, name: &str) -> io::Result<PathBuf> {
        Ok(PathBuf::from(format!("/proc/self/fd/{}", self.file.as_raw_fd())).join(leaf(name)?))
    }
}
