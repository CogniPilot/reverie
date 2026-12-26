//! The names of the credentials kept in the private local directory. A token is only inspected,
//! never read, and a record that aliases one is refused before any read.
use super::{Refused, custody::named, valid_name};
use crate::json::{Value, parse};
use nix::{
    dir::Dir,
    errno::Errno,
    fcntl::{OFlag, openat},
    sys::stat::Mode,
    unistd::getuid,
};
use std::{
    fs::{File, Metadata},
    os::unix::fs::{FileExt, MetadataExt},
};

const DIRECTORY_FLAGS: OFlag = OFlag::O_RDONLY
    .union(OFlag::O_DIRECTORY)
    .union(OFlag::O_NOFOLLOW)
    .union(OFlag::O_CLOEXEC);
/// More entries than this is not a credential directory.
const MAX_ENTRIES: usize = 128;
const MAX_BINDINGS: usize = 64;
const MAX_RECORD: u64 = 16384;

fn private_file(info: &Metadata, cap: u64) -> bool {
    info.is_file()
        && info.uid() == getuid().as_raw()
        && info.nlink() == 1
        && info.mode() & 0o077 == 0
        && info.size() <= cap
}

fn same(a: &Metadata, b: &Metadata) -> bool {
    a.dev() == b.dev() && a.ino() == b.ino()
}

fn stable(a: &Metadata, b: &Metadata) -> bool {
    same(a, b)
        && a.size() == b.size()
        && a.mode() == b.mode()
        && a.uid() == b.uid()
        && a.nlink() == b.nlink()
        && a.mtime() == b.mtime()
        && a.mtime_nsec() == b.mtime_nsec()
        && a.ctime() == b.ctime()
        && a.ctime_nsec() == b.ctime_nsec()
}

/// The directory held by descriptor from the root down, so no ancestor can be a link.
struct Anchored {
    handles: Vec<File>,
    names: Vec<String>,
}

impl Anchored {
    fn open(directory: &str) -> Result<Self, Refused> {
        let canonical = directory.starts_with('/')
            && directory[1..]
                .split('/')
                .all(|part| !part.is_empty() && part != "." && part != "..");
        if !canonical {
            return Err(Refused);
        }
        let mut anchored = Self {
            handles: vec![File::from(nix::fcntl::open(
                "/",
                DIRECTORY_FLAGS,
                Mode::empty(),
            )?)],
            names: Vec::new(),
        };
        for name in directory[1..].split('/') {
            let child = openat(anchored.last(), name, DIRECTORY_FLAGS, Mode::empty())?;
            anchored.handles.push(File::from(child));
            anchored.names.push(name.to_owned());
        }
        anchored.check()?;
        Ok(anchored)
    }

    fn last(&self) -> &File {
        &self.handles[self.handles.len() - 1]
    }

    /// Still this user's alone, and every name still leads to the descriptor held for it.
    fn check(&self) -> Result<(), Refused> {
        let last = self.last().metadata()?;
        if last.uid() != getuid().as_raw() || last.mode() & 0o077 != 0 {
            return Err(Refused);
        }
        for (index, name) in self.names.iter().enumerate() {
            let entry = named(&self.handles[index], name)?;
            if !entry.is_dir() || !same(&entry, &self.handles[index + 1].metadata()?) {
                return Err(Refused);
            }
        }
        Ok(())
    }
}

/// Check the record beside a token. An absent record is fine; one that is unsafe, aliases a
/// token, changes while read or is not JSON makes its binding unusable.
fn record(directory: &File, name: &str, tokens: &[Metadata]) -> Result<(), Refused> {
    let path = format!("{name}.json");
    let flags = OFlag::O_RDONLY | OFlag::O_NOFOLLOW | OFlag::O_NONBLOCK | OFlag::O_CLOEXEC;
    let file = match openat(directory, path.as_str(), flags, Mode::empty()) {
        Ok(fd) => File::from(fd),
        Err(Errno::ENOENT) => return Ok(()),
        Err(error) => return Err(error.into()),
    };
    let before = file.metadata()?;
    if !private_file(&before, MAX_RECORD)
        || tokens.iter().any(|token| same(token, &before))
        || !stable(&before, &named(directory, &path)?)
    {
        return Err(Refused);
    }
    let mut buffer = vec![0_u8; MAX_RECORD as usize + 1];
    let mut used = 0;
    while used < buffer.len() {
        let count = file.read_at(&mut buffer[used..], used as u64)?;
        if count == 0 {
            break;
        }
        used += count;
    }
    if used > MAX_RECORD as usize
        || !stable(&before, &file.metadata()?)
        || !stable(&before, &named(directory, &path)?)
    {
        return Err(Refused);
    }
    match parse(&String::from_utf8_lossy(&buffer[..used])) {
        None | Some(Value::Null) => Err(Refused),
        Some(_) => Ok(()),
    }
}

fn entries(directory: &File) -> Result<Vec<String>, Refused> {
    let listing = Dir::openat(directory, ".", DIRECTORY_FLAGS, Mode::empty())?;
    let mut names = Vec::new();
    for entry in listing {
        let entry = entry?;
        let name = entry.file_name().to_bytes();
        if name == b"." || name == b".." {
            continue;
        }
        // Stop the listing itself at the bound, before collecting an unbounded directory.
        if names.len() == MAX_ENTRIES {
            return Err(Refused);
        }
        if let Ok(name) = std::str::from_utf8(name) {
            names.push(name.to_owned());
        }
    }
    names.sort();
    Ok(names)
}

/// The names of the usable credentials in `directory`, sorted.
pub(crate) fn names(directory: &str) -> Result<Vec<String>, Refused> {
    let anchored = Anchored::open(directory)?;
    let directory = anchored.last();
    let mut tokens = Vec::new();
    for entry in entries(directory)? {
        let Some(name) = entry.strip_suffix(".token").filter(|name| valid_name(name)) else {
            continue;
        };
        let info = named(directory, &entry)?;
        if private_file(&info, 65536) && info.size() > 0 {
            tokens.push((name.to_owned(), entry, info));
        }
    }
    let inodes: Vec<Metadata> = tokens.iter().map(|(_, _, info)| info.clone()).collect();
    let mut bindings = Vec::new();
    for (name, entry, info) in tokens.iter().take(MAX_BINDINGS) {
        // An invalid, aliased or drifting record never produces a binding.
        let usable = anchored.check().is_ok()
            && record(directory, name, &inodes).is_ok()
            && named(directory, entry).is_ok_and(|now| stable(info, &now))
            && anchored.check().is_ok();
        if usable {
            bindings.push(name.clone());
        }
    }
    anchored.check()?;
    Ok(bindings)
}

#[cfg(test)]
mod tests;
