//! The private credential directory, held by descriptor from the root down so that no name in it
//! can be swapped for a link between a check and a write.
use super::Refused;
use nix::{
    errno::Errno,
    fcntl::{AtFlags, Flock, FlockArg, OFlag, openat, renameat},
    sys::stat::{Mode, mkdirat},
    unistd::{UnlinkatFlags, fsync, getuid, linkat, unlinkat},
};
use std::{
    fs::{File, Metadata},
    io::Write,
    os::unix::fs::{FileExt, MetadataExt},
    path::Path,
};
use zeroize::Zeroizing;

/// Where a named credential is kept, under the home directory.
pub(crate) const DIRECTORY: [&str; 4] = [".config", "reverie", "credentials", "github"];
const DIRECTORY_FLAGS: OFlag = OFlag::O_RDONLY
    .union(OFlag::O_DIRECTORY)
    .union(OFlag::O_NOFOLLOW)
    .union(OFlag::O_CLOEXEC);

impl From<Errno> for Refused {
    fn from(_: Errno) -> Self {
        Self
    }
}

impl From<std::io::Error> for Refused {
    fn from(_: std::io::Error) -> Self {
        Self
    }
}

/// Who may own the file system root. Production accepts the real owner only.
#[derive(Clone, Copy)]
pub(crate) enum Root {
    System,
    /// A build sandbox shows its trusted root as the overflow user. Model only that root
    /// descriptor's owner; every other descriptor, name, inode, mode and byte stays real.
    #[cfg(test)]
    Sandbox,
    /// A root that belongs to nobody this process can name.
    #[cfg(test)]
    Unknown,
}

impl Root {
    fn owner(self, real: u32) -> u32 {
        match self {
            Self::System => real,
            #[cfg(test)]
            Self::Sandbox if real == 65534 => 0,
            #[cfg(test)]
            Self::Sandbox => real,
            #[cfg(test)]
            Self::Unknown => 65534,
        }
    }

    /// Whether a level others may write is still trusted. Production trusts none. A test also
    /// trusts the shared temporary root it runs under (root's, with the sticky bit, as `/tmp`):
    /// nobody else can rename or remove the private fixture directory made inside it.
    fn shared_level(self, owner: u32, mode: u32) -> bool {
        !matches!(self, Self::System) && owner == 0 && mode & 0o1000 != 0
    }
}

fn same(a: &Metadata, b: &Metadata) -> bool {
    a.dev() == b.dev() && a.ino() == b.ino()
}

/// The entry `name` of `directory` itself, never what a link there points to.
pub(crate) fn named(directory: &File, name: &str) -> Result<Metadata, Refused> {
    let flags = OFlag::O_PATH | OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC;
    Ok(File::from(openat(directory, name, flags, Mode::empty())?).metadata()?)
}

/// A path with no link, dot segment, repeated or trailing separator: the name of itself.
fn canonical(path: &str) -> bool {
    path == "/"
        || (path.starts_with('/')
            && path[1..]
                .split('/')
                .all(|part| !part.is_empty() && part != "." && part != ".."))
}

struct Edge {
    parent: usize,
    child: usize,
    name: String,
}

/// Directory descriptors from the root to the credential directory. They reject a symbolic
/// ancestor and keep the namespace through publication.
pub(crate) struct Anchor {
    handles: Vec<File>,
    edges: Vec<Edge>,
    uid: u32,
    root: Root,
}

impl Anchor {
    /// Open the credential directory under `home`, making its four private levels when absent.
    pub(crate) fn open(home: &str, root: Root) -> Result<Self, Refused> {
        if !canonical(home) {
            return Err(Refused);
        }
        let start = File::from(nix::fcntl::open("/", DIRECTORY_FLAGS, Mode::empty())?);
        let mut anchor = Self {
            handles: vec![start],
            edges: Vec::new(),
            uid: getuid().as_raw(),
            root,
        };
        for name in home[1..].split('/').filter(|name| !name.is_empty()) {
            anchor.descend(name)?;
        }
        if anchor.last().metadata()?.uid() != anchor.uid {
            return Err(Refused);
        }
        anchor.trusted()?;
        for name in DIRECTORY {
            let parent = anchor.last().metadata()?;
            if ![0, anchor.uid].contains(&parent.uid()) || parent.mode() & 0o022 != 0 {
                return Err(Refused);
            }
            match mkdirat(anchor.last(), name, Mode::S_IRWXU) {
                Ok(()) => fsync(anchor.last())?,
                Err(Errno::EEXIST) => {}
                Err(error) => return Err(error.into()),
            }
            anchor.descend(name)?;
        }
        anchor.check()?;
        Ok(anchor)
    }

    fn last(&self) -> &File {
        &self.handles[self.handles.len() - 1]
    }

    /// The credential directory itself.
    pub(crate) fn directory(&self) -> &File {
        self.last()
    }

    fn descend(&mut self, name: &str) -> Result<(), Refused> {
        let child = File::from(openat(self.last(), name, DIRECTORY_FLAGS, Mode::empty())?);
        self.handles.push(child);
        self.edges.push(Edge {
            parent: self.handles.len() - 2,
            child: self.handles.len() - 1,
            name: name.to_owned(),
        });
        Ok(())
    }

    /// Every level is a directory of root or this user that nobody else can write.
    fn trusted(&self) -> Result<(), Refused> {
        for (index, handle) in self.handles.iter().enumerate() {
            let info = handle.metadata()?;
            let owner = if index == 0 {
                self.root.owner(info.uid())
            } else {
                info.uid()
            };
            let writable = info.mode() & 0o022 != 0 && !self.root.shared_level(owner, info.mode());
            if !info.is_dir() || ![0, self.uid].contains(&owner) || writable {
                return Err(Refused);
            }
        }
        Ok(())
    }

    /// Nothing moved: every level is still trusted, every name still leads to the descriptor held
    /// for it, and the credential directory is this user's alone.
    pub(crate) fn check(&self) -> Result<(), Refused> {
        self.trusted()?;
        for edge in &self.edges {
            let entry = named(&self.handles[edge.parent], &edge.name)?;
            if !entry.is_dir() || !same(&entry, &self.handles[edge.child].metadata()?) {
                return Err(Refused);
            }
        }
        let last = self.last().metadata()?;
        if last.uid() != self.uid || last.mode() & 0o777 != 0o700 {
            return Err(Refused);
        }
        Ok(())
    }
}

/// An exclusive lock on a private empty file of the credential directory, held until dropped.
pub(crate) fn lock(directory: &File, name: &str) -> Result<Flock<File>, Refused> {
    let flags =
        OFlag::O_WRONLY | OFlag::O_CREAT | OFlag::O_NOFOLLOW | OFlag::O_NONBLOCK | OFlag::O_CLOEXEC;
    let file = File::from(openat(
        directory,
        name,
        flags,
        Mode::S_IRUSR | Mode::S_IWUSR,
    )?);
    let info = file.metadata()?;
    if !private_file(&info) || info.size() != 0 {
        return Err(Refused);
    }
    let locked = Flock::lock(file, FlockArg::LockExclusiveNonblock).map_err(|_| Refused)?;
    if !same(&info, &named(directory, name)?) {
        return Err(Refused);
    }
    fsync(directory)?;
    Ok(locked)
}

/// A regular file of this user alone, with one name.
fn private_file(info: &Metadata) -> bool {
    info.is_file()
        && info.uid() == getuid().as_raw()
        && info.nlink() == 1
        && info.mode() & 0o777 == 0o600
}

/// What an install finds at each of its two names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Existing {
    Absent,
    Same,
    Stale,
}

/// The two files of one credential: its record first, then its material.
pub(crate) struct Pair<'a> {
    pub(crate) names: [&'a str; 2],
    pub(crate) bytes: [&'a [u8]; 2],
    /// Whether record bytes are this install's own record of the same grant.
    pub(crate) records_grant: &'a dyn Fn(&[u8]) -> bool,
}

struct Opened {
    file: File,
    before: Metadata,
    index: usize,
}

fn unchanged(before: &Metadata, after: &Metadata) -> bool {
    same(before, after)
        && after.size() == before.size()
        && after.mtime() == before.mtime()
        && after.mtime_nsec() == before.mtime_nsec()
        && after.ctime() == before.ctime()
        && after.ctime_nsec() == before.ctime_nsec()
        && after.nlink() == 1
}

/// Read a whole checked file, and refuse one that changed while it was read.
fn read_stable(
    directory: &File,
    name: &str,
    entry: &Opened,
) -> Result<Zeroizing<Vec<u8>>, Refused> {
    let size = usize::try_from(entry.before.size()).map_err(|_| Refused)?;
    let mut bytes = Zeroizing::new(vec![0_u8; size + 1]);
    let mut used = 0;
    while used < bytes.len() {
        let count = entry.file.read_at(&mut bytes[used..], used as u64)?;
        if count == 0 {
            break;
        }
        used += count;
    }
    let after = entry.file.metadata()?;
    if used != size || !unchanged(&entry.before, &after) || !same(&after, &named(directory, name)?)
    {
        return Err(Refused);
    }
    bytes.truncate(used);
    Ok(bytes)
}

/// Open and check both targets before reading either: a record must not alias material or another
/// secret. A file whose bytes differ is stale only when the record at this name is of the same
/// grant, so a grant the owner rotated replaces this install's own earlier copy and nothing else.
/// Any other difference is refused.
pub(crate) fn existing(directory: &File, pair: &Pair<'_>) -> Result<[Existing; 2], Refused> {
    let mut files = Vec::new();
    let mut exists = [Existing::Absent; 2];
    for (index, name) in pair.names.iter().enumerate() {
        let flags = OFlag::O_RDONLY | OFlag::O_NOFOLLOW | OFlag::O_NONBLOCK | OFlag::O_CLOEXEC;
        let file = match openat(directory, *name, flags, Mode::empty()) {
            Ok(fd) => File::from(fd),
            Err(Errno::ENOENT) => continue,
            Err(error) => return Err(error.into()),
        };
        let before = file.metadata()?;
        let limit = if index == 0 { 16384 } else { 4096 };
        if !private_file(&before)
            || before.size() > limit
            || !same(&before, &named(directory, name)?)
        {
            return Err(Refused);
        }
        exists[index] = Existing::Same;
        files.push(Opened {
            file,
            before,
            index,
        });
    }
    if let [first, second] = files.as_slice()
        && same(&first.before, &second.before)
    {
        return Err(Refused);
    }
    let mut recorded = false;
    for entry in &files {
        let read = read_stable(directory, pair.names[entry.index], entry)?;
        let desired = pair.bytes[entry.index];
        if entry.index == 0 {
            recorded = read.as_slice() == desired || (pair.records_grant)(&read);
        }
        if read.as_slice() != desired {
            exists[entry.index] = Existing::Stale;
        }
    }
    if exists.contains(&Existing::Stale) && !recorded {
        return Err(Refused);
    }
    Ok(exists)
}

/// Write `bytes` to a new private file of the directory and make it durable.
pub(crate) fn write_temporary(directory: &File, name: &str, bytes: &[u8]) -> Result<(), Refused> {
    let flags =
        OFlag::O_WRONLY | OFlag::O_CREAT | OFlag::O_EXCL | OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC;
    let mut file = File::from(openat(
        directory,
        name,
        flags,
        Mode::S_IRUSR | Mode::S_IWUSR,
    )?);
    file.write_all(bytes)?;
    file.sync_all()?;
    Ok(())
}

/// Give the temporary file its final name. A stale copy is replaced atomically; a new name is
/// linked, which never replaces a file another writer put there first.
pub(crate) fn publish(
    directory: &File,
    temporary: &str,
    name: &str,
    replace: bool,
) -> Result<(), Refused> {
    if replace {
        renameat(directory, Path::new(temporary), directory, Path::new(name))?;
    } else {
        linkat(directory, temporary, directory, name, AtFlags::empty())?;
        unlinkat(directory, temporary, UnlinkatFlags::NoRemoveDir)?;
    }
    fsync(directory)?;
    if !private_file(&named(directory, name)?) {
        return Err(Refused);
    }
    Ok(())
}

#[cfg(test)]
mod shared_level_tests {
    use super::Root;

    #[test]
    fn production_trusts_no_level_others_may_write() {
        assert!(!Root::System.shared_level(0, 0o41777));
        assert!(!Root::System.shared_level(0, 0o40777));
    }

    #[test]
    fn a_test_trusts_only_roots_sticky_temporary_root() {
        assert!(Root::Sandbox.shared_level(0, 0o41777));
        assert!(!Root::Sandbox.shared_level(0, 0o40777));
        assert!(!Root::Sandbox.shared_level(1000, 0o41777));
    }
}
