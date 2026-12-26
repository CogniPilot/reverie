use crate::{
    error::{Result, StoreError, StoreFault, need},
    private_fs::uid,
};
use serde::Serialize;
use std::{
    fs::{File, Metadata},
    os::unix::fs::MetadataExt,
};

#[derive(Serialize, PartialEq, Eq)]
pub struct RootIdentity {
    dev: String,
    ino: String,
    uid: u32,
    gid: u32,
    mode: u32,
}

impl RootIdentity {
    pub(super) fn read(metadata: &Metadata) -> Result<Self> {
        need(
            metadata.is_dir() && owned(metadata.uid()) && metadata.mode() & 0o022 == 0,
            StoreFault::PrivateDirectory,
        )?;
        Ok(Self {
            dev: metadata.dev().to_string(),
            ino: metadata.ino().to_string(),
            uid: metadata.uid(),
            gid: metadata.gid(),
            mode: metadata.mode(),
        })
    }

    pub(super) fn stamp(&self) -> String {
        format!(
            "{}:{}:{}:{}:{}",
            self.dev, self.ino, self.uid, self.gid, self.mode
        )
    }
}

#[derive(PartialEq, Eq)]
pub(super) struct CredentialStamp {
    dev: u64,
    ino: u64,
    uid: u32,
    gid: u32,
    mode: u32,
    links: u64,
    size: u64,
    mtime: i128,
    ctime: i128,
}

impl CredentialStamp {
    pub(super) fn from_file(file: &File) -> Result<Self> {
        let meta = file.metadata().map_err(StoreError::io)?;
        need(
            meta.is_file() && owned(meta.uid()) && meta.nlink() == 1 && meta.mode() & 0o022 == 0,
            StoreFault::PrivateFile,
        )?;
        Ok(Self {
            dev: meta.dev(),
            ino: meta.ino(),
            uid: meta.uid(),
            gid: meta.gid(),
            mode: meta.mode(),
            links: meta.nlink(),
            size: meta.size(),
            mtime: nanos(meta.mtime(), meta.mtime_nsec()),
            ctime: nanos(meta.ctime(), meta.ctime_nsec()),
        })
    }

    pub(super) fn from_stat(meta: &libc::stat) -> Self {
        Self {
            dev: meta.st_dev,
            ino: meta.st_ino,
            uid: meta.st_uid,
            gid: meta.st_gid,
            mode: meta.st_mode,
            links: meta.st_nlink,
            size: meta.st_size as u64,
            mtime: nanos(meta.st_mtime, meta.st_mtime_nsec),
            ctime: nanos(meta.st_ctime, meta.st_ctime_nsec),
        }
    }

    pub(super) fn size(&self) -> u64 {
        self.size
    }

    pub(super) fn stamp(&self) -> String {
        let Self {
            dev,
            ino,
            uid,
            gid,
            mode,
            links,
            size,
            mtime,
            ctime,
        } = self;
        format!("{dev}:{ino}:{uid}:{gid}:{mode}:{links}:{size}:{mtime}:{ctime}")
    }
}

fn nanos(seconds: i64, fraction: i64) -> i128 {
    i128::from(seconds) * 1_000_000_000 + i128::from(fraction)
}

fn owned(owner: u32) -> bool {
    owner == 0 || owner == uid()
}
