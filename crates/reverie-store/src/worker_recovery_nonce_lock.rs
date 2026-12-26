//! In-process acquisition of the worker recovery nonce ledger's existing flock.
use crate::error::{Result, StoreError, StoreFault, need};
use crate::private_fs::{CloseRole, Stamp, close, private_stamp};
use std::fs::{File, OpenOptions, TryLockError, symlink_metadata};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Component, Path};
use std::time::{Duration, Instant};

const LOCK_NAME: &str = "recovery-nonces.json.lock";
const LOCK_WAIT: Duration = Duration::from_secs(1);
const POLL_INTERVAL: Duration = Duration::from_millis(5);

fn named_lock(path: &Path, dev: u64, ino: u64) -> Result<Stamp> {
    let metadata = symlink_metadata(path).map_err(StoreError::io)?;
    let stamp = Stamp::from_metadata(&metadata);
    need(
        stamp.private_file() && stamp.size == 0,
        StoreFault::PrivateFile,
    )?;
    need(
        stamp.dev == dev && stamp.ino == ino,
        StoreFault::LockRebound,
    )?;
    Ok(stamp)
}

/// Owns one lock on the exact inode already opened by the application.
/// The application still owns namespace custody, authorization and publication.
pub struct WorkerRecoveryNonceLock(File);

impl WorkerRecoveryNonceLock {
    /// Lock only the original zero-length worker recovery nonce lock.
    ///
    /// # Errors
    ///
    /// Refuses unavailable, rebound, nonprivate or contended locks.
    pub fn acquire(path: &Path, dev: u64, ino: u64) -> Result<Self> {
        need(
            path.is_absolute()
                && path.file_name().is_some_and(|name| name == LOCK_NAME)
                && path
                    .components()
                    .all(|part| matches!(part, Component::RootDir | Component::Normal(_))),
            StoreFault::InvalidPath,
        )?;
        let named = named_lock(path, dev, ino)?;
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(path)
            .map_err(StoreError::io)?;
        need(
            private_stamp(&file)?.same_inode(&named),
            StoreFault::LockRebound,
        )?;
        lock_until(&file, Instant::now() + LOCK_WAIT)?;
        let current = named_lock(path, dev, ino)?;
        need(
            private_stamp(&file)?.same_inode(&current),
            StoreFault::LockRebound,
        )?;
        Ok(Self(file))
    }

    /// Release the acquired lock and consume its descriptor.
    ///
    /// # Errors
    ///
    /// Reports failure to confirm the owned close.
    pub fn release(self) -> Result<()> {
        close(self.0, CloseRole::Lock, Path::new(LOCK_NAME))
    }
}

fn lock_until(file: &File, end: Instant) -> Result<()> {
    loop {
        match file.try_lock() {
            Ok(()) => return Ok(()),
            Err(TryLockError::Error(error)) => return Err(StoreError::io(error)),
            Err(TryLockError::WouldBlock) => {}
        }
        let remaining = end.saturating_duration_since(Instant::now());
        need(!remaining.is_zero(), StoreFault::LockBusy)?;
        std::thread::sleep(remaining.min(POLL_INTERVAL));
    }
}
