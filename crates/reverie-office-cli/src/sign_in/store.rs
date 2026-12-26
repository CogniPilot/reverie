//! Keep a human's Office session in a private file, one per Office origin.
//!
//! The file holds what `--session-stdin` reads, so the same parser admits both.
//! Only this user may read the directory or the file. Anything looser is refused.
use crate::{Failure, Result, encode_component, human_cookie};
use http::Uri;
use nix::{fcntl::OFlag, unistd::getuid};
use std::{
    ffi::OsString,
    fs::{self, DirBuilder, File, OpenOptions, Permissions},
    io::{self, Write},
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
};

const DIRECTORY: &str = "reverie/office-sessions";
const UNSAFE: Failure = (
    "session_store",
    "The saved Office session is damaged or not private. Run reverie logout, then reverie login",
);
const UNWRITABLE: Failure = (
    "session_store",
    "Could not keep the session in a private file under XDG_STATE_HOME or ~/.local/state",
);
const ORIGIN: Failure = ("invalid_server", "Invalid Office server address");

/// The origin a browser would scope the session cookie to, with its port spelled out.
pub(super) fn key(base: &str) -> Result<String> {
    let uri: Uri = base.parse().map_err(|_| ORIGIN)?;
    let scheme = uri.scheme_str().ok_or(ORIGIN)?.to_ascii_lowercase();
    let host = uri.host().ok_or(ORIGIN)?.to_ascii_lowercase();
    let port = match (uri.port_u16(), scheme.as_str()) {
        (Some(port), _) => port,
        (None, "https") => 443,
        (None, "http") => 80,
        _ => return Err(ORIGIN),
    };
    Ok(format!("{scheme}://{host}:{port}"))
}

pub(super) struct Store {
    directory: PathBuf,
}

impl Store {
    /// The XDG state directory. A relative `XDG_STATE_HOME` is ignored, as the specification requires.
    pub(super) fn for_user() -> Option<Self> {
        Self::under(std::env::var_os("XDG_STATE_HOME"), std::env::var_os("HOME"))
    }

    #[cfg(test)]
    pub(super) fn at(directory: PathBuf) -> Self {
        Self { directory }
    }

    fn under(state: Option<OsString>, home: Option<OsString>) -> Option<Self> {
        let absolute = |path: OsString| Some(PathBuf::from(path)).filter(|path| path.is_absolute());
        let state = state
            .and_then(absolute)
            .or_else(|| Some(home.and_then(absolute)?.join(".local/state")))?;
        Some(Self {
            directory: state.join(DIRECTORY),
        })
    }

    pub(super) fn path(&self, key: &str) -> PathBuf {
        let mut name = String::new();
        encode_component(&mut name, key);
        self.directory.join(name)
    }

    /// The saved cookie, or nothing when this user never signed in to the origin.
    pub(super) fn load(&self, key: &str) -> Result<Option<String>> {
        let flags = OFlag::O_NOFOLLOW | OFlag::O_NONBLOCK | OFlag::O_CLOEXEC;
        let opened = OpenOptions::new()
            .read(true)
            .custom_flags(flags.bits())
            .open(self.path(key));
        let file = match opened {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(_) => return Err(UNSAFE),
        };
        if !self.private_directory() || !private_file(&file) {
            return Err(UNSAFE);
        }
        human_cookie(file).map(Some).map_err(|_| UNSAFE)
    }

    /// Create the private directory, so a sign-in is not issued and then lost.
    pub(super) fn prepare(&self) -> Result<()> {
        DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&self.directory)
            .map_err(|_| UNWRITABLE)?;
        let info = fs::symlink_metadata(&self.directory).map_err(|_| UNWRITABLE)?;
        if !info.is_dir() || info.uid() != getuid().as_raw() {
            return Err(UNWRITABLE);
        }
        if info.mode() & 0o077 != 0 {
            fs::set_permissions(&self.directory, Permissions::from_mode(0o700))
                .map_err(|_| UNWRITABLE)?;
        }
        Ok(())
    }

    /// Replace the saved cookie atomically. A reader sees the old one or the new one.
    pub(super) fn save(&self, key: &str, cookie: &str) -> Result<()> {
        self.prepare()?;
        let mut tag = [0u8; 8];
        getrandom::getrandom(&mut tag).map_err(|_| UNWRITABLE)?;
        let temporary = self
            .directory
            .join(format!(".{:016x}.new", u64::from_ne_bytes(tag)));
        let written =
            write_private(&temporary, cookie).and_then(|()| fs::rename(&temporary, self.path(key)));
        if written.is_err() {
            let _ = fs::remove_file(&temporary);
        }
        written.map_err(|_| UNWRITABLE)
    }

    /// Delete the saved cookie. Returns whether a file was there.
    pub(super) fn forget(&self, key: &str) -> Result<bool> {
        match fs::remove_file(self.path(key)) {
            Ok(()) => Ok(true),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(_) => Err((
                "session_store",
                "Could not delete the saved Office session file",
            )),
        }
    }

    fn private_directory(&self) -> bool {
        fs::symlink_metadata(&self.directory).is_ok_and(|info| {
            info.is_dir() && info.uid() == getuid().as_raw() && info.mode() & 0o077 == 0
        })
    }
}

fn private_file(file: &File) -> bool {
    file.metadata().is_ok_and(|info| {
        info.is_file()
            && info.uid() == getuid().as_raw()
            && info.mode() & 0o177 == 0
            && info.nlink() == 1
    })
}

fn write_private(path: &Path, cookie: &str) -> io::Result<()> {
    let flags = OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC;
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .custom_flags(flags.bits())
        .open(path)?;
    // The process mask can only remove permission bits, so set them exactly.
    file.set_permissions(Permissions::from_mode(0o600))?;
    file.write_all(format!("{cookie}\n").as_bytes())?;
    file.sync_all()
}

#[cfg(test)]
mod tests;
