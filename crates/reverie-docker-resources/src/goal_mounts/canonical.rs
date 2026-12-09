//! Retain the actual office's directory and file handles across the mount census.
use super::{OFFICE_ENGINE, OFFICE_NAMESPACE};
use crate::error::{Error, Result, need};
use nix::{
    fcntl::{OFlag, openat},
    sys::stat::{self, Mode},
    sys::statvfs::{FsFlags, fstatvfs},
    unistd::geteuid,
};
use reverie_contracts::{
    kernel_accounting::mount_id,
    kernel_mounts::{MountDevice, MountRow},
};
use std::{
    fs::File,
    io::Read,
    os::{
        fd::AsRawFd,
        unix::fs::{FileTypeExt, MetadataExt},
    },
};

const PRIVATE: &str = "BOXED_GOAL_CANONICAL_CUSTODY";

fn open(parent: &File, name: &str, flags: OFlag) -> Result<File> {
    openat(parent, name, flags | OFlag::O_CLOEXEC, Mode::empty())
        .map(File::from)
        .map_err(|error| std::io::Error::from(error).into())
}

fn owned_directory(file: &File, private: bool) -> Result<()> {
    let info = file.metadata()?;
    let uid = geteuid().as_raw();
    need(
        info.is_dir() && (info.uid() == uid || (!private && info.uid() == 0)),
        PRIVATE,
    )?;
    need(
        info.mode() & if private { 0o077 } else { 0o022 } == 0,
        PRIVATE,
    )
}

fn identity(file: &File) -> Result<(u64, u64, u32, u32, u32, u64)> {
    let stat = file.metadata()?;
    Ok((
        stat.dev(),
        stat.ino(),
        stat.uid(),
        stat.gid(),
        stat.mode(),
        stat.nlink(),
    ))
}

fn private_file(parent: &File, name: &str, optional: bool) -> Result<Option<File>> {
    let file = match open(parent, name, OFlag::O_PATH | OFlag::O_NOFOLLOW) {
        Err(error) if optional && error.errno() == Some(nix::libc::ENOENT) => return Ok(None),
        result => result?,
    };
    let metadata = file.metadata()?;
    need(
        metadata.is_file()
            && metadata.uid() == geteuid().as_raw()
            && metadata.mode() & 0o077 == 0
            && metadata.nlink() == 1,
        PRIVATE,
    )?;
    Ok(Some(file))
}

fn require_mount(file: &File, row: &MountRow) -> Result<()> {
    let stat = file.metadata()?;
    let actual = MountDevice::from_native(stat::major(stat.dev()), stat::minor(stat.dev()));
    need(&actual == row.device(), "BOXED_GOAL_CANONICAL_DEVICE")?;
    let mut info = String::new();
    File::open(format!("/proc/self/fdinfo/{}", file.as_raw_fd()))?
        .take(65_537)
        .read_to_string(&mut info)?;
    need(
        info.len() <= 65_536 && mount_id(&info).as_ref().is_ok_and(|id| id == row.id()),
        "BOXED_GOAL_CANONICAL_MOUNT_ID",
    )
}

pub(super) struct Canonical {
    directory: File,
    company: File,
    lock: Option<File>,
    engine: File,
}

impl Canonical {
    pub(super) fn capture(process: &File, row: &MountRow, engine: &MountRow) -> Result<Self> {
        // Only the kernel process-root link is followed. All fixed components below it are opened no-follow.
        let mut directory = open(process, "root", OFlag::O_PATH | OFlag::O_DIRECTORY)?;
        for part in OFFICE_NAMESPACE.trim_start_matches('/').split('/') {
            directory = open(
                &directory,
                part,
                OFlag::O_PATH | OFlag::O_DIRECTORY | OFlag::O_NOFOLLOW,
            )?;
            owned_directory(&directory, part == "console")?;
        }
        let company =
            private_file(&directory, "company.json", false)?.ok_or(Error::Refused(PRIVATE))?;
        let lock = private_file(&directory, "company.json.lock", true)?;
        require_mount(&directory, row)?;
        require_mount(&company, row)?;
        if let Some(lock) = &lock {
            require_mount(lock, row)?;
        }
        let engine = capture_engine(process, engine)?;
        Ok(Self {
            directory,
            company,
            lock,
            engine,
        })
    }

    pub(super) fn current(
        &self,
        process: &File,
        row: &MountRow,
        engine: &MountRow,
    ) -> Result<(u64, u64)> {
        let fresh = Self::capture(process, row, engine)?;
        need(
            identity(&self.directory)? == identity(&fresh.directory)?
                && identity(&self.company)? == identity(&fresh.company)?
                && self.lock.as_ref().map(identity).transpose()?
                    == fresh.lock.as_ref().map(identity).transpose()?,
            PRIVATE,
        )?;
        need(identity(&self.engine)? == identity(&fresh.engine)?, PRIVATE)?;
        let stamp = self.engine.metadata()?;
        Ok((stamp.dev(), stamp.ino()))
    }
}

fn capture_engine(process: &File, row: &MountRow) -> Result<File> {
    let mut directory = open(process, "root", OFlag::O_PATH | OFlag::O_DIRECTORY)?;
    let (parent, socket) = OFFICE_ENGINE.rsplit_once('/').expect("fixed Engine path");
    for part in parent.trim_start_matches('/').split('/') {
        directory = open(
            &directory,
            part,
            OFlag::O_PATH | OFlag::O_DIRECTORY | OFlag::O_NOFOLLOW,
        )?;
        owned_directory(&directory, false)?;
    }
    let socket = open(&directory, socket, OFlag::O_PATH | OFlag::O_NOFOLLOW)?;
    let metadata = socket.metadata()?;
    let mount_flags = fstatvfs(&socket).map_err(std::io::Error::from)?.flags();
    need(
        metadata.file_type().is_socket()
            && metadata.uid() == 0
            && metadata.nlink() == 1
            && matches!(metadata.mode() & 0o7777, 0o600 | 0o660)
            && mount_flags.contains(FsFlags::ST_RDONLY),
        PRIVATE,
    )?;
    require_mount(&socket, row)?;
    Ok(socket)
}
