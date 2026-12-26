//! Publish provider settings in the held workspace. The workspace itself may
//! be a linked case, but its reserved settings directory and file cannot be links.
pub mod selected_claude;

use crate::native::{self, Stamp};
use nix::{
    fcntl::{AtFlags, Flock, FlockArg, renameat},
    sys::stat::{Mode, mkdirat},
    unistd::{UnlinkatFlags, linkat, unlinkat},
};
use reverie_contracts::workspace_hook_settings::{
    DocumentChange, Edit, Provider, codex_trust::MAX_HOOKS_BYTES,
};
use std::{
    ffi::OsStr,
    fs::{self, File, Metadata, OpenOptions},
    io::{self, Read, Write},
    os::{
        fd::AsRawFd,
        unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
    },
    path::Path,
};

pub enum Outcome {
    Completed,
    OptedOut,
}

#[derive(Debug)]
pub enum Failure {
    Refused(&'static str),
    Changed,
    Malformed,
    Io(io::Error),
}

impl From<io::Error> for Failure {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

#[derive(Clone, Copy)]
struct Target {
    directory: &'static str,
    leaf: &'static str,
}

impl From<Provider> for Target {
    fn from(provider: Provider) -> Self {
        match provider {
            Provider::Claude => Self {
                directory: ".claude",
                leaf: "settings.local.json",
            },
            Provider::Codex => Self {
                directory: ".codex",
                leaf: "hooks.json",
            },
        }
    }
}

struct Workspace<'a> {
    path: &'a Path,
    root: Flock<File>,
    stamp: Stamp,
}

impl<'a> Workspace<'a> {
    fn open(path: &'a Path, flags: i32) -> Result<Self, Failure> {
        let root = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | flags)
            .open(path)?;
        let root = Flock::lock(root, FlockArg::LockExclusive)
            .map_err(|(_, error)| io::Error::from(error))?;
        let stamp = Stamp::of(&root.metadata()?);
        Ok(Self { path, root, stamp })
    }

    fn directory(&self, target: Target) -> Result<Option<File>, Failure> {
        let Some(observed) = entry(&self.root, target.directory)? else {
            return Ok(None);
        };
        if observed.is_symlink() {
            return Err(Failure::Refused(
                "its provider settings directory is a symlink",
            ));
        }
        if !observed.is_dir() {
            return Err(Failure::Refused(
                "its provider settings directory is not a directory",
            ));
        }
        let opened = open(&self.root, target.directory, libc::O_DIRECTORY)?;
        same_grant(&Stamp::of(&observed), &opened.metadata()?)?;
        Ok(Some(opened))
    }

    fn prepare_directory(&self, target: Target, directory: Option<File>) -> Result<File, Failure> {
        if let Some(directory) = directory {
            return Ok(directory);
        }
        same_grant(&self.stamp, &fs::metadata(self.path)?)?;
        mkdirat(
            &*self.root,
            target.directory,
            Mode::from_bits_truncate(0o777),
        )
        .map_err(io::Error::from)?;
        self.directory(target)?.ok_or(Failure::Changed)
    }

    fn check(&self, target: Target, directory: &File) -> Result<(), Failure> {
        same_grant(&self.stamp, &fs::metadata(self.path)?)?;
        let named = entry(&self.root, target.directory)?.ok_or(Failure::Changed)?;
        same_grant(&Stamp::of(&directory.metadata()?), &named)
    }
}

fn same_grant(expected: &Stamp, current: &Metadata) -> Result<(), Failure> {
    expected
        .same_grant(&Stamp::of(current))
        .then_some(())
        .ok_or(Failure::Changed)
}

pub fn apply(path: &Path, edit: &Edit) -> Result<Outcome, Failure> {
    let workspace = Workspace::open(path, 0)?;
    let target = Target::from(edit.provider());
    let directory = workspace.directory(target)?;
    let observed = directory
        .as_ref()
        .map(|directory| settings_entry(directory, target.leaf))
        .transpose()?
        .flatten();
    if matches!(edit, Edit::InspectClaude) {
        return Ok(Outcome::Completed);
    }
    let original = observed
        .as_ref()
        .zip(directory.as_ref())
        .map(|(observed, directory)| read_settings(directory, target.leaf, observed, None))
        .transpose()?;
    match edit
        .apply(original.as_deref())
        .map_err(|_| Failure::Malformed)?
    {
        DocumentChange::Unchanged => Ok(Outcome::Completed),
        DocumentChange::OptedOut => Ok(Outcome::OptedOut),
        DocumentChange::Replace(wire) => {
            let directory = workspace.prepare_directory(target, directory)?;
            let permissions = observed.as_ref().map(|previous| previous.mode() & 0o777);
            replace(
                &directory,
                target.leaf,
                observed.as_ref(),
                &wire,
                permissions,
                || workspace.check(target, &directory),
            )?;
            Ok(Outcome::Completed)
        }
    }
}

pub struct CodexHooksRead {
    pub text: String,
    pub real_root: Option<String>,
}

/// A bounded, read-only observation of the workspace's fixed Codex hook file.
pub fn read_codex_hooks(path: &Path) -> Option<CodexHooksRead> {
    path.is_absolute().then_some(())?;
    let workspace = Workspace::open(path, 0).ok()?;
    let target = Target::from(Provider::Codex);
    let directory = workspace.directory(target).ok()??;
    let observed = settings_entry(&directory, target.leaf).ok()??;
    let text = read_settings(&directory, target.leaf, &observed, Some(MAX_HOOKS_BYTES)).ok()?;
    let real_root = path.canonicalize().ok().and_then(|real| {
        same_grant(&workspace.stamp, &fs::metadata(&real).ok()?).ok()?;
        real.into_os_string().into_string().ok()
    });
    workspace.check(target, &directory).ok()?;
    let current = entry(&directory, target.leaf).ok()??;
    (Stamp::of(&observed) == Stamp::of(&current)).then_some(CodexHooksRead { text, real_root })
}

fn open(parent: &File, name: &str, flags: i32) -> io::Result<File> {
    native::open_at(parent.as_raw_fd(), OsStr::new(name), flags)
}

fn entry(parent: &File, name: &str) -> io::Result<Option<Metadata>> {
    match open(parent, name, libc::O_PATH) {
        Ok(file) => file.metadata().map(Some),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

fn settings_entry(parent: &File, name: &str) -> Result<Option<Metadata>, Failure> {
    let Some(observed) = entry(parent, name)? else {
        return Ok(None);
    };
    if observed.is_symlink() {
        return Err(Failure::Refused("its provider settings file is a symlink"));
    }
    if !observed.is_file() || observed.nlink() != 1 {
        return Err(Failure::Refused(
            "its provider settings file is not a private regular entry",
        ));
    }
    Ok(Some(observed))
}

fn read_settings(
    parent: &File,
    name: &str,
    observed: &Metadata,
    maximum: Option<u64>,
) -> Result<String, Failure> {
    if maximum.is_some_and(|limit| observed.len() > limit) {
        return Err(Failure::Malformed);
    }
    let file = open(parent, name, libc::O_NONBLOCK)?;
    if Stamp::of(&file.metadata()?) != Stamp::of(observed) {
        return Err(Failure::Changed);
    }
    let mut bytes = Vec::new();
    let limit = maximum.unwrap_or(u64::MAX);
    (&file)
        .take(limit.saturating_add(1))
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > limit {
        return Err(Failure::Malformed);
    }
    if Stamp::of(&file.metadata()?) != Stamp::of(observed) {
        return Err(Failure::Changed);
    }
    String::from_utf8(bytes).map_err(|_| Failure::Malformed)
}

fn replace(
    directory: &File,
    leaf: &str,
    previous: Option<&Metadata>,
    wire: &str,
    permissions: Option<u32>,
    verify_placement: impl FnOnce() -> Result<(), Failure>,
) -> Result<(), Failure> {
    let mut random = [0; 8];
    getrandom::getrandom(&mut random).map_err(|error| io::Error::other(error.to_string()))?;
    let suffix = u64::from_ne_bytes(random);
    let temporary = format!(".reverie-settings-{suffix:016x}");
    let mut file = native::open_at_mode(
        directory.as_raw_fd(),
        OsStr::new(&temporary),
        libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL,
        0o600,
    )?;
    let result = prepare_and_install(
        directory,
        leaf,
        previous,
        wire,
        permissions,
        (&temporary, &mut file),
        verify_placement,
    );
    let named = entry(directory, &temporary)?;
    if named.as_ref().is_some_and(|entry| {
        file.metadata()
            .is_ok_and(|held| Stamp::of(&held).same_grant(&Stamp::of(entry)))
    }) {
        unlinkat(directory, temporary.as_str(), UnlinkatFlags::NoRemoveDir)
            .map_err(io::Error::from)?;
    }
    result?;
    directory.sync_all()?;
    Ok(())
}

fn prepare_and_install(
    directory: &File,
    leaf: &str,
    previous: Option<&Metadata>,
    wire: &str,
    permissions: Option<u32>,
    temporary: (&str, &mut File),
    verify_placement: impl FnOnce() -> Result<(), Failure>,
) -> Result<(), Failure> {
    let (name, file) = temporary;
    file.write_all(wire.as_bytes())?;
    if let Some(permissions) = permissions {
        file.set_permissions(fs::Permissions::from_mode(permissions))?;
    }
    file.sync_all()?;
    verify_placement()?;
    let named = entry(directory, name)?.ok_or(Failure::Changed)?;
    if Stamp::of(&file.metadata()?) != Stamp::of(&named) {
        return Err(Failure::Changed);
    }
    if entry(directory, leaf)?.as_ref().map(Stamp::of) != previous.map(Stamp::of) {
        return Err(Failure::Changed);
    }
    if previous.is_some() {
        renameat(directory, name, directory, leaf).map_err(io::Error::from)?;
    } else {
        linkat(directory, name, directory, leaf, AtFlags::empty()).map_err(io::Error::from)?;
    }
    Ok(())
}
