//! Reviewed Linux syscall boundary for existing private store custody.
//! Unsafe is confined here; safe callers hold owned files and typed close roles.
#![allow(unsafe_code)]
mod cold;
pub(crate) use cold::cold_directory_names;

use crate::error::{Result, StoreError, StoreFault, finalized, need};
use std::ffi::{CStr, CString, OsStr};
use std::fs::{File, Metadata};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::os::fd::{AsRawFd, FromRawFd, IntoRawFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Stamp {
    pub(crate) dev: u64,
    pub(crate) ino: u64,
    pub(crate) size: u64,
    mtime: (i64, i64),
    ctime: (i64, i64),
    mode: u32,
    uid: u32,
    links: u64,
}
impl Stamp {
    pub(crate) fn from_metadata(meta: &Metadata) -> Self {
        Self {
            dev: meta.dev(),
            ino: meta.ino(),
            size: meta.len(),
            mtime: (meta.mtime(), meta.mtime_nsec()),
            ctime: (meta.ctime(), meta.ctime_nsec()),
            mode: meta.mode(),
            uid: meta.uid(),
            links: meta.nlink(),
        }
    }
    pub(crate) fn same_inode(&self, other: &Self) -> bool {
        self.dev == other.dev && self.ino == other.ino
    }
    /// The existing reservation terminal fence compares this five-field data
    /// generation after its final native observation, without retaining a file.
    pub(crate) fn same_generation(&self, other: &Self) -> bool {
        self.same_inode(other)
            && self.size == other.size
            && self.mtime == other.mtime
            && self.ctime == other.ctime
    }
    pub(crate) fn generation_fields(&self) -> [String; 5] {
        let nanoseconds = |(seconds, nanos): (i64, i64)| {
            (i128::from(seconds) * 1_000_000_000 + i128::from(nanos)).to_string()
        };
        [
            self.dev.to_string(),
            self.ino.to_string(),
            self.size.to_string(),
            nanoseconds(self.mtime),
            nanoseconds(self.ctime),
        ]
    }
    fn private_directory(&self) -> bool {
        self.mode & libc::S_IFMT == libc::S_IFDIR
            && self.mode & 0o7777 == 0o700
            && self.uid == uid()
    }
    pub(crate) fn private_file(&self) -> bool {
        self.owned_regular() && self.mode & 0o7777 == 0o600
    }
    pub(crate) fn owned_regular(&self) -> bool {
        self.mode & libc::S_IFMT == libc::S_IFREG && self.uid == uid() && self.links == 1
    }

    pub(crate) fn allows_owner_append(&self) -> bool {
        self.owned_regular() && self.mode & 0o022 == 0
    }

    /// The console's private journal custody: this user's own regular file, closed to everyone else.
    pub(crate) fn owner_only_file(&self) -> bool {
        self.owned_regular() && self.mode & 0o077 == 0
    }
}
pub(crate) fn uid() -> u32 {
    // SAFETY: geteuid has no pointer or lifetime preconditions.
    unsafe { libc::geteuid() }
}
fn name(value: &OsStr) -> io::Result<CString> {
    CString::new(value.as_bytes()).map_err(|_| io::ErrorKind::InvalidInput.into())
}
pub(crate) fn open_at(
    parent: i32,
    path: &OsStr,
    flags: i32,
    mode: libc::mode_t,
) -> io::Result<File> {
    let path = name(path)?;
    // SAFETY: path is terminated, and successful openat returns one new owned fd.
    let fd = unsafe {
        libc::openat(
            parent,
            path.as_ptr(),
            flags | libc::O_CLOEXEC | libc::O_NOFOLLOW,
            mode,
        )
    };
    if fd < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(unsafe { File::from_raw_fd(fd) })
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CloseRole {
    Walk,
    Data,
    Lock,
    Temporary,
    TemporaryAnchor,
    Recheck,
    Store,
}
pub(crate) fn close(file: File, role: CloseRole, path: &Path) -> Result<()> {
    let fd = file.into_raw_fd();
    // SAFETY: ownership was consumed before this single close; errors never retry it.
    let result = if unsafe { libc::close(fd) } == 0 {
        Ok(())
    } else {
        Err(StoreError::io(io::Error::last_os_error()))
    };
    #[cfg(test)]
    let result = finalized(result, crate::faults::closed(role, path));
    #[cfg(not(test))]
    let _ = (role, path);
    result.map_err(StoreError::unconfirmed_close)
}
pub(crate) fn private_stamp(file: &File) -> Result<Stamp> {
    let value = owned_stamp(file)?;
    need(value.private_file(), StoreFault::PrivateFile)?;
    Ok(value)
}

/// For legacy files already protected by a private directory. Replacement
/// files still use the stricter private stamp and are published with 0600.
pub(crate) fn owned_stamp(file: &File) -> Result<Stamp> {
    let value = Stamp::from_metadata(&file.metadata().map_err(StoreError::io)?);
    need(value.owned_regular(), StoreFault::PrivateFile)?;
    Ok(value)
}
fn chmod_private(file: &File, path: &Path) -> Result<()> {
    #[cfg(test)]
    crate::faults::hit(crate::faults::Point::CreatedFilePermissions, path)?;
    #[cfg(not(test))]
    let _ = path;
    // SAFETY: fchmod acts only on the borrowed live descriptor; ownership is retained.
    if unsafe { libc::fchmod(file.as_raw_fd(), 0o600) } == 0 {
        Ok(())
    } else {
        Err(StoreError::io(io::Error::last_os_error()))
    }
}
pub(crate) struct Directory {
    file: File,
    path: PathBuf,
    identity: Stamp,
    mode: DirectoryMode,
}

#[derive(Clone, Copy)]
enum DirectoryMode {
    Private,
    OwnerOnly,
    OwnerWritable,
    PlanAccount,
}

impl DirectoryMode {
    fn accepts(self, stamp: &Stamp) -> bool {
        match self {
            Self::Private => stamp.private_directory(),
            Self::OwnerOnly => {
                stamp.mode & libc::S_IFMT == libc::S_IFDIR
                    && stamp.uid == uid()
                    && stamp.mode & 0o077 == 0
            }
            Self::OwnerWritable => {
                stamp.mode & libc::S_IFMT == libc::S_IFDIR
                    && stamp.uid == uid()
                    && stamp.mode & 0o022 == 0
            }
            Self::PlanAccount => {
                stamp.mode & libc::S_IFMT == libc::S_IFDIR
                    && (stamp.uid == uid() || stamp.uid == 0)
                    && stamp.mode & 0o022 == 0
            }
        }
    }
}
#[derive(Clone, Copy)]
enum MissingDirectory {
    Refuse,
    CreatePrivate,
}

fn make_private_child(parent: &File, component: &OsStr) -> io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    // Both callers supply one previously validated, normal path component.
    let directory = PathBuf::from(format!("/proc/self/fd/{}", parent.as_raw_fd()));
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(directory.join(component))
}

fn descend(parent: &File, component: &OsStr, missing: MissingDirectory) -> io::Result<File> {
    let open = || {
        open_at(
            parent.as_raw_fd(),
            component,
            libc::O_RDONLY | libc::O_DIRECTORY,
            0,
        )
    };
    match open() {
        Err(error)
            if error.kind() == io::ErrorKind::NotFound
                && matches!(missing, MissingDirectory::CreatePrivate) =>
        {
            make_private_child(parent, component)?;
            parent.sync_all()?;
            open()
        }
        result => result,
    }
}

impl Directory {
    pub(crate) fn open_append(&self, leaf: &str) -> Result<File> {
        open_at(
            self.file.as_raw_fd(),
            OsStr::new(leaf),
            libc::O_RDWR | libc::O_APPEND | libc::O_CREAT | libc::O_NONBLOCK,
            0o600,
        )
        .map_err(StoreError::io)
    }
    pub(crate) fn open(path: &Path) -> Result<Self> {
        Self::open_mode(path, DirectoryMode::Private)
    }

    pub(crate) fn open_owner_writable(path: &Path) -> Result<Self> {
        Self::open_mode(path, DirectoryMode::OwnerWritable)
    }

    pub(crate) fn open_owner_only(path: &Path) -> Result<Self> {
        Self::open_mode(path, DirectoryMode::OwnerOnly)
    }

    pub(crate) fn open_plan_account(path: &Path) -> Result<Self> {
        Self::open_mode(path, DirectoryMode::PlanAccount)
    }

    fn open_mode(path: &Path, mode: DirectoryMode) -> Result<Self> {
        Self::walk(path, mode, MissingDirectory::Refuse)
    }

    /// Only explicit first-use preparation may create missing ancestors.
    /// The final check and all other readers and writers remain read-only walks.
    pub(crate) fn prepare_owner_writable(path: &Path) -> Result<()> {
        let dir = Self::walk(
            path,
            DirectoryMode::OwnerWritable,
            MissingDirectory::CreatePrivate,
        )?;
        finalized(dir.check(), dir.close())
    }

    fn walk(path: &Path, mode: DirectoryMode, missing: MissingDirectory) -> Result<Self> {
        need(
            path.is_absolute()
                && path
                    .components()
                    .all(|part| matches!(part, Component::RootDir | Component::Normal(_))),
            StoreFault::InvalidPath,
        )?;
        let mut file = open_at(
            libc::AT_FDCWD,
            OsStr::new("/"),
            libc::O_RDONLY | libc::O_DIRECTORY,
            0,
        )
        .map_err(StoreError::io)?;
        for part in path.components().skip(1) {
            let child = match descend(&file, part.as_os_str(), missing) {
                Ok(child) => child,
                Err(error) => {
                    return finalized(
                        Err(StoreError::io(error)),
                        close(file, CloseRole::Walk, path),
                    );
                }
            };
            if let Err(error) = close(file, CloseRole::Walk, path) {
                return finalized(Err(error), close(child, CloseRole::Walk, path));
            }
            file = child;
        }
        let checked = file
            .metadata()
            .map_err(StoreError::io)
            .and_then(|metadata| {
                let identity = Stamp::from_metadata(&metadata);
                need(mode.accepts(&identity), StoreFault::PrivateDirectory)?;
                Ok(identity)
            });
        let identity = match checked {
            Ok(identity) => identity,
            Err(error) => return finalized(Err(error), close(file, CloseRole::Walk, path)),
        };
        Ok(Self {
            file,
            path: path.to_owned(),
            identity,
            mode,
        })
    }
    pub(crate) fn path(&self) -> &Path {
        &self.path
    }
    pub(crate) fn metadata(&self) -> Result<Metadata> {
        self.file.metadata().map_err(StoreError::io)
    }
    pub(crate) fn identity(&self) -> [u64; 2] {
        [self.identity.dev, self.identity.ino]
    }
    /// Fixed M cache child below the held parent, without path-walking again
    /// during mkdir. Subsequent opens still validate the original named parent.
    pub(crate) fn prepare_image_child(&self) -> Result<std::path::PathBuf> {
        self.prepare_named_child(reverie_core::chat_images::CACHE_NAME, true)
    }

    /// Create a single private child through the held directory descriptor.
    pub(crate) fn prepare_named_child(&self, leaf: &str, allow_existing: bool) -> Result<PathBuf> {
        need(
            Path::new(leaf).file_name() == Some(OsStr::new(leaf)),
            StoreFault::InvalidPath,
        )?;
        self.check()?;
        match make_private_child(&self.file, OsStr::new(leaf)) {
            Ok(()) => (),
            Err(error) if allow_existing && error.kind() == io::ErrorKind::AlreadyExists => (),
            Err(error) => return Err(StoreError::io(error)),
        }
        self.check()?;
        Ok(self.path.join(leaf))
    }
    pub(crate) fn names(&self) -> Result<Vec<Vec<u8>>> {
        let file = open_at(
            self.file.as_raw_fd(),
            OsStr::new("."),
            libc::O_RDONLY | libc::O_DIRECTORY,
            0,
        )
        .map_err(StoreError::io)?;
        scan_directory(file, &self.path, |stream| {
            let mut names = Vec::new();
            while let Some(name) = next_directory_name(stream)? {
                names.push(name);
            }
            Ok(names)
        })
    }
    /// Exclusive creation without repairing permissions masked by umask.
    pub(crate) fn create_exclusive(&self, leaf: &str) -> Result<File> {
        open_at(
            self.file.as_raw_fd(),
            OsStr::new(leaf),
            libc::O_RDWR | libc::O_CREAT | libc::O_EXCL,
            0o600,
        )
        .map_err(StoreError::io)
    }
    pub(crate) fn lock_images(&self) -> Result<File> {
        let name = ".chat-image-custody.lock";
        let file = match self.create_exclusive(name) {
            Ok(file) => file,
            Err(StoreError::Io { source, .. }) if source.kind() == io::ErrorKind::AlreadyExists => {
                self.read_write_lock(name)?
            }
            Err(error) => return Err(error),
        };
        let result = private_stamp(&file).and_then(|stamp| {
            need(stamp.size == 0, StoreFault::PrivateFile)?;
            self.lock_file(&file, name)
        });
        match result {
            Ok(()) => Ok(file),
            Err(error) => finalized(Err(error), close(file, CloseRole::Lock, &self.path)),
        }
    }
    pub(crate) fn check(&self) -> Result<()> {
        let other = Self::open_mode(&self.path, self.mode).map_err(|cause| {
            StoreError::DirectoryRecheck {
                cause: Box::new(cause),
            }
        })?;
        let same = self.identity.same_inode(&other.identity);
        other.close_as(CloseRole::Recheck)?;
        need(same, StoreFault::DirectoryRebound)
    }
    pub(crate) fn named_stat(&self, leaf: &str) -> Result<Option<libc::stat>> {
        let leaf = name(OsStr::new(leaf)).map_err(StoreError::io)?;
        let mut meta: libc::stat = unsafe { std::mem::zeroed() };
        // SAFETY: meta is writable storage of the stat ABI size; leaf is terminated.
        if unsafe {
            libc::fstatat(
                self.file.as_raw_fd(),
                leaf.as_ptr(),
                &mut meta,
                libc::AT_SYMLINK_NOFOLLOW,
            )
        } != 0
        {
            let error = io::Error::last_os_error();
            return if error.kind() == io::ErrorKind::NotFound {
                Ok(None)
            } else {
                Err(StoreError::io(error))
            };
        }
        Ok(Some(meta))
    }
    pub(crate) fn stamp(&self, leaf: &str) -> Result<Option<Stamp>> {
        Ok(self.named_stat(leaf)?.map(|meta| Stamp {
            dev: meta.st_dev,
            ino: meta.st_ino,
            size: meta.st_size as u64,
            mtime: (meta.st_mtime, meta.st_mtime_nsec),
            ctime: (meta.st_ctime, meta.st_ctime_nsec),
            mode: meta.st_mode,
            uid: meta.st_uid,
            links: meta.st_nlink,
        }))
    }
    pub(crate) fn read_file(&self, leaf: &str) -> Result<Option<File>> {
        match open_at(
            self.file.as_raw_fd(),
            OsStr::new(leaf),
            libc::O_RDONLY | libc::O_NONBLOCK,
            0,
        ) {
            Ok(file) => Ok(Some(file)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(StoreError::io(error)),
        }
    }
    pub(crate) fn create_file(&self, leaf: &str) -> Result<File> {
        let file = open_at(
            self.file.as_raw_fd(),
            OsStr::new(leaf),
            libc::O_RDWR | libc::O_CREAT | libc::O_EXCL,
            0o600,
        )
        .map_err(StoreError::io)?;
        if let Err(error) = chmod_private(&file, &self.path) {
            return finalized(
                Err(StoreError::PreparationRetained {
                    cause: Box::new(error),
                }),
                close(file, CloseRole::Temporary, &self.path),
            );
        }
        Ok(file)
    }
    pub(crate) fn pin_file(&self, leaf: &str) -> Result<File> {
        open_at(self.file.as_raw_fd(), OsStr::new(leaf), libc::O_PATH, 0).map_err(StoreError::io)
    }
    pub(crate) fn lock(&self) -> Result<File> {
        self.lock_named("profiles.lock")
    }
    pub(crate) fn lock_named(&self, leaf: &str) -> Result<File> {
        let file = match self.create_file(leaf) {
            Ok(file) => file,
            Err(StoreError::Io { source, .. }) if source.kind() == io::ErrorKind::AlreadyExists => {
                self.read_write_lock(leaf)?
            }
            Err(error) => return Err(error),
        };
        let result = self.lock_file(&file, leaf);
        if let Err(error) = result {
            return finalized(Err(error), close(file, CloseRole::Lock, &self.path));
        }
        Ok(file)
    }
    fn read_write_lock(&self, leaf: &str) -> Result<File> {
        open_at(
            self.file.as_raw_fd(),
            OsStr::new(leaf),
            libc::O_RDWR | libc::O_NONBLOCK,
            0,
        )
        .map_err(StoreError::io)
    }
    fn lock_file(&self, file: &File, leaf: &str) -> Result<()> {
        self.check_lock_named(file, leaf)?;
        // SAFETY: flock locks the held descriptor only; its lifetime remains owned.
        if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
            let source = io::Error::last_os_error();
            return Err(StoreError::Io {
                fault: StoreFault::LockBusy,
                source,
            });
        }
        self.check()?;
        self.check_lock_named(file, leaf)
    }
    pub(crate) fn check_lock(&self, file: &File) -> Result<()> {
        self.check_lock_named(file, "profiles.lock")
    }
    pub(crate) fn check_lock_named(&self, file: &File, leaf: &str) -> Result<()> {
        let value = private_stamp(file)?;
        #[cfg(test)]
        crate::faults::hit(crate::faults::Point::BeforeLockPathCheck, &self.path)?;
        // The creator can finish chmod(0600) while another writer opens this
        // inode. Locks carry no data revision. Check both names for custody
        // and require them to identify the same inode.
        need(
            self.stamp(leaf)?
                .is_some_and(|path| path.private_file() && path.same_inode(&value)),
            StoreFault::LockRebound,
        )
    }
    pub(crate) fn publish(&self, source: &str, absent: bool) -> Result<()> {
        self.publish_named(source, "profiles.json", absent)
    }
    pub(crate) fn publish_named(&self, source: &str, target: &str, absent: bool) -> Result<()> {
        #[cfg(test)]
        crate::faults::hit(crate::faults::Point::BeforeRename, &self.path)?;
        let source = name(OsStr::new(source)).map_err(StoreError::io)?;
        let target = name(OsStr::new(target)).map_err(StoreError::io)?;
        let flags = if absent { libc::RENAME_NOREPLACE } else { 0 };
        // SAFETY: both names are terminated leaves in this held private directory.
        if unsafe {
            // Keep the same atomic syscall under glibc and static musl,
            // whose libc does not export a renameat2 wrapper.
            libc::syscall(
                libc::SYS_renameat2,
                self.file.as_raw_fd(),
                source.as_ptr(),
                self.file.as_raw_fd(),
                target.as_ptr(),
                flags,
            )
        } != 0
        {
            return Err(StoreError::io(io::Error::last_os_error()));
        }
        #[cfg(test)]
        crate::faults::hit(crate::faults::Point::AfterRename, &self.path)?;
        Ok(())
    }
    pub(crate) fn sync(&self) -> Result<()> {
        #[cfg(test)]
        crate::faults::hit(crate::faults::Point::DirectorySync, &self.path)?;
        self.file.sync_all().map_err(StoreError::io)
    }
    pub(crate) fn only_lock_leaf(&self, expected: &str) -> Result<bool> {
        let file = open_at(
            self.file.as_raw_fd(),
            OsStr::new("."),
            libc::O_RDONLY | libc::O_DIRECTORY,
            0,
        )
        .map_err(StoreError::io)?;
        scan_directory(file, &self.path, |directory| {
            directory_names(directory, expected.as_bytes())
        })
    }
    pub(crate) fn remove_temporary(&self, leaf: &str, owned: &Stamp) -> Result<()> {
        let Some(current) = self.stamp(leaf)? else {
            return Ok(());
        };
        need(current.same_inode(owned), StoreFault::TemporaryRebound)?;
        self.unlink_leaf(leaf)
    }
    pub(crate) fn unlink_leaf(&self, leaf: &str) -> Result<()> {
        need(
            Path::new(leaf).file_name() == Some(OsStr::new(leaf)),
            StoreFault::InvalidPath,
        )?;
        let leaf = name(OsStr::new(leaf)).map_err(StoreError::io)?;
        // SAFETY: leaf is terminated and cannot contain path separators.
        // unlinkat with zero flags cannot remove a directory.
        if unsafe { libc::unlinkat(self.file.as_raw_fd(), leaf.as_ptr(), 0) } == 0 {
            Ok(())
        } else {
            Err(StoreError::io(io::Error::last_os_error()))
        }
    }
    pub(crate) fn close(self) -> Result<()> {
        self.close_as(CloseRole::Store)
    }
    fn close_as(self, role: CloseRole) -> Result<()> {
        close(self.file, role, &self.path)
    }
}
// Path.iterdir follows its directory argument, materializes all names in native
// order, then closes the iterator before yielding. Keep only the prefix through
// its first bound violation, but drain every entry/error before closing so later
// enumeration failure still precedes the first metadata read like Path.iterdir.
// This observation deliberately
// adds no store/admission proof or stronger ancestor custody to that source phase.
pub(crate) fn settlement_directory_names(path: &Path) -> Result<Vec<Vec<u8>>> {
    let file = File::open(path).map_err(StoreError::io)?;
    scan_directory(file, path, |directory| {
        let mut names = Vec::new();
        while let Some(name) = next_directory_name(directory)? {
            if names.len() <= reverie_core::operations::MAX_SETTLEMENT_ENTRIES {
                names.push(name);
            }
        }
        Ok(names)
    })
}
fn scan_directory<T>(
    file: File,
    path: &Path,
    scan: impl FnOnce(*mut libc::DIR) -> Result<T>,
) -> Result<T> {
    let fd = file.into_raw_fd();
    // SAFETY: fdopendir takes sole ownership of this newly opened descriptor
    // on success; on failure it remains ours and is closed exactly once.
    let directory = unsafe { libc::fdopendir(fd) };
    if directory.is_null() {
        let error = StoreError::io(io::Error::last_os_error());
        return finalized(
            Err(error),
            close(unsafe { File::from_raw_fd(fd) }, CloseRole::Walk, path),
        );
    }
    let result = scan(directory);
    // SAFETY: this is the one live DIR allocated above. No use follows close.
    let closed = if unsafe { libc::closedir(directory) } == 0 {
        Ok(())
    } else {
        Err(StoreError::io(io::Error::last_os_error()))
    };
    #[cfg(test)]
    let closed = finalized(closed, crate::faults::closed(CloseRole::Walk, path));
    finalized(result, closed.map_err(StoreError::unconfirmed_close))
}
pub(crate) fn random_name(prefix: &str) -> Result<String> {
    let bytes = random_bytes()?;
    Ok(format!(
        "{prefix}{}",
        bytes
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>()
    ))
}
pub(crate) fn random_uuid() -> Result<String> {
    Ok(
        reverie_core::ids::NativeOperationId::from_random_bytes(random_bytes()?)
            .as_str()
            .to_owned(),
    )
}
pub(crate) fn random_bytes() -> Result<[u8; 16]> {
    let mut bytes = [0u8; 16];
    // SAFETY: bytes is writable for exactly its supplied length; no descriptor is returned.
    let count = unsafe { libc::getrandom(bytes.as_mut_ptr().cast(), bytes.len(), 0) };
    if count != bytes.len() as isize {
        return Err(StoreError::io(io::Error::last_os_error()));
    }
    Ok(bytes)
}
fn directory_names(directory: *mut libc::DIR, expected: &[u8]) -> Result<bool> {
    let mut seen = false;
    while let Some(leaf) = next_directory_name(directory)? {
        if leaf != expected || seen {
            return Ok(false);
        }
        seen = true;
    }
    Ok(seen)
}
fn next_directory_name(directory: *mut libc::DIR) -> Result<Option<Vec<u8>>> {
    loop {
        // SAFETY: Linux's thread-local errno pointer is valid. readdir returns
        // either a valid DIR-owned entry until its next call, or null+errno.
        unsafe {
            *libc::__errno_location() = 0;
        }
        let entry = unsafe { libc::readdir(directory) };
        if entry.is_null() {
            let error = io::Error::last_os_error();
            return if error.raw_os_error() == Some(0) {
                Ok(None)
            } else {
                Err(StoreError::io(error))
            };
        }
        let leaf = unsafe { CStr::from_ptr((*entry).d_name.as_ptr()) }.to_bytes();
        if leaf == b"." || leaf == b".." {
            continue;
        }
        return Ok(Some(leaf.to_vec()));
    }
}
pub(crate) fn read_bounded(file: &mut File, maximum: usize) -> Result<Vec<u8>> {
    #[cfg(test)]
    let mut chunked = Chunked(file);
    #[cfg(test)]
    let file = &mut chunked;
    let mut bytes = Vec::new();
    (&mut *file)
        .take((maximum + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(StoreError::io)?;
    need(bytes.len() <= maximum, StoreFault::StoreBound)?;
    Ok(bytes)
}
#[cfg(test)]
struct Chunked<'a>(&'a mut File);
#[cfg(test)]
impl Read for Chunked<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let size = crate::faults::read_limit(buffer.len());
        self.0.read(&mut buffer[..size])
    }
}
pub(crate) fn write_all(file: &mut File, bytes: &[u8], path: &Path) -> Result<()> {
    let mut offset = 0;
    while offset < bytes.len() {
        #[cfg(test)]
        let maximum = crate::faults::write_limit(bytes.len() - offset, path)?;
        #[cfg(not(test))]
        let maximum = bytes.len() - offset;
        let written = file
            .write(&bytes[offset..offset + maximum])
            .map_err(StoreError::io)?;
        need(written > 0, StoreFault::Io)?;
        offset += written;
    }
    #[cfg(test)]
    crate::faults::hit(crate::faults::Point::FileSync, path)?;
    #[cfg(not(test))]
    let _ = path;
    file.sync_all().map_err(StoreError::io)
}
pub(crate) fn rewind(file: &mut File) -> Result<()> {
    file.seek(SeekFrom::Start(0)).map_err(StoreError::io)?;
    Ok(())
}

#[cfg(test)]
pub(crate) fn fifo(path: &Path) {
    let path = name(path.as_os_str()).expect("fixture path");
    // SAFETY: test-only terminated owned fixture path; no descriptor is returned.
    assert_eq!(unsafe { libc::mkfifo(path.as_ptr(), 0o600) }, 0);
}
