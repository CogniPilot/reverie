//! Plan approval capabilities and their exact private directory chain. No
//! request chooses a host path; checked IDs only select the existing leaf.
use super::{close, open_at, open_at_mode, read_snapshot};
use crate::observation::{ObservationError, ObservationFault, Result, finalized, need};
use nix::{
    errno::Errno,
    sys::stat::{Mode, mkdirat},
    unistd::{UnlinkatFlags, unlinkat},
};
use reverie_contracts::office_plan::{CAPABILITY_BYTES, CapabilityKey, PlanDecision};
use reverie_core::ids::ProfileSessionId;
use std::{
    ffi::OsStr,
    fs::File,
    io::{self, Write},
    os::{fd::AsRawFd, unix::fs::MetadataExt},
    path::{Component, Path},
};
pub(crate) fn office_plan_capability(
    root: &Path,
    session: &ProfileSessionId,
    decision: &PlanDecision,
) -> Result<Vec<u8>> {
    let key = CapabilityKey::new(decision.request_id(), session.as_str())
        .map_err(|_| ObservationError::Refused(ObservationFault::ArtifactCustody))?;
    let path = root.join("console/plan-request-capabilities");
    with_fds(root, |held| {
        directory(held, OsStr::new("console"), true, false)?;
        directory(held, OsStr::new("plan-request-capabilities"), true, false)?;
        read_leaf(&path, key, held)
    })
}

pub(crate) fn read_capability(root: &Path, key: CapabilityKey<'_>) -> Result<Vec<u8>> {
    with_capabilities(root, false, |held| read_leaf(root, key, held))
}

pub(crate) fn write_capability(root: &Path, key: CapabilityKey<'_>, bytes: &[u8]) -> Result<()> {
    with_capabilities(root, true, |held| {
        directory(held, OsStr::new(key.session()), true, true)?;
        let parent = parent(held)?;
        let mut file = open_at_mode(
            parent.as_raw_fd(),
            OsStr::new(&key.filename()),
            libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_NONBLOCK,
            0o600,
        )?;
        let result = file
            .write_all(bytes)
            .and_then(|()| file.sync_all())
            .map_err(Into::into);
        finalized(result, close(file))?;
        parent.sync_all()?;
        Ok(())
    })
}

pub(crate) fn remove_capability(root: &Path, key: CapabilityKey<'_>) -> Result<()> {
    let result = with_capabilities(root, false, |held| {
        directory(held, OsStr::new(key.session()), true, false)?;
        let parent = parent(held)?;
        unlinkat(
            parent,
            OsStr::new(&key.filename()),
            UnlinkatFlags::NoRemoveDir,
        )
        .map_err(io::Error::from)?;
        parent.sync_all()?;
        Ok(())
    });
    if matches!(&result, Err(ObservationError::Io(error)) if error.kind() == io::ErrorKind::NotFound)
    {
        return Ok(());
    }
    result
}

fn with_capabilities<T>(
    root: &Path,
    create: bool,
    use_capabilities: impl FnOnce(&mut Vec<File>) -> Result<T>,
) -> Result<T> {
    let refusal = ObservationError::Refused(ObservationFault::CanonicalPath);
    let name = root.file_name().ok_or(refusal)?;
    with_fds(
        root.parent()
            .ok_or(ObservationError::Refused(ObservationFault::CanonicalPath))?,
        |held| {
            directory(held, name, true, create)?;
            use_capabilities(held)
        },
    )
}

fn with_fds<T>(root: &Path, use_root: impl FnOnce(&mut Vec<File>) -> Result<T>) -> Result<T> {
    need(
        root.is_absolute()
            && root
                .components()
                .all(|part| matches!(part, Component::RootDir | Component::Normal(_))),
        ObservationFault::CanonicalPath,
    )?;
    let mut held = vec![open_at(
        libc::AT_FDCWD,
        OsStr::new("/"),
        libc::O_RDONLY | libc::O_DIRECTORY,
    )?];
    let mut result = root
        .components()
        .skip(1)
        .try_for_each(|component| directory(&mut held, component.as_os_str(), false, false))
        .and_then(|()| use_root(&mut held));
    for file in held.into_iter().rev() {
        result = finalized(result, close(file));
    }
    result
}

fn read_leaf(root: &Path, key: CapabilityKey<'_>, held: &mut Vec<File>) -> Result<Vec<u8>> {
    directory(held, OsStr::new(key.session()), true, false)?;
    let name = key.filename();
    let mut file = open_at(
        parent(held)?.as_raw_fd(),
        OsStr::new(&name),
        libc::O_RDONLY | libc::O_NONBLOCK,
    )?;
    let named = root.join(key.session()).join(name);
    let result = read_snapshot(&mut file, &named, CAPABILITY_BYTES, |metadata| {
        metadata.uid() == super::uid() && metadata.mode() & 0o077 == 0 && metadata.nlink() == 1
    })
    .map(|snapshot| snapshot.bytes);
    finalized(result, close(file))
}

fn parent(held: &[File]) -> Result<&File> {
    held.last()
        .ok_or(ObservationError::Refused(ObservationFault::ArtifactCustody))
}

fn directory(held: &mut Vec<File>, name: &OsStr, private: bool, create: bool) -> Result<()> {
    let parent = parent(held)?;
    if create {
        match mkdirat(parent, name, Mode::S_IRWXU) {
            Ok(()) => parent.sync_all()?,
            Err(Errno::EEXIST) => {}
            Err(error) => return Err(io::Error::from(error).into()),
        }
    }
    let child = open_at(parent.as_raw_fd(), name, libc::O_RDONLY | libc::O_DIRECTORY)?;
    held.push(child);
    if private {
        let metadata = held
            .last()
            .ok_or(ObservationError::Refused(ObservationFault::ArtifactCustody))?
            .metadata()?;
        need(
            metadata.uid() == super::uid() && metadata.mode() & 0o077 == 0,
            ObservationFault::ArtifactCustody,
        )?;
    }
    Ok(())
}
